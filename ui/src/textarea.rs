//! A multi-line text editor: soft wrapping, a cursor, selection with the mouse
//! and Shift, scrolling, word moves, undo and redo, and clipboard requests.
//!
//! It is the multi-line companion of [`crate::field::TextField`]. Drawn bare (a
//! note's body, a title) or, with [`TaStyle::framed`], in the same box as a text
//! field (a form's notes field, grown with [`TextArea::height`]).
//!
//! The editor keeps the text as lines and, per line, where its wrapped rows start.
//! A line is measured again only when it changes or the width changes, so typing
//! costs one line. Every change records the rows it touched; the app asks
//! [`TextArea::take_damage`] for the rectangle to repaint (the edited line when its
//! rows did not change, the rest of the view otherwise). Painting allocates nothing.
//!
//! The app owns the keyboard focus and the clipboard: [`TextArea::key`] answers
//! [`TaEvent::Copy`], [`TaEvent::Cut`] (the text is already removed) and
//! [`TaEvent::Paste`], and the app calls [`TextArea::insert`] with the pasted text.
//! Keys the editor does not use (Tab, Esc, Ctrl shortcuts of the app) come back as
//! [`TaEvent::Ignored`].
//!
//! ```ignore
//! let mut ta = TextArea::new(TaStyle::default());
//! ta.set_rect((10.0, 40.0, 300.0, 200.0), &text);
//! ta.set_text("Hello\nworld", &text);
//! match ta.key(key, &text) {
//!     TaEvent::Changed => save_later(),
//!     TaEvent::Copy(s) => clipboard.set(s),
//!     TaEvent::Paste => request_clipboard(),
//!     _ => {}
//! }
//! ta.mark(cx, id);
//! ta.paint(cv, &mut text, "Write something");
//! ```
//!
//! With `single_line` set the editor is a borderless one-line field (Enter is
//! ignored, pasted newlines become spaces, long text scrolls sideways).
//!
//! Layout code takes `&impl Metrics` ([`crate::text::Metrics`]): the app passes
//! its [`Text`]; tests pass a fixed width.

use std::time::{Duration, Instant};

use resvg::tiny_skia::Color;

use crate::access::{self, Info, Role};
use crate::canvas::{clipped, fill_rect, Canvas};
use crate::emoji;
use crate::geom::R;
use crate::keys::{code, Key};
use crate::scroll::Scroll;
use crate::text::{Metrics, Text, Weight};
use crate::theme;

/// How the text looks.
#[derive(Clone, Copy, Debug)]
pub struct TaStyle {
    pub size: f32,
    pub weight: Weight,
    /// Height of one row.
    pub line_h: f32,
    /// Space between the edge of the area and the text (x, y).
    pub pad: (f32, f32),
    /// One line only: no wrapping, no newlines, horizontal scrolling.
    pub single_line: bool,
    /// Drawn in a text field's box: border (the focus color when focused) and
    /// background, inside the area. Give it a padding.
    pub framed: bool,
}

impl Default for TaStyle {
    fn default() -> TaStyle {
        TaStyle { size: 14.0, weight: Weight::Regular, line_h: 22.0, pad: (0.0, 0.0), single_line: false, framed: false }
    }
}

impl TaStyle {
    /// The look of a text field grown to several lines: `size` text, a line
    /// height of 1.45 times it, padding 10 x 8, framed.
    pub fn field(size: f32) -> TaStyle {
        TaStyle { size, weight: Weight::Regular, line_h: (size * 1.45).round(), pad: (10.0, 8.0), single_line: false, framed: true }
    }

    /// The height of a row at the user's text size. A one-line field keeps the height
    /// its owner gave the box: the text is centred in it.
    pub fn row_h(&self) -> f32 {
        if self.single_line {
            self.line_h
        } else {
            crate::theme::line(self.line_h)
        }
    }
}

/// A place in the text: line index and byte offset in that line.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Default)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

/// What a key or a mouse action did.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum TaEvent {
    /// The text changed.
    Changed,
    /// Only the cursor or the selection moved.
    Moved,
    /// Ctrl+C with a selection: put this text on the clipboard.
    Copy(String),
    /// Ctrl+X: the selection was removed (the text changed); put it on the clipboard.
    Cut(String),
    /// Ctrl+V: the app reads the clipboard and calls [`TextArea::insert`].
    Paste,
    /// Ctrl+Enter, with [`TextArea::ctrl_enter_submits`].
    Submit,
    /// The editor does not use this key.
    Ignored,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Typing,
    Backspace,
    Delete,
    Other,
}

/// One undoable change: at byte `at` of the whole text, `removed` became `inserted`.
#[derive(Clone, Debug)]
struct Edit {
    at: usize,
    removed: String,
    inserted: String,
    /// Selection before (anchor, cursor) and cursor after, as text offsets.
    before: (usize, usize),
    after: usize,
    kind: Kind,
    time: Instant,
}

const UNDO_MAX: usize = 1000;
/// Typing after this pause starts a new undo step.
const UNDO_PAUSE: Duration = Duration::from_millis(1200);

/// Where a line's wrapped rows start (byte offsets of rows 2..), and whether that
/// is still true for its text and the current width.
#[derive(Clone, Debug, Default)]
struct Wrap {
    breaks: Vec<u32>,
    ok: bool,
}

/// Rows to repaint, in content rows.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Damage {
    None,
    Rows(u32, u32),
    All,
}

