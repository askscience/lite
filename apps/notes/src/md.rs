//! The rendered note: pulldown-cmark turns the Markdown into blocks of styled
//! spans, then `layout` wraps them into positioned lines for a given width.
//!
//! Adapted from lite-chat's renderer (`apps/chat/src/md.rs`; both may move to
//! lite-ui). For notes it adds what LiteAura's `web/markdown.js` does: checklist
//! boxes that know their source line (a click ticks the item in the text),
//! hashtags as chips that filter the list, and every line break of a paragraph
//! kept.
//!
//! Covered: headings, paragraphs, emphasis, strong, strikethrough, inline code,
//! code blocks, block quotes, bullet, numbered and task lists (nested), tables,
//! links, images (as their description after a ▣), rules, footnotes, math
//! (shown in monospace), definition lists and raw HTML (shown as text).

use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

use lite_ui::canvas::{fill_rect, fill_ring, fill_rrect};
use lite_ui::color::fade;
use lite_ui::theme;
use lite_ui::tiny_skia::Color;
use lite_ui::{icons, Canvas, Text, Weight, R};

/// The sizes a note is rendered with.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// The body text and the height of its lines; headings and code follow them.
    pub size: f32,
    pub lh: f32,
    /// The side of a checklist box, its corner, and the space from it to its text.
    pub tick: f32,
    pub corner: f32,
    pub after: f32,
    /// The space between two blocks, and over each checklist item (which then has no
    /// other space before it).
    pub gap: f32,
    pub over_task: f32,
    /// How far each level of a list is moved in.
    pub indent: f32,
}

impl Look {
    /// How much lower than [`CARD`]'s the text of a taller line stands.
    fn drop(&self) -> f32 {
        ((self.lh - CARD.lh) * 0.6).round()
    }
}

/// On a page of its own (the open note), and on a desktop card.
pub const PAGE: Look = Look { size: 16.0, lh: 26.4, tick: 20.0, corner: 7.0, after: 11.0, gap: 16.0, over_task: 10.0, indent: 31.0 };
pub const CARD: Look = Look { size: SIZE, lh: 22.0, tick: 15.0, corner: 4.0, after: 6.0, gap: 8.0, over_task: 0.0, indent: 20.0 };

/// The text size the sizes of the styles are for ([`CARD`]'s).
pub const SIZE: f32 = 14.5;
/// Hashtag chips: their text size and the pill's room on each side.
pub const TAG_SIZE: f32 = 12.0;
pub const TAG_PAD: f32 = 6.0;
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
    /// The text of a ticked checklist item (muted, struck through).
    pub done: bool,
    /// A hashtag: its index in [`Doc::tags`].
    pub tag: Option<u16>,
}

