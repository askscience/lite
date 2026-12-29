//! A read-only rich text view: paragraphs of styled spans (bold, italic,
//! monospace, links), headings, lists, quotes, code blocks, rules and pictures,
//! laid out into positioned lines for a width and painted line by line.
//!
//! LiteAura shows such text as browser HTML (an article in Feeds, a message in
//! Mail); here the app turns its source into a [`Doc`] (lite-ui reads no HTML
//! nor Markdown itself) and lite-ui does the rest:
//!
//! ```ignore
//! let mut doc = Doc::default();
//! doc.push(Block::para(vec![Span::new("Hello ", Style::default()), Span::link("there", doc.link("https://x.y"))]));
//! let lay = richtext::layout(&doc, 16.0, 620.0, &text);     // once per document and width
//! richtext::paint(cv, &mut text, &lay, (x, y - scroll), &Colors::current(), |cv, i, r| draw_picture(cv, i, r));
//! match richtext::hit(&lay, px - x, py - y + scroll) { Some(Hit::Link(i)) => open(&doc.links[i as usize]), _ => {} }
//! for (i, r) in lay.images() { /* the boxes pictures go in: ask for the ones in view */ }
//! ```
//!
//! Painting skips the lines outside the canvas's damaged area, so a scroll
//! frame costs the lines that show. A picture is a box of its own size (or a
//! 16:9 placeholder until its size is known), scaled down to the width; the app
//! draws it, or the placeholder stays.

use crate::canvas::{clipped, fill_rect, fill_rrect};
use crate::color::fade;
use crate::emoji;
use crate::text::Metrics;
use crate::tiny_skia::Color;
use crate::{theme, Canvas, Text, Weight, R};

/// Indent of a list level.
const INDENT: f32 = 22.0;
/// Room a quote level takes on the left (its bar and the gap after it).
const QUOTE: f32 = 16.0;
/// Inner padding of a code block.
const CODE_PAD: f32 = 12.0;
/// Pictures never grow taller than this many times the body size.
const IMAGE_MAX_H: f32 = 32.0;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub strike: bool,
    /// Muted text (a caption, a figure's legend).
    pub dim: bool,
    /// A link: its index in [`Doc::links`].
    pub link: Option<u16>,
    /// Heading level 1 to 6; 0 for body text.
    pub heading: u8,
}

impl Style {
    pub fn weight(&self) -> Weight {
        match (self.mono, self.bold || self.heading > 0, self.italic) {
            (true, true, _) => Weight::MonoBold,
            (true, false, _) => Weight::Mono,
            (false, true, true) => Weight::MediumItalic,
            (false, true, false) => Weight::Medium,
            (false, false, true) => Weight::Italic,
            (false, false, false) => Weight::Regular,
        }
    }

    /// The text size for a body size of `base`.
    pub fn size(&self, base: f32) -> f32 {
        let k = match self.heading {
            1 => 1.5,
            2 => 1.35,
            3 => 1.15,
            4..=6 => 1.0,
            // As blocks of code are measured in `layout_with`.
            _ if self.mono => 0.84,
            _ if self.dim => 0.85,
            _ => 1.0,
        };
        (base * k).round()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

impl Span {
    pub fn new(text: impl Into<String>, style: Style) -> Span {
        Span { text: text.into(), style }
    }

    pub fn plain(text: impl Into<String>) -> Span {
        Span::new(text, Style::default())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    /// A paragraph, a heading (by its spans' style), or a list item when it
    /// has a `marker` ("•", "3."). `indent` counts list levels, `quote` quote levels.
    Para { spans: Vec<Span>, indent: u8, quote: u8, marker: Option<String> },
    /// Preformatted text: kept as is, wrapped by character, on a tinted band.
    Code { text: String, quote: u8 },
    /// A table: rows of cells, the first row its head. Columns that do not fit share
    /// the room and their cells wrap.
    Table { rows: Vec<Vec<Vec<Span>>>, quote: u8 },
    /// A thin line across.
    Rule,
    /// Picture `index` of [`Doc::images`]: its natural size when known (0 x 0
    /// otherwise) and its description.
    Image { index: u16, w: u32, h: u32, alt: String, quote: u8 },
    /// Extra space, in body sizes (0.5 = half a line of text).
    Gap(f32),
    /// A paragraph set like a book's ([`Para`]): alignment, first-line indent,
    /// margins, and runs that remember where their text came from.
    Text(Para),
}

impl Block {
    pub fn para(spans: Vec<Span>) -> Block {
        Block::Para { spans, indent: 0, quote: 0, marker: None }
    }
}

/// No source offset: the text was added by the app (a separator, a label).
pub const NO_OFF: u32 = u32::MAX;

/// The typeface family body text is set in ([`Opts::family`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
pub enum Family {
    /// Roboto (the interface's face).
    #[default]
    Sans,
    /// Noto Serif or DejaVu Serif ([`Weight::Serif`]).
    Serif,
    /// DejaVu Sans Mono for everything.
    Mono,
}

impl Family {
    /// The face a run of `st` is drawn in.
    pub fn weight(self, st: &Style) -> Weight {
        let bold = st.bold || st.heading > 0;
        match self {
            Family::Sans => st.weight(),
            Family::Mono => {
                if bold {
                    Weight::MonoBold
                } else {
                    Weight::Mono
                }
            }
            Family::Serif if st.mono => st.weight(),
            Family::Serif => match (bold, st.italic) {
                (true, true) => Weight::SerifBoldItalic,
                (true, false) => Weight::SerifBold,
                (false, true) => Weight::SerifItalic,
                (false, false) => Weight::Serif,
            },
        }
    }
}

/// What a book's text has beside [`Style`]: raised and lowered text (note
/// calls, exponents), underlines, small print.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Look {
    pub sup: bool,
    pub sub: bool,
    pub underline: bool,
    pub small: bool,
}

impl Look {
    /// The text size factor.
    pub fn scale(&self) -> f32 {
        let s = if self.sup || self.sub { 0.72 } else { 1.0 };
        if self.small {
            s * 0.85
        } else {
            s
        }
    }
}

/// Text in one style inside a [`Para`]. `off` is where its first character
/// sits in the app's source text ([`NO_OFF`]: nowhere): every character of
/// `text` stands for one source character after it, so the laid out lines
/// map back to source offsets (positions, highlights, search hits).
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub text: String,
    pub style: Style,
    pub look: Look,
    pub off: u32,
}

impl Run {
    pub fn new(text: impl Into<String>, style: Style, off: u32) -> Run {
        Run { text: text.into(), style, look: Look::default(), off }
    }
}

/// How the lines of a [`Para`] sit in the column.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
    /// Both edges straight: the spaces of every line but the last grow.
    Justify,
}

/// A book paragraph. Lengths are in body sizes (em): `indent` moves the first
/// line (negative hangs it), `left` and `right` narrow the column, `top` and
/// `bottom` are the space around it (adjoining spaces collapse to the larger).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Para {
    pub runs: Vec<Run>,
    pub align: Align,
    pub indent: f32,
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    pub quote: u8,
    /// A list item's marker, left of the first line.
    pub marker: Option<String>,
}