#[derive(Debug)]
pub struct TextArea {
    lines: Vec<String>,
    wraps: Vec<Wrap>,
    /// First row of each line, and the row count at the end.
    starts: Vec<u32>,
    starts_ok: bool,
    /// The width and the user's text size the lines were wrapped for.
    laid_w: (f32, f32),
    cur: Pos,
    anchor: Option<Pos>,
    /// The x a run of Up/Down keys keeps to.
    goal_x: Option<f32>,
    pub style: TaStyle,
    pub focused: bool,
    pub read_only: bool,
    /// The text color; the theme's text color when `None`.
    pub color: Option<Color>,
    /// Longest text, in chars; 0 for no limit.
    pub max_len: usize,
    /// Ctrl+Enter answers [`TaEvent::Submit`] instead of adding a line.
    pub ctrl_enter_submits: bool,
    rect: R,
    scroll: Scroll,
    /// It scrolled since the last mark: its pixels may only have to move.
    went: bool,
    hscroll: f32,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    damage: Damage,
    rev: u64,
    dragging: bool,
    last_click: Option<(Instant, f32, f32, u8)>,
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_boundary(s: &str, i: usize) -> usize {
    crate::emoji::prev(s, i)
}

fn next_boundary(s: &str, i: usize) -> usize {
    crate::emoji::next(s, i)
}

/// The largest char boundary of `s` not after `i`.
fn floor_boundary(s: &str, mut i: usize) -> usize {
    i = i.min(s.len());
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

impl TextArea {
    pub fn new(style: TaStyle) -> TextArea {
        TextArea {
            lines: vec![String::new()],
            wraps: vec![Wrap::default()],
            starts: vec![0, 1],
            starts_ok: false,
            laid_w: (-1.0, 0.0),
            cur: Pos::default(),
            anchor: None,
            goal_x: None,
            style,
            focused: false,
            read_only: false,
            color: None,
            max_len: 0,
            ctrl_enter_submits: false,
            rect: (0.0, 0.0, 0.0, 0.0),
            scroll: Scroll::default(),
            went: false,
            hscroll: 0.0,
            undo: Vec::new(),
            redo: Vec::new(),
            damage: Damage::All,
            rev: 0,
            dragging: false,
            last_click: None,
        }
    }

    // ---------- Text ----------

    /// Replaces the whole text; the cursor goes to the start and the undo history
    /// is dropped.
    pub fn set_text(&mut self, s: &str, m: &impl Metrics) {
        let s = s.replace("\r\n", "\n");
        let s = if self.style.single_line { s.replace('\n', " ") } else { s };
        self.lines = s.split('\n').map(str::to_string).collect();
        self.wraps = vec![Wrap::default(); self.lines.len()];
        self.starts_ok = false;
        self.cur = Pos::default();
        self.anchor = None;
        self.goal_x = None;
        self.undo.clear();
        self.redo.clear();
        self.scroll.reset();
        self.hscroll = 0.0;
        self.rev += 1;
        self.layout(m);
        self.damage = Damage::All;
    }

    /// The whole text.
    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    /// The text length in bytes.
    pub fn len(&self) -> usize {
        self.lines.iter().map(String::len).sum::<usize>() + self.lines.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.lines.len() == 1 && self.lines[0].is_empty()
    }

    /// The text length in chars.
    pub fn char_count(&self) -> usize {
        self.lines.iter().map(|l| l.chars().count()).sum::<usize>() + self.lines.len() - 1
    }

    /// Whether the text is only whitespace.
    pub fn is_blank(&self) -> bool {
        self.lines.iter().all(|l| l.trim().is_empty())
    }

    /// Grows by one at every change of the text (edits, undo, `set_text`).
    pub fn revision(&self) -> u64 {
        self.rev
    }

    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub fn line(&self, i: usize) -> &str {
        &self.lines[i]
    }

    /// The byte offset in the whole text of `p`.
    pub fn offset(&self, p: Pos) -> usize {
        self.lines[..p.line].iter().map(|l| l.len() + 1).sum::<usize>() + p.col
    }

    /// The position of byte offset `off` (clamped, on a char boundary).
    pub fn pos_of(&self, mut off: usize) -> Pos {
        for (i, l) in self.lines.iter().enumerate() {
            if off <= l.len() {
                return Pos { line: i, col: floor_boundary(l, off) };
            }
            off -= l.len() + 1;
        }
        let last = self.lines.len() - 1;
        Pos { line: last, col: self.lines[last].len() }
    }

    // ---------- Cursor and selection ----------

    pub fn cursor(&self) -> Pos {
        self.cur
    }

    /// The selection, ordered, or `None` when empty.
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        (a != self.cur).then(|| if a < self.cur { (a, self.cur) } else { (self.cur, a) })
    }

    /// The selection as text offsets (start, end); both the cursor when empty.
    pub fn selection_offsets(&self) -> (usize, usize) {
        match self.selection() {
            Some((a, b)) => (self.offset(a), self.offset(b)),
            None => {
                let c = self.offset(self.cur);
                (c, c)
            }
        }
    }

    /// Selects from text offset `anchor` to `cursor`.
    pub fn set_selection_offsets(&mut self, anchor: usize, cursor: usize, m: &impl Metrics) {
        let before = self.sel_rows();
        let a = self.pos_of(anchor);
        self.cur = self.pos_of(cursor);
        self.anchor = (a != self.cur).then_some(a);
        self.goal_x = None;
        self.moved(before, m);
    }

    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection()?;
        let (oa, ob) = (self.offset(a), self.offset(b));
        Some(self.text()[oa..ob].to_string())
    }

    pub fn select_all(&mut self, m: &impl Metrics) {
        let before = self.sel_rows();
        self.anchor = Some(Pos::default());
        let last = self.lines.len() - 1;
        self.cur = Pos { line: last, col: self.lines[last].len() };
        self.moved(before, m);
    }

    // ---------- Layout ----------

    /// Where the editor is drawn. A new width wraps the text again.
    pub fn set_rect(&mut self, r: R, m: &impl Metrics) {
        if r != self.rect || self.laid_w.1 != crate::theme::text_scale() {
            self.rect = r;
            self.damage = Damage::All;
            self.layout(m);
        }
    }

    pub fn rect(&self) -> R {
        self.rect
    }

    /// Measures every line again (the text size of the theme changed).
    pub fn relayout(&mut self, m: &impl Metrics) {
        self.laid_w.0 = -1.0;
        self.damage = Damage::All;
        self.layout(m);
    }

    fn wrap_w(&self) -> f32 {
        if self.style.single_line {
            f32::INFINITY
        } else {
            (self.rect.2 - 2.0 * self.style.pad.0).max(self.style.size * 2.0)
        }
    }

    /// Wraps the lines that changed and updates the row index and the scroll range.
    fn layout(&mut self, m: &impl Metrics) {
        let w = self.wrap_w();
        let key = (w, crate::theme::text_scale());
        if key != self.laid_w {
            self.laid_w = key;
            for wr in &mut self.wraps {
                wr.ok = false;
            }
        }
        let (size, weight) = (self.style.size, self.style.weight);
        for (i, wr) in self.wraps.iter_mut().enumerate() {
            if wr.ok {
                continue;
            }
            let old = wr.breaks.len();
            wrap_line(&self.lines[i], w, &mut wr.breaks, |c| m.piece(c, size, weight));
            wr.ok = true;
            if wr.breaks.len() != old {
                self.starts_ok = false;
            }
        }
        if !self.starts_ok || self.starts.len() != self.lines.len() + 1 {
            self.starts.clear();
            let mut row = 0u32;
            for wr in &self.wraps {
                self.starts.push(row);
                row += wr.breaks.len() as u32 + 1;
            }
            self.starts.push(row);
            self.starts_ok = true;
        }
        let content = self.rows() as f32 * self.style.row_h() + 2.0 * self.style.pad.1;
        self.scroll.layout(content, self.rect.3);
    }

    /// Visual rows in all.
    pub fn rows(&self) -> u32 {
        *self.starts.last().unwrap_or(&1)
    }

    /// The content height (all rows and the padding).
    pub fn content_height(&self) -> f32 {
        self.rows() as f32 * self.style.row_h() + 2.0 * self.style.pad.1
    }

    /// The height that shows every row, and at least `min_lines` of them: for an
    /// area that grows with its text. Laid out for the current width.
    pub fn height(&self, min_lines: u32) -> f32 {
        self.rows().max(min_lines) as f32 * self.style.row_h() + 2.0 * self.style.pad.1
    }

    fn row_range(&self, line: usize, k: usize) -> (usize, usize) {
        let br = &self.wraps[line].breaks;
        let a = if k == 0 { 0 } else { br[k - 1] as usize };
        let b = if k < br.len() { br[k] as usize } else { self.lines[line].len() };
        (a, b)
    }

    /// The row inside its line of position `p`.
    fn row_in_line(&self, p: Pos) -> usize {
        self.wraps[p.line].breaks.partition_point(|&b| b as usize <= p.col)
    }

    fn global_row(&self, p: Pos) -> u32 {
        self.starts[p.line] + self.row_in_line(p) as u32
    }

