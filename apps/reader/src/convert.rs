//! A chapter's sanitized HTML ([`lite_reader_core::html::sanitize`]) as a
//! rich text document for [`lite_ui::richtext`], the way LiteAura's window
//! shows it in the browser: block elements become paragraphs with the
//! reader's defaults and the publisher's CSS (alignment, indents, margins),
//! inline elements styles, `<img>` pictures, `<br>` line breaks, lists
//! markers, links internal and external, note calls.
//!
//! Every character drawn knows its offset in the chapter's flat text (the
//! `textContent` LiteAura's locations count in, [`lite_reader_core::html::flat_text`]):
//! runs carry the offset of their first character, and whitespace collapsed
//! or text hidden starts a new run, so positions, highlights, bookmarks and
//! search hits saved by LiteAura or by the assistant land on the same words.

use std::collections::HashMap;

use lite_reader_core::book::percent_decode;
use lite_reader_core::html::{decode_entities, tokenize, Token};
use lite_ui::richtext::{Align, Block, Doc, Look, Para, Run, Style, NO_OFF};

use crate::css::{Ctx, Decl, El, Sheet};

/// Where a link goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    External(String),
    /// A place in the book; `note` for a note call (shown in a popover).
    Internal { chapter: usize, anchor: Option<String>, note: bool },
}

/// A converted chapter.
#[derive(Clone, Debug, Default)]
pub struct Chapter {
    pub doc: Doc,
    /// Element ids (`rd-…`) and the flat offset where each starts.
    pub anchors: HashMap<String, u32>,
    /// By the link index of the document's styles.
    pub links: Vec<Link>,
    /// Archive paths of the pictures, by the document's picture index.
    pub images: Vec<String>,
    /// Flat text length in characters.
    pub len: u32,
}

impl Chapter {
    /// The flat offset of element `id`, when the chapter has it.
    pub fn anchor(&self, id: &str) -> Option<u32> {
        self.anchors.get(id).copied()
    }
}

/// The reader's own defaults per element (LiteAura's `.reader-page` CSS and
/// the browser's), before the publisher's rules.
fn defaults(tag: &str) -> Decl {
    let mut d = Decl::default();
    match tag {
        "p" => d.bottom = Some(0.8),
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            d.top = Some(1.2);
            d.bottom = Some(0.6);
        }
        "blockquote" => {
            d.top = Some(0.8);
            d.bottom = Some(0.8);
            d.left = Some(1.2);
        }
        "ul" | "ol" | "dl" => {
            d.top = Some(0.4);
            d.bottom = Some(0.8);
        }
        "li" => d.bottom = Some(0.2),
        "dd" => d.left = Some(1.5),
        "figure" => {
            d.top = Some(1.0);
            d.bottom = Some(1.0);
        }
        "figcaption" | "caption" => {
            d.align = Some(Align::Center);
            d.bottom = Some(0.6);
        }
        "pre" | "table" => d.bottom = Some(0.8),
        "address" => d.italic = Some(true),
        _ => {}
    }
    d
}

const BLOCKS: &[&str] = &[
    "p", "div", "h1", "h2", "h3", "h4", "h5", "h6", "li", "blockquote", "pre", "figure", "figcaption", "section", "article", "aside", "header",
    "footer", "nav", "main", "table", "tr", "thead", "tbody", "tfoot", "caption", "dl", "dt", "dd", "ul", "ol", "address",
];

/// One open element.
struct Open {
    el: El,
    block: bool,
    style: Style,
    look: Look,
    hidden: bool,
    align: Option<Align>,
    indent: Option<f32>,
    /// Left and right margin of the blocks inside, in em.
    left: f32,
    right: f32,
    bottom: f32,
    pre: bool,
    /// A list: ordered, and the next number.
    list: Option<(bool, i64)>,
    /// The last child element (for `+` selectors and `:first-child`).
    last_child: Option<El>,
    children: usize,
}

