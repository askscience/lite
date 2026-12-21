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
            _ if self.mono => 0.88,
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
    /// A thin line across.
    Rule,
    /// Picture `index` of [`Doc::images`]: its natural size when known (0 x 0
    /// otherwise) and its description.
    Image { index: u16, w: u32, h: u32, alt: String, quote: u8 },
    /// Extra space, in body sizes (0.5 = half a line of text).
    Gap(f32),
}

impl Block {
    pub fn para(spans: Vec<Span>) -> Block {
        Block::Para { spans, indent: 0, quote: 0, marker: None }
    }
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
            Block::Image { .. } => true,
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
}

/// A laid out document.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    pub lines: Vec<Line>,
    pub height: f32,
    pub width: f32,
    /// The body text size it was laid out with.
    pub base: f32,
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
}

fn line_metrics(size: f32, base: f32) -> (f32, f32) {
    let lead = if size > base { 1.3 } else { 1.6 };
    let h = (size * lead).round();
    (h, (h * 0.5 + size * 0.36).round())
}

/// Wraps spans into lines of fragments between `x0` and `x0 + maxw`. Returns
/// each line with its largest text size.
fn flow(spans: &[Span], x0: f32, maxw: f32, base: f32, m: &impl Metrics) -> Vec<(Vec<Frag>, f32)> {
    let mut lines: Vec<(Vec<Frag>, f32)> = Vec::new();
    let mut cur: Vec<Frag> = Vec::new();
    let mut x = 0.0f32;
    let mut size_max = 0.0f32;
    let push_line = |lines: &mut Vec<(Vec<Frag>, f32)>, cur: &mut Vec<Frag>, size_max: &mut f32| {
        if let Some(last) = cur.last_mut() {
            let t = last.text.trim_end();
            if t.len() != last.text.len() {
                last.text.truncate(t.len());
            }
        }
        cur.retain(|f| !f.text.is_empty());
        lines.push((std::mem::take(cur), if *size_max > 0.0 { *size_max } else { base }));
        *size_max = 0.0;
    };
    for span in spans {
        let size = span.style.size(base);
        let w = span.style.weight();
        let t = span.text.as_str();
        // Tokens: words with the spaces after them, and line breaks.
        let mut start = 0;
        let mut tokens: Vec<&str> = Vec::new();
        let mut it = t.char_indices().peekable();
        while let Some((i, c)) = it.next() {
            if c == '\n' {
                if i > start {
                    tokens.push(&t[start..i]);
                }
                tokens.push("\n");
                start = i + 1;
            } else if c == ' ' {
                while it.peek().is_some_and(|&(_, c)| c == ' ') {
                    it.next();
                }
                let end = it.peek().map(|&(j, _)| j).unwrap_or(t.len());
                tokens.push(&t[start..end]);
                start = end;
            }
        }
        if start < t.len() {
            tokens.push(&t[start..]);
        }
        for tok in tokens {
            if tok == "\n" {
                size_max = size_max.max(size);
                push_line(&mut lines, &mut cur, &mut size_max);
                x = 0.0;
                continue;
            }
            // A line never starts with spaces.
            let tok = if x == 0.0 { tok.trim_start() } else { tok };
            if tok.is_empty() {
                continue;
            }
            let word = tok.trim_end();
            let ww = m.width(word, size, w);
            if x + ww > maxw && x > 0.0 {
                push_line(&mut lines, &mut cur, &mut size_max);
                x = 0.0;
            }
            let tok = if x == 0.0 { tok.trim_start() } else { tok };
            if ww > maxw {
                // A word longer than the line: cut it by characters.
                let mut piece = String::new();
                let mut pw = 0.0;
                for c in tok.chars() {
                    let cw = m.adv(c, size, w);
                    if x + pw + cw > maxw && !piece.is_empty() {
                        cur.push(Frag { x: x0 + x, w: pw, text: std::mem::take(&mut piece), style: span.style });
                        size_max = size_max.max(size);
                        push_line(&mut lines, &mut cur, &mut size_max);
                        x = 0.0;
                        pw = 0.0;
                    }
                    piece.push(c);
                    pw += cw;
                }
                if !piece.is_empty() {
                    cur.push(Frag { x: x0 + x, w: pw, text: piece, style: span.style });
                    size_max = size_max.max(size);
                    x += pw;
                }
                continue;
            }
            let tw = m.width(tok, size, w);
            size_max = size_max.max(size);
            match cur.last_mut() {
                Some(last) if last.style == span.style && (last.x + last.w - (x0 + x)).abs() < 0.5 => {
                    last.text.push_str(tok);
                    last.w += tw;
                }
                _ => cur.push(Frag { x: x0 + x, w: tw, text: tok.to_string(), style: span.style }),
            }
            x += tw;
        }
    }
    if !cur.is_empty() || lines.is_empty() {
        push_line(&mut lines, &mut cur, &mut size_max);
    }
    // Widths after trimming.
    for (frags, _) in lines.iter_mut() {
        for f in frags.iter_mut() {
            f.w = m.width(&f.text, f.style.size(base), f.style.weight());
        }
    }
    lines
}

