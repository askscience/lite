//! The Markdown preview beside the text (LiteAura renders it as HTML on the
//! server; here the source becomes a `lite_ui::richtext` document): headings,
//! paragraphs, lists with task boxes, quotes, fenced and indented code,
//! rules, tables as preformatted text, and inline bold, italic, code,
//! strikethrough, links and pictures (shown by their description). It is
//! built again a moment after the typing stops, and only while it shows.

use std::time::{Duration, Instant};

use lite_ui::richtext::{self, Block, Colors, Doc, Layout, Span, Style};
use lite_ui::scroll::Scroll;
use lite_ui::text::Metrics;
use lite_ui::R;

/// The pause after typing before the preview follows.
const DELAY: Duration = Duration::from_millis(150);
/// A longer source is not previewed (it would cost too much on a netbook).
pub const MAX_SOURCE: usize = 1024 * 1024;

#[derive(Default)]
pub struct Preview {
    pub doc: Doc,
    pub lay: Layout,
    pub scroll: Scroll,
    /// The source and width the layout was made for.
    key: Option<(u64, String, f32, f32)>,
    due: Option<Instant>,
}

impl Preview {
    /// The text or the look changed: build again after a pause.
    pub fn stale(&mut self) {
        self.due = Some(Instant::now() + DELAY);
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.due
    }

    /// True when the pause is over: repaint the preview.
    pub fn tick(&mut self, now: Instant) -> bool {
        if self.due.is_some_and(|t| now >= t) {
            self.due = None;
            return true;
        }
        false
    }

    pub fn scrolling(&self) -> bool {
        self.scroll.running()
    }

    /// Builds the document from tab `id`'s `source` (revision `rev`) for a
    /// pane `r`, unless it was made for the same. While the typing goes on the
    /// last document stays.
    pub fn ensure(&mut self, id: &str, rev: u64, source: impl FnOnce() -> String, r: R, base: f32, m: &impl Metrics) {
        let maxw = (r.2 - 40.0).clamp(80.0, 760.0);
        let old = self.key.take();
        let same_tab = old.as_ref().is_some_and(|k| k.1 == id);
        let text_changed = !same_tab || old.as_ref().is_some_and(|k| k.0 != rev);
        let parse_now = !same_tab || (text_changed && self.due.is_none());
        let kept_rev = if parse_now { rev } else { old.as_ref().map_or(rev, |k| k.0) };
        if parse_now {
            self.doc = parse(&source());
        }
        if parse_now || old.as_ref().is_none_or(|k| k.2 != maxw || k.3 != base) {
            self.lay = richtext::layout(&self.doc, base, maxw, m);
        }
        self.scroll.layout(self.lay.height + 40.0, r.3);
        if !same_tab {
            self.scroll.reset();
        }
        self.key = Some((kept_rev, id.to_string(), maxw, base));
    }

    /// Drops the document (the tab is not Markdown, or the pane is hidden).
    pub fn clear(&mut self) {
        if self.key.is_some() {
            *self = Preview::default();
        }
    }

    pub fn colors() -> Colors {
        Colors::current()
    }
}

// ---------- Markdown ----------