struct Builder<'a> {
    sheet: Option<&'a Sheet>,
    image_size: &'a dyn Fn(&str) -> Option<(u32, u32)>,
    doc: Doc,
    out: Chapter,
    stack: Vec<Open>,
    /// The paragraph being filled and the run being filled.
    runs: Vec<Run>,
    run: Option<Run>,
    run_chars: u32,
    /// The paragraph's settings, taken from the block that started it.
    para: Para,
    /// The last character added was a space (or the paragraph is empty).
    space: bool,
    /// Space above, collected from blocks opened since the last paragraph.
    top: f32,
    /// The last paragraph pushed and whether anything came after it.
    last: Option<usize>,
    /// The flat offset reached.
    off: u32,
    marker: Option<String>,
}

impl Builder<'_> {
    fn style(&self) -> (Style, Look) {
        self.stack.last().map(|o| (o.style, o.look)).unwrap_or_default()
    }

    fn hidden(&self) -> bool {
        self.stack.last().is_some_and(|o| o.hidden)
    }

    fn pre(&self) -> bool {
        self.stack.last().is_some_and(|o| o.pre)
    }

    fn end_run(&mut self) {
        if let Some(r) = self.run.take() {
            if !r.text.is_empty() {
                self.runs.push(r);
            }
        }
        self.run_chars = 0;
    }

    /// One character of the source (or `off == NO_OFF`: added here).
    fn push_char(&mut self, c: char, off: u32) {
        let (style, look) = self.style();
        let joins = self.run.as_ref().is_some_and(|r| {
            r.style == style
                && r.look == look
                && match (r.off, off) {
                    (NO_OFF, NO_OFF) => true,
                    (NO_OFF, _) | (_, NO_OFF) => false,
                    (a, b) => a + self.run_chars == b,
                }
        });
        if !joins {
            self.end_run();
            self.run = Some(Run { text: String::new(), style, look, off });
        }
        if let Some(r) = self.run.as_mut() {
            r.text.push(c);
            self.run_chars += 1;
        }
        self.space = c == ' ' || c == '\n';
    }

    fn text(&mut self, t: &str) {
        let start = self.off;
        let n = t.chars().count() as u32;
        self.off += n;
        if self.hidden() {
            return;
        }
        let pre = self.pre();
        for (i, c) in t.chars().enumerate() {
            let off = start + i as u32;
            if pre {
                if c != '\r' {
                    self.push_char(if c == '\t' { ' ' } else { c }, off);
                }
                continue;
            }
            match c {
                ' ' | '\n' | '\t' | '\r' | '\x0c' => {
                    if !self.space {
                        self.push_char(' ', off);
                    } else {
                        self.end_run();
                    }
                }
                // Soft hyphens are not drawn (no hyphenation here).
                '\u{ad}' | '\u{200b}' => self.end_run(),
                _ => self.push_char(c, off),
            }
        }
    }

    /// Ends the paragraph being filled (if it holds anything).
    fn flush(&mut self) {
        self.end_run();
        if self.runs.iter().all(|r| r.text.trim().is_empty()) {
            self.runs.clear();
            self.space = true;
            return;
        }
        let mut p = std::mem::take(&mut self.para);
        p.runs = std::mem::take(&mut self.runs);
        p.top = p.top.max(self.top);
        p.marker = self.marker.take();
        self.top = 0.0;
        self.doc.push(Block::Text(p));
        self.last = Some(self.doc.blocks.len() - 1);
        self.space = true;
        self.start_para();
    }

    /// Settings for the next paragraph, from the innermost block.
    fn start_para(&mut self) {
        let Some(o) = self.stack.iter().rev().find(|o| o.block) else {
            self.para = Para::default();
            return;
        };
        self.para = Para {
            align: o.align.unwrap_or(Align::Start),
            indent: o.indent.unwrap_or(0.0),
            left: o.left,
            right: o.right,
            ..Para::default()
        };
        if o.el.tag == "li" {
            // List items take the room for their marker.
            self.para.left = (self.para.left - 1.4).max(0.0);
        }
    }

    fn image(&mut self, src: &str, alt: &str) {
        let Some(path) = archive_path(src) else { return };
        self.flush();
        let (w, h) = (self.image_size)(&path).unwrap_or((0, 0));
        let index = self.doc.image(&path);
        if index as usize >= self.out.images.len() {
            self.out.images.push(path);
        }
        self.doc.push(Block::Image { index, w, h, alt: alt.to_string(), quote: 0 });
        self.last = None;
        self.top = 0.0;
    }

    fn open(&mut self, name: &str, attrs: &[(String, String)], self_closing: bool) {
        let id = attr(attrs, "id").map(str::to_string);
        if let Some(i) = &id {
            self.out.anchors.entry(i.clone()).or_insert(self.off);
        }
        let classes: Vec<String> = attr(attrs, "class").map(|c| c.split_whitespace().map(str::to_string).collect()).unwrap_or_default();
        let parent = self.stack.last();
        let el = El { tag: name.to_string(), classes, id, first_child: parent.is_none_or(|p| p.children == 0) };
        let prev = parent.and_then(|p| p.last_child.clone());
        // Publisher rules over the reader's defaults.
        let mut d = defaults(name);
        if let Some(sheet) = self.sheet.filter(|s| !s.is_empty()) {
            let ancestors: Vec<El> = self.stack.iter().map(|o| o.el.clone()).collect();
            let mut prevs: Vec<Option<El>> = vec![prev];
            prevs.extend(self.stack.iter().rev().map(|_| None));
            d.merge(&sheet.style(&el, &Ctx { ancestors: &ancestors, prev: &prevs }));
        }
        if let Some(p) = self.stack.last_mut() {
            p.children += 1;
            p.last_child = Some(el.clone());
        }
        if name == "img" {
            if !self.hidden() && d.hidden != Some(true) {
                self.image(attr(attrs, "src").unwrap_or(""), attr(attrs, "alt").unwrap_or(""));
            }
            return;
        }
        if name == "br" {
            if !self.hidden() {
                self.end_run();
                self.push_char('\n', NO_OFF);
                self.end_run();
            }
            return;
        }
        if name == "hr" {
            if !self.hidden() {
                self.flush();
                self.doc.push(Block::Rule);
                self.last = None;
            }
            return;
        }
        let (mut style, mut look) = self.style();
        let inherited = self.stack.last();
        let block = d.block.unwrap_or(BLOCKS.contains(&name) || (name == "math" && attr(attrs, "display") == Some("block")));
        match name {
            "b" | "strong" | "th" | "dt" => style.bold = true,
            "i" | "em" | "cite" | "var" | "dfn" => style.italic = true,
            "code" | "kbd" | "samp" | "pre" => style.mono = true,
            "s" | "del" => style.strike = true,
            "u" | "ins" => look.underline = true,
            "sup" => look.sup = true,
            "sub" => look.sub = true,
            "small" => look.small = true,
            "figcaption" | "caption" => style.dim = true,
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => style.heading = name.as_bytes()[1] - b'0',
            "a" => {
                if let Some(link) = link_of(attrs) {
                    let key = match &link {
                        Link::External(u) => format!("x:{u}"),
                        Link::Internal { chapter, anchor, note } => format!("i:{chapter}#{}#{note}", anchor.as_deref().unwrap_or("")),
                    };
                    let i = self.doc.link(&key);
                    if i as usize >= self.out.links.len() {
                        self.out.links.push(link);
                    }
                    style.link = Some(i);
                }
            }
            _ => {}
        }
        if let Some(b) = d.bold {
            style.bold = b;
        }
        if let Some(i) = d.italic {
            style.italic = i;
        }
        if let Some(u) = d.underline {
            look.underline = u;
        }
        if let Some(s) = d.strike {
            style.strike = s;
        }
        match d.valign {
            Some(1) => look.sup = true,
            Some(-1) => look.sub = true,
            Some(_) => (look.sup, look.sub) = (false, false),
            None => {}
        }
        let hidden = inherited.is_some_and(|o| o.hidden) || d.hidden == Some(true) || matches!(name, "annotation" | "rp");
        let (pl, pr) = inherited.map(|o| (o.left, o.right)).unwrap_or((0.0, 0.0));
        let mut left = pl + d.left.unwrap_or(0.0).clamp(0.0, 8.0);
        let right = pr + d.right.unwrap_or(0.0).clamp(0.0, 8.0);
        let list = match name {
            "ol" => Some((true, attr(attrs, "start").and_then(|s| s.parse().ok()).unwrap_or(1))),
            "ul" => Some((false, 0)),
            _ => None,
        };
        if list.is_some() {
            left += 1.4;
        }
        let pre = inherited.is_some_and(|o| o.pre) || name == "pre";
        let align = d.align.or(inherited.and_then(|o| o.align));
        let indent = if block { d.indent.or(inherited.and_then(|o| o.indent)) } else { inherited.and_then(|o| o.indent) };
        let cell = matches!(name, "td" | "th") && inherited.is_some_and(|o| o.children > 1);
        let open = Open {
            el,
            block,
            style,
            look,
            hidden,
            align,
            indent,
            left,
            right,
            bottom: d.bottom.unwrap_or(0.0).clamp(0.0, 6.0),
            pre,
            list,
            last_child: None,
            children: 0,
        };
        if block && !hidden {
            self.flush();
            self.top = self.top.max(d.top.unwrap_or(0.0).clamp(0.0, 6.0));
        }
        let is_li = name == "li";
        self.stack.push(open);
        if block && !hidden {
            self.start_para();
            if is_li {
                self.marker = Some(self.next_marker());
            }
        }
        if cell && !hidden {
            let (st, lk) = self.style();
            self.end_run();
            self.runs.push(Run { text: "  |  ".into(), style: Style { dim: true, ..st }, look: lk, off: NO_OFF });
            self.space = true;
        }
        if name == "q" && !hidden {
            self.push_char('\u{201c}', NO_OFF);
            self.space = false;
        }
        if self_closing {
            self.close(name);
        }
    }

    fn next_marker(&mut self) -> String {
        let list = self.stack.iter_mut().rev().skip(1).find_map(|o| o.list.as_mut());
        match list {
            Some((true, n)) => {
                let m = format!("{n}.");
                *n += 1;
                m
            }
            _ => "\u{2022}".to_string(),
        }
    }

    fn close(&mut self, name: &str) {
        let Some(pos) = self.stack.iter().rposition(|o| o.el.tag == name) else { return };
        while self.stack.len() > pos {
            let o = self.stack.pop().expect("open element");
            if o.el.tag == "q" && !o.hidden {
                self.stack.push(o);
                self.push_char('\u{201d}', NO_OFF);
                let o = self.stack.pop().expect("open element");
                self.after_close(o);
            } else {
                self.after_close(o);
            }
        }
    }

    fn after_close(&mut self, o: Open) {
        if !o.block || o.hidden {
            if o.block {
                self.start_para();
            }
            return;
        }
        self.flush();
        // The block's space below goes under its last paragraph.
        if let Some(i) = self.last {
            if let Some(Block::Text(p)) = self.doc.blocks.get_mut(i) {
                p.bottom = p.bottom.max(o.bottom);
            }
        }
        self.start_para();
    }
}

