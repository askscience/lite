//! A code editor control: a line-number gutter, monospace text with syntax
//! spans and background marks drawn for the visible rows only, a cursor and
//! selection with the mouse and Shift, word moves, smart Home, auto-indent,
//! Tab and Shift+Tab on blocks, comment toggling, bracket matching, undo and
//! redo, horizontal scrolling or word wrap. LiteAura's Editor surface
//! (`plugins/editor/web/view.js`, which has no shared component).
//!
//! Built for large files on slow machines ([`buffer`]): the text is kept in
//! chunks of lines, so loading 5 MB is one pass and an edit touches one chunk;
//! a frame paints only the rows in the damaged area and asks the app's
//! [`Decor`] for the spans and marks of those rows only. Typing in a line
//! repaints that row. Word wrap needs every line measured, so, like LiteAura,
//! it is off for a big text ([`BIG_LINES`], [`BIG_BYTES`]).
//!
//! The app owns the clipboard and the keyboard focus: [`CodeView::key`]
//! answers [`CodeEvent::Copy`], [`CodeEvent::Cut`] (already removed) and
//! [`CodeEvent::Paste`] (the app calls [`CodeView::insert`]). After any change
//! [`CodeView::take_edit`] says from which line the text changed (to restart
//! highlighting there) and [`CodeView::take_damage`] what to repaint.
//!
//! ```ignore
//! let mut v = CodeView::new(14.0);
//! v.set_rect((0.0, 40.0, w, h - 40.0), &text);
//! v.set_text(&content, &text);
//! match v.key(key, &text) {
//!     CodeEvent::Changed => { if let Some(line) = v.take_edit() { highlighter.invalidate(line) } }
//!     CodeEvent::Copy(s) | CodeEvent::Cut(s) => clipboard.set(s),
//!     CodeEvent::Paste => paste(),
//!     _ => {}
//! }
//! v.mark(cx, id);
//! v.paint(cv, &mut text, &mut highlighter, &styles);
//! ```

pub mod buffer;
pub mod edit;
pub mod highlight;
pub mod syntax;

use std::time::{Duration, Instant};

use resvg::tiny_skia::Color;

pub use buffer::{Buffer, Pos};
pub use edit::{Comment, IndentRules};

use crate::access::{self, Info, Role};
use crate::canvas::{clipped, fill_rect, fill_rrect, Canvas};
use crate::emoji;
use crate::geom::R;
use crate::keys::{code, Key};
use crate::scroll::Scroll;
use crate::text::{Metrics, Text, Weight};
use crate::theme::{self, Entry};

/// A text with more lines than this is big: no word wrap.
pub const BIG_LINES: usize = 4000;
/// A text longer than this (bytes) is big: no word wrap.
pub const BIG_BYTES: usize = 250_000;
/// The farthest a bracket match is looked for, in bytes.
pub const BRACKET_LIMIT: usize = 200_000;

/// The control's theme keys (LiteAura's `--editor-*` colors).
pub const THEME: &[Entry] = &[
    Entry::color("code.line", "@text/9%"),
    Entry::color("code.current", "@text/5%"),
    Entry::color("code.selection", "@accent/28%"),
    Entry::color("code.match", "#d9a400/30%"),
    Entry::color("code.match_current", "#d9a400/60%"),
    Entry::color("code.flash", "#2f9e5f/22%"),
    Entry::color("code.bracket", "@accent/14%"),
    Entry::color("code.bracket_edge", "@accent/70%"),
];

fn register_theme() {
    thread_local!(static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    DONE.with(|d| {
        if !d.replace(true) {
            theme::register(THEME);
        }
    });
}

/// A syntax span of a line: bytes `a..b` drawn in style `style` (an index into
/// the styles the app passes to [`CodeView::paint`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Span {
    pub a: u32,
    pub b: u32,
    pub style: u8,
}

/// A background mark on a line (a search match): bytes `a..b`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark {
    pub a: u32,
    pub b: u32,
    pub color: Color,
}

/// How a span style draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpanStyle {
    pub color: Color,
    /// `Weight::Mono` or `Weight::MonoBold`.
    pub weight: Weight,
    /// A background under the span (a diff's added and removed lines).
    pub bg: Option<Color>,
    pub underline: bool,
}

/// What the app adds to the rows being painted. Only rows in the damaged area
/// are asked for.
pub trait Decor {
    /// The syntax spans of line `line`, sorted and not overlapping.
    fn spans(&mut self, _buf: &Buffer, _line: usize, _out: &mut Vec<Span>) {}
    /// Background marks on line `line` (search matches).
    fn marks(&mut self, _buf: &Buffer, _line: usize, _out: &mut Vec<Mark>) {}
    /// A background for the whole row of line `line` (a flash after an outside change).
    fn line_bg(&self, _line: usize) -> Option<Color> {
        None
    }
}

/// No decoration: plain text.
pub struct Plain;
impl Decor for Plain {}

/// What a key or a mouse action did.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum CodeEvent {
    /// The text changed.
    Changed,
    /// Only the cursor or the selection moved.
    Moved,
    /// Ctrl+C with a selection: put this on the clipboard.
    Copy(String),
    /// Ctrl+X: the selection was removed; put it on the clipboard.
    Cut(String),
    /// Ctrl+V: the app reads the clipboard and calls [`CodeView::insert`].
    Paste,
    /// The control does not use this key.
    Ignored,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Typing,
    Backspace,
    Delete,
    Other,
}

/// One undoable change: at byte `at`, `removed` became `inserted`.
#[derive(Clone, Debug)]
struct Step {
    at: usize,
    removed: String,
    inserted: String,
    /// Selection (anchor, cursor) before and after, as offsets.
    before: (usize, usize),
    after: (usize, usize),
    kind: Kind,
    time: Instant,
    id: u64,
    /// Saved after this step: later typing does not merge into it.
    sealed: bool,
}

const UNDO_MAX: usize = 1000;
/// Undo keeps at most this many bytes of removed and inserted text.
const UNDO_BYTES: usize = 32 * 1024 * 1024;
const UNDO_PAUSE: Duration = Duration::from_millis(1200);

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_boundary(s: &str, i: usize) -> usize {
    crate::emoji::prev(s, i)
}

fn next_boundary(s: &str, i: usize) -> usize {
    crate::emoji::next(s, i)
}

/// The scroll position to bring into view.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reveal {
    No,
    /// The least scroll that shows it.
    Near,
    /// In the middle of the view when it is far.
    Center,
}

pub struct CodeView {
    buf: Buffer,
    cur: Pos,
    anchor: Option<Pos>,
    goal_x: Option<f32>,
    size: f32,
    line_h: f32,
    pad: f32,
    /// Spaces a tab stands for.
    pub tab_width: usize,
    /// What Tab inserts and indent adds: a tab or spaces.
    pub indent_unit: &'static str,
    /// The comment syntax for the toggle; `None`: Ctrl+/ does nothing.
    pub comment: Option<Comment>,
    pub indent_rules: IndentRules,
    pub focused: bool,
    /// Only shown, never typed in: the cursor's line does not stand out.
    pub viewer: bool,
    /// The narrow gutter of LiteAura's phone layout.
    pub compact: bool,
    wrap_pref: bool,
    wrap: bool,
    /// Word wrap only: where each line's rows after the first start, and the
    /// first row of each line (one more entry: the row count).
    breaks: Vec<Vec<u32>>,
    row_start: Vec<u32>,
    rect: R,
    gutter_w: f32,
    digits: usize,
    cw: f32,
    scroll: Scroll,
    /// It scrolled since the last mark: its pixels may only have to move.
    went: bool,
    hscroll: f32,
    undo: Vec<Step>,
    redo: Vec<Step>,
    undo_bytes: usize,
    next_id: u64,
    saved_id: u64,
    /// The last step dropped from the start of the undo list, which cannot be taken back.
    base_id: u64,
    damage: Option<R>,
    edited: Option<usize>,
    rev: u64,
    dragging: bool,
    last_click: Option<(Instant, f32, f32, u8)>,
    bracket: Option<(Pos, Option<Pos>)>,
    spans: Vec<Span>,
    marks: Vec<Mark>,
    /// A reveal asked for before the view had a size: done by `set_rect`.
    reveal_later: bool,
}

