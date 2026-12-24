//! Data safety: what a save would drop, and what can be carried over as it is.
//!
//! An app reads a package (.odt, .ods, .odp, .docx, .xlsx, .pptx) into its own
//! model and writes a new one. [`lost`] compares the two packages without the
//! model's help: it counts the elements and the parts that hold content (pictures,
//! charts, macros, tracked changes, ...) and the text itself, and names what the
//! new package has fewer of. The apps run it once when a file is opened, on the
//! file and on what they would write back, and ask before the first save.
//!
//! [`carry`] copies into the new package the parts an app does not read but that
//! stand on their own: macros, document settings, thumbnails, configurations,
//! the metadata the writer left out, and the headers and footers of an .odt.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Cursor, Read, Write};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Biggest part read, unpacked (a bomb stops here).
const MAX_PART: u64 = 256 * 1024 * 1024;

/// A kind of content a save would drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Lost {
    Text,
    Pictures,
    Charts,
    Drawings,
    Macros,
    Changes,
    Comments,
    Notes,
    Headers,
    Formulas,
    Animations,
    Pivots,
    Rules,
    Media,
    Fields,
    Formatting,
    /// The password a file is closed with.
    Password,
    Other,
}

impl Lost {
    /// The translation key of its name (`office/i18n`).
    pub fn key(self) -> &'static str {
        match self {
            Lost::Text => "lite.office.lost.text",
            Lost::Pictures => "lite.office.lost.pictures",
            Lost::Charts => "lite.office.lost.charts",
            Lost::Drawings => "lite.office.lost.drawings",
            Lost::Macros => "lite.office.lost.macros",
            Lost::Changes => "lite.office.lost.changes",
            Lost::Comments => "lite.office.lost.comments",
            Lost::Notes => "lite.office.lost.notes",
            Lost::Headers => "lite.office.lost.headers",
            Lost::Formulas => "lite.office.lost.formulas",
            Lost::Animations => "lite.office.lost.animations",
            Lost::Pivots => "lite.office.lost.pivots",
            Lost::Rules => "lite.office.lost.rules",
            Lost::Media => "lite.office.lost.media",
            Lost::Fields => "lite.office.lost.fields",
            Lost::Formatting => "lite.office.lost.formatting",
            Lost::Password => "lite.office.password",
            Lost::Other => "lite.office.lost.other",
        }
    }
}

/// Elements that hold content, by package family. Everything else is structure
/// or styling, whose count changes with every writer.
const ELEMENTS: &[(&str, Lost)] = &[
    // OpenDocument
    ("draw:image", Lost::Pictures),
    ("draw:object", Lost::Charts),
    ("draw:object-ole", Lost::Charts),
    ("draw:custom-shape", Lost::Drawings),
    ("draw:line", Lost::Drawings),
    ("draw:path", Lost::Drawings),
    ("draw:polygon", Lost::Drawings),
    ("draw:polyline", Lost::Drawings),
    ("draw:ellipse", Lost::Drawings),
    ("draw:circle", Lost::Drawings),
    ("draw:rect", Lost::Drawings),
    ("draw:connector", Lost::Drawings),
    ("draw:control", Lost::Drawings),
    ("draw:text-box", Lost::Drawings),
    ("draw:plugin", Lost::Media),
    ("text:changed-region", Lost::Changes),
    ("office:annotation", Lost::Comments),
    ("text:note", Lost::Notes),
    ("style:header", Lost::Headers),
    ("style:footer", Lost::Headers),
    ("style:header-first", Lost::Headers),
    ("style:footer-first", Lost::Headers),
    ("style:header-left", Lost::Headers),
    ("style:footer-left", Lost::Headers),
    ("text:bookmark", Lost::Fields),
    ("text:bookmark-start", Lost::Fields),
    ("text:bookmark-ref", Lost::Fields),
    ("text:reference-ref", Lost::Fields),
    ("text:table-of-content", Lost::Fields),
    ("text:alphabetical-index", Lost::Fields),
    ("text:bibliography", Lost::Fields),
    ("text:date", Lost::Fields),
    ("text:time", Lost::Fields),
    ("text:user-field-get", Lost::Fields),
    ("text:variable-set", Lost::Fields),
    ("text:variable-get", Lost::Fields),
    ("text:sequence", Lost::Fields),
    ("table:named-range", Lost::Fields),
    ("table:named-expression", Lost::Fields),
    ("table:database-range", Lost::Rules),
    ("table:content-validation", Lost::Rules),
    ("calcext:conditional-format", Lost::Rules),
    ("calcext:sparkline", Lost::Charts),
    ("table:data-pilot-table", Lost::Pivots),
    ("table:scenario", Lost::Pivots),
    ("anim:par", Lost::Animations),
    ("presentation:event-listener", Lost::Animations),
    ("form:form", Lost::Drawings),
    // Office Open XML
    ("w:drawing", Lost::Pictures),
    ("w:pict", Lost::Pictures),
    ("w:object", Lost::Charts),
    ("w:control", Lost::Drawings),
    ("w:ffData", Lost::Drawings),
    ("w:ins", Lost::Changes),
    ("w:del", Lost::Changes),
    ("w:commentReference", Lost::Comments),
    ("w:footnoteReference", Lost::Notes),
    ("w:endnoteReference", Lost::Notes),
    ("w:bookmarkStart", Lost::Fields),
    ("w:sdt", Lost::Fields),
    ("w:fldSimple", Lost::Fields),
    ("w:instrText", Lost::Fields),
    ("m:oMath", Lost::Formulas),
    ("conditionalFormatting", Lost::Rules),
    ("dataValidation", Lost::Rules),
    ("x14:conditionalFormatting", Lost::Rules),
    ("x14:dataValidation", Lost::Rules),
    ("x14:sparkline", Lost::Charts),
    ("autoFilter", Lost::Rules),
    ("tablePart", Lost::Rules),
    ("definedName", Lost::Fields),
    ("sheetProtection", Lost::Rules),
    ("p:pic", Lost::Pictures),
    ("p:graphicFrame", Lost::Charts),
    ("p:cxnSp", Lost::Drawings),
    ("p:sp", Lost::Drawings),
    ("p:grpSp", Lost::Drawings),
    ("p:timing", Lost::Animations),
    ("p:transition", Lost::Animations),
    ("a:videoFile", Lost::Media),
    ("a:audioFile", Lost::Media),
    ("xdr:pic", Lost::Pictures),
    ("xdr:sp", Lost::Drawings),
];

