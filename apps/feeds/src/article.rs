//! An article's HTML as lite-ui rich text.
//!
//! The feed's HTML first goes through the core's allow-list sanitizer (the
//! same one LiteAura's window gets its HTML from: no scripts, styles, forms or
//! event handlers, links and pictures made absolute), then its tokens become
//! `lite_ui::richtext` blocks: headings, paragraphs, line breaks, bold,
//! italic, struck and monospace text, links, bullet and numbered lists (nested),
//! quotes, preformatted code, rules, tables as one line per row, figure
//! captions and pictures (with their size when the HTML gives it; tracking
//! pixels are left out). Audio and video become a link to the file.

use lite_feeds_core::html::{self, Token};
use lite_ui::richtext::{Block, Doc, Span, Style};

/// Builds blocks from a token stream.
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
    /// Open lists: the next number of an ordered one.
    lists: Vec<Option<u64>>,
    /// The marker of the list item whose first paragraph comes next.
    marker: Option<String>,
    /// Inside `<pre>`: its text so far.
    pre: Option<String>,
    /// Cells of the table row being read.
    cells: u32,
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
        // Collapse white space as a browser does.
        let mut s = String::with_capacity(t.len());
        let mut space = self.spans.last().map(|l| l.text.ends_with([' ', '\n'])).unwrap_or(true);
        for c in t.chars() {
            if c.is_whitespace() {
                if !space {
                    s.push(' ');
                    space = true;
                }
            } else {
                s.push(c);
                space = false;
            }
        }
        if s.is_empty() {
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

    /// Ends the paragraph being built.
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
        let indent = self.lists.len().saturating_sub(1) as u8;
        let marker = self.marker.take();
        let indent = if marker.is_some() || !self.lists.is_empty() { indent } else { 0 };
        let spans = std::mem::take(&mut self.spans);
        self.doc.push(Block::Para { spans, indent, quote: self.quote, marker });
    }

    fn start(&mut self, name: &str, attrs: &[(String, String)]) {
        match name {
            "p" | "div" | "section" | "article" | "header" | "footer" | "figure" | "main" | "aside" | "dl" | "dt" | "dd" | "details" | "summary" | "center" => self.flush(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.heading = name[1..].parse().unwrap_or(2);
            }
            "br" => self.line_break(),
            "b" | "strong" | "th" => {
                if name == "th" {
                    self.cell();
                }
                self.bold += 1;
            }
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
            "tr" => {
                self.flush();
                self.cells = 0;
            }
            "td" => self.cell(),
            "img" => self.image(attrs),
            "audio" | "video" => {
                if let Some(src) = html::attr(attrs, "src") {
                    self.flush();
                    let l = self.doc.link(src);
                    self.spans.push(Span::new(format!("▶ {}", short_url(src)), Style { link: Some(l), ..Style::default() }));
                    self.flush();
                }
            }
            _ => {}
        }
    }

    fn end(&mut self, name: &str) {
        match name {
            "p" | "div" | "section" | "article" | "header" | "footer" | "main" | "aside" | "dl" | "dt" | "dd" | "details" | "summary" | "center" | "li" | "tr" => self.flush(),
            "figure" => self.flush(),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.heading = 0;
            }
            "b" | "strong" | "th" => self.bold = self.bold.saturating_sub(1),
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
            "table" => self.flush(),
            _ => {}
        }
    }

    /// A table cell: cells of a row are joined with a middle dot.
    fn cell(&mut self) {
        if self.cells > 0 {
            let style = Style { dim: true, ..Style::default() };
            self.spans.push(Span::new(" · ", style));
        }
        self.cells += 1;
    }

    fn image(&mut self, attrs: &[(String, String)]) {
        let Some(src) = html::attr(attrs, "src").filter(|s| s.starts_with("http")) else { return };
        let dim = |k: &str| html::attr(attrs, k).and_then(|v| v.parse::<u32>().ok()).unwrap_or(0);
        let (w, h) = (dim("width"), dim("height"));
        // Tracking pixels and spacers.
        if (w > 0 && w <= 2) || (h > 0 && h <= 2) {
            return;
        }
        let (w, h) = if w > 0 && h > 0 { (w, h) } else { (0, 0) };
        let alt = html::attr(attrs, "alt").unwrap_or("").to_string();
        // A picture inside a link (a thumbnail that opens the large one) keeps the text flowing around it.
        self.flush();
        let index = self.doc.image(src);
        self.doc.push(Block::Image { index, w, h, alt, quote: self.quote });
    }
}

/// `host/path…` of a URL, for a media link's label.
fn short_url(u: &str) -> String {
    let s = u.split("://").nth(1).unwrap_or(u);
    if s.chars().count() > 60 {
        let cut: String = s.chars().take(57).collect();
        format!("{cut}…")
    } else {
        s.to_string()
    }
}

