//! Styled text in a box, shown and edited in place: the text boxes of a slide
//! (LiteAura's Impress stage). Alignment both ways, line height, bullets with a
//! hanging indent, space between paragraphs, and text that shrinks to its box.
//!
//! A [`Layout`] is worked out in the box's own units and painted at any zoom, so a
//! line breaks at the same word on screen, in full screen and in a thumbnail. The
//! [`Editor`] holds the text being typed; the app lays it out and paints both.

use resvg::tiny_skia::Color;

use crate::canvas::{fill_circle, fill_rect, Canvas};
use crate::color::fade;
use crate::keys::{code, Key};
use crate::text::{Metrics, Text, Weight};
use crate::R;

/// How a box sets its text; sizes in the box's units.
#[derive(Clone, Copy, Debug)]
pub struct Style {
    pub size: f32,
    pub weight: Weight,
    /// Line height, times the size.
    pub line: f32,
    pub color: Color,
    /// 0 left, 1 center, 2 right.
    pub align: u8,
    /// 0 top, 1 middle, 2 bottom.
    pub valign: u8,
    /// A bullet before each paragraph, the text `indent` after it.
    pub bullets: Option<(f32, Color)>,
    /// Space between paragraphs.
    pub gap: f32,
    /// The smallest scale the text may shrink to (1: it never does).
    pub shrink: f32,
    /// Added after every letter, times the size.
    pub spacing: f32,
}

/// Letters set apart, or closer, by a part of their size.
struct Spaced<'a, M>(&'a M, f32);

impl<M: Metrics> Metrics for Spaced<'_, M> {
    fn adv(&self, c: char, size: f32, w: Weight) -> f32 {
        self.0.adv(c, size, w) + self.1 * size
    }
}