impl CodeView {
    /// An empty editor with text size `size` (LiteAura's default is 14).
    pub fn new(size: f32) -> CodeView {
        register_theme();
        let mut v = CodeView {
            buf: Buffer::default(),
            cur: Pos::default(),
            anchor: None,
            goal_x: None,
            size,
            line_h: 0.0,
            pad: 0.0,
            tab_width: 4,
            indent_unit: "    ",
            comment: None,
            indent_rules: IndentRules::default(),
            focused: false,
            viewer: false,
            compact: false,
            wrap_pref: false,
            wrap: false,
            breaks: Vec::new(),
            row_start: Vec::new(),
            rect: (0.0, 0.0, 0.0, 0.0),
            gutter_w: 0.0,
            digits: 2,
            cw: 0.0,
            scroll: Scroll::default(),
            went: false,
            hscroll: 0.0,
            undo: Vec::new(),
            redo: Vec::new(),
            undo_bytes: 0,
            next_id: 1,
            saved_id: 0,
            base_id: 0,
            damage: None,
            edited: None,
            rev: 0,
            dragging: false,
            reveal_later: false,
            last_click: None,
            bracket: None,
            spans: Vec::new(),
            marks: Vec::new(),
        };
        v.set_metrics_size(size);
        v
    }

    fn set_metrics_size(&mut self, size: f32) {
        let shown = theme::text_size(size);
        self.size = size;
        self.line_h = (shown * 1.55).round();
        self.pad = (shown * 0.7).round();
    }

    // ---------- Text ----------

    pub fn buffer(&self) -> &Buffer {
        &self.buf
    }

    /// The whole text (a copy).
    pub fn text(&self) -> String {
        self.buf.text()
    }

    pub fn line_count(&self) -> usize {
        self.buf.line_count()
    }

    /// A text over [`BIG_LINES`] lines or [`BIG_BYTES`] bytes: no word wrap.
    pub fn is_big(&self) -> bool {
        self.buf.line_count() > BIG_LINES || self.buf.len() > BIG_BYTES
    }

    /// Replaces the text: cursor at the start, scrolled to the top, no undo history.
    pub fn set_text(&mut self, s: &str, m: &impl Metrics) {
        self.buf.set(s);
        self.cur = Pos::default();
        self.anchor = None;
        self.goal_x = None;
        self.undo.clear();
        self.redo.clear();
        self.undo_bytes = 0;
        self.saved_id = 0;
        self.base_id = 0;
        self.scroll.jump(0.0);
        self.hscroll = 0.0;
        self.edited = Some(0);
        self.rev += 1;
        self.relayout(m);
        self.find_bracket();
    }

    /// Replaces the text read again from disk, keeping the cursor, the selection
    /// and the scroll where they were (as far as the new text allows).
    pub fn reload(&mut self, s: &str, m: &impl Metrics) {
        let (a, c) = (self.anchor.map(|p| self.buf.offset(p)), self.buf.offset(self.cur));
        let top = self.scroll.offset();
        let hs = self.hscroll;
        self.set_text(s, m);
        self.cur = self.buf.pos_of(c);
        self.cur = self.buf.clamp(self.cur);
        self.anchor = a.map(|a| self.buf.clamp(self.buf.pos_of(a))).filter(|&p| p != self.cur);
        self.scroll.jump(top);
        self.hscroll = hs;
        self.find_bracket();
        self.damage_all();
    }

    /// Changes since the last call to [`Self::take_edit`], undo and redo included:
    /// the first line touched.
    pub fn take_edit(&mut self) -> Option<usize> {
        self.edited.take()
    }

    /// Goes up by one with every change of the text.
    pub fn revision(&self) -> u64 {
        self.rev
    }

    /// Whether the text is the one last marked saved (undo back to it counts).
    pub fn is_clean(&self) -> bool {
        self.undo.last().map_or(self.base_id, |s| s.id) == self.saved_id
    }

    /// The text as it is now is saved.
    pub fn mark_saved(&mut self) {
        match self.undo.last_mut() {
            Some(s) => {
                s.sealed = true;
                self.saved_id = s.id;
            }
            None => self.saved_id = self.base_id,
        }
    }

    /// The text differs from what was saved even with an empty history (a draft
    /// restored from the session).
    pub fn mark_unsaved(&mut self) {
        self.saved_id = u64::MAX;
    }

    // ---------- Cursor and selection ----------

    pub fn cursor(&self) -> Pos {
        self.cur
    }

    /// The selection as ordered positions, when there is one.
    pub fn selection_pos(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        if a == self.cur {
            return None;
        }
        Some(if a < self.cur { (a, self.cur) } else { (self.cur, a) })
    }

    /// The selection as ordered byte offsets (both the cursor when empty).
    pub fn selection(&self) -> (usize, usize) {
        match self.selection_pos() {
            Some((a, b)) => (self.buf.offset(a), self.buf.offset(b)),
            None => {
                let c = self.buf.offset(self.cur);
                (c, c)
            }
        }
    }