/// A document: its blocks, and the targets its links and pictures point at.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    pub blocks: Vec<Block>,
    pub links: Vec<String>,
    pub images: Vec<String>,
}

impl Doc {
    pub fn push(&mut self, b: Block) {
        self.blocks.push(b);
    }

    /// The index of link `url` (added once).
    pub fn link(&mut self, url: &str) -> u16 {
        index_of(&mut self.links, url)
    }

    /// The index of picture `url` (added once).
    pub fn image(&mut self, url: &str) -> u16 {
        index_of(&mut self.images, url)
    }

    /// Whether there is any text or picture to show.
    pub fn is_empty(&self) -> bool {
        !self.blocks.iter().any(|b| match b {
            Block::Para { spans, .. } => spans.iter().any(|s| !s.text.trim().is_empty()),
            Block::Code { text, .. } => !text.trim().is_empty(),
            Block::Table { rows, .. } => rows.iter().flatten().flatten().any(|s| !s.text.trim().is_empty()),
            Block::Image { .. } => true,
            Block::Text(p) => p.runs.iter().any(|r| !r.text.trim().is_empty()),
            Block::Rule | Block::Gap(_) => false,
        })
    }
}

fn index_of(list: &mut Vec<String>, s: &str) -> u16 {
    match list.iter().position(|x| x == s) {
        Some(i) => i as u16,
        None => {
            list.push(s.to_string());
            (list.len() - 1) as u16
        }
    }
}

// ---------- layout ----------

/// A run of text in one style on a line.
#[derive(Clone, Debug, PartialEq)]
pub struct Frag {
    pub x: f32,
    pub w: f32,
    pub text: String,
    pub style: Style,
    pub look: Look,
    /// The source offset of its first character ([`NO_OFF`]: none).
    pub off: u32,
    /// Extra room after each space (justified lines).
    pub gap: f32,
}

impl Frag {
    /// The text size for a body size of `base`.
    pub fn size(&self, base: f32) -> f32 {
        run_size(&self.style, &self.look, base)
    }

    /// Characters in its text.
    pub fn chars(&self) -> u32 {
        self.text.chars().count() as u32
    }
}

fn run_size(st: &Style, look: &Look, base: f32) -> f32 {
    let s = st.size(base);
    if *look == Look::default() {
        s
    } else {
        (s * look.scale()).round()
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Deco {
    None,
    /// A line of a code block: `first` and `last` round the band's ends.
    Code { first: bool, last: bool },
    Rule,
    /// Picture `index` in the box `(x, w)` of the line (its whole height).
    Image { index: u16, x: f32, w: f32 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub y: f32,
    pub h: f32,
    /// Baseline, from `y`.
    pub base: f32,
    pub frags: Vec<Frag>,
    pub quote: u8,
    pub deco: Deco,
    /// A list marker left of the text.
    pub marker: Option<Frag>,
    /// The source offset of its first character ([`NO_OFF`]: none).
    pub off: u32,
}

impl Line {
    /// Whether it is a line of a heading.
    pub fn is_heading(&self) -> bool {
        self.frags.first().is_some_and(|f| f.style.heading > 0)
    }

    /// The source offsets it covers, `[first, end)`, when it has any.
    pub fn span(&self) -> Option<(u32, u32)> {
        let mut out: Option<(u32, u32)> = None;
        for f in self.frags.iter().filter(|f| f.off != NO_OFF) {
            let (a, b) = (f.off, f.off + f.chars());
            out = Some(out.map_or((a, b), |(x, y)| (x.min(a), y.max(b))));
        }
        out
    }
}

/// A laid out document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub lines: Vec<Line>,
    pub height: f32,
    pub width: f32,
    /// The body text size it was laid out with.
    pub base: f32,
    /// The family its text is drawn in.
    pub family: Family,
}

impl Layout {
    /// The boxes of the pictures, relative to the layout's origin.
    pub fn images(&self) -> impl Iterator<Item = (u16, R)> + '_ {
        self.lines.iter().filter_map(|l| match l.deco {
            Deco::Image { index, x, w } => Some((index, (x, l.y, w, l.h))),
            _ => None,
        })
    }

    /// The first line that ends below `y` (binary search: lines are in order).
    pub fn first_at(&self, y: f32) -> usize {
        self.lines.partition_point(|l| l.y + l.h <= y)
    }

    /// All the text, one line per laid out line (tests, copying).
    pub fn plain_lines(&self) -> Vec<String> {
        self.lines.iter().map(|l| l.frags.iter().map(|f| f.text.as_str()).collect()).collect()
    }

    /// Where pages `page_h` tall start: the `y` of each page's first line
    /// (always at least one page). Lines are never cut; a heading never ends
    /// a page when the text after it goes to the next one.
    pub fn pages(&self, page_h: f32) -> Vec<f32> {
        let mut out = vec![0.0];
        let mut start = 0.0f32;
        for (i, l) in self.lines.iter().enumerate() {
            if l.y + l.h - start <= page_h + 0.5 || l.y <= start {
                continue;
            }
            let mut at = l.y;
            if let Some(prev) = i.checked_sub(1).map(|k| &self.lines[k]) {
                if prev.is_heading() && prev.y > start {
                    // Take the heading (and the heading lines before it) along.
                    let mut k = i - 1;
                    while k > 0 && self.lines[k - 1].is_heading() && self.lines[k - 1].y > start {
                        k -= 1;
                    }
                    at = self.lines[k].y;
                }
            }
            start = at;
            out.push(start);
        }
        out
    }

    /// The line holding source offset `off`, or the first line after it.
    pub fn line_of(&self, off: u32) -> Option<usize> {
        let mut best = None;
        for (i, l) in self.lines.iter().enumerate() {
            if let Some((a, b)) = l.span() {
                if off < b {
                    return Some(if off >= a { i } else { best.unwrap_or(i) });
                }
                best = None;
            } else if best.is_none() {
                best = Some(i);
            }
        }
        None
    }

    /// The source offset at (x, y), relative to the layout's origin: the
    /// nearest character on the nearest line with text.
    pub fn offset_at(&self, x: f32, y: f32, m: &impl Metrics) -> Option<u32> {
        let i = self.first_at(y).min(self.lines.len().checked_sub(1)?);
        let pick = |i: usize| self.lines.get(i).filter(|l| l.span().is_some());
        let line = pick(i).or_else(|| (0..i).rev().find_map(pick)).or_else(|| (i + 1..self.lines.len()).find_map(pick))?;
        let frags: Vec<&Frag> = line.frags.iter().filter(|f| f.off != NO_OFF).collect();
        let f = frags.iter().find(|f| x < f.x + f.w).copied().unwrap_or(frags.last()?);
        if x <= f.x {
            return Some(f.off);
        }
        let (size, w) = (f.size(self.base), self.family.weight(&f.style));
        let mut px = f.x;
        let mut k = 0;
        for (_, c) in emoji::pieces(&f.text) {
            let a = m.piece(c, size, w) + if c == " " { f.gap } else { 0.0 };
            if x < px + a / 2.0 {
                return Some(f.off + k);
            }
            px += a;
            k += c.chars().count() as u32;
        }
        Some(f.off + f.chars())
    }

    /// The x of character `k` of `f` (from its start).
    pub fn char_x(&self, f: &Frag, k: u32, m: &impl Metrics) -> f32 {
        let (size, w) = (f.size(self.base), self.family.weight(&f.style));
        let mut x = f.x;
        let end = f.text.char_indices().nth(k as usize).map_or(f.text.len(), |c| c.0);
        for (_, c) in emoji::pieces(&f.text[..end]) {
            x += m.piece(c, size, w) + if c == " " { f.gap } else { 0.0 };
        }
        x
    }

    /// The boxes covering source offsets `[a, b)` on lines `lines`, relative
    /// to the layout's origin (one per line piece).
    pub fn range_rects_in(&self, a: u32, b: u32, lines: std::ops::Range<usize>, m: &impl Metrics) -> Vec<R> {
        let mut out = Vec::new();
        if b <= a {
            return out;
        }
        for l in &self.lines[lines.start.min(self.lines.len())..lines.end.min(self.lines.len())] {
            let Some((la, lb)) = l.span() else { continue };
            if lb <= a || la >= b {
                continue;
            }
            let mut x0 = f32::MAX;
            let mut x1 = f32::MIN;
            for f in l.frags.iter().filter(|f| f.off != NO_OFF) {
                let (fa, fb) = (f.off, f.off + f.chars());
                if fb <= a || fa >= b {
                    continue;
                }
                let s = self.char_x(f, a.saturating_sub(fa), m);
                let e = if b >= fb { f.x + f.w } else { self.char_x(f, b - fa, m) };
                x0 = x0.min(s);
                x1 = x1.max(e);
            }
            if x1 > x0 {
                out.push((x0, l.y, x1 - x0, l.h));
            }
        }
        out
    }

    /// [`Layout::range_rects_in`] over every line.
    pub fn range_rects(&self, a: u32, b: u32, m: &impl Metrics) -> Vec<R> {
        self.range_rects_in(a, b, 0..self.lines.len(), m)
    }
}

/// How [`layout_with`] sets a document.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Opts {
    /// The body text size.
    pub base: f32,
    /// The column width.
    pub width: f32,
    /// Line height of [`Block::Text`] body lines, in text sizes (0: 1.6).
    pub lead: f32,
    pub family: Family,
    /// The tallest a picture may be (0: 32 body sizes).
    pub image_max_h: f32,
    /// Pictures in the middle of the column (else at its start).
    pub center_images: bool,
}

