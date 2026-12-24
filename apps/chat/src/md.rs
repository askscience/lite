//! Markdown answers: pulldown-cmark turns the text into blocks of styled spans,
//! then `layout` wraps them into positioned lines for a given width.
//!
//! Covered: headings, paragraphs, emphasis, strong, strikethrough, inline code,
//! code blocks, block quotes, bullet, numbered and task lists (nested), tables,
//! links, images (as a link with their description, after a ▣), rules, footnotes,
//! definition lists and raw HTML (shown as text). LaTeX math is taken out before
//! parsing and drawn as Unicode text ([`crate::math`]): inline in place, display
//! math on its own centered line with stacked fractions.

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use lite_ui::Weight;

use crate::math::{self, Found, Item};

pub const SIZE: f32 = lite_ui::chat::SAID;
pub const LH: f32 = lite_ui::chat::SAID_LINE;
/// Math text: DejaVu Sans runs wider than Roboto, so a little smaller.
const MATH_SIZE: f32 = 13.5;
const INDENT: f32 = 20.0;
const QUOTE: f32 = 14.0;
const CELL_PAD: f32 = 8.0;

#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub mono: bool,
    pub strike: bool,
    pub dim: bool,
    pub link: Option<u16>,
    /// Heading level (1..=6), 0 for body text.
    pub heading: u8,
    /// Math, in the math font.
    pub math: bool,
    /// A fraction's rule: a line `w` wide at the baseline, no text.
    pub rule: bool,
    /// Math size: -1 for limits, 1 for a big sign (∑).
    pub step: i8,
}