fn attr<'a>(attrs: &'a [(String, String)], k: &str) -> Option<&'a str> {
    attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
}

/// The archive path a sanitized `<img src>` names (`/api/reader/books/<id>/res?p=<path>`).
pub fn archive_path(src: &str) -> Option<String> {
    let src = decode_entities(src);
    let p = src.split_once("res?p=")?.1;
    let p = p.split('&').next().unwrap_or(p);
    let p = percent_decode(p);
    (!p.is_empty()).then_some(p)
}

fn link_of(attrs: &[(String, String)]) -> Option<Link> {
    if attr(attrs, "data-external").is_some() {
        let href = decode_entities(attr(attrs, "href")?).into_owned();
        return Some(Link::External(href));
    }
    let chapter = attr(attrs, "data-chapter")?.parse().ok()?;
    let anchor = attr(attrs, "data-anchor").map(|a| decode_entities(a).into_owned());
    let note = attr(attrs, "data-epub-type").is_some_and(|t| t.contains("noteref"));
    Some(Link::Internal { chapter, anchor, note })
}

/// Converts a chapter. `sheet`: the publisher's rules (None: the reader's
/// defaults only); `image_size`: a picture's natural size by archive path.
pub fn convert(html: &str, sheet: Option<&Sheet>, image_size: &dyn Fn(&str) -> Option<(u32, u32)>) -> Chapter {
    let mut b = Builder {
        sheet,
        image_size,
        doc: Doc::default(),
        out: Chapter::default(),
        stack: Vec::new(),
        runs: Vec::new(),
        run: None,
        run_chars: 0,
        para: Para::default(),
        space: true,
        top: 0.0,
        last: None,
        off: 0,
        marker: None,
    };
    // The page itself: the first level's elements are its children.
    b.stack.push(Open {
        el: El { tag: "body".into(), ..El::default() },
        block: true,
        style: Style::default(),
        look: Look::default(),
        hidden: false,
        align: None,
        indent: None,
        left: 0.0,
        right: 0.0,
        bottom: 0.0,
        pre: false,
        list: None,
        last_child: None,
        children: 0,
    });
    for t in tokenize(html) {
        match t {
            Token::Text(s) => b.text(&decode_entities(s)),
            Token::CData(s) => b.text(s),
            Token::Start { name, attrs, self_closing } => b.open(&name, &attrs, self_closing),
            Token::End(name) => b.close(&name),
        }
    }
    b.close_all();
    b.flush();
    let mut out = b.out;
    out.len = b.off;
    out.doc = b.doc;
    out
}