    /// The line and the row in it of global row `row`.
    fn line_of_row(&self, row: u32) -> (usize, usize) {
        let row = row.min(self.rows().saturating_sub(1));
        let line = self.starts.partition_point(|&s| s <= row).saturating_sub(1).min(self.lines.len() - 1);
        (line, (row - self.starts[line]) as usize)
    }

    fn x_in_row(&self, p: Pos, m: &impl Metrics) -> f32 {
        let (a, _) = self.row_range(p.line, self.row_in_line(p));
        let (size, w) = (self.style.size, self.style.weight);
        m.width(&self.lines[p.line][a..p.col.max(a)], size, w)
    }

    fn col_at_x(&self, line: usize, k: usize, x: f32, m: &impl Metrics) -> usize {
        let (a, b) = self.row_range(line, k);
        let s = &self.lines[line];
        let (size, w) = (self.style.size, self.style.weight);
        let mut pos = 0.0;
        let mut col = a;
        for (i, c) in emoji::pieces(&s[a..b]) {
            let cw = m.piece(c, size, w);
            if x < pos + cw / 2.0 {
                return a + i;
            }
            pos += cw;
            col = a + i + c.len();
        }
        // Past the end of a wrapped row: stay on it, before its last character.
        if k < self.wraps[line].breaks.len() && col == b && b > a {
            col = prev_boundary(s, b);
        }
        col
    }

    /// The text position under window point (x, y).
    pub fn pos_at(&self, x: f32, y: f32, m: &impl Metrics) -> Pos {
        let st = &self.style;
        let cy = y - self.rect.1 - st.pad.1 + self.scroll.offset();
        let row = if cy < 0.0 { 0 } else { (cy / st.row_h()) as u32 };
        if row >= self.rows() {
            let last = self.lines.len() - 1;
            return Pos { line: last, col: self.lines[last].len() };
        }
        let (line, k) = self.line_of_row(row);
        let cx = x - self.rect.0 - st.pad.0 + self.hscroll;
        Pos { line, col: self.col_at_x(line, k, cx, m) }
    }

    /// The cursor's rectangle in window coordinates (for an input method or a popup).
    pub fn cursor_rect(&self, m: &impl Metrics) -> R {
        let st = &self.style;
        let y = self.rect.1 + st.pad.1 + self.global_row(self.cur) as f32 * st.row_h() - self.scroll.offset();
        let x = self.rect.0 + st.pad.0 + self.x_in_row(self.cur, m) - self.hscroll;
        (x, y, 1.5, st.row_h())
    }

    // ---------- Damage ----------

    fn damage_rows(&mut self, a: u32, b: u32) {
        self.damage = match self.damage {
            Damage::All => Damage::All,
            Damage::None => Damage::Rows(a, b),
            Damage::Rows(x, y) => Damage::Rows(x.min(a), y.max(b)),
        };
    }

    /// Marks everything for repainting.
    pub fn damage_all(&mut self) {
        self.damage = Damage::All;
    }

    /// Repaints what changed since the last call: a scroll moves the pixels that are there
    /// ([`crate::app::Cx::mark_scroll`]). Call it after every event and with every tick.
    pub fn mark<A: crate::app::App>(&mut self, cx: &mut crate::app::Cx<A>, id: crate::app::Id) {
        let went = std::mem::take(&mut self.went);
        if let Some(r) = self.take_damage() {
            cx.mark_area(id, r);
        }
        // Once more after the glide ended, for its last step.
        self.went = self.scrolling();
        if went || self.went {
            cx.mark_scroll(id, self.rect, &self.scroll);
        }
    }

    /// The window rectangle to repaint since the last call, for an app that marks it by itself.
    pub fn take_damage(&mut self) -> Option<R> {
        if std::mem::take(&mut self.went) {
            self.damage = Damage::All;
        }
        let d = std::mem::replace(&mut self.damage, Damage::None);
        let r = self.rect;
        match d {
            Damage::None => None,
            Damage::All => Some(r),
            Damage::Rows(a, b) => {
                let st = &self.style;
                let top = r.1 + st.pad.1 + a as f32 * st.row_h() - self.scroll.offset();
                let bottom = if b == u32::MAX { r.1 + r.3 } else { r.1 + st.pad.1 + b as f32 * st.row_h() - self.scroll.offset() };
                let (t, bt) = (top.max(r.1), bottom.min(r.1 + r.3));
                (bt > t).then_some((r.0, t, r.2, bt - t))
            }
        }
    }

    /// Rows covered by the cursor and the selection, for repainting what a move changes.
    fn sel_rows(&self) -> (u32, u32) {
        let c = self.global_row(self.cur);
        match self.anchor {
            Some(a) => {
                let r = self.global_row(a);
                (c.min(r), c.max(r) + 1)
            }
            None => (c, c + 1),
        }
    }

    /// After a move: repaint the old and new cursor and selection rows, and scroll
    /// the cursor into view.
    fn moved(&mut self, before: (u32, u32), m: &impl Metrics) {
        let after = self.sel_rows();
        self.damage_rows(before.0, before.1);
        self.damage_rows(after.0, after.1);
        self.reveal(m);
    }

    /// Scrolls so the cursor shows.
    pub fn reveal(&mut self, m: &impl Metrics) {
        let st = self.style;
        if st.single_line {
            let x = self.x_in_row(self.cur, m);
            let view = (self.rect.2 - 2.0 * st.pad.0 - 2.0).max(1.0);
            let h = if x < self.hscroll {
                x
            } else if x > self.hscroll + view {
                x - view
            } else {
                self.hscroll
            };
            if h != self.hscroll {
                self.hscroll = h.max(0.0);
                self.damage = Damage::All;
            }
            return;
        }
        let top = st.pad.1 + self.global_row(self.cur) as f32 * st.row_h();
        if self.scroll.reveal(top - st.pad.1, top + st.row_h() + st.pad.1) {
            self.went = true;
        }
    }

    // ---------- Scrolling ----------

    /// Scrolls by `dy` pixels (wheel); true when it moved.
    pub fn scroll_by(&mut self, dy: f32) -> bool {
        let moved = self.scroll.by(dy);
        self.went |= moved;
        moved
    }

    /// Whether a scroll is gliding (repaint the whole area each frame meanwhile).
    pub fn scrolling(&self) -> bool {
        self.scroll.running()
    }

    pub fn scroll_offset(&self) -> f32 {
        self.scroll.offset()
    }

    // ---------- Editing ----------