/// Parts whose presence is content, by a piece of their name.
const PARTS: &[(&str, Lost)] = &[
    ("Basic/", Lost::Macros),
    ("Scripts/", Lost::Macros),
    ("vbaProject.bin", Lost::Macros),
    ("/charts/chart", Lost::Charts),
    ("/pivotTables/", Lost::Pivots),
    ("/embeddings/", Lost::Charts),
    ("/comments", Lost::Comments),
    ("/threadedComments/", Lost::Comments),
    ("/ctrlProps/", Lost::Drawings),
    ("/ink/", Lost::Drawings),
    ("/slicers/", Lost::Pivots),
    ("Media/", Lost::Media),
];

/// The parts of a zip package, by name.
pub fn parts(bytes: &[u8]) -> Option<BTreeMap<String, Vec<u8>>> {
    some_parts(bytes, |_| true)
}

/// The same with only the XML in them: pictures and films stay in the zip.
fn xml_parts(bytes: &[u8]) -> Option<BTreeMap<String, Vec<u8>>> {
    some_parts(bytes, |n| n.ends_with(".xml"))
}

fn some_parts(bytes: &[u8], whole: impl Fn(&str) -> bool) -> Option<BTreeMap<String, Vec<u8>>> {
    let mut zip = ZipArchive::new(Cursor::new(bytes)).ok()?;
    let mut out = BTreeMap::new();
    for i in 0..zip.len() {
        let Ok(f) = zip.by_index(i) else { continue };
        if f.is_dir() {
            continue;
        }
        let name = f.name().to_string();
        if !whole(&name) {
            out.insert(name, Vec::new());
            continue;
        }
        let mut data = Vec::new();
        if f.take(MAX_PART + 1).read_to_end(&mut data).is_err() || data.len() as u64 > MAX_PART {
            continue;
        }
        out.insert(name, data);
    }
    Some(out)
}

