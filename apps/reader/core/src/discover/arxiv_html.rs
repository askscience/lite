//! An arXiv paper's HTML version (LaTeXML output) made into book chapters.
//!
//! [`prepare`] takes the page and keeps the `<article class="ltx_document">`:
//! the front matter (title, authors, abstract) becomes the first chapter and
//! every top-level section (sections, references, appendices) one more, with
//! its subsections in the table of contents. Scripts, styles, navigation,
//! buttons and inline SVG drawings are dropped; MathML stays (the reader's
//! sanitizer keeps it); footnotes become EPUB footnotes and citations EPUB
//! note references, so both open in the Reader's popover; links to an id in
//! another section point at that chapter's file. Figures are listed with
//! their absolute addresses for the caller to fetch (arxiv.org only) and are
//! referenced as `images/<name>` in the package.
//!
//! The result is still sanitized when read, like any EPUB chapter.

use std::collections::HashMap;

use crate::epub_write::{chapter_file, PackageChapter, PackageToc};
use crate::html::{collapse, decode_entities, escape_attr, escape_text, tokenize, Token, MATH_KEEP};

/// Most figures fetched for one paper.
pub const MAX_FIGURES: usize = 80;

/// A figure to fetch: its package name and address.
#[derive(Debug, Clone, PartialEq)]
pub struct Figure {
    pub name: String,
    pub url: url::Url,
}

#[derive(Debug, Default)]
pub struct Prepared {
    pub title: String,
    pub chapters: Vec<PackageChapter>,
    pub toc: Vec<PackageToc>,
    pub figures: Vec<Figure>,
}

/// Elements dropped together with their content.
const DROP: &[&str] = &[
    "script", "style", "nav", "button", "form", "input", "select", "textarea", "iframe", "object",
    "embed", "svg", "canvas", "video", "audio", "noscript", "template", "annotation-xml", "head",
    "link", "meta",
];
const VOID: &[&str] = &["br", "img", "hr", "col", "wbr", "area", "source"];

fn attr<'a>(attrs: &'a [(String, String)], name: &str) -> Option<&'a str> {
    attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn has_class(attrs: &[(String, String)], class: &str) -> bool {
    attr(attrs, "class").is_some_and(|c| c.split_whitespace().any(|x| x == class))
}

/// Index of the token closing the element opened at `start` (same name).
fn end_of(tokens: &[Token<'_>], start: usize) -> usize {
    let Token::Start { name, self_closing, .. } = &tokens[start] else { return start };
    if *self_closing || VOID.contains(&name.as_str()) {
        return start;
    }
    let mut depth = 0usize;
    for (j, t) in tokens.iter().enumerate().skip(start) {
        match t {
            Token::Start { name: n, self_closing, .. } if n == name && !self_closing => depth += 1,
            Token::End(n) if n == name => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return j;
                }
            }
            _ => {}
        }
    }
    tokens.len().saturating_sub(1)
}

/// The visible text of a token range (formulas as their TeX, notes left out).
fn text_of(tokens: &[Token<'_>]) -> String {
    let mut out = String::new();
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            Token::Text(t) => out.push_str(&decode_entities(t)),
            Token::Start { name, attrs, .. } if name == "math" => {
                if let Some(a) = attr(attrs, "alttext") {
                    out.push_str(&format!(" ${a}$ "));
                }
                i = end_of(tokens, i);
            }
            Token::Start { name, attrs, .. } if DROP.contains(&name.as_str()) || has_class(attrs, "ltx_note") => {
                i = end_of(tokens, i);
            }
            _ => {}
        }
        i += 1;
    }
    collapse(&out)
}

struct Ctx<'a> {
    base: &'a url::Url,
    ids: HashMap<String, usize>,
    figures: Vec<Figure>,
    by_url: HashMap<String, String>,
}

impl Ctx<'_> {
    fn figure(&mut self, src: &str) -> Option<String> {
        let u = self.base.join(src.trim()).ok()?;
        if u.scheme() != "https" || u.host_str() != Some("arxiv.org") {
            return None;
        }
        if let Some(n) = self.by_url.get(u.as_str()) {
            return Some(n.clone());
        }
        if self.figures.len() >= MAX_FIGURES {
            return None;
        }
        let last = u.path_segments().and_then(|mut s| s.next_back()).unwrap_or("").to_ascii_lowercase();
        let ext = last.rsplit_once('.').map(|(_, e)| e).filter(|e| matches!(*e, "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg")).unwrap_or("png");
        let name = format!("f{:03}.{ext}", self.figures.len() + 1);
        self.figures.push(Figure { name: name.clone(), url: u.clone() });
        self.by_url.insert(u.to_string(), name.clone());
        Some(name)
    }
}

