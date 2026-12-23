//! The text of a word processor's file (DOCX, ODT) as a rich text document:
//! headings, paragraphs, lists, bold and italic. Not the page: that is Word's
//! work. Both are a zip with one XML file that matters, read here with a small
//! scanner, so the preview needs no office engine. Other office files show the
//! picture of their first page when they carry one.

use std::io::Read;
use std::path::Path;

use lite_ui::richtext::{Block, Doc, Span, Style};

/// The most XML read (a long book is a few megabytes).
const XML_MAX: u64 = 12 << 20;
/// Paragraphs shown.
const PARAS_MAX: usize = 1500;

fn entry(path: &Path, name: &str, max: u64) -> Option<Vec<u8>> {
    let mut zip = zip::ZipArchive::new(std::io::BufReader::new(std::fs::File::open(path).ok()?)).ok()?;
    let f = zip.by_name(name).ok()?;
    let mut v = Vec::new();
    f.take(max).read_to_end(&mut v).ok()?;
    Some(v)
}

pub fn read(path: &Path) -> Option<Doc> {
    let odt = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("odt") || e.eq_ignore_ascii_case("ott"));
    let xml = entry(path, if odt { "content.xml" } else { "word/document.xml" }, XML_MAX)?;
    let xml = String::from_utf8_lossy(&xml);
    let doc = if odt { odt_doc(&xml) } else { docx_doc(&xml) };
    (!doc.is_empty()).then_some(doc)
}

/// The picture of the first page some files carry (ODF always, OOXML at times).
pub fn thumbnail(path: &Path) -> Option<Vec<u8>> {
    ["Thumbnails/thumbnail.png", "docProps/thumbnail.jpeg", "docProps/thumbnail.png"].iter().find_map(|n| entry(path, n, 8 << 20))
}

// ---------- a small XML scanner ----------

enum Tok<'a> {
    /// `<name attrs>`; `true` when it closes itself.
    Open(&'a str, &'a str, bool),
    Close(&'a str),
    Text(&'a str),
}

struct Scan<'a> {
    s: &'a str,
    at: usize,
}

impl<'a> Iterator for Scan<'a> {
    type Item = Tok<'a>;

    fn next(&mut self) -> Option<Tok<'a>> {
        loop {
            let rest = self.s.get(self.at..)?;
            if rest.is_empty() {
                return None;
            }
            if !rest.starts_with('<') {
                let end = rest.find('<').unwrap_or(rest.len());
                self.at += end;
                return Some(Tok::Text(&rest[..end]));
            }
            let skip = [("<!--", "-->"), ("<?", "?>"), ("<!", ">")].iter().find(|(a, _)| rest.starts_with(a));
            if let Some((_, b)) = skip {
                self.at += rest.find(b)? + b.len();
                continue;
            }
            // The end of the tag, past any ">" in quotes.
            let mut quote = None;
            let end = rest.bytes().position(|b| match quote {
                Some(q) => {
                    if b == q {
                        quote = None;
                    }
                    false
                }
                None if b == b'"' || b == b'\'' => {
                    quote = Some(b);
                    false
                }
                None => b == b'>',
            })?;
            self.at += end + 1;
            let tag = &rest[1..end];
            if let Some(n) = tag.strip_prefix('/') {
                return Some(Tok::Close(n.trim()));
            }
            let own = tag.ends_with('/');
            let tag = tag.trim_end_matches('/');
            let (name, attrs) = tag.split_once(|c: char| c.is_ascii_whitespace()).unwrap_or((tag, ""));
            return Some(Tok::Open(name, attrs, own));
        }
    }
}

fn attr<'a>(attrs: &'a str, name: &str) -> Option<&'a str> {
    let mut rest = attrs;
    while let Some(i) = rest.find(name) {
        let before = rest[..i].chars().next_back();
        let after = &rest[i + name.len()..];
        if before.is_none_or(|c| c.is_ascii_whitespace()) {
            if let Some(v) = after.strip_prefix('=') {
                let q = v.chars().next().filter(|c| *c == '"' || *c == '\'')?;
                return v[1..].split(q).next();
            }
        }
        rest = after;
    }
    None
}