/// The package `file` with `parts` as its parts: what is the same is copied packed as it
/// is, in its place, and so is what [`parts`] could not read.
pub fn rewrite(file: &[u8], parts: &BTreeMap<String, Vec<u8>>) -> Option<Vec<u8>> {
    let mut old = ZipArchive::new(Cursor::new(file)).ok()?;
    let mut zip = ZipWriter::new(Cursor::new(Vec::with_capacity(file.len())));
    let mut done = BTreeSet::new();
    for i in 0..old.len() {
        let name = old.name_for_index(i)?.to_string();
        if done.contains(&name) {
            continue;
        }
        let new = parts.get(&name);
        // The same, another, or not to be read.
        let same = match old.by_index(i) {
            Ok(f) if f.is_dir() => continue,
            Ok(mut f) => is(&mut f, new.map(Vec::as_slice)),
            Err(_) => None,
        };
        match (same, new) {
            (Some(false), None) => continue,
            (Some(false), Some(data)) | (None, Some(data)) => put(&mut zip, &name, data)?,
            (Some(true), _) | (None, None) => zip.raw_copy_file(old.by_index_raw(i).ok()?).ok()?,
        }
        done.insert(name);
    }
    for (name, data) in parts.iter().filter(|p| !done.contains(p.0)) {
        put(&mut zip, name, data)?;
    }
    Some(zip.finish().ok()?.into_inner())
}

/// Whether a part holds `want`; `None` if it cannot be read.
fn is(f: &mut impl Read, want: Option<&[u8]>) -> Option<bool> {
    let (mut buf, mut n, mut same) = ([0; 16384], 0usize, want.is_some());
    let want = want.unwrap_or_default();
    loop {
        let k = f.read(&mut buf).ok()?;
        if k == 0 {
            return Some(same && n == want.len());
        }
        same = same && want.get(n..n + k) == Some(&buf[..k]);
        n += k;
        if n as u64 > MAX_PART {
            return None;
        }
    }
}

fn put(zip: &mut ZipWriter<Cursor<Vec<u8>>>, name: &str, data: &[u8]) -> Option<()> {
    let packed = [".png", ".jpg", ".jpeg", ".gif", ".webp", ".mp4", ".mp3", ".ogg"].iter().any(|e| name.to_ascii_lowercase().ends_with(e));
    let how = if name == "mimetype" || packed { CompressionMethod::Stored } else { CompressionMethod::Deflated };
    zip.start_file(name, SimpleFileOptions::default().compression_method(how)).ok()?;
    zip.write_all(data).ok()
}

