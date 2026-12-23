//! Text of many styles in a box: the text boxes of a slide made elsewhere, with runs
//! of their own size, weight and color, bullets and numbers, indents, columns and
//! justified lines. One text, like [`crate::boxtext`], which it shares its editor with.
//!
//! A [`Rich`] is the text with its paragraphs; [`layout`] places its lines in the
//! box's own units, so they break at the same words at any zoom.

use resvg::tiny_skia::Color;

use crate::boxtext::{Editor, Lines};
use crate::canvas::{fill_rect, Canvas};
use crate::color::fade;
use crate::text::{Metrics, Text, Weight};
use crate::R;

/// The looks of a stretch of text; sizes in the box's units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub size: f32,
    pub weight: Weight,
    pub color: Color,
    pub underline: bool,
    pub strike: bool,
    pub back: Option<Color>,
    /// Raised (or lowered) by this much of the size, and drawn smaller.
    pub raise: f32,
    /// 1 all capitals, 2 small ones.
    pub caps: u8,
    /// How wide the font it stands for runs, against ours.
    pub narrow: f32,
    /// Between letters.
    pub spacing: f32,
}

impl Look {
    pub fn new(size: f32, color: Color) -> Look {
        Look { size, weight: Weight::Regular, color, underline: false, strike: false, back: None, raise: 0.0, caps: 0, narrow: 1.0, spacing: 0.0 }
    }

    /// The letter drawn for `c` and its size at scale `k`.
    fn glyph(&self, c: char, k: f32) -> (char, f32) {
        let mut size = self.size * k * if self.raise == 0.0 { 1.0 } else { 0.66 };
        if self.narrow != 1.0 {
            // Half of the difference by its size, half by its distances.
            size *= self.narrow.sqrt();
        }
        if self.caps == 0 || !c.is_lowercase() {
            return (c, size);
        }
        let mut up = c.to_uppercase();
        let one = up.next().filter(|_| up.next().is_none()).unwrap_or(c);
        (one, if self.caps == 2 { size * 0.8 } else { size })
    }

    fn adv(&self, c: char, k: f32, m: &impl Metrics) -> f32 {
        let (c, size) = self.glyph(c, k);
        // Measured larger: advances are kept in quarters of a pixel.
        m.adv(c, size * 4.0, self.weight) / 4.0 * self.narrow.sqrt() + self.spacing * k
    }