    /// The anchor and the cursor as byte offsets.
    pub fn anchor_cursor(&self) -> (usize, usize) {
        let c = self.buf.offset(self.cur);
        (self.anchor.map_or(c, |p| self.buf.offset(p)), c)
    }

    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection();
        (b > a).then(|| self.buf.slice(a, b))
    }

    /// Selects from byte `anchor` to byte `cursor` and brings the cursor into view.
    pub fn select(&mut self, anchor: usize, cursor: usize, reveal: Reveal, m: &impl Metrics) {
        let before = self.sel_rows();
        self.cur = self.buf.clamp(self.buf.pos_of(cursor));
        let a = self.buf.clamp(self.buf.pos_of(anchor));
        self.anchor = (a != self.cur).then_some(a);
        self.goal_x = None;
        self.moved(before, m);
        match reveal {
            Reveal::No => {}
            Reveal::Near => self.reveal(m),
            Reveal::Center => self.reveal_center(m),
        }
    }

    pub fn select_all(&mut self, m: &impl Metrics) {
        let end = self.buf.len();
        self.select(0, end, Reveal::No, m);
    }

    /// Goes to 1-based `line` and `col` (clamped), selecting the whole line when
    /// asked, centered in the view.
    pub fn go_to_line(&mut self, line: usize, col: usize, select_line: bool, m: &impl Metrics) {
        let i = line.max(1).min(self.buf.line_count()) - 1;
        let start = self.buf.offset(Pos::new(i, 0));
        if select_line {
            let end = start + self.buf.line_len(i);
            self.select(start, end, Reveal::Center, m);
        } else {
            let s = self.buf.line(i);
            let mut b = s.char_indices().nth(col.max(1) - 1).map_or(s.len(), |(b, _)| b);
            b = b.min(s.len());
            self.select(start + b, start + b, Reveal::Center, m);
        }
    }

    /// The byte offset of 1-based `line`, column 1.
    pub fn offset_of_line(&self, line: usize) -> usize {
        self.buf.offset(Pos::new(line.max(1) - 1, 0))
    }

    // ---------- Layout ----------

    /// Places the control (gutter included) in `r`.
    pub fn set_rect(&mut self, r: R, m: &impl Metrics) {
        let width_changed = (r.2 - self.rect.2).abs() > 0.5;
        // A cursor on screen stays there when the view gets shorter (a find
        // bar opening above it, say).
        let keep = r.3 < self.rect.3 && self.rect.3 > 0.0 && {
            let y = self.row_y(self.row_of(self.cur));
            let off = self.scroll.offset();
            y + self.line_h > off && y < off + self.rect.3
        };
        self.rect = r;
        if width_changed {
            self.relayout(m);
        } else {
            self.layout_scroll();
        }
        if self.reveal_later && r.3 > 0.0 {
            self.reveal_later = false;
            self.reveal_center(m);
        } else if keep {
            self.reveal(m);
        }
        self.damage_all();
    }

    pub fn rect(&self) -> R {
        self.rect
    }

    pub fn font_size(&self) -> f32 {
        self.size
    }

    /// Changes the text size; the line height and padding follow (LiteAura:
    /// 1.55 and 0.7 times the size).
    pub fn set_font_size(&mut self, size: f32, m: &impl Metrics) {
        let first = self.first_visible_line();
        self.set_metrics_size(size);
        self.relayout(m);
        let y = self.row_y(self.row_of_line(first));
        self.scroll.jump(y);
        self.damage_all();
    }

    /// Word wrap as the user wants it; a big text stays unwrapped.
    pub fn set_wrap(&mut self, on: bool, m: &impl Metrics) {
        self.wrap_pref = on;
        let line = self.first_visible_line();
        self.relayout(m);
        self.hscroll = 0.0;
        let y = self.row_y(self.row_of_line(line));
        self.scroll.jump(y);
        self.damage_all();
    }

    /// Whether lines wrap now.
    pub fn wraps(&self) -> bool {
        self.wrap
    }

    /// Measures again: the character width, the gutter, the wrapped rows.
    pub fn relayout(&mut self, m: &impl Metrics) {
        self.set_metrics_size(self.size);
        self.cw = m.adv('0', self.size, Weight::Mono).max(1.0);
        self.digits = digits(self.buf.line_count());
        let room = if self.compact { 14.0 } else { 22.0 };
        self.gutter_w = (self.digits as f32 * self.cw + room).round();
        self.wrap = self.wrap_pref && !self.is_big();
        if self.wrap {
            let w = self.text_w();
            let n = self.buf.line_count();
            self.breaks.clear();
            self.breaks.reserve(n);
            for i in 0..n {
                let mut b = Vec::new();
                self.wrap_line(self.buf.line(i), w, &mut b, m);
                self.breaks.push(b);
            }
            self.rebuild_rows();
        } else {
            self.breaks = Vec::new();
            self.row_start = Vec::new();
        }
        self.layout_scroll();
        self.damage_all();
    }

    fn rebuild_rows(&mut self) {
        self.row_start.clear();
        self.row_start.reserve(self.breaks.len() + 1);
        let mut r = 0u32;
        for b in &self.breaks {
            self.row_start.push(r);
            r += b.len() as u32 + 1;
        }
        self.row_start.push(r);
    }

    /// The text column's width (the rows wrap at it).
    fn text_w(&self) -> f32 {
        (self.rect.2 - self.gutter_w - 2.0 * self.pad).max(self.cw * 4.0)
    }

    fn layout_scroll(&mut self) {
        let content = self.pad + self.rows() as f32 * self.line_h + self.rect.3 * 0.5;
        self.scroll.layout(content, self.rect.3);
        self.hscroll = self.hscroll.clamp(0.0, self.max_hscroll());
    }

    fn max_hscroll(&self) -> f32 {
        if self.wrap {
            return 0.0;
        }
        let content = self.buf.longest() as f32 * self.cw + 2.0 * self.pad + self.cw * 4.0;
        (content - (self.rect.2 - self.gutter_w)).max(0.0)
    }

    /// Greedy wrap of `s` at width `w`, at spaces when it can.
    fn wrap_line(&self, s: &str, w: f32, out: &mut Vec<u32>, m: &impl Metrics) {
        out.clear();
        let (mut x, mut row_start, mut last_space) = (0.0f32, 0usize, None::<usize>);
        let tab = self.cw * self.tab_width as f32;
        for (i, c) in emoji::pieces(s) {
            let a = if c == "\t" { ((x / tab).floor() + 1.0) * tab - x } else { self.adv(c, m) };
            if x + a > w && i > row_start {
                let at = match last_space {
                    Some(sp) if sp > row_start => sp,
                    _ => i,
                };
                out.push(at as u32);
                row_start = at;
                x = self.x_in(s, at, i, m);
                last_space = None;
            }
            x += if c == "\t" { ((x / tab).floor() + 1.0) * tab - x } else { a };
            if c == " " {
                last_space = Some(i + 1);
            }
        }
    }

    #[inline]
    fn adv(&self, c: &str, m: &impl Metrics) -> f32 {
        if c.len() == 1 {
            self.cw
        } else {
            m.piece(c, self.size, Weight::Mono)
        }
    }

    /// The width of `s[a..b]` drawn from the start of a row at `a`.
    fn x_in(&self, s: &str, a: usize, b: usize, m: &impl Metrics) -> f32 {
        let tab = self.cw * self.tab_width as f32;
        let bytes = &s.as_bytes()[a..b];
        let mut x = 0.0;
        if bytes.is_ascii() {
            // The common case: one width for every character but tabs.
            for &byte in bytes {
                x = if byte == b'\t' { ((x / tab).floor() + 1.0) * tab } else { x + self.cw };
            }
            return x;
        }
        for (_, c) in emoji::pieces(&s[a..b]) {
            x = if c == "\t" { ((x / tab).floor() + 1.0) * tab } else { x + self.adv(c, m) };
        }
        x
    }

    // ---------- Rows ----------

    fn rows(&self) -> usize {
        if self.wrap {
            *self.row_start.last().unwrap_or(&0) as usize
        } else {
            self.buf.line_count()
        }
    }

    fn row_of_line(&self, line: usize) -> usize {
        if self.wrap {
            self.row_start.get(line).copied().unwrap_or(0) as usize
        } else {
            line
        }
    }

    /// Which wrapped row of its line `p` is on.
    fn row_in_line(&self, p: Pos) -> usize {
        if !self.wrap {
            return 0;
        }
        self.breaks.get(p.line).map_or(0, |b| b.iter().take_while(|&&x| x as usize <= p.col).count())
    }

    fn row_of(&self, p: Pos) -> usize {
        self.row_of_line(p.line) + self.row_in_line(p)
    }

    /// Line and row-in-line of global row `row`.
    fn line_of_row(&self, row: usize) -> (usize, usize) {
        if !self.wrap {
            return (row.min(self.buf.line_count() - 1), 0);
        }
        let line = self.row_start.partition_point(|&s| s as usize <= row).saturating_sub(1).min(self.breaks.len().saturating_sub(1));
        (line, row - self.row_start[line] as usize)
    }

    /// The bytes of row `k` of `line`.
    fn row_range(&self, line: usize, k: usize) -> (usize, usize) {
        let len = self.buf.line_len(line);
        if !self.wrap {
            return (0, len);
        }
        let b = &self.breaks[line];
        let a = if k == 0 { 0 } else { b[k - 1] as usize };
        let e = if k < b.len() { b[k] as usize } else { len };
        (a, e)
    }

    /// The content y of row `row` (before scrolling).
    fn row_y(&self, row: usize) -> f32 {
        self.pad + row as f32 * self.line_h
    }

    fn first_visible_line(&self) -> usize {
        let row = ((self.scroll.offset() - self.pad) / self.line_h).floor().max(0.0) as usize;
        self.line_of_row(row.min(self.rows().saturating_sub(1))).0
    }

    /// The first and last line on screen.
    pub fn visible_lines(&self) -> (usize, usize) {
        let first = self.first_visible_line();
        let row = ((self.scroll.offset() + self.rect.3 - self.pad) / self.line_h).ceil().max(0.0) as usize;
        (first, self.line_of_row(row.min(self.rows().saturating_sub(1))).0)
    }

    /// The screen rectangle of rows `a..b` (cut to the control).
    fn rows_rect(&self, a: usize, b: usize) -> Option<R> {
        let r = self.rect;
        let off = self.scroll.offset();
        let y0 = (r.1 + self.row_y(a) - off).max(r.1);
        let y1 = (r.1 + self.row_y(b) - off).min(r.1 + r.3);
        (y1 > y0).then_some((r.0, y0.floor(), r.2, (y1 - y0.floor()).ceil()))
    }

    /// The screen rectangle of a line's rows, when on screen.
    pub fn line_rect(&self, line: usize) -> Option<R> {
        let a = self.row_of_line(line);
        let n = if self.wrap { self.breaks.get(line).map_or(1, |b| b.len() + 1) } else { 1 };
        self.rows_rect(a, a + n)
    }

    // ---------- Damage ----------

    pub fn damage_all(&mut self) {
        self.add_damage(self.rect);
    }

    fn add_damage(&mut self, r: R) {
        if r.2 <= 0.0 || r.3 <= 0.0 {
            return;
        }
        self.damage = Some(match self.damage {
            Some(d) => crate::geom::union(d, r),
            None => r,
        });
    }

    fn damage_rows(&mut self, a: usize, b: usize) {
        if let Some(r) = self.rows_rect(a, b) {
            self.add_damage(r);
        }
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

    /// The area to repaint since the last call, for an app that marks it by itself.
    pub fn take_damage(&mut self) -> Option<R> {
        if std::mem::take(&mut self.went) {
            self.damage_all();
        }
        self.damage.take()
    }

    /// Rows covered by the selection and the cursor (to repaint after a move).
    fn sel_rows(&self) -> (usize, usize) {
        let (a, b) = match self.anchor {
            Some(an) if an < self.cur => (an, self.cur),
            Some(an) => (self.cur, an),
            None => (self.cur, self.cur),
        };
        let mut lo = self.row_of(a);
        let mut hi = self.row_of(b) + 1;
        if let Some((p, q)) = self.bracket {
            for x in [Some(p), q].into_iter().flatten() {
                let r = self.row_of(x);
                lo = lo.min(r);
                hi = hi.max(r + 1);
            }
        }
        (lo, hi)
    }

    /// After a move: repaint what the old and new selection cover.
    fn moved(&mut self, before: (usize, usize), _m: &impl Metrics) {
        self.find_bracket();
        let after = self.sel_rows();
        if before.1 <= after.0 || after.1 <= before.0 {
            self.damage_rows(before.0, before.1);
            self.damage_rows(after.0, after.1);
        } else {
            self.damage_rows(before.0.min(after.0), before.1.max(after.1));
        }
    }

    // ---------- Scrolling ----------

    /// Scrolls by `dy` pixels (Shift: sideways). True when it moved.
    pub fn scroll_by(&mut self, dy: f32, sideways: bool) -> bool {
        if sideways {
            return self.scroll_x(dy);
        }
        let moved = self.scroll.by(dy);
        self.went |= moved;
        moved
    }

    /// Scrolls sideways by `dx` pixels.
    pub fn scroll_x(&mut self, dx: f32) -> bool {
        let to = (self.hscroll + dx).clamp(0.0, self.max_hscroll());
        if (to - self.hscroll).abs() < 0.5 {
            return false;
        }
        self.hscroll = to;
        self.damage_all();
        true
    }

    /// Scrolls to the top of line `line` at once.
    pub fn scroll_to_line(&mut self, line: usize) {
        let y = self.row_y(self.row_of_line(line)) - self.pad;
        self.scroll.jump(y);
        self.damage_all();
    }

    /// Still gliding: repaint on every frame.
    pub fn scrolling(&self) -> bool {
        self.scroll.running()
    }

    /// Call every frame while [`Self::scrolling`].
    pub fn tick(&mut self) {
        self.went |= self.scroll.running();
    }

    fn cursor_x(&self, m: &impl Metrics) -> f32 {
        let (a, _) = self.row_range(self.cur.line, self.row_in_line(self.cur));
        self.x_in(self.buf.line(self.cur.line), a, self.cur.col.max(a), m)
    }

    /// Brings the cursor into view, scrolling the least.
    pub fn reveal(&mut self, m: &impl Metrics) {
        if self.rect.3 <= 0.0 {
            self.reveal_later = true;
            return;
        }
        let y = self.row_y(self.row_of(self.cur));
        if self.scroll.reveal(y - self.pad.min(4.0), y + self.line_h + self.pad.min(4.0)) {
            self.went = true;
        }
        self.reveal_x(m);
    }

    /// Brings the cursor into view, in the middle when it is off screen.
    pub fn reveal_center(&mut self, m: &impl Metrics) {
        if self.rect.3 <= 0.0 {
            self.reveal_later = true;
            return;
        }
        let y = self.row_y(self.row_of(self.cur));
        let off = self.scroll.offset();
        if y < off || y + self.line_h > off + self.rect.3 {
            self.scroll.jump(y - (self.rect.3 - self.line_h) / 2.0);
            self.damage_all();
        }
        self.reveal_x(m);
    }

    fn reveal_x(&mut self, m: &impl Metrics) {
        if self.wrap {
            return;
        }
        let x = self.cursor_x(m) + self.pad;
        let view = self.rect.2 - self.gutter_w;
        let margin = self.cw * 4.0;
        let to = if x < self.hscroll + margin {
            (x - margin).max(0.0)
        } else if x > self.hscroll + view - margin {
            x - view + margin
        } else {
            return;
        };
        let to = to.clamp(0.0, self.max_hscroll().max(to));
        if (to - self.hscroll).abs() > 0.5 {
            self.hscroll = to;
            self.damage_all();
        }
    }

    // ---------- Editing ----------

    /// Replaces `a..b` with `s` in the text, rewraps what changed and records the
    /// damage. Returns the position after the inserted text.
    fn splice(&mut self, a: Pos, b: Pos, s: &str, m: &impl Metrics) -> Pos {
        let lines_before = self.buf.line_count();
        let first_row = self.row_of_line(a.line);
        let old_rows = if self.wrap { self.breaks[a.line..=b.line].iter().map(|x| x.len() + 1).sum::<usize>() } else { b.line - a.line + 1 };
        let end = self.buf.replace(a, b, s);
        self.edited = Some(self.edited.map_or(a.line, |e| e.min(a.line)));
        self.rev += 1;
        if self.wrap && self.is_big() {
            // Grown past the wrap limit: unwrapped from now on.
            self.relayout(m);
        } else if self.wrap {
            let w = self.text_w();
            let fresh: Vec<Vec<u32>> = (a.line..=end.line)
                .map(|i| {
                    let mut v = Vec::new();
                    self.wrap_line(self.buf.line(i), w, &mut v, m);
                    v
                })
                .collect();
            self.breaks.splice(a.line..=b.line, fresh);
            self.rebuild_rows();
        }
        let new_rows = if self.wrap { self.breaks[a.line..=end.line].iter().map(|x| x.len() + 1).sum::<usize>() } else { end.line - a.line + 1 };
        if digits(self.buf.line_count()) != self.digits {
            self.relayout(m);
        } else {
            self.layout_scroll();
            if self.buf.line_count() == lines_before && new_rows == old_rows {
                self.damage_rows(first_row, first_row + new_rows);
            } else {
                // Rows below moved: repaint down to the bottom.
                self.damage_rows(first_row, usize::MAX / 2);
            }
        }
        end
    }

    /// Replaces `a..b` (the selection, or the cursor) as one undo step and puts
    /// the cursor after the new text.
    fn edit(&mut self, a: Pos, b: Pos, s: &str, kind: Kind, m: &impl Metrics) {
        let before = self.anchor_cursor();
        let at = self.buf.offset(a);
        let removed = self.buf.slice(at, self.buf.offset(b));
        let sel_before = self.sel_rows();
        let end = self.splice(a, b, s, m);
        self.cur = end;
        self.anchor = None;
        self.goal_x = None;
        let after = self.buf.offset(end);
        self.record(at, removed, s, before, (after, after), kind);
        self.moved(sel_before, m);
        self.reveal(m);
    }

    fn record(&mut self, at: usize, removed: String, s: &str, before: (usize, usize), after: (usize, usize), kind: Kind) {
        self.redo.clear();
        let now = Instant::now();
        if let Some(last) = self.undo.last_mut() {
            let recent = now.duration_since(last.time) < UNDO_PAUSE && !last.sealed;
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
                self.undo_bytes += removed.len() + s.len();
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
                return;
            }
        }
        self.undo_bytes += removed.len() + s.len();
        let id = self.next_id;
        self.next_id += 1;
        self.undo.push(Step { at, removed, inserted: s.to_string(), before, after, kind, time: now, id, sealed: false });
        while self.undo.len() > UNDO_MAX || (self.undo_bytes > UNDO_BYTES && self.undo.len() > 1) {
            let old = self.undo.remove(0);
            self.base_id = old.id;
            self.undo_bytes = self.undo_bytes.saturating_sub(old.removed.len() + old.inserted.len());
        }
    }

    /// Inserts `s` at the cursor, replacing the selection (typing, paste).
    pub fn insert(&mut self, s: &str, m: &impl Metrics) -> bool {
        let s = if s.contains('\r') { s.replace("\r\n", "\n").replace('\r', "\n") } else { s.to_string() };
        let (a, b) = self.selection_pos().unwrap_or((self.cur, self.cur));
        if s.is_empty() && a == b {
            return false;
        }
        let kind = if s.chars().count() == 1 && a == b { Kind::Typing } else { Kind::Other };
        self.edit(a, b, &s, kind, m);
        true
    }

    /// Replaces bytes `start..end` with `s` as one undo step. The selection
    /// becomes `sel` (byte offsets in the new text), else the cursor goes after
    /// the new text.
    pub fn replace_range(&mut self, start: usize, end: usize, s: &str, sel: Option<(usize, usize)>, m: &impl Metrics) {
        let (pa, pb) = (self.buf.pos_of(start), self.buf.pos_of(end.max(start)));
        self.edit(pa, pb, s, Kind::Other, m);
        if let Some((a, c)) = sel {
            let before = self.sel_rows();
            self.cur = self.buf.clamp(self.buf.pos_of(c));
            let an = self.buf.clamp(self.buf.pos_of(a));
            self.anchor = (an != self.cur).then_some(an);
            if let Some(last) = self.undo.last_mut() {
                last.after = (a, c);
            }
            self.moved(before, m);
            self.reveal(m);
        }
    }

    fn delete_selection(&mut self, m: &impl Metrics) -> bool {
        match self.selection_pos() {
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

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self, m: &impl Metrics) -> bool {
        let Some(e) = self.undo.pop() else { return false };
        self.undo_bytes = self.undo_bytes.saturating_sub(e.removed.len() + e.inserted.len());
        let before = self.sel_rows();
        let (a, b) = (self.buf.pos_of(e.at), self.buf.pos_of(e.at + e.inserted.len()));
        self.splice(a, b, &e.removed, m);
        self.restore_sel(e.before);
        self.redo.push(e);
        self.goal_x = None;
        self.moved(before, m);
        self.reveal(m);
        true
    }

    pub fn redo(&mut self, m: &impl Metrics) -> bool {
        let Some(mut e) = self.redo.pop() else { return false };
        let before = self.sel_rows();
        let (a, b) = (self.buf.pos_of(e.at), self.buf.pos_of(e.at + e.removed.len()));
        self.splice(a, b, &e.inserted, m);
        self.restore_sel(e.after);
        // A redone step never merges with new typing.
        e.time = Instant::now() - UNDO_PAUSE;
        self.undo_bytes += e.removed.len() + e.inserted.len();
        self.undo.push(e);
        self.goal_x = None;
        self.moved(before, m);
        self.reveal(m);
        true
    }

    fn restore_sel(&mut self, (a, c): (usize, usize)) {
        self.cur = self.buf.clamp(self.buf.pos_of(c));
        let an = self.buf.clamp(self.buf.pos_of(a));
        self.anchor = (an != self.cur).then_some(an);
    }

    /// The whole lines the selection touches, as byte offsets (start of the
    /// first, end of the last, without its newline).
    fn selected_lines(&self) -> (usize, usize) {
        let (a, b) = self.selection_pos().unwrap_or((self.cur, self.cur));
        let mut last = b.line;
        if b.line > a.line && b.col == 0 {
            last -= 1;
        }
        (self.buf.offset(Pos::new(a.line, 0)), self.buf.offset(Pos::new(last, self.buf.line_len(last))))
    }

    /// Applies `f` to the whole lines of the selection, as one undo step.
    fn transform_lines(&mut self, f: impl Fn(&str) -> String, m: &impl Metrics) -> bool {
        let (from, to) = self.selected_lines();
        let block = self.buf.slice(from, to);
        let next = f(&block);
        if next == block {
            return false;
        }
        let (s, e) = self.selection();
        if !block.contains('\n') && s == e {
            let delta = next.len() as isize - block.len() as isize;
            let lead = ((s - from) as isize + delta).clamp(0, next.len() as isize) as usize;
            let mut c = from + lead;
            while !next.is_char_boundary(c - from) {
                c -= 1;
            }
            self.replace_range(from, to, &next, Some((c, c)), m);
        } else {
            self.replace_range(from, to, &next, Some((from, from + next.len())), m);
        }
        true
    }

    /// Indents the lines of the selection by one unit.
    pub fn indent(&mut self, m: &impl Metrics) -> bool {
        let unit = self.indent_unit;
        self.transform_lines(|b| edit::indent_block(b, unit), m)
    }

    /// Removes one unit of indentation from the lines of the selection.
    pub fn outdent(&mut self, m: &impl Metrics) -> bool {
        let unit = self.indent_unit;
        self.transform_lines(|b| edit::outdent_block(b, unit), m)
    }

    /// Comments or uncomments the lines of the selection.
    pub fn toggle_comment(&mut self, m: &impl Metrics) -> bool {
        let Some(c) = self.comment else { return false };
        self.transform_lines(|b| edit::toggle_comment_block(b, c), m)
    }

    /// Enter: a new line indented like this one, one level more after an opener;
    /// between a bracket pair the closer goes on a line of its own.
    fn newline(&mut self, m: &impl Metrics) {
        let (a, b) = self.selection_pos().unwrap_or((self.cur, self.cur));
        let before = &self.buf.line(a.line)[..a.col];
        let after = &self.buf.line(b.line)[b.col..];
        let (ind, closer) = edit::auto_indent(before, after, self.indent_unit, self.indent_rules);
        let start = self.buf.offset(a);
        match closer {
            Some(c) => {
                let s = format!("\n{ind}\n{c}");
                let caret = start + 1 + ind.len();
                let end = self.buf.offset(b);
                self.replace_range(start, end, &s, Some((caret, caret)), m);
            }
            None => self.edit(a, b, &format!("\n{ind}"), Kind::Other, m),
        }
    }

    // ---------- Moves ----------

    fn left_of(&self, p: Pos, word: bool) -> Pos {
        if p.col == 0 {
            return if p.line == 0 { p } else { Pos::new(p.line - 1, self.buf.line_len(p.line - 1)) };
        }
        let s = self.buf.line(p.line);
        if !word {
            return Pos::new(p.line, prev_boundary(s, p.col));
        }
        let mut i = p.col;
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
        Pos::new(p.line, i)
    }

    fn right_of(&self, p: Pos, word: bool) -> Pos {
        let s = self.buf.line(p.line);
        if p.col >= s.len() {
            return if p.line + 1 >= self.buf.line_count() { p } else { Pos::new(p.line + 1, 0) };
        }
        if !word {
            return Pos::new(p.line, next_boundary(s, p.col));
        }
        let mut i = p.col;
        while i < s.len() && !s[i..].chars().next().is_some_and(word_char) {
            i = next_boundary(s, i);
        }
        while i < s.len() && s[i..].chars().next().is_some_and(word_char) {
            i = next_boundary(s, i);
        }
        Pos::new(p.line, i)
    }

    fn word_at(&self, p: Pos) -> (Pos, Pos) {
        let s = self.buf.line(p.line);
        let is_word = |i: usize| s[i..].chars().next().is_some_and(word_char);
        let at = if p.col < s.len() && is_word(p.col) {
            p.col
        } else if p.col > 0 && is_word(prev_boundary(s, p.col)) {
            prev_boundary(s, p.col)
        } else {
            return (p, Pos::new(p.line, if p.col < s.len() { next_boundary(s, p.col) } else { p.col }));
        };
        let mut a = at;
        while a > 0 && is_word(prev_boundary(s, a)) {
            a = prev_boundary(s, a);
        }
        let mut b = at;
        while b < s.len() && is_word(b) {
            b = next_boundary(s, b);
        }
        (Pos::new(p.line, a), Pos::new(p.line, b))
    }

    /// The column of row `k` of `line` nearest to x (from the row's start).
    fn col_at_x(&self, line: usize, k: usize, x: f32, m: &impl Metrics) -> usize {
        let (a, b) = self.row_range(line, k);
        let s = self.buf.line(line);
        let tab = self.cw * self.tab_width as f32;
        let mut cx = 0.0;
        for (i, c) in emoji::pieces(&s[a..b]) {
            let nx = if c == "\t" { ((cx / tab).floor() + 1.0) * tab } else { cx + self.adv(c, m) };
            if x < (cx + nx) / 2.0 {
                return a + i;
            }
            cx = nx;
        }
        // A wrapped row ends before the character that starts the next one.
        if self.wrap && k < self.breaks[line].len() && b > a {
            prev_boundary(s, b)
        } else {
            b
        }
    }

    fn vertical(&mut self, rows: isize, m: &impl Metrics) -> Pos {
        let x = match self.goal_x {
            Some(x) => x,
            None => {
                let x = self.cursor_x(m);
                self.goal_x = Some(x);
                x
            }
        };
        let row = self.row_of(self.cur) as isize + rows;
        if row < 0 {
            return Pos::default();
        }
        if row as usize >= self.rows() {
            return self.buf.end();
        }
        let (line, k) = self.line_of_row(row as usize);
        Pos::new(line, self.col_at_x(line, k, x, m))
    }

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
        self.reveal(m);
    }

    /// The text position under (x, y), in surface coordinates.
    pub fn pos_at(&self, x: f32, y: f32, m: &impl Metrics) -> Pos {
        let r = self.rect;
        let cy = y - r.1 + self.scroll.offset() - self.pad;
        let row = (cy / self.line_h).floor().max(0.0) as usize;
        if row >= self.rows() {
            return self.buf.end();
        }
        let (line, k) = self.line_of_row(row);
        let tx = x - r.0 - self.gutter_w - self.pad + self.hscroll;
        Pos::new(line, self.col_at_x(line, k, tx, m))
    }

    /// Whether (x, y) is on the line numbers.
    pub fn in_gutter(&self, x: f32) -> bool {
        x < self.rect.0 + self.gutter_w
    }

    // ---------- Brackets ----------

    fn find_bracket(&mut self) {
        self.bracket = None;
        if self.anchor.is_some_and(|a| a != self.cur) {
            return;
        }
        let s = self.buf.line(self.cur.line);
        let before = s[..self.cur.col].char_indices().next_back();
        let at = s[self.cur.col..].chars().next().map(|c| (self.cur.col, c));
        for (col, c) in [before, at].into_iter().flatten() {
            let p = Pos::new(self.cur.line, col);
            if let Some(close) = edit::closer_of(c) {
                self.bracket = Some((p, self.scan_bracket(p, c, close, true)));
                return;
            }
            if let Some(open) = edit::opener_of(c) {
                self.bracket = Some((p, self.scan_bracket(p, c, open, false)));
                return;
            }
        }
    }

    /// The bracket matching the one at `p` (ASCII, so bytes are enough).
    fn scan_bracket(&self, p: Pos, me: char, other: char, forward: bool) -> Option<Pos> {
        let (me, other) = (me as u8, other as u8);
        let mut depth = 0i64;
        let mut seen = 0usize;
        let mut line = p.line;
        loop {
            let s = self.buf.line(line).as_bytes();
            if forward {
                let from = if line == p.line { p.col } else { 0 };
                for (i, &b) in s.iter().enumerate().skip(from) {
                    if b == me {
                        depth += 1;
                    } else if b == other {
                        depth -= 1;
                        if depth == 0 {
                            return Some(Pos::new(line, i));
                        }
                    }
                }
                seen += s.len() + 1 - from.min(s.len());
                line += 1;
                if line >= self.buf.line_count() || seen > BRACKET_LIMIT {
                    return None;
                }
            } else {
                let to = if line == p.line { p.col + 1 } else { s.len() };
                for i in (0..to.min(s.len())).rev() {
                    let b = s[i];
                    if b == me {
                        depth += 1;
                    } else if b == other {
                        depth -= 1;
                        if depth == 0 {
                            return Some(Pos::new(line, i));
                        }
                    }
                }
                seen += to + 1;
                if line == 0 || seen > BRACKET_LIMIT {
                    return None;
                }
                line -= 1;
            }
        }
    }

    // ---------- Keys ----------

    /// Handles a key press.
    pub fn key(&mut self, k: Key, m: &impl Metrics) -> CodeEvent {
        let (ctrl, shift) = (k.ctrl, k.shift);
        if ctrl && !k.alt {
            match k.letter.map(|c| c.to_ascii_lowercase()) {
                Some('a') => {
                    self.select_all(m);
                    return CodeEvent::Moved;
                }
                Some('c') => return self.selected_text().map_or(CodeEvent::Moved, CodeEvent::Copy),
                Some('x') => {
                    let Some(t) = self.selected_text() else { return CodeEvent::Moved };
                    self.delete_selection(m);
                    return CodeEvent::Cut(t);
                }
                Some('v') => return CodeEvent::Paste,
                Some('z') => {
                    let done = if shift { self.redo(m) } else { self.undo(m) };
                    return if done { CodeEvent::Changed } else { CodeEvent::Moved };
                }
                Some('y') => return if self.redo(m) { CodeEvent::Changed } else { CodeEvent::Moved },
                Some('/') => return if self.toggle_comment(m) { CodeEvent::Changed } else { CodeEvent::Moved },
                Some(']') if !shift => return if self.indent(m) { CodeEvent::Changed } else { CodeEvent::Moved },
                Some('[') if !shift => return if self.outdent(m) { CodeEvent::Changed } else { CodeEvent::Moved },
                _ => {}
            }
        }
        let vertical = matches!(k.code, code::UP | code::DOWN | code::PAGE_UP | code::PAGE_DOWN);
        if !vertical {
            self.goal_x = None;
        }
        let page = ((self.rect.3 / self.line_h) as isize - 2).max(1);
        match k.code {
            code::LEFT => {
                let to = match self.selection_pos() {
                    Some((a, _)) if !shift => a,
                    _ => self.left_of(self.cur, ctrl),
                };
                self.go(to, shift, m);
            }
            code::RIGHT => {
                let to = match self.selection_pos() {
                    Some((_, b)) if !shift => b,
                    _ => self.right_of(self.cur, ctrl),
                };
                self.go(to, shift, m);
            }
            code::UP if ctrl => {
                self.scroll_by(-self.line_h, false);
            }
            code::DOWN if ctrl => {
                self.scroll_by(self.line_h, false);
            }
            code::UP => {
                let to = self.vertical(-1, m);
                self.go(to, shift, m);
            }
            code::DOWN => {
                let to = self.vertical(1, m);
                self.go(to, shift, m);
            }
            code::PAGE_UP | code::PAGE_DOWN => {
                let dir = if k.code == code::PAGE_UP { -1 } else { 1 };
                let to = self.vertical(dir * page, m);
                self.scroll.by(dir as f32 * page as f32 * self.line_h);
                self.damage_all();
                self.go(to, shift, m);
            }
            code::HOME => {
                let to = if ctrl {
                    Pos::default()
                } else {
                    // Smart Home: the first non-blank, then the line's start.
                    let s = self.buf.line(self.cur.line);
                    let lead = s.len() - s.trim_start_matches([' ', '\t']).len();
                    let (a, _) = self.row_range(self.cur.line, self.row_in_line(self.cur));
                    if a > 0 {
                        Pos::new(self.cur.line, a)
                    } else {
                        Pos::new(self.cur.line, if self.cur.col == lead { 0 } else { lead })
                    }
                };
                self.go(to, shift, m);
            }
            code::END => {
                let to = if ctrl {
                    self.buf.end()
                } else {
                    let kk = self.row_in_line(self.cur);
                    let (a, b) = self.row_range(self.cur.line, kk);
                    let col = if self.wrap && kk < self.breaks[self.cur.line].len() && b > a { prev_boundary(self.buf.line(self.cur.line), b) } else { b };
                    Pos::new(self.cur.line, col)
                };
                self.go(to, shift, m);
            }
            code::BACKSPACE => {
                if !self.delete_selection(m) {
                    if self.cur == Pos::default() {
                        return CodeEvent::Moved;
                    }
                    let from = self.left_of(self.cur, ctrl);
                    self.edit(from, self.cur, "", Kind::Backspace, m);
                }
                return CodeEvent::Changed;
            }
            code::DELETE => {
                if !self.delete_selection(m) {
                    let to = self.right_of(self.cur, ctrl);
                    if to == self.cur {
                        return CodeEvent::Moved;
                    }
                    self.edit(self.cur, to, "", Kind::Delete, m);
                }
                return CodeEvent::Changed;
            }
            code::ENTER if !ctrl && !k.alt && !shift => {
                self.newline(m);
                return CodeEvent::Changed;
            }
            code::ENTER if shift && !ctrl => {
                return if self.insert("\n", m) { CodeEvent::Changed } else { CodeEvent::Moved };
            }
            code::TAB if !ctrl && !k.alt => {
                let multi = self.selection_pos().is_some_and(|(a, b)| a.line != b.line);
                let changed = if shift {
                    self.outdent(m)
                } else if multi {
                    self.indent(m)
                } else {
                    let unit = self.indent_unit;
                    self.insert(unit, m)
                };
                return if changed { CodeEvent::Changed } else { CodeEvent::Moved };
            }
            code::ENTER | code::TAB | code::ESC => return CodeEvent::Ignored,
            _ => match k.text() {
                Some(c) if !k.alt && !ctrl && !c.is_control() => {
                    let mut b = [0u8; 4];
                    return if self.insert(c.encode_utf8(&mut b), m) { CodeEvent::Changed } else { CodeEvent::Moved };
                }
                _ => return CodeEvent::Ignored,
            },
        }
        CodeEvent::Moved
    }

    // ---------- Mouse ----------

    /// A button press: places the cursor (Shift extends), a double click selects
    /// a word, a triple click the line. A press on the gutter selects the line.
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
        let line_sel = |v: &CodeView, line: usize| (Pos::new(line, 0), if line + 1 < v.buf.line_count() { Pos::new(line + 1, 0) } else { Pos::new(line, v.buf.line_len(line)) });
        if self.in_gutter(x) && !shift {
            let (a, b) = line_sel(self, p.line);
            self.anchor = Some(a);
            self.cur = b;
        } else {
            match clicks {
                2 => {
                    let (a, b) = self.word_at(p);
                    self.anchor = Some(a);
                    self.cur = b;
                }
                3 => {
                    let (a, b) = line_sel(self, p.line);
                    self.anchor = Some(a);
                    self.cur = b;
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
        }
        self.dragging = true;
        self.moved(before, m);
    }

    /// The pointer moved with the button held: extends the selection, scrolling
    /// at the edges. True when something changed.
    pub fn drag(&mut self, x: f32, y: f32, m: &impl Metrics) -> bool {
        if !self.dragging {
            return false;
        }
        let r = self.rect;
        if y < r.1 {
            self.scroll_by(-self.line_h, false);
        } else if y > r.1 + r.3 {
            self.scroll_by(self.line_h, false);
        }
        if !self.wrap {
            if x > r.0 + r.2 {
                self.scroll_x(self.cw * 2.0);
            } else if x < r.0 + self.gutter_w && self.hscroll > 0.0 {
                self.scroll_x(-self.cw * 2.0);
            }
        }
        let p = self.pos_at(x.max(r.0 + self.gutter_w), y.clamp(r.1, (r.1 + r.3 - 1.0).max(r.1)), m);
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

    /// Paints the visible rows inside the damaged area: the paper, line numbers,
    /// the current line, marks, the selection, the text in `styles` (index 0 is
    /// plain text) and the cursor when focused, and the scrollbars.
    pub fn paint(&mut self, cv: &mut Canvas, text: &mut Text, decor: &mut dyn Decor, styles: &[SpanStyle]) {
        let r = self.rect;
        if !cv.visible(r.0, r.1, r.2, r.3) || r.2 <= 0.0 || r.3 <= 0.0 {
            return;
        }
        access::add(cv, r, || Info::new(Role::Text, "").on(self.focused));
        let th = theme::current();
        let paper = th.color("palette.panel");
        let ink = th.color("palette.text");
        let muted = th.color("palette.muted");
        let line_c = th.color("code.line");
        let current_c = th.color("code.current");
        let sel_c = th.color("code.selection");
        let cur_c = th.color("control.cursor");
        let br_c = th.color("code.bracket");
        let br_edge = th.color("code.bracket_edge");
        let danger = th.color("palette.danger");
        let plain = SpanStyle { color: ink, weight: Weight::Mono, bg: None, underline: false };
        let style_of = |i: u8| styles.get(i as usize).copied().unwrap_or(plain);

        fill_rect(cv, r.0, r.1, r.2, r.3, paper);
        let off = self.scroll.offset();
        let lh = self.line_h;
        let gw = self.gutter_w;
        let total = self.rows();
        let first = (((off - self.pad) / lh).floor().max(0.0) as usize).min(total.saturating_sub(1));
        let sel = self.selection_pos();
        let base_dy = (lh / 2.0 + self.size * 0.36).round();
        let text_x = r.0 + gw + self.pad - self.hscroll;
        let body = (r.0 + gw, r.1, r.2 - gw, r.3);
        let (cline, ccol) = (if self.viewer { usize::MAX } else { self.cur.line }, self.cur.col);
        let bracket = self.bracket;
        let num_size = self.size * 0.9;
        let tab = self.cw * self.tab_width as f32;
        let mut spans = std::mem::take(&mut self.spans);
        let mut marks = std::mem::take(&mut self.marks);

        // The gutter: numbers and its edge.
        fill_rect(cv, r.0 + gw - 1.0, r.1, 1.0, r.3, line_c);
        let num_right = r.0 + gw - if self.compact { 6.0 } else { 10.0 };
        let faint_num = crate::color::fade(muted, 0.7);
        {
            let (mut line, mut k) = self.line_of_row(first);
            let mut row = first;
            let clip = cv.clip();
            while row < total {
                let y = r.1 + self.row_y(row) - off;
                if y > r.1 + r.3 || y > clip.1 + clip.3 {
                    break;
                }
                if k == 0 && cv.visible(r.0, y, gw, lh) {
                    let num = itoa(line + 1);
                    let s = num.as_str();
                    let c = if line == cline { ink } else { faint_num };
                    let x = num_right - text.width(s, num_size, Weight::Mono);
                    if y >= r.1 && y + lh <= r.1 + r.3 {
                        text.draw(cv, s, x, y + base_dy, num_size, Weight::Mono, c);
                    } else {
                        clipped(cv, (r.0, r.1, gw - 1.0, r.3), |cv| {
                            text.draw(cv, s, x, y + base_dy, num_size, Weight::Mono, c);
                        });
                    }
                }
                row += 1;
                k += 1;
                if !self.wrap || k > self.breaks[line].len() {
                    line += 1;
                    k = 0;
                    if line >= self.buf.line_count() {
                        break;
                    }
                }
            }
        }

        let this = &*self;
        let rows_body = |cv: &mut Canvas| {
            let (mut line, mut k) = this.line_of_row(first);
            let mut row = first;
            while row < total {
                let y = r.1 + this.row_y(row) - off;
                if y > r.1 + r.3 {
                    break;
                }
                if cv.visible(body.0, y, body.2, lh) {
                    let s = this.buf.line(line);
                    let (a, b) = this.row_range(line, k);
                    if let Some(bg) = decor.line_bg(line) {
                        fill_rect(cv, body.0, y, body.2, lh, bg);
                    } else if line == cline && sel.is_none() {
                        fill_rect(cv, body.0, y, body.2, lh, current_c);
                    }
                    let xa = |text: &Text, col: usize| text_x + this.x_in(s, a, col.clamp(a, b), text);
                    // Marks.
                    marks.clear();
                    decor.marks(&this.buf, line, &mut marks);
                    for mk in &marks {
                        // They may be of the text before the last key: the app looks again a little later.
                        let on = |i: u32| s.floor_char_boundary(i as usize);
                        let (ma, mb) = (on(mk.a).max(a), on(mk.b).min(b));
                        if ma < mb {
                            let x0 = xa(text, ma);
                            fill_rrect(cv, x0, y + 1.0, xa(text, mb) - x0, lh - 2.0, 2.0, mk.color);
                        }
                    }
                    // Brackets.
                    if let Some((p, q)) = bracket {
                        for (bp, ok) in [(Some(p), q.is_some()), (q, true)] {
                            let Some(bp) = bp else { continue };
                            if bp.line == line && bp.col >= a && bp.col < b.max(a + 1) {
                                let x0 = xa(text, bp.col);
                                let x1 = xa(text, next_boundary(s, bp.col)).max(x0 + this.cw);
                                if ok {
                                    fill_rrect(cv, x0, y + 1.0, x1 - x0, lh - 2.0, 2.0, br_edge);
                                    fill_rrect(cv, x0 + 1.0, y + 2.0, x1 - x0 - 2.0, lh - 4.0, 1.5, crate::color::over(paper, br_c));
                                } else {
                                    fill_rect(cv, x0, y + lh - 3.0, x1 - x0, 2.0, danger);
                                }
                            }
                        }
                    }
                    // The selection.
                    if let Some((sa, sb)) = sel {
                        if line >= sa.line && line <= sb.line {
                            let from = if line == sa.line { sa.col.max(a) } else { a };
                            let to = if line == sb.line { sb.col.min(b) } else { b };
                            let last_row = !this.wrap || k == this.breaks[line].len();
                            let newline = line < sb.line && last_row;
                            if from <= to && (from < to || newline) && !(line == sb.line && sb.col < a) && !(line == sa.line && sa.col > b) {
                                let x0 = xa(text, from);
                                let mut w = xa(text, to) - x0;
                                if newline {
                                    w += this.cw * 0.6;
                                }
                                fill_rect(cv, x0, y, w, lh, sel_c);
                            }
                        }
                    }
                    // The text, span by span, cut at tabs.
                    spans.clear();
                    if b > a {
                        decor.spans(&this.buf, line, &mut spans);
                    }
                    let right = cv.clip().0 + cv.clip().2;
                    let (mut at, mut x, mut si) = (a, 0.0f32, 0usize);
                    'row: while at < b {
                        while si < spans.len() && (spans[si].b as usize) <= at {
                            si += 1;
                        }
                        let (end, st) = match spans.get(si) {
                            Some(sp) if (sp.a as usize) <= at => ((sp.b as usize).min(b), style_of(sp.style)),
                            Some(sp) => ((sp.a as usize).min(b), plain),
                            None => (b, plain),
                        };
                        let end = if end <= at { b } else { end };
                        for part in s[at..end].split_inclusive('\t') {
                            let (txt, has_tab) = match part.strip_suffix('\t') {
                                Some(t) => (t, true),
                                None => (part, false),
                            };
                            let px = text_x + x;
                            if px > right {
                                break 'row;
                            }
                            let w = this.x_in(txt, 0, txt.len(), text);
                            if px + w >= body.0 && !txt.is_empty() {
                                if let Some(bg) = st.bg {
                                    fill_rect(cv, px, y, w, lh, bg);
                                }
                                text.draw(cv, txt, px, y + base_dy, this.size, st.weight, st.color);
                                if st.underline {
                                    fill_rect(cv, px, y + base_dy + 2.0, w, 1.0, crate::color::fade(st.color, 0.4));
                                }
                            }
                            x += w;
                            if has_tab {
                                x = ((x / tab).floor() + 1.0) * tab;
                            }
                        }
                        at = end;
                    }
                    // The cursor.
                    if this.focused && !access::elsewhere() && line == cline && ccol >= a && (ccol < b || (ccol == b && (!this.wrap || k == this.breaks[line].len()))) {
                        let cx = xa(text, ccol);
                        fill_rect(cv, cx.round() - 0.5, y + 2.0, 1.5, lh - 4.0, cur_c);
                    }
                }
                row += 1;
                k += 1;
                if !this.wrap || k > this.breaks[line].len() {
                    line += 1;
                    k = 0;
                    if line >= this.buf.line_count() {
                        break;
                    }
                }
            }
        };
        // Rows drawn straight on the canvas when nothing can spill out of the
        // text column (typing, scrolling): else through a clipped layer.
        let c = cv.clip();
        let inside_v = c.1 >= r.1 && c.1 + c.3 <= r.1 + r.3;
        let inside_h = self.hscroll <= 0.0 || c.0 >= body.0;
        if inside_v && inside_h {
            let mut f = rows_body;
            f(cv);
        } else {
            clipped(cv, body, rows_body);
        }
        self.spans = spans;
        self.marks = marks;
        // Scrollbars.
        self.scroll.pane(cv, r);
        self.scroll.paint_bar(cv, r);
        let max_h = self.max_hscroll();
        if max_h > 0.5 {
            let view = r.2 - gw;
            let content = view + max_h;
            let tw = (view * view / content).max(24.0);
            let x = r.0 + gw + (view - tw) * (self.hscroll / max_h).clamp(0.0, 1.0);
            crate::slide::fixed(cv, (r.0, r.1 + r.3 - 5.0, r.2, 5.0), false);
            fill_rrect(cv, x, r.1 + r.3 - 5.0, tw, 3.0, 1.5, th.color("control.scrollbar"));
        }
    }
}