/// Whether `bytes` is a zip package.
pub fn is_package(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

/// Walks an XML part: `tag` for each start tag's name and its attribute text, `text` for text.
fn walk<'a>(xml: &'a [u8], mut tag: impl FnMut(&'a [u8], &'a [u8]), mut text: impl FnMut(&'a [u8])) {
    let mut i = 0;
    let n = xml.len();
    while i < n {
        let Some(lt) = xml[i..].iter().position(|&b| b == b'<').map(|p| p + i) else {
            text(&xml[i..]);
            return;
        };
        if lt > i {
            text(&xml[i..lt]);
        }
        let rest = &xml[lt..];
        let skip = |end: &[u8], from: usize| rest[from..].windows(end.len()).position(|w| w == end).map_or(n, |p| lt + from + p + end.len());
        if rest.starts_with(b"<!--") {
            i = skip(b"-->", 4);
            continue;
        }
        if rest.starts_with(b"<![CDATA[") {
            i = skip(b"]]>", 9);
            continue;
        }
        // The end of the tag, quotes aside.
        let mut q = 0u8;
        let mut end = n;
        for (k, &b) in rest.iter().enumerate().skip(1) {
            match b {
                b'"' | b'\'' if q == 0 => q = b,
                b if b == q => q = 0,
                b'>' if q == 0 => {
                    end = lt + k;
                    break;
                }
                _ => {}
            }
        }
        let inner = &xml[(lt + 1).min(end)..end];
        if !inner.starts_with(b"/") && !inner.starts_with(b"?") && !inner.starts_with(b"!") {
            let name_end = inner.iter().position(|b| b.is_ascii_whitespace() || *b == b'/').unwrap_or(inner.len());
            tag(&inner[..name_end], &inner[name_end..]);
        }
        i = end + 1;
    }
}

/// Parts whose text is the document's own words.
fn holds_text(name: &str) -> bool {
    name == "content.xml"
        || name == "word/document.xml"
        || name.starts_with("word/header")
        || name.starts_with("word/footer")
        || name == "word/footnotes.xml"
        || name == "word/endnotes.xml"
        || (name.starts_with("ppt/slides/slide") && name.ends_with(".xml"))
        || (name.starts_with("ppt/notesSlides/") && name.ends_with(".xml"))
}

#[derive(Default)]
struct Census {
    elements: HashMap<&'static str, usize>,
    parts: BTreeMap<Lost, usize>,
    text: usize,
}

fn census(parts: &BTreeMap<String, Vec<u8>>) -> Census {
    let known: HashMap<&[u8], &'static str> = ELEMENTS.iter().map(|(n, _)| (n.as_bytes(), *n)).collect();
    let mut c = Census::default();
    for (name, data) in parts {
        for (piece, kind) in PARTS {
            if name.contains(piece) && !name.contains("_rels/") {
                *c.parts.entry(*kind).or_default() += 1;
            }
        }
        // Sub-documents (a chart's own content.xml) count as their object.
        let main = !name.contains('/') || name.starts_with("word/") || name.starts_with("xl/") || name.starts_with("ppt/slides/") || name.starts_with("ppt/notesSlides/");
        if !main || !name.ends_with(".xml") {
            continue;
        }
        let words = holds_text(name);
        let mut chars = 0usize;
        walk(
            data,
            |t, _| {
                if let Some(n) = known.get(t) {
                    *c.elements.entry(n).or_default() += 1;
                }
            },
            |t| {
                if words {
                    chars += text_chars(t);
                }
            },
        );
        c.text += chars;
    }
    c
}

/// What a package holds that a file of the other family only holds when it was
/// written there on purpose, counted the same way in both: embedded objects and
/// charts, form controls, macros, sound and films.
pub fn held(file: &[u8]) -> [(Lost, usize); 4] {
    let Some(p) = xml_parts(file) else { return [(Lost::Charts, 0), (Lost::Drawings, 0), (Lost::Macros, 0), (Lost::Media, 0)] };
    let c = census(&p);
    let tags = |names: &[&str]| names.iter().map(|n| c.elements.get(n).copied().unwrap_or(0)).sum::<usize>();
    let charts = p.keys().filter(|n| n.contains("/charts/chart") && !n.contains("_rels/")).count();
    [
        (Lost::Charts, tags(&["draw:object", "draw:object-ole", "w:object"]) + charts),
        (Lost::Drawings, tags(&["draw:control", "w:control", "w:ffData"])),
        (Lost::Macros, usize::from(c.parts.contains_key(&Lost::Macros))),
        (Lost::Media, tags(&["draw:plugin"])),
    ]
}

/// Characters of a text node, whitespace aside (an entity is one).
fn text_chars(t: &[u8]) -> usize {
    let mut n = 0;
    let mut in_entity = false;
    for &b in t {
        if in_entity {
            in_entity = b != b';';
            continue;
        }
        if b == b'&' {
            in_entity = true;
            n += 1;
        } else if !b.is_ascii_whitespace() && (b & 0xC0) != 0x80 {
            n += 1;
        }
    }
    n
}

/// What `after` (the package an app would write) has less of than `before` (the
/// file as it was). `words`: compare the amount of text too (spreadsheets
/// write their cells' shown text anew, so they compare their cells instead).
/// Nothing for files that are not packages.
pub fn lost(before: &[u8], after: &[u8], words: bool) -> Vec<Lost> {
    let (Some(a), Some(b)) = (xml_parts(before), xml_parts(after)) else { return Vec::new() };
    let (a, b) = (census(&a), census(&b));
    let mut out = BTreeSet::new();
    for (name, kind) in ELEMENTS {
        let had = a.elements.get(name).copied().unwrap_or(0);
        if had > b.elements.get(name).copied().unwrap_or(0) {
            // A shape written with another element is not lost: compare its kind's total.
            let total = |c: &Census| ELEMENTS.iter().filter(|(_, k)| k == kind).map(|(n, _)| c.elements.get(n).copied().unwrap_or(0)).sum::<usize>();
            if total(&a) > total(&b) {
                out.insert(*kind);
            }
        }
    }
    for (kind, had) in &a.parts {
        if *had > b.parts.get(kind).copied().unwrap_or(0) {
            out.insert(*kind);
        }
    }
    // A little slack: list labels and numbers of generated fields.
    if words && a.text > b.text + b.text / 200 {
        out.insert(Lost::Text);
    }
    out.into_iter().collect()
}

/// Whether part `name` of an OpenDocument package stands on its own.
fn free_part(name: &str) -> bool {
    ["Basic/", "Dialogs/", "Scripts/", "Configurations2/", "Thumbnails/", "lite/"].iter().any(|p| name.starts_with(p)) || name == "settings.xml" || name == "layout-cache"
}

/// Copies from `before` what the writer of `after` left out and that needs no
/// change: for OpenDocument the macros, settings, configurations, thumbnails and
/// metadata, and an .odt's headers and footers. Any other file comes back as it is.
pub fn carry(before: &[u8], after: Vec<u8>) -> Vec<u8> {
    let (Some(old), Some(mut new)) = (parts(before), parts(&after)) else { return after };
    if !old.contains_key("content.xml") || !new.contains_key("content.xml") {
        return after;
    }
    let mut added: Vec<String> = Vec::new();
    for (name, data) in &old {
        if free_part(name) && !new.contains_key(name) {
            new.insert(name.clone(), data.clone());
            added.push(name.clone());
        }
    }
    let mut changed = !added.is_empty();
    if let (Some(o), Some(n)) = (old.get("meta.xml"), new.get("meta.xml")) {
        if let Some(m) = merge_meta(o, n) {
            new.insert("meta.xml".into(), m);
            changed = true;
        }
    } else if let Some(o) = old.get("meta.xml") {
        new.insert("meta.xml".into(), o.clone());
        added.push("meta.xml".into());
        changed = true;
    }
    if let (Some(o), Some(n)) = (old.get("styles.xml"), new.get("styles.xml")) {
        if let Some(s) = merge_headers(o, n) {
            new.insert("styles.xml".into(), s);
            changed = true;
        }
    }
    if !changed {
        return after;
    }
    let entries: Vec<(String, String)> = added.into_iter().map(|n| (mime_of(&n).to_string(), n)).map(|(m, n)| (n, m)).collect();
    if let Some(m) = new.get("META-INF/manifest.xml").and_then(|m| manifest_add(m, &entries)) {
        new.insert("META-INF/manifest.xml".into(), m);
    }
    write_package(&new).unwrap_or(after)
}

/// Copies to `out`'s root the namespaces it uses, does not declare, and `from` does.
fn declare(from: &str, out: &mut String) {
    let mut at = 0;
    while let Some(p) = from[at..].find("xmlns:").map(|p| p + at) {
        let Some(eq) = from[p..].find("=\"").map(|e| p + e) else { return };
        let Some(end) = from[eq + 2..].find('"').map(|e| eq + 3 + e) else { return };
        let decl = &from[p..eq + 2];
        let ns = &from[p + 6..eq];
        if !out.contains(decl) && (out.contains(&format!("<{ns}:")) || out.contains(&format!(" {ns}:"))) {
            if let Some(r) = out.find("<office:document-styles") {
                out.insert_str(r + "<office:document-styles".len(), &format!(" {}", &from[p..end]));
            }
        }
        at = end;
    }
}

/// Adds (or replaces) one part of an OpenDocument package.
pub fn put_part(package: Vec<u8>, name: &str, data: &[u8]) -> Vec<u8> {
    let Some(mut p) = parts(&package) else { return package };
    let known = p.insert(name.to_string(), data.to_vec()).is_some();
    if !known {
        if let Some(m) = p.get("META-INF/manifest.xml").and_then(|m| manifest_add(m, &[(name.to_string(), mime_of(name).to_string())])) {
            p.insert("META-INF/manifest.xml".into(), m);
        }
    }
    write_package(&p).unwrap_or(package)
}

/// One part of a package.
pub fn part(package: &[u8], name: &str) -> Option<Vec<u8>> {
    let mut zip = ZipArchive::new(Cursor::new(package)).ok()?;
    let f = zip.by_name(name).ok()?;
    let mut data = Vec::new();
    f.take(MAX_PART).read_to_end(&mut data).ok()?;
    Some(data)
}

fn mime_of(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("") {
        "xml" => "text/xml",
        "png" => "image/png",
        "json" => "application/json",
        _ => "",
    }
}

/// Writes the parts as a package, `mimetype` first and stored, as ODF asks.
pub fn write_package(parts: &BTreeMap<String, Vec<u8>>) -> Option<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    if let Some(m) = parts.get("mimetype") {
        put(&mut zip, "mimetype", m)?;
    }
    for (name, data) in parts.iter().filter(|p| p.0 != "mimetype") {
        put(&mut zip, name, data)?;
    }
    Some(zip.finish().ok()?.into_inner())
}