    fn loose(&self) -> bool {
        self.narrow != 1.0 || self.spacing != 0.0 || self.caps == 2
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Space {
    /// Times the height of a line (between lines), or of the text (around paragraphs).
    Times(f32),
    Exact(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Para {
    /// The stretches of its text: their bytes and looks.
    pub spans: Vec<(usize, Look)>,
    /// What an empty one is as high as.
    pub end: Look,
    /// 0 left, 1 center, 2 right, 3 both.
    pub align: u8,
    pub left: f32,
    pub right: f32,
    /// The first line, from `left`.
    pub first: f32,
    pub line: Space,
    pub before: Space,
    pub after: Space,
    pub bullet: Option<(String, Look)>,
}

impl Para {
    pub fn new(end: Look) -> Para {
        Para { spans: Vec::new(), end, align: 0, left: 0.0, right: 0.0, first: 0.0, line: Space::Times(1.0), before: Space::Times(0.0), after: Space::Times(0.0), bullet: None }
    }
}

/// A text, its paragraphs parted by `\n`; `\u{b}` breaks a line inside one.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Rich {
    pub text: String,
    pub paras: Vec<Para>,
}

/// The box and how it is filled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    pub w: f32,
    pub h: f32,
    /// 0 top, 1 middle, 2 bottom.
    pub valign: u8,
    pub wrap: bool,
    pub columns: u8,
    pub gap: f32,
    /// Text and its distances times this, lines closer by this much.
    pub scale: f32,
    pub closer: f32,
    pub tab: f32,
}

impl Frame {
    pub fn new(w: f32, h: f32) -> Frame {
        Frame { w, h, valign: 0, wrap: true, columns: 1, gap: 0.0, scale: 1.0, closer: 0.0, tab: 64.0 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Line {
    /// The text's bytes, trailing spaces aside, and where the next line starts.
    pub start: usize,
    pub end: usize,
    pub next: usize,
    pub x: f32,
    pub y: f32,
    pub h: f32,
    /// The baseline, from `y`.
    pub base: f32,
    /// Added to each space of a justified line.
    pub spread: f32,
    pub para: usize,
    pub first: bool,
    /// Where tabs count from.
    origin: f32,
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Layout {
    pub lines: Vec<Line>,
    pub height: f32,
    pub scale: f32,
    tab: f32,
}

impl Layout {
    /// The bullet before a line: where it begins, beside the text wherever that is.
    pub fn bullet<'t>(&self, t: &'t Rich, line: &Line, m: &impl Metrics) -> Option<(f32, &'t str, &'t Look)> {
        let p = t.paras.get(line.para).filter(|_| line.first && line.end > line.start)?;
        let (b, look) = p.bullet.as_ref()?;
        let w: f32 = b.chars().map(|c| look.adv(c, self.scale, m)).sum();
        let from = if p.first < 0.0 { (-p.first * self.scale).max(w) } else { w + look.size * self.scale * 0.25 };
        Some((line.x - from, b, look))
    }
}

/// The height of a line of text of size 1.
const HIGH: f32 = 1.2;
const BELOW: f32 = 0.25;

/// Whether a line may break before `c` when `p` is before it.
fn breaks(p: char, c: char) -> bool {
    let wide = |c: char| matches!(c, '\u{2e80}'..='\u{9fff}' | '\u{ac00}'..='\u{d7af}' | '\u{f900}'..='\u{faff}' | '\u{ff00}'..='\u{ff60}' | '\u{20000}'..='\u{3ffff}');
    let closing = matches!(c, '\u{3001}' | '\u{3002}' | '\u{ff0c}' | '\u{ff0e}' | '\u{ff09}' | '\u{300d}' | '\u{300f}' | '\u{ff01}' | '\u{ff1f}');
    (matches!(p, ' ' | '\t' | '\u{200b}') && !matches!(c, ' ' | '\t')) || (matches!(p, '-' | '\u{2010}' | '\u{2013}' | '\u{2014}') && c.is_alphanumeric()) || ((wide(p) || wide(c)) && !closing && !matches!(c, ' ' | '\t'))
}

/// Places the text in the box.
pub fn layout(t: &Rich, f: &Frame, m: &impl Metrics) -> Layout {
    let _page = crate::theme::unscaled();
    let k = f.scale;
    let cols = f.columns.max(1);
    let col_w = ((f.w - f.gap * f32::from(cols - 1)) / f32::from(cols)).max(1.0);
    let mut out = Layout { lines: Vec::new(), height: 0.0, scale: k, tab: f.tab.max(1.0) * k };
    let (mut y, mut at) = (0.0f32, 0usize);
    // The space asked for under the paragraph before.
    let mut under = 0.0f32;
    for (n, text) in t.text.split('\n').enumerate() {
        let Some(p) = t.paras.get(n).or(t.paras.last()) else { break };
        let head = p.spans.first().map_or(p.end, |s| s.1).size * k;
        let space = |s: Space| match s {
            Space::Times(v) => v * head * HIGH,
            Space::Exact(v) => v * k,
        };
        if n > 0 {
            y += under + space(p.before);
        }
        under = space(p.after);
        let (left, right) = (p.left * k, p.right * k);
        let mut origin = left + p.first * k;
        if let Some((b, look)) = &p.bullet {
            let w: f32 = b.chars().map(|c| look.adv(c, k, m)).sum();
            let after = origin + w;
            origin = if after <= left + 0.01 { left } else { after + look.size * k * 0.25 };
        }
        let room = (col_w - right).max(1.0);
        let mut from = 0;
        let mut first = true;
        loop {
            let x0 = if first { origin } else { left };
            // Letters until the line is full.
            let (mut x, mut high, mut deep) = (x0, 0.0f32, 0.0f32);
            let mut to = text.len();
            let mut next = text.len() + 1;
            // The last place to break: bytes, and the line's height up to there.
            let mut cut: Option<(usize, f32, f32)> = None;
            let mut was = '\n';
            for (i, c, look) in letters(text, p, from) {
                if c == '\u{b}' {
                    (to, next) = (i, i + 1);
                    break;
                }
                if i > from && breaks(was, c) {
                    cut = Some((i, high, deep));
                }
                let w = if c == '\t' { (((x - left).max(0.0) / out.tab + 1.001).floor() * out.tab + left) - x } else { look.adv(c, k, m) };
                if f.wrap && x + w > room + 0.05 && i > from && !matches!(c, ' ' | '\t') {
                    match cut {
                        Some((b, h, d)) => (to, next, high, deep) = (b, b, h, d),
                        // A word longer than the line is parted.
                        None => (to, next) = (i, i),
                    }
                    break;
                }
                x += w;
                let size = look.size * k;
                high = high.max(size);
                deep = deep.max(size * (BELOW - look.raise.min(0.0)));
                was = c;
            }
            if high == 0.0 {
                let l = letters(text, p, from).next().map_or(p.end, |l| l.2);
                (high, deep) = (l.size * k, l.size * k * BELOW);
            }
            let end = from + text[from..to].trim_end_matches([' ', '\t']).len();
            let (h, base) = match p.line {
                Space::Times(v) => {
                    let h = high * HIGH * (v - f.closer).max(0.2);
                    (h, h - deep)
                }
                Space::Exact(v) => (v * k, v * k * 0.8),
            };
            let mut line = Line { start: at + from, end: at + end, next: at + next, x: x0, y, h, base, spread: 0.0, para: n, first, origin: left };
            let wide = out.width_of(t, &line, m);
            let free = room - x0 - wide;
            match p.align {
                1 => line.x += free / 2.0,
                2 => line.x += free,
                3 if next == to && free > 0.0 => {
                    let gaps = text[from..end].matches(' ').count();
                    if gaps > 0 {
                        line.spread = free / gaps as f32;
                    }
                }
                _ => {}
            }
            out.lines.push(line);
            y += h;
            first = false;
            if next > text.len() {
                break;
            }
            from = next;
            // A paragraph that ends in a line break has one more line, empty.
        }
        at += text.len() + 1;
    }
    out.height = y;
    if cols > 1 && y > f.h {
        // Lines go on in the next column.
        let (mut col, mut top) = (0u8, 0.0);
        let mut most = 0.0f32;
        for l in &mut out.lines {
            if l.y + l.h - top > f.h + 0.05 && l.y > top && col + 1 < cols {
                col += 1;
                top = l.y;
            }
            l.y -= top;
            l.x += f32::from(col) * (col_w + f.gap);
            most = most.max(l.y + l.h);
        }
        out.height = most;
    }
    let off = match f.valign {
        1 => (f.h - out.height) / 2.0,
        2 => f.h - out.height,
        _ => 0.0,
    };
    if off != 0.0 {
        out.lines.iter_mut().for_each(|l| l.y += off);
    }
    out
}

/// How small the text must be for the box: from 1 down to a quarter.
pub fn shrink(t: &Rich, f: &Frame, m: &impl Metrics) -> f32 {
    let fits = |k: f32| layout(t, &Frame { scale: k, ..*f }, m).height <= f.h + 0.5;
    if fits(1.0) {
        return 1.0;
    }
    // In hundredths, by halves.
    let (mut low, mut high) = (25u32, 100u32);
    while high - low > 1 {
        let k = (low + high) / 2;
        if fits(k as f32 / 100.0) { low = k } else { high = k }
    }
    low as f32 / 100.0
}

/// The letters of a paragraph from byte `from`, with their looks.
fn letters<'a>(text: &'a str, p: &'a Para, from: usize) -> impl Iterator<Item = (usize, char, Look)> + 'a {
    let (mut n, mut end) = (0, p.spans.first().map_or(usize::MAX, |s| s.0));
    text[from..].char_indices().map(move |(i, c)| {
        let i = from + i;
        while i >= end && n + 1 < p.spans.len() {
            n += 1;
            end += p.spans[n].0;
        }
        (i, c, p.spans.get(n).map_or(p.end, |s| s.1))
    })
}

impl Layout {
    /// The letters of a line up to `to`: byte, letter, look, left edge from the line's
    /// start, width.
    fn walk(&self, t: &Rich, l: &Line, to: usize, m: &impl Metrics, mut f: impl FnMut(usize, char, &Look, f32, f32)) -> f32 {
        let Some(p) = t.paras.get(l.para).or(t.paras.last()) else { return 0.0 };
        // Where the paragraph starts in the text.
        let base = t.text[..l.start].rfind('\n').map_or(0, |i| i + 1);
        let text = &t.text[base..];
        let text = &text[..text.find('\n').unwrap_or(text.len())];
        let mut x = 0.0;
        for (i, c, look) in letters(text, p, l.start - base) {
            if base + i >= to {
                break;
            }
            let w = match c {
                '\t' => {
                    let from = (l.x + x - l.origin).max(0.0);
                    ((from / self.tab + 1.001).floor() * self.tab - from).max(0.0)
                }
                '\u{b}' => 0.0,
                ' ' => look.adv(c, self.scale, m) + l.spread,
                _ => look.adv(c, self.scale, m),
            };
            f(base + i, c, &look, x, w);
            x += w;
        }
        x
    }

    fn width_of(&self, t: &Rich, l: &Line, m: &impl Metrics) -> f32 {
        self.walk(t, l, l.end, m, |_, _, _, _, _| {})
    }

    pub fn line_of(&self, at: usize) -> usize {
        self.lines.iter().rposition(|l| l.start <= at).unwrap_or(0)
    }

    /// How wide the text is.
    pub fn width(&self, t: &Rich, m: &impl Metrics) -> f32 {
        let _page = crate::theme::unscaled();
        self.lines.iter().map(|l| l.x + self.width_of(t, l, m)).fold(0.0, f32::max)
    }

    pub fn caret(&self, t: &Rich, at: usize, m: &impl Metrics) -> (f32, f32, f32) {
        let _page = crate::theme::unscaled();
        let Some(l) = self.lines.get(self.line_of(at)) else { return (0.0, 0.0, 10.0) };
        (l.x + self.walk(t, l, at.max(l.start), m, |_, _, _, _, _| {}), l.y, l.h)
    }

    pub fn at(&self, t: &Rich, x: f32, y: f32, m: &impl Metrics) -> usize {
        let _page = crate::theme::unscaled();
        // With columns the line must be under the point across too.
        let far = |l: &&Line| {
            let dy = if y < l.y { l.y - y } else { (y - l.y - l.h).max(0.0) };
            let dx = (l.x - x).max(0.0);
            dy * 4.0 + dx
        };
        let Some(l) = self.lines.iter().min_by(|a, b| far(a).total_cmp(&far(b))) else { return 0 };
        let mut best = l.end;
        let mut found = false;
        self.walk(t, l, l.end, m, |i, _, _, at, w| {
            if !found && x < l.x + at + w / 2.0 {
                (best, found) = (i, true);
            }
        });
        best
    }

    /// The boxes covering `a..b`.
    pub fn range(&self, t: &Rich, a: usize, b: usize, m: &impl Metrics) -> Vec<R> {
        let _page = crate::theme::unscaled();
        self.lines
            .iter()
            .filter(|l| l.start < b && l.next > a)
            .map(|l| {
                let w = |to: usize| self.walk(t, l, to.clamp(l.start, l.end), m, |_, _, _, _, _| {});
                let more = if b > l.end { l.h * 0.2 } else { 0.0 };
                (l.x + w(a), l.y, w(b) - w(a) + more, l.h)
            })
            .collect()
    }
}

/// Paints it with the box's corner at (`x`, `y`), `z` pixels per unit. `upto`: only the
/// first paragraphs.
#[allow(clippy::too_many_arguments)]
pub fn paint(cv: &mut Canvas, text: &mut Text, t: &Rich, l: &Layout, x: f32, y: f32, z: f32, upto: usize) {
    let _page = crate::theme::unscaled();
    let k = l.scale;
    for line in l.lines.iter().filter(|l| l.para < upto) {
        let top = y + line.y * z;
        if !cv.visible(x - 10_000.0, top - line.h * z, 100_000.0, line.h * z * 3.0) {
            continue;
        }
        let base = top + line.base * z;
        if let Some((at, b, look)) = l.bullet(t, line, &*text) {
            text.draw(cv, b, x + at * z, base.round(), look.size * k * z, look.weight, look.color);
        }
        // Words of one look, each where the layout has it.
        let mut words: Vec<(usize, usize, Look, f32, f32)> = Vec::new();
        l.walk(t, line, line.end, &*text, |i, c, look, at, w| {
            let one = c == ' ' || c == '\t' || look.loose();
            match words.last_mut() {
                Some(q) if q.1 == i && q.2 == *look && !one && !t.text[q.0..q.1].ends_with([' ', '\t']) => (q.1, q.4) = (i + c.len_utf8(), at + w - q.3),
                _ => words.push((i, i + c.len_utf8(), *look, at, w)),
            }
        });
        for (_, _, look, at, w) in &words {
            if let Some(c) = look.back {
                fill_rect(cv, x + (line.x + at) * z, top, w * z, line.h * z, c);
            }
        }
        let mut upper = String::new();
        for (a, b, look, at, w) in &words {
            let left = x + (line.x + at) * z;
            let s = &t.text[*a..*b];
            let size = look.glyph('A', k).1 * z;
            let base = base - look.raise * look.size * k * z;
            if !s.starts_with([' ', '\t']) {
                let first = s.chars().next().unwrap_or(' ');
                if look.caps > 0 {
                    upper.clear();
                    upper.extend(s.chars().map(|c| look.glyph(c, 1.0).0));
                }
                let s = if look.caps > 0 { upper.as_str() } else { s };
                text.draw(cv, s, left, base.round(), if look.caps == 2 { look.glyph(first, k).1 * z } else { size }, look.weight, look.color);
            }
            let thick = (size * 0.06).max(1.0).round();
            if look.underline {
                fill_rect(cv, left, (base + size * 0.11).round(), w * z, thick, look.color);
            }
            if look.strike {
                fill_rect(cv, left, (base - size * 0.27).round(), w * z, thick, look.color);
            }
        }
    }
}

/// A text with its layout, for the editor's keys.
pub struct Laid<'a, M: Metrics> {
    pub rich: &'a Rich,
    pub layout: &'a Layout,
    pub m: &'a M,
}

impl<M: Metrics> Lines for Laid<'_, M> {
    fn line(&self, n: usize) -> Option<(usize, usize, f32)> {
        self.layout.lines.get(n).map(|l| (l.start, l.end, l.y + l.h / 2.0))
    }
    fn line_of(&self, at: usize) -> usize {
        self.layout.line_of(at)
    }
    fn caret(&self, _: &str, at: usize) -> (f32, f32, f32) {
        self.layout.caret(self.rich, at, self.m)
    }
    fn at(&self, _: &str, x: f32, y: f32) -> usize {
        self.layout.at(self.rich, x, y, self.m)
    }
}

/// The selection, or the cursor.
#[allow(clippy::too_many_arguments)]
pub fn paint_marks(cv: &mut Canvas, e: &Editor, t: &Rich, l: &Layout, m: &impl Metrics, x: f32, y: f32, z: f32, accent: Color) {
    if let Some((a, b)) = e.selection() {
        for r in l.range(t, a, b, m) {
            fill_rect(cv, x + r.0 * z, y + r.1 * z, r.2 * z, r.3 * z, fade(accent, 0.35));
        }
        return;
    }
    let (cx, cy, h) = l.caret(t, e.cursor(), m);
    let color = t.paras.get(l.lines.get(l.line_of(e.cursor())).map_or(0, |l| l.para)).map_or(accent, |p| p.spans.first().map_or(p.end, |s| s.1).color);
    fill_rect(cv, (x + cx * z).round() - 1.0, (y + (cy + h * 0.08) * z).round(), 2.0, (h * 0.84 * z).round(), color);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{code, Key};

    /// Every letter is half as wide as high.
    struct Half;
    impl Metrics for Half {
        fn adv(&self, _: char, size: f32, _: Weight) -> f32 {
            size / 2.0
        }
    }

    fn rich(text: &str, f: impl Fn(&mut Para)) -> Rich {
        let paras = text.split('\n').map(|t| { let l = Look::new(10.0, Color::BLACK); let mut p = Para { spans: vec![(t.len(), l)], ..Para::new(l) }; f(&mut p); p }).collect();
        Rich { text: text.into(), paras }
    }

    fn lines(t: &Rich, l: &Layout) -> Vec<String> {
        l.lines.iter().map(|l| t.text[l.start..l.end].to_string()).collect()
    }

    #[test]
    fn lines_break_and_align() {
        let t = rich("aaaa bbbb cccc\nd", |_| {});
        let l = layout(&t, &Frame::new(50.0, 100.0), &Half);
        assert_eq!(lines(&t, &l), ["aaaa bbbb", "cccc", "d"]);
        assert_eq!((l.height, l.lines[1].y), (36.0, 12.0));
        let t = rich("aaaa bbbb cccc", |p| p.align = 3);
        let l = layout(&t, &Frame::new(55.0, 100.0), &Half);
        assert!((l.lines[0].spread - 10.0).abs() < 0.01 && l.lines[1].spread == 0.0);
        let t = rich("aaaa", |p| p.align = 2);
        assert_eq!(layout(&t, &Frame::new(55.0, 100.0), &Half).lines[0].x, 35.0);
        // A word longer than the box, a break inside the paragraph, one at its end.
        let t = rich("aaaaaaaaaaaa\u{b}b\u{b}", |_| {});
        let l = layout(&t, &Frame::new(50.0, 100.0), &Half);
        assert_eq!(lines(&t, &l), ["aaaaaaaaaa", "aa", "b", ""]);
        // No wrapping: one line, centered over the box.
        let t = rich("aaaaaaaaaaaa", |p| p.align = 1);
        let l = layout(&t, &Frame { wrap: false, ..Frame::new(40.0, 10.0) }, &Half);
        assert_eq!((l.lines.len(), l.lines[0].x), (1, -10.0));
        assert_eq!(layout(&rich("", |_| {}), &Frame::new(40.0, 10.0), &Half).lines.len(), 1);
    }

    #[test]
    fn bullets_hang_and_columns_fill() {
        let bullet = |p: &mut Para| {
            (p.left, p.first) = (20.0, -20.0);
            p.bullet = Some(("*".into(), Look::new(10.0, Color::BLACK)));
        };
        let t = rich("aaaa bbbb", bullet);
        let l = layout(&t, &Frame::new(45.0, 100.0), &Half);
        assert_eq!(l.lines.iter().map(|l| l.x).collect::<Vec<_>>(), [20.0, 20.0]);
        assert_eq!(l.lines.iter().map(|q| l.bullet(&t, q, &Half).map(|b| b.0)).collect::<Vec<_>>(), [Some(0.0), None]);
        let t = rich("a\nb\nc\nd", |_| {});
        let l = layout(&t, &Frame { columns: 2, gap: 10.0, ..Frame::new(110.0, 24.0) }, &Half);
        assert_eq!(l.lines.iter().map(|l| (l.x, l.y)).collect::<Vec<_>>(), [(0.0, 0.0), (0.0, 12.0), (60.0, 0.0), (60.0, 12.0)]);
        assert!(shrink(&t, &Frame::new(100.0, 24.0), &Half) <= 0.55);
    }

    #[test]
    fn many_looks_in_a_line() {
        let small = Look::new(10.0, Color::BLACK);
        let t = Rich { text: "ab CD".into(), paras: vec![Para { spans: vec![(3, small), (2, Look { size: 20.0, ..small })], ..Para::new(small) }] };
        let l = layout(&t, &Frame::new(100.0, 100.0), &Half);
        assert_eq!((l.lines.len(), l.lines[0].h), (1, 24.0));
        assert_eq!(l.caret(&t, 4, &Half).0, 25.0);
        assert_eq!(l.at(&t, 26.0, 5.0, &Half), 4);
        assert_eq!(l.range(&t, 3, 5, &Half), [(15.0, 0.0, 20.0, 24.0)]);
    }

    #[test]
    fn the_editor_moves_through_it() {
        let t = rich("aaaa bbbb cccc", |_| {});
        let l = layout(&t, &Frame::new(50.0, 100.0), &Half);
        let mut e = Editor::new(&t.text);
        e.soft = Some('\u{b}');
        let press = |code, shift| Key { code, ch: None, letter: None, ctrl: false, shift, alt: false };
        let laid = Laid { rich: &t, layout: &l, m: &Half };
        e.press(press(code::UP, false), &laid);
        assert_eq!(e.cursor(), 4);
        e.press(press(code::DOWN, false), &laid);
        assert_eq!(e.cursor(), 14);
        e.press(press(code::ENTER, true), &laid);
        assert_eq!(e.text(), "aaaa bbbb cccc\u{b}");
    }
}