    /// Replaces `a..b` with `s` in the lines, wraps again what changed and records
    /// the damage. Returns the position after the inserted text.
    fn splice(&mut self, a: Pos, b: Pos, s: &str, m: &impl Metrics) -> Pos {
        let rows_before = self.rows();
        let first_row = self.starts[a.line];
        let end = if a.line == b.line && !s.contains('\n') {
            // Fast path: inside one line.
            self.lines[a.line].replace_range(a.col..b.col, s);
            self.wraps[a.line].ok = false;
            Pos { line: a.line, col: a.col + s.len() }
        } else {
            let tail = self.lines[b.line][b.col..].to_string();
            let head = &self.lines[a.line][..a.col];
            let mut joined = String::with_capacity(head.len() + s.len() + tail.len());
            joined.push_str(head);
            joined.push_str(s);
            let end_line = a.line + s.matches('\n').count();
            let end_col = joined.len() - joined.rfind('\n').map_or(0, |i| i + 1);
            joined.push_str(&tail);
            let new: Vec<String> = joined.split('\n').map(str::to_string).collect();
            let n = new.len();
            self.lines.splice(a.line..=b.line, new);
            self.wraps.splice(a.line..=b.line, (0..n).map(|_| Wrap::default()));
            self.starts_ok = false;
            Pos { line: end_line, col: end_col }
        };
        let old_line_rows = if a.line == b.line && !s.contains('\n') { Some(self.starts[a.line + 1] - self.starts[a.line]) } else { None };
        self.layout(m);
        let same = old_line_rows.is_some_and(|r| r == self.wraps[a.line].breaks.len() as u32 + 1) && self.rows() == rows_before;
        if same {
            self.damage_rows(first_row, self.starts[a.line + 1]);
        } else if self.rows() != rows_before {
            // The scrollbar changes too.
            self.damage = Damage::All;
        } else {
            self.damage_rows(first_row, u32::MAX);
        }
        self.rev += 1;
        end
    }

    /// Replaces the selection (or inserts at the cursor) as one undo step.
    fn edit(&mut self, a: Pos, b: Pos, s: &str, kind: Kind, m: &impl Metrics) {
        let before = (self.anchor.map_or(self.offset(self.cur), |p| self.offset(p)), self.offset(self.cur));
        let at = self.offset(a);
        let removed = if a == b {
            String::new()
        } else if a.line == b.line {
            self.lines[a.line][a.col..b.col].to_string()
        } else {
            let t = self.text();
            t[at..self.offset(b)].to_string()
        };
        let end = self.splice(a, b, s, m);
        self.cur = end;
        self.anchor = None;
        self.goal_x = None;
        let after = self.offset(end);
        self.redo.clear();
        let now = Instant::now();
        if let Some(last) = self.undo.last_mut() {
            let recent = now.duration_since(last.time) < UNDO_PAUSE;
            let merged = recent
                && match (kind, last.kind) {
                    (Kind::Typing, Kind::Typing) => {
                        let word_end = s.starts_with(char::is_whitespace) && !last.inserted.ends_with(char::is_whitespace);
                        removed.is_empty() && last.at + last.inserted.len() == at && !word_end && !s.contains('\n')
                    }
                    (Kind::Backspace, Kind::Backspace) => s.is_empty() && at + removed.len() == last.at && last.inserted.is_empty(),
                    (Kind::Delete, Kind::Delete) => s.is_empty() && at == last.at && last.inserted.is_empty(),
                    _ => false,
                };
            if merged {
                match kind {
                    Kind::Typing => last.inserted.push_str(s),
                    Kind::Backspace => {
                        last.removed.insert_str(0, &removed);
                        last.at = at;
                    }
                    _ => last.removed.push_str(&removed),
                }
                last.after = after;
                last.time = now;
                self.reveal(m);
                return;
            }
        }
        self.undo.push(Edit { at, removed, inserted: s.to_string(), before, after, kind, time: now });
        if self.undo.len() > UNDO_MAX {
            self.undo.remove(0);
        }
        self.reveal(m);
    }

    /// Inserts `s` at the cursor, replacing the selection (typing, paste).
    pub fn insert(&mut self, s: &str, m: &impl Metrics) -> bool {
        if self.read_only {
            return false;
        }
        let s = s.replace("\r\n", "\n");
        let mut s = if self.style.single_line { s.replace('\n', " ") } else { s };
        let (a, b) = self.selection().unwrap_or((self.cur, self.cur));
        if self.max_len > 0 {
            let replaced = if a == b { 0 } else { self.text()[self.offset(a)..self.offset(b)].chars().count() };
            let room = self.max_len.saturating_sub(self.char_count() - replaced);
            if let Some((cut, _)) = s.char_indices().nth(room) {
                s.truncate(cut);
            }
        }
        if s.is_empty() && a == b {
            return false;
        }
        let kind = if s.chars().count() == 1 && a == b { Kind::Typing } else { Kind::Other };
        self.edit(a, b, &s, kind, m);
        true
    }

    /// Replaces text offsets `start..end` with `s` as one undo step; the cursor goes
    /// after it.
    pub fn replace_range(&mut self, start: usize, end: usize, s: &str, m: &impl Metrics) {
        let (a, b) = (self.pos_of(start), self.pos_of(end.max(start)));
        self.edit(a, b, s, Kind::Other, m);
    }

    /// Makes the text `value` with the selection `sel` (text offsets), changing only
    /// the span that differs, as one undo step. For formatting helpers that work on
    /// the whole text.
    pub fn apply(&mut self, value: &str, sel: (usize, usize), m: &impl Metrics) {
        let cur = self.text();
        if cur != value {
            let (ca, va) = (cur.as_bytes(), value.as_bytes());
            let mut p = 0;
            while p < ca.len() && p < va.len() && ca[p] == va[p] {
                p += 1;
            }
            let mut s = 0;
            while s < ca.len() - p && s < va.len() - p && ca[ca.len() - 1 - s] == va[va.len() - 1 - s] {
                s += 1;
            }
            // Back to char boundaries in both texts.
            while !(cur.is_char_boundary(p) && value.is_char_boundary(p)) {
                p -= 1;
            }
            while !(cur.is_char_boundary(cur.len() - s) && value.is_char_boundary(value.len() - s)) {
                s -= 1;
            }
            self.replace_range(p, cur.len() - s, &value[p..value.len() - s], m);
        }
        self.set_selection_offsets(sel.0, sel.1, m);
    }