impl Style {
    pub fn new(size: f32, color: Color) -> Style {
        Style { size, weight: Weight::Regular, line: 1.35, color, align: 0, valign: 0, bullets: None, gap: 0.0, shrink: 1.0, spacing: 0.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    /// The text's bytes, trailing spaces aside.
    pub start: usize,
    pub end: usize,
    /// Where the next line starts.
    pub next: usize,
    pub x: f32,
    pub y: f32,
    /// The first line of its paragraph.
    pub first: bool,
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Layout {
    pub lines: Vec<Line>,
    pub height: f32,
    /// The scale it shrank to.
    pub scale: f32,
}

/// Lays `text` out in a box `w` by `h`.
pub fn layout(text: &str, st: &Style, w: f32, h: f32, m: &impl Metrics) -> Layout {
    let _page = crate::theme::unscaled();
    let mut scale = 1.0;
    let mut l = at_scale(text, st, w, h, scale, m);
    // Down in steps, until it fits.
    while l.height > h + 0.5 && scale > st.shrink + 0.001 {
        scale = (scale - 0.05).max(st.shrink);
        l = at_scale(text, st, w, h, scale, m);
    }
    l
}

/// The same at a scale worked out before (a file that stores it).
pub fn at_scale(text: &str, st: &Style, w: f32, h: f32, scale: f32, m: &impl Metrics) -> Layout {
    let _page = crate::theme::unscaled();
    let m = &Spaced(m, st.spacing);
    let size = st.size * scale;
    let lh = size * st.line;
    let indent = st.bullets.map_or(0.0, |b| b.0 * scale);
    let room = (w - indent).max(size);
    let mut lines = Vec::new();
    let mut spans = Vec::new();
    let (mut y, mut at) = (0.0, 0);
    for (i, p) in text.split('\n').enumerate() {
        if i > 0 {
            y += st.gap * scale;
        }
        spans.clear();
        crate::text::wrap(m, p, size, st.weight, room, &mut spans);
        if spans.is_empty() {
            spans.push((0, 0));
        }
        for (n, &(a, b)) in spans.iter().enumerate() {
            let end = a + p[a..b].trim_end().len();
            let tw = m.width(&p[a..end], size, st.weight);
            let x = indent + match st.align {
                1 => (room - tw) / 2.0,
                2 => room - tw,
                _ => 0.0,
            };
            let next = if n + 1 < spans.len() { spans[n + 1].0 } else { p.len() + 1 };
            lines.push(Line { start: at + a, end: at + end, next: at + next, x, y, first: n == 0 });
            y += lh;
        }
        at += p.len() + 1;
    }
    let off = match st.valign {
        1 => (h - y) / 2.0,
        2 => h - y,
        _ => 0.0,
    };
    if off != 0.0 {
        lines.iter_mut().for_each(|l| l.y += off);
    }
    Layout { lines, height: y, scale }
}

/// Paints a layout with the box's corner at (`x`, `y`), `z` pixels per unit.
pub fn paint(cv: &mut Canvas, text: &mut Text, s: &str, l: &Layout, st: &Style, x: f32, y: f32, z: f32) {
    let _page = crate::theme::unscaled();
    let size = st.size * l.scale;
    let lh = size * st.line;
    for line in &l.lines {
        let top = y + line.y * z;
        if !cv.visible(x - 40.0, top - 4.0, 100_000.0, lh * z + 8.0) {
            continue;
        }
        let base = (top + (lh * 0.5 + size * 0.355) * z).round();
        if let (Some((indent, c)), true) = (st.bullets, line.first && line.end > line.start) {
            let r = size * 0.13 * z;
            fill_circle(cv, x + (line.x - indent * l.scale) * z + r, top + lh * 0.52 * z, r.max(1.0), c);
        }
        if st.spacing == 0.0 {
            text.draw(cv, &s[line.start..line.end], x + line.x * z, base, size * z, st.weight, st.color);
            continue;
        }
        let mut at = x + line.x * z;
        for (i, c) in s[line.start..line.end].char_indices() {
            let i = line.start + i;
            text.draw(cv, &s[i..i + c.len_utf8()], at, base, size * z, st.weight, st.color);
            at += Spaced(&*text, st.spacing).adv(c, size, st.weight) * z;
        }
    }
}

impl Layout {
    fn line_of(&self, at: usize) -> usize {
        self.lines.iter().rposition(|l| l.start <= at).unwrap_or(0)
    }

    /// The left edge of the character at byte `at`: x, top, height.
    pub fn caret(&self, s: &str, st: &Style, at: usize, m: &impl Metrics) -> (f32, f32, f32) {
        let _page = crate::theme::unscaled();
        let m = &Spaced(m, st.spacing);
        let size = st.size * self.scale;
        let Some(l) = self.lines.get(self.line_of(at)) else { return (0.0, 0.0, size) };
        let upto = at.clamp(l.start, l.next.min(s.len()).max(l.start));
        (l.x + m.width(&s[l.start..upto], size, st.weight), l.y, size * st.line)
    }

    /// The byte nearest a point of the box.
    pub fn at(&self, s: &str, st: &Style, x: f32, y: f32, m: &impl Metrics) -> usize {
        let _page = crate::theme::unscaled();
        let m = &Spaced(m, st.spacing);
        let size = st.size * self.scale;
        let lh = size * st.line;
        let Some(l) = self.lines.iter().find(|l| y < l.y + lh).or(self.lines.last()) else { return 0 };
        let mut at = l.x;
        for (i, c) in s[l.start..l.end].char_indices() {
            let w = m.adv(c, size, st.weight);
            if x < at + w / 2.0 {
                return l.start + i;
            }
            at += w;
        }
        l.end
    }

    /// The boxes covering `a..b`, in the box's units.
    pub fn range(&self, s: &str, st: &Style, a: usize, b: usize, m: &impl Metrics) -> Vec<R> {
        let _page = crate::theme::unscaled();
        let m = &Spaced(m, st.spacing);
        let size = st.size * self.scale;
        let lh = size * st.line;
        let w = |from: usize, to: usize| m.width(&s[from..to], size, st.weight);
        self.lines
            .iter()
            .filter(|l| l.start < b && l.next > a)
            .map(|l| {
                let (p, q) = (a.clamp(l.start, l.end), b.clamp(l.start, l.end));
                // A selected line break shows as a little width.
                let more = if b > l.end { size * 0.25 } else { 0.0 };
                (l.x + w(l.start, p), l.y, w(p, q) + more, lh)
            })
            .collect()
    }
}

/// Text laid out in lines, as the [`Editor`] needs it: a [`Layout`] in one style, or
/// `richbox`'s with many.
pub trait Lines {
    /// Bytes where line `n` starts and ends, and a height inside of it.
    fn line(&self, n: usize) -> Option<(usize, usize, f32)>;
    fn line_of(&self, at: usize) -> usize;
    /// The left edge of the character at byte `at`: x, top, height.
    fn caret(&self, s: &str, at: usize) -> (f32, f32, f32);
    /// The byte nearest a point of the box.
    fn at(&self, s: &str, x: f32, y: f32) -> usize;
}

struct Plain<'a, M: Metrics>(&'a Layout, &'a Style, &'a M);

impl<M: Metrics> Lines for Plain<'_, M> {
    fn line(&self, n: usize) -> Option<(usize, usize, f32)> {
        self.0.lines.get(n).map(|l| (l.start, l.end, l.y + 0.5))
    }
    fn line_of(&self, at: usize) -> usize {
        self.0.line_of(at)
    }
    fn caret(&self, s: &str, at: usize) -> (f32, f32, f32) {
        self.0.caret(s, self.1, at, self.2)
    }
    fn at(&self, s: &str, x: f32, y: f32) -> usize {
        self.0.at(s, self.1, x, y, self.2)
    }
}

/// What a key did.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Changed,
    Moved,
    Copy(String),
    Cut(String),
    Paste,
    /// Not the editor's (Escape, Tab, a shortcut).
    Ignored,
}