impl Opts {
    pub fn new(base: f32, width: f32) -> Opts {
        Opts { base, width, lead: 0.0, family: Family::Sans, image_max_h: 0.0, center_images: false }
    }
}

fn line_metrics(size: f32, base: f32) -> (f32, f32) {
    let lead = if size > base { 1.3 } else { 1.6 };
    let h = (theme::text_size(size) * lead).round();
    (h, (h * 0.5 + size * 0.36).round())
}

/// One piece of text to flow: a span or a run.
struct Item<'a> {
    text: &'a str,
    style: Style,
    look: Look,
    off: u32,
}

/// A flowed line: its fragments, its largest text size, and whether a line
/// break or the paragraph's end closed it (such lines are not justified).
struct Flowed {
    frags: Vec<Frag>,
    size: f32,
    hard: bool,
}

/// Wraps items into lines of fragments between `x0` and `x0 + maxw`, the
/// first line starting `first` px further in.
fn flow(items: &[Item<'_>], x0: f32, first: f32, maxw: f32, base: f32, fam: Family, m: &impl Metrics) -> Vec<Flowed> {
    let mut lines: Vec<Flowed> = Vec::new();
    let mut cur: Vec<Frag> = Vec::new();
    let mut x = first;
    let mut at_start = true;
    let mut size_max = 0.0f32;
    let push_line = |lines: &mut Vec<Flowed>, cur: &mut Vec<Frag>, size_max: &mut f32, hard: bool| {
        if let Some(last) = cur.last_mut() {
            let t = last.text.trim_end();
            if t.len() != last.text.len() {
                last.text.truncate(t.len());
            }
        }
        cur.retain(|f| !f.text.is_empty());
        lines.push(Flowed { frags: std::mem::take(cur), size: if *size_max > 0.0 { *size_max } else { base }, hard });
        *size_max = 0.0;
    };
    for item in items {
        let size = run_size(&item.style, &item.look, base);
        let w = fam.weight(&item.style);
        let t = item.text;
        // Tokens: words with the spaces after them, and line breaks (byte ranges).
        let mut start = 0;
        let mut tokens: Vec<(usize, usize)> = Vec::new();
        let mut it = t.char_indices().peekable();
        while let Some((i, c)) = it.next() {
            if c == '\n' {
                if i > start {
                    tokens.push((start, i));
                }
                tokens.push((i, i + 1));
                start = i + 1;
            } else if c == ' ' {
                while it.peek().is_some_and(|&(_, c)| c == ' ') {
                    it.next();
                }
                let end = it.peek().map(|&(j, _)| j).unwrap_or(t.len());
                tokens.push((start, end));
                start = end;
            }
        }
        if start < t.len() {
            tokens.push((start, t.len()));
        }
        // Characters before a byte position (tokens come in order).
        let (mut cb, mut cc) = (0usize, 0u32);
        let mut chars_to = |b: usize| -> u32 {
            cc += t[cb..b].chars().count() as u32;
            cb = b;
            cc
        };
        let off_at = |n: u32| if item.off == NO_OFF { NO_OFF } else { item.off + n };
        for (bs, be) in tokens {
            if &t[bs..be] == "\n" {
                size_max = size_max.max(size);
                push_line(&mut lines, &mut cur, &mut size_max, true);
                x = 0.0;
                at_start = true;
                continue;
            }
            // A line never starts with spaces.
            let mut tb = bs;
            if at_start {
                tb = be - t[bs..be].trim_start().len();
            }
            if tb >= be {
                continue;
            }
            let word = t[tb..be].trim_end();
            let ww = m.width(word, size, w);
            if x + ww > maxw && !at_start {
                push_line(&mut lines, &mut cur, &mut size_max, false);
                x = 0.0;
                at_start = true;
            }
            let tok = &t[tb..be];
            let tok_off = off_at(chars_to(tb));
            if ww > maxw {
                // A word longer than the line: cut it by characters.
                let mut piece = String::new();
                let mut pw = 0.0;
                let mut piece_off = tok_off;
                let mut n = 0;
                for (_, c) in emoji::pieces(tok) {
                    let cw = m.piece(c, size, w);
                    if x + pw + cw > maxw && !piece.is_empty() {
                        cur.push(Frag { x: x0 + x, w: pw, text: std::mem::take(&mut piece), style: item.style, look: item.look, off: piece_off, gap: 0.0 });
                        size_max = size_max.max(size);
                        push_line(&mut lines, &mut cur, &mut size_max, false);
                        x = 0.0;
                        pw = 0.0;
                        piece_off = if tok_off == NO_OFF { NO_OFF } else { tok_off + n };
                    }
                    piece.push_str(c);
                    pw += cw;
                    n += c.chars().count() as u32;
                }
                if !piece.is_empty() {
                    cur.push(Frag { x: x0 + x, w: pw, text: piece, style: item.style, look: item.look, off: piece_off, gap: 0.0 });
                    size_max = size_max.max(size);
                    x += pw;
                    at_start = false;
                }
                continue;
            }
            let tw = m.width(tok, size, w);
            size_max = size_max.max(size);
            let joins = |last: &Frag| {
                last.style == item.style
                    && last.look == item.look
                    && (last.x + last.w - (x0 + x)).abs() < 0.5
                    && match (last.off, tok_off) {
                        (NO_OFF, NO_OFF) => true,
                        (NO_OFF, _) | (_, NO_OFF) => false,
                        (a, b) => a + last.chars() == b,
                    }
            };
            match cur.last_mut() {
                Some(last) if joins(last) => {
                    last.text.push_str(tok);
                    last.w += tw;
                }
                _ => cur.push(Frag { x: x0 + x, w: tw, text: tok.to_string(), style: item.style, look: item.look, off: tok_off, gap: 0.0 }),
            }
            x += tw;
            at_start = false;
        }
    }
    if !cur.is_empty() || lines.is_empty() {
        push_line(&mut lines, &mut cur, &mut size_max, true);
    } else if let Some(l) = lines.last_mut() {
        l.hard = true;
    }
    // Widths after trimming.
    for l in lines.iter_mut() {
        for f in l.frags.iter_mut() {
            f.w = m.width(&f.text, f.size(base), fam.weight(&f.style));
        }
    }
    lines
}

/// Lays `doc` out in a column `maxw` wide, body text `base` px.
pub fn layout(doc: &Doc, base: f32, maxw: f32, m: &impl Metrics) -> Layout {
    layout_with(doc, &Opts::new(base, maxw), m)
}

/// Lays `doc` out as `o` says (a book's family, line height and pictures).
pub fn layout_with(doc: &Doc, o: &Opts, m: &impl Metrics) -> Layout {
    let (base, maxw, fam) = (o.base, o.width, o.family);
    let mut out: Vec<Line> = Vec::new();
    let mut y = 0.0f32;
    let para_gap = (base * 0.8).round();
    let mut prev_item = false;
    // The space already left under the previous block (book paragraphs collapse into it).
    let mut after = 0.0f32;
    for block in &doc.blocks {
        match block {
            Block::Gap(k) => {
                y += (base * k).round();
                after = 0.0;
            }
            Block::Para { spans, indent, quote, marker } => {
                if spans.iter().all(|s| s.text.trim().is_empty()) {
                    continue;
                }
                let heading = spans.iter().map(|s| s.style.heading).max().unwrap_or(0);
                let item = marker.is_some();
                if heading > 0 && !out.is_empty() {
                    y += (base * 0.6).round();
                }
                let qx = *quote as f32 * QUOTE;
                let ix = qx + *indent as f32 * INDENT + if item { INDENT } else { 0.0 };
                let items: Vec<Item<'_>> = spans.iter().map(|s| Item { text: &s.text, style: s.style, look: Look::default(), off: NO_OFF }).collect();
                let lines = flow(&items, ix, 0.0, (maxw - ix).max(40.0), base, fam, m);
                for (k, fl) in lines.into_iter().enumerate() {
                    let (h, b) = line_metrics(fl.size, base);
                    let mk = match marker {
                        Some(t) if k == 0 => Some(marker_frag(t, ix, base, m)),
                        _ => None,
                    };
                    out.push(Line { y, h, base: b, frags: fl.frags, quote: *quote, deco: Deco::None, marker: mk, off: NO_OFF });
                    y += h;
                }
                // List items sit close together; paragraphs get room after them.
                after = if item { (base * 0.25).round() } else if heading > 0 { (base * 0.35).round() } else { para_gap };
                y += after;
                prev_item = item;
            }
            Block::Text(p) => {
                if p.runs.iter().all(|r| r.text.trim().is_empty()) {
                    continue;
                }
                let heading = p.runs.iter().map(|r| r.style.heading).max().unwrap_or(0);
                let lead = if o.lead > 0.0 { o.lead } else { 1.6 };
                let lead = if heading > 0 { lead.min(1.3) } else { lead };
                let top = (p.top * base).round().min(base * 4.0);
                if !out.is_empty() {
                    y += (top - after).max(0.0);
                } else {
                    y += top;
                }
                let qx = p.quote as f32 * QUOTE;
                let ix = (qx + p.left * base + if p.marker.is_some() { INDENT } else { 0.0 }).clamp(0.0, (maxw * 0.5).max(0.0));
                let avail = (maxw - ix - (p.right * base).clamp(0.0, (maxw * 0.3).max(0.0))).max(40.0);
                let first = (p.indent * base).clamp(-ix, avail * 0.5);
                let items: Vec<Item<'_>> = p.runs.iter().map(|r| Item { text: &r.text, style: r.style, look: r.look, off: r.off }).collect();
                let lines = flow(&items, ix, first, avail, base, fam, m);
                let n = lines.len();
                for (k, mut fl) in lines.into_iter().enumerate() {
                    let h = (theme::text_size(fl.size) * lead).round();
                    let b = (h * 0.5 + fl.size * 0.36).round();
                    let start = ix + if k == 0 { first } else { 0.0 };
                    let used = fl.frags.last().map_or(0.0, |f| f.x + f.w - start);
                    let free = (avail - (start - ix) - used).max(0.0);
                    match p.align {
                        Align::Center => fl.frags.iter_mut().for_each(|f| f.x += (free / 2.0).floor()),
                        Align::End => fl.frags.iter_mut().for_each(|f| f.x += free.floor()),
                        Align::Justify if !fl.hard && k + 1 < n => justify(&mut fl.frags, free, base),
                        _ => {}
                    }
                    let mk = match &p.marker {
                        Some(t) if k == 0 => Some(marker_frag(t, ix, base, m)),
                        _ => None,
                    };
                    let off = fl.frags.iter().find(|f| f.off != NO_OFF).map_or(NO_OFF, |f| f.off);
                    out.push(Line { y, h, base: b, frags: fl.frags, quote: p.quote, deco: Deco::None, marker: mk, off });
                    y += h;
                }
                after = (p.bottom * base).round().max(0.0);
                y += after;
                prev_item = false;
            }
            Block::Code { text, quote } => {
                if prev_item {
                    y += para_gap;
                }
                let qx = *quote as f32 * QUOTE;
                let inner = (maxw - qx - 2.0 * CODE_PAD).max(40.0);
                let st = Style { mono: true, ..Style::default() };
                // As it is painted.
                let size = code_size(base);
                let mut rows: Vec<String> = Vec::new();
                for l in text.trim_end_matches('\n').split('\n') {
                    let mut cur = String::new();
                    let mut w = 0.0;
                    for (_, c) in emoji::pieces(l) {
                        let c = if c == "\t" { " " } else { c };
                        let cw = m.piece(c, size, Weight::Mono);
                        if w + cw > inner && !cur.is_empty() {
                            rows.push(std::mem::take(&mut cur));
                            w = 0.0;
                        }
                        cur.push_str(c);
                        w += cw;
                    }
                    rows.push(cur);
                }
                let n = rows.len();
                let lh = (theme::text_size(size) * 1.5).round();
                for (k, r) in rows.into_iter().enumerate() {
                    let (first, last) = (k == 0, k + 1 == n);
                    let pad_t = if first { CODE_PAD - 2.0 } else { 0.0 };
                    let h = lh + pad_t + if last { CODE_PAD - 2.0 } else { 0.0 };
                    let w = m.width(&r, size, Weight::Mono);
                    let frags = if r.is_empty() { Vec::new() } else { vec![Frag { x: qx + CODE_PAD, w, text: r, style: st, look: Look::default(), off: NO_OFF, gap: 0.0 }] };
                    out.push(Line { y, h, base: pad_t + (lh * 0.5 + size * 0.36).round(), frags, quote: *quote, deco: Deco::Code { first, last }, marker: None, off: NO_OFF });
                    y += h;
                }
                after = para_gap;
                y += after;
                prev_item = false;
            }
            Block::Table { rows, quote } => {
                if prev_item {
                    y += para_gap;
                }
                let qx = *quote as f32 * QUOTE;
                let cols = columns(rows, base, fam, m);
                let wide = shared(&cols, maxw - qx);
                for (n, row) in rows.iter().enumerate() {
                    let mut cells: Vec<std::vec::IntoIter<Flowed>> = Vec::new();
                    let mut x = qx;
                    for (cell, w) in row.iter().zip(&wide) {
                        // (A little more than measured, for the rounding.)
                        cells.push(flow(&cell_items(cell, n == 0), x, 0.0, *w + 0.5, base, fam, m).into_iter());
                        x += w + COLUMN_GAP;
                    }
                    let mut first = true;
                    loop {
                        let lines: Vec<Flowed> = cells.iter_mut().filter_map(Iterator::next).collect();
                        if lines.is_empty() {
                            break;
                        }
                        let (h, b) = line_metrics(lines.iter().map(|l| l.size).fold(0.0, f32::max), base);
                        let top = if first && n > 1 { (base * 0.35).round() } else { 0.0 };
                        first = false;
                        y += top;
                        out.push(Line { y, h, base: b, frags: lines.into_iter().flat_map(|l| l.frags).collect(), quote: *quote, deco: Deco::None, marker: None, off: NO_OFF });
                        y += h;
                    }
                    if n == 0 {
                        let h = (base * 0.6).round();
                        out.push(Line { y, h, base: 0.0, frags: Vec::new(), quote: *quote, deco: Deco::Rule, marker: None, off: NO_OFF });
                        y += h;
                    }
                }
                after = para_gap;
                y += after;
                prev_item = false;
            }
            Block::Rule => {
                let h = (base * 2.0).round();
                out.push(Line { y, h, base: 0.0, frags: Vec::new(), quote: 0, deco: Deco::Rule, marker: None, off: NO_OFF });
                y += h;
                after = 0.0;
                prev_item = false;
            }
            Block::Image { index, w, h, quote, .. } => {
                let qx = *quote as f32 * QUOTE;
                let room = (maxw - qx).max(40.0);
                let max_h = if o.image_max_h > 0.0 { o.image_max_h } else { IMAGE_MAX_H * base };
                let (bw, bh) = image_box_in(*w, *h, room, max_h);
                let x = if o.center_images { qx + ((room - bw) / 2.0).floor() } else { qx };
                out.push(Line { y, h: bh, base: 0.0, frags: Vec::new(), quote: *quote, deco: Deco::Image { index: *index, x, w: bw }, marker: None, off: NO_OFF });
                after = para_gap;
                y += bh + after;
                prev_item = false;
            }
        }
    }
    // No room left under the last block.
    if let Some(l) = out.last() {
        y = y.min(l.y + l.h);
    }
    Layout { lines: out, height: y, width: maxw, base, family: fam }
}

/// The text size of a block of code for body text of `base`.
pub fn code_size(base: f32) -> f32 {
    run_size(&Style { mono: true, ..Style::default() }, &Look::default(), base)
}

/// The room between two columns of a table.
const COLUMN_GAP: f32 = 16.0;

fn cell_items(cell: &[Span], head: bool) -> Vec<Item<'_>> {
    cell.iter().map(|s| Item { text: &s.text, style: Style { bold: s.style.bold || head, ..s.style }, look: Look::default(), off: NO_OFF }).collect()
}