/// Character references back into characters.
fn plain(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let code = &rest[1..end];
        let c = match code {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => code.strip_prefix('#').and_then(|n| match n.strip_prefix(['x', 'X']) {
                Some(h) => u32::from_str_radix(h, 16).ok(),
                None => n.parse().ok(),
            }).and_then(char::from_u32),
        };
        out.extend(c);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// The paragraph being read.
#[derive(Default)]
struct Para {
    spans: Vec<Span>,
    heading: u8,
    /// The list level, 1 for the outermost.
    list: u8,
}

impl Para {
    fn text(&mut self, s: &str, style: Style) {
        if s.is_empty() {
            return;
        }
        let style = Style { heading: self.heading, ..style };
        match self.spans.last_mut() {
            Some(l) if l.style == style => l.text.push_str(s),
            _ => self.spans.push(Span::new(s, style)),
        }
    }

    fn end(self, doc: &mut Doc) {
        if self.spans.iter().all(|s| s.text.trim().is_empty()) {
            return;
        }
        doc.push(match self.list {
            0 => Block::para(self.spans),
            n => Block::Para { spans: self.spans, indent: n.min(6), quote: 0, marker: Some("\u{2022}".into()) },
        });
    }
}

fn on(attrs: &str) -> bool {
    !matches!(attr(attrs, "w:val"), Some("0" | "false" | "none" | "off"))
}

fn docx_doc(xml: &str) -> Doc {
    let mut doc = Doc::default();
    let mut para = Para::default();
    let mut style = Style::default();
    let (mut in_text, mut in_run) = (false, false);
    for t in (Scan { s: xml, at: 0 }) {
        if doc.blocks.len() >= PARAS_MAX {
            break;
        }
        match t {
            Tok::Open("w:p", _, false) => para = Para::default(),
            Tok::Open("w:pStyle", a, _) => para.heading = heading(attr(a, "w:val").unwrap_or("")),
            Tok::Open("w:ilvl", a, _) => para.list = 1 + attr(a, "w:val").and_then(|v| v.parse().ok()).unwrap_or(0u8).min(5),
            Tok::Open("w:numPr", _, false) => para.list = para.list.max(1),
            // A number of 0 takes the paragraph out of its list.
            Tok::Open("w:numId", a, _) if attr(a, "w:val") == Some("0") => para.list = 0,
            Tok::Open("w:r", _, false) => (in_run, style) = (true, Style::default()),
            Tok::Close("w:r") => in_run = false,
            Tok::Open("w:b", a, _) if in_run => style.bold = on(a),
            Tok::Open("w:i", a, _) if in_run => style.italic = on(a),
            Tok::Open("w:strike", a, _) if in_run => style.strike = on(a),
            Tok::Open("w:t", _, own) => in_text = !own,
            Tok::Close("w:t") => in_text = false,
            Tok::Open("w:tab", _, _) if in_run => para.text("    ", style),
            Tok::Open("w:br" | "w:cr", _, _) if in_run => para.text(" ", style),
            Tok::Text(s) if in_text => para.text(&plain(s), style),
            Tok::Close("w:p") => std::mem::take(&mut para).end(&mut doc),
            _ => {}
        }
    }
    doc
}

/// The level a DOCX style name stands for ("Heading2", "Titolo1", "Title").
fn heading(id: &str) -> u8 {
    let low = id.to_ascii_lowercase();
    if low == "title" {
        return 1;
    }
    let digits = low.trim_start_matches(|c: char| !c.is_ascii_digit());
    let word = &low[..low.len() - digits.len()];
    // The names Word gives heading styles in its languages; others stay text.
    let known = ["heading", "titolo", "titre", "ttulo", "berschrift", "kop", "rubrik", "overskrift", "nagwek", "nadpis", "otsikko"];
    match digits.parse::<u8>() {
        Ok(n) if (1..=6).contains(&n) && known.iter().any(|k| word.trim_end().ends_with(k)) => n,
        _ => 0,
    }
}

fn odt_doc(xml: &str) -> Doc {
    let mut doc = Doc::default();
    let mut para: Option<Para> = None;
    // The automatic styles come before the text: which are bold or italic.
    let mut styles: std::collections::HashMap<&str, Style> = Default::default();
    let mut naming: Option<&str> = None;
    let mut spans: Vec<Style> = Vec::new();
    let mut list = 0u8;
    // Notes and comments inside a paragraph are not its text.
    let mut aside = 0u32;
    for t in (Scan { s: xml, at: 0 }) {
        if doc.blocks.len() >= PARAS_MAX {
            break;
        }
        match t {
            Tok::Open("style:style", a, own) => naming = attr(a, "style:name").filter(|_| !own),
            Tok::Close("style:style") => naming = None,
            Tok::Open("style:text-properties", a, _) => {
                if let Some(n) = naming {
                    let st = Style { bold: attr(a, "fo:font-weight") == Some("bold"), italic: attr(a, "fo:font-style") == Some("italic"), ..Style::default() };
                    styles.insert(n, st);
                }
            }
            Tok::Open("text:note" | "office:annotation", _, false) => aside += 1,
            Tok::Close("text:note" | "office:annotation") => aside = aside.saturating_sub(1),
            _ if aside > 0 => {}
            Tok::Open("text:list", _, false) => list = (list + 1).min(6),
            Tok::Close("text:list") => list = list.saturating_sub(1),
            Tok::Open("text:h", a, false) => {
                let level = attr(a, "text:outline-level").and_then(|v| v.parse().ok()).unwrap_or(1u8).clamp(1, 6);
                para = Some(Para { heading: level, ..Para::default() });
            }
            Tok::Open("text:p", a, false) => {
                para = Some(Para { list, ..Para::default() });
                spans = attr(a, "text:style-name").and_then(|n| styles.get(n)).copied().into_iter().collect();
            }
            Tok::Open("text:span", a, false) => {
                let over = spans.last().copied().unwrap_or_default();
                let own = attr(a, "text:style-name").and_then(|n| styles.get(n)).copied().unwrap_or_default();
                spans.push(Style { bold: over.bold || own.bold, italic: over.italic || own.italic, ..over });
            }
            Tok::Close("text:span") => {
                spans.pop();
            }
            Tok::Open("text:s", a, _) => {
                let n = attr(a, "text:c").and_then(|v| v.parse().ok()).unwrap_or(1usize).min(80);
                if let Some(p) = &mut para {
                    p.text(&" ".repeat(n), spans.last().copied().unwrap_or_default());
                }
            }
            Tok::Open("text:tab" | "text:line-break", _, _) => {
                if let Some(p) = &mut para {
                    p.text("  ", spans.last().copied().unwrap_or_default());
                }
            }
            Tok::Text(s) => {
                if let Some(p) = &mut para {
                    p.text(&plain(s), spans.last().copied().unwrap_or_default());
                }
            }
            Tok::Close("text:p" | "text:h") => {
                if let Some(p) = para.take() {
                    p.end(&mut doc);
                }
                spans.clear();
            }
            _ => {}
        }
    }
    doc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(d: &Doc) -> Vec<(String, u8, u8)> {
        d.blocks
            .iter()
            .map(|b| match b {
                Block::Para { spans, indent, .. } => (spans.iter().map(|s| s.text.as_str()).collect(), spans[0].style.heading, *indent),
                _ => panic!("a paragraph"),
            })
            .collect()
    }

    #[test]
    fn docx_text() {
        let d = docx_doc(
            r#"<?xml version="1.0"?><w:document><w:body>
            <w:p><w:pPr><w:pStyle w:val="Heading2"/></w:pPr><w:r><w:t>A &amp; B</w:t></w:r></w:p>
            <w:p><w:r><w:t xml:space="preserve">Plain </w:t></w:r><w:r><w:rPr><w:b/></w:rPr><w:t>bold</w:t></w:r><w:r><w:rPr><w:b w:val="0"/></w:rPr><w:t> not</w:t></w:r></w:p>
            <w:p/><w:p><w:pPr><w:numPr><w:ilvl w:val="1"/><w:numId w:val="3"/></w:numPr></w:pPr><w:r><w:t>item</w:t></w:r></w:p>
            </w:body></w:document>"#,
        );
        assert_eq!(rows(&d), vec![("A & B".into(), 2, 0), ("Plain bold not".into(), 0, 0), ("item".into(), 0, 2)]);
        let Block::Para { spans, .. } = &d.blocks[1] else { panic!() };
        assert_eq!(spans.iter().map(|s| s.style.bold).collect::<Vec<_>>(), vec![false, true, false]);
    }

    #[test]
    fn odt_text() {
        let d = odt_doc(
            r#"<office:document-content><office:automatic-styles><style:style style:name="T1" style:family="text"><style:text-properties fo:font-weight="bold"/></style:style></office:automatic-styles>
            <office:body><text:h text:outline-level="1">Title</text:h>
            <text:p text:style-name="P1">One<text:s text:c="2"/><text:span text:style-name="T1">two</text:span><text:note><text:p>aside</text:p></text:note> three &#x20AC;</text:p>
            <text:list><text:list-item><text:p>item</text:p></text:list-item></text:list></office:body></office:document-content>"#,
        );
        assert_eq!(rows(&d), vec![("Title".into(), 1, 0), ("One  two three \u{20ac}".into(), 0, 0), ("item".into(), 0, 1)]);
        let Block::Para { spans, .. } = &d.blocks[1] else { panic!() };
        assert!(spans.iter().any(|s| s.text == "two" && s.style.bold));
    }

    #[test]
    fn damaged_xml_ends_quietly() {
        for s in ["<w:p><w:r><w:t>cut", "<", "<w:p a=\"", "<!-- open", "&&&;", "<w:t>&#xFFFFFFFF;</w:t>"] {
            docx_doc(s);
            odt_doc(s);
        }
        assert_eq!(plain("a &amp; b &unknown; &"), "a & b  &");
        assert_eq!(heading("Titolo1"), 1);
        assert_eq!(heading("Table3"), 0);
    }

    #[test]
    fn a_real_zip() {
        use std::io::Write;
        let path = std::env::temp_dir().join(format!("lite-files-office-{}.docx", std::process::id()));
        let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        z.start_file("word/document.xml", zip::write::FileOptions::default()).unwrap();
        z.write_all(b"<w:p><w:r><w:t>Hello</w:t></w:r></w:p>").unwrap();
        z.finish().unwrap();
        assert_eq!(rows(&read(&path).unwrap()), vec![("Hello".into(), 0, 0)]);
        assert!(thumbnail(&path).is_none());
        let _ = std::fs::remove_file(&path);
    }
}
