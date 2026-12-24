//! OpenDocument text (.odt) and WordCraft's document. WordCraft reads and writes only
//! the plain part of it (no named styles, tab stops, frames, headers), so Lite has its
//! own: [`read`] fills the document and notes where in the file every letter is.

pub mod drawing;
pub mod lists;
pub mod new;
pub mod props;
pub mod read;
pub mod save;
pub mod sections;
pub mod write;

use lite_office::keep;
use lite_office::xml::{Edits, Xml};
use wordcraft_doc::para::NoteKind;
use wordcraft_doc::props::{CharProps, VertAlign};
use wordcraft_doc::{Block, Document, InlineObject, PartKind};

use crate::splice::Lost;

/// Puts its number before the text of every note, where WordCraft wants it; the format
/// leaves it out ([`save::flat`] takes it off again).
pub fn numbered(d: &mut Document) {
    let mut own = std::collections::HashMap::new();
    for b in crate::splice::align::stories(d) {
        crate::splice::align::each(b, &mut |p| {
            own.extend(p.objects.iter().filter_map(|o| if let InlineObject::NoteRef { id, custom, .. } = o { Some((*id, custom.clone())) } else { None }));
        });
    }
    for (id, p) in &mut d.parts {
        let kind = match p.kind {
            PartKind::Footnote => NoteKind::Footnote,
            PartKind::Endnote => NoteKind::Endnote,
            _ => continue,
        };
        let Some(mut q) = p.blocks.first().and_then(|b| b.as_para()).cloned() else { continue };
        let chr = CharProps { vert_align: Some(VertAlign::Superscript), ..Default::default() };
        // The number the reader of the mark sees: its own sign, if it has one.
        let _ = q.insert_text(0, " ", &CharProps::default());
        let _ = q.insert_object(0, InlineObject::NoteRef { kind, id: *id, custom: own.get(id).cloned().unwrap_or_default() }, &chr);
        p.blocks[0] = std::sync::Arc::new(Block::Para(q));
    }
}

/// `now` written into `file`, which was read as `base`.
pub fn write(now: &Document, file: &[u8], base: &Document) -> Result<Vec<u8>, Lost> {
    let joined = crate::splice::rejoined(base, now);
    let now = joined.as_ref().unwrap_or(now);
    let (kept, now) = (save::flat(now, true), save::flat(now, false));
    let mut old = keep::parts(file).ok_or(Lost("no package"))?;
    if let Some(x) = old.get(read::CONTENT).and_then(|c| filled(std::str::from_utf8(c).ok()?)) {
        old.insert(read::CONTENT.into(), x.into_bytes());
    }
    let r = read::read(&old).ok_or(Lost("not readable"))?;
    let was = save::flat(base, true);
    let base = save::flat(base, false);
    match save::save(&old, &base, &now, &r)? {
        // Pages and list levels, which only the look over the whole can change.
        None if base.sections() != now.sections() || was.body != kept.body || base.numbering != now.numbering => checked(Some(file), old, &now, &kept),
        None => Ok(file.to_vec()),
        Some(p) => checked(Some(file), p, &now, &kept),
    }
}

/// The text with an empty paragraph where some programs leave out one that a page has:
/// in a cell with nothing in it, after a table at the end. What is written there then
/// has a place. `None` when all are there.
fn filled(xml: &str) -> Option<String> {
    let x = Xml::parse(xml)?;
    let mut edits = Edits::default();
    for e in 0..x.els.len() {
        let name = x.name(e);
        if !matches!(name, "table:table-cell" | "office:text") {
            continue;
        }
        let block = |c: &usize| {
            let n = x.name(*c);
            n == "table:table" || matches!(n, "text:p" | "text:h" | "text:list" | "text:section" | "text:numbered-paragraph" | "text:bibliography" | "text:table-of-content") || n.starts_with("text:") && n.ends_with("-index")
        };
        match x.children(e).filter(block).last() {
            Some(c) if x.name(c) != "table:table" || x.attr(c, "table:is-sub-table").as_deref() == Some("true") => {}
            _ if x.is_empty(e) => {
                let (a, b) = x.els[e].open;
                edits.put(a, b, format!("{}><text:p/></{name}>", x.tag(e).trim_end_matches('>').trim_end_matches('/')));
            }
            _ => edits.insert(x.inner(e).1, "<text:p/>"),
        }
    }
    if edits.is_empty() { None } else { edits.apply(xml) }
}

/// `now` as a new .odt.
pub fn write_new(now: &Document) -> Result<Vec<u8>, Lost> {
    let (kept, now) = (save::flat(now, true), save::flat(now, false));
    let blank = new::blank(&now);
    let r = read::read(&blank).ok_or(Lost("not readable"))?;
    let parts = save::save(&blank, &r.doc, &now, &r)?.unwrap_or(blank);
    checked(None, parts, &now, &kept)
}