/// Serialize tokens as XHTML, cleaned. Footnotes found are appended to `notes`.
fn serialize(tokens: &[Token<'_>], chapter: usize, ctx: &mut Ctx<'_>, notes: &mut Vec<String>, out: &mut String) {
    let mut stack: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            Token::Text(t) => out.push_str(&escape_text(&decode_entities(t))),
            Token::CData(t) => out.push_str(&escape_text(t)),
            Token::Start { name, attrs, self_closing } => {
                if DROP.contains(&name.as_str()) {
                    i = end_of(tokens, i) + 1;
                    continue;
                }
                if name == "span" && has_class(attrs, "ltx_role_footnote") {
                    // `<span class="ltx_note ltx_role_footnote"><sup class="ltx_note_mark">1</sup>
                    //  <span class="ltx_note_outer"><span class="ltx_note_content">…`
                    let end = end_of(tokens, i);
                    let inner = &tokens[i..=end];
                    let content = inner.iter().position(|t| matches!(t, Token::Start { attrs, .. } if has_class(attrs, "ltx_note_content")));
                    if let Some(c) = content {
                        let c_end = end_of(inner, c);
                        let mut body = String::new();
                        // Leave out the repeated mark and tag at the start of the note.
                        let parts: Vec<Token<'_>> = {
                            let mut v = Vec::new();
                            let mut k = c + 1;
                            while k < c_end {
                                if let Token::Start { attrs, .. } = &inner[k] {
                                    if has_class(attrs, "ltx_note_mark") || has_class(attrs, "ltx_tag_note") {
                                        k = end_of(inner, k) + 1;
                                        continue;
                                    }
                                }
                                v.push(inner[k].clone());
                                k += 1;
                            }
                            v
                        };
                        serialize(&parts, chapter, ctx, &mut Vec::new(), &mut body);
                        notes.push(body);
                        let n = notes.len();
                        out.push_str(&format!("<a epub:type=\"noteref\" href=\"#fn-{chapter}-{n}\" id=\"fnref-{chapter}-{n}\"><sup>{n}</sup></a>"));
                    }
                    i = end + 1;
                    continue;
                }
                let lname = name.as_str();
                if lname == "img" {
                    if let Some(n) = attr(attrs, "src").and_then(|s| ctx.figure(s)) {
                        out.push_str(&format!("<img src=\"images/{}\" alt=\"{}\"", n, escape_attr(attr(attrs, "alt").unwrap_or(""))));
                        if let Some(id) = attr(attrs, "id") {
                            out.push_str(&format!(" id=\"{}\"", escape_attr(id)));
                        }
                        if let Some(c) = attr(attrs, "class") {
                            out.push_str(&format!(" class=\"{}\"", escape_attr(c)));
                        }
                        out.push_str("/>");
                    }
                    i += 1;
                    continue;
                }
                let is_math = MATH_KEEP.contains(&lname);
                out.push('<');
                out.push_str(lname);
                for (k, v) in attrs {
                    let k = k.as_str();
                    let keep = match k {
                        "id" | "class" | "title" | "lang" | "dir" | "colspan" | "rowspan" => true,
                        "href" if lname == "a" => false,
                        _ => is_math && !k.starts_with("on") && k != "style" && !k.contains("href") && !k.contains(':') && k != "intent",
                    };
                    if keep {
                        out.push_str(&format!(" {k}=\"{}\"", escape_attr(v)));
                    }
                }
                if lname == "a" {
                    let href = attr(attrs, "href").unwrap_or("").trim();
                    if let Some(frag) = href.strip_prefix('#') {
                        let target = ctx.ids.get(frag).copied().unwrap_or(chapter);
                        let h = if target == chapter { format!("#{frag}") } else { format!("{}#{frag}", chapter_file(target)) };
                        out.push_str(&format!(" href=\"{}\"", escape_attr(&h)));
                        // Citations open the reference in the popover.
                        if frag.starts_with("bib.") {
                            out.push_str(" epub:type=\"noteref\"");
                        }
                    } else if href.starts_with("https://") || href.starts_with("http://") {
                        out.push_str(&format!(" href=\"{}\"", escape_attr(href)));
                    }
                }
                if *self_closing || VOID.contains(&lname) {
                    out.push_str("/>");
                } else {
                    out.push('>');
                    stack.push(lname.to_string());
                }
            }
            Token::End(name) => {
                if let Some(pos) = stack.iter().rposition(|n| n == name) {
                    while stack.len() > pos {
                        let n = stack.pop().unwrap_or_default();
                        out.push_str(&format!("</{n}>"));
                    }
                }
            }
        }
        i += 1;
    }
    while let Some(n) = stack.pop() {
        out.push_str(&format!("</{n}>"));
    }
}