/// Lays `doc` out in a column `maxw` wide, body text `base` px.
pub fn layout(doc: &Doc, base: f32, maxw: f32, m: &impl Metrics) -> Layout {
    let mut out: Vec<Line> = Vec::new();
    let mut y = 0.0f32;
    let para_gap = (base * 0.8).round();
    let mut prev_item = false;
    for block in &doc.blocks {
        match block {
            Block::Gap(k) => y += (base * k).round(),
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
                let lines = flow(spans, ix, (maxw - ix).max(40.0), base, m);
                for (k, (frags, size)) in lines.into_iter().enumerate() {
                    let (h, b) = line_metrics(size, base);
                    let mk = match marker {
                        Some(t) if k == 0 => {
                            let st = Style { dim: !t.ends_with('.'), ..Style::default() };
                            let w = m.width(t, base, Weight::Regular);
                            Some(Frag { x: ix - w - 7.0, w, text: t.clone(), style: st })
                        }
                        _ => None,
                    };
                    out.push(Line { y, h, base: b, frags, quote: *quote, deco: Deco::None, marker: mk });
                    y += h;
                }
                // List items sit close together; paragraphs get room after them.
                y += if item { (base * 0.25).round() } else if heading > 0 { (base * 0.35).round() } else { para_gap };
                prev_item = item;
            }
            Block::Code { text, quote } => {
                if prev_item {
                    y += para_gap;
                }
                let qx = *quote as f32 * QUOTE;
                let size = (base * 0.84).round();
                let inner = (maxw - qx - 2.0 * CODE_PAD).max(40.0);
                let st = Style { mono: true, ..Style::default() };
                let mut rows: Vec<String> = Vec::new();
                for l in text.trim_end_matches('\n').split('\n') {
                    let mut cur = String::new();
                    let mut w = 0.0;
                    for c in l.chars() {
                        let c = if c == '\t' { ' ' } else { c };
                        let cw = m.adv(c, size, Weight::Mono);
                        if w + cw > inner && !cur.is_empty() {
                            rows.push(std::mem::take(&mut cur));
                            w = 0.0;
                        }
                        cur.push(c);
                        w += cw;
                    }
                    rows.push(cur);
                }
                let n = rows.len();
                let lh = (size * 1.5).round();
                for (k, r) in rows.into_iter().enumerate() {
                    let (first, last) = (k == 0, k + 1 == n);
                    let pad_t = if first { CODE_PAD - 2.0 } else { 0.0 };
                    let h = lh + pad_t + if last { CODE_PAD - 2.0 } else { 0.0 };
                    let w = m.width(&r, size, Weight::Mono);
                    let frags = if r.is_empty() { Vec::new() } else { vec![Frag { x: qx + CODE_PAD, w, text: r, style: st }] };
                    out.push(Line { y, h, base: pad_t + (lh * 0.5 + size * 0.36).round(), frags, quote: *quote, deco: Deco::Code { first, last }, marker: None });
                    y += h;
                }
                y += para_gap;
                prev_item = false;
            }
            Block::Rule => {
                let h = (base * 2.0).round();
                out.push(Line { y, h, base: 0.0, frags: Vec::new(), quote: 0, deco: Deco::Rule, marker: None });
                y += h;
                prev_item = false;
            }
            Block::Image { index, w, h, quote, .. } => {
                let qx = *quote as f32 * QUOTE;
                let room = (maxw - qx).max(40.0);
                let (bw, bh) = image_box(*w, *h, room, base);
                out.push(Line { y, h: bh, base: 0.0, frags: Vec::new(), quote: *quote, deco: Deco::Image { index: *index, x: qx, w: bw }, marker: None });
                y += bh + para_gap;
                prev_item = false;
            }
        }
    }
    // No room left under the last block.
    if let Some(l) = out.last() {
        y = y.min(l.y + l.h);
    }
    Layout { lines: out, height: y, width: maxw, base }
}

/// The box a picture of natural size `w` x `h` takes in `room` px: never wider
/// than it is, nor than the room, nor taller than [`IMAGE_MAX_H`] body sizes;
/// unknown sizes get a 16:9 box the width of the room.
pub fn image_box(w: u32, h: u32, room: f32, base: f32) -> (f32, f32) {
    let max_h = IMAGE_MAX_H * base;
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
            let size = st.size(base);
            let (fx, b) = (ox + f.x, ly + line.base);
            if st.mono && !in_code {
                fill_rrect(cv, fx - 3.0, b - size * 0.95, f.w + 6.0, size * 1.3, 4.0, c.tint);
            }
            let color = if st.link.is_some() {
                c.link
            } else if st.dim {
                c.dim
            } else {
                c.text
            };
            text.draw(cv, &f.text, fx, b, size, st.weight(), color);
            if st.strike {
                fill_rect(cv, fx, b - size * 0.3, f.w, 1.0, color);
            }
            if st.link.is_some() {
                fill_rect(cv, fx, b + 2.0, f.w, 1.0, fade(c.link, 0.6));
            }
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
}