impl Builder<'_> {
    fn close_all(&mut self) {
        while let Some(o) = self.stack.pop() {
            self.after_close(o);
        }
    }
}

/// The text of a note (the element `id` and the block around it), for the
/// popover a note call opens: at most 1500 characters.
pub fn note_text(html: &str, id: &str) -> Option<String> {
    let tokens = tokenize(html);
    let start = tokens.iter().position(|t| matches!(t, Token::Start { attrs, .. } if attr(attrs, "id") == Some(id)))?;
    // The holder: the nearest aside, li, p or div at or around the target.
    let mut holder = start;
    let mut depth = 0i32;
    for k in (0..=start).rev() {
        match &tokens[k] {
            Token::End(_) => depth += 1,
            Token::Start { name, self_closing, .. } if !self_closing => {
                if depth == 0 && matches!(name.as_str(), "aside" | "li" | "p" | "div" | "section" | "dd") {
                    holder = k;
                    break;
                }
                depth -= 1;
            }
            _ => {}
        }
    }
    let Token::Start { name, .. } = &tokens[holder] else { return None };
    let name = name.clone();
    let mut out = String::new();
    let mut depth = 0;
    for t in &tokens[holder..] {
        match t {
            Token::Start { name: n, self_closing, .. } if *n == name && !self_closing => depth += 1,
            Token::End(n) if *n == name => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            Token::Text(s) => out.push_str(&decode_entities(s)),
            _ => {}
        }
    }
    let text = lite_reader_core::html::collapse(&out);
    let text: String = text.chars().take(1500).collect();
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_reader_core::html::flat_text;

    fn runs(c: &Chapter) -> Vec<(String, u32)> {
        let mut v = Vec::new();
        for b in &c.doc.blocks {
            if let Block::Text(p) = b {
                for r in &p.runs {
                    v.push((r.text.clone(), r.off));
                }
            }
        }
        v
    }

    fn paras(c: &Chapter) -> Vec<&Para> {
        c.doc.blocks.iter().filter_map(|b| if let Block::Text(p) = b { Some(p) } else { None }).collect()
    }

    /// Every run's characters are the flat text's at its offset.
    fn check_offsets(html: &str, c: &Chapter) {
        let flat: Vec<char> = flat_text(html).chars().collect();
        assert_eq!(c.len as usize, flat.len());
        for (text, off) in runs(c) {
            if off == NO_OFF {
                continue;
            }
            for (i, ch) in text.chars().enumerate() {
                let src = flat[off as usize + i];
                let same = src == ch || (ch == ' ' && src.is_whitespace());
                assert!(same, "{text:?} at {off}: {ch:?} vs {src:?}");
            }
        }
    }

    #[test]
    fn paragraphs_styles_and_offsets() {
        let html = "<h1 id=\"rd-c1\">Chapter  One</h1>\n<p>It was a <em>dark</em> and\n   stormy&nbsp;night.</p><p class=\"bk-x\">Second <b>bold</b><br/>line</p>";
        let c = convert(html, None, &|_| None);
        check_offsets(html, &c);
        let p = paras(&c);
        assert_eq!(p.len(), 3);
        assert_eq!(p[0].runs[0].style.heading, 1);
        let text: String = p[1].runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(text, "It was a dark and stormy\u{a0}night.");
        assert!(p[1].runs.iter().any(|r| r.style.italic && r.text == "dark"));
        assert!(p[2].runs.iter().any(|r| r.text == "\n" && r.off == NO_OFF));
        assert_eq!(c.anchor("rd-c1"), Some(0));
        assert!(p[1].bottom > 0.0);
    }

    #[test]
    fn publisher_css_sets_alignment_and_indents() {
        let html = "<h2>T</h2><p>first</p><p>second</p><p class=\"bk-c\">centred</p><div class=\"bk-hide\"><p>gone</p></div><p>after</p>";
        let sheet = Sheet::parse(".reader-pub p { text-indent: 1.5em; margin: 0; text-align: justify }\n.reader-pub h2 + p { text-indent: 0 }\n.reader-pub p.bk-c { text-align: center }\n.reader-pub .bk-hide { display: none }");
        let c = convert(html, Some(&sheet), &|_| None);
        check_offsets(html, &c);
        let p = paras(&c);
        let texts: Vec<String> = p.iter().map(|p| p.runs.iter().map(|r| r.text.as_str()).collect()).collect();
        assert_eq!(texts, ["T", "first", "second", "centred", "after"]);
        assert_eq!(p[1].indent, 0.0);
        assert_eq!(p[2].indent, 1.5);
        assert_eq!(p[2].align, Align::Justify);
        assert_eq!(p[3].align, Align::Center);
        // The hidden paragraph still counts in the offsets.
        let after = p[4].runs[0].off;
        assert_eq!(flat_text(html).chars().skip(after as usize).take(5).collect::<String>(), "after");
    }

    #[test]
    fn lists_links_notes_and_pictures() {
        let html = "<ol start=\"3\"><li>one</li><li>two <a href=\"https://x.org\" data-external=\"1\">web</a></li></ol><ul><li>dot</li></ul><p>See<a href=\"#\" data-chapter=\"2\" data-anchor=\"rd-n1\" data-epub-type=\"noteref\"><sup>1</sup></a>.</p><p><img src=\"/api/reader/books/B/res?p=OEBPS/img/a%20b.png\" alt=\"pic\"></p>";
        let c = convert(html, None, &|p| (p == "OEBPS/img/a b.png").then_some((640, 480)));
        check_offsets(html, &c);
        let markers: Vec<String> = paras(&c).iter().filter_map(|p| p.marker.clone()).collect();
        assert_eq!(markers, ["3.", "4.", "\u{2022}"]);
        assert_eq!(c.links[0], Link::External("https://x.org".into()));
        assert_eq!(c.links[1], Link::Internal { chapter: 2, anchor: Some("rd-n1".into()), note: true });
        assert_eq!(c.images, ["OEBPS/img/a b.png"]);
        assert!(c.doc.blocks.iter().any(|b| matches!(b, Block::Image { w: 640, h: 480, .. })));
        let sup = paras(&c).iter().flat_map(|p| p.runs.iter()).find(|r| r.text == "1").unwrap().clone();
        assert!(sup.look.sup && sup.style.link == Some(1));
    }

    #[test]
    fn preformatted_text_keeps_its_lines() {
        let html = "<pre>a  b\n  c</pre><table><tr><td>x</td><td>y</td></tr></table>";
        let c = convert(html, None, &|_| None);
        check_offsets(html, &c);
        let p = paras(&c);
        let t: String = p[0].runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(t, "a  b\n  c");
        let row: String = p[1].runs.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(row, "x  |  y");
    }

    #[test]
    fn notes_are_found_by_id() {
        let html = "<p>text</p><aside id=\"rd-n1\" data-epub-type=\"footnote\"><p>The <i>note</i> itself.</p></aside>";
        assert_eq!(note_text(html, "rd-n1").as_deref(), Some("The note itself."));
        let html = "<ol><li><p id=\"rd-n2\">Second note.</p></li></ol>";
        assert_eq!(note_text(html, "rd-n2").as_deref(), Some("Second note."));
        assert_eq!(note_text(html, "rd-zz"), None);
    }

    #[test]
    fn image_paths_from_sanitized_sources() {
        assert_eq!(archive_path("/api/reader/books/X/res?p=OEBPS%2Fi.png").as_deref(), Some("OEBPS/i.png"));
        assert_eq!(archive_path("https://x"), None);
    }
}