    fn delete_selection(&mut self, m: &impl Metrics) -> bool {
        match self.selection() {
            Some((a, b)) => {
                self.edit(a, b, "", Kind::Other, m);
                true
            }
            None => false,
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn undo(&mut self, m: &impl Metrics) -> bool {
        let Some(e) = self.undo.pop() else { return false };
        let (a, b) = (self.pos_of(e.at), self.pos_of(e.at + e.inserted.len()));
        self.splice(a, b, &e.removed, m);
        let (an, c) = (self.pos_of(e.before.0), self.pos_of(e.before.1));
        self.cur = c;
        self.anchor = (an != c).then_some(an);
        self.goal_x = None;
        self.redo.push(e);
        self.damage_rows(0, u32::MAX);
        self.reveal(m);
        true
    }

    pub fn redo(&mut self, m: &impl Metrics) -> bool {
        let Some(mut e) = self.redo.pop() else { return false };
        let (a, b) = (self.pos_of(e.at), self.pos_of(e.at + e.removed.len()));
        self.splice(a, b, &e.inserted, m);
        self.cur = self.pos_of(e.after);
        self.anchor = None;
        self.goal_x = None;
        // A redone step never merges with new typing.
        e.time = Instant::now() - UNDO_PAUSE;
        self.undo.push(e);
        self.damage_rows(0, u32::MAX);
        self.reveal(m);
        true
    }

    // ---------- Moves ----------

    fn left_of(&self, p: Pos, word: bool) -> Pos {
        if p.col == 0 {
            return if p.line == 0 { p } else { Pos { line: p.line - 1, col: self.lines[p.line - 1].len() } };
        }
        let s = &self.lines[p.line];
        if !word {
            return Pos { line: p.line, col: prev_boundary(s, p.col) };
        }
        let mut i = p.col;
        // Skip spaces and punctuation, then the word.
        while i > 0 {
            let j = prev_boundary(s, i);
            if word_char(s[j..i].chars().next().unwrap_or(' ')) {
                break;
            }
            i = j;
        }
        while i > 0 {
            let j = prev_boundary(s, i);
            if !word_char(s[j..i].chars().next().unwrap_or(' ')) {
                break;
            }
            i = j;
        }
        Pos { line: p.line, col: i }
    }

    fn right_of(&self, p: Pos, word: bool) -> Pos {
        let s = &self.lines[p.line];
        if p.col >= s.len() {
            return if p.line + 1 >= self.lines.len() { p } else { Pos { line: p.line + 1, col: 0 } };
        }
        if !word {
            return Pos { line: p.line, col: next_boundary(s, p.col) };
        }
        let mut i = p.col;
        while i < s.len() && !s[i..].chars().next().is_some_and(word_char) {
            i = next_boundary(s, i);
        }
        while i < s.len() && s[i..].chars().next().is_some_and(word_char) {
            i = next_boundary(s, i);
        }
        Pos { line: p.line, col: i }
    }

    /// The word around `p` (for a double click).
    fn word_at(&self, p: Pos) -> (Pos, Pos) {
        let s = &self.lines[p.line];
        let is_word = |i: usize| s[i..].chars().next().is_some_and(word_char);
        let at = if p.col < s.len() && is_word(p.col) {
            p.col
        } else if p.col > 0 && is_word(prev_boundary(s, p.col)) {
            prev_boundary(s, p.col)
        } else {
            return (p, Pos { line: p.line, col: if p.col < s.len() { next_boundary(s, p.col) } else { p.col } });
        };
        let mut a = at;
        while a > 0 && is_word(prev_boundary(s, a)) {
            a = prev_boundary(s, a);
        }
        let mut b = at;
        while b < s.len() && is_word(b) {
            b = next_boundary(s, b);
        }
        (Pos { line: p.line, col: a }, Pos { line: p.line, col: b })
    }

    /// Moves `rows` visual rows up (negative) or down, keeping the x of the run.
    fn vertical(&mut self, rows: i64, m: &impl Metrics) -> Pos {
        let x = match self.goal_x {
            Some(x) => x,
            None => {
                let x = self.x_in_row(self.cur, m);
                self.goal_x = Some(x);
                x
            }
        };
        let row = self.global_row(self.cur) as i64 + rows;
        if row < 0 {
            return Pos::default();
        }
        if row >= self.rows() as i64 {
            let last = self.lines.len() - 1;
            return Pos { line: last, col: self.lines[last].len() };
        }
        let (line, k) = self.line_of_row(row as u32);
        Pos { line, col: self.col_at_x(line, k, x, m) }
    }

    /// Puts the cursor at `to`, extending the selection with Shift.
    fn go(&mut self, to: Pos, shift: bool, m: &impl Metrics) {
        let before = self.sel_rows();
        if shift {
            if self.anchor.is_none() {
                self.anchor = Some(self.cur);
            }
        } else {
            self.anchor = None;
        }
        self.cur = to;
        if self.anchor == Some(self.cur) {
            self.anchor = None;
        }
        self.moved(before, m);
    }

    // ---------- Keys ----------

    /// Handles a key press.
    pub fn key(&mut self, k: Key, m: &impl Metrics) -> TaEvent {
        let (ctrl, shift) = (k.ctrl, k.shift);
        if ctrl && !k.alt {
            match k.letter.map(|c| c.to_ascii_lowercase()) {
                Some('a') => {
                    self.select_all(m);
                    return TaEvent::Moved;
                }
                Some('c') => return self.selected_text().map_or(TaEvent::Moved, TaEvent::Copy),
                Some('x') if !self.read_only => {
                    let Some(t) = self.selected_text() else { return TaEvent::Moved };
                    self.delete_selection(m);
                    return TaEvent::Cut(t);
                }
                Some('v') if !self.read_only => return TaEvent::Paste,
                Some('z') if !self.read_only => {
                    let done = if shift { self.redo(m) } else { self.undo(m) };
                    return if done { TaEvent::Changed } else { TaEvent::Moved };
                }
                Some('y') if !self.read_only => return if self.redo(m) { TaEvent::Changed } else { TaEvent::Moved },
                _ => {}
            }
        }
        let vertical = matches!(k.code, code::UP | code::DOWN | code::PAGE_UP | code::PAGE_DOWN);
        if !vertical {
            self.goal_x = None;
        }
        let page = ((self.rect.3 / self.style.row_h()) as i64 - 1).max(1);
        match k.code {
            code::LEFT => {
                let to = match self.selection() {
                    Some((a, _)) if !shift => a,
                    _ => self.left_of(self.cur, ctrl),
                };
                self.go(to, shift, m);
            }
            code::RIGHT => {
                let to = match self.selection() {
                    Some((_, b)) if !shift => b,
                    _ => self.right_of(self.cur, ctrl),
                };
                self.go(to, shift, m);
            }
            code::UP | code::DOWN | code::PAGE_UP | code::PAGE_DOWN if self.style.single_line => return TaEvent::Ignored,
            code::UP => {
                let to = self.vertical(-1, m);
                self.go(to, shift, m);
            }
            code::DOWN => {
                let to = self.vertical(1, m);
                self.go(to, shift, m);
            }
            code::PAGE_UP => {
                let to = self.vertical(-page, m);
                self.go(to, shift, m);
            }
            code::PAGE_DOWN => {
                let to = self.vertical(page, m);
                self.go(to, shift, m);
            }
            code::HOME => {
                let to = if ctrl {
                    Pos::default()
                } else {
                    let (a, _) = self.row_range(self.cur.line, self.row_in_line(self.cur));
                    Pos { line: self.cur.line, col: a }
                };
                self.go(to, shift, m);
            }
            code::END => {
                let to = if ctrl {
                    let last = self.lines.len() - 1;
                    Pos { line: last, col: self.lines[last].len() }
                } else {
                    let k = self.row_in_line(self.cur);
                    let (a, b) = self.row_range(self.cur.line, k);
                    // A wrapped row ends before its last character (the next row starts there).
                    let col = if k < self.wraps[self.cur.line].breaks.len() && b > a { prev_boundary(&self.lines[self.cur.line], b) } else { b };
                    Pos { line: self.cur.line, col }
                };
                self.go(to, shift, m);
            }
            code::BACKSPACE if !self.read_only => {
                if !self.delete_selection(m) {
                    if self.cur == Pos::default() {
                        return TaEvent::Moved;
                    }
                    let from = self.left_of(self.cur, ctrl);
                    self.edit(from, self.cur, "", Kind::Backspace, m);
                }
                return TaEvent::Changed;
            }
            code::DELETE if !self.read_only => {
                if !self.delete_selection(m) {
                    let to = self.right_of(self.cur, ctrl);
                    if to == self.cur {
                        return TaEvent::Moved;
                    }
                    self.edit(self.cur, to, "", Kind::Delete, m);
                }
                return TaEvent::Changed;
            }
            code::ENTER if ctrl && self.ctrl_enter_submits => return TaEvent::Submit,
            code::ENTER if !self.read_only && !self.style.single_line => {
                return if self.insert("\n", m) { TaEvent::Changed } else { TaEvent::Moved };
            }
            code::ENTER | code::TAB | code::ESC => return TaEvent::Ignored,
            code::BACKSPACE | code::DELETE => return TaEvent::Moved,
            _ => match k.text() {
                Some(c) if !k.alt && !ctrl => {
                    if self.read_only {
                        return TaEvent::Moved;
                    }
                    let mut b = [0u8; 4];
                    return if self.insert(c.encode_utf8(&mut b), m) { TaEvent::Changed } else { TaEvent::Moved };
                }
                _ => return TaEvent::Ignored,
            },
        }
        TaEvent::Moved
    }

    // ---------- Mouse ----------

    /// A button press at (x, y): places the cursor (Shift extends the selection), a
    /// double click selects a word, a triple click the line. Starts a drag.
    pub fn press(&mut self, x: f32, y: f32, shift: bool, m: &impl Metrics) {
        let now = Instant::now();
        let clicks = match self.last_click {
            Some((t, px, py, n)) if now.duration_since(t) < Duration::from_millis(400) && (px - x).abs() < 4.0 && (py - y).abs() < 4.0 => n % 3 + 1,
            _ => 1,
        };
        self.last_click = Some((now, x, y, clicks));
        let p = self.pos_at(x, y, m);
        let before = self.sel_rows();
        self.goal_x = None;
        match clicks {
            2 => {
                let (a, b) = self.word_at(p);
                self.anchor = Some(a);
                self.cur = b;
            }
            3 => {
                self.anchor = Some(Pos { line: p.line, col: 0 });
                self.cur = if p.line + 1 < self.lines.len() { Pos { line: p.line + 1, col: 0 } } else { Pos { line: p.line, col: self.lines[p.line].len() } };
            }
            _ => {
                if shift {
                    if self.anchor.is_none() {
                        self.anchor = Some(self.cur);
                    }
                } else {
                    self.anchor = Some(p);
                }
                self.cur = p;
            }
        }
        if self.anchor == Some(self.cur) && clicks == 1 && !shift {
            // Keep the anchor for a drag; an empty selection paints nothing.
        }
        self.dragging = true;
        self.moved(before, m);
    }

    /// The pointer moved with the button held: extends the selection, scrolling
    /// when it leaves the area. True when something changed.
    pub fn drag(&mut self, x: f32, y: f32, m: &impl Metrics) -> bool {
        if !self.dragging {
            return false;
        }
        let r = self.rect;
        if !self.style.single_line {
            if y < r.1 {
                self.scroll_by(-self.style.row_h());
            } else if y > r.1 + r.3 {
                self.scroll_by(self.style.row_h());
            }
        }
        let p = self.pos_at(x, y.clamp(r.1, (r.1 + r.3 - 1.0).max(r.1)), m);
        if p == self.cur {
            return false;
        }
        let before = self.sel_rows();
        if self.anchor.is_none() {
            self.anchor = Some(self.cur);
        }
        self.cur = p;
        self.moved(before, m);
        true
    }

    /// The button was released.
    pub fn release(&mut self) {
        self.dragging = false;
        if self.anchor == Some(self.cur) {
            self.anchor = None;
        }
    }

    pub fn dragging(&self) -> bool {
        self.dragging
    }

    // ---------- Painting ----------

    /// Draws the text, the selection, the cursor (when focused) and the scrollbar
    /// inside the area; `placeholder` when the text is empty. No background unless
    /// [`TaStyle::framed`].
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, placeholder: &str) {
        let r = self.rect;
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        access::add(cv, r, || Info::new(if self.style.single_line { Role::Field } else { Role::Text }, placeholder).on(self.focused));
        let focused = self.focused && !access::elsewhere();
        let th = theme::current();
        let st = self.style;
        if st.framed {
            let radius = th.num("style.control_radius").min(r.3 / 2.0);
            crate::field::frame(cv, r, radius, focused);
        }
        let fg = self.color.unwrap_or_else(|| th.color("palette.text"));
        let sel_c = th.color("control.selection");
        let cur_c = th.color("control.cursor");
        let off = self.scroll.offset();
        let x0 = r.0 + st.pad.0 - self.hscroll;
        let base_dy = (st.row_h() / 2.0 + st.size * 0.36).round();
        let sel = self.selection();
        let show_cursor = focused;
        let mut body = |cv: &mut Canvas| {
            if self.is_empty() {
                let y = r.1 + st.pad.1 - off;
                let muted = th.color("palette.muted");
                if st.single_line {
                    text.draw_fit(cv, placeholder, x0, y + base_dy, st.size, st.weight, muted, r.2 - 2.0 * st.pad.0);
                } else {
                    draw_wrapped(cv, text, placeholder, x0, y + base_dy, r.2 - 2.0 * st.pad.0, st, muted);
                }
            }
            let total = self.rows();
            let first = (((off - st.pad.1) / st.row_h()).floor().max(0.0) as u32).min(total.saturating_sub(1));
            let (mut line, mut k) = self.line_of_row(first);
            let mut row = first;
            while row < total {
                let y = r.1 + st.pad.1 + row as f32 * st.row_h() - off;
                if y > r.1 + r.3 {
                    break;
                }
                if cv.visible(r.0, y, r.2, st.row_h()) {
                    let (a, b) = self.row_range(line, k);
                    let s = &self.lines[line];
                    if let Some((sa, sb)) = sel {
                        if line >= sa.line && line <= sb.line {
                            let from = if line == sa.line { sa.col.max(a) } else { a };
                            let to = if line == sb.line { sb.col.min(b) } else { b };
                            let last_row = k == self.wraps[line].breaks.len();
                            let newline = line < sb.line && last_row;
                            if from <= to && (from < to || newline) && !(line == sb.line && sb.col < a) && !(line == sa.line && sa.col > b) {
                                let w = |t: &str| -> f32 { text.width(t, st.size, st.weight) };
                                let sx = x0 + w(&s[a..from]);
                                let mut sw = w(&s[from..to]);
                                if newline {
                                    sw += st.size * 0.4;
                                }
                                fill_rect(cv, sx, y, sw, st.row_h(), sel_c);
                            }
                        }
                    }
                    text.draw(cv, &s[a..b], x0, y + base_dy, st.size, st.weight, fg);
                }
                row += 1;
                k += 1;
                if k > self.wraps[line].breaks.len() {
                    line += 1;
                    k = 0;
                    if line >= self.lines.len() {
                        break;
                    }
                }
            }
            if show_cursor {
                let cy = r.1 + st.pad.1 + self.global_row(self.cur) as f32 * st.row_h() - off;
                let (a, _) = self.row_range(self.cur.line, self.row_in_line(self.cur));
                let cx = text.width(&self.lines[self.cur.line][a..self.cur.col.max(a)], st.size, st.weight);
                let pad = (st.row_h() - st.size * 1.25).max(0.0) / 2.0;
                fill_rect(cv, (x0 + cx).round() - 0.5, cy + pad, 1.5, st.row_h() - 2.0 * pad, cur_c);
            }
        };
        // A repaint inside the area (typing) cannot spill out of it: draw straight
        // on the canvas. Otherwise rows cut by the edges need a clipped layer.
        let c = cv.clip();
        if c.0 >= r.0 && c.1 >= r.1 && c.0 + c.2 <= r.0 + r.2 && c.1 + c.3 <= r.1 + r.3 {
            body(cv);
        } else {
            clipped(cv, r, body);
        }
        if !st.single_line {
            self.scroll.pane(cv, r);
            self.scroll.paint_bar(cv, r);
        }
    }
}

/// Greedy word wrap of `s` at width `w`: fills `breaks` with the byte offsets where
/// rows after the first start. A word longer than a row is cut by characters.
fn wrap_line(s: &str, w: f32, breaks: &mut Vec<u32>, adv: impl Fn(&str) -> f32) {
    breaks.clear();
    if !w.is_finite() {
        return;
    }
    let mut x = 0.0f32;
    let mut row_start = 0usize;
    // Where the current row could break: after the last space, and the width there.
    let mut last_space: Option<(usize, f32)> = None;
    for (i, c) in emoji::pieces(s) {
        let cw = adv(c);
        if c == " " {
            // Spaces may hang past the edge.
            x += cw;
            last_space = Some((i + 1, x));
            continue;
        }
        if x + cw > w && i > row_start {
            match last_space.filter(|(b, _)| *b > row_start) {
                Some((b, at)) => {
                    breaks.push(b as u32);
                    row_start = b;
                    x -= at;
                }
                None => {
                    breaks.push(i as u32);
                    row_start = i;
                    x = 0.0;
                }
            }
            last_space = None;
        }
        x += cw;
    }
}

/// Draws `s` wrapped at width `w` from baseline `y`, with no allocation.
#[allow(clippy::too_many_arguments)]
fn draw_wrapped(cv: &mut Canvas, text: &mut Text, s: &str, x: f32, mut y: f32, w: f32, st: TaStyle, color: Color) {
    let mut breaks = [0usize; 8];
    let mut n = 0;
    let mut xx = 0.0;
    let mut start = 0;
    let mut space: Option<(usize, f32)> = None;
    for (i, c) in emoji::pieces(s) {
        let cw = text.piece(c, st.size, st.weight);
        if c == " " {
            xx += cw;
            space = Some((i + 1, xx));
            continue;
        }
        if xx + cw > w && i > start && n < breaks.len() {
            let (b, at) = space.filter(|(b, _)| *b > start).unwrap_or((i, xx));
            breaks[n] = b;
            n += 1;
            start = b;
            xx -= at;
            space = None;
        }
        xx += cw;
    }
    let mut a = 0;
    for &b in breaks[..n].iter().chain(std::iter::once(&s.len())) {
        text.draw(cv, &s[a..b], x, y, st.size, st.weight, color);
        y += st.row_h();
        a = b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character is 10 px wide.
    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _c: char, _size: f32, _w: Weight) -> f32 {
            10.0
        }
    }