impl Style {
    pub fn weight(&self) -> Weight {
        match (self.mono || self.tag.is_some(), self.bold || self.heading > 0, self.italic) {
            (true, true, _) => Weight::MonoBold,
            (true, false, _) => Weight::Mono,
            (false, true, true) => Weight::MediumItalic,
            (false, true, false) => Weight::Medium,
            (false, false, true) => Weight::Italic,
            (false, false, false) => Weight::Regular,
        }
    }
    pub fn size(&self, look: &Look) -> f32 {
        let k = look.size / SIZE;
        k * match self.heading {
            1 => 22.0,
            2 => 18.5,
            3 => 16.0,
            _ if self.tag.is_some() => TAG_SIZE,
            _ if self.mono => 13.0,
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
    Para { spans: Vec<Span>, indent: u8, quote: u8, marker: Option<Marker> },
    Code { text: String, indent: u8, quote: u8 },
    Rule { quote: u8 },
    Table { aligns: Vec<Alignment>, head: Vec<Vec<Span>>, rows: Vec<Vec<Vec<Span>>>, quote: u8 },
    /// Vertical space between blocks.
    Gap,
}

/// What sits left of a list item.
#[derive(Clone, Debug, PartialEq)]
enum Marker {
    Text(String),
    /// A checklist box and the source line of its item.
    Task { done: bool, line: u32 },
}

pub struct Doc {
    blocks: Vec<Block>,
    pub links: Vec<String>,
    pub tags: Vec<String>,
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
    marker: Option<Marker>,
    code: Option<String>,
    /// Inside a ticked checklist item.
    done: bool,
    tags: Vec<String>,
    table: Option<TableBuild>,
    image: Option<(String, usize)>,
}

impl Builder {
    fn style(&self) -> Style {
        Style {
            bold: self.bold > 0,
            italic: self.italic > 0,
            strike: self.strike > 0,
            link: self.link.last().copied(),
            heading: self.heading,
            done: self.done,
            ..Style::default()
        }
    }

    /// Adds text, with its hashtags as tag spans (not inside links or code).
    fn push_text(&mut self, text: &str, style: Style) {
        if style.link.is_some() || style.mono || self.image.is_some() {
            return self.push(text, style);
        }
        let mut last = 0;
        for (a, b, tag) in hashtags(text) {
            self.push(&text[last..a], style);
            let i = match self.tags.iter().position(|t| *t == tag) {
                Some(i) => i,
                None => {
                    self.tags.push(tag);
                    self.tags.len() - 1
                }
            };
            self.push(&text[a..b], Style { tag: Some(i as u16), ..style });
            last = b;
        }
        self.push(&text[last..], style);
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
                self.marker = Some(Marker::Text(match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{n}.");
                        *n += 1;
                        m
                    }
                    _ => ["•", "◦", "▪"][(depth.max(1) - 1) % 3].to_string(),
                }));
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
                self.links.push(dest_url.to_string());
                self.link.push((self.links.len() - 1) as u16);
            }
            Tag::Image { dest_url, .. } => {
                self.links.push(dest_url.to_string());
                self.link.push((self.links.len() - 1) as u16);
                self.image = Some((dest_url.to_string(), self.spans.len()));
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
            TagEnd::Item => {
                self.flush();
                self.done = false;
            }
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

/// The hashtags of a run of text: (start, end, tag), with the rules of the core's
/// `text::parse_hashtags` (a `#` after a letter, digit, `/`, `&` or `#` is no tag).
fn hashtags(s: &str) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    if !s.contains('#') {
        return out;
    }
    let mut prev: Option<char> = None;
    let mut it = s.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let may = prev.is_none_or(|p| p.is_whitespace() || "([{,;:!?\"'*_~>".contains(p));
        prev = Some(c);
        if c != '#' || !may {
            continue;
        }
        let mut end = i + 1;
        while let Some(&(j, d)) = it.peek() {
            if !(d.is_alphanumeric() || d == '_' || d == '-') {
                break;
            }
            end = j + d.len_utf8();
            prev = Some(d);
            it.next();
        }
        if end > i + 1 {
            if let Some(tag) = lite_notes_core::text::clean_tag(&s[i + 1..end]) {
                out.push((i, end, tag));
            }
        }
    }
    out
}