/// The list of an OpenDocument package's files with more of them: name and type.
pub fn manifest_add(manifest: &[u8], entries: &[(String, String)]) -> Option<Vec<u8>> {
    let s = std::str::from_utf8(manifest).ok()?;
    // Some programs give the names another prefix.
    let at = s.rfind("</")?;
    let pre = s[at + 2..].trim_end().strip_suffix("manifest>")?;
    let mut out = s[..at].to_string();
    for (name, mime) in entries {
        let n = esc(name);
        if !s.contains(&format!("full-path=\"{n}\"")) {
            // Attributes need a prefix, elements may go without.
            let of = if pre.is_empty() { "manifest:" } else { pre };
            let new = if pre.is_empty() && !s.contains("xmlns:manifest=") { " xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\"" } else { "" };
            out.push_str(&format!("<{pre}file-entry{new} {of}full-path=\"{n}\" {of}media-type=\"{mime}\"/>"));
        }
    }
    out.push_str(&s[at..]);
    Some(out.into_bytes())
}

pub fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The element `<name ...>...</name>` (or `<name .../>`) at or after `from`.
fn element<'a>(xml: &'a str, name: &str, from: usize) -> Option<(usize, usize, &'a str)> {
    let mut at = from;
    loop {
        let p = xml.get(at..)?.find(&format!("<{name}"))? + at;
        let after = xml.as_bytes().get(p + 1 + name.len())?;
        if !(after.is_ascii_whitespace() || *after == b'>' || *after == b'/') {
            at = p + 1;
            continue;
        }
        let gt = xml[p..].find('>')? + p;
        if xml.as_bytes()[gt - 1] == b'/' {
            return Some((p, gt + 1, &xml[p..gt + 1]));
        }
        let close = format!("</{name}>");
        let end = xml[gt..].find(&close)? + gt + close.len();
        return Some((p, end, &xml[p..end]));
    }
}