/// The paper's chapters from its HTML page (`base`: the page's address).
pub fn prepare(page: &str, base: &url::Url) -> Result<Prepared, String> {
    let all = tokenize(page);
    let start = all
        .iter()
        .position(|t| matches!(t, Token::Start { name, attrs, .. } if name == "article" && has_class(attrs, "ltx_document")))
        .ok_or("this page is not an arXiv HTML paper")?;
    let end = end_of(&all, start);
    let tokens = &all[start + 1..end.max(start + 1)];
    let title = tokens
        .iter()
        .position(|t| matches!(t, Token::Start { name, attrs, .. } if name == "h1" && has_class(attrs, "ltx_title_document")))
        .map(|h| text_of(&tokens[h..=end_of(tokens, h)]))
        .unwrap_or_default();

    // Top-level ranges: the front matter, then each top-level section.
    let mut ranges: Vec<(usize, usize, bool)> = Vec::new();
    let mut i = 0;
    let mut front_start = 0;
    while i < tokens.len() {
        if let Token::Start { name, .. } = &tokens[i] {
            let e = end_of(tokens, i);
            if name == "section" {
                if i > front_start {
                    ranges.push((front_start, i, false));
                }
                ranges.push((i, e + 1, true));
                front_start = e + 1;
            }
            i = e + 1;
            continue;
        }
        i += 1;
    }
    if front_start < tokens.len() {
        ranges.push((front_start, tokens.len(), false));
    }
    // Front matter pieces between sections (rare) join the chapter before.
    let mut merged: Vec<(usize, usize, bool)> = Vec::new();
    for r in ranges {
        let blank = text_of(&tokens[r.0..r.1]).is_empty() && !tokens[r.0..r.1].iter().any(|t| matches!(t, Token::Start { name, .. } if name == "img"));
        if blank {
            continue;
        }
        match merged.last_mut() {
            Some(last) if !r.2 && last.1 == r.0 => last.1 = r.1,
            _ => merged.push(r),
        }
    }
    if merged.is_empty() {
        return Err("the HTML version is empty".into());
    }

    // Where every id lives, and the table of contents.
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut toc = Vec::new();
    let mut titles = Vec::new();
    for (ci, (a, b, is_section)) in merged.iter().enumerate() {
        let slice = &tokens[*a..*b];
        for t in slice {
            if let Token::Start { attrs, .. } = t {
                if let Some(id) = attr(attrs, "id") {
                    ids.entry(id.to_string()).or_insert(ci);
                }
            }
        }
        let heading = |s: &[Token<'_>]| -> String {
            s.iter()
                .position(|t| matches!(t, Token::Start { name, .. } if matches!(name.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6")))
                .map(|h| text_of(&s[h..=end_of(s, h)]))
                .unwrap_or_default()
        };
        let chapter_title = if *is_section { heading(slice) } else { String::new() };
        let chapter_title = if chapter_title.is_empty() { if title.is_empty() { "Abstract".to_string() } else { title.clone() } } else { chapter_title };
        toc.push(PackageToc { title: chapter_title.clone(), chapter: ci, anchor: None, level: 0 });
        titles.push(chapter_title);
        if *is_section {
            // Subsections: sections directly inside this one.
            let inner = &slice[1..slice.len().saturating_sub(1)];
            let mut k = 0;
            while k < inner.len() {
                if let Token::Start { name, attrs, .. } = &inner[k] {
                    let e = end_of(inner, k);
                    if name == "section" {
                        let t = heading(&inner[k..=e]);
                        if let (Some(id), false) = (attr(attrs, "id"), t.is_empty()) {
                            toc.push(PackageToc { title: t, chapter: ci, anchor: Some(id.to_string()), level: 1 });
                        }
                    }
                    k = e + 1;
                    continue;
                }
                k += 1;
            }
        }
    }

    let mut ctx = Ctx { base, ids, figures: Vec::new(), by_url: HashMap::new() };
    let mut chapters = Vec::new();
    for (ci, (a, b, _)) in merged.iter().enumerate() {
        let mut body = String::new();
        let mut notes = Vec::new();
        serialize(&tokens[*a..*b], ci, &mut ctx, &mut notes, &mut body);
        if !notes.is_empty() {
            body.push_str("\n<section class=\"reader-footnotes\">");
            for (k, n) in notes.iter().enumerate() {
                body.push_str(&format!("<aside epub:type=\"footnote\" id=\"fn-{ci}-{}\"><p>{n}</p></aside>", k + 1));
            }
            body.push_str("</section>");
        }
        chapters.push(PackageChapter { title: titles[ci].clone(), body });
    }
    Ok(Prepared { title, chapters, toc, figures: ctx.figures })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const PAGE: &str = r##"<!DOCTYPE html><html lang="en"><head><title>T</title><script>evil()</script><link rel="stylesheet" href="/x.css"></head>
<body><nav class="ltx_page_navbar"><a href="#S1">1</a></nav><div class="ltx_page_main"><button onclick="x()">Theme</button>
<article class="ltx_document">
<h1 class="ltx_title ltx_title_document">Sphere <em>Encoders</em></h1>
<div class="ltx_authors"><span class="ltx_personname">Ann Author</span></div>
<div class="ltx_abstract"><h6 class="ltx_title ltx_title_abstract">Abstract</h6><p class="ltx_p">We use <math id="m0" alttext="N" display="inline" intent=":literal" onclick="bad()"><semantics><mi>N</mi><annotation encoding="application/x-tex">N</annotation><annotation-xml encoding="text/html"><a href="javascript:z()">x</a></annotation-xml></semantics></math> steps.</p></div>
<section id="S1" class="ltx_section"><h2 class="ltx_title ltx_title_section"><span class="ltx_tag ltx_tag_section">1 </span>Introduction</h2>
<div class="ltx_para" id="S1.p1"><p class="ltx_p">As shown <cite class="ltx_cite">[<a href="#bib.bib4" class="ltx_ref">4</a>]</cite> and in <a href="#S2.F1" class="ltx_ref">Figure 1</a>.<span class="ltx_note ltx_role_footnote" id="footnote1"><sup class="ltx_note_mark">1</sup><span class="ltx_note_outer"><span class="ltx_note_content"><sup class="ltx_note_mark">1</sup><span class="ltx_tag ltx_tag_note">1</span>Code at <a href="https://github.com/x">github</a>.</span></span></span> <a href="javascript:alert(1)">bad</a></p></div>
<section id="S1.SS1" class="ltx_subsection"><h3 class="ltx_title"><span class="ltx_tag">1.1 </span>Setting with <math alttext="x^2"><msup><mi>x</mi><mn>2</mn></msup></math></h3><p>Text.</p></section>
</section>
<section id="S2" class="ltx_section"><h2 class="ltx_title"><span class="ltx_tag">2 </span>Method</h2>
<figure id="S2.F1" class="ltx_figure"><img src="2612.06311v1/method_fig.png" id="S2.F1.g1" class="ltx_graphics" width="685" alt="Refer to caption"><img src="https://evil.org/x.png" alt="no"><svg><text>drawn</text></svg><figcaption>Figure 1: The method.</figcaption></figure>
<p style="color:red" onmouseover="x()">Again <img src="2612.06311v1/method_fig.png" alt="same"></p>
</section>
<section id="bib" class="ltx_bibliography"><h2 class="ltx_title">References</h2><ul><li id="bib.bib4" class="ltx_bibitem">S. Bai. A paper. 2025.</li></ul></section>
</article></div><footer>site</footer></body></html>"##;

    #[test]
    fn paper_html_becomes_chapters() {
        let base = url::Url::parse("https://arxiv.org/html/2612.06311").unwrap();
        let p = prepare(PAGE, &base).unwrap();
        assert_eq!(p.title, "Sphere Encoders");
        let titles: Vec<&str> = p.chapters.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, vec!["Sphere Encoders", "1 Introduction", "2 Method", "References"]);
        assert!(p.toc.iter().any(|e| e.title == "1.1 Setting with $x^2$" && e.level == 1 && e.anchor.as_deref() == Some("S1.SS1") && e.chapter == 1), "{:?}", p.toc);
        let all: String = p.chapters.iter().map(|c| c.body.clone()).collect();
        for bad in ["evil", "javascript", "onclick", "onmouseover", "style=", "<script", "<nav", "<button", "<svg", "drawn", "annotation-xml", "intent=", "site</footer>"] {
            assert!(!all.contains(bad), "{bad} in {all}");
        }
        // MathML kept with its TeX annotation.
        assert!(p.chapters[0].body.contains("<math id=\"m0\" alttext=\"N\" display=\"inline\"><semantics><mi>N</mi><annotation encoding=\"application/x-tex\">N</annotation></semantics></math>"), "{}", p.chapters[0].body);
        // Links across chapters, citations as note references, footnotes.
        let intro = &p.chapters[1].body;
        assert!(intro.contains("href=\"c004.xhtml#bib.bib4\" epub:type=\"noteref\""), "{intro}");
        assert!(intro.contains("href=\"c003.xhtml#S2.F1\""), "{intro}");
        assert!(intro.contains("<a epub:type=\"noteref\" href=\"#fn-1-1\" id=\"fnref-1-1\"><sup>1</sup></a>"), "{intro}");
        assert!(intro.contains("<aside epub:type=\"footnote\" id=\"fn-1-1\"><p>Code at <a href=\"https://github.com/x\">github</a>.</p></aside>"), "{intro}");
        assert!(intro.contains("<a>bad</a>"), "{intro}");
        // Figures from arxiv.org only, each fetched once.
        assert_eq!(p.figures.len(), 1);
        assert_eq!(p.figures[0].url.as_str(), "https://arxiv.org/html/2612.06311v1/method_fig.png");
        assert_eq!(p.figures[0].name, "f001.png");
        let method = &p.chapters[2].body;
        assert!(method.contains("<img src=\"images/f001.png\" alt=\"Refer to caption\" id=\"S2.F1.g1\" class=\"ltx_graphics\"/>"), "{method}");
        assert!(method.contains("<img src=\"images/f001.png\" alt=\"same\"/>"));
        assert!(!method.contains("evil.org"));
    }

    #[test]
    fn not_a_paper_page() {
        let base = url::Url::parse("https://arxiv.org/html/x").unwrap();
        assert!(prepare("<html><body><p>No HTML for this paper.</p></body></html>", &base).is_err());
    }

    #[test]
    fn saved_paper_reads_like_a_book() {
        let base = url::Url::parse("https://arxiv.org/html/2612.06311").unwrap();
        let p = prepare(PAGE, &base).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("paper.epub");
        let meta = crate::epub_write::PackageMeta { title: p.title.clone(), identifier: "arXiv:2612.06311v1".into(), ..Default::default() };
        let img = crate::epub_write::PackageImage { name: "f001.png".into(), mime: "image/png".into(), bytes: vec![0x89, b'P', b'N', b'G'] };
        crate::epub_write::write(&dest, &meta, &p.chapters, &p.toc, &[img]).unwrap();
        let l = crate::book::load(&dest).unwrap();
        assert_eq!(l.book.chapters.len(), 4);
        assert_eq!(l.book.chapters[1].title, "1 Introduction");
        let front = l.book.chapter_html(0, "B").unwrap();
        assert!(front.contains("<math id=\"rd-m0\" class=\"bk-ltx_Math\"") || front.contains("<math id=\"rd-m0\""), "{front}");
        assert!(front.contains("<annotation encoding=\"application/x-tex\">N</annotation>"));
        let intro = l.book.chapter_html(1, "B").unwrap();
        assert!(intro.contains("data-chapter=\"3\" data-anchor=\"rd-bib.bib4\""), "{intro}");
        assert!(intro.contains("data-epub-type=\"noteref\""), "{intro}");
        assert!(l.book.chapter_html(2, "B").unwrap().contains("/api/reader/books/B/res?p=OEBPS/images/f001.png"));
        // The assistant reads formulas as TeX.
        assert!(l.texts("B")[0].readable.contains("We use $N$ steps."), "{}", l.texts("B")[0].readable);
    }
}