/// How wide each column of a table is with nothing wrapped, and its longest word.
fn columns(rows: &[Vec<Vec<Span>>], base: f32, fam: Family, m: &impl Metrics) -> Vec<(f32, f32)> {
    let mut out = vec![(0.0f32, 0.0f32); rows.iter().map(Vec::len).max().unwrap_or(0)];
    for (n, row) in rows.iter().enumerate() {
        for (w, cell) in out.iter_mut().zip(row) {
            let items = cell_items(cell, n == 0);
            let lines = flow(&items, 0.0, 0.0, f32::MAX / 4.0, base, fam, m);
            w.0 = lines.iter().filter_map(|l| l.frags.last()).map(|f| f.x + f.w).fold(w.0, f32::max);
            for i in &items {
                let (size, weight) = (run_size(&i.style, &i.look, base), fam.weight(&i.style));
                w.1 = i.text.split_whitespace().map(|t| m.width(t, size, weight)).fold(w.1, f32::max);
            }
        }
    }
    out
}

/// The columns in `room`: narrow ones keep their width, the others share what is left,
/// more for those with more text, and as far as it goes no word is cut.
fn shared(cols: &[(f32, f32)], room: f32) -> Vec<f32> {
    let mut left = room - COLUMN_GAP * cols.len().saturating_sub(1) as f32;
    let mut out: Vec<f32> = cols.iter().map(|c| c.0).collect();
    if out.iter().sum::<f32>() <= left {
        return out;
    }
    let mut parts: f32 = cols.iter().map(|c| c.0.sqrt()).sum();
    let mut order: Vec<usize> = (0..cols.len()).collect();
    order.sort_by(|a, b| cols[*a].0.total_cmp(&cols[*b].0));
    for (k, i) in order.iter().enumerate() {
        let (full, word) = cols[*i];
        let share = left * full.sqrt() / parts.max(1.0);
        let even = left / (cols.len() - k) as f32;
        out[*i] = full.min(share.max(word.min(even * 1.2))).max(24.0).min(left.max(24.0));
        left -= out[*i];
        parts -= full.sqrt();
    }
    out
}