pub fn parse(src: &str) -> Doc {
    let opts = Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_MATH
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
        done: false,
        tags: Vec::new(),
        table: None,
        image: None,
    };
    // Where each source line starts, to name the line of a checklist box.
    let line_starts: Vec<usize> = std::iter::once(0).chain(src.match_indices('\n').map(|(i, _)| i + 1)).collect();
    for (ev, range) in Parser::new_ext(src, opts).into_offset_iter() {
        match ev {
            Event::Start(t) => b.start(t),
            Event::End(t) => b.end(t),
            Event::Text(t) => {
                if let Some(c) = b.code.as_mut() {
                    c.push_str(&t);
                } else {
                    b.push_text(&t, b.style());
                }
            }
            // Thin spaces around inline code leave room for its background.
            Event::Code(t) => {
                b.push("\u{2009}", b.style());
                b.push(&t, Style { mono: true, ..b.style() });
                b.push("\u{2009}", b.style());
            }
            Event::InlineMath(t) => {
                b.push("\u{2009}", b.style());
                b.push(&t, Style { mono: true, italic: true, ..b.style() });
                b.push("\u{2009}", b.style());
            }
            Event::DisplayMath(t) => {
                b.flush();
                let indent = b.lists.len() as u8;
                b.blocks.push(Block::Code { text: t.trim().to_string(), indent, quote: b.quote });
            }
            Event::Html(t) | Event::InlineHtml(t) => {
                let t = t.replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n");
                b.push(&t, Style { dim: true, ..b.style() });
            }
            Event::FootnoteReference(l) => b.push(&format!("[{l}]"), Style { dim: true, ..b.style() }),
            // Notes keep every line break, as LiteAura's renderer does.
            Event::SoftBreak => b.push("\n", b.style()),
            Event::HardBreak => b.push("\n", b.style()),
            Event::Rule => {
                b.flush();
                b.blocks.push(Block::Rule { quote: b.quote });
            }
            Event::TaskListMarker(done) => {
                let line = line_starts.partition_point(|&s| s <= range.start).saturating_sub(1) as u32;
                b.marker = Some(Marker::Task { done, line });
                b.done = done;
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
    Doc { blocks: b.blocks, links: b.links, tags: b.tags }
}

// ---------- layout ----------

#[derive(Clone, Debug)]
pub struct Frag {
    pub x: f32,
    pub w: f32,
    pub text: String,
    pub style: Style,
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
    /// A checklist box left of the text: its x, whether it is ticked, its source line.
    pub task: Option<(f32, bool, u32)>,
}

/// Measures text: (text, size, weight) -> width.
pub type Measure<'a> = dyn FnMut(&str, f32, Weight) -> f32 + 'a;

fn line_metrics(size: f32, look: &Look) -> (f32, f32) {
    let h = (lite_ui::theme::text_size(size) * 1.43).round().max(lite_ui::theme::line(look.lh));
    (h, (h * 0.5 + size * 0.36).round())
}

/// Wraps spans into lines of fragments between `x0` and `x0 + maxw`.
fn flow(spans: &[Span], x0: f32, maxw: f32, look: &Look, m: &mut Measure) -> Vec<(Vec<Frag>, f32)> {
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
        lines.push((std::mem::take(cur), if *size_max > 0.0 { *size_max } else { look.size }));
        *size_max = 0.0;
    };
    for span in spans {
        let size = span.style.size(look);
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
        if span.style.tag.is_some() {
            // A hashtag is one chip, with room for its pill on both sides.
            let tw = m(t, size, w);
            let full = tw + 2.0 * TAG_PAD;
            if x + full > maxw && x > 0.0 {
                push_line(&mut lines, &mut cur, &mut size_max);
                x = 0.0;
            }
            size_max = size_max.max(look.size);
            cur.push(Frag { x: x0 + x + TAG_PAD, w: tw, text: t.to_string(), style: span.style });
            x += full;
            continue;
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
            let tw = m(tok, size, w);
            size_max = size_max.max(size);
            match cur.last_mut() {
                // Same style right after: extend the fragment.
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
    // Fragment widths after trimming.
    for (frags, _) in lines.iter_mut() {
        for f in frags.iter_mut() {
            f.w = m(&f.text, f.style.size(look), f.style.weight());
        }
    }
    lines
}

fn spans_width(spans: &[Span], look: &Look, m: &mut Measure) -> f32 {
    // The widest hard line of the cell.
    let mut best = 0.0f32;
    let mut cur = 0.0f32;
    for s in spans {
        for (k, part) in s.text.split('\n').enumerate() {
            if k > 0 {
                best = best.max(cur);
                cur = 0.0;
            }
            cur += m(part, s.style.size(look), s.style.weight());
        }
    }
    best.max(cur)
}

/// Lays the document out in a column of width `maxw`. Returns the lines and the height.
pub fn layout(doc: &Doc, maxw: f32, look: &Look, m: &mut Measure) -> (Vec<Line>, f32) {
    let mut out: Vec<Line> = Vec::new();
    let mut y = 0.0f32;
    let task = |b: Option<&Block>| look.over_task > 0.0 && matches!(b, Some(Block::Para { marker: Some(Marker::Task { .. }), .. }));
    for (i, block) in doc.blocks.iter().enumerate() {
        if i > 0 && task(Some(block)) {
            y += look.over_task;
        }
        match block {
            Block::Gap if task(doc.blocks.get(i + 1)) => {}
            Block::Gap => y += look.gap,
            Block::Para { spans, indent, quote, marker } => {
                let qx = *quote as f32 * QUOTE;
                let ix = qx + *indent as f32 * look.indent;
                let lines = flow(spans, ix, (maxw - ix).max(40.0), look, m);
                for (k, (frags, size)) in lines.into_iter().enumerate() {
                    let (h, base) = line_metrics(size, look);
                    let (mut mk, mut task) = (None, None);
                    if k == 0 {
                        match marker {
                            Some(Marker::Text(t)) => {
                                let st = Style { dim: true, ..Style::default() };
                                let w = m(t, look.size, Weight::Regular);
                                mk = Some(Frag { x: ix - w - look.after.min(8.0), w, text: t.clone(), style: st });
                            }
                            Some(Marker::Task { done, line }) => task = Some((ix - look.tick - look.after, *done, *line)),
                            None => {}
                        }
                    }
                    out.push(Line { y, h, base, frags, quote: *quote, deco: Deco::None, marker: mk, task });
                    y += h;
                }
            }
            Block::Code { text, indent, quote } => {
                let qx = *quote as f32 * QUOTE;
                let ix = qx + *indent as f32 * look.indent;
                let st = Style { mono: true, ..Style::default() };
                let code = st.size(look);
                let inner = (maxw - ix - 20.0).max(40.0);
                let src: Vec<&str> = text.split('\n').collect();
                let mut rows: Vec<String> = Vec::new();
                for l in src {
                    // Long code lines wrap by character.
                    let mut cur = String::new();
                    let mut w = 0.0;
                    for c in l.chars() {
                        let mut b = [0u8; 4];
                        let cw = m(c.encode_utf8(&mut b), code, Weight::Mono);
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
                    let h = lite_ui::theme::line(look.lh) - 1.0 + if first { 6.0 } else { 0.0 } + if last { 6.0 } else { 0.0 };
                    let base = if first { 20.0 } else { 14.0 } + look.drop();
                    let w = m(&r, code, Weight::Mono);
                    let frags = if r.is_empty() { Vec::new() } else { vec![Frag { x: ix + 10.0, w, text: r, style: st }] };
                    out.push(Line { y, h, base, frags, quote: *quote, deco: Deco::Code { first, last, x: ix }, marker: None, task: None });
                    y += h;
                }
                y += 2.0;
            }
            Block::Rule { quote } => {
                let qx = *quote as f32 * QUOTE;
                out.push(Line { y, h: 14.0, base: 0.0, frags: Vec::new(), quote: *quote, deco: Deco::Rule { x: qx }, marker: None, task: None });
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
                        natural[c] = natural[c].max(spans_width(cell, look, m) + 2.0 * CELL_PAD);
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
                        for (c, &cw) in widths.iter().enumerate().take(ncol) {
                            let empty = Vec::new();
                            let cell = row.get(c).unwrap_or(&empty);
                            let mut lines = flow(cell, cx + CELL_PAD, cw - 2.0 * CELL_PAD, look, m);
                            // Alignment inside the cell.
                            let align = aligns.get(c).copied().unwrap_or(Alignment::None);
                            if matches!(align, Alignment::Center | Alignment::Right) {
                                for (frags, _) in lines.iter_mut() {
                                    let used: f32 = frags.iter().map(|f| f.w).sum();
                                    let room = cw - 2.0 * CELL_PAD - used;
                                    let shift = if align == Alignment::Center { room / 2.0 } else { room };
                                    for f in frags.iter_mut() {
                                        f.x += shift.max(0.0);
                                    }
                                }
                            }
                            cols.push(lines);
                            cx += cw;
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
                            let h = lite_ui::theme::line(look.lh) + pad_top + pad_bot;
                            out.push(Line {
                                y,
                                h,
                                base: 14.0 + look.drop() + pad_top,
                                frags,
                                quote: *quote,
                                deco: Deco::Table { top: k == 0, head: is_head, x: qx, w: tw },
                                marker: None,
                                task: None,
                            });
                            y += h;
                        }
                    }
                    // Closing line under the last row.
                    out.push(Line { y, h: 1.0, base: 0.0, frags: Vec::new(), quote: *quote, deco: Deco::Table { top: true, head: false, x: qx, w: tw }, marker: None, task: None });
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
                            let lines = flow(&spans, qx + 10.0, (avail - 10.0).max(40.0), look, m);
                            let n = lines.len();
                            for (k, (frags, size)) in lines.into_iter().enumerate() {
                                let (h, base) = line_metrics(size, look);
                                out.push(Line {
                                    y,
                                    h,
                                    base,
                                    frags,
                                    quote: *quote,
                                    deco: Deco::Table { top: first && k == 0, head: false, x: qx, w: avail },
                                    marker: None,
                                    task: None,
                                });
                                y += h;
                                let _ = n;
                            }
                            first = false;
                        }
                        y += 4.0;
                    }
                    out.push(Line { y, h: 1.0, base: 0.0, frags: Vec::new(), quote: *quote, deco: Deco::Table { top: true, head: false, x: qx, w: avail }, marker: None, task: None });
                    y += 1.0;
                }
            }
        }
    }
    (out, y)
}


// ---------- Painting and hit testing ----------

/// The colors a rendered note is drawn with (the app's theme keys).
pub struct Colors {
    pub text: Color,
    pub dim: Color,
    pub link: Color,
    pub code_bg: Color,
    pub inline: Color,
    pub quote: Color,
    pub line: Color,
    pub tag: Color,
    pub accent: Color,
    pub on_accent: Color,
}

impl Colors {
    pub fn current() -> Colors {
        let t = theme::current();
        Colors {
            text: t.color("palette.text"),
            dim: t.color("palette.muted"),
            link: t.color("notes.link"),
            code_bg: t.color("notes.code_background"),
            inline: t.color("notes.inline_code"),
            quote: t.color("notes.quote_bar"),
            line: t.color("notes.line"),
            tag: t.color("notes.tag"),
            accent: t.color("palette.accent"),
            on_accent: t.color("palette.on_accent"),
        }
    }
}

/// Draws laid out `lines` with their origin at `o`; only the lines that meet `r`
/// (and the canvas clip) are drawn. `maxw` and `look` are what they were laid out for.
pub fn paint(cv: &mut Canvas, text: &mut Text, lines: &[Line], o: (f32, f32), r: R, maxw: f32, c: &Colors, look: &Look) {
    let (ox, oy) = o;
    for line in lines {
        let ly = oy + line.y;
        if ly + line.h < r.1 || ly > r.1 + r.3 || !cv.visible(r.0, ly, r.2, line.h) {
            continue;
        }
        for q in 0..line.quote {
            fill_rect(cv, ox + q as f32 * QUOTE + 1.0, ly, 3.0, line.h, c.quote);
        }
        let in_code = matches!(line.deco, Deco::Code { .. });
        match line.deco {
            Deco::Code { first, last, x } => {
                let top = if first { 2.0 } else { 0.0 };
                let bot = if last { 2.0 } else { 0.0 };
                fill_rect(cv, ox + x, ly + top, maxw - x, line.h - top - bot, c.code_bg);
            }
            Deco::Rule { x } => fill_rect(cv, ox + x, ly + 7.0, maxw - x, 1.0, c.line),
            Deco::Table { top, head, x, w } => {
                if head {
                    fill_rect(cv, ox + x, ly, w, line.h, c.inline);
                }
                if top {
                    fill_rect(cv, ox + x, ly, w, 1.0, c.line);
                }
            }
            Deco::None => {}
        }
        if let Some(mk) = &line.marker {
            text.draw(cv, &mk.text, ox + mk.x, ly + line.base, look.size, Weight::Regular, c.dim);
        }
        if let Some((tx, done, _)) = line.task {
            let (side, corner) = (look.tick, theme::current().round(look.corner));
            // Beside the middle of the text's line.
            let by = (ly + line.base - look.size * 0.36 - side / 2.0).round();
            let bx = (ox + tx).round();
            if done {
                fill_rrect(cv, bx, by, side, side, corner, c.accent);
                icons::check(cv, bx + side / 2.0, by + side / 2.0, side * 0.8, c.on_accent);
            } else {
                fill_ring(cv, (bx, by, side, side, corner), (bx + 1.7, by + 1.7, side - 3.4, side - 3.4, (corner - 1.7).max(0.0)), c.dim);
            }
        }
        for f in &line.frags {
            let st = f.style;
            let size = st.size(look);
            let (fx, base) = (ox + f.x, ly + line.base);
            if st.mono && !in_code {
                fill_rrect(cv, fx - 3.0, ly + 2.0, f.w + 6.0, line.h - 4.0, 4.0, c.inline);
            }
            if st.tag.is_some() {
                let ph = (line.h - 6.0).min(20.0);
                let py = (base - TAG_SIZE * 0.36 - ph / 2.0).round();
                fill_rrect(cv, fx - TAG_PAD, py, f.w + 2.0 * TAG_PAD, ph, ph / 2.0, c.tag);
            }
            let color = if st.link.is_some() {
                c.link
            } else if st.dim || st.done || st.tag.is_some() {
                c.dim
            } else {
                c.text
            };
            text.draw(cv, &f.text, fx, base, size, st.weight(), color);
            if st.strike || st.done {
                fill_rect(cv, fx, base - size * 0.3, f.w, 1.2, color);
            }
            if st.link.is_some() {
                fill_rect(cv, fx, base + 2.0, f.w, 1.0, fade(c.link, 0.55));
            }
        }
    }
}

/// What a click on laid out lines reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// A checklist item: its source line (the box, or the item's text as a label).
    Task(u32),
    /// A link: its index in [`Doc::links`].
    Link(u16),
    /// A hashtag: its index in [`Doc::tags`].
    Tag(u16),
}

