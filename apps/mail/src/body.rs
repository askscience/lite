//! A message body as lite-ui rich text: no web engine.
//!
//! HTML goes through the core's allow-list sanitizer first (no scripts,
//! styles, forms, frames or event handlers; links kept only for http, https
//! and mailto; `cid:` and `data:` pictures dropped), then its tokens become
//! `lite_ui::richtext` blocks: headings, paragraphs, line breaks, bold,
//! italic, struck and monospace text, links, bullet and numbered lists
//! (nested), quotes, preformatted text, rules and pictures.
//!
//! Tables: mail uses them for layout far more than for data. A table whose
//! cells hold only short inline text, with at least two cells in a row, is a
//! data table: one line per row, cells joined with a middle dot, header cells
//! in bold. Any other table (nested tables, pictures, paragraphs or lists in
//! its cells) is a layout table: its cells become paragraphs in reading order.
//!
//! Remote pictures are blocked by default (LiteAura's window let the
//! browser fetch them; here they stay out until the user asks, as other mail
//! readers do: a picture from the web tells the sender the mail was read).
//! Blocked ones are counted so the reader can offer to show them.
//!
//! A plain-text body becomes paragraphs (line breaks kept), `>` quotes as
//! quote levels, and web and mail addresses as links.

use lite_mail_core::html::{self, Token};
use lite_ui::richtext::{Block, Doc, Span, Style};

/// The body of a message as rich text.
pub struct Body {
    pub doc: Doc,
    /// Pictures from the web left out (0 when shown or none).
    pub blocked: usize,
}

/// A mail with a look of its own (tables, colours, pictures), to be shown as
/// it was sent; one that is only words reads better as text.
pub fn designed(source: &str) -> bool {
    let mut quoted = 0u32;
    html::tokenize(source).into_iter().any(|tok| match tok {
        Token::Start { name, attrs, .. } => {
            if name == "blockquote" {
                quoted += 1;
            }
            let style = html::attr(&attrs, "style").unwrap_or("").to_ascii_lowercase();
            quoted == 0 && (matches!(name.as_str(), "table" | "style" | "img" | "center") || html::attr(&attrs, "bgcolor").is_some() || style.contains("background"))
        }
        Token::End { name } => {
            if name == "blockquote" {
                quoted = quoted.saturating_sub(1);
            }
            false
        }
        _ => false,
    })
}

#[derive(Default)]
struct Builder {
    doc: Doc,
    spans: Vec<Span>,
    bold: u32,
    italic: u32,
    mono: u32,
    strike: u32,
    dim: u32,
    heading: u8,
    links: Vec<Option<u16>>,
    quote: u8,
    lists: Vec<Option<u64>>,
    marker: Option<String>,
    pre: Option<String>,
    /// Open tables: whether each is a data table, and cells in its row.
    tables: Vec<(bool, u32)>,
    remote: bool,
    blocked: usize,
}

impl Builder {
    fn style(&self) -> Style {
        Style {
            bold: self.bold > 0,
            italic: self.italic > 0,
            mono: self.mono > 0,
            strike: self.strike > 0,
            dim: self.dim > 0,
            link: self.links.iter().rev().find_map(|l| *l),
            heading: self.heading,
        }
    }

    fn text(&mut self, t: &str) {
        if let Some(p) = &mut self.pre {
            p.push_str(t);
            return;
        }
        let mut s = String::with_capacity(t.len());
        let mut space = self.spans.last().map(|l| l.text.ends_with([' ', '\n'])).unwrap_or(true);
        for c in t.chars() {
            // Mail HTML is full of non-breaking spaces used as layout.
            if c.is_whitespace() || c == '\u{a0}' || c == '\u{200c}' || c == '\u{200b}' || c == '\u{34f}' {
                if !space {
                    s.push(' ');
                    space = true;
                }
            } else {
                s.push(c);
                space = false;
            }
        }
        if s.is_empty() || (s == " " && self.spans.is_empty()) {
            return;
        }
        let style = self.style();
        match self.spans.last_mut() {
            Some(last) if last.style == style => last.text.push_str(&s),
            _ => self.spans.push(Span::new(s, style)),
        }
    }

    fn line_break(&mut self) {
        if let Some(p) = &mut self.pre {
            p.push('\n');
            return;
        }
        if let Some(last) = self.spans.last_mut() {
            let t = last.text.trim_end_matches(' ').len();
            last.text.truncate(t);
            last.text.push('\n');
        }
    }