/// The room a table takes with nothing wrapped, body text `base` px.
pub fn table_width(rows: &[Vec<Vec<Span>>], base: f32, m: &impl Metrics) -> f32 {
    let cols = columns(rows, base, Family::default(), m);
    cols.iter().map(|c| c.0).sum::<f32>() + COLUMN_GAP * cols.len().saturating_sub(1) as f32
}

fn marker_frag(t: &str, ix: f32, base: f32, m: &impl Metrics) -> Frag {
    let st = Style { dim: !t.ends_with('.'), ..Style::default() };
    let w = m.width(t, base, Weight::Regular);
    Frag { x: ix - w - 7.0, w, text: t.to_string(), style: st, look: Look::default(), off: NO_OFF, gap: 0.0 }
}

/// Spreads `free` px over the spaces of a line (none when the line has no
/// space, or when they would grow past a body size and a half each).
fn justify(frags: &mut [Frag], free: f32, base: f32) {
    let spaces: Vec<u32> = frags.iter().map(|f| f.text.chars().filter(|c| *c == ' ').count() as u32).collect();
    let total: u32 = spaces.iter().sum();
    if total == 0 || free <= 0.0 {
        return;
    }
    let gap = free / total as f32;
    if gap > base * 1.5 {
        return;
    }
    let mut before = 0u32;
    for (f, n) in frags.iter_mut().zip(spaces) {
        f.x += before as f32 * gap;
        f.gap = gap;
        f.w += n as f32 * gap;
        before += n;
    }
}

