//! The terminal emulator: a VT/xterm screen fed with a program's output.
//!
//! [`Term::feed`] runs the bytes through `vte`'s parser (the escape sequence
//! state machine Alacritty uses) and applies them here: printing with wide
//! characters and auto-wrap, cursor moves, scroll regions, erases, inserts and
//! deletes, the alternate screen, 256 colours and 24-bit colour, xterm's
//! modes (application cursor keys, bracketed paste, mouse reporting, focus
//! events, synchronized output), the window title, OSC 7 (the working
//! directory), OSC 8 (hyperlinks), OSC 52 (copy to the clipboard), OSC 133
//! (the shell integration's prompt and command marks) and the replies a
//! program asks for (device attributes, cursor position, colours).
//!
//! The screen is a `Vec<Row>` of cells; rows scrolled off the top go into a
//! compact history ([`grid::Line`]). Lines are numbered from the first line
//! ever kept, so marks, the selection and search matches stay on their text
//! while output scrolls. Every change marks its row damaged; the window
//! repaints only those rows.

pub mod cell;
pub mod grid;
mod perform;
pub mod select;

use std::collections::VecDeque;

pub use cell::{flags, width, Cell, Color, ColorKind, Style};
pub use grid::{Line, Row};

/// Lines of scrollback by default.
pub const DEFAULT_HISTORY: usize = 5000;
/// Hyperlinks remembered per terminal; later ones are shown as plain text.
const MAX_LINKS: usize = 4096;
/// Prompt and command marks remembered.
const MAX_MARKS: usize = 2000;

/// Which mouse events a program asked for.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum MouseMode {
    #[default]
    Off,
    /// 9: presses only.
    X10,
    /// 1000: presses and releases.
    Press,
    /// 1002: and motion while a button is held.
    Drag,
    /// 1003: and every motion.
    Motion,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum CursorShape {
    #[default]
    Block,
    Underline,
    Bar,
}

/// The shell integration's marks (OSC 133).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum MarkKind {
    /// A prompt starts (A).
    Prompt,
    /// The command's output starts (C).
    Output,
    /// The command finished with this exit code (D).
    Done(i32),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Mark {
    /// Absolute line (see [`Term::abs_line`]).
    pub line: u64,
    pub kind: MarkKind,
}

#[derive(Clone, Copy, Debug)]
pub struct Modes {
    pub app_cursor: bool,
    pub app_keypad: bool,
    pub autowrap: bool,
    pub origin: bool,
    pub insert: bool,
    /// LNM: a line feed also returns the carriage.
    pub newline: bool,
    pub show_cursor: bool,
    /// DECSCNM: the whole screen in reverse video.
    pub reverse: bool,
    pub bracketed_paste: bool,
    pub focus_events: bool,
    pub mouse: MouseMode,
    pub mouse_sgr: bool,
    pub mouse_utf8: bool,
    /// 1007: the wheel sends arrow keys on the alternate screen.
    pub alt_scroll: bool,
    /// 2026: the program is drawing a frame; hold the repaint until it ends.
    pub sync: bool,
    pub cursor_blink: bool,
}

impl Default for Modes {
    fn default() -> Self {
        Modes {
            app_cursor: false,
            app_keypad: false,
            autowrap: true,
            origin: false,
            insert: false,
            newline: false,
            show_cursor: true,
            reverse: false,
            bracketed_paste: false,
            focus_events: false,
            mouse: MouseMode::Off,
            mouse_sgr: false,
            mouse_utf8: false,
            alt_scroll: true,
            sync: false,
            cursor_blink: false,
        }
    }
}