/// A Markdown source as a rich text document.
pub fn parse(src: &str) -> Doc {
    let mut doc = Doc::default();
    let lines: Vec<&str> = src.lines().collect();
    let mut i = 0;
    let mut para: Vec<&str> = Vec::new();
    let flush = |doc: &mut Doc, para: &mut Vec<&str>| {
        if !para.is_empty() {
            let text = para.join(" ");
            let spans = inline(&text, Style::default(), doc);
            doc.push(Block::para(spans));
            para.clear();
        }
    };
    while i < lines.len() {
        let raw = lines[i];
        let line = raw.trim_end();
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        // Fenced code.
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            flush(&mut doc, &mut para);
            let fence = &trimmed[..3];
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() && !lines[i].trim_start().starts_with(fence) {
                code.push(lines[i]);
                i += 1;
            }
            doc.push(Block::Code { text: code.join("\n"), quote: 0 });
            i += 1;
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut doc, &mut para);
            i += 1;
            continue;
        }
        // Indented code (not inside a paragraph).
        if indent >= 4 && para.is_empty() && !is_list(trimmed) {
            let mut code = Vec::new();
            while i < lines.len() && (lines[i].starts_with("    ") || lines[i].starts_with('\t') || lines[i].trim().is_empty()) {
                code.push(lines[i].strip_prefix("    ").or_else(|| lines[i].strip_prefix('\t')).unwrap_or(""));
                i += 1;
            }
            while code.last().is_some_and(|l| l.trim().is_empty()) {
                code.pop();
            }
            doc.push(Block::Code { text: code.join("\n"), quote: 0 });
            continue;
        }
        // Headings.
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with([' ', '\t']) || (1..=6).contains(&hashes) && trimmed.len() == hashes {
            flush(&mut doc, &mut para);
            let text = trimmed[hashes..].trim().trim_end_matches('#').trim_end();
            let style = Style { heading: hashes as u8, ..Style::default() };
            let spans = inline(text, style, &mut doc);
            doc.push(Block::para(spans));
            i += 1;
            continue;
        }
        // Setext headings.
        if !para.is_empty() && !trimmed.is_empty() && (trimmed.bytes().all(|b| b == b'=') || (trimmed.bytes().all(|b| b == b'-') && trimmed.len() >= 2)) {
            let level = if trimmed.starts_with('=') { 1 } else { 2 };
            let text = para.join(" ");
            para.clear();
            let spans = inline(&text, Style { heading: level, ..Style::default() }, &mut doc);
            doc.push(Block::para(spans));
            i += 1;
            continue;
        }
        // Rules.
        let marks = trimmed.bytes().filter(|b| matches!(b, b'-' | b'*' | b'_')).count();
        if marks >= 3 && trimmed.bytes().all(|b| matches!(b, b'-' | b'*' | b'_' | b' ')) && trimmed.bytes().filter(|b| *b != b' ').collect::<std::collections::HashSet<_>>().len() == 1 {
            flush(&mut doc, &mut para);
            doc.push(Block::Rule);
            i += 1;
            continue;
        }
        // Quotes.
        if trimmed.starts_with('>') {
            flush(&mut doc, &mut para);
            let mut text = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('>') {
                text.push(lines[i].trim_start().trim_start_matches('>').trim());
                i += 1;
            }
            let joined = text.join(" ");
            let spans = inline(&joined, Style::default(), &mut doc);
            doc.push(Block::Para { spans, indent: 0, quote: 1, marker: None });
            continue;
        }
        // Lists.
        if let Some((marker, rest)) = list_item(trimmed) {
            flush(&mut doc, &mut para);
            let level = (indent / 2).min(6) as u8;
            let (marker, rest) = match rest.strip_prefix("[ ] ").map(|r| ("\u{2610}", r)).or_else(|| rest.strip_prefix("[x] ").or_else(|| rest.strip_prefix("[X] ")).map(|r| ("\u{2611}", r))) {
                Some((box_, r)) => (box_.to_string(), r),
                None => (marker, rest),
            };
            let spans = inline(rest, Style::default(), &mut doc);
            doc.push(Block::Para { spans, indent: level + 1, quote: 0, marker: Some(marker) });
            i += 1;
            continue;
        }
        // Tables: kept as preformatted text.
        if trimmed.starts_with('|') && lines.get(i + 1).is_some_and(|n| n.trim_start().starts_with('|') && n.contains('-')) {
            flush(&mut doc, &mut para);
            let mut rows = Vec::new();
            while i < lines.len() && lines[i].trim_start().starts_with('|') {
                rows.push(lines[i].trim());
                i += 1;
            }
            doc.push(Block::Code { text: rows.join("\n"), quote: 0 });
            continue;
        }
        para.push(trimmed);
        i += 1;
    }
    flush(&mut doc, &mut para);
    doc
}

fn is_list(t: &str) -> bool {
    list_item(t).is_some()
}

/// A list item: its marker and its text.
fn list_item(t: &str) -> Option<(String, &str)> {
    if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")).or_else(|| t.strip_prefix("+ ")) {
        return Some(("\u{2022}".to_string(), rest));
    }
    let d = t.bytes().take_while(u8::is_ascii_digit).count();
    if d > 0 && d < 10 && matches!(t.as_bytes().get(d), Some(b'.' | b')')) && t.as_bytes().get(d + 1) == Some(&b' ') {
        return Some((format!("{}.", &t[..d]), &t[d + 2..]));
    }
    None
}