/// The box a picture of natural size `w` x `h` takes in `room` px: never wider
/// than it is, nor than the room, nor taller than [`IMAGE_MAX_H`] body sizes;
/// unknown sizes get a 16:9 box the width of the room.
pub fn image_box(w: u32, h: u32, room: f32, base: f32) -> (f32, f32) {
    image_box_in(w, h, room, IMAGE_MAX_H * base)
}

/// [`image_box`] with the tallest box given in pixels (a page's height).
pub fn image_box_in(w: u32, h: u32, room: f32, max_h: f32) -> (f32, f32) {
    if w == 0 || h == 0 {
        let bw = room.min(max_h * 16.0 / 9.0);
        return (bw.round(), (bw * 9.0 / 16.0).round());
    }
    let (w, h) = (w as f32, h as f32);
    let k = (room / w).min(max_h / h).min(1.0);
    ((w * k).round().max(1.0), (h * k).round().max(1.0))
}

// ---------- painting and hit testing ----------

/// The colors text is drawn in.
#[derive(Clone, Copy, Debug)]
pub struct Colors {
    pub text: Color,
    pub dim: Color,
    pub link: Color,
    /// Code blocks, inline code and picture placeholders.
    pub tint: Color,
    pub rule: Color,
    pub quote: Color,
}

impl Colors {
    /// From the theme: text, muted, accent links, the search field's tint.
    pub fn current() -> Colors {
        let t = theme::current();
        Colors {
            text: t.color("palette.text"),
            dim: t.color("palette.muted"),
            link: t.color("palette.accent"),
            tint: t.color("control.search"),
            rule: t.color("control.separator"),
            quote: t.color("control.separator"),
        }
    }
}

/// Paints the lines of `lay` that meet the canvas's area, the layout's origin
/// at `o`. `picture(cv, index, box)` draws a picture into its box and says
/// whether it did; when it did not, a tinted placeholder shows.
pub fn paint(cv: &mut Canvas, text: &mut Text, lay: &Layout, o: (f32, f32), c: &Colors, mut picture: impl FnMut(&mut Canvas, u16, R) -> bool) {
    let (ox, oy) = o;
    let clip = cv.clip();
    let first = lay.first_at(clip.1 - oy);
    let base = lay.base;
    for line in &lay.lines[first..] {
        let ly = oy + line.y;
        if ly > clip.1 + clip.3 {
            break;
        }
        if !cv.visible(ox, ly, lay.width, line.h) {
            continue;
        }
        for q in 0..line.quote {
            fill_rect(cv, ox + q as f32 * QUOTE, ly, 3.0, line.h, c.quote);
        }
        let qx = line.quote as f32 * QUOTE;
        let in_code = matches!(line.deco, Deco::Code { .. });
        match line.deco {
            Deco::Code { first, last } => {
                // One band over the block's lines, rounded at its two ends.
                let (x, w, r) = (ox + qx, lay.width - qx, 8.0);
                match (first, last) {
                    (false, false) => fill_rect(cv, x, ly, w, line.h, c.tint),
                    (true, true) => fill_rrect(cv, x, ly, w, line.h, r, c.tint),
                    // A taller rounded band, cut to the line: the tint is
                    // translucent, so no two fills may overlap.
                    (true, false) => clipped(cv, (x, ly, w, line.h), |cv| fill_rrect(cv, x, ly, w, line.h + r, r, c.tint)),
                    (false, true) => clipped(cv, (x, ly, w, line.h), |cv| fill_rrect(cv, x, ly - r, w, line.h + r, r, c.tint)),
                }
            }
            Deco::Rule => fill_rect(cv, ox, (ly + line.h / 2.0).round(), lay.width, 1.0, c.rule),
            Deco::Image { index, x, w } => {
                let r = ((ox + x).round(), ly.round(), w, line.h);
                if !picture(cv, index, r) {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, 8.0, c.tint);
                    crate::icon::draw(cv, "ui/image", r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 22.0, c.dim);
                }
            }
            Deco::None => {}
        }
        if let Some(mk) = &line.marker {
            text.draw(cv, &mk.text, ox + mk.x, ly + line.base, base, Weight::Regular, c.dim);
        }
        for f in &line.frags {
            let st = f.style;
            let size = f.size(base);
            let weight = lay.family.weight(&st);
            let (fx, mut b) = (ox + f.x, ly + line.base);
            if f.look.sup {
                b -= (st.size(base) * 0.38).round();
            } else if f.look.sub {
                b += (st.size(base) * 0.18).round();
            }
            if st.mono && !in_code {
                let (big, mid) = (theme::text_size(size), b - size * 0.36);
                fill_rrect(cv, fx - 3.0, mid - big * 0.59, f.w + 6.0, big * 1.3, 4.0, c.tint);
            }
            let color = if st.link.is_some() {
                c.link
            } else if st.dim {
                c.dim
            } else {
                c.text
            };
            if f.gap > 0.0 {
                // A justified line: each space grows by the gap.
                let space = text.advance(' ', size, weight) + f.gap;
                let mut pen = fx;
                for (i, word) in f.text.split(' ').enumerate() {
                    if i > 0 {
                        pen += space;
                    }
                    if !word.is_empty() {
                        pen = text.draw(cv, word, pen, b, size, weight, color);
                    }
                }
            } else {
                text.draw(cv, &f.text, fx, b, size, weight, color);
            }
            if st.strike {
                fill_rect(cv, fx, b - size * 0.3, f.w, 1.0, color);
            }
            if st.link.is_some() || f.look.underline {
                let u = if st.link.is_some() { fade(c.link, 0.6) } else { fade(color, 0.7) };
                fill_rect(cv, fx, b + 2.0, f.w, 1.0, u);
            }
        }
    }
}

/// Paints tinted boxes behind source ranges (highlights, the selection,
/// search hits): `(start, end, color)` in source offsets, only on the lines
/// in the damaged area. Call it before [`paint`], over the background.
pub fn paint_marks(cv: &mut Canvas, m: &impl Metrics, lay: &Layout, o: (f32, f32), marks: &[(u32, u32, Color)]) {
    if marks.is_empty() {
        return;
    }
    let (ox, oy) = o;
    let clip = cv.clip();
    let first = lay.first_at(clip.1 - oy);
    let mut last = first;
    while last < lay.lines.len() && oy + lay.lines[last].y <= clip.1 + clip.3 {
        last += 1;
    }
    for &(a, b, color) in marks {
        for r in lay.range_rects_in(a, b, first..last, m) {
            fill_rrect(cv, (ox + r.0 - 1.0).round(), (oy + r.1).round(), (r.2 + 2.0).round(), r.3.round(), 3.0, color);
        }
    }
}