impl Style {
    pub fn weight(&self) -> Weight {
        if self.math {
            return Weight::Math;
        }
        match (self.mono, self.bold || self.heading > 0, self.italic) {
            (true, true, _) => Weight::MonoBold,
            (true, false, _) => Weight::Mono,
            (false, true, true) => Weight::MediumItalic,
            (false, true, false) => Weight::Medium,
            (false, false, true) => Weight::Italic,
            (false, false, false) => Weight::Regular,
        }
    }
    pub fn size(&self) -> f32 {
        match self.heading {
            1 => 19.0,
            2 => 17.0,
            3 => 15.5,
            _ if self.mono => 13.0,
            _ if self.math => match self.step {
                -1 => MATH_SIZE * 0.72,
                1 => MATH_SIZE * 1.45,
                _ => MATH_SIZE,
            },
            _ => SIZE,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

#[derive(Debug)]
enum Block {
    Para { spans: Vec<Span>, indent: u8, quote: u8, marker: Option<String> },
    Code { text: String, indent: u8, quote: u8 },
    Rule { quote: u8 },
    /// Display math: rows of text and stacked fractions.
    Math { rows: Vec<Vec<Item>>, indent: u8, quote: u8 },
    Table { aligns: Vec<Alignment>, head: Vec<Vec<Span>>, rows: Vec<Vec<Vec<Span>>>, quote: u8 },
    /// Vertical space between blocks.
    Gap,
}

pub struct Doc {
    blocks: Vec<Block>,
    pub links: Vec<String>,
}

#[derive(Default)]
struct TableBuild {
    aligns: Vec<Alignment>,
    head: Vec<Vec<Span>>,
    rows: Vec<Vec<Vec<Span>>>,
    row: Vec<Vec<Span>>,
    in_head: bool,
}

struct Builder {
    blocks: Vec<Block>,
    links: Vec<String>,
    spans: Vec<Span>,
    bold: u32,
    italic: u32,
    strike: u32,
    link: Vec<u16>,
    heading: u8,
    quote: u8,
    /// Open lists: the next number for ordered ones.
    lists: Vec<Option<u64>>,
    marker: Option<String>,
    code: Option<String>,
    table: Option<TableBuild>,
    image: Option<(String, usize)>,
    /// The math spans taken out of the source, by placeholder.
    math: Vec<Found>,
}

impl Builder {
    fn style(&self) -> Style {
        Style {
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            link: self.link.last().copied(),
            heading: self.heading,
            ..Style::default()
        }
    }

    fn push(&mut self, text: &str, mut style: Style) {
        if text.is_empty() {
            return;
        }
        if self.image.is_some() {
            style.dim = true;
        }
        if let Some(last) = self.spans.last_mut() {
            if last.style == style {
                last.text.push_str(text);
                return;
            }
        }
        self.spans.push(Span { text: text.to_string(), style });
    }

    /// Body text, with the math placeholders in it drawn as math.
    fn text(&mut self, t: &str) {
        if self.math.is_empty() {
            return self.push(t, self.style());
        }
        let mut rest = t;
        while let Some((at, c, i)) = rest.char_indices().find_map(|(at, c)| math::index_of(c, &self.math).map(|i| (at, c, i))) {
            self.push(&rest[..at], self.style());
            rest = &rest[at + c.len_utf8()..];
            let f = &self.math[i];
            // Display math is a block of its own, except where only a line fits.
            if f.display && self.table.is_none() && self.heading == 0 && self.image.is_none() {
                let rows = math::display(&f.body);
                self.flush();
                if !rows.is_empty() {
                    let indent = self.lists.len() as u8;
                    self.blocks.push(Block::Math { rows, indent, quote: self.quote });
                }
            } else {
                let s = math::inline(&f.body);
                self.push(&s, Style { math: true, ..self.style() });
            }
        }
        self.push(rest, self.style());
    }

    fn gap(&mut self) {
        if !self.blocks.is_empty() && !matches!(self.blocks.last(), Some(Block::Gap)) {
            self.blocks.push(Block::Gap);
        }
    }

    /// Ends the current run of inline text as a paragraph.
    fn flush(&mut self) {
        if self.spans.iter().all(|s| s.text.trim().is_empty()) && self.marker.is_none() {
            self.spans.clear();
            return;
        }
        let spans = std::mem::take(&mut self.spans);
        if let Some(t) = self.table.as_mut() {
            t.row.push(spans);
            return;
        }
        let indent = self.lists.len() as u8;
        self.blocks.push(Block::Para { spans, indent, quote: self.quote, marker: self.marker.take() });
    }

    fn start(&mut self, tag: Tag) {
        match tag {
            Tag::Paragraph => {
                if self.lists.is_empty() && self.table.is_none() {
                    self.gap();
                }
            }
            Tag::Heading { level, .. } => {
                self.flush();
                self.gap();
                self.heading = match level {
                    HeadingLevel::H1 => 1,
                    HeadingLevel::H2 => 2,
                    HeadingLevel::H3 => 3,
                    HeadingLevel::H4 => 4,
                    HeadingLevel::H5 => 5,
                    HeadingLevel::H6 => 6,
                };
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.gap();
                self.quote += 1;
            }
            Tag::CodeBlock(kind) => {
                self.flush();
                if self.lists.is_empty() {
                    self.gap();
                }
                let _ = matches!(kind, CodeBlockKind::Fenced(_));
                self.code = Some(String::new());
            }
            Tag::HtmlBlock => self.flush(),
            Tag::List(start) => {
                self.flush();
                if self.lists.is_empty() {
                    self.gap();
                }
                self.lists.push(start);
            }
            Tag::Item => {
                self.flush();
                let depth = self.lists.len();
                self.marker = Some(match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{n}.");
                        *n += 1;
                        m
                    }
                    _ => ["•", "◦", "▪"][(depth.max(1) - 1) % 3].to_string(),
                });
            }
            Tag::FootnoteDefinition(label) => {
                self.flush();
                self.gap();
                self.push(&format!("[{label}] "), Style { dim: true, ..Style::default() });
            }
            Tag::DefinitionList => {
                self.flush();
                self.gap();
            }
            Tag::DefinitionListTitle => {
                self.flush();
                self.bold += 1;
            }
            Tag::DefinitionListDefinition => {
                self.flush();
                self.lists.push(None);
            }
            Tag::Table(aligns) => {
                self.flush();
                self.gap();
                self.table = Some(TableBuild { aligns, ..Default::default() });
            }
            Tag::TableHead => {
                if let Some(t) = self.table.as_mut() {
                    t.in_head = true;
                }
            }
            Tag::TableRow | Tag::TableCell => {}
            Tag::Emphasis => self.italic += 1,
            Tag::Strong => self.bold += 1,
            Tag::Strikethrough => self.strike += 1,
            Tag::Superscript => self.push("^", self.style()),
            Tag::Subscript => self.push("_", self.style()),
            Tag::Link { dest_url, .. } => {
                self.links.push(math::restore(&dest_url, &self.math).into_owned());
                self.link.push((self.links.len() - 1) as u16);
            }
            Tag::Image { dest_url, .. } => {
                let url = math::restore(&dest_url, &self.math).into_owned();
                self.links.push(url.clone());
                self.link.push((self.links.len() - 1) as u16);
                self.image = Some((url, self.spans.len()));
                self.push("▣ ", self.style());
            }
            Tag::MetadataBlock(_) => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => {
                if self.table.is_none() {
                    self.flush();
                }
            }
            TagEnd::Heading(_) => {
                self.flush();
                self.heading = 0;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
                self.gap();
            }
            TagEnd::CodeBlock => {
                let text = self.code.take().unwrap_or_default();
                let text = text.strip_suffix('\n').unwrap_or(&text).replace('\t', "    ");
                let indent = self.lists.len() as u8;
                self.blocks.push(Block::Code { text, indent, quote: self.quote });
            }
            TagEnd::HtmlBlock => self.flush(),
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
                if self.lists.is_empty() {
                    self.gap();
                }
            }
            TagEnd::Item => self.flush(),
            TagEnd::FootnoteDefinition => self.flush(),
            TagEnd::DefinitionList => self.gap(),
            TagEnd::DefinitionListTitle => {
                self.flush();
                self.bold = self.bold.saturating_sub(1);
            }
            TagEnd::DefinitionListDefinition => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Table => {
                if let Some(t) = self.table.take() {
                    self.blocks.push(Block::Table { aligns: t.aligns, head: t.head, rows: t.rows, quote: self.quote });
                }
                self.gap();
            }
            TagEnd::TableHead => {
                if let Some(t) = self.table.as_mut() {
                    t.head = std::mem::take(&mut t.row);
                    t.in_head = false;
                }
            }
            TagEnd::TableRow => {
                if let Some(t) = self.table.as_mut() {
                    let row = std::mem::take(&mut t.row);
                    t.rows.push(row);
                }
            }
            TagEnd::TableCell => {
                let spans = std::mem::take(&mut self.spans);
                if let Some(t) = self.table.as_mut() {
                    t.row.push(spans);
                }
            }
            TagEnd::Emphasis => self.italic = self.italic.saturating_sub(1),
            TagEnd::Strong => self.bold = self.bold.saturating_sub(1),
            TagEnd::Strikethrough => self.strike = self.strike.saturating_sub(1),
            TagEnd::Superscript | TagEnd::Subscript => {}
            TagEnd::Link => {
                self.link.pop();
            }
            TagEnd::Image => {
                // An image without a description shows its address.
                if let Some((url, at)) = self.image.take() {
                    if self.spans.len() <= at + 1 && self.spans.get(at).is_some_and(|s| s.text.trim() == "▣") {
                        let name = url.rsplit('/').next().unwrap_or(&url).to_string();
                        self.push(&name, Style { dim: true, ..self.style() });
                    }
                }
                self.link.pop();
            }
            TagEnd::MetadataBlock(_) => {}
        }
    }
}