/// A box being typed in.
#[derive(Clone, Default, Debug)]
pub struct Editor {
    text: String,
    cursor: usize,
    anchor: usize,
    /// Texts before each step: with their cursor.
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    /// Letters typed in a row are one step.
    typing: bool,
    pub single: bool,
    /// Shift and Enter put this in: a line break inside the paragraph.
    pub soft: Option<char>,
}

fn before(s: &str, at: usize) -> usize {
    s[..at].char_indices().next_back().map_or(0, |(i, _)| i)
}

fn after(s: &str, at: usize) -> usize {
    s[at..].chars().next().map_or(at, |c| at + c.len_utf8())
}

fn word_left(s: &str, at: usize) -> usize {
    let t = s[..at].trim_end_matches(|c: char| !c.is_alphanumeric());
    t.trim_end_matches(char::is_alphanumeric).len()
}

fn word_right(s: &str, at: usize) -> usize {
    let t = s[at..].trim_start_matches(char::is_alphanumeric);
    s.len() - t.trim_start_matches(|c: char| !c.is_alphanumeric()).len()
}

impl Editor {
    pub fn new(text: &str) -> Editor {
        Editor { text: text.to_string(), cursor: text.len(), anchor: text.len(), ..Editor::default() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn selection(&self) -> Option<(usize, usize)> {
        (self.cursor != self.anchor).then(|| (self.cursor.min(self.anchor), self.cursor.max(self.anchor)))
    }

    pub fn select_all(&mut self) {
        (self.anchor, self.cursor) = (0, self.text.len());
    }

    fn step(&mut self) {
        self.undo.push((self.text.clone(), self.cursor));
        if self.undo.len() > 100 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.typing = false;
    }

    /// Puts `s` in place of the selection.
    pub fn insert(&mut self, s: &str) {
        let s: String = s.chars().filter(|c| (*c == '\n' && !self.single) || !c.is_control() || (self.soft.is_some() && (Some(*c) == self.soft || *c == '\t'))).collect();
        let one = s.chars().count() == 1 && s != "\n" && s != " ";
        if !(one && self.typing && self.cursor == self.anchor) {
            self.step();
        }
        let (a, b) = self.selection().unwrap_or((self.cursor, self.cursor));
        self.text.replace_range(a..b, &s);
        self.cursor = a + s.len();
        self.anchor = self.cursor;
        self.typing = one;
    }

    fn cut_range(&mut self, a: usize, b: usize) {
        if a < b {
            self.step();
            self.text.replace_range(a..b, "");
            (self.cursor, self.anchor) = (a, a);
        }
    }

    pub fn place(&mut self, at: usize, extend: bool) {
        self.cursor = at.min(self.text.len());
        self.typing = false;
        if !extend {
            self.anchor = self.cursor;
        }
    }

    pub fn select_word(&mut self) {
        let s = &self.text;
        let a = s[..self.cursor].trim_end_matches(char::is_alphanumeric).len();
        let b = s.len() - s[self.cursor..].trim_start_matches(char::is_alphanumeric).len();
        (self.anchor, self.cursor) = (a, b);
    }

    pub fn key(&mut self, k: Key, l: &Layout, st: &Style, m: &impl Metrics) -> Event {
        self.press(k, &Plain(l, st, m))
    }

    /// The same for text laid out any way.
    pub fn press(&mut self, k: Key, l: &impl Lines) -> Event {
        let _page = crate::theme::unscaled();
        let letter = k.letter.map(|c| c.to_ascii_lowercase());
        if k.ctrl && !k.alt {
            match letter {
                Some('a') => {
                    self.select_all();
                    return Event::Moved;
                }
                Some('c') => return self.selection().map_or(Event::Ignored, |(a, b)| Event::Copy(self.text[a..b].into())),
                Some('x') => {
                    let Some((a, b)) = self.selection() else { return Event::Ignored };
                    let s = self.text[a..b].to_string();
                    self.cut_range(a, b);
                    return Event::Cut(s);
                }
                Some('v') => return Event::Paste,
                Some('z' | 'y') => {
                    let back = letter == Some('z') && !k.shift;
                    let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
                    let Some((s, c)) = from.pop() else { return Event::Ignored };
                    to.push((std::mem::replace(&mut self.text, s), self.cursor));
                    (self.cursor, self.anchor, self.typing) = (c, c, false);
                    return Event::Changed;
                }
                _ => {}
            }
        }
        let vertical = |e: &Editor, d: i32| {
            let n = l.line_of(e.cursor) as i32 + d;
            if n < 0 {
                return 0;
            }
            let Some(t) = l.line(n as usize) else { return e.text.len() };
            let x = l.caret(&e.text, e.cursor).0;
            l.at(&e.text, x, t.2)
        };
        let to = match (k.code, k.ctrl) {
            (code::LEFT, _) if !k.shift && self.selection().is_some() => self.selection().map_or(0, |s| s.0),
            (code::RIGHT, _) if !k.shift && self.selection().is_some() => self.selection().map_or(0, |s| s.1),
            (code::LEFT, false) => before(&self.text, self.cursor),
            (code::RIGHT, false) => after(&self.text, self.cursor),
            (code::LEFT, true) => word_left(&self.text, self.cursor),
            (code::RIGHT, true) => word_right(&self.text, self.cursor),
            (code::UP, _) => vertical(self, -1),
            (code::DOWN, _) => vertical(self, 1),
            (code::HOME, false) => l.line(l.line_of(self.cursor)).map_or(0, |l| l.0),
            (code::END, false) => l.line(l.line_of(self.cursor)).map_or(0, |l| l.1),
            (code::HOME, true) => 0,
            (code::END, true) => self.text.len(),
            (code::BACKSPACE, w) => {
                let (a, b) = self.selection().unwrap_or((if w { word_left(&self.text, self.cursor) } else { before(&self.text, self.cursor) }, self.cursor));
                self.cut_range(a, b);
                return Event::Changed;
            }
            (code::DELETE, w) => {
                let (a, b) = self.selection().unwrap_or((self.cursor, if w { word_right(&self.text, self.cursor) } else { after(&self.text, self.cursor) }));
                self.cut_range(a, b);
                return Event::Changed;
            }
            (code::ENTER, false) if !self.single => {
                let c = self.soft.filter(|_| k.shift).unwrap_or('\n');
                self.insert(c.encode_utf8(&mut [0; 4]));
                return Event::Changed;
            }
            _ => {
                let Some(c) = k.ch.filter(|c| !c.is_control() && (!k.ctrl || k.alt)) else { return Event::Ignored };
                self.insert(c.encode_utf8(&mut [0; 4]));
                return Event::Changed;
            }
        };
        self.place(to, k.shift);
        Event::Moved
    }

    /// Paints the selection (or the cursor) of an editor laid out as `l`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint_marks(&self, cv: &mut Canvas, m: &impl Metrics, l: &Layout, st: &Style, x: f32, y: f32, z: f32, accent: Color) {
        let _page = crate::theme::unscaled();
        if let Some((a, b)) = self.selection() {
            for r in l.range(&self.text, st, a, b, m) {
                fill_rect(cv, x + r.0 * z, y + r.1 * z, r.2 * z, r.3 * z, fade(accent, 0.35));
            }
            return;
        }
        let (cx, cy, h) = l.caret(&self.text, st, self.cursor, m);
        fill_rect(cv, (x + cx * z).round() - 1.0, (y + (cy + h * 0.08) * z).round(), 2.0, (h * 0.84 * z).round(), st.color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ten;
    impl Metrics for Ten {
        fn adv(&self, _: char, size: f32, _: Weight) -> f32 {
            size
        }
    }

    fn st() -> Style {
        Style { line: 2.0, ..Style::new(10.0, Color::BLACK) }
    }

    fn press(code: u32) -> Key {
        Key { code, ch: None, letter: None, ctrl: false, shift: false, alt: false }
    }

    #[test]
    fn letters_closer_together() {
        let st = Style { spacing: -0.2, align: 2, ..st() };
        let l = layout("abcd ef", &st, 40.0, 100.0, &Ten);
        assert_eq!(l.lines.iter().map(|l| (l.start, l.end, l.x)).collect::<Vec<_>>(), [(0, 4, 8.0), (5, 7, 24.0)]);
        assert_eq!(l.caret("abcd ef", &st, 2, &Ten).0, 24.0);
        assert_eq!(l.at("abcd ef", &st, 25.0, 5.0, &Ten), 2);
    }

    #[test]
    fn aligns_wraps_and_shrinks() {
        let s = "aaaa bbbb\ncc";
        let l = layout(s, &Style { align: 2, valign: 2, gap: 5.0, ..st() }, 60.0, 100.0, &Ten);
        assert_eq!(l.lines.iter().map(|x| &s[x.start..x.end]).collect::<Vec<_>>(), ["aaaa", "bbbb", "cc"]);
        assert_eq!((l.height, l.lines[0].y, l.lines[2].x), (65.0, 35.0, 40.0));
        let l = layout(s, &Style { shrink: 0.4, ..st() }, 60.0, 30.0, &Ten);
        assert!(l.scale < 1.0 && l.height <= 30.5, "{l:?}");
        let b = layout("x", &Style { bullets: Some((24.0, Color::BLACK)), ..st() }, 60.0, 30.0, &Ten);
        assert_eq!(b.lines[0].x, 24.0);
    }

    #[test]
    fn types_moves_and_undoes() {
        let st = st();
        let mut e = Editor::new("one two");
        let lay = |e: &Editor| layout(e.text(), &st, 100.0, 100.0, &Ten);
        e.insert("!");
        e.insert("?");
        assert_eq!(e.text(), "one two!?");
        let l = lay(&e);
        e.key(Key { ctrl: true, letter: Some('z'), ..press(0) }, &l, &st, &Ten);
        assert_eq!(e.text(), "one two");
        e.key(Key { ctrl: true, ..press(code::LEFT) }, &l, &st, &Ten);
        assert_eq!(e.cursor(), 4);
        assert_eq!(e.key(press(code::ENTER), &l, &st, &Ten), Event::Changed);
        assert_eq!(e.text(), "one \ntwo");
        let l = lay(&e);
        e.key(press(code::UP), &l, &st, &Ten);
        assert_eq!(e.cursor(), 0);
        e.key(Key { shift: true, ..press(code::DOWN) }, &l, &st, &Ten);
        assert_eq!(e.selection(), Some((0, 5)));
        assert_eq!(l.range(e.text(), &st, 0, 5, &Ten).len(), 1);
        e.key(press(code::BACKSPACE), &l, &st, &Ten);
        assert_eq!(e.text(), "two");
        assert_eq!(lay(&e).at(e.text(), &st, 16.0, 3.0, &Ten), 2);
    }
}