/// The metadata elements of `old` that `new` lacks (custom properties, keywords,
/// the first author, the creation date).
fn merge_meta(old: &[u8], new: &[u8]) -> Option<Vec<u8>> {
    let (o, n) = (std::str::from_utf8(old).ok()?, std::str::from_utf8(new).ok()?);
    let at = n.find("</office:meta>")?;
    let mut add = String::new();
    for name in ["meta:initial-creator", "meta:creation-date", "meta:keyword", "meta:user-defined", "dc:subject", "dc:description", "dc:language", "meta:printed-by", "meta:print-date"] {
        if element(n, name, 0).is_some() {
            continue;
        }
        let mut from = 0;
        while let Some((_, end, xml)) = element(o, name, from) {
            add.push_str(xml);
            from = end;
        }
    }
    if add.is_empty() {
        return None;
    }
    let mut out = n[..at].to_string();
    out.push_str(&add);
    out.push_str(&n[at..]);
    Some(out.into_bytes())
}

/// Puts the headers and footers of `old`'s master pages back on `new`'s: the page
/// with the same name, or, when only one had them, on every page without. Their
/// automatic styles come along under names of their own.
fn merge_headers(old: &[u8], new: &[u8]) -> Option<Vec<u8>> {
    const SLOTS: [&str; 8] = ["style:header", "style:header-left", "style:header-first", "loext:header-first", "style:footer", "style:footer-left", "style:footer-first", "loext:footer-first"];
    let (o, n) = (std::str::from_utf8(old).ok()?, std::str::from_utf8(new).ok()?);
    let has = |s: &str| SLOTS.iter().any(|t| element(s, t, 0).is_some());
    if !has(o) || has(n) {
        return None;
    }
    let pages = |xml: &str| {
        let mut v = Vec::new();
        let mut from = 0;
        while let Some((a, b, e)) = element(xml, "style:master-page", from) {
            let name = attr(e, "style:name").unwrap_or_default();
            v.push((a, b, name));
            from = b;
        }
        v
    };
    let with: Vec<(String, String)> = pages(o)
        .into_iter()
        .filter_map(|(a, b, name)| {
            let e = &o[a..b];
            let slots: String = SLOTS.iter().filter_map(|t| element(e, t, 0).map(|(_, _, x)| x)).collect();
            (!slots.is_empty()).then_some((name, slots))
        })
        .collect();
    // The styles they use, renamed so they meet no style of the new file.
    let auto = element(o, "office:automatic-styles", 0).map(|(_, _, x)| x).unwrap_or("");
    let mut styles = String::new();
    let mut names = Vec::new();
    let mut from = 0;
    while let Some((_, b, e)) = element(auto, "style:style", from) {
        if let Some(name) = attr(e, "style:name") {
            styles.push_str(e);
            names.push(name);
        }
        from = b;
    }
    let rename = |xml: &str| {
        let mut s = xml.to_string();
        for name in &names {
            for a in ["style:name", "text:style-name", "draw:style-name", "table:style-name"] {
                s = s.replace(&format!("{a}=\"{name}\""), &format!("{a}=\"LiteHF_{name}\""));
            }
        }
        s
    };
    let mut out = n.to_string();
    let new_pages = pages(n);
    for (a, b, name) in new_pages.iter().rev() {
        let slots = with.iter().find(|(w, _)| w == name).or(if with.len() == 1 { with.first() } else { None });
        let Some((_, slots)) = slots else { continue };
        let e = &n[*a..*b];
        let slots = rename(slots);
        let put = if e.ends_with("/>") { format!("{}>{slots}</style:master-page>", &e[..e.len() - 2]) } else { e.replacen("</style:master-page>", &format!("{slots}</style:master-page>"), 1) };
        out.replace_range(*a..*b, &put);
    }
    let styles = rename(&styles);
    if let Some(p) = out.find("</office:automatic-styles>") {
        out.insert_str(p, &styles);
    } else if let Some((a, b, _)) = element(&out, "office:automatic-styles", 0) {
        out.replace_range(a..b, &format!("<office:automatic-styles>{styles}</office:automatic-styles>"));
    } else if let Some(p) = out.find("<office:master-styles") {
        out.insert_str(p, &format!("<office:automatic-styles>{styles}</office:automatic-styles>"));
    }
    declare(o, &mut out);
    Some(out.into_bytes())
}