    fn key(code: u32, ch: Option<char>) -> Key {
        Key { code, ch, letter: ch.filter(char::is_ascii), ctrl: false, shift: false, alt: false }
    }

    fn ctrl(c: char) -> Key {
        Key { code: 0, ch: None, letter: Some(c), ctrl: true, shift: false, alt: false }
    }

    fn shift(code: u32) -> Key {
        Key { code, ch: None, letter: None, ctrl: false, shift: true, alt: false }
    }

    fn area(text: &str, w: f32) -> TextArea {
        let mut ta = TextArea::new(TaStyle { size: 10.0, line_h: 10.0, ..TaStyle::default() });
        ta.set_rect((0.0, 0.0, w, 50.0), &Fixed);
        ta.set_text(text, &Fixed);
        ta
    }

    fn typ(ta: &mut TextArea, s: &str) {
        for c in s.chars() {
            ta.key(key(0, Some(c)), &Fixed);
        }
    }

    #[test]
    fn wraps_at_spaces_and_cuts_long_words() {
        let mut b = Vec::new();
        wrap_line("aaa bbb ccc", 55.0, &mut b, |_| 10.0);
        assert_eq!(b, vec![4, 8]);
        wrap_line("abcdefghij", 35.0, &mut b, |_| 10.0);
        assert_eq!(b, vec![3, 6, 9]);
        wrap_line("short", 100.0, &mut b, |_| 10.0);
        assert!(b.is_empty());
    }