    fn flush(&mut self) {
        while let Some(last) = self.spans.last_mut() {
            let t = last.text.trim_end().len();
            last.text.truncate(t);
            if last.text.is_empty() {
                self.spans.pop();
            } else {
                break;
            }
        }
        if self.spans.iter().all(|s| s.text.trim().is_empty()) {
            self.spans.clear();
            return;
        }
        if let Some(first) = self.spans.first_mut() {
            let t = first.text.trim_start().to_string();
            first.text = t;
        }
        let indent = self.lists.len().saturating_sub(1) as u8;
        let marker = self.marker.take();
        let indent = if marker.is_some() || !self.lists.is_empty() { indent } else { 0 };
        let spans = std::mem::take(&mut self.spans);
        self.doc.push(Block::Para { spans, indent, quote: self.quote, marker });
    }

    fn in_data_table(&self) -> bool {
        self.tables.last().is_some_and(|t| t.0)
    }

    fn start(&mut self, name: &str, attrs: &[(String, String)], data_table: bool) {
        match name {
            "p" | "div" | "section" | "article" | "header" | "footer" | "figure" | "main" | "aside" | "dl" | "dt" | "dd" | "details" | "summary" | "center" | "address" => self.flush(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.heading = name[1..].parse().unwrap_or(2);
            }
            "br" => self.line_break(),
            "b" | "strong" => self.bold += 1,
            "i" | "em" | "cite" | "dfn" | "var" => self.italic += 1,
            "s" | "del" | "strike" => self.strike += 1,
            "code" | "kbd" | "samp" | "tt" => self.mono += 1,
            "small" | "figcaption" => {
                if name == "figcaption" {
                    self.flush();
                }
                self.dim += 1;
            }
            "a" => {
                let link = html::attr(attrs, "href").filter(|h| h.starts_with("http") || h.starts_with("mailto:")).map(|h| self.doc.link(h));
                self.links.push(link);
            }
            "ul" | "ol" => {
                self.flush();
                let start = html::attr(attrs, "start").and_then(|s| s.parse::<u64>().ok()).unwrap_or(1);
                self.lists.push((name == "ol").then_some(start));
            }
            "li" => {
                self.flush();
                let marker = match self.lists.last_mut() {
                    Some(Some(n)) => {
                        let m = format!("{n}.");
                        *n += 1;
                        m
                    }
                    Some(None) => if self.lists.len() > 1 { "◦" } else { "•" }.to_string(),
                    None => "•".to_string(),
                };
                if self.lists.is_empty() {
                    self.lists.push(None);
                }
                self.marker = Some(marker);
            }
            "blockquote" => {
                self.flush();
                self.quote = self.quote.saturating_add(1);
            }
            "pre" => {
                self.flush();
                self.pre = Some(String::new());
            }
            "hr" => {
                self.flush();
                self.doc.push(Block::Rule);
            }
            "table" => {
                self.flush();
                self.tables.push((data_table, 0));
            }
            "tr" => {
                self.flush();
                if let Some(t) = self.tables.last_mut() {
                    t.1 = 0;
                }
            }
            "td" | "th" => {
                if self.in_data_table() {
                    let first = self.tables.last().map(|t| t.1 == 0).unwrap_or(true);
                    if !first {
                        self.spans.push(Span::new(" · ", Style { dim: true, ..Style::default() }));
                    }
                    if let Some(t) = self.tables.last_mut() {
                        t.1 += 1;
                    }
                    if name == "th" {
                        self.bold += 1;
                    }
                } else {
                    self.flush();
                }
            }
            "img" => self.image(attrs),
            "audio" | "video" => {
                if let Some(src) = html::attr(attrs, "src") {
                    self.flush();
                    let l = self.doc.link(src);
                    self.spans.push(Span::new(format!("▶ {src}"), Style { link: Some(l), ..Style::default() }));
                    self.flush();
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, name: &str) {
        match name {
            "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "aside" | "dl" | "dt" | "dd" | "details" | "summary" | "center" | "address" | "li" | "tr" | "figure" => {
                self.flush()
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.heading = 0;
            }
            "b" | "strong" => self.bold = self.bold.saturating_sub(1),
            "th" => {
                if self.in_data_table() {
                    self.bold = self.bold.saturating_sub(1);
                } else {
                    self.flush();
                }
            }
            "td" => {
                if !self.in_data_table() {
                    self.flush();
                }
            }
            "i" | "em" | "cite" | "dfn" | "var" => self.italic = self.italic.saturating_sub(1),
            "s" | "del" | "strike" => self.strike = self.strike.saturating_sub(1),
            "code" | "kbd" | "samp" | "tt" => self.mono = self.mono.saturating_sub(1),
            "small" => self.dim = self.dim.saturating_sub(1),
            "figcaption" => {
                self.flush();
                self.dim = self.dim.saturating_sub(1);
            }
            "a" => {
                self.links.pop();
            }
            "ul" | "ol" => {
                self.flush();
                self.lists.pop();
                self.marker = None;
            }
            "blockquote" => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
            }
            "pre" => {
                if let Some(text) = self.pre.take() {
                    let text = text.trim_matches('\n').to_string();
                    if !text.trim().is_empty() {
                        self.doc.push(Block::Code { text, quote: self.quote });
                    }
                }
            }
            "table" => {
                self.flush();
                self.tables.pop();
            }
            _ => {}
        }
    }

    fn image(&mut self, attrs: &[(String, String)]) {
        let Some(src) = html::attr(attrs, "src").filter(|s| s.starts_with("http")) else { return };
        let dim = |k: &str| html::attr(attrs, k).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
        let (w, h) = (dim("width"), dim("height"));
        // Tracking pixels and spacers: never shown, never counted.
        if (w > 0 && w <= 2) || (h > 0 && h <= 2) {
            return;
        }
        if !self.remote {
            self.blocked += 1;
            // The description stands in for a blocked picture that says something.
            if let Some(alt) = html::attr(attrs, "alt").map(str::trim).filter(|a| a.len() > 1) {
                let style = Style { dim: true, ..self.style() };
                self.spans.push(Span::new(format!("[{alt}] "), style));
            }
            return;
        }
        let (w, h) = if w > 0 && h > 0 { (w, h) } else { (0, 0) };
        let alt = html::attr(attrs, "alt").unwrap_or("").to_string();
        self.flush();
        let index = self.doc.image(src);
        self.doc.push(Block::Image { index, w, h, alt, quote: self.quote });
    }
}

/// Which tables of the token stream are data tables (by their position
/// among the `table` start tags).
fn data_tables(toks: &[Token]) -> Vec<bool> {
    let mut out = Vec::new();
    // Per open table: its index, and what is seen inside.
    struct Open {
        index: usize,
        nested: bool,
        blocks: bool,
        wide_row: bool,
        cells_in_row: u32,
        text: usize,
        cells: u32,
    }
    let mut stack: Vec<Open> = Vec::new();
    for tok in toks {
        match tok {
            Token::Start { name, .. } => match name.as_str() {
                "table" => {
                    if let Some(o) = stack.last_mut() {
                        o.nested = true;
                    }
                    out.push(false);
                    stack.push(Open { index: out.len() - 1, nested: false, blocks: false, wide_row: false, cells_in_row: 0, text: 0, cells: 0 });
                }
                "tr" => {
                    if let Some(o) = stack.last_mut() {
                        o.cells_in_row = 0;
                    }
                }
                "td" | "th" => {
                    if let Some(o) = stack.last_mut() {
                        o.cells_in_row += 1;
                        o.cells += 1;
                        if o.cells_in_row >= 2 {
                            o.wide_row = true;
                        }
                    }
                }
                "p" | "div" | "img" | "ul" | "ol" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre" | "hr" => {
                    if let Some(o) = stack.last_mut() {
                        o.blocks = true;
                    }
                }
                _ => {}
            },
            Token::End { name } if name == "table" => {
                if let Some(o) = stack.pop() {
                    let short = o.cells > 0 && o.text / o.cells as usize <= 80;
                    out[o.index] = !o.nested && !o.blocks && o.wide_row && short;
                }
            }
            Token::Text(t) => {
                if let Some(o) = stack.last_mut() {
                    o.text += t.trim().chars().count();
                }
            }
            _ => {}
        }
    }
    out
}