fn attr(element: &str, name: &str) -> Option<String> {
    let head = &element[..element.find('>')?];
    let p = head.find(&format!("{name}=\""))? + name.len() + 2;
    Some(head[p..p + head[p..].find('"')?].to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(list: &[(&str, &str)]) -> Vec<u8> {
        write_package(&list.iter().map(|(n, d)| (n.to_string(), d.as_bytes().to_vec())).collect()).unwrap()
    }

    #[test]
    fn a_rewritten_package_keeps_what_did_not_change() {
        let old: BTreeMap<String, Vec<u8>> = [("b.xml", "one"), ("a.xml", "two"), ("c.xml", "three"), ("z.xml", "broken one")].map(|(n, d)| (n.to_string(), d.repeat(50).into_bytes())).into();
        let mut file = write_package(&old).unwrap();
        // One that cannot be read: its check does not match.
        let at = file.windows(5).rposition(|w| w == b"z.xml").unwrap() - 46 + 16;
        file[at] ^= 1;
        let mut p = parts(&file).unwrap();
        assert_eq!(p.len(), 3);
        p.remove("c.xml");
        p.insert("a.xml".into(), b"new".to_vec());
        p.insert("d.xml".into(), b"more".to_vec());
        let out = rewrite(&file, &p).unwrap();
        let mut zip = ZipArchive::new(Cursor::new(&out[..])).unwrap();
        assert_eq!(zip.file_names().map(String::from).collect::<BTreeSet<_>>(), ["a.xml", "b.xml", "d.xml", "z.xml"].map(String::from).into());
        assert!(zip.by_name("z.xml").unwrap().read_to_end(&mut Vec::new()).is_err());
        assert_eq!(parts(&out).unwrap(), p);
    }

    #[test]
    fn names_what_is_missing() {
        let a = package(&[("content.xml", "<a><text:p>Hello &amp; you</text:p><draw:object/><office:annotation/><text:changed-region/></a>"), ("Basic/script.xml", "<x/>")]);
        let b = package(&[("content.xml", "<a><text:p>Hello &amp; you</text:p><office:annotation/></a>")]);
        assert_eq!(lost(&a, &b, true), vec![Lost::Charts, Lost::Macros, Lost::Changes]);
        assert_eq!(lost(&a, &a, true), vec![]);
        let short = package(&[("content.xml", "<a><text:p>Hello</text:p></a>")]);
        assert!(lost(&b, &short, true).contains(&Lost::Text));
        assert!(!lost(&b, &short, false).contains(&Lost::Text));
    }

    #[test]
    fn a_shape_written_another_way_is_kept() {
        let a = package(&[("content.xml", "<a><draw:rect/><draw:ellipse/></a>")]);
        let b = package(&[("content.xml", "<a><draw:custom-shape/><draw:custom-shape/></a>")]);
        assert_eq!(lost(&a, &b, true), vec![]);
    }

    #[test]
    fn tags_in_comments_and_attributes_do_not_count() {
        let mut tags = Vec::new();
        walk(b"<?x?><!-- <draw:image/> --><a b='<c>'>t<![CDATA[<d/>]]><e/></a>", |t, _| tags.push(String::from_utf8_lossy(t).into_owned()), |_| {});
        assert_eq!(tags, ["a", "e"]);
    }

    #[test]
    fn counts_objects_the_same_way_in_both_families() {
        let odt = package(&[("mimetype", "m"), ("content.xml", "<a><draw:frame><draw:object/></draw:frame><draw:control/></a>"), ("Basic/M.xml", "<m/>")]);
        let docx = package(&[("word/document.xml", "<w:p><w:object/></w:p>"), ("word/charts/chart1.xml", "<c/>"), ("word/charts/_rels/chart1.xml.rels", "<r/>")]);
        assert_eq!(held(&odt), [(Lost::Charts, 1), (Lost::Drawings, 1), (Lost::Macros, 1), (Lost::Media, 0)]);
        assert_eq!(held(&docx).map(|h| h.1), [2, 0, 0, 0]);
        assert_eq!(held(b"plain").map(|h| h.1), [0; 4]);
    }

    #[test]
    fn a_manifest_with_another_prefix_grows() {
        let more = [("Pictures/a.png".to_string(), "image/png".to_string())];
        let s = String::from_utf8(manifest_add(b"<n:manifest xmlns:n=\"m\"><n:file-entry n:full-path=\"/\"/></n:manifest>\n", &more).unwrap()).unwrap();
        assert!(s.contains("<n:file-entry n:full-path=\"Pictures/a.png\" n:media-type=\"image/png\"/></n:manifest>"), "{s}");
        assert_eq!(manifest_add(s.as_bytes(), &more).unwrap(), s.as_bytes());
    }

    #[test]
    fn carries_macros_settings_metadata_and_headers() {
        let old_styles = "<office:document-styles xmlns:text=\"t\"><office:automatic-styles><style:style style:name=\"MP1\" style:family=\"paragraph\"/></office:automatic-styles><office:master-styles><style:master-page style:name=\"Standard\" style:page-layout-name=\"Mpm1\"><style:header><text:p text:style-name=\"MP1\">Top</text:p></style:header><style:header-first><text:p>First</text:p></style:header-first></style:master-page></office:master-styles></office:document-styles>";
        let new_styles = "<office:document-styles><office:automatic-styles/><office:master-styles><style:master-page style:name=\"Standard\" style:page-layout-name=\"pm1\"/></office:master-styles></office:document-styles>";
        let man = "<manifest:manifest><manifest:file-entry manifest:full-path=\"/\"/></manifest:manifest>";
        let old = package(&[("mimetype", "m"), ("content.xml", "<a/>"), ("Basic/M.xml", "<m/>"), ("settings.xml", "<s/>"), ("styles.xml", old_styles), ("meta.xml", "<office:meta><meta:user-defined meta:name=\"k\">v</meta:user-defined><meta:generator>x</meta:generator></office:meta>"), ("META-INF/manifest.xml", man)]);
        let new = package(&[("mimetype", "m"), ("content.xml", "<b/>"), ("styles.xml", new_styles), ("meta.xml", "<office:meta><meta:generator>y</meta:generator></office:meta>"), ("META-INF/manifest.xml", man)]);
        assert!(lost(&old, &new, true).contains(&Lost::Headers));
        let out = carry(&old, new);
        assert_eq!(lost(&old, &out, true), vec![]);
        let p = parts(&out).unwrap();
        assert_eq!(p["content.xml"], b"<b/>");
        assert!(p.contains_key("Basic/M.xml") && p.contains_key("settings.xml"));
        let s = String::from_utf8(p["styles.xml"].clone()).unwrap();
        assert!(s.contains("style:page-layout-name=\"pm1\"><style:header><text:p text:style-name=\"LiteHF_MP1\">Top"), "{s}");
        assert!(s.contains("style:name=\"LiteHF_MP1\"") && s.contains("xmlns:text=\"t\"") && s.contains("First"), "{s}");
        let m = String::from_utf8(p["META-INF/manifest.xml"].clone()).unwrap();
        assert!(m.contains("Basic/M.xml") && m.contains("settings.xml"));
        let meta = String::from_utf8(p["meta.xml"].clone()).unwrap();
        assert!(meta.contains("user-defined") && meta.contains(">y<") && !meta.contains(">x<"));
        // `mimetype` first and stored.
        assert_eq!(&out[30..38], b"mimetype");
        // A part of ours.
        let out = put_part(out, "lite/design.json", b"{}");
        assert_eq!(part(&out, "lite/design.json").unwrap(), b"{}");
    }
}