pub fn parse(src: &str) -> Doc {
    // Math first, so its backslashes and underscores reach the converter intact.
    let (src, found) = math::extract(src);
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_DEFINITION_LIST
        | Options::ENABLE_GFM
        | Options::ENABLE_SUPERSCRIPT
        | Options::ENABLE_SUBSCRIPT;
    let mut b = Builder {
        blocks: Vec::new(),
        links: Vec::new(),
        spans: Vec::new(),
        bold: 0,
        italic: 0,
        strike: 0,
        link: Vec::new(),
        heading: 0,
        quote: 0,
        lists: Vec::new(),
        marker: None,
        code: None,
        table: None,
        image: None,
        math: found,
    };
    for ev in Parser::new_ext(&src, opts) {
        match ev {
            Event::Start(t) => b.start(t),
            Event::End(t) => b.end(t),
            Event::Text(t) => {
                if let Some(c) = b.code.as_mut() {
                    c.push_str(&math::restore(&t, &b.math));
                } else {
                    b.text(&t);
                }
            }
            // Thin spaces around inline code leave room for its background.
            Event::Code(t) => {
                b.push("\u{2009}", b.style());
                b.push(&math::restore(&t, &b.math), Style { mono: true, ..b.style() });
                b.push("\u{2009}", b.style());
            }
            // Not enabled: math is found before parsing.
            Event::InlineMath(t) | Event::DisplayMath(t) => b.push(&t, b.style()),
            Event::Html(t) | Event::InlineHtml(t) => {
                let t = math::restore(&t, &b.math).replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n");
                b.push(&t, Style { dim: true, ..b.style() });
            }
            Event::FootnoteReference(l) => b.push(&format!("[{l}]"), Style { dim: true, ..b.style() }),
            Event::SoftBreak => b.push(" ", b.style()),
            Event::HardBreak => b.push("\n", b.style()),
            Event::Rule => {
                b.flush();
                b.blocks.push(Block::Rule { quote: b.quote });
            }
            Event::TaskListMarker(done) => {
                b.marker = Some(if done { "☑" } else { "☐" }.to_string());
            }
        }
    }
    b.flush();
    while matches!(b.blocks.last(), Some(Block::Gap)) {
        b.blocks.pop();
    }
    if matches!(b.blocks.first(), Some(Block::Gap)) {
        b.blocks.remove(0);
    }
    Doc { blocks: b.blocks, links: b.links }
}

// ---------- layout ----------