/// Things that happened since the last [`Term::take_events`], as bits.
pub mod events {
    pub const TITLE: u32 = 1;
    pub const CWD: u32 = 1 << 1;
    pub const BELL: u32 = 1 << 2;
    pub const CLIPBOARD: u32 = 1 << 3;
    pub const MARKS: u32 = 1 << 4;
    /// The alternate screen was entered or left.
    pub const SCREEN: u32 = 1 << 5;
    /// Mouse reporting or another input mode changed.
    pub const MODES: u32 = 1 << 6;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Charsets {
    /// G0 to G3: true for DEC special graphics (line drawing).
    pub g: [bool; 4],
    /// GL: G0 (SI) or G1 (SO).
    pub active: usize,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Cursor {
    pub row: usize,
    pub col: usize,
    pub style: Style,
    /// The last column was written: the next character wraps first.
    pub wrap_next: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Saved {
    pub cursor: Cursor,
    pub origin: bool,
    pub charsets: Charsets,
}

pub struct Term {
    parser: Option<Box<vte::Parser<4096>>>,
    pub(crate) cols: usize,
    pub(crate) rows: usize,
    /// The screen shown: the primary one, or the alternate one while `alt`.
    pub(crate) grid: Vec<Row>,
    /// The screen not shown.
    pub(crate) other: Vec<Row>,
    pub(crate) alt: bool,
    pub(crate) history: VecDeque<Line>,
    max_history: usize,
    /// Lines dropped from the top of the history (for absolute line numbers).
    pub(crate) dropped: u64,
    pub(crate) cur: Cursor,
    pub(crate) saved: Saved,
    pub(crate) saved_alt: Saved,
    /// The primary screen's cursor while the alternate one is shown.
    pub(crate) primary_cursor: (usize, usize),
    /// Scroll region, inclusive.
    pub(crate) top: usize,
    pub(crate) bottom: usize,
    pub(crate) tabs: Vec<bool>,
    pub modes: Modes,
    pub cursor_shape: CursorShape,
    pub(crate) charsets: Charsets,
    pub(crate) title: String,
    pub(crate) title_stack: Vec<String>,
    pub(crate) cwd: Option<String>,
    pub(crate) links: Vec<Box<str>>,
    pub(crate) marks: VecDeque<Mark>,
    pub(crate) last_char: Option<char>,
    pub(crate) replies: Vec<u8>,
    pub(crate) events: u32,
    pub(crate) clipboard: Option<String>,
    /// Colours the window reports to programs asking (OSC 10, 11, 12).
    pub report_fg: (u8, u8, u8),
    pub report_bg: (u8, u8, u8),
    pub report_cursor: (u8, u8, u8),
    /// Palette entries set by programs (OSC 4).
    pub(crate) palette: Vec<(u8, (u8, u8, u8))>,
    damage: Vec<bool>,
    damage_all: bool,
    pub(crate) display_offset: usize,
    /// Bumped on every change of line numbering that is not a scroll (a
    /// resize that reflows, a cleared history): selections and matches made
    /// before it are void.
    pub generation: u64,
}

impl Term {
    pub fn new(cols: usize, rows: usize, max_history: usize) -> Term {
        let cols = cols.max(2);
        let rows = rows.max(1);
        Term {
            parser: Some(Box::default()),
            cols,
            rows,
            grid: (0..rows).map(|_| Row::new(cols, Style::default())).collect(),
            other: (0..rows).map(|_| Row::new(cols, Style::default())).collect(),
            alt: false,
            history: VecDeque::new(),
            max_history,
            dropped: 0,
            cur: Cursor::default(),
            saved: Saved::default(),
            saved_alt: Saved::default(),
            primary_cursor: (0, 0),
            top: 0,
            bottom: rows - 1,
            tabs: default_tabs(cols),
            modes: Modes::default(),
            cursor_shape: CursorShape::Block,
            charsets: Charsets::default(),
            title: String::new(),
            title_stack: Vec::new(),
            cwd: None,
            links: Vec::new(),
            marks: VecDeque::new(),
            last_char: None,
            replies: Vec::new(),
            events: 0,
            clipboard: None,
            report_fg: (0xd0, 0xd0, 0xd0),
            report_bg: (0x10, 0x10, 0x10),
            report_cursor: (0xd0, 0xd0, 0xd0),
            palette: Vec::new(),
            damage: vec![true; rows],
            damage_all: true,
            display_offset: 0,
            generation: 0,
        }
    }

    /// Applies a program's output.
    pub fn feed(&mut self, bytes: &[u8]) {
        let mut parser = self.parser.take().unwrap_or_default();
        parser.advance(self, bytes);
        self.parser = Some(parser);
    }

    pub fn cols(&self) -> usize {
        self.cols
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// The cursor on the screen: (row, column).
    pub fn cursor(&self) -> (usize, usize) {
        (self.cur.row, self.cur.col.min(self.cols - 1))
    }

    pub fn cursor_visible(&self) -> bool {
        self.modes.show_cursor
    }

    pub fn is_alt_screen(&self) -> bool {
        self.alt
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    /// The shell's working directory (OSC 7).
    pub fn cwd(&self) -> Option<&str> {
        self.cwd.as_deref()
    }

    /// What a program copied with OSC 52, once.
    pub fn take_clipboard(&mut self) -> Option<String> {
        self.clipboard.take()
    }

    /// Bytes to write back to the program (answers to its queries).
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    pub fn has_replies(&self) -> bool {
        !self.replies.is_empty()
    }

    /// The [`events`] since the last call.
    pub fn take_events(&mut self) -> u32 {
        std::mem::take(&mut self.events)
    }

    pub fn link(&self, id: u16) -> Option<&str> {
        id.checked_sub(1).and_then(|i| self.links.get(i as usize)).map(|s| &**s)
    }

    pub fn marks(&self) -> impl Iterator<Item = &Mark> {
        self.marks.iter()
    }

    // ---------- lines ----------

    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    /// The absolute number of screen row `row`. Line numbers count from the
    /// first line ever kept and never change while lines scroll.
    pub fn abs_line(&self, row: usize) -> u64 {
        self.dropped + self.history.len() as u64 + row as u64
    }

    /// The first absolute line still kept.
    pub fn first_line(&self) -> u64 {
        self.dropped
    }

    /// One past the last absolute line.
    pub fn end_line(&self) -> u64 {
        self.abs_line(self.rows)
    }

    /// The absolute line shown at view row `i` (with the view scrolled back).
    pub fn view_line(&self, i: usize) -> u64 {
        self.abs_line(i) - self.display_offset as u64
    }

    /// Where absolute line `line` is in the view, if it shows.
    pub fn line_in_view(&self, line: u64) -> Option<usize> {
        let first = self.view_line(0);
        (line >= first && line < first + self.rows as u64).then(|| (line - first) as usize)
    }

    /// The cells of absolute line `line` and whether it wraps into the next.
    /// History lines are decoded into `scratch`.
    pub fn line_cells<'a>(&'a self, line: u64, scratch: &'a mut Vec<Cell>) -> Option<(&'a [Cell], bool)> {
        let idx = line.checked_sub(self.dropped)? as usize;
        if idx < self.history.len() {
            let l = &self.history[idx];
            scratch.clear();
            l.cells_into(scratch);
            scratch.resize(self.cols.max(scratch.len()), Cell::BLANK);
            return Some((&scratch[..], l.wrapped));
        }
        let r = self.grid.get(idx - self.history.len())?;
        Some((&r.cells[..], r.wrapped))
    }

    /// The cells shown at view row `i`.
    pub fn view_row<'a>(&'a self, i: usize, scratch: &'a mut Vec<Cell>) -> &'a [Cell] {
        match self.line_cells(self.view_line(i), scratch) {
            Some((c, _)) => &c[..self.cols.min(c.len())],
            None => &[],
        }
    }

    // ---------- the view ----------

    /// Lines the view is scrolled back.
    pub fn display_offset(&self) -> usize {
        self.display_offset
    }

    /// Scrolls the view back (positive) or forward; returns whether it moved.
    pub fn scroll_view(&mut self, delta: isize) -> bool {
        let max = if self.alt { 0 } else { self.history.len() };
        let next = (self.display_offset as isize + delta).clamp(0, max as isize) as usize;
        if next == self.display_offset {
            return false;
        }
        self.display_offset = next;
        self.damage_all = true;
        true
    }

    pub fn scroll_to_bottom(&mut self) -> bool {
        self.scroll_view(-(self.display_offset as isize))
    }

    /// Scrolls the view so absolute line `line` shows, about a third down.
    pub fn reveal_line(&mut self, line: u64) {
        if self.line_in_view(line).is_some() {
            return;
        }
        let bottom = self.abs_line(0);
        let want = line.saturating_sub((self.rows / 3) as u64);
        let offset = bottom.saturating_sub(want).min(self.history.len() as u64) as usize;
        self.display_offset = offset;
        self.damage_all = true;
    }

    // ---------- damage ----------

    /// The view rows changed since the last call, as `true` entries of `out`
    /// (sized to the rows). While a program draws a synchronized frame
    /// (mode 2026) nothing is reported until it ends.
    pub fn take_damage(&mut self, out: &mut Vec<bool>) -> bool {
        out.clear();
        out.resize(self.rows, false);
        if self.modes.sync {
            return false;
        }
        let mut any = false;
        if self.damage_all {
            out.fill(true);
            any = true;
        } else if self.display_offset == 0 {
            for (o, d) in out.iter_mut().zip(&self.damage) {
                *o = *d;
                any |= *d;
            }
        } else {
            // Scrolled back: screen row r shows at view row r + offset.
            for (r, d) in self.damage.iter().enumerate() {
                if *d {
                    if let Some(o) = out.get_mut(r + self.display_offset) {
                        *o = true;
                        any = true;
                    }
                }
            }
        }
        self.damage.fill(false);
        self.damage_all = false;
        any
    }

    pub fn mark_all(&mut self) {
        self.damage_all = true;
    }

    #[inline]
    pub(crate) fn dirty(&mut self, row: usize) {
        if let Some(d) = self.damage.get_mut(row) {
            *d = true;
        }
    }

    pub(crate) fn dirty_range(&mut self, a: usize, b: usize) {
        for r in a..=b.min(self.rows - 1) {
            self.dirty(r);
        }
    }

    // ---------- editing the screen ----------

    /// Clears cells `a..b` of screen row `row`, and the other half of a wide
    /// character cut at either end.
    pub(crate) fn clear_cells(&mut self, row: usize, a: usize, b: usize) {
        let blank = Cell::blank(self.cur.style);
        let cols = self.cols;
        let r = &mut self.grid[row];
        let (a, b) = (a.min(cols), b.min(cols));
        if a >= b {
            return;
        }
        if a > 0 && r.cells[a].is_spacer() {
            r.cells[a - 1] = blank;
        }
        if b < cols && r.cells[b - 1].is_wide() {
            r.cells[b] = blank;
        }
        r.cells[a..b].fill(blank);
        self.dirty(row);
    }

    pub(crate) fn push_history(&mut self, line: Line) {
        if self.max_history == 0 {
            self.dropped += 1;
            return;
        }
        self.history.push_back(line);
        if self.history.len() > self.max_history {
            self.history.pop_front();
            self.dropped += 1;
            while self.marks.front().is_some_and(|m| m.line < self.dropped) {
                self.marks.pop_front();
            }
        }
        if self.display_offset > 0 {
            // Keep the view on the same text.
            self.display_offset = (self.display_offset + 1).min(self.history.len());
            self.damage_all = true;
        }
    }

    /// Scrolls the region up by `n` lines (text moves up). Lines leaving a
    /// full-screen region of the primary screen go into the history.
    pub(crate) fn scroll_up(&mut self, n: usize) {
        let (top, bottom) = (self.top, self.bottom);
        let n = n.min(bottom - top + 1);
        let to_history = top == 0 && bottom == self.rows - 1 && !self.alt;
        let style = self.cur.style;
        for _ in 0..n {
            let mut row = self.grid.remove(top);
            if to_history {
                self.push_history(Line::from_row(&row));
            }
            row.clear(style);
            self.grid.insert(bottom, row);
        }
        self.dirty_range(top, bottom);
    }

    /// Scrolls the region down by `n` lines (text moves down).
    pub(crate) fn scroll_down(&mut self, n: usize) {
        let (top, bottom) = (self.top, self.bottom);
        let n = n.min(bottom - top + 1);
        let style = self.cur.style;
        for _ in 0..n {
            let mut row = self.grid.remove(bottom);
            row.clear(style);
            self.grid.insert(top, row);
        }
        self.dirty_range(top, bottom);
    }

    /// A line feed: down one row, scrolling at the region's bottom.
    pub(crate) fn linefeed(&mut self) {
        self.cur.wrap_next = false;
        if self.cur.row == self.bottom {
            self.scroll_up(1);
        } else if self.cur.row + 1 < self.rows {
            self.cur.row += 1;
        }
    }

    pub(crate) fn reverse_index(&mut self) {
        self.cur.wrap_next = false;
        if self.cur.row == self.top {
            self.scroll_down(1);
        } else if self.cur.row > 0 {
            self.cur.row -= 1;
        }
    }

    /// Writes `c` at the cursor and moves it on.
    pub(crate) fn put_char(&mut self, c: char) {
        let w = width(c);
        if w == 0 {
            // A combining mark: kept only by programs that redraw; the cell
            // holds one character.
            return;
        }
        if self.cur.wrap_next {
            if self.modes.autowrap {
                let row = self.cur.row;
                self.grid[row].wrapped = true;
                self.linefeed();
                self.cur.col = 0;
            }
            self.cur.wrap_next = false;
        }
        let cols = self.cols;
        if w == 2 && self.cur.col + 1 >= cols {
            if self.modes.autowrap && cols >= 2 {
                // No room for both halves: wrap early, leaving the last cell blank.
                let (row, col) = (self.cur.row, self.cur.col);
                self.clear_cells(row, col, cols);
                self.grid[row].wrapped = true;
                self.linefeed();
                self.cur.col = 0;
            } else {
                self.cur.col = cols.saturating_sub(2);
            }
        }
        let (row, col) = (self.cur.row, self.cur.col);
        if self.modes.insert {
            self.insert_blanks(w);
        }
        let style = self.cur.style;
        let r = &mut self.grid[row];
        // Overwriting half of a wide character clears its other half.
        if r.cells[col].is_spacer() && col > 0 {
            r.cells[col - 1] = Cell::blank(style);
        }
        let end = col + w;
        if end < cols && r.cells[end - 1].is_wide() {
            r.cells[end] = Cell::blank(style);
        }
        if w == 2 {
            let st = Style { flags: (style.flags & !flags::SPACER) | flags::WIDE, ..style };
            r.cells[col] = Cell { ch: c, style: st };
            r.cells[col + 1] = Cell { ch: ' ', style: Style { flags: (style.flags & !flags::WIDE) | flags::SPACER, ..style } };
        } else {
            r.cells[col] = Cell { ch: c, style: Style { flags: style.flags & !(flags::WIDE | flags::SPACER), ..style } };
        }
        self.dirty(row);
        self.last_char = Some(c);
        if end >= cols {
            self.cur.col = cols - 1;
            self.cur.wrap_next = true;
        } else {
            self.cur.col = end;
        }
    }

    /// Inserts `n` blanks at the cursor, moving the rest of the row right.
    pub(crate) fn insert_blanks(&mut self, n: usize) {
        let (row, col, cols) = (self.cur.row, self.cur.col.min(self.cols - 1), self.cols);
        let n = n.min(cols - col);
        let blank = Cell::blank(self.cur.style);
        let r = &mut self.grid[row];
        if r.cells[col].is_spacer() && col > 0 {
            r.cells[col - 1] = blank;
            r.cells[col] = blank;
        }
        r.cells[col..].rotate_right(n);
        r.cells[col..col + n].fill(blank);
        if r.cells[cols - 1].is_wide() {
            r.cells[cols - 1] = blank;
        }
        self.dirty(row);
    }

    /// Deletes `n` cells at the cursor, moving the rest of the row left.
    pub(crate) fn delete_chars(&mut self, n: usize) {
        let (row, col, cols) = (self.cur.row, self.cur.col.min(self.cols - 1), self.cols);
        let n = n.min(cols - col);
        let blank = Cell::blank(self.cur.style);
        let r = &mut self.grid[row];
        if r.cells[col].is_spacer() && col > 0 {
            r.cells[col - 1] = blank;
        }
        if col + n < cols && r.cells[col + n].is_spacer() {
            r.cells[col + n] = blank;
        }
        r.cells[col..].rotate_left(n);
        r.cells[cols - n..].fill(blank);
        self.dirty(row);
    }

    pub(crate) fn insert_lines(&mut self, n: usize) {
        if self.cur.row < self.top || self.cur.row > self.bottom {
            return;
        }
        let top = self.top;
        self.top = self.cur.row;
        self.scroll_down(n);
        self.top = top;
        self.cur.col = 0;
        self.cur.wrap_next = false;
    }

    pub(crate) fn delete_lines(&mut self, n: usize) {
        if self.cur.row < self.top || self.cur.row > self.bottom {
            return;
        }
        let top = self.top;
        self.top = self.cur.row;
        // Lines deleted inside the screen never go to the history.
        let alt = self.alt;
        self.alt = true;
        self.scroll_up(n);
        self.alt = alt;
        self.top = top;
        self.cur.col = 0;
        self.cur.wrap_next = false;
    }

    /// ED: 0 below, 1 above, 2 all, 3 the history.
    pub(crate) fn erase_display(&mut self, mode: u16) {
        let (row, col) = (self.cur.row, self.cur.col);
        match mode {
            0 => {
                self.clear_cells(row, col, self.cols);
                self.grid[row].wrapped = false;
                for r in row + 1..self.rows {
                    self.clear_cells(r, 0, self.cols);
                    self.grid[r].wrapped = false;
                }
            }
            1 => {
                for r in 0..row {
                    self.clear_cells(r, 0, self.cols);
                    self.grid[r].wrapped = false;
                }
                self.clear_cells(row, 0, col + 1);
            }
            2 => {
                for r in 0..self.rows {
                    self.clear_cells(r, 0, self.cols);
                    self.grid[r].wrapped = false;
                }
            }
            3 => self.clear_history(),
            _ => {}
        }
        // Marks on erased lines go with their text.
        if !self.alt && matches!(mode, 0 | 2) {
            let from = if mode == 2 || (row == 0 && col == 0) { self.abs_line(0) } else { self.abs_line(row) + 1 };
            let before = self.marks.len();
            self.marks.retain(|m| m.line < from);
            if self.marks.len() != before {
                self.events |= events::MARKS;
            }
        }
        self.cur.wrap_next = false;
    }

    /// EL: 0 right, 1 left, 2 the whole line.
    pub(crate) fn erase_line(&mut self, mode: u16) {
        let (row, col) = (self.cur.row, self.cur.col);
        match mode {
            0 => {
                self.clear_cells(row, col, self.cols);
                self.grid[row].wrapped = false;
            }
            1 => self.clear_cells(row, 0, col + 1),
            2 => {
                self.clear_cells(row, 0, self.cols);
                self.grid[row].wrapped = false;
            }
            _ => {}
        }
        self.cur.wrap_next = false;
    }

    /// Drops the scrollback (the screen stays).
    pub fn clear_history(&mut self) {
        self.dropped += self.history.len() as u64;
        self.history.clear();
        self.history.shrink_to_fit();
        let first = self.dropped;
        self.marks.retain(|m| m.line >= first);
        if self.display_offset > 0 {
            self.display_offset = 0;
        }
        self.damage_all = true;
        self.generation += 1;
    }

    /// Moves the cursor to (row, col) in screen coordinates (in the region
    /// when origin mode is on), clamped.
    pub(crate) fn goto(&mut self, row: usize, col: usize) {
        let (lo, hi) = if self.modes.origin { (self.top, self.bottom) } else { (0, self.rows - 1) };
        let row = if self.modes.origin { row + self.top } else { row };
        self.cur.row = row.clamp(lo, hi);
        self.cur.col = col.min(self.cols - 1);
        self.cur.wrap_next = false;
    }

    pub(crate) fn save_cursor(&mut self) {
        let s = Saved { cursor: self.cur, origin: self.modes.origin, charsets: self.charsets };
        if self.alt {
            self.saved_alt = s;
        } else {
            self.saved = s;
        }
    }

    pub(crate) fn restore_cursor(&mut self) {
        let s = if self.alt { self.saved_alt } else { self.saved };
        self.cur = s.cursor;
        self.cur.row = self.cur.row.min(self.rows - 1);
        self.cur.col = self.cur.col.min(self.cols - 1);
        self.modes.origin = s.origin;
        self.charsets = s.charsets;
    }

    /// Shows the alternate screen (`on`) or the primary one.
    pub(crate) fn set_alt(&mut self, on: bool, clear: bool) {
        if on == self.alt {
            if on && clear {
                self.clear_screen_rows();
            }
            return;
        }
        if on {
            self.primary_cursor = (self.cur.row, self.cur.col);
        }
        std::mem::swap(&mut self.grid, &mut self.other);
        self.alt = on;
        if on && clear {
            self.clear_screen_rows();
        }
        if !on {
            let (r, c) = self.primary_cursor;
            self.cur.row = r.min(self.rows - 1);
            self.cur.col = c.min(self.cols - 1);
        }
        self.display_offset = 0;
        self.damage_all = true;
        self.events |= events::SCREEN;
    }

    fn clear_screen_rows(&mut self) {
        let style = self.cur.style;
        for r in &mut self.grid {
            r.clear(style);
        }
        self.damage_all = true;
    }

    /// RIS: everything back to its start, the history kept.
    pub(crate) fn full_reset(&mut self) {
        if self.alt {
            self.set_alt(false, false);
        }
        self.cur = Cursor::default();
        self.saved = Saved::default();
        self.saved_alt = Saved::default();
        self.modes = Modes::default();
        self.cursor_shape = CursorShape::Block;
        self.charsets = Charsets::default();
        self.top = 0;
        self.bottom = self.rows - 1;
        self.tabs = default_tabs(self.cols);
        self.palette.clear();
        for r in &mut self.grid {
            r.clear(Style::default());
        }
        for r in &mut self.other {
            r.clear(Style::default());
        }
        self.damage_all = true;
        self.events |= events::MODES;
    }

    pub(crate) fn add_mark(&mut self, kind: MarkKind) {
        let line = self.abs_line(self.cur.row);
        if kind == MarkKind::Prompt && self.marks.back().is_some_and(|m| m.line == line && m.kind == MarkKind::Prompt) {
            return;
        }
        self.marks.push_back(Mark { line, kind });
        if self.marks.len() > MAX_MARKS {
            self.marks.pop_front();
        }
        self.events |= events::MARKS;
    }

    pub(crate) fn add_link(&mut self, uri: &str) -> u16 {
        if let Some(i) = self.links.iter().rposition(|l| &**l == uri) {
            return i as u16 + 1;
        }
        if self.links.len() >= MAX_LINKS {
            return 0;
        }
        self.links.push(uri.into());
        self.links.len() as u16
    }

    /// Whether a program set palette entry `i` (OSC 4).
    pub fn palette_override(&self, i: u8) -> Option<(u8, u8, u8)> {
        self.palette.iter().rev().find(|(k, _)| *k == i).map(|(_, c)| *c)
    }

    // ---------- resizing ----------

    /// New size. The primary screen and its history are laid out again for a
    /// new width (wrapped lines join and split); the alternate screen is cut
    /// or padded (its program redraws).
    pub fn resize(&mut self, cols: usize, rows: usize) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if cols == self.cols && rows == self.rows {
            return;
        }
        let old_cols = self.cols;
        // The primary screen and its cursor.
        let (mut primary, pcur) = if self.alt {
            (std::mem::take(&mut self.other), self.primary_cursor)
        } else {
            (std::mem::take(&mut self.grid), (self.cur.row, self.cur.col))
        };
        let (primary, pcur) = self.resize_primary(&mut primary, pcur, old_cols, cols, rows);
        // The alternate screen.
        let mut alt_rows = if self.alt { std::mem::take(&mut self.grid) } else { std::mem::take(&mut self.other) };
        let mut acur = if self.alt { (self.cur.row, self.cur.col) } else { (0, 0) };
        if acur.0 >= rows {
            let drop = acur.0 + 1 - rows;
            alt_rows.drain(..drop.min(alt_rows.len()));
            acur.0 -= drop;
        }
        alt_rows.truncate(rows);
        for r in &mut alt_rows {
            r.resize(cols);
        }
        while alt_rows.len() < rows {
            alt_rows.push(Row::new(cols, Style::default()));
        }
        if self.alt {
            self.grid = alt_rows;
            self.other = primary;
            self.primary_cursor = pcur;
            self.cur.row = acur.0.min(rows - 1);
            self.cur.col = acur.1.min(cols - 1);
        } else {
            self.grid = primary;
            self.other = alt_rows;
            self.cur.row = pcur.0.min(rows - 1);
            self.cur.col = pcur.1.min(cols - 1);
        }
        self.cur.wrap_next = false;
        self.cols = cols;
        self.rows = rows;
        self.top = 0;
        self.bottom = rows - 1;
        self.tabs = default_tabs(cols);
        self.saved.cursor.row = self.saved.cursor.row.min(rows - 1);
        self.saved.cursor.col = self.saved.cursor.col.min(cols - 1);
        self.saved_alt.cursor.row = self.saved_alt.cursor.row.min(rows - 1);
        self.saved_alt.cursor.col = self.saved_alt.cursor.col.min(cols - 1);
        self.damage = vec![true; rows];
        self.damage_all = true;
        self.display_offset = 0;
    }

    fn resize_primary(&mut self, screen: &mut Vec<Row>, cursor: (usize, usize), old_cols: usize, cols: usize, rows: usize) -> (Vec<Row>, (usize, usize)) {
        let mut all: Vec<Row> = std::mem::take(screen);
        let mut cur = cursor;
        // Marks as indices into `all` while the rows are laid out again.
        let mut marks: Vec<(usize, MarkKind)> = Vec::new();
        if cols != old_cols {
            let first = self.dropped;
            marks = self.marks.iter().filter(|m| m.line >= first).map(|m| ((m.line - first) as usize, m.kind)).collect();
            // Reflow the history too: it comes back into the list of rows.
            let hist: Vec<Row> = self.history.drain(..).map(|l| l.to_row(old_cols.max(l.cols()))).collect();
            cur.0 += hist.len();
            let mut joined = hist;
            joined.append(&mut all);
            all = joined;
            self.dropped = 0;
            self.marks.clear();
            self.generation += 1;
        }
        // Empty rows under the cursor are not kept.
        while all.len() > cur.0 + 1 && all.last().is_some_and(|r| !r.wrapped && r.used() == 0) {
            all.pop();
        }
        if cols != old_cols {
            let mut map = Vec::new();
            let (out, c) = grid::reflow_map(all, cols, cur, &mut map);
            all = out;
            cur = c;
            // The history starts again at line 0: a mark's line is its row.
            for (i, kind) in marks {
                if let Some(&row) = map.get(i) {
                    self.marks.push_back(Mark { line: row as u64, kind });
                }
            }
        }
        // The last `rows` rows (keeping the cursor) form the screen; the rest
        // above goes to the history.
        if all.len() > rows {
            let split = (all.len() - rows).min(cur.0);
            for r in all.drain(..split) {
                self.push_history(Line::from_row(&r));
            }
            cur.0 -= split;
            all.truncate(rows);
        } else if all.len() < rows && cols == old_cols {
            // Taller: lines come back from the history above.
            let pull = (rows - all.len()).min(self.history.len());
            for _ in 0..pull {
                if let Some(l) = self.history.pop_back() {
                    all.insert(0, l.to_row(cols));
                }
            }
            cur.0 += pull;
        }
        for r in &mut all {
            r.resize(cols);
        }
        while all.len() < rows {
            all.push(Row::new(cols, Style::default()));
        }
        (all, cur)
    }

    /// Bytes of memory the screens and the history hold (for the budget).
    pub fn memory(&self) -> usize {
        let screen = (self.grid.len() + self.other.len()) * (self.cols * std::mem::size_of::<Cell>() + std::mem::size_of::<Row>());
        let hist: usize = self.history.iter().map(|l| l.heap_bytes() + std::mem::size_of::<Line>()).sum();
        screen + hist
    }

    /// The whole text: the history and the screen, one line per logical line.
    pub fn text(&self) -> String {
        let mut out = String::new();
        let mut scratch = Vec::new();
        for line in self.first_line()..self.end_line() {
            if let Some((cells, wrapped)) = self.line_cells(line, &mut scratch) {
                let row = Row { cells: cells.to_vec(), wrapped };
                out.push_str(&row.text());
                if !wrapped {
                    out.push('\n');
                }
            }
        }
        while out.ends_with("\n\n") {
            out.pop();
        }
        out
    }
}

fn default_tabs(cols: usize) -> Vec<bool> {
    (0..cols).map(|c| c % 8 == 0 && c > 0).collect()
}

#[cfg(test)]
mod tests;