/// What a press on a laid out document reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// A link: its index in [`Doc::links`].
    Link(u16),
    /// A picture: its index in [`Doc::images`].
    Image(u16),
}

/// What is at (x, y), relative to the layout's origin.
pub fn hit(lay: &Layout, x: f32, y: f32) -> Option<Hit> {
    let i = lay.first_at(y);
    let line = lay.lines.get(i).filter(|l| y >= l.y)?;
    if let Deco::Image { index, x: ix, w } = line.deco {
        return (x >= ix && x <= ix + w).then_some(Hit::Image(index));
    }
    let on = |pad: f32| line.frags.iter().find(|f| x >= f.x - pad && x < f.x + f.w + pad);
    on(0.0).or_else(|| on(2.0)).and_then(|f| f.style.link.map(Hit::Link))
}

/// Each link's areas, relative to the layout's origin (for hover fades).
pub fn link_rects(lay: &Layout, link: u16) -> Vec<R> {
    let mut out = Vec::new();
    for l in &lay.lines {
        for f in &l.frags {
            if f.style.link == Some(link) {
                out.push((f.x - 2.0, l.y, f.w + 4.0, l.h));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _c: char, size: f32, _w: Weight) -> f32 {
            size * 0.5
        }
    }

    fn doc_of(blocks: Vec<Block>) -> Doc {
        Doc { blocks, ..Doc::default() }
    }

    #[test]
    fn paragraphs_wrap_inside_the_width() {
        let words = "parola ".repeat(60) + &"x".repeat(120);
        let d = doc_of(vec![Block::para(vec![Span::plain(words)])]);
        let lay = layout(&d, 16.0, 300.0, &Fixed);
        assert!(lay.lines.len() > 5);
        for l in &lay.lines {
            for f in &l.frags {
                assert!(f.x + f.w <= 300.5, "{} at {} + {}", f.text, f.x, f.w);
                assert!(!f.text.starts_with(' '), "{:?}", f.text);
            }
        }
        assert!(lay.height > 0.0);
    }

    #[test]
    fn styles_stay_on_their_words() {
        let mut d = Doc::default();
        let l = d.link("https://example.com");
        d.push(Block::para(vec![
            Span::plain("Read "),
            Span::new("this", Style { link: Some(l), ..Style::default() }),
            Span::plain(" now, "),
            Span::new("bold", Style { bold: true, ..Style::default() }),
        ]));
        let lay = layout(&d, 16.0, 600.0, &Fixed);
        assert_eq!(lay.plain_lines(), vec!["Read this now, bold"]);
        let link = lay.lines[0].frags.iter().find(|f| f.style.link.is_some()).unwrap();
        assert_eq!(link.text, "this");
        let (x, y) = (link.x + 2.0, lay.lines[0].y + 4.0);
        assert_eq!(hit(&lay, x, y), Some(Hit::Link(0)));
        assert_eq!(hit(&lay, 1.0, y), None);
        assert_eq!(link_rects(&lay, 0).len(), 1);
    }

    #[test]
    fn lists_get_markers_and_headings_are_larger() {
        let d = doc_of(vec![
            Block::para(vec![Span::new("Title", Style { heading: 2, ..Style::default() })]),
            Block::Para { spans: vec![Span::plain("one")], indent: 0, quote: 0, marker: Some("•".into()) },
            Block::Para { spans: vec![Span::plain("two")], indent: 1, quote: 0, marker: Some("2.".into()) },
        ]);
        let lay = layout(&d, 16.0, 400.0, &Fixed);
        let marks: Vec<&str> = lay.lines.iter().filter_map(|l| l.marker.as_ref().map(|m| m.text.as_str())).collect();
        assert_eq!(marks, ["•", "2."]);
        assert!(lay.lines[0].h > lay.lines[1].h);
        assert!(lay.lines[2].frags[0].x > lay.lines[1].frags[0].x);
    }

    #[test]
    fn code_keeps_its_lines_and_pictures_fit() {
        let d = doc_of(vec![
            Block::Code { text: "fn main() {\n    run();\n}\n".into(), quote: 0 },
            Block::Image { index: 0, w: 1600, h: 900, alt: String::new(), quote: 0 },
            Block::Image { index: 1, w: 40, h: 40, alt: String::new(), quote: 0 },
            Block::Image { index: 2, w: 0, h: 0, alt: String::new(), quote: 0 },
            Block::Rule,
        ]);
        let lay = layout(&d, 16.0, 320.0, &Fixed);
        assert_eq!(lay.plain_lines()[..3], ["fn main() {".to_string(), "    run();".to_string(), "}".to_string()]);
        let boxes: Vec<(u16, R)> = lay.images().collect();
        assert_eq!(boxes.len(), 3);
        assert_eq!((boxes[0].1 .2, boxes[0].1 .3), (320.0, 180.0));
        assert_eq!((boxes[1].1 .2, boxes[1].1 .3), (40.0, 40.0));
        assert_eq!((boxes[2].1 .2, boxes[2].1 .3), (320.0, 180.0));
        let (i, r) = boxes[1];
        assert_eq!(hit(&lay, r.0 + 5.0, r.1 + 5.0), Some(Hit::Image(i)));
    }

    #[test]
    fn a_table_stays_in_its_room() {
        let cell = |s: &str| vec![Span::plain(s)];
        let rows = vec![vec![cell("Train"), cell("Speed")], vec![cell("TGV"), cell("320 km/h in service and much more on the day of the record")]];
        let d = doc_of(vec![Block::Table { rows: rows.clone(), quote: 0 }]);
        for room in [160.0, 260.0, 2000.0] {
            let lay = layout(&d, 16.0, room, &Fixed);
            let end = lay.lines.iter().flat_map(|l| &l.frags).map(|f| f.x + f.w).fold(0.0, f32::max);
            assert!(end <= room + 1.0, "{end} in {room}");
            // The second column starts at one place in every row.
            let x: Vec<f32> = lay.lines.iter().filter_map(|l| l.frags.iter().find(|f| f.x > 0.0)).map(|f| f.x).collect();
            assert!(x.windows(2).all(|p| p[0] == p[1]), "{x:?}");
            assert_eq!(lay.lines.len() == 3, room > table_width(&rows, 16.0, &Fixed));
        }
    }

    #[test]
    fn code_is_measured_as_it_is_painted() {
        let lay = layout(&doc_of(vec![Block::Code { text: "x".repeat(200), quote: 0 }]), 17.0, 300.0, &Fixed);
        for f in lay.lines.iter().flat_map(|l| &l.frags) {
            assert!(f.x + Fixed.width(&f.text, f.size(17.0), Weight::Mono) <= 300.0);
        }
    }

    #[test]
    fn tall_pictures_are_capped() {
        let (w, h) = image_box(400, 4000, 600.0, 16.0);
        assert_eq!(h, 512.0);
        assert!((w - 51.0).abs() < 1.0);
    }

    #[test]
    fn empty_documents_say_so() {
        assert!(doc_of(vec![Block::para(vec![Span::plain("  ")]), Block::Rule]).is_empty());
        assert!(!doc_of(vec![Block::Image { index: 0, w: 0, h: 0, alt: String::new(), quote: 0 }]).is_empty());
    }

    #[test]
    fn first_at_finds_the_line() {
        let d = doc_of((0..50).map(|i| Block::para(vec![Span::plain(format!("line {i}"))])).collect());
        let lay = layout(&d, 16.0, 400.0, &Fixed);
        let k = lay.first_at(lay.lines[20].y + 1.0);
        assert_eq!(k, 20);
    }

    fn book(runs: Vec<Run>, align: Align) -> Doc {
        doc_of(vec![Block::Text(Para { runs, align, ..Para::default() })])
    }

    #[test]
    fn book_lines_keep_source_offsets() {
        // "aaa bbb ccc" from offset 100; a second run after a skipped source character.
        let d = book(vec![Run::new("aaa bbb ccc ", Style::default(), 100), Run::new("ddd", Style { italic: true, ..Style::default() }, 113)], Align::Start);
        let lay = layout_with(&d, &Opts::new(10.0, 40.0), &Fixed);
        assert_eq!(lay.plain_lines(), ["aaa bbb", "ccc ddd"]);
        assert_eq!(lay.lines[0].off, 100);
        assert_eq!(lay.lines[1].off, 108);
        assert_eq!(lay.lines[1].frags[1].off, 113);
        assert_eq!(lay.lines[1].span(), Some((108, 116)));
        // Each character is 5 px: the 'b' of "bbb" starts at 20.
        assert_eq!(lay.offset_at(21.0, 2.0, &Fixed), Some(104));
        assert_eq!(lay.offset_at(0.0, lay.lines[1].y + 1.0, &Fixed), Some(108));
        assert_eq!(lay.line_of(105), Some(0));
        assert_eq!(lay.line_of(113), Some(1));
        assert_eq!(lay.line_of(999), None);
        let r = lay.range_rects(104, 110, &Fixed);
        assert_eq!(r.len(), 2);
        assert_eq!((r[0].0, r[0].2), (20.0, 15.0));
        assert_eq!((r[1].0, r[1].2), (0.0, 10.0));
    }

    #[test]
    fn justified_lines_fill_the_column_but_the_last() {
        let words = "aa bb cc dd ee ff gg hh ii jj kk";
        let d = book(vec![Run::new(words, Style::default(), 0)], Align::Justify);
        let lay = layout_with(&d, &Opts::new(10.0, 52.0), &Fixed);
        let n = lay.lines.len();
        assert!(n > 2);
        for l in &lay.lines[..n - 1] {
            let f = l.frags.last().unwrap();
            assert!((f.x + f.w - 52.0).abs() < 0.01, "{} {}", f.x, f.w);
        }
        let last = lay.lines[n - 1].frags.last().unwrap();
        assert!(last.x + last.w < 52.0);
        assert_eq!(last.gap, 0.0);
        // Offsets account for the wider spaces.
        let l0 = &lay.lines[0];
        let f = &l0.frags[0];
        let second = lay.char_x(f, 3, &Fixed);
        assert!(second > 15.0, "{second}");
    }

    #[test]
    fn centered_indented_and_paged() {
        let d = doc_of(vec![
            Block::Text(Para { runs: vec![Run::new("mid", Style { heading: 1, ..Style::default() }, 0)], align: Align::Center, top: 2.0, bottom: 1.0, ..Para::default() }),
            Block::Text(Para { runs: vec![Run::new("word ".repeat(40), Style::default(), 4)], indent: 2.0, top: 0.5, ..Para::default() }),
        ]);
        let mut o = Opts::new(10.0, 100.0);
        o.lead = 1.5;
        o.family = Family::Serif;
        let lay = layout_with(&d, &o, &Fixed);
        assert_eq!(lay.family, Family::Serif);
        let h = &lay.lines[0];
        let hf = &h.frags[0];
        // 3 characters of a 15 px heading at 7.5 px each, centered in 100 px.
        assert!((hf.x - (100.0 - hf.w) / 2.0).abs() <= 1.0, "{}", hf.x);
        assert_eq!(h.y, 20.0);
        // Body: first line indented 20 px; 15 px lines; one em under the heading, not more.
        let b0 = &lay.lines[1];
        assert_eq!(b0.frags[0].x, 20.0);
        assert_eq!(b0.h, 15.0);
        assert_eq!(b0.y, h.y + h.h + 10.0);
        // Pages 60 px tall: no line cut, each page starts on a line.
        let pages = lay.pages(60.0);
        assert!(pages.len() > 2);
        for w in pages.windows(2) {
            assert!(w[1] - w[0] <= 60.0 + 0.5);
            assert!(lay.lines.iter().any(|l| l.y == w[1]));
        }
        assert_eq!(Family::Serif.weight(&Style { italic: true, ..Style::default() }), Weight::SerifItalic);
        assert_eq!(Family::Mono.weight(&Style::default()), Weight::Mono);
    }

    #[test]
    fn a_heading_does_not_end_a_page() {
        let mut blocks = vec![Block::Text(Para { runs: vec![Run::new("one two", Style::default(), 0)], ..Para::default() })];
        blocks.push(Block::Text(Para { runs: vec![Run::new("Head", Style { heading: 2, ..Style::default() }, 8)], ..Para::default() }));
        blocks.push(Block::Text(Para { runs: vec![Run::new("body", Style::default(), 13)], ..Para::default() }));
        let lay = layout_with(&doc_of(blocks), &Opts::new(10.0, 200.0), &Fixed);
        // The page holds the first line and the heading, not the body.
        let page = lay.lines[2].y + lay.lines[2].h - 1.0;
        let pages = lay.pages(page);
        assert_eq!(pages, vec![0.0, lay.lines[1].y]);
    }

    #[test]
    fn pictures_center_and_fit_a_page() {
        let d = doc_of(vec![Block::Image { index: 0, w: 100, h: 400, alt: String::new(), quote: 0 }]);
        let mut o = Opts::new(10.0, 300.0);
        o.image_max_h = 200.0;
        o.center_images = true;
        let lay = layout_with(&d, &o, &Fixed);
        let (_, r) = lay.images().next().unwrap();
        assert_eq!((r.2, r.3), (50.0, 200.0));
        assert_eq!(r.0, 125.0);
    }

    #[test]
    fn raised_text_is_smaller() {
        let d = book(vec![Run::new("x", Style::default(), 0), Run { text: "2".into(), style: Style::default(), look: Look { sup: true, ..Look::default() }, off: 1 }], Align::Start);
        let lay = layout_with(&d, &Opts::new(20.0, 200.0), &Fixed);
        let f = &lay.lines[0].frags;
        assert_eq!(f.len(), 2);
        assert!(f[1].size(20.0) < 20.0);
        assert!(doc_of(vec![Block::Text(Para::default())]).is_empty());
    }
}