/// What is at (x, y), relative to the lines' origin.
pub fn hit(lines: &[Line], x: f32, y: f32, look: &Look) -> Option<Hit> {
    let line = lines.iter().find(|l| y >= l.y && y < l.y + l.h)?;
    if let Some((tx, _, src)) = line.task {
        if x >= tx - 4.0 && x <= tx + look.tick + 4.0 {
            return Some(Hit::Task(src));
        }
    }
    let f = line.frags.iter().find(|f| x >= f.x - 2.0 && x <= f.x + f.w + 2.0);
    if let Some(f) = f {
        if let Some(l) = f.style.link {
            return Some(Hit::Link(l));
        }
        if let Some(t) = f.style.tag {
            return Some(Hit::Tag(t));
        }
        return line.task.map(|t| Hit::Task(t.2));
    }
    None
}

/// The place in the Markdown `source` of the text at (x, y), relative to the lines'
/// origin: where the cursor goes when that place is pressed to write there. Under the
/// last line it is the end.
pub fn source_at(lines: &[Line], source: &str, x: f32, y: f32, look: &Look, m: &mut Measure) -> usize {
    // The rendered text is the source without its marks, in the same order: each
    // fragment is looked for after the one before.
    let mut at = 0;
    for line in lines {
        let here = y < line.y + line.h;
        let last = line.frags.len().saturating_sub(1);
        for (i, f) in line.frags.iter().enumerate() {
            let start = source[at..].find(f.text.as_str()).map_or(at, |k| at + k);
            let found = source[start..].starts_with(f.text.as_str());
            if here && (x < f.x + f.w || i == last) {
                if !found {
                    return start;
                }
                let mut best = (f32::MAX, 0);
                for k in f.text.char_indices().map(|(k, _)| k).chain([f.text.len()]) {
                    let far = (f.x + m(&f.text[..k], f.style.size(look), f.style.weight()) - x).abs();
                    if far < best.0 {
                        best = (far, k);
                    }
                }
                return start + best.1;
            }
            if found {
                at = start + f.text.len();
            }
        }
        if here {
            return at;
        }
    }
    source.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn measure(s: &str, size: f32, _w: Weight) -> f32 {
        s.chars().count() as f32 * size * 0.55
    }

    fn lay(src: &str, w: f32) -> (Vec<Line>, f32) {
        let doc = parse(src);
        layout(&doc, w, &CARD, &mut measure)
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
        assert_eq!(marks, vec!["1.", "2.", "◦"]);
        let tasks: Vec<(bool, u32)> = lines.iter().filter_map(|l| l.task.map(|t| (t.1, t.2))).collect();
        assert_eq!(tasks, vec![(true, 3)]);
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
    fn a_point_of_the_rendered_text_is_found_in_the_source() {
        let src = "Uno **due** tre\n\n- [ ] quattro\n- [x] cinque\n";
        let (lines, h) = lay(src, 400.0);
        let at = |line: usize, word: &str, k: usize| {
            let l = &lines[line];
            let f = l.frags.iter().find(|f| f.text.contains(word)).unwrap();
            let x = f.x + measure(&f.text[..f.text.find(word).unwrap() + k], f.style.size(&CARD), Weight::Regular);
            source_at(&lines, src, x, l.y + 2.0, &CARD, &mut measure)
        };
        assert_eq!(at(0, "due", 1), src.find("due").unwrap() + 1);
        let tasks: Vec<usize> = lines.iter().enumerate().filter(|(_, l)| l.task.is_some()).map(|(i, _)| i).collect();
        assert_eq!(at(tasks[1], "cinque", 0), src.find("cinque").unwrap());
        assert_eq!(source_at(&lines, src, 0.0, h + 50.0, &CARD, &mut measure), src.len());
    }

    #[test]
    fn a_page_keeps_the_spaces_of_the_look() {
        let doc = parse("Testo\n\n- [x] uno\n- [ ] due\n\nFine");
        let (lines, _) = layout(&doc, 400.0, &PAGE, &mut measure);
        let gaps: Vec<f32> = lines.windows(2).map(|w| (w[1].y - w[0].y - w[0].h).round()).collect();
        assert_eq!(gaps, vec![10.0, 10.0, 16.0]);
        // The box is where the text of the page starts, and the item's text after it.
        assert_eq!((lines[1].task.unwrap().0, lines[1].frags[0].x), (0.0, 31.0));
    }

    #[test]
    fn links_are_collected() {
        let doc = parse("[a](https://x.y) ![i](https://p/q.png)");
        assert_eq!(doc.links, vec!["https://x.y", "https://p/q.png"]);
    }

    #[test]
    fn hashtags_become_tag_spans() {
        assert_eq!(hashtags("buy #milk, not a#b or #1 (#Città)"), vec![(4, 9, "milk".to_string()), (26, 33, "città".to_string())]);
        let doc = parse("idea #work\n`#code` [#link](https://x)");
        assert_eq!(doc.tags, vec!["work"]);
        let (lines, _) = layout(&doc, 400.0, &CARD, &mut measure);
        assert!(lines[0].frags.iter().any(|f| f.style.tag == Some(0) && f.text == "#work"));
    }

    #[test]
    fn line_breaks_are_kept_and_done_items_marked() {
        let (lines, _) = lay("one\ntwo\n\n- [x] done\n- [ ] open", 400.0);
        assert_eq!(texts(&lines)[..2], ["one".to_string(), "two".to_string()]);
        let done: Vec<bool> = lines.iter().filter(|l| l.task.is_some()).map(|l| l.frags.iter().all(|f| f.style.done)).collect();
        assert_eq!(done, vec![true, false]);
        let rows: Vec<u32> = lines.iter().filter_map(|l| l.task.map(|t| t.2)).collect();
        assert_eq!(rows, vec![3, 4]);
    }
}