#[derive(Clone, Debug)]
pub struct Frag {
    pub x: f32,
    pub w: f32,
    pub text: String,
    pub style: Style,
    /// Baseline shift from the line's (a fraction's numerator and denominator).
    pub dy: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Deco {
    None,
    /// A line of a code block: dark band; `first`/`last` round its ends.
    Code { first: bool, last: bool, x: f32 },
    Rule { x: f32 },
    /// A table line: `top` draws the line above the row, `head` the header band.
    Table { top: bool, head: bool, x: f32, w: f32 },
}

#[derive(Clone, Debug)]
pub struct Line {
    pub y: f32,
    pub h: f32,
    /// Baseline offset from `y`.
    pub base: f32,
    pub frags: Vec<Frag>,
    pub quote: u8,
    pub deco: Deco,
    /// A list marker drawn left of the text.
    pub marker: Option<Frag>,
}

/// Measures text: (text, size, weight) -> width.
pub type Measure<'a> = dyn FnMut(&str, f32, Weight) -> f32 + 'a;

fn line_metrics(size: f32) -> (f32, f32) {
    let h = (lite_ui::theme::text_size(size) * 1.43).round().max(lite_ui::theme::line(LH));
    (h, (h * 0.5 + size * 0.36).round())
}

/// Wraps spans into lines of fragments between `x0` and `x0 + maxw`.
fn flow(spans: &[Span], x0: f32, maxw: f32, m: &mut Measure) -> Vec<(Vec<Frag>, f32)> {
    let mut lines: Vec<(Vec<Frag>, f32)> = Vec::new();
    let mut cur: Vec<Frag> = Vec::new();
    let mut x = 0.0f32;
    let mut size_max = 0.0f32;
    let push_line = |lines: &mut Vec<(Vec<Frag>, f32)>, cur: &mut Vec<Frag>, size_max: &mut f32| {
        // Trailing spaces do not count.
        if let Some(last) = cur.last_mut() {
            let t = last.text.trim_end().to_string();
            if t.len() != last.text.len() {
                last.text = t;
            }
        }
        lines.push((std::mem::take(cur), if *size_max > 0.0 { *size_max } else { SIZE }));
        *size_max = 0.0;
    };
    for span in spans {
        let size = span.style.size();
        let w = span.style.weight();
        // Tokens: words with their following spaces, and newlines.
        let mut tokens: Vec<&str> = Vec::new();
        let mut start = 0;
        let t = span.text.as_str();
        let bytes: Vec<(usize, char)> = t.char_indices().collect();
        let mut i = 0;
        while i < bytes.len() {
            let (bi, c) = bytes[i];
            if c == '\n' {
                if bi > start {
                    tokens.push(&t[start..bi]);
                }
                tokens.push("\n");
                start = bi + 1;
            } else if c == ' ' {
                // Keep spaces with the word before them.
                let mut j = i;
                while j < bytes.len() && bytes[j].1 == ' ' {
                    j += 1;
                }
                let end = if j < bytes.len() { bytes[j].0 } else { t.len() };
                tokens.push(&t[start..end]);
                start = end;
                i = j;
                continue;
            }
            i += 1;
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
            let word = tok.trim_end();
            let ww = m(word, size, w);
            if x + ww > maxw && x > 0.0 {
                push_line(&mut lines, &mut cur, &mut size_max);
                x = 0.0;
                if tok.trim().is_empty() {
                    continue;
                }
            }
            if ww > maxw {
                // A word longer than the line: cut it by characters.
                let mut piece = String::new();
                let mut pw = 0.0;
                for c in tok.chars() {
                    let mut b = [0u8; 4];
                    let cw = m(c.encode_utf8(&mut b), size, w);
                    if x + pw + cw > maxw && !piece.is_empty() {
                        cur.push(Frag { x: x0 + x, w: pw, text: std::mem::take(&mut piece), style: span.style, dy: 0.0 });
                        size_max = size_max.max(size);
                        push_line(&mut lines, &mut cur, &mut size_max);
                        x = 0.0;
                        pw = 0.0;
                    }
                    piece.push(c);
                    pw += cw;
                }
                if !piece.is_empty() {
                    cur.push(Frag { x: x0 + x, w: pw, text: piece, style: span.style, dy: 0.0 });
                    size_max = size_max.max(size);
                    x += pw;
                }
                continue;
            }
            let tw = m(tok, size, w);
            size_max = size_max.max(size);
            match cur.last_mut() {
                // Same style right after: extend the fragment.
                Some(last) if last.style == span.style && (last.x + last.w - (x0 + x)).abs() < 0.5 => {
                    last.text.push_str(tok);
                    last.w += tw;
                }
                _ => cur.push(Frag { x: x0 + x, w: tw, text: tok.to_string(), style: span.style, dy: 0.0 }),
            }
            x += tw;
        }
    }
    if !cur.is_empty() || lines.is_empty() {
        push_line(&mut lines, &mut cur, &mut size_max);
    }
    // Fragment widths after trimming.
    for (frags, _) in lines.iter_mut() {
        for f in frags.iter_mut() {
            f.w = m(&f.text, f.style.size(), f.style.weight());
        }
    }
    lines
}

fn spans_width(spans: &[Span], m: &mut Measure) -> f32 {
    // The widest hard line of the cell.
    let mut best = 0.0f32;
    let mut cur = 0.0f32;
    for s in spans {
        for (k, part) in s.text.split('\n').enumerate() {
            if k > 0 {
                best = best.max(cur);
                cur = 0.0;
            }
            cur += m(part, s.style.size(), s.style.weight());
        }
    }
    best.max(cur)
}

/// One line of display math: its pieces and their widths, or text to wrap.
enum MathLine {
    Items(Vec<(Item, f32)>),
    Wrap(String),
}

/// Display math between `ix` and `maxw`, from `y`: each row on a line, fractions
/// and limits stacked; the lines share a left edge, the block is centered. A row
/// too wide for the column breaks between its pieces (before ≈ in a = b ≈ c), and
/// a piece too wide wraps as one line of text. Returns the new `y`.
fn math_block(rows: &[Vec<Item>], ix: f32, maxw: f32, mut y: f32, quote: u8, out: &mut Vec<Line>, m: &mut Measure) -> f32 {
    let st = Style { math: true, ..Style::default() };
    let small = Style { step: -1, ..st };
    let large = Style { step: 1, ..st };
    let mut w_of = |s: &str, st: Style| m(s, st.size(), st.weight());
    let avail = (maxw - ix).max(40.0);
    let is_sym = |op: &str| !op.chars().next().is_some_and(char::is_alphabetic);
    let mut lines: Vec<MathLine> = Vec::new();
    for row in rows {
        let pieces: Vec<(Item, f32)> = row
            .iter()
            .map(|it| {
                let w = match it {
                    Item::Text(t) => w_of(t, st),
                    Item::Frac(a, b) => w_of(a, st).max(w_of(b, st)) + 4.0,
                    Item::Op { op, lo, hi } => w_of(op, if is_sym(op) { large } else { st }).max(w_of(lo, small)).max(w_of(hi, small)) + 4.0,
                };
                (it.clone(), w)
            })
            .collect();
        if pieces.iter().any(|(_, w)| *w > avail) {
            lines.push(MathLine::Wrap(math::flat_row(row)));
            continue;
        }
        let mut cur: Vec<(Item, f32)> = Vec::new();
        let mut cw = 0.0;
        for (it, w) in pieces {
            let (it, w) = if cw + w > avail && !cur.is_empty() {
                lines.push(MathLine::Items(std::mem::take(&mut cur)));
                cw = 0.0;
                match it {
                    Item::Text(t) => {
                        let t = t.trim_start().to_string();
                        let w = w_of(&t, st);
                        (Item::Text(t), w)
                    }
                    it => (it, w),
                }
            } else {
                (it, w)
            };
            cw += w;
            cur.push((it, w));
        }
        if !cur.is_empty() {
            lines.push(MathLine::Items(cur));
        }
    }
    let widest = lines
        .iter()
        .map(|l| match l {
            MathLine::Items(p) => p.iter().map(|(_, w)| *w).sum(),
            MathLine::Wrap(_) => 0.0,
        })
        .fold(0.0f32, f32::max);
    let left = ix + ((avail - widest) / 2.0).max(0.0).round();
    y += 4.0;
    for line in lines {
        let pieces = match line {
            MathLine::Wrap(text) => {
                let span = Span { text, style: st };
                for (mut frags, sz) in flow(std::slice::from_ref(&span), ix, avail, m) {
                    let used: f32 = frags.iter().map(|f| f.w).sum();
                    let shift = ((avail - used) / 2.0).max(0.0).round();
                    for f in frags.iter_mut() {
                        f.x += shift;
                    }
                    let (h, base) = line_metrics(sz);
                    out.push(Line { y, h, base, frags, quote, deco: Deco::None, marker: None });
                    y += h;
                }
                continue;
            }
            MathLine::Items(p) => p,
        };
        // Stacked pieces sit around the text's axis: numerator, rule, denominator;
        // a limit above, the big sign, a limit below.
        let tall = pieces.iter().any(|(it, _)| matches!(it, Item::Op { op, .. } if is_sym(op)));
        let stacked = tall || pieces.iter().any(|(it, _)| !matches!(it, Item::Text(_)));
        let (h, base) = if tall {
            (50.0, 29.0)
        } else if stacked {
            (44.0, 27.0)
        } else {
            line_metrics(st.size())
        };
        let mut frags = Vec::new();
        let mut x = left;
        let mut put = |frags: &mut Vec<Frag>, x: f32, w: f32, s: &str, style: Style, dy: f32| {
            if !s.is_empty() {
                let sw = m(s, style.size(), style.weight());
                frags.push(Frag { x: x + ((w - sw) / 2.0).round(), w: sw, text: s.to_string(), style, dy });
            }
        };
        for (it, w) in &pieces {
            match it {
                Item::Text(t) => frags.push(Frag { x, w: *w, text: t.clone(), style: st, dy: 0.0 }),
                Item::Frac(a, b) => {
                    put(&mut frags, x, *w, a, st, -11.0);
                    put(&mut frags, x, *w, b, st, 11.0);
                    frags.push(Frag { x: x + 1.0, w: w - 2.0, text: String::new(), style: Style { rule: true, ..st }, dy: -5.0 });
                }
                Item::Op { op, lo, hi } => {
                    if is_sym(op) {
                        put(&mut frags, x, *w, hi, small, -17.0);
                        put(&mut frags, x, *w, op, large, 2.0);
                        put(&mut frags, x, *w, lo, small, 15.0);
                    } else {
                        put(&mut frags, x, *w, op, st, 0.0);
                        put(&mut frags, x, *w, lo, small, 12.0);
                        put(&mut frags, x, *w, hi, small, -13.0);
                    }
                }
            }
            x += w;
        }
        out.push(Line { y, h, base, frags, quote, deco: Deco::None, marker: None });
        y += h;
    }
    y + 4.0
}

/// Lays the document out in a column of width `maxw`. Returns the lines and the height.
pub fn layout(doc: &Doc, maxw: f32, m: &mut Measure) -> (Vec<Line>, f32) {
    let mut out: Vec<Line> = Vec::new();
    let mut y = 0.0f32;
    for block in &doc.blocks {
        match block {
            Block::Gap => y += 8.0,
            Block::Para { spans, indent, quote, marker } => {
                let qx = *quote as f32 * QUOTE;
                let ix = qx + *indent as f32 * INDENT;
                let lines = flow(spans, ix, (maxw - ix).max(40.0), m);
                for (k, (frags, size)) in lines.into_iter().enumerate() {
                    let (h, base) = line_metrics(size);
                    let mk = if k == 0 {
                        marker.as_ref().map(|t| {
                            let st = Style { dim: true, ..Style::default() };
                            let w = m(t, SIZE, Weight::Regular);
                            Frag { x: ix - w - 6.0, w, text: t.clone(), style: st, dy: 0.0 }
                        })
                    } else {
                        None
                    };
                    out.push(Line { y, h, base, frags, quote: *quote, deco: Deco::None, marker: mk });
                    y += h;
                }
            }
            Block::Code { text, indent, quote } => {
                let qx = *quote as f32 * QUOTE;
                let ix = qx + *indent as f32 * INDENT;
                let st = Style { mono: true, ..Style::default() };
                let inner = (maxw - ix - 20.0).max(40.0);
                let src: Vec<&str> = text.split('\n').collect();
                let mut rows: Vec<String> = Vec::new();
                for l in src {
                    // Long code lines wrap by character.
                    let mut cur = String::new();
                    let mut w = 0.0;
                    for c in l.chars() {
                        let mut b = [0u8; 4];
                        let cw = m(c.encode_utf8(&mut b), 13.0, Weight::Mono);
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
                y += 2.0;
                for (k, r) in rows.into_iter().enumerate() {
                    let first = k == 0;
                    let last = k + 1 == n;
                    let h = lite_ui::theme::line(LH) - 1.0 + if first { 6.0 } else { 0.0 } + if last { 6.0 } else { 0.0 };
                    let base = if first { 21.0 } else { 15.0 };
                    let w = m(&r, 13.0, Weight::Mono);
                    let frags = if r.is_empty() { Vec::new() } else { vec![Frag { x: ix + 10.0, w, text: r, style: st, dy: 0.0 }] };
                    out.push(Line { y, h, base, frags, quote: *quote, deco: Deco::Code { first, last, x: ix }, marker: None });
                    y += h;
                }
                y += 2.0;
            }
            Block::Math { rows, indent, quote } => {
                let ix = *quote as f32 * QUOTE + *indent as f32 * INDENT;
                y = math_block(rows, ix, maxw, y, *quote, &mut out, m);
            }
            Block::Rule { quote } => {
                let qx = *quote as f32 * QUOTE;
                out.push(Line { y, h: 14.0, base: 0.0, frags: Vec::new(), quote: *quote, deco: Deco::Rule { x: qx }, marker: None });
                y += 14.0;
            }
            Block::Table { aligns, head, rows, quote } => {
                let qx = *quote as f32 * QUOTE;
                let avail = maxw - qx;
                let ncol = head.len().max(rows.iter().map(|r| r.len()).max().unwrap_or(0));
                if ncol == 0 {
                    continue;
                }
                let bold = |cells: &Vec<Vec<Span>>| -> Vec<Vec<Span>> {
                    cells
                        .iter()
                        .map(|c| c.iter().map(|s| Span { text: s.text.clone(), style: Style { bold: true, ..s.style } }).collect())
                        .collect()
                };
                let head_b = bold(head);
                let mut natural = vec![0.0f32; ncol];
                for row in std::iter::once(&head_b).chain(rows.iter()) {
                    for (c, cell) in row.iter().enumerate().take(ncol) {
                        natural[c] = natural[c].max(spans_width(cell, m) + 2.0 * CELL_PAD);
                    }
                }
                let min_col = 56.0;
                let fits = natural.iter().map(|w| w.max(min_col)).sum::<f32>() <= avail || (ncol as f32 * min_col * 1.6) <= avail;
                if fits {
                    // Grid: columns share the width, wide ones shrink first.
                    let mut widths: Vec<f32> = natural.iter().map(|w| w.max(min_col)).collect();
                    let mut total: f32 = widths.iter().sum();
                    while total > avail + 0.5 {
                        let (imax, _) = widths.iter().enumerate().fold((0, 0.0f32), |a, (i, w)| if *w > a.1 { (i, *w) } else { a });
                        let over = total - avail;
                        let second = widths.iter().enumerate().filter(|(i, _)| *i != imax).map(|(_, w)| *w).fold(min_col, f32::max);
                        let cut = over.min((widths[imax] - second).max(1.0)).min(widths[imax] - min_col);
                        if cut <= 0.0 {
                            break;
                        }
                        widths[imax] -= cut;
                        total -= cut;
                    }
                    let tw: f32 = widths.iter().sum();
                    let all: Vec<(bool, &Vec<Vec<Span>>)> =
                        std::iter::once((true, &head_b)).chain(rows.iter().map(|r| (false, r))).collect();
                    for (is_head, row) in all {
                        if is_head && row.is_empty() {
                            continue;
                        }
                        let mut cols: Vec<Vec<(Vec<Frag>, f32)>> = Vec::new();
                        let mut cx = qx;
                        for c in 0..ncol {
                            let empty = Vec::new();
                            let cell = row.get(c).unwrap_or(&empty);
                            let mut lines = flow(cell, cx + CELL_PAD, widths[c] - 2.0 * CELL_PAD, m);
                            // Alignment inside the cell.
                            let align = aligns.get(c).copied().unwrap_or(Alignment::None);
                            if matches!(align, Alignment::Center | Alignment::Right) {
                                for (frags, _) in lines.iter_mut() {
                                    let used: f32 = frags.iter().map(|f| f.w).sum();
                                    let room = widths[c] - 2.0 * CELL_PAD - used;
                                    let shift = if align == Alignment::Center { room / 2.0 } else { room };
                                    for f in frags.iter_mut() {
                                        f.x += shift.max(0.0);
                                    }
                                }
                            }
                            cols.push(lines);
                            cx += widths[c];
                        }
                        let n = cols.iter().map(|l| l.len()).max().unwrap_or(1).max(1);
                        for k in 0..n {
                            let mut frags = Vec::new();
                            for col in &cols {
                                if let Some((f, _)) = col.get(k) {
                                    frags.extend(f.iter().cloned());
                                }
                            }
                            let pad_top = if k == 0 { 5.0 } else { 0.0 };
                            let pad_bot = if k + 1 == n { 5.0 } else { 0.0 };
                            let h = lite_ui::theme::line(LH) + pad_top + pad_bot;
                            out.push(Line {
                                y,
                                h,
                                base: 16.0 + pad_top,
                                frags,
                                quote: *quote,
                                deco: Deco::Table { top: k == 0, head: is_head, x: qx, w: tw },
                                marker: None,
                            });
                            y += h;
                        }
                    }
                    // Closing line under the last row.
                    out.push(Line { y, h: 1.0, base: 0.0, frags: Vec::new(), quote: *quote, deco: Deco::Table { top: true, head: false, x: qx, w: tw }, marker: None });
                    y += 1.0;
                } else {
                    // Too narrow for a grid: each row becomes a small card, "header: value".
                    for row in rows {
                        let mut first = true;
                        for c in 0..ncol {
                            let mut spans: Vec<Span> = head_b.get(c).cloned().unwrap_or_default();
                            if !spans.is_empty() {
                                spans.push(Span { text: ": ".into(), style: Style { bold: true, ..Style::default() } });
                            }
                            spans.extend(row.get(c).cloned().unwrap_or_default());
                            let lines = flow(&spans, qx + 10.0, (avail - 10.0).max(40.0), m);
                            let n = lines.len();
                            for (k, (frags, size)) in lines.into_iter().enumerate() {
                                let (h, base) = line_metrics(size);
                                out.push(Line {
                                    y,
                                    h,
                                    base,
                                    frags,
                                    quote: *quote,
                                    deco: Deco::Table { top: first && k == 0, head: false, x: qx, w: avail },
                                    marker: None,
                                });
                                y += h;
                                let _ = n;
                            }
                            first = false;
                        }
                        y += 4.0;
                    }
                    out.push(Line { y, h: 1.0, base: 0.0, frags: Vec::new(), quote: *quote, deco: Deco::Table { top: true, head: false, x: qx, w: avail }, marker: None });
                    y += 1.0;
                }
            }
        }
    }
    (out, y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(s: &str, size: f32, _w: Weight) -> f32 {
        s.chars().count() as f32 * size * 0.55
    }

    fn lay(src: &str, w: f32) -> (Vec<Line>, f32) {
        let doc = parse(src);
        layout(&doc, w, &mut measure)
    }

    fn texts(lines: &[Line]) -> Vec<String> {
        lines.iter().map(|l| l.frags.iter().map(|f| f.text.as_str()).collect::<String>()).collect()
    }

    #[test]
    fn emphasis_has_no_markers() {
        let (lines, _) = lay("a **b** *c* ~~d~~ `e`", 400.0);
        let t = texts(&lines).join("|");
        assert!(!t.contains('*') && !t.contains('~') && !t.contains('`'), "{t}");
        let styles: Vec<Style> = lines[0].frags.iter().map(|f| f.style).collect();
        assert!(styles.iter().any(|s| s.bold) && styles.iter().any(|s| s.italic));
        assert!(styles.iter().any(|s| s.strike) && styles.iter().any(|s| s.mono));
    }

    #[test]
    fn lists_get_markers_and_numbers() {
        let (lines, _) = lay("1. uno\n2. due\n   - x\n   - [x] y\n", 400.0);
        let marks: Vec<String> = lines.iter().filter_map(|l| l.marker.as_ref().map(|m| m.text.clone())).collect();
        assert_eq!(marks, vec!["1.", "2.", "◦", "☑"]);
    }

    #[test]
    fn wide_table_becomes_cards() {
        let src = "| a | b | c | d | e | f |\n|---|---|---|---|---|---|\n| 1 | 2 | 3 | 4 | 5 | 6 |\n";
        let (narrow, _) = lay(src, 200.0);
        assert!(texts(&narrow).iter().any(|t| t.starts_with("a: 1")), "{:?}", texts(&narrow));
        let (wide, _) = lay(src, 900.0);
        assert!(texts(&wide).iter().any(|t| t.contains('1') && t.contains('6')), "{:?}", texts(&wide));
    }

    #[test]
    fn lines_stay_inside_the_width() {
        let src = "parola ".repeat(40) + &"x".repeat(200) + "\n\n```\n" + &"y".repeat(300) + "\n```";
        let (lines, h) = lay(&src, 240.0);
        assert!(h > 0.0);
        for l in &lines {
            for f in &l.frags {
                assert!(f.x + f.w <= 240.0 + 1.0, "{} at {} + {}", f.text, f.x, f.w);
            }
        }
    }

    #[test]
    fn half_written_answers_do_not_break() {
        let full = "# T\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```rust\nfn x() {}\n```\n> q **b\n1. a\n   - b";
        for end in 0..=full.len() {
            if full.is_char_boundary(end) {
                let _ = lay(&full[..end], 260.0);
            }
        }
    }

    #[test]
    fn links_are_collected() {
        let doc = parse("[a](https://x.y) ![i](https://p/q.png)");
        assert_eq!(doc.links, vec!["https://x.y", "https://p/q.png"]);
    }

    const DIVISION: &str = "Il risultato:\n\n\\[ \\frac{4.848.487.575.783.893.894.985.857}{94.949.585.885.939.393} \\approx 51.063.809{,}6053 \\]\n\nCirca 51 milioni.";

    #[test]
    fn display_math_is_a_centered_line_with_a_stacked_fraction() {
        let (lines, _) = lay(DIVISION, 600.0);
        let t = texts(&lines);
        assert!(!t.iter().any(|l| l.contains('\\') || l.contains("frac") || l.contains('[')), "{t:?}");
        let row = lines.iter().find(|l| l.frags.iter().any(|f| f.style.rule)).expect("a fraction rule");
        let num = row.frags.iter().find(|f| f.dy < 0.0 && !f.style.rule).unwrap();
        let den = row.frags.iter().find(|f| f.dy > 0.0).unwrap();
        assert_eq!(num.text, "4.848.487.575.783.893.894.985.857");
        assert_eq!(den.text, "94.949.585.885.939.393");
        assert!(row.frags.iter().any(|f| f.text == " ≈ 51.063.809,6053"));
        assert!(row.frags.iter().all(|f| f.style.math));
        // Centered: as much room on the left as on the right.
        let x0 = row.frags.iter().map(|f| f.x).fold(f32::MAX, f32::min);
        let x1 = row.frags.iter().map(|f| f.x + f.w).fold(0.0, f32::max);
        assert!((x0 - (600.0 - x1)).abs() < 3.0, "{x0} {x1}");
        // The paragraphs around it stay.
        assert_eq!(t.first().map(String::as_str), Some("Il risultato:"));
        assert_eq!(t.last().map(String::as_str), Some("Circa 51 milioni."));
    }

    #[test]
    fn a_wide_row_breaks_after_its_fraction() {
        // The panel's bubble: the fraction fits, the rest goes under it.
        let (lines, _) = lay(DIVISION, 300.0);
        let k = lines.iter().position(|l| l.frags.iter().any(|f| f.style.rule)).expect("stacked");
        assert_eq!(texts(&lines[k + 1..k + 2]), vec!["≈ 51.063.809,6053"]);
        // Both lines start at the block's left edge.
        let rule = lines[k].frags.iter().find(|f| f.style.rule).unwrap();
        assert_eq!(rule.x - 1.0, lines[k + 1].frags[0].x);
        for l in &lines {
            for f in &l.frags {
                assert!(f.x + f.w <= 301.0, "{} at {} + {}", f.text, f.x, f.w);
            }
        }
    }

    #[test]
    fn narrow_display_math_wraps_as_text() {
        let (lines, _) = lay(DIVISION, 200.0);
        assert!(!lines.iter().any(|l| l.frags.iter().any(|f| f.style.rule)));
        let t = texts(&lines).concat();
        assert!(t.contains("4.848.487.575.783.893.894.985.857") && t.contains('/') && t.contains('≈'), "{t}");
        for l in &lines {
            for f in &l.frags {
                assert!(f.x + f.w <= 201.0, "{} at {} + {}", f.text, f.x, f.w);
            }
        }
    }

    #[test]
    fn inline_math_stays_in_the_sentence() {
        let (lines, _) = lay("L'area è $\\pi r^2$, cioè \\(A \\approx 3{,}14\\) m².", 600.0);
        assert_eq!(lines.len(), 1);
        assert_eq!(texts(&lines)[0], "L'area è πr², cioè A ≈ 3,14 m².");
        let math: Vec<&str> = lines[0].frags.iter().filter(|f| f.style.math).map(|f| f.text.as_str()).collect();
        assert_eq!(math, vec!["πr²", "A ≈ 3,14"]);
    }

    #[test]
    fn money_and_code_keep_their_dollars() {
        let (lines, _) = lay("Costa 5$ e 10$, o $5 e $10. `$x$`", 600.0);
        let t = texts(&lines).join("|");
        assert!(t.contains("5$ e 10$") && t.contains("$5 e $10") && t.contains("$x$"), "{t}");
        assert!(lines.iter().all(|l| l.frags.iter().all(|f| !f.style.math)));
        let (code, _) = lay("```\n\\[ x \\]\n```", 600.0);
        assert_eq!(texts(&code), vec!["\\[ x \\]"]);
    }

    #[test]
    fn math_in_lists_tables_and_quotes() {
        let (lines, _) = lay("- uno $x_1$\n- due\n  $$\\frac{a}{b}$$\n\n| a | b |\n|---|---|\n| $\\alpha$ | $$\\beta$$ |\n\n> $$y = 2$$", 600.0);
        let t = texts(&lines).join("|");
        assert!(t.contains("uno x₁") && t.contains('α') && t.contains('β') && t.contains("y = 2"), "{t}");
        assert!(lines.iter().any(|l| l.frags.iter().any(|f| f.style.rule)));
        assert!(lines.iter().any(|l| l.quote == 1 && texts(std::slice::from_ref(l))[0] == "y = 2"));
    }

    #[test]
    fn half_written_math_does_not_break() {
        let full = format!("{DIVISION}\n\nE poi $x^{{2}}$ e \\(\\sqrt{{2}}\\), $$\\begin{{aligned}} a &= 1 \\\\ b &= 2 \\end{{aligned}}$$ fine.");
        let mut shown = 0;
        for end in 0..=full.len() {
            if full.is_char_boundary(end) {
                let (lines, h) = lay(&full[..end], 600.0);
                assert!(h.is_finite());
                for l in &lines {
                    for f in &l.frags {
                        assert!(f.x >= -1.0 && f.x + f.w <= 601.0, "{end}: {} at {} + {}", f.text, f.x, f.w);
                    }
                }
                shown += lines.iter().any(|l| l.frags.iter().any(|f| f.style.rule)) as usize;
            }
        }
        // While the division is still open it stays raw, then it is drawn stacked.
        let open = DIVISION.find("\\]").unwrap();
        let (raw, _) = lay(&DIVISION[..open], 600.0);
        assert!(texts(&raw).join(" ").contains("\\frac"));
        assert!(shown > 0);
    }
}