/// The article body as rich text. `base` resolves relative links and pictures
/// (the article's address, else the site's).
pub fn to_doc(body_html: &str, base: &str) -> Doc {
    let clean = html::sanitize(body_html, &html::SanitizeOptions { base: Some(base).filter(|b| !b.is_empty()), image_proxy: None });
    let mut b = Builder::default();
    for tok in html::tokenize(&clean) {
        match tok {
            Token::Start { name, attrs, self_closing } => {
                b.start(&name, &attrs);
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
    b.doc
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
    fn paragraphs_and_inline_styles() {
        let d = to_doc("<p>Hello <b>bold</b> and <em>soft</em>\n   words.</p><p>Second<br>line</p>", "https://ex.org/a");
        assert_eq!(paras(&d), ["Hello bold and soft words.", "Second\nline"]);
        let Block::Para { spans, .. } = &d.blocks[0] else { panic!() };
        assert!(spans.iter().any(|s| s.text == "bold" && s.style.bold));
        assert!(spans.iter().any(|s| s.text == "soft" && s.style.italic));
    }

    #[test]
    fn scripts_and_handlers_never_show() {
        let d = to_doc(r#"<p onclick="evil()">Safe</p><script>alert(1)</script><style>p{}</style><iframe src="https://v.ex/embed/1"></iframe>"#, "");
        let all = paras(&d).join("|");
        assert!(!all.contains("alert") && !all.contains("p{}"), "{all}");
        assert!(all.contains("Safe"));
        // The embedded player becomes a link.
        assert!(d.links.iter().any(|l| l == "https://v.ex/embed/1"));
    }

    #[test]
    fn links_resolve_against_the_article() {
        let d = to_doc(r##"<p>See <a href="/more">more</a>, <a href="#top">top</a> and <a href="javascript:x()">bad</a>.</p>"##, "https://ex.org/news/a");
        assert_eq!(d.links, ["https://ex.org/more"]);
        let Block::Para { spans, .. } = &d.blocks[0] else { panic!() };
        assert!(spans.iter().any(|s| s.text == "more" && s.style.link == Some(0)));
        assert!(spans.iter().all(|s| s.text != "bad" || s.style.link.is_none()));
    }

    #[test]
    fn headings_lists_quotes_and_code() {
        let d = to_doc(
            "<h1>Big</h1><ul><li>one</li><li>two<ol start=\"3\"><li>three</li></ol></li></ul><blockquote><p>said</p></blockquote><pre>a\n  b</pre><hr>",
            "",
        );
        let Block::Para { spans, .. } = &d.blocks[0] else { panic!() };
        assert_eq!(spans[0].style.heading, 2, "h1 sits under the article's title");
        let markers: Vec<String> = d.blocks.iter().filter_map(|b| if let Block::Para { marker: Some(m), .. } = b { Some(m.clone()) } else { None }).collect();
        assert_eq!(markers, ["•", "•", "3."]);
        assert!(d.blocks.iter().any(|b| matches!(b, Block::Para { quote: 1, .. })));
        assert!(d.blocks.iter().any(|b| matches!(b, Block::Code { text, .. } if text == "a\n  b")));
        assert!(d.blocks.iter().any(|b| matches!(b, Block::Rule)));
    }

    #[test]
    fn pictures_keep_their_size_and_pixels_go() {
        let d = to_doc(
            r#"<p>Before<img src="/pic.jpg" width="800" height="600" alt="A pic">after</p><img src="https://t.ex/p.gif" width="1" height="1"><img data-src="https://ex.org/lazy.png" src="data:x">"#,
            "https://ex.org/a",
        );
        assert_eq!(d.images, ["https://ex.org/pic.jpg", "https://ex.org/lazy.png"]);
        assert!(d.blocks.iter().any(|b| matches!(b, Block::Image { index: 0, w: 800, h: 600, .. })));
        assert!(d.blocks.iter().any(|b| matches!(b, Block::Image { index: 1, w: 0, h: 0, .. })));
        assert_eq!(paras(&d), ["Before", "after"]);
    }

    #[test]
    fn tables_become_rows() {
        let d = to_doc("<table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2</td></tr></table>", "");
        assert_eq!(paras(&d), ["A · B", "1 · 2"]);
    }

    #[test]
    fn empty_and_broken_html() {
        assert!(to_doc("", "").is_empty());
        assert!(to_doc("<p>   </p><div></div>", "").is_empty());
        let d = to_doc("<p>open <b>never closed <i>deep", "");
        assert_eq!(paras(&d), ["open never closed deep"]);
    }
}
