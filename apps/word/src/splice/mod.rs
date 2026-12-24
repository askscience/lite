//! Saving into the file that was opened: what was not edited stays as it was, byte by
//! byte, known to the app or not.
//!
//! - [`align`] finds each paragraph and letter of the document in the file;
//! - [`diff`] says what changed since it was opened;
//! - [`docx`] turns that into replacements of byte ranges, with the new pieces taken
//!   from what WordCraft's writer makes of them; [`patch`] does one element's properties.

pub mod align;
pub mod diff;
pub mod docx;
pub mod patch;

use lite_office::keep;
use lite_office::xml::Xml;
use wordcraft_doc::Document;

/// Why a change could not be placed: the file is written anew then.
#[derive(Debug)]
pub struct Lost(pub &'static str);

/// `file` (a .docx, read as `base`) with the changes that made it `now`. `read` reads a
/// package as the app does.
pub fn save_docx(file: &[u8], base: &Document, now: &Document, read: &dyn Fn(Vec<u8>) -> Option<Document>) -> Result<Vec<u8>, Lost> {
    let joined = rejoined(base, now);
    let now = joined.as_ref().unwrap_or(now);
    let shut = shut(now);
    let now = shut.as_ref().unwrap_or(now);
    let old = keep::parts(file).ok_or(Lost("no package"))?;
    let sites = docx::sites(&old).ok_or(Lost("characters used as marks"))?;
    let mut marked = old.clone();
    align::mark(&mut marked, &sites, docx::wrap).ok_or(Lost("not well-formed"))?;
    let marked = read(keep::write_package(&marked).ok_or(Lost("no package"))?).ok_or(Lost("not readable with marks"))?;
    let map = align::map(sites, base, &marked);
    drop(marked);
    let Some(parts) = docx::Save::new(&old, base, now, &map).run()? else { return Ok(file.to_vec()) };
    // Read back before it may replace anything: all the text has to be there.
    for (n, d) in &parts {
        if old.get(n) != Some(d) && (n.ends_with(".xml") || n.ends_with(".rels")) && std::str::from_utf8(d).ok().and_then(Xml::parse).is_none() {
            return Err(Lost("not well-formed"));
        }
    }
    let out = keep::rewrite(file, &parts).ok_or(Lost("no package"))?;
    let back = read(out.clone()).ok_or(Lost("not readable"))?;
    if words(&back) != words(now) {
        if std::env::var_os("LITE_SPLICE_TRACE").is_some() {
            let (a, b) = (words(now), words(&back));
            eprintln!("splice: ONLY {:?} / {:?}", a.iter().filter(|x| !b.contains(x)).collect::<Vec<_>>(), b.iter().filter(|x| !a.contains(x)).collect::<Vec<_>>());
        }
        return Err(Lost("other text when read back"));
    }
    Ok(out)
}

/// A content control among the letters of a paragraph that was split in it (Enter, a table
/// put there) ends with the part it starts in: over several paragraphs the format has it
/// only around whole ones, and it would take the letters beside it in. `None` when there
/// is none.
fn shut(d: &Document) -> Option<Document> {
    use std::sync::Arc;
    use wordcraft_doc::para::OBJ;
    use wordcraft_doc::{Block, Blocks, InlineObject};
    /// The next one to move: the paragraph it ends in, and where in it; the one it ends with.
    fn find(b: &Blocks) -> Option<(usize, usize, usize)> {
        let mut open: Vec<(usize, bool)> = Vec::new();
        for (i, b) in b.iter().enumerate() {
            let Block::Para(p) = b.as_ref() else { continue };
            for (at, o) in p.objects_with_offsets() {
                let bare = |s: &str| s.chars().all(|c| c == OBJ);
                match o {
                    InlineObject::ControlStart { .. } => open.push((i, bare(&p.text[..at]))),
                    InlineObject::ControlEnd => {
                        let Some((s, first)) = open.pop() else { continue };
                        let last = bare(&p.text[at..]);
                        if s != i && !(first && last) {
                            // Text only behind its end: the paragraphs before stay in it.
                            return Some((i, at, if first { i - 1 } else { s }));
                        }
                    }
                    _ => {}
                }
            }
        }
        None
    }
    fn go(b: &mut Blocks) -> bool {
        let mut any = false;
        while let Some((i, at, to)) = find(b) {
            let to = (0..=to).rev().find(|k| b[*k].as_para().is_some());
            let (Some(to), Block::Para(p)) = (to, Arc::make_mut(&mut b[i])) else { return any };
            if p.delete(at, at + OBJ.len_utf8()).is_err() {
                return any;
            }
            let Block::Para(p) = Arc::make_mut(&mut b[to]) else { return any };
            let (end, props) = (p.text.len(), p.runs.last().map_or_else(|| p.mark.clone(), |r| r.props.clone()));
            if p.insert_object(end, InlineObject::ControlEnd, &props).is_err() {
                return any;
            }
            any = true;
        }
        for x in b.iter_mut() {
            if x.as_table().is_some() {
                let mut y = x.as_ref().clone();
                if let Block::Table(t) = &mut y {
                    if t.rows.iter_mut().flat_map(|r| &mut r.cells).fold(false, |a, c| go(&mut c.blocks) || a) {
                        *x = Arc::new(y);
                        any = true;
                    }
                }
            }
        }
        any
    }
    let has = align::stories(d).any(|b| {
        let mut n = false;
        align::each(b, &mut |p| n |= p.objects.iter().any(|o| matches!(o, InlineObject::ControlEnd)));
        n
    });
    if !has {
        return None;
    }
    let mut d = d.clone();
    let mut any = go(&mut d.body);
    for p in d.parts.values_mut() {
        any |= go(&mut p.blocks);
    }
    any.then_some(d)
}

/// A text box or a note that was cut and pasted has a new number; it is the one it was.
/// `None` when there is nothing of the kind.
pub fn rejoined(base: &Document, now: &Document) -> Option<Document> {
    use wordcraft_doc::{Block, Blocks, InlineObject};
    let holds = |d: &Document| {
        let mut v = std::collections::HashSet::new();
        for b in align::stories(d) {
            align::each(b, &mut |p| {
                for o in &p.objects {
                    v.extend(o.text_boxes());
                    if let InlineObject::NoteRef { id, .. } = o {
                        v.insert(*id);
                    }
                }
            });
        }
        v
    };
    if now.parts.keys().all(|i| base.parts.contains_key(i)) {
        return None;
    }
    let (was, is) = (holds(base), holds(now));
    let mut lost: Vec<u32> = was.difference(&is).copied().collect();
    lost.sort_unstable();
    let mut to: std::collections::HashMap<u32, u32> = Default::default();
    for new in is.difference(&was) {
        let Some(p) = now.parts.get(new).filter(|_| !base.parts.contains_key(new)) else { continue };
        // The number a note has in its own text is the new one.
        let text = |b: &Blocks| {
            let mut s = String::new();
            align::each(b, &mut |p| s.push_str(&p.text));
            s
        };
        if let Some(k) = lost.iter().position(|i| base.parts.get(i).is_some_and(|q| q.kind == p.kind && text(&q.blocks) == text(&p.blocks))) {
            to.insert(*new, lost.remove(k));
        }
    }
    if to.is_empty() {
        return None;
    }
    fn go(b: &mut Blocks, to: &std::collections::HashMap<u32, u32>) {
        for b in b {
            match std::sync::Arc::make_mut(b) {
                Block::Para(p) => {
                    for o in &mut p.objects {
                        for i in o.text_box_slots().into_iter().flatten() {
                            *i = to.get(i).copied().unwrap_or(*i);
                        }
                        if let InlineObject::NoteRef { id, .. } = o {
                            *id = to.get(id).copied().unwrap_or(*id);
                        }
                    }
                }
                Block::Table(t) => t.rows.iter_mut().flat_map(|r| &mut r.cells).for_each(|c| go(&mut c.blocks, to)),
            }
        }
    }
    let mut d = now.clone();
    go(&mut d.body, &to);
    for p in d.parts.values_mut() {
        go(&mut p.blocks, &to);
    }
    for (new, old) in &to {
        if let Some(mut p) = d.parts.remove(new) {
            // The same words: the paragraphs the file has, unless something about them changed.
            let was = &base.parts[old];
            if p.blocks.len() == was.blocks.len() && p.blocks.iter().zip(&was.blocks).all(|(a, b)| a == b) {
                p.blocks = was.blocks.clone();
            }
            d.parts.insert(*old, p);
        }
    }
    Some(d)
}

/// The paragraphs, without those of cells another one covers.
fn seen<'a>(b: &'a wordcraft_doc::Blocks, f: &mut dyn FnMut(&'a wordcraft_doc::Paragraph)) {
    for b in b {
        match b.as_ref() {
            wordcraft_doc::Block::Para(p) => f(p),
            wordcraft_doc::Block::Table(t) => t.rows.iter().flat_map(|r| &r.cells).filter(|c| c.props.vmerge != wordcraft_doc::props::VMerge::Continue).for_each(|c| seen(&c.blocks, f)),
        }
    }
}

/// The text of the body and of every note, header and box in use, as one can compare it.
pub fn words(d: &Document) -> Vec<String> {
    said(d, None)
}

/// The same with what charts, diagrams and fields say, for an .odt that has them as
/// drawings and as text.
pub fn words_drawn(d: &Document) -> Vec<String> {
    let mut labels = Vec::new();
    for b in align::stories(d) {
        align::each(b, &mut |p| {
            for o in &p.objects {
                labels.extend(crate::odf::drawing::labels(o));
            }
        });
    }
    said(d, Some(labels.into_iter().map(|l| l + "\n").collect()))
}

fn said(d: &Document, labels: Option<Vec<String>>) -> Vec<String> {
    let drawn = labels.is_some();
    let text = |b: &wordcraft_doc::Blocks| {
        let mut s = String::new();
        seen(b, &mut |p| {
            // Text a tracked change deleted is not the document's.
            let mut own: String = p.run_ranges().filter(|(_, c)| c.del.is_none()).flat_map(|(r, _)| p.text[r].chars()).filter(|c| *c != wordcraft_doc::para::OBJ).collect();
            // Fields that are only their text there.
            if drawn && p.objects.iter().any(|o| crate::odf::write::plain(o).is_some()) {
                own.clear();
                let mut objects = p.objects.iter();
                for (r, c) in p.run_ranges() {
                    for ch in p.text[r].chars() {
                        let o = if ch == wordcraft_doc::para::OBJ { objects.next() } else { None };
                        match (o, c.del.is_none()) {
                            (_, false) => {}
                            (Some(o), _) => own.push_str(crate::odf::write::plain(o).unwrap_or_default()),
                            (None, _) => own.push(ch),
                        }
                    }
                }
            }
            s.push_str(own.trim_matches(' '));
            s.push('\n');
        });
        s
    };
    // Only what something still points to.
    let mut used: std::collections::BTreeSet<u32> = std::collections::BTreeSet::new();
    let mut next: Vec<u32> = Vec::new();
    let find = |b: &wordcraft_doc::Blocks, next: &mut Vec<u32>| {
        align::each(b, &mut |p| {
            for o in &p.objects {
                match o {
                    wordcraft_doc::InlineObject::NoteRef { id, .. } | wordcraft_doc::InlineObject::Shape { story: Some(id), .. } => next.push(*id),
                    wordcraft_doc::InlineObject::CommentStart { id } => next.extend(d.comments.get(id).map(|c| c.part)),
                    wordcraft_doc::InlineObject::Group { children, .. } => next.extend(children.iter().filter_map(|c| if let wordcraft_doc::InlineObject::Shape { story, .. } = &c.obj { *story } else { None })),
                    _ => {}
                }
            }
            if let Some(s) = &p.section {
                for h in [&s.headers, &s.footers] {
                    next.extend([h.default, h.first, h.even].into_iter().flatten());
                }
            }
        });
    };
    find(&d.body, &mut next);
    for h in [&d.last_section.headers, &d.last_section.footers] {
        next.extend([h.default, h.first, h.even].into_iter().flatten());
    }
    while let Some(id) = next.pop() {
        if used.insert(id) {
            if let Some(p) = d.parts.get(&id) {
                find(&p.blocks, &mut next);
            }
        }
    }
    // An answer to a comment goes with it.
    loop {
        let more: Vec<u32> = d.comments.values().filter(|c| !used.contains(&c.part) && c.parent.and_then(|p| d.comments.get(&p)).is_some_and(|p| used.contains(&p.part))).map(|c| c.part).collect();
        if more.is_empty() {
            break;
        }
        used.extend(more);
    }
    let mut parts: Vec<String> = labels.unwrap_or_default();
    parts.extend(used.iter().filter_map(|i| d.parts.get(i)).map(|p| text(&p.blocks)).filter(|s| !s.trim().is_empty()));
    parts.sort();
    parts.dedup();
    let mut v = vec![text(&d.body)];
    v.extend(parts);
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{load, Doc};
    use serde_json::json;
    use std::collections::BTreeMap;

    const HEAD: &str = r#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships" xmlns:x="urn:odd"><w:body>"#;

    /// A small .docx around `body`, with parts and names no program knows.
    fn package(body: &str) -> Vec<u8> {
        let mut p: BTreeMap<String, Vec<u8>> = BTreeMap::new();
        let mut put = |n: &str, s: String| p.insert(n.into(), s.into_bytes());
        put("[Content_Types].xml", r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#.into());
        put("_rels/.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>"#.into());
        put("word/_rels/document.xml.rels", r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="urn:odd" Target="odd.xml"/></Relationships>"#.into());
        put("word/odd.xml", "<odd/>".into());
        put("word/document.xml", format!("{HEAD}{body}<w:sectPr x:keep=\"1\"><w:pgMar w:top=\"1000\" w:right=\"1000\" w:bottom=\"1000\" w:left=\"1000\" w:header=\"1\" w:footer=\"1\" w:gutter=\"0\"/></w:sectPr></w:body></w:document>"));
        keep::write_package(&p).unwrap()
    }

    /// The document's XML after `f`, saved.
    fn after(body: &str, f: impl FnOnce(&mut Doc)) -> (String, BTreeMap<String, Vec<u8>>) {
        let file = package(body);
        let mut d = Doc::opened(load("a.docx", file.clone()).unwrap(), None, "a");
        f(&mut d);
        let snap = d.snap();
        let out = snap.spliced(&file, d.opened_as().unwrap(), lite_word_core::engine::Format::Docx).unwrap().unwrap();
        let p = keep::parts(&out).unwrap();
        let s = String::from_utf8(p["word/document.xml"].clone()).unwrap();
        let s = s[s.find("<w:body>").unwrap() + 8..s.find("<w:sectPr").unwrap()].to_string();
        (s, p)
    }

    const ODD: &str = r#"<w:p x:id="7"><w:pPr><w:keepNext/><x:odd/></w:pPr><w:r x:a="1"><w:rPr><w:i/><x:look/></w:rPr><w:t>one two</w:t></w:r><x:mark/><w:r><w:t xml:space="preserve"> three</w:t></w:r></w:p><w:p x:id="8"><w:r><w:t>last</w:t></w:r></w:p>"#;

    fn select(d: &mut Doc, block: usize, a: usize, b: usize) {
        d.s.sel = wordcraft_engine::Selection { anchor: wordcraft_doc::Pos::body(block, a), focus: wordcraft_doc::Pos::body(block, b) };
    }

    #[test]
    fn typing_changes_the_letters_only() {
        let (s, p) = after(ODD, |d| {
            select(d, 0, 3, 3);
            d.run("text.insert", json!({"text": " & more"})).unwrap();
        });
        assert_eq!(s, ODD.replace("<w:t>one two", "<w:t xml:space=\"preserve\">one &amp; more two"));
        assert_eq!(p["word/odd.xml"], b"<odd/>");
        // Nothing done, nothing changed: the same bytes.
        let file = package(ODD);
        let d = Doc::opened(load("a.docx", file.clone()).unwrap(), None, "a");
        assert_eq!(d.snap().encode(lite_word_core::engine::Format::Docx).unwrap(), (file, vec![]));
    }

    #[test]
    fn formatting_cuts_the_run_and_keeps_its_own() {
        let (s, _) = after(ODD, |d| {
            select(d, 0, 4, 7);
            d.run("format.bold", json!({"on": true})).unwrap();
        });
        assert!(s.contains(r#"<w:r x:a="1"><w:rPr><w:i/><x:look/></w:rPr><w:t xml:space="preserve">one </w:t></w:r><w:r x:a="1"><w:rPr><w:b/><w:i/><x:look/></w:rPr><w:t xml:space="preserve">two</w:t></w:r><x:mark/>"#) || s.contains("<w:bCs/>"), "{s}");
        assert!(s.contains("<w:keepNext/><x:odd/>") && s.ends_with(r#"<w:p x:id="8"><w:r><w:t>last</w:t></w:r></w:p>"#));
    }

    /// The second paragraph's own XML stays when it joins the first: a control, odd names.
    #[test]
    fn joined_paragraphs_keep_what_nobody_knows() {
        let inner = r#"<w:r><w:t xml:space="preserve">Before </w:t></w:r><w:sdt><w:sdtPr><w:tag w:val="t"/><x:odd/></w:sdtPr><w:sdtContent><w:r x:b="2"><w:t>held</w:t></w:r></w:sdtContent></w:sdt><x:mark/><w:r><w:t xml:space="preserve"> after</w:t></w:r>"#;
        let body = format!(r#"<w:p x:id="7"><w:r x:a="1"><w:t>Before one</w:t></w:r></w:p><w:p>{inner}</w:p>"#);
        let (s, _) = after(&body, |d| {
            select(d, 1, 0, 0);
            d.run("text.backspace", json!({})).unwrap();
        });
        assert_eq!(s, body.replace("</w:p><w:p>", ""));
    }

    /// A field whose instruction has a letter of a special font keeps it.
    #[test]
    fn a_field_takes_formatting_run_by_run() {
        let run = |font: &str, inner: &str| format!(r#"<w:r><w:rPr><w:rFonts w:ascii="{font}" w:hAnsi="{font}"/></w:rPr>{inner}</w:r>"#);
        let field = run("A", r#"<w:fldChar w:fldCharType="begin"/>"#) + &run("A", r"<w:instrText>eq \o(</w:instrText>") + &run("Odd", "<w:instrText>x</w:instrText>") + &run("A", "<w:instrText>)</w:instrText>") + &run("A", r#"<w:fldChar w:fldCharType="end"/>"#);
        let body = format!(r#"<w:p><w:r><w:t xml:space="preserve">Before </w:t></w:r>{field}<w:r><w:t xml:space="preserve"> after</w:t></w:r></w:p>"#);
        let (s, _) = after(&body, |d| {
            let n = d.s.doc.body[0].as_para().unwrap().text.len();
            select(d, 0, 0, n);
            d.run("format.bold", json!({"on": true})).unwrap();
        });
        assert_eq!(s.matches("<w:instrText>").count(), 3, "{s}");
        assert_eq!(s.matches(r#"w:ascii="Odd""#).count(), 1, "{s}");
        // The seven runs and the paragraph's mark.
        assert_eq!(s.matches("<w:b/>").count(), 8, "{s}");
    }

    /// What makes no text comes along too: without its mark a comment is gone.
    #[test]
    fn joined_paragraphs_keep_their_marks() {
        for (l, r) in [("One", "Two"), ("A longer first one", "x"), ("x", "A longer second one")] {
            let end = |n: u32| format!(r#"<w:moveToRangeEnd w:id="{n}"/><w:r><w:rPr><w:rStyle w:val="a3"/></w:rPr><x:ref w:id="{n}"/></w:r>"#);
            let start = |n: u32| format!(r#"<w:moveFromRangeStart w:id="{n}" w:author="A" w:name="m{n}"/>"#);
            let body = format!("<w:p>{}<w:r><w:t>{l}</w:t></w:r>{}</w:p><w:p>{}<w:r><w:t>{r}</w:t></w:r>{}</w:p>", start(1), end(1), start(2), end(2));
            let (s, _) = after(&body, |d| {
                select(d, 1, 0, 0);
                d.run("text.backspace", json!({})).unwrap();
            });
            assert_eq!(s, body.replace("</w:p><w:p>", ""), "{l} {r}");
        }
    }

    /// A table put in the middle of a control: the letters around it stay out of it.
    #[test]
    fn a_split_control_ends_with_its_paragraph() {
        let body = r#"<w:p><w:r><w:t xml:space="preserve">Out </w:t></w:r><w:sdt><w:sdtPr><w:tag w:val="t"/></w:sdtPr><w:sdtContent><w:r><w:t>in side</w:t></w:r></w:sdtContent></w:sdt></w:p>"#;
        let (s, _) = after(body, |d| {
            let at = d.s.doc.body[0].as_para().unwrap().text.find("side").unwrap();
            select(d, 0, at, at);
            d.run("insert.table", json!({"rows": 1, "cols": 1})).unwrap();
        });
        assert!(s.find("Out ").unwrap() < s.find("<w:sdt>").unwrap() && s.find("</w:sdt>").unwrap() < s.find("<w:tbl>").unwrap(), "{s}");
    }

    #[test]
    fn paragraphs_split_join_and_go() {
        let (s, _) = after(ODD, |d| {
            select(d, 0, 4, 4);
            d.run("text.newParagraph", json!({})).unwrap();
        });
        assert_eq!(s.matches("<x:odd/>").count(), 2, "both halves are shaped as the whole was");
        assert_eq!(s.matches("<x:mark/>").count(), 1);
        assert!(s.contains("one </w:t>") && s.contains(">two</w:t>"), "{s}");
        let (s, _) = after(ODD, |d| {
            select(d, 1, 0, 0);
            d.run("text.backspace", json!({})).unwrap();
        });
        assert!(s.contains(r#" three</w:t></w:r><w:r><w:t>last</w:t></w:r></w:p>"#) && !s.contains("x:id=\"8\""), "{s}");
        let (s, _) = after(ODD, |d| {
            select(d, 0, 0, 13);
            d.run("text.delete", json!({})).unwrap();
        });
        assert!(s.contains("<x:odd/>") && !s.contains("one") && s.contains("last"), "{s}");
    }

    #[test]
    fn a_note_a_link_and_the_margins() {
        let (s, p) = after(ODD, |d| {
            select(d, 0, 4, 7);
            d.run("insert.link", json!({"url": "https://example.org/?a&b"})).unwrap();
            select(d, 1, 4, 4);
            d.run("references.footnote", json!({"text": "Below"})).unwrap();
            d.s.doc.last_section.margin_top += 10.0;
        });
        let rels = String::from_utf8(p["word/_rels/document.xml.rels"].clone()).unwrap();
        assert!(rels.contains("https://example.org/?a&amp;b") && rels.contains("urn:odd") && rels.contains("footnotes.xml"));
        assert!(s.contains("<w:hyperlink r:id=\"rIdLite") && s.contains("<w:footnoteReference w:id=\"1\"/>"), "{s}");
        assert!(String::from_utf8_lossy(&p["word/footnotes.xml"]).contains("Below"));
        let main = String::from_utf8_lossy(&p["word/document.xml"]).into_owned();
        assert!(main.contains("<w:sectPr x:keep=\"1\">") && main.contains("w:top=\"1200\" w:right=\"1000\""), "{main}");
    }

    #[test]
    fn a_header_goes_into_an_empty_section() {
        for own in ["<w:sectPr/>", ""] {
            let mut p = keep::parts(&package(ODD)).unwrap();
            let s = String::from_utf8(p["word/document.xml"].clone()).unwrap();
            let (a, z) = (s.find("<w:sectPr").unwrap(), s.find("</w:body>").unwrap());
            p.insert("word/document.xml".into(), format!("{}{own}{}", &s[..a], &s[z..]).into_bytes());
            let file = keep::write_package(&p).unwrap();
            let mut d = Doc::opened(load("a.docx", file.clone()).unwrap(), None, "a");
            d.run("insert.createHeader", json!({"page": 0})).unwrap();
            d.run("text.insert", json!({"text": "Above"})).unwrap();
            d.run("insert.closeHeader", json!({})).unwrap();
            let out = d.snap().spliced(&file, d.opened_as().unwrap(), lite_word_core::engine::Format::Docx).unwrap().unwrap();
            let back = load("a.docx", out).unwrap().doc;
            let id = back.last_section.headers.default.expect("a header");
            assert_eq!(back.parts[&id].blocks[0].as_para().unwrap().text, "Above", "{own:?}");
        }
    }

    #[test]
    fn a_paragraph_cut_and_pasted_is_the_files_own() {
        let (s, _) = after(ODD, |d| {
            d.s.sel = wordcraft_engine::Selection { anchor: wordcraft_doc::Pos::body(0, 0), focus: wordcraft_doc::Pos::body(1, 0) };
            d.run("edit.cut", json!({})).unwrap();
            d.run("caret.docEnd", json!({})).unwrap();
            d.run("text.newParagraph", json!({})).unwrap();
            d.run("edit.paste", json!({})).unwrap();
        });
        // Behind the other one, with everything it had.
        let own = ODD.split("<w:p x:id=\"8\"").next().unwrap();
        assert!(s.find(own).is_some_and(|i| i > s.find("last").unwrap()), "{s}");
    }
}