/// The package, once it reads back with all the text. `kept` is `now` with the paragraphs
/// that are in no list although their style is.
fn checked(file: Option<&[u8]>, mut p: read::Parts, now: &Document, kept: &Document) -> Result<Vec<u8>, Lost> {
    let mut back = read::read(&p).ok_or(Lost("not readable"))?;
    if let Some(q) = sections::settle(&p, &back, now)? {
        back = read::read(&q).ok_or(Lost("not readable"))?;
        p = q;
    }
    // One change can show the next: a list that goes on takes those after it along.
    for _ in 0..4 {
        let Some(q) = lists::settle(&p, &back, kept)? else { break };
        back = read::read(&q).ok_or(Lost("not readable"))?;
        p = q;
    }
    let (a, b) = (crate::splice::words_drawn(now), crate::splice::words(&back.doc));
    if a != b {
        if std::env::var_os("LITE_SPLICE_TRACE").is_some() {
            eprintln!("splice: stories {} and {}", a.len(), b.len());
            if a.len() != b.len() {
                eprintln!("splice: ONLY {:?} / {:?}", a.iter().filter(|x| !b.contains(x)).collect::<Vec<_>>(), b.iter().filter(|x| !a.contains(x)).collect::<Vec<_>>());
            }
            for (x, y) in a.iter().zip(&b).filter(|(x, y)| x != y).take(1) {
                let k = x.chars().zip(y.chars()).take_while(|(a, b)| a == b).count().saturating_sub(30);
                let cut = |s: &str| s.chars().skip(k).take(90).collect::<String>();
                eprintln!("splice: WANT {:?}\n        GOT  {:?}", cut(x), cut(y));
            }
        }
        return Err(Lost("other text when read back"));
    }
    file.map_or_else(|| keep::write_package(&p), |f| keep::rewrite(f, &p)).ok_or(Lost("no package"))
}

/// The rows of a table, those in groups too, with the element each group is.
pub fn rows(x: &Xml, t: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for c in x.children(t) {
        match x.name(c) {
            "table:table-row" => out.push((c, t)),
            "table:table-rows" | "table:table-header-rows" | "table:table-row-group" => out.extend(rows(x, c)),
            _ => {}
        }
    }
    out
}