    #[test]
    fn typing_with_accents_and_newlines() {
        let mut ta = area("", 200.0);
        typ(&mut ta, "però è");
        ta.key(key(code::ENTER, None), &Fixed);
        typ(&mut ta, "già");
        assert_eq!(ta.text(), "però è\ngià");
        assert_eq!(ta.cursor(), Pos { line: 1, col: "già".len() });
        ta.key(key(code::BACKSPACE, None), &Fixed);
        assert_eq!(ta.text(), "però è\ngi");
        ta.key(key(code::HOME, None), &Fixed);
        ta.key(key(code::BACKSPACE, None), &Fixed);
        assert_eq!(ta.text(), "però ègi");
        assert_eq!(ta.cursor(), Pos { line: 0, col: "però è".len() });
        ta.key(key(code::DELETE, None), &Fixed);
        assert_eq!(ta.text(), "però èi");
    }

    #[test]
    fn a_joined_emoji_is_one_step_and_one_deletion() {
        let mut ta = area("a👩‍👩‍👧🇮🇹b", 200.0);
        ta.key(key(code::HOME, None), &Fixed);
        for col in [1, "a👩‍👩‍👧".len(), "a👩‍👩‍👧🇮🇹".len()] {
            ta.key(key(code::RIGHT, None), &Fixed);
            assert_eq!(ta.cursor().col, col);
        }
        ta.key(key(code::BACKSPACE, None), &Fixed);
        assert_eq!(ta.text(), "a👩‍👩‍👧b");
        ta.key(key(code::LEFT, None), &Fixed);
        ta.key(key(code::DELETE, None), &Fixed);
        assert_eq!(ta.text(), "ab");
    }