/// Decimal digits of `n` (at least two, LiteAura's gutter).
fn digits(n: usize) -> usize {
    let mut d = 1;
    let mut n = n;
    while n >= 10 {
        n /= 10;
        d += 1;
    }
    d.max(2)
}

/// A line number as text, in a small stack buffer.
fn itoa(n: usize) -> NumBuf {
    let mut b = NumBuf { bytes: [0; 20], len: 0 };
    let mut n = n;
    let mut tmp = [0u8; 20];
    let mut i = 0;
    loop {
        tmp[i] = b'0' + (n % 10) as u8;
        i += 1;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    for j in 0..i {
        b.bytes[j] = tmp[i - 1 - j];
    }
    b.len = i;
    b
}

struct NumBuf {
    bytes: [u8; 20],
    len: usize,
}

impl NumBuf {
    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::Key;

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _c: char, _size: f32, _w: Weight) -> f32 {
            8.0
        }
    }

    fn key(code: u32) -> Key {
        Key { code, ch: None, letter: None, ctrl: false, shift: false, alt: false }
    }

    fn ch(c: char) -> Key {
        Key { code: 0, ch: Some(c), letter: Some(c), ctrl: false, shift: false, alt: false }
    }

    fn ctrl(c: char) -> Key {
        Key { code: 0, ch: None, letter: Some(c), ctrl: true, shift: false, alt: false }
    }

    fn view(s: &str) -> CodeView {
        let mut v = CodeView::new(14.0);
        v.set_rect((0.0, 0.0, 400.0, 300.0), &Fixed);
        v.set_text(s, &Fixed);
        v
    }

    #[test]
    fn typing_undo_and_clean_state() {
        let mut v = view("hello");
        assert!(v.is_clean());
        v.select(5, 5, Reveal::No, &Fixed);
        for c in " world".chars() {
            assert_eq!(v.key(ch(c), &Fixed), CodeEvent::Changed);
        }
        assert_eq!(v.text(), "hello world");
        assert!(!v.is_clean());
        assert_eq!(v.take_edit(), Some(0));
        v.mark_saved();
        assert!(v.is_clean());
        v.key(ch('!'), &Fixed);
        assert!(!v.is_clean());
        v.key(ctrl('z'), &Fixed);
        assert!(v.is_clean(), "undo back to the saved text");
        v.key(ctrl('z'), &Fixed);
        assert_eq!(v.text(), "hello");
        v.key(ctrl('y'), &Fixed);
        assert_eq!(v.text(), "hello world");
    }

    #[test]
    fn enter_indents_and_splits_brackets() {
        let mut v = view("fn a() {}");
        v.select(8, 8, Reveal::No, &Fixed);
        v.key(key(code::ENTER), &Fixed);
        assert_eq!(v.text(), "fn a() {\n    \n}");
        assert_eq!(v.cursor(), Pos::new(1, 4));
        v.key(ch('x'), &Fixed);
        v.key(key(code::ENTER), &Fixed);
        assert_eq!(v.text(), "fn a() {\n    x\n    \n}");
    }

    #[test]
    fn tab_home_and_comments() {
        let mut v = view("    let a = 1;\nlet b = 2;");
        v.comment = Some(Comment::Line("//"));
        v.select(9, 9, Reveal::No, &Fixed);
        v.key(key(code::HOME), &Fixed);
        assert_eq!(v.cursor(), Pos::new(0, 4));
        v.key(key(code::HOME), &Fixed);
        assert_eq!(v.cursor(), Pos::new(0, 0));
        v.select_all(&Fixed);
        v.key(ctrl('/'), &Fixed);
        assert_eq!(v.text(), "//     let a = 1;\n// let b = 2;");
        v.key(ctrl('/'), &Fixed);
        assert_eq!(v.text(), "    let a = 1;\nlet b = 2;");
        v.select_all(&Fixed);
        v.key(key(code::TAB), &Fixed);
        assert_eq!(v.text(), "        let a = 1;\n    let b = 2;");
        let mut st = key(code::TAB);
        st.shift = true;
        v.key(st, &Fixed);
        v.key(st, &Fixed);
        assert_eq!(v.text(), "let a = 1;\nlet b = 2;");
    }

    #[test]
    fn brackets_match() {
        let mut v = view("a(b[c]d)e");
        v.select(2, 2, Reveal::No, &Fixed);
        assert_eq!(v.bracket, Some((Pos::new(0, 1), Some(Pos::new(0, 7)))));
        v.select(8, 8, Reveal::No, &Fixed);
        assert_eq!(v.bracket, Some((Pos::new(0, 7), Some(Pos::new(0, 1)))));
        let v = {
            let mut v = view("{\n  x\n");
            v.select(0, 0, Reveal::No, &Fixed);
            v
        };
        assert_eq!(v.bracket, Some((Pos::new(0, 0), None)));
    }

    #[test]
    fn wrap_rows_and_big_texts() {
        let mut v = view(&"word ".repeat(40));
        v.set_wrap(true, &Fixed);
        assert!(v.wraps());
        assert!(v.rows() > 1);
        let big = "x\n".repeat(BIG_LINES + 10);
        v.set_text(&big, &Fixed);
        v.relayout(&Fixed);
        assert!(!v.wraps(), "a big text does not wrap");
    }

    #[test]
    fn typing_damages_one_row() {
        let text: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
        let mut v = view(&text);
        v.select(v.offset_of_line(3), v.offset_of_line(3), Reveal::No, &Fixed);
        v.take_damage();
        v.take_edit();
        v.key(ch('z'), &Fixed);
        let d = v.take_damage().unwrap();
        assert!(d.3 <= v.line_h * 2.0 + 1.0, "{d:?}");
        assert_eq!(v.take_edit(), Some(2), "offset_of_line is 1-based");
    }

    #[test]
    fn numbers() {
        assert_eq!(itoa(0).as_str(), "0");
        assert_eq!(itoa(12045).as_str(), "12045");
        assert_eq!(digits(5), 2);
        assert_eq!(digits(12345), 5);
    }

    #[test]
    fn saved_undone_and_written_again_is_not_clean() {
        let mut v = view("");
        for c in "ab".chars() {
            v.key(ch(c), &Fixed);
        }
        v.mark_saved();
        assert!(v.is_clean());
        v.undo(&Fixed);
        for c in "xy".chars() {
            v.key(ch(c), &Fixed);
        }
        assert!(!v.is_clean(), "{:?}", v.text());
    }
}