/// The cells of every row that are cells of the document: one for a merged stretch, and one
/// for each cell a cell above reaches into, as wide as that one.
pub fn cells(x: &Xml, rows: &[(usize, usize)]) -> Vec<Vec<usize>> {
    let n = |c: usize, k: &str| x.attr(c, k).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 4096);
    // Cells over several rows: the column, the width, the rows still to come.
    let mut over: Vec<(usize, usize, usize)> = Vec::new();
    let mut all = Vec::with_capacity(rows.len());
    for (r, _) in rows {
        let (mut out, mut skip, mut col) = (Vec::new(), 0, 0);
        let mut next: Vec<(usize, usize, usize)> = over.iter().filter(|o| o.2 > 1).map(|o| (o.0, o.1, o.2 - 1)).collect();
        for c in x.children(*r).filter(|c| matches!(x.name(*c), "table:table-cell" | "table:covered-table-cell")) {
            let covered = x.name(c) == "table:covered-table-cell";
            if covered && skip > 0 {
                skip -= 1;
                continue;
            }
            let wide = over.iter().find(|o| covered && o.0 == col).map_or_else(|| n(c, "table:number-columns-spanned"), |o| o.1).min(63);
            let deep = n(c, "table:number-rows-spanned");
            if !covered && deep > 1 {
                next.push((col, wide, deep - 1));
            }
            out.push(c);
            skip = wide - 1;
            col += wide;
        }
        over = next;
        all.push(out);
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_that_ends_with_a_table_or_has_bare_cells_is_changed_in_place() {
        const BARE: &str = r#"<text:p>one</text:p><table:table table:name="T" x:t="1"><table:table-column/><table:table-row><table:table-cell x:c="1"/></table:table-row></table:table>"#;
        let (s, _) = after(BARE, |d| {
            d.run("caret.docEnd", json!({})).unwrap();
            d.run("text.insert", json!({"text": "after"})).unwrap();
        });
        assert!(s.contains(r#"<table:table-cell x:c="1"><text:p/></table:table-cell></table:table-row></table:table><text:p"#) && s.contains(">after<") && s.contains("x:t=\"1\""), "{s}");
        // Nothing to do, nothing done.
        assert_eq!(filled("<office:text><text:p/></office:text>"), None);
        let (s, _) = after("", |d| {
            d.run("text.insert", json!({"text": "first"})).unwrap();
        });
        assert!(s.contains(">first<"), "{s}");
    }
    use crate::doc::{load, Doc};
    use lite_word_core::engine::Format;
    use serde_json::json;
    use wordcraft_doc::{Pos, StoryRef};

    const NS: &str = r#"xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:style="urn:oasis:names:tc:opendocument:xmlns:style:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:draw="urn:oasis:names:tc:opendocument:xmlns:drawing:1.0" xmlns:fo="urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0" xmlns:xlink="http://www.w3.org/1999/xlink" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:svg="urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0" xmlns:x="urn:odd""#;
    const LOOKS: &str = r##"<office:automatic-styles x:keep="1"><style:style style:name="P1" style:family="paragraph" style:parent-style-name="Letter" x:odd="2"><style:paragraph-properties fo:text-align="center" x:p="3"><style:tab-stops><style:tab-stop style:position="4cm" style:type="right" x:t="4"/></style:tab-stops><x:inside/></style:paragraph-properties></style:style><style:style style:name="T1" style:family="text" x:u="5"><style:text-properties fo:font-style="italic" x:v="6"/></style:style><text:list-style style:name="L1"><text:list-level-style-number text:level="1" style:num-format="1" style:num-suffix="."/></text:list-style></office:automatic-styles>"##;
    const TEXT: &str = r#"<text:p text:style-name="P1" x:id="7">one <text:span text:style-name="T1" x:s="8">two</text:span><x:mark/> three<text:tab/>four</text:p><text:p text:style-name="Letter">last</text:p>"#;
    const LIST: &str = r#"<text:list text:style-name="L1" x:l="1"><text:list-item x:i="1"><text:p>first</text:p></text:list-item><text:list-item x:i="2"><text:p>second</text:p></text:list-item></text:list><text:p>after</text:p>"#;
    const TABLE: &str = r#"<table:table table:name="T" x:t="1"><table:table-column table:number-columns-repeated="2"/><table:table-row x:r="1"><table:table-cell x:c="1"><text:p>a</text:p></table:table-cell><table:table-cell><text:p>b</text:p></table:table-cell></table:table-row></table:table><text:p>after</text:p>"#;
    const FRAME: &str = r#"<text:p>with <draw:frame draw:name="F" text:anchor-type="paragraph" svg:width="5cm" svg:height="2cm" x:f="1"><draw:text-box><text:p>boxed</text:p></draw:text-box><x:more/></draw:frame>a box</text:p>"#;

    /// A small .odt around `body`, with parts, elements and names no program knows.
    fn package(body: &str) -> Vec<u8> {
        let mut p = read::Parts::new();
        let mut put = |n: &str, s: String| p.insert(n.into(), s.into_bytes());
        put("mimetype", "application/vnd.oasis.opendocument.text".into());
        put("META-INF/manifest.xml", r#"<manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.text"/><manifest:file-entry manifest:full-path="odd.bin" manifest:media-type="x/odd"/></manifest:manifest>"#.into());
        put("odd.bin", "odd".into());
        put(read::STYLES, format!(r##"<office:document-styles {NS}><office:styles><style:style style:name="Standard" style:family="paragraph"/><style:style style:name="Letter" style:display-name="My letter" style:family="paragraph" style:parent-style-name="Standard" x:a="1"><style:text-properties fo:color="#336699"/></style:style></office:styles><office:automatic-styles><style:page-layout style:name="Pm1" x:b="1"><style:page-layout-properties fo:page-width="21cm" fo:page-height="29.7cm" fo:margin-top="2cm" fo:margin-bottom="2cm" fo:margin-left="2cm" fo:margin-right="2cm" x:c="1"/></style:page-layout></office:automatic-styles><office:master-styles><style:master-page style:name="Standard" style:page-layout-name="Pm1" x:d="1"><style:header><text:p x:h="1">Head</text:p></style:header></style:master-page></office:master-styles></office:document-styles>"##));
        put(read::CONTENT, format!("<office:document-content {NS}>{LOOKS}<office:body><office:text x:e=\"1\">{body}</office:text></office:body></office:document-content>"));
        keep::write_package(&p).unwrap()
    }

    fn open(body: &str) -> Doc {
        Doc::opened(load("a.odt", package(body)).unwrap(), None, "a")
    }

    /// The parts after `f` and a save, and the text's XML.
    fn after(body: &str, f: impl FnOnce(&mut Doc)) -> (String, read::Parts) {
        let mut d = open(body);
        f(&mut d);
        let (out, lost) = d.snap().encode(Format::Odt).unwrap();
        assert_eq!(lost, vec![]);
        let (old, p) = (keep::parts(&package(body)).unwrap(), keep::parts(&out).unwrap());
        assert_eq!(p["odd.bin"], old["odd.bin"]);
        let s = String::from_utf8(p[read::CONTENT].clone()).unwrap();
        assert!(s.contains(&LOOKS[..LOOKS.len() - 26]), "the file's own styles stay as they are: {s}");
        let s = s[s.find("<office:text x:e=\"1\">").unwrap() + 21..s.find("</office:text>").unwrap()].to_string();
        (s, p)
    }

    fn select(d: &mut Doc, block: usize, a: usize, b: usize) {
        d.s.sel = wordcraft_engine::Selection { anchor: Pos::body(block, a), focus: Pos::body(block, b) };
    }

    fn style<'a>(p: &'a read::Parts, name: &str) -> &'a str {
        let s = std::str::from_utf8(&p[read::CONTENT]).unwrap();
        let at = s.find(&format!("<style:style style:name=\"{name}\"")).unwrap_or_else(|| panic!("{name} in {s}"));
        &s[at..at + s[at..].find("</style:style>").unwrap()]
    }

    fn named(xml: &str) -> String {
        let a = xml.find("style-name=\"").unwrap() + 12;
        xml[a..].split('"').next().unwrap().to_string()
    }

    #[test]
    fn styles_and_tab_stops_are_read() {
        let d = open(TEXT);
        let p = d.s.doc.body[0].as_para().unwrap();
        let s = p.props.style.as_deref().unwrap();
        let sheet = &d.s.doc.styles;
        assert_eq!((sheet.get(s).unwrap().name.as_str(), sheet.get(s).unwrap().chr.color.is_some()), ("My letter", true));
        let t = p.props.tabs.as_ref().unwrap();
        assert!((t[0].pos - 113.4).abs() < 0.1 && t[0].align == wordcraft_doc::props::TabAlign::Right);
        assert!(d.s.doc.last_section.headers.default.is_some());
    }

    #[test]
    fn typing_changes_the_letters_only() {
        let (s, p) = after(TEXT, |d| {
            select(d, 0, 3, 3);
            d.run("text.insert", json!({"text": " & more"})).unwrap();
        });
        assert_eq!(s, TEXT.replace("one ", "one &amp; more "));
        assert_eq!(p[read::STYLES], keep::parts(&package(TEXT)).unwrap()[read::STYLES]);
        assert_eq!(open(TEXT).snap().encode(Format::Odt).unwrap(), (package(TEXT), vec![]), "nothing done, nothing changed");
    }

    #[test]
    fn formatting_adds_a_style_and_keeps_the_others() {
        let (s, p) = after(TEXT, |d| {
            select(d, 0, 5, 7);
            d.run("format.bold", json!({"on": true})).unwrap();
        });
        let new = named(&s[s.find("x:s=\"8\"").unwrap()..]);
        assert_eq!(s, TEXT.replace("two", &format!("t<text:span text:style-name=\"{new}\">wo</text:span>")));
        assert!(style(&p, &new).contains("fo:font-weight=\"bold\""));
        // The paragraph: a style like the one it had, what nobody knows in it too.
        let (s, p) = after(TEXT, |d| {
            select(d, 0, 0, 0);
            d.run("para.alignRight", json!({})).unwrap();
        });
        let new = named(&s);
        assert_eq!(s, TEXT.replace("\"P1\"", &format!("\"{new}\"")));
        let s = style(&p, &new);
        assert!(s.contains("fo:text-align=\"end\"") && s.contains("x:odd=\"2\"") && s.contains("x:p=\"3\"") && s.contains("x:t=\"4\"") && s.contains("<x:inside/>"), "{s}");
    }

    #[test]
    fn joined_paragraphs_keep_what_nobody_knows() {
        let body = r#"<text:p>One</text:p><text:p>two <text:change-start text:change-id="c1"/>three<text:change-end text:change-id="c1"/><x:mark/><text:bookmark-start text:name="b" x:hidden="true"/> four<text:bookmark-end text:name="b"/></text:p>"#;
        let (s, _) = after(body, |d| {
            select(d, 1, 0, 0);
            d.run("text.backspace", json!({})).unwrap();
        });
        assert_eq!(s, body.replace("</text:p><text:p>", ""));
    }

    /// Paragraphs with the same words: the one put in a list keeps its own marks. The number
    /// an item starts at goes with the item, and those left count as the page shows.
    #[test]
    fn a_paragraph_is_not_mistaken_for_its_twin() {
        let twin = |id: &str| format!(r#"<text:p>same <text:alphabetical-index-mark-start text:id="{id}"/>words<text:alphabetical-index-mark-end text:id="{id}"/></text:p>"#);
        let body = format!("{}{}", twin("a"), twin("b"));
        let (s, _) = after(&body, |d| {
            select(d, 1, 0, 0);
            d.run("para.bullets", json!({"off": false})).unwrap();
        });
        assert_eq!((s.matches("\"a\"").count(), s.matches("\"b\"").count()), (2, 2), "{s}");
        let list = LIST.replacen("<text:list-item", "<text:list-item text:start-value=\"12\"", 1);
        let (s, _) = after(&format!("{list}<text:p>end</text:p>"), |d| {
            d.s.sel = wordcraft_engine::Selection { anchor: wordcraft_doc::Pos::body(0, 0), focus: wordcraft_doc::Pos::body(1, 0) };
            d.run("edit.cut", json!({})).unwrap();
        });
        assert!(s.matches("text:start-value=\"12\"").count() == 0 && s.matches("<text:list-item").count() == 1, "{s}");
    }

    #[test]
    fn paragraphs_split_join_and_go() {
        let (s, _) = after(TEXT, |d| {
            select(d, 0, 4, 4);
            d.run("text.newParagraph", json!({})).unwrap();
        });
        assert_eq!((s.matches("text:style-name=\"P1\"").count(), s.matches("<x:mark/>").count(), s.matches("x:s=\"8\"").count()), (2, 1, 1), "{s}");
        let (s, _) = after(TEXT, |d| {
            select(d, 1, 0, 0);
            d.run("text.backspace", json!({})).unwrap();
        });
        assert!(s.starts_with(TEXT.split("four").next().unwrap()) && s.contains("last") && s.matches("<text:p").count() == 1, "{s}");
        let (s, _) = after(TEXT, |d| {
            select(d, 1, 0, 4);
            d.run("text.delete", json!({})).unwrap();
        });
        assert!(s.starts_with(TEXT.split("<text:p text:style-name=\"Letter\"").next().unwrap()) && !s.contains("last"), "{s}");
    }

    #[test]
    fn lists_tables_and_frames_keep_what_they_have() {
        let (s, _) = after(LIST, |d| {
            select(d, 0, 5, 5);
            d.run("text.newParagraph", json!({})).unwrap();
            d.run("text.insert", json!({"text": "new"})).unwrap();
        });
        assert!(s.contains("x:l=\"1\"") && s.contains("x:i=\"1\"") && s.contains("x:i=\"2\"") && s.matches("<text:list-item").count() == 3 && s.matches("<text:list ").count() == 1, "{s}");
        let (s, _) = after(TABLE, |d| {
            d.s.sel = wordcraft_engine::Selection::caret(d.s.doc.start_of(StoryRef::Body));
            d.run("text.insert", json!({"text": "A"})).unwrap();
            d.run("table.insertRowBelow", json!({})).unwrap();
        });
        assert!(s.starts_with(&TABLE.split("</table:table>").next().unwrap().replace(">a<", ">Aa<")), "{s}");
        assert_eq!(s.matches("<table:table-row").count(), 2);
        let (s, _) = after(FRAME, |d| {
            d.run("caret.docEnd", json!({})).unwrap();
            d.run("text.insert", json!({"text": "!"})).unwrap();
        });
        assert_eq!(s, FRAME.replace("a box", "a box!"));
    }

    #[test]
    fn merged_cells_change_in_place() {
        // Two rows, the first cell over both.
        let merged = r#"<table:table table:name="T" x:t="1"><table:table-column table:number-columns-repeated="3"/><table:table-row x:r="1"><table:table-cell x:c="1" table:number-rows-spanned="2"><text:p>a</text:p></table:table-cell><table:table-cell x:c="2"><text:p>b</text:p></table:table-cell><table:table-cell x:c="3"><text:p>c</text:p></table:table-cell></table:table-row><table:table-row x:r="2"><table:covered-table-cell/><table:table-cell x:c="4"><text:p>d</text:p></table:table-cell><table:table-cell x:c="5"><text:p>e</text:p></table:table-cell></table:table-row></table:table><text:p>after</text:p>"#;
        let shape = |s: &str| (s.matches("<table:table-row").count(), s.matches("<table:table-cell").count(), s.matches("<table:covered-table-cell").count());
        let all = |s: &str| assert!((1..=5).all(|n| s.contains(&format!("x:c=\"{n}\""))) && s.contains("x:t=\"1\"") && s.contains("x:r=\"2\""), "{s}");
        let at = |d: &mut Doc, row: usize, cell: usize| {
            let mut p = Pos::body(0, 0);
            p.path.0 = vec![0, row as u32, cell as u32, 0];
            d.s.sel = wordcraft_engine::Selection::caret(p);
        };
        let (s, _) = after(merged, |d| {
            at(d, 0, 1);
            d.run("table.insertRowBelow", json!({})).unwrap();
        });
        all(&s);
        assert!(s.contains("table:number-rows-spanned=\"3\""), "{s}");
        assert_eq!(shape(&s), (3, 7, 2));
        let (s, _) = after(merged, |d| {
            at(d, 1, 1);
            d.run("table.deleteRow", json!({})).unwrap();
        });
        assert!(s.contains("x:c=\"1\"") && !s.contains("spanned") && !s.contains("x:r=\"2\""), "{s}");
        assert_eq!(shape(&s), (1, 3, 0));
        let (s, _) = after(merged, |d| {
            at(d, 0, 2);
            d.run("table.insertColumnRight", json!({})).unwrap();
        });
        all(&s);
        assert_eq!(shape(&s), (2, 7, 1));
    }

    #[test]
    fn a_wide_cell_goes_over_two_rows() {
        let cell = |t: &str, more: &str| format!("<table:table-cell{more}><text:p>{t}</text:p></table:table-cell>");
        let body = format!(
            r#"<table:table table:name="T"><table:table-column table:number-columns-repeated="3"/><table:table-row>{}<table:covered-table-cell/>{}</table:table-row><table:table-row>{}{}{}</table:table-row></table:table><text:p>after</text:p>"#,
            cell("wide", r#" table:number-columns-spanned="2""#), cell("b", ""), cell("c", ""), cell("d", ""), cell("e", "")
        );
        let at = |r: u32| Pos::new(StoryRef::Body, wordcraft_doc::Path(vec![0, r, 0, 0]), 0);
        let (s, _) = after(&body, |d| {
            d.s.sel = wordcraft_engine::Selection { anchor: at(0), focus: at(1) };
            d.run("table.merge", json!({})).unwrap();
        });
        assert!(s.contains("table:number-rows-spanned=\"2\"") && s.matches("<table:covered-table-cell").count() == 3, "{s}");
        let d = open(&s);
        let t = d.s.doc.body[0].as_table().unwrap();
        assert_eq!(t.rows.iter().map(|r| r.cells.iter().map(|c| c.span()).collect::<Vec<_>>()).collect::<Vec<_>>(), [[2, 1], [2, 1]]);
    }

    /// The numbers and bullets the paragraphs show.
    fn labels(d: &Document) -> Vec<(String, String)> {
        let mut count = wordcraft_doc::numbering::Counters::default();
        let mut out = Vec::new();
        crate::splice::align::each(&d.body, &mut |p| {
            let l = lists::shown(d, p).and_then(|n| count.next_label(&d.numbering, n.num, n.level)).map(|l| l.0);
            out.push((p.text.clone(), l.unwrap_or_default()));
        });
        out
    }

    /// `f` on the document, which shows the same numbers once saved and opened again.
    fn stays(file: &[u8], f: impl FnOnce(&mut Doc)) -> (String, Vec<String>) {
        let mut d = Doc::opened(load("a.odt", file.to_vec()).unwrap(), None, "a");
        f(&mut d);
        d.s.touch();
        let (out, lost) = d.snap().encode(Format::Odt).unwrap();
        assert_eq!(lost, vec![]);
        let s = String::from_utf8(keep::parts(&out).unwrap()[read::CONTENT].clone()).unwrap();
        let back = load("a.odt", out).unwrap().doc;
        assert_eq!(labels(&d.s.doc), labels(&back), "{s}");
        (s, labels(&back).into_iter().map(|l| l.1).collect())
    }

    #[test]
    fn lists_stay_the_lists_they_are() {
        let item = |t: &str| format!("<text:list-item><text:p>{t}</text:p></text:list-item>");
        let body = format!(
            r#"<text:list xml:id="one" text:style-name="L1">{}{}{}</text:list><text:p>between</text:p><text:list text:style-name="L1">{}{}</text:list><text:p>end</text:p>"#,
            item("a"), item("b"), item("c"), item("d"), item("e")
        );
        let file = package(&body);
        assert_eq!(stays(&file, |_| {}).1, ["1.", "2.", "3.", "", "1.", "2.", ""]);
        // The second item to the end, past another list: it still belongs to the first.
        let to_end = |d: &mut Doc| {
            let b = d.s.doc.body.remove(1);
            d.s.doc.body.push(b);
        };
        let (s, l) = stays(&file, to_end);
        assert!(s.contains("text:continue-list=\"one\""), "{s}");
        assert_eq!(l[..2], ["1.", "2."]);
        // One of the later list before everything.
        stays(&file, |d| {
            let b = d.s.doc.body.remove(5);
            d.s.doc.body.insert(0, b);
        });
        // Out of the list, and in between.
        stays(&file, |d| {
            let b = d.s.doc.body.remove(0);
            d.s.doc.body.insert(3, b);
        });
        // A number of one's own.
        let (_, l) = stays(&file, |d| {
            select(d, 1, 0, 0);
            d.run("para.setNumberingValue", json!({"value": 7})).unwrap();
        });
        assert_eq!(l[..3], ["1.", "7.", "8."]);
        // One whose automatic style names another list than the style applied to it has.
        let mut p = keep::parts(&package(r#"<text:list text:style-name="L1"><text:list-item><text:p text:style-name="PL">a</text:p></text:list-item><text:list-item><text:p text:style-name="PL">b</text:p></text:list-item></text:list><text:p>end</text:p>"#)).unwrap();
        let s = String::from_utf8(p[read::CONTENT].clone()).unwrap().replace("</office:automatic-styles>", r#"<style:style style:name="PL" style:family="paragraph" style:parent-style-name="Steps" style:list-style-name="L1"/></office:automatic-styles>"#);
        p.insert(read::CONTENT.into(), s.into_bytes());
        let s = String::from_utf8(p[read::STYLES].clone()).unwrap().replace("</office:styles>", r#"<style:style style:name="Steps" style:family="paragraph" style:parent-style-name="Standard" style:list-style-name="S1"/><text:list-style style:name="S1"><text:list-level-style-number text:level="1" style:num-format="a" style:num-suffix=")"/></text:list-style></office:styles>"#);
        p.insert(read::STYLES.into(), s.into_bytes());
        let (s, l) = stays(&keep::write_package(&p).unwrap(), |d| {
            if let Block::Para(p) = std::sync::Arc::make_mut(&mut d.s.doc.body[0]) {
                p.props.numbering = None;
            }
        });
        assert_eq!(l, ["a)", "1.", ""], "{s}");
        // Another look for the whole list.
        let (s, _) = stays(&file, |d| {
            let num = d.s.doc.body[0].as_para().unwrap().props.numbering.unwrap().num;
            let id = d.s.doc.numbering.abstract_of(num).unwrap().id;
            let a = d.s.doc.numbering.abstracts.iter_mut().find(|a| a.id == id).unwrap();
            a.levels[0].text = "%1)".into();
        });
        assert!(s.contains("style:num-suffix=\")\""), "{s}");
    }

    #[test]
    fn chapters_and_styles_with_numbers() {
        let mut p = keep::parts(&package(r#"<text:h text:style-name="Heading_20_1" text:outline-level="1">One</text:h><text:h text:style-name="Heading_20_1" text:outline-level="1">Two</text:h><text:h text:style-name="Heading_20_1" text:outline-level="1" text:is-list-header="true">None</text:h><text:h text:style-name="Heading_20_1" text:outline-level="1" text:restart-numbering="true" text:start-value="9">Nine</text:h><text:p text:style-name="Steps">step</text:p><text:p text:style-name="Steps">step two</text:p><text:p text:style-name="Letter">end</text:p>"#)).unwrap();
        let s = String::from_utf8(p[read::STYLES].clone()).unwrap().replace("</office:styles>", r#"<style:style style:name="Heading_20_1" style:family="paragraph" style:parent-style-name="Standard" style:default-outline-level="1"/><style:style style:name="Steps" style:family="paragraph" style:parent-style-name="Standard" style:list-style-name="S1"/><text:list-style style:name="S1"><text:list-level-style-number text:level="1" style:num-format="a" style:num-suffix=")"/></text:list-style><text:outline-style style:name="Outline"><text:outline-level-style text:level="1" style:num-format="1"/></text:outline-style></office:styles>"#);
        p.insert(read::STYLES.into(), s.into_bytes());
        let file = keep::write_package(&p).unwrap();
        assert_eq!(stays(&file, |_| {}).1, ["1", "2", "", "9", "a)", "b)", ""]);
        let zero = |d: &mut Doc, i: usize| {
            if let Block::Para(p) = std::sync::Arc::make_mut(&mut d.s.doc.body[i]) {
                p.props.numbering = Some(wordcraft_doc::props::NumRef { num: 0, level: 0 });
                p.touch();
            }
        };
        let (s, l) = stays(&file, |d| zero(d, 0));
        assert_eq!(l, ["", "1", "", "9", "a)", "b)", ""], "{s}");
        let (_, l) = stays(&file, |d| zero(d, 4));
        assert_eq!(l, ["1", "2", "", "9", "", "a)", ""]);
        // The number is back.
        let (s, l) = stays(&file, |d| {
            if let Block::Para(p) = std::sync::Arc::make_mut(&mut d.s.doc.body[2]) {
                p.props.numbering = None;
                p.touch();
            }
        });
        assert_eq!((l[2].as_str(), s.contains("is-list-header")), ("3", false));
    }

    #[test]
    fn a_split_keeps_both_ends_of_a_change() {
        let changes = r#"<text:tracked-changes><text:changed-region xml:id="c1" text:id="c1"><text:insertion><office:change-info><dc:creator>Ann</dc:creator><dc:date>2020-01-01T00:00:00</dc:date></office:change-info></text:insertion></text:changed-region></text:tracked-changes>"#;
        let body = format!(r#"{changes}<text:p>old <text:change-start text:change-id="c1"/>new words<text:change-end text:change-id="c1"/> old</text:p>"#);
        let (s, _) = after(&body, |d| {
            select(d, 0, 8, 8);
            d.run("text.newParagraph", json!({})).unwrap();
        });
        let (l, r) = s.split_once("</text:p>").unwrap();
        assert!(l.contains("change-start") && !l.contains("change-end") && r.contains("change-end") && !r.contains("change-start"), "{s}");
        let d = open(&s);
        let own: Vec<String> = d.s.doc.body.iter().filter_map(|b| b.as_para()).flat_map(|p| p.run_ranges().filter(|r| r.1.ins.is_some()).map(|r| p.text[r.0].to_string()).collect::<Vec<_>>()).collect();
        assert_eq!(own, ["new ", "words"]);
    }

    /// A paragraph that looks empty may set variables: merged cells keep them.
    #[test]
    fn merged_cells_keep_what_does_not_show() {
        let var = |n: &str| format!(r#"<text:variable-set text:name="{n}" text:display="none" x:v="1"/>"#);
        let cell = |t: &str| format!("<table:table-cell><text:p>{t}</text:p></table:table-cell>");
        let row = |a: &str, b: &str| format!("<table:table-row>{}{}</table:table-row>", cell(a), cell(b));
        let table = |rows: String| format!(r#"<table:table table:name="T"><table:table-column table:number-columns-repeated="2"/>{rows}</table:table><text:p>after</text:p>"#);
        let at = |r: u32, c: u32| Pos::new(StoryRef::Body, wordcraft_doc::Path(vec![0, r, c, 0]), 0);
        for (rows, from, to) in [
            (row(&var("one"), "b") + &row("c", "d"), at(0, 0), at(0, 1)),
            (row("a", &var("one")) + &row("c", "d"), at(0, 0), at(0, 1)),
            (row("a", "b") + &row(&var("one"), "d"), at(0, 0), at(1, 0)),
            (row(&var("one"), "b") + &row("c", "d"), at(0, 0), at(1, 0)),
            (row(&var("one"), &var("two")) + &row(&var("three"), "d"), at(0, 0), at(1, 1)),
            (row(&var("one"), &var("two")) + &row("c", "d"), at(0, 0), at(0, 1)),
        ] {
            let body = table(rows);
            let (s, _) = after(&body, |d| {
                d.s.sel = wordcraft_engine::Selection { anchor: from, focus: to };
                d.run("table.merge", json!({})).unwrap();
            });
            assert!(s.contains("spanned"), "{s}");
            for n in ["one", "two", "three"] {
                assert_eq!(s.matches(&var(n)).count(), body.matches(&var(n)).count(), "{n}: {s}");
            }
            let again = open(&s);
            assert_eq!(again.snap().encode(Format::Odt).unwrap().1, vec![]);
        }
    }

    #[test]
    fn notes_have_their_number_and_headers_their_text() {
        let note = r#"<text:p>word<text:note text:id="n1" text:note-class="footnote" x:n="1"><text:note-citation>1</text:note-citation><text:note-body><text:p text:style-name="Letter">below</text:p></text:note-body></text:note> on</text:p>"#;
        let d = open(note);
        let p = d.s.doc.parts.values().find(|p| p.kind == PartKind::Footnote).unwrap();
        let t = p.blocks[0].as_para().unwrap();
        assert!(matches!(t.objects[..], [InlineObject::NoteRef { .. }]) && t.text.ends_with(" below"));
        let (s, p) = after(note, |d| {
            let id = *d.s.doc.parts.iter().find(|p| p.1.kind == PartKind::Footnote).unwrap().0;
            d.s.sel = wordcraft_engine::Selection::caret(d.s.doc.end_of(StoryRef::Part(id)));
            d.run("text.insert", json!({"text": " it"})).unwrap();
            let id = d.s.doc.last_section.headers.default.unwrap();
            d.s.sel = wordcraft_engine::Selection::caret(d.s.doc.end_of(StoryRef::Part(id)));
            d.run("text.insert", json!({"text": "er"})).unwrap();
        });
        assert_eq!(s, note.replace("below", "below it"));
        let st = std::str::from_utf8(&p[read::STYLES]).unwrap();
        assert!(st.contains("<text:p x:h=\"1\">Header</text:p>") && st.contains("x:d=\"1\""), "{st}");
    }

    #[test]
    fn margins_go_to_the_page() {
        let (s, p) = after(TEXT, |d| d.s.doc.last_section.margin_top += 28.35);
        assert_eq!(s, TEXT);
        let st = std::str::from_utf8(&p[read::STYLES]).unwrap();
        assert!(st.contains("fo:margin-top=\"3") && st.contains("fo:margin-left=\"2cm\"") && st.contains("x:c=\"1\""), "{st}");
    }

    #[test]
    fn sections_have_their_pages() {
        // A wide page between two tall ones, a header of its own.
        let body = r#"<text:p>one</text:p><text:p text:style-name="W">two</text:p><text:p text:style-name="S">three</text:p>"#;
        let looks = LOOKS.replace("</office:automatic-styles>", r#"<style:style style:name="W" style:family="paragraph" style:master-page-name="Wide" x:w="1"/><style:style style:name="S" style:family="paragraph" style:master-page-name="Standard"/></office:automatic-styles>"#);
        let mut p = keep::parts(&package(body)).unwrap();
        let c = String::from_utf8(p[read::CONTENT].clone()).unwrap().replace(LOOKS, &looks);
        let s = String::from_utf8(p[read::STYLES].clone()).unwrap();
        let s = s.replace("</office:automatic-styles>", r#"<style:page-layout style:name="Pm2"><style:page-layout-properties fo:page-width="29.7cm" fo:page-height="21cm" fo:margin="1cm"/></style:page-layout></office:automatic-styles>"#).replace("</office:master-styles>", r#"<style:master-page style:name="Wide" style:page-layout-name="Pm2"/></office:master-styles>"#);
        p.insert(read::CONTENT.into(), c.clone().into_bytes());
        p.insert(read::STYLES.into(), s.clone().into_bytes());
        let file = keep::write_package(&p).unwrap();
        let open = || Doc::opened(load("a.odt", file.clone()).unwrap(), None, "a");
        let saved = |d: &Doc| {
            let b = d.snap().encode(Format::Odt).unwrap();
            assert_eq!(b.1, vec![]);
            (keep::parts(&b.0).unwrap(), load("a.odt", b.0).unwrap().doc)
        };
        let d = open();
        let all: Vec<_> = d.s.doc.sections().into_iter().map(|s| (s.0, s.1.page_w > 800.0, s.1.margin_left.round())).collect();
        assert_eq!(all, [(0, false, 57.0), (1, true, 28.0), (2, false, 57.0)]);
        assert_eq!(sections::each(&d.s.doc)[1].headers.default.map(|i| d.s.doc.parts[&i].blocks[0].as_para().unwrap().text.is_empty()), Some(true), "the wide page shows no header");
        // The wide page's margin, in its own layout.
        let mut d = open();
        d.s.sel = wordcraft_engine::Selection::caret(Pos::body(1, 0));
        d.run("layout.margins", json!({"left": 100.0})).unwrap();
        let (q, back) = saved(&d);
        assert_eq!(q[read::CONTENT], c.as_bytes());
        assert!(String::from_utf8(q[read::STYLES].clone()).unwrap().contains("fo:margin-left=\"3.528cm\""));
        assert_eq!(back.sections()[1].1.margin_left.round(), 100.0);
        // The first page's only: the third is on the same master page, which stays.
        let mut d = open();
        d.run("caret.docStart", json!({})).unwrap();
        d.run("layout.margins", json!({"left": 100.0})).unwrap();
        let (q, back) = saved(&d);
        let m: Vec<f32> = back.sections().iter().map(|s| s.1.margin_left.round()).collect();
        assert_eq!(m, [100.0, 28.0, 57.0]);
        assert!(String::from_utf8(q[read::STYLES].clone()).unwrap().contains("Head</text:p>"));
        // The wide page's first paragraph goes: the one after it is still on such a page.
        let mut d = open();
        d.s.sel = wordcraft_engine::Selection::caret(Pos::body(1, 3));
        d.run("text.newParagraph", json!({})).unwrap();
        d.run("text.insert", json!({"text": "more"})).unwrap();
        d.s.sel = wordcraft_engine::Selection { anchor: Pos::body(1, 0), focus: Pos::body(2, 0) };
        d.run("text.delete", json!({})).unwrap();
        let (_, back) = saved(&d);
        assert_eq!(back.sections().iter().map(|s| s.1.page_w > 800.0).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(back.body[1].as_para().unwrap().text, "more");
    }

    #[test]
    fn a_new_file_has_its_sections_and_columns() {
        let mut doc = lite_word_core::engine::markdown_to_doc("One.\n\nTwo.\n\nThree.\n\nFour.");
        let end = |doc: &mut Document, i: usize, f: &dyn Fn(&mut wordcraft_doc::section::SectionProps)| {
            let mut s = doc.last_section.clone();
            f(&mut s);
            if let Block::Para(p) = std::sync::Arc::make_mut(&mut doc.body[i]) {
                p.section = Some(Box::new(s));
            }
        };
        use wordcraft_doc::section::SectionStart;
        end(&mut doc, 0, &|_| {});
        end(&mut doc, 1, &|s| (s.page_w, s.page_h, s.landscape) = (s.page_h, s.page_w, true));
        end(&mut doc, 2, &|s| (s.start, s.columns.count, s.columns.space) = (SectionStart::NextPage, 1, 0.0));
        doc.last_section.start = SectionStart::Continuous;
        doc.last_section.columns.count = 2;
        let b = write_new(&doc).unwrap();
        let back = read::read(&keep::parts(&b).unwrap()).unwrap().doc;
        let wide: Vec<bool> = back.sections().iter().map(|s| s.1.landscape).collect();
        assert_eq!(wide[..3], [false, true, false], "{:?}", back.sections().iter().map(|s| (s.0, s.1.page_w)).collect::<Vec<_>>());
        assert!(back.sections().iter().any(|s| s.1.columns.count == 2), "{}", String::from_utf8_lossy(&keep::parts(&b).unwrap()[read::CONTENT]));
    }

    #[test]
    fn a_table_with_a_style_keeps_its_look() {
        let mut d = Doc::new("a", lite_word_core::engine::markdown_to_doc("Text."), Default::default());
        d.run("insert.table", json!({"rows": 3, "cols": 2})).unwrap();
        d.run("table.setStyle", json!({"style": "GridTable4Accent1"}));
        for b in &mut d.s.doc.body {
            if let Block::Table(t) = std::sync::Arc::make_mut(b) {
                if let Some(s) = d.s.doc.styles.styles.iter().find(|s| s.table.as_ref().is_some_and(|t| t.header_fill.is_some())) {
                    t.props.style = Some(s.id.clone());
                }
                t.rows[0].cells[0] = wordcraft_doc::table::Cell::with_text("Head");
            }
        }
        let (b, _) = d.snap().encode(Format::Odt).unwrap();
        let back = load("a.odt", b).unwrap().doc;
        let t = back.body.iter().find_map(|b| if let Block::Table(t) = b.as_ref() { Some(t) } else { None }).unwrap();
        assert!(t.rows[0].cells[0].props.shading.is_some(), "the first row has its color");
        assert_eq!(t.rows[0].cells[0].blocks[0].as_para().unwrap().runs[0].props.bold, Some(true));
    }
}