    #[test]
    fn cursor_moves() {
        let mut ta = area("uno due\ntre", 200.0);
        ta.key(key(code::END, None), &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 0, col: 7 });
        ta.key(key(code::RIGHT, None), &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 1, col: 0 });
        ta.key(key(code::LEFT, None), &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 0, col: 7 });
        // Up and down keep the column, clamped to shorter lines.
        ta.key(key(code::DOWN, None), &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 1, col: 3 });
        ta.key(key(code::UP, None), &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 0, col: 7 });
        // Word moves.
        let k = Key { ctrl: true, ..key(code::LEFT, None) };
        ta.key(k, &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 0, col: 4 });
        ta.key(k, &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 0, col: 0 });
        let k = Key { ctrl: true, ..key(code::END, None) };
        ta.key(k, &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 1, col: 3 });
    }

    #[test]
    fn moves_by_wrapped_rows() {
        // 5 characters per row.
        let mut ta = area("aaaa bbbb cccc", 50.0);
        assert_eq!(ta.rows(), 3);
        ta.key(key(code::DOWN, None), &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 0, col: 5 });
        ta.key(key(code::END, None), &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 0, col: 9 });
        ta.key(key(code::DOWN, None), &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 0, col: 14 });
    }

    #[test]
    fn selection_with_shift_and_replace() {
        let mut ta = area("hello world", 300.0);
        ta.key(shift(code::RIGHT), &Fixed);
        ta.key(shift(code::RIGHT), &Fixed);
        assert_eq!(ta.selected_text().as_deref(), Some("he"));
        typ(&mut ta, "J");
        assert_eq!(ta.text(), "Jllo world");
        ta.key(ctrl('a'), &Fixed);
        assert_eq!(ta.selection_offsets(), (0, 10));
        assert_eq!(ta.key(ctrl('c'), &Fixed), TaEvent::Copy("Jllo world".into()));
        assert_eq!(ta.key(ctrl('x'), &Fixed), TaEvent::Cut("Jllo world".into()));
        assert!(ta.is_empty());
        assert_eq!(ta.key(ctrl('v'), &Fixed), TaEvent::Paste);
        ta.insert("a\r\nb", &Fixed);
        assert_eq!(ta.text(), "a\nb");
        // Left collapses a selection to its start.
        ta.key(shift(code::LEFT), &Fixed);
        ta.key(shift(code::LEFT), &Fixed);
        ta.key(key(code::LEFT, None), &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 0, col: 1 });
        assert!(ta.selection().is_none());
    }

    #[test]
    fn mouse_selection() {
        let mut ta = area("abc def\nghi", 300.0);
        ta.press(15.0, 5.0, false, &Fixed);
        assert_eq!(ta.cursor(), Pos { line: 0, col: 2 });
        ta.drag(24.0, 15.0, &Fixed);
        ta.release();
        assert_eq!(ta.selected_text().as_deref(), Some("c def\ngh"));
        ta.press(45.0, 5.0, false, &Fixed);
        ta.release();
        ta.press(45.0, 5.0, false, &Fixed);
        ta.release();
        assert_eq!(ta.selected_text().as_deref(), Some("def"));
    }

    #[test]
    fn undo_and_redo() {
        let mut ta = area("", 300.0);
        typ(&mut ta, "one two");
        assert_eq!(ta.text(), "one two");
        // Typing groups by word.
        ta.key(ctrl('z'), &Fixed);
        assert_eq!(ta.text(), "one");
        ta.key(ctrl('z'), &Fixed);
        assert_eq!(ta.text(), "");
        ta.key(ctrl('y'), &Fixed);
        assert_eq!(ta.text(), "one");
        ta.key(Key { shift: true, ..ctrl('z') }, &Fixed);
        assert_eq!(ta.text(), "one two");
        // Backspaces group too, and undo puts back the cursor.
        ta.key(key(code::BACKSPACE, None), &Fixed);
        ta.key(key(code::BACKSPACE, None), &Fixed);
        assert_eq!(ta.text(), "one t");
        ta.key(ctrl('z'), &Fixed);
        assert_eq!(ta.text(), "one two");
        assert_eq!(ta.cursor(), Pos { line: 0, col: 7 });
        // A multi-line replacement is one step.
        ta.key(ctrl('a'), &Fixed);
        ta.insert("x\ny\nz", &Fixed);
        assert_eq!(ta.line_count(), 3);
        ta.key(ctrl('z'), &Fixed);
        assert_eq!(ta.text(), "one two");
        assert_eq!(ta.selection_offsets(), (0, 7));
    }

    #[test]
    fn apply_changes_only_the_difference() {
        let mut ta = area("- [ ] milk\n- [ ] eggs", 300.0);
        ta.apply("- [x] milk\n- [ ] eggs", (3, 3), &Fixed);
        assert_eq!(ta.text(), "- [x] milk\n- [ ] eggs");
        assert_eq!(ta.cursor(), Pos { line: 0, col: 3 });
        ta.key(ctrl('z'), &Fixed);
        assert_eq!(ta.text(), "- [ ] milk\n- [ ] eggs");
        ta.apply("città", (6, 6), &Fixed);
        assert_eq!(ta.text(), "città");
    }

    #[test]
    fn damage_is_the_edited_line() {
        let mut ta = area("one\ntwo\nthree", 300.0);
        ta.take_damage();
        ta.key(key(code::DOWN, None), &Fixed);
        // A move repaints the two rows it touches.
        assert_eq!(ta.take_damage(), Some((0.0, 0.0, 300.0, 20.0)));
        typ(&mut ta, "x");
        assert_eq!(ta.take_damage(), Some((0.0, 10.0, 300.0, 10.0)));
        // A new line changes the rows below.
        ta.key(key(code::ENTER, None), &Fixed);
        assert_eq!(ta.take_damage(), Some((0.0, 0.0, 300.0, 50.0)));
        assert_eq!(ta.take_damage(), None);
    }

    #[test]
    fn single_line_field() {
        let mut ta = TextArea::new(TaStyle { single_line: true, ..TaStyle::default() });
        ta.set_rect((0.0, 0.0, 50.0, 30.0), &Fixed);
        ta.set_text("a\nb", &Fixed);
        assert_eq!(ta.text(), "a b");
        assert_eq!(ta.key(key(code::ENTER, None), &Fixed), TaEvent::Ignored);
        ta.insert("x\ny", &Fixed);
        assert_eq!(ta.text(), "x ya b");
        assert_eq!(ta.rows(), 1);
        assert_eq!(ta.key(key(code::UP, None), &Fixed), TaEvent::Ignored);
    }

    #[test]
    fn length_limit_and_submit() {
        let mut ta = area("abc", 300.0);
        ta.max_len = 5;
        ta.key(key(code::END, None), &Fixed);
        typ(&mut ta, "defg");
        assert_eq!(ta.text(), "abcde");
        // A replaced selection makes room.
        ta.key(shift(code::LEFT), &Fixed);
        ta.insert("xyz", &Fixed);
        assert_eq!(ta.text(), "abcdx");
        let ctrl_enter = Key { ctrl: true, ..key(code::ENTER, None) };
        assert_eq!(ta.key(ctrl_enter, &Fixed), TaEvent::Moved);
        ta.max_len = 0;
        ta.ctrl_enter_submits = true;
        assert_eq!(ta.key(ctrl_enter, &Fixed), TaEvent::Submit);
        assert_eq!(ta.key(key(code::ENTER, None), &Fixed), TaEvent::Changed);
        assert_eq!(ta.text(), "abcdx\n");
    }

    #[test]
    fn height_keeps_a_minimum() {
        let mut ta = TextArea::new(TaStyle { size: 10.0, line_h: 10.0, pad: (5.0, 4.0), ..TaStyle::default() });
        ta.set_rect((0.0, 0.0, 60.0, 100.0), &Fixed);
        ta.set_text("one", &Fixed);
        assert_eq!(ta.height(3), 38.0);
        // Five characters a row: four rows.
        ta.set_text("aaaa bbbb cccc dddd", &Fixed);
        assert_eq!(ta.height(3), 48.0);
        let f = TaStyle::field(13.5);
        assert_eq!((f.line_h, f.pad, f.framed), (20.0, (10.0, 8.0), true));
    }

    #[test]
    fn read_only_ignores_edits() {
        let mut ta = area("keep", 300.0);
        ta.read_only = true;
        typ(&mut ta, "x");
        ta.key(key(code::BACKSPACE, None), &Fixed);
        assert_eq!(ta.text(), "keep");
        assert_eq!(ta.key(ctrl('v'), &Fixed), TaEvent::Ignored);
    }
}