/// Inline Markdown: `code`, **bold**, *italic*, ~~strike~~, [links](url) and
/// ![pictures](url) (their description, dimmed).
fn inline(s: &str, base: Style, doc: &mut Doc) -> Vec<Span> {
    let mut out: Vec<Span> = Vec::new();
    let mut buf = String::new();
    let mut style = base;
    let push = |out: &mut Vec<Span>, buf: &mut String, style: Style| {
        if !buf.is_empty() {
            out.push(Span::new(std::mem::take(buf), style));
        }
    };
    let b = s.as_bytes();
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        if rest.starts_with('\\') && rest.len() > 1 && rest.as_bytes()[1].is_ascii_punctuation() {
            buf.push(rest.as_bytes()[1] as char);
            i += 2;
            continue;
        }
        if rest.starts_with('`') {
            let ticks = rest.bytes().take_while(|&c| c == b'`').count();
            let fence = &rest[..ticks];
            if let Some(end) = rest[ticks..].find(fence) {
                push(&mut out, &mut buf, style);
                let code = rest[ticks..ticks + end].trim();
                out.push(Span::new(code, Style { mono: true, ..style }));
                i += ticks + end + ticks;
                continue;
            }
        }
        if rest.starts_with("**") || rest.starts_with("__") {
            push(&mut out, &mut buf, style);
            style.bold = !style.bold;
            i += 2;
            continue;
        }
        if rest.starts_with("~~") {
            push(&mut out, &mut buf, style);
            style.strike = !style.strike;
            i += 2;
            continue;
        }
        if (rest.starts_with('*') || rest.starts_with('_')) && rest.len() > 1 {
            let prev = s[..i].chars().next_back();
            let next = rest[1..].chars().next();
            let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric());
            let opening = !style.italic && next.is_some_and(|c| !c.is_whitespace()) && !(rest.starts_with('_') && word(prev));
            let closing = style.italic && prev.is_some_and(|c| !c.is_whitespace()) && !(rest.starts_with('_') && word(next));
            if opening || closing {
                push(&mut out, &mut buf, style);
                style.italic = !style.italic;
                i += 1;
                continue;
            }
        }
        let img = rest.starts_with("![");
        if img || rest.starts_with('[') {
            let open = i + usize::from(img);
            if let Some(close) = s[open + 1..].find(']').map(|e| open + 1 + e) {
                if b.get(close + 1) == Some(&b'(') {
                    if let Some(end) = s[close + 2..].find(')').map(|e| close + 2 + e) {
                        push(&mut out, &mut buf, style);
                        let label = &s[open + 1..close];
                        let url = s[close + 2..end].split_whitespace().next().unwrap_or("");
                        if img {
                            out.push(Span::new(if label.is_empty() { url } else { label }, Style { dim: true, ..style }));
                        } else {
                            let link = doc.link(url);
                            for sp in inline(label, style, doc) {
                                out.push(Span::new(sp.text, Style { link: Some(link), ..sp.style }));
                            }
                        }
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        if rest.starts_with("https://") || rest.starts_with("http://") {
            let end = rest.find(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == ')').unwrap_or(rest.len());
            let url = rest[..end].trim_end_matches(['.', ',', ';', ':']);
            if !url.is_empty() {
                push(&mut out, &mut buf, style);
                let link = doc.link(url);
                out.push(Span::new(url, Style { link: Some(link), ..style }));
                i += url.len();
                continue;
            }
        }
        let c = rest.chars().next().unwrap_or(' ');
        buf.push(c);
        i += c.len_utf8();
    }
    push(&mut out, &mut buf, style);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(b: &Block) -> Vec<(String, Style)> {
        match b {
            Block::Para { spans, .. } => spans.iter().map(|s| (s.text.clone(), s.style)).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn blocks() {
        let d = parse("# Title\n\nSome *text* with **bold** and `code`.\n\n- one\n- [x] done\n\n```rs\nfn x() {}\n```\n\n---\n> quoted\n\n1. first\n");
        assert_eq!(d.blocks.len(), 8);
        assert_eq!(texts(&d.blocks[0])[0].1.heading, 1);
        let p = texts(&d.blocks[1]);
        assert!(p.iter().any(|(t, s)| t == "text" && s.italic));
        assert!(p.iter().any(|(t, s)| t == "bold" && s.bold));
        assert!(p.iter().any(|(t, s)| t == "code" && s.mono));
        assert!(matches!(&d.blocks[2], Block::Para { marker: Some(m), .. } if m == "\u{2022}"));
        assert!(matches!(&d.blocks[3], Block::Para { marker: Some(m), .. } if m == "\u{2611}"));
        assert!(matches!(&d.blocks[4], Block::Code { text, .. } if text == "fn x() {}"));
        assert!(matches!(d.blocks[5], Block::Rule));
        assert!(matches!(d.blocks[6], Block::Para { quote: 1, .. }));
        assert!(matches!(&d.blocks[7], Block::Para { marker: Some(m), .. } if m == "1."));
    }

    #[test]
    fn links_and_words() {
        let d = parse("See [the docs](https://x.org) or https://y.org. snake_case_name stays.");
        assert_eq!(d.links, vec!["https://x.org", "https://y.org"]);
        let p = texts(&d.blocks[0]);
        assert!(p.iter().any(|(t, s)| t == "the docs" && s.link == Some(0)));
        assert!(p.iter().all(|(_, s)| !s.italic));
        assert!(p.iter().any(|(t, _)| t.contains("snake_case_name")));
    }
}