/// The HTML body of a message; `remote` shows pictures from the web.
pub fn from_html(body_html: &str, remote: bool) -> Body {
    let clean = html::sanitize(body_html, &html::SanitizeOptions { base: None, image_proxy: None });
    let toks = html::tokenize(&clean);
    let kinds = data_tables(&toks);
    let mut tables = 0usize;
    let mut b = Builder { remote, ..Builder::default() };
    for tok in toks {
        match tok {
            Token::Start { name, attrs, self_closing } => {
                let data = if name == "table" {
                    tables += 1;
                    kinds.get(tables - 1).copied().unwrap_or(false)
                } else {
                    false
                };
                b.start(&name, &attrs, data);
                if self_closing && !html::is_void(&name) {
                    b.end(&name);
                }
            }
            Token::End { name } => b.end(&name),
            Token::Text(t) => b.text(&t),
        }
    }
    b.flush();
    if let Some(text) = b.pre.take() {
        if !text.trim().is_empty() {
            b.doc.push(Block::Code { text, quote: 0 });
        }
    }
    Body { doc: b.doc, blocked: b.blocked }
}

/// Splits `line` into plain spans and links (web and mail addresses).
fn linkify(doc: &mut Doc, line: &str, base: Style, out: &mut Vec<Span>) {
    let mut rest = line;
    while !rest.is_empty() {
        let found = ["https://", "http://", "mailto:", "www."].iter().filter_map(|p| rest.find(p).map(|i| (i, *p))).min_by_key(|(i, _)| *i);
        let Some((at, prefix)) = found else {
            push(out, rest, base);
            break;
        };
        // "www." only at a word start.
        if prefix == "www." && at > 0 && rest[..at].chars().last().is_some_and(|c| c.is_alphanumeric() || c == '/' || c == '.') {
            push(out, &rest[..at + 4], base);
            rest = &rest[at + 4..];
            continue;
        }
        push(out, &rest[..at], base);
        let tail = &rest[at..];
        let mut end = tail.find(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"').unwrap_or(tail.len());
        while end > 0 && tail[..end].ends_with(['.', ',', ';', ':', '!', '?', ')', ']', '\'']) {
            end -= 1;
        }
        let url = &tail[..end];
        if url.len() <= prefix.len() {
            push(out, &tail[..prefix.len().min(tail.len())], base);
            rest = &tail[prefix.len().min(tail.len())..];
            continue;
        }
        let href = if prefix == "www." { format!("https://{url}") } else { url.to_string() };
        let l = doc.link(&href);
        out.push(Span::new(url, Style { link: Some(l), ..base }));
        rest = &tail[end..];
    }
}

fn push(out: &mut Vec<Span>, s: &str, style: Style) {
    if s.is_empty() {
        return;
    }
    match out.last_mut() {
        Some(last) if last.style == style => last.text.push_str(s),
        _ => out.push(Span::new(s, style)),
    }
}

/// A plain-text body: paragraphs at blank lines (line breaks kept), `>`
/// quotes as quote levels, the `-- ` signature dimmed, links.
pub fn from_text(text: &str) -> Doc {
    let mut doc = Doc::default();
    let mut spans: Vec<Span> = Vec::new();
    let mut quote = 0u8;
    let mut sig = false;
    let flush = |doc: &mut Doc, spans: &mut Vec<Span>, quote: u8| {
        while spans.last().is_some_and(|s| s.text.trim().is_empty()) {
            spans.pop();
        }
        if let Some(last) = spans.last_mut() {
            let t = last.text.trim_end().len();
            last.text.truncate(t);
        }
        if !spans.is_empty() {
            doc.push(Block::Para { spans: std::mem::take(spans), indent: 0, quote, marker: None });
        }
    };
    for raw in text.replace("\r\n", "\n").split('\n') {
        let mut line = raw;
        let mut q = 0u8;
        loop {
            let t = line.trim_start_matches(' ');
            if let Some(r) = t.strip_prefix('>') {
                q = q.saturating_add(1);
                line = r.strip_prefix(' ').unwrap_or(r);
            } else {
                break;
            }
        }
        if q == 0 && (raw == "-- " || raw == "--") {
            flush(&mut doc, &mut spans, quote);
            quote = 0;
            sig = true;
            doc.push(Block::para(vec![Span::new("--", Style { dim: true, ..Style::default() })]));
            continue;
        }
        if line.trim().is_empty() || q != quote {
            flush(&mut doc, &mut spans, quote);
            quote = q;
            if line.trim().is_empty() {
                continue;
            }
        }
        if !spans.is_empty() {
            if let Some(last) = spans.last_mut() {
                last.text.push('\n');
            }
        }
        let base = Style { dim: sig, ..Style::default() };
        linkify(&mut doc, line.trim_end(), base, &mut spans);
    }
    flush(&mut doc, &mut spans, quote);
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paras(d: &Doc) -> Vec<String> {
        d.blocks
            .iter()
            .filter_map(|b| match b {
                Block::Para { spans, .. } => Some(spans.iter().map(|s| s.text.as_str()).collect()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn styled_html_with_links_and_no_scripts() {
        let b = from_html(r#"<html><head><style>p{color:red}</style></head><body><h1>News</h1><p onclick="x()">Hello <b>you</b>, see <a href="https://ex.org/a">this</a> and <a href="javascript:evil()">that</a>.</p><script>alert(1)</script></body></html>"#, false);
        let all = paras(&b.doc).join("|");
        assert_eq!(all, "News|Hello you, see this and that.");
        assert_eq!(b.doc.links, ["https://ex.org/a"]);
        assert!(!all.contains("color") && !all.contains("alert"));
    }

    #[test]
    fn remote_pictures_stay_out_until_allowed() {
        let html = r#"<p>Hi</p><img src="https://t.ex/pixel.gif" width="1" height="1"><img src="https://ex.org/logo.png" alt="Logo" width="200" height="50"><img src="cid:part1"><img src="data:image/png;base64,xx">"#;
        let b = from_html(html, false);
        assert_eq!(b.blocked, 1, "the tracking pixel, cid and data pictures are not counted");
        assert!(b.doc.images.is_empty());
        assert!(paras(&b.doc).iter().any(|p| p.contains("[Logo]")));
        let b = from_html(html, true);
        assert_eq!(b.blocked, 0);
        assert_eq!(b.doc.images, ["https://ex.org/logo.png"]);
        assert!(b.doc.blocks.iter().any(|x| matches!(x, Block::Image { w: 200, h: 50, .. })));
    }

    #[test]
    fn layout_tables_read_as_paragraphs_and_data_tables_as_rows() {
        let layout = r#"<table><tr><td><table><tr><td><p>Header text</p></td></tr></table></td></tr><tr><td><p>Body one</p></td><td><p>Side</p></td></tr></table>"#;
        assert_eq!(paras(&from_html(layout, false).doc), ["Header text", "Body one", "Side"]);
        let data = "<table><tr><th>Item</th><th>Price</th></tr><tr><td>Tea</td><td>3 €</td></tr></table>";
        let d = from_html(data, false).doc;
        assert_eq!(paras(&d), ["Item · Price", "Tea · 3 €"]);
        let Block::Para { spans, .. } = &d.blocks[0] else { panic!() };
        assert!(spans[0].style.bold, "header cells are bold");
    }

    #[test]
    fn lists_quotes_and_rules() {
        let d = from_html("<ul><li>one</li><li>two</li></ul><blockquote>said<br>it</blockquote><hr><ol start=\"2\"><li>x</li></ol>", false).doc;
        let markers: Vec<String> = d.blocks.iter().filter_map(|b| if let Block::Para { marker: Some(m), .. } = b { Some(m.clone()) } else { None }).collect();
        assert_eq!(markers, ["•", "•", "2."]);
        assert!(d.blocks.iter().any(|b| matches!(b, Block::Para { quote: 1, spans, .. } if spans[0].text == "said\nit")));
        assert!(d.blocks.iter().any(|b| matches!(b, Block::Rule)));
    }

    #[test]
    fn nbsp_layout_collapses() {
        let d = from_html("<div>&nbsp;</div><div>&nbsp;Hello&nbsp;&nbsp;there&nbsp;</div>", false).doc;
        assert_eq!(paras(&d), ["Hello there"]);
    }

    #[test]
    fn plain_text_keeps_lines_quotes_links_and_signature() {
        let d = from_text("Hi Ann,\nsee https://ex.org/x.\n\n> old line\n> > older\n\n-- \nBob\nwww.bob.example");
        assert_eq!(paras(&d), ["Hi Ann,\nsee https://ex.org/x.", "old line", "older", "--", "Bob\nwww.bob.example"]);
        assert_eq!(d.links, ["https://ex.org/x", "https://www.bob.example"]);
        assert!(d.blocks.iter().any(|b| matches!(b, Block::Para { quote: 2, .. })));
        let Block::Para { spans, .. } = d.blocks.last().unwrap() else { panic!() };
        assert!(spans[0].style.dim, "the signature is dimmed");
    }
}
