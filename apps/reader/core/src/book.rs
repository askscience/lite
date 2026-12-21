//! Opening a book: EPUB 2/3, plain text, markdown and CBZ comics.
//!
//! A [`Book`] is the structure of one file: metadata, the reading order
//! (chapters), the table of contents and the cover. Chapter HTML is made on
//! request ([`Book::chapter_html`]): EPUB chapters are read from the archive
//! and sanitized, the other formats are converted when the book is opened.
//! Opened books are cached in memory by path and modification time
//! ([`load`]), together with their chapter texts once something needs them
//! (search, progress, the assistant).

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use crate::html::{self, Resolver};
use crate::markdown;

/// Largest single archive entry read (a chapter, an image).
const MAX_ENTRY: u64 = 64 * 1024 * 1024;
/// Largest text/markdown file opened.
const MAX_TEXT: u64 = 32 * 1024 * 1024;
/// A plain text without chapter headings is cut into parts of about this many
/// characters, at a paragraph break.
const TEXT_PART: usize = 40_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Epub,
    Txt,
    Md,
    Cbz,
    Pdf,
}

impl Format {
    pub fn from_path(path: &Path) -> Option<Format> {
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        Some(match ext.as_str() {
            "epub" => Format::Epub,
            "txt" | "text" => Format::Txt,
            "md" | "markdown" => Format::Md,
            "cbz" => Format::Cbz,
            "pdf" => Format::Pdf,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::Epub => "epub",
            Format::Txt => "txt",
            Format::Md => "md",
            Format::Cbz => "cbz",
            Format::Pdf => "pdf",
        }
    }

    pub fn parse(s: &str) -> Format {
        match s {
            "txt" => Format::Txt,
            "md" => Format::Md,
            "cbz" => Format::Cbz,
            "pdf" => Format::Pdf,
            _ => Format::Epub,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Meta {
    pub title: String,
    pub authors: Vec<String>,
    pub series: Option<String>,
    pub series_index: Option<f64>,
    pub language: String,
    pub publisher: String,
    pub description: String,
    pub identifier: String,
    pub published: String,
}

#[derive(Debug, Clone, Default)]
pub struct Chapter {
    /// Archive path of the chapter document (EPUB), or "" for converted text.
    pub href: String,
    /// Title from the table of contents (or the first heading).
    pub title: String,
    /// Converted HTML (text, markdown, comics), already safe.
    pub html: Option<String>,
    /// Stylesheets the chapter links (archive paths, EPUB only).
    pub css: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TocEntry {
    pub title: String,
    pub chapter: usize,
    pub anchor: Option<String>,
    pub level: u32,
}

#[derive(Debug, Clone)]
pub struct Book {
    pub path: PathBuf,
    pub format: Format,
    pub meta: Meta,
    pub chapters: Vec<Chapter>,
    pub toc: Vec<TocEntry>,
    /// Archive path of the cover image (EPUB, CBZ).
    pub cover: Option<String>,
    /// The EPUB package chapters and resources are read from when it is not
    /// `path` itself: a reflowed PDF's cached conversion ([`crate::reflow`]).
    pub package: Option<PathBuf>,
}

/* ── Paths inside an archive ──────────────────────────────── */

pub fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn percent_encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

/// Directory part of an archive path ("OEBPS/text/ch1.xhtml" → "OEBPS/text").
fn dir_of(path: &str) -> &str {
    path.rfind('/').map(|i| &path[..i]).unwrap_or("")
}

/// Resolve `href` (relative, percent-encoded, maybe with a fragment) against
/// the directory `base`. Returns the normalized archive path and the fragment.
pub fn resolve_href(base: &str, href: &str) -> Option<(String, Option<String>)> {
    let href = href.trim();
    if href.is_empty() {
        return Some((String::new(), None));
    }
    if href.contains("://") || href.starts_with("data:") || href.starts_with("mailto:") || href.starts_with("javascript:") {
        return None;
    }
    let (path, frag) = match href.split_once('#') {
        Some((p, f)) => (p, Some(percent_decode(f)).filter(|f| !f.is_empty())),
        None => (href, None),
    };
    let path = path.split('?').next().unwrap_or("");
    if path.is_empty() {
        return Some((String::new(), frag));
    }
    let path = percent_decode(path);
    let joined = if let Some(abs) = path.strip_prefix('/') { abs.to_string() } else if base.is_empty() { path } else { format!("{base}/{path}") };
    let mut parts: Vec<&str> = Vec::new();
    for seg in joined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            s => parts.push(s),
        }
    }
    Some((parts.join("/"), frag))
}

/* ── Archive access ───────────────────────────────────────── */

pub struct Archive {
    zip: zip::ZipArchive<std::fs::File>,
    /// Lowercased name → real name, for books whose hrefs differ in case.
    names: HashMap<String, String>,
}

impl Archive {
    pub fn open(path: &Path) -> Result<Archive, String> {
        let file = std::fs::File::open(path).map_err(|e| format!("cannot open {}: {e}", path.display()))?;
        let zip = zip::ZipArchive::new(file).map_err(|e| format!("not a valid archive: {e}"))?;
        let names = zip.file_names().map(|n| (n.to_lowercase(), n.to_string())).collect();
        Ok(Archive { zip, names })
    }

    pub fn names(&self) -> Vec<String> {
        self.names.values().cloned().collect()
    }

    fn real_name(&self, name: &str) -> Option<String> {
        if self.names.values().any(|n| n == name) {
            return Some(name.to_string());
        }
        self.names.get(&name.to_lowercase()).cloned()
    }

    pub fn has(&self, name: &str) -> bool {
        self.real_name(name).is_some()
    }

    pub fn bytes(&mut self, name: &str) -> Result<Vec<u8>, String> {
        let real = self.real_name(name).ok_or_else(|| format!("{name} is not in the book"))?;
        let entry = self.zip.by_name(&real).map_err(|e| format!("{name}: {e}"))?;
        if entry.size() > MAX_ENTRY {
            return Err(format!("{name} is too large"));
        }
        let mut out = Vec::with_capacity(entry.size() as usize);
        entry.take(MAX_ENTRY + 1).read_to_end(&mut out).map_err(|e| format!("{name}: {e}"))?;
        if out.len() as u64 > MAX_ENTRY {
            return Err(format!("{name} is too large"));
        }
        Ok(out)
    }

    pub fn text(&mut self, name: &str) -> Result<String, String> {
        Ok(decode_text(&self.bytes(name)?))
    }
}

/// Bytes to text: UTF-8 (BOM dropped), UTF-16 with a BOM, else Latin-1.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if bytes.len() >= 2 && (bytes[..2] == [0xFF, 0xFE] || bytes[..2] == [0xFE, 0xFF]) {
        let le = bytes[0] == 0xFF;
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| if le { u16::from_le_bytes(*c) } else { u16::from_be_bytes(*c) })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

pub fn mime_for(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "avif" => "image/avif",
        "css" => "text/css",
        _ => "application/octet-stream",
    }
}

pub fn is_image(name: &str) -> bool {
    matches!(mime_for(name), m if m.starts_with("image/"))
}

/* ── XML helpers ──────────────────────────────────────────── */

fn parse_xml(text: &str) -> Result<roxmltree::Document<'_>, String> {
    roxmltree::Document::parse_with_options(text, roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() })
        .map_err(|e| format!("invalid XML: {e}"))
}

fn local(node: &roxmltree::Node<'_, '_>) -> String {
    node.tag_name().name().to_ascii_lowercase()
}

fn attr<'a>(node: &roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes().find(|a| a.name().eq_ignore_ascii_case(name)).map(|a| a.value())
}

fn node_text(node: &roxmltree::Node<'_, '_>) -> String {
    let s: String = node.descendants().filter(|n| n.is_text()).map(|n| n.text().unwrap_or("")).collect();
    html::collapse(&s)
}

/* ── EPUB ─────────────────────────────────────────────────── */

struct Item {
    href: String,
    media: String,
    props: String,
}

fn open_epub(path: &Path) -> Result<Book, String> {
    let mut ar = Archive::open(path)?;
    let container = ar.text("META-INF/container.xml").map_err(|_| "not an EPUB (no META-INF/container.xml)".to_string())?;
    let opf_path = {
        let doc = parse_xml(&container)?;
        doc.descendants()
            .find(|n| local(n) == "rootfile")
            .and_then(|n| attr(&n, "full-path").map(str::to_string))
            .ok_or("the EPUB names no package document")?
    };
    let opf_text = html::xmlify(&ar.text(&opf_path)?);
    let doc = parse_xml(&opf_text)?;
    let opf_dir = dir_of(&opf_path).to_string();

    // Manifest.
    let mut items: HashMap<String, Item> = HashMap::new();
    for n in doc.descendants().filter(|n| local(n) == "item") {
        let (Some(id), Some(href)) = (attr(&n, "id"), attr(&n, "href")) else { continue };
        let Some((full, _)) = resolve_href(&opf_dir, href) else { continue };
        items.insert(
            id.to_string(),
            Item { href: full, media: attr(&n, "media-type").unwrap_or("").to_string(), props: attr(&n, "properties").unwrap_or("").to_string() },
        );
    }

    // Metadata.
    let mut meta = Meta::default();
    let mut collections: HashMap<String, String> = HashMap::new();
    let mut positions: HashMap<String, f64> = HashMap::new();
    let mut cover_id: Option<String> = None;
    let mut creators: Vec<(String, bool)> = Vec::new();
    for n in doc.descendants().filter(|n| n.is_element()) {
        let name = local(&n);
        let ns_dc = n.tag_name().namespace().map(|s| s.contains("purl.org/dc")).unwrap_or(false);
        match name.as_str() {
            "title" if ns_dc && meta.title.is_empty() => meta.title = node_text(&n),
            "creator" if ns_dc => {
                let role = attr(&n, "role").unwrap_or("aut");
                let t = node_text(&n);
                if !t.is_empty() {
                    creators.push((t, role == "aut"));
                }
            }
            "language" if ns_dc && meta.language.is_empty() => meta.language = node_text(&n),
            "publisher" if ns_dc && meta.publisher.is_empty() => meta.publisher = node_text(&n),
            "description" if ns_dc && meta.description.is_empty() => meta.description = html::strip_tags(&node_text(&n)),
            "identifier" if ns_dc && meta.identifier.is_empty() => meta.identifier = node_text(&n),
            "date" if ns_dc && meta.published.is_empty() => meta.published = node_text(&n),
            "meta" => {
                let content = attr(&n, "content").unwrap_or("");
                match (attr(&n, "name"), attr(&n, "property")) {
                    (Some("cover"), _) => cover_id = Some(content.to_string()),
                    (Some("calibre:series"), _) if !content.is_empty() => meta.series = Some(content.to_string()),
                    (Some("calibre:series_index"), _) => meta.series_index = content.parse().ok(),
                    (_, Some("belongs-to-collection")) => {
                        let id = attr(&n, "id").unwrap_or("").to_string();
                        collections.insert(id, node_text(&n));
                    }
                    (_, Some("group-position")) => {
                        if let Some(r) = attr(&n, "refines") {
                            if let Ok(v) = node_text(&n).parse() {
                                positions.insert(r.trim_start_matches('#').to_string(), v);
                            }
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    let authors: Vec<String> = creators.iter().filter(|(_, a)| *a).map(|(t, _)| t.clone()).collect();
    meta.authors = if authors.is_empty() { creators.into_iter().map(|(t, _)| t).take(3).collect() } else { authors };
    if meta.series.is_none() {
        if let Some((id, name)) = collections.into_iter().find(|(_, n)| !n.is_empty()) {
            meta.series = Some(name);
            meta.series_index = positions.get(&id).copied();
        }
    }
    if meta.title.is_empty() {
        meta.title = title_from_path(path);
    }
    meta.published = meta.published.chars().take(10).collect();

    // Spine.
    let spine = doc.descendants().find(|n| local(n) == "spine");
    let ncx_id = spine.and_then(|s| attr(&s, "toc")).map(str::to_string);
    let mut chapters: Vec<Chapter> = Vec::new();
    if let Some(spine) = spine {
        for r in spine.children().filter(|n| local(n) == "itemref") {
            let Some(item) = attr(&r, "idref").and_then(|id| items.get(id)) else { continue };
            if !(item.media.contains("html") || item.media.contains("xml") || item.href.ends_with("html") || item.href.ends_with(".htm")) {
                continue;
            }
            if !ar.has(&item.href) {
                continue;
            }
            chapters.push(Chapter { href: item.href.clone(), ..Default::default() });
        }
    }
    if chapters.is_empty() {
        return Err("the EPUB has no readable chapters".into());
    }

    // Cover.
    let mut cover = items.values().find(|i| i.props.split_whitespace().any(|p| p == "cover-image")).map(|i| i.href.clone());
    if cover.is_none() {
        cover = cover_id.as_ref().and_then(|id| items.get(id)).filter(|i| is_image(&i.href)).map(|i| i.href.clone());
    }
    if cover.is_none() {
        cover = items
            .iter()
            .filter(|(id, i)| is_image(&i.href) && (id.to_lowercase().contains("cover") || i.href.to_lowercase().contains("cover")))
            .map(|(_, i)| i.href.clone())
            .min_by_key(|h| h.len());
    }
    if cover.is_none() {
        // The first picture of the first chapter (a cover page).
        if let Ok(text) = ar.text(&chapters[0].href) {
            let dir = dir_of(&chapters[0].href).to_string();
            for t in html::tokenize(&text) {
                if let html::Token::Start { name, attrs, .. } = t {
                    if name == "img" || name == "image" {
                        if let Some(h) = attrs.iter().find(|(k, _)| k == "src" || k == "xlink:href" || k == "href").map(|(_, v)| v.clone()) {
                            if let Some((p, _)) = resolve_href(&dir, &h) {
                                if ar.has(&p) {
                                    cover = Some(p);
                                }
                            }
                        }
                        break;
                    }
                }
            }
        }
    }

    let index: HashMap<String, usize> = chapters.iter().enumerate().map(|(i, c)| (c.href.clone(), i)).collect();

    // Table of contents: EPUB 3 nav, else NCX.
    let mut toc = Vec::new();
    if let Some(nav) = items.values().find(|i| i.props.split_whitespace().any(|p| p == "nav")) {
        if let Ok(text) = ar.text(&nav.href) {
            toc = parse_nav(&text, dir_of(&nav.href), &index);
        }
    }
    if toc.is_empty() {
        let ncx = ncx_id.as_ref().and_then(|id| items.get(id)).or_else(|| items.values().find(|i| i.media.contains("dtbncx")));
        if let Some(ncx) = ncx {
            if let Ok(text) = ar.text(&ncx.href) {
                toc = parse_ncx(&text, dir_of(&ncx.href), &index);
            }
        }
    }

    // Chapter titles: the first TOC entry pointing into each chapter.
    for e in &toc {
        if let Some(c) = chapters.get_mut(e.chapter) {
            if c.title.is_empty() {
                c.title = e.title.clone();
            }
        }
    }
    // Chapters without a TOC entry inherit the previous title.
    let mut last = String::new();
    for c in chapters.iter_mut() {
        if c.title.is_empty() {
            c.title = last.clone();
        } else {
            last = c.title.clone();
        }
    }

    // Stylesheets linked by each chapter.
    for c in chapters.iter_mut() {
        if let Ok(text) = ar.text(&c.href) {
            let dir = dir_of(&c.href).to_string();
            for t in html::tokenize(&text) {
                match t {
                    html::Token::Start { name, attrs, .. } if name == "link" => {
                        let rel = attrs.iter().find(|(k, _)| k == "rel").map(|(_, v)| v.to_lowercase()).unwrap_or_default();
                        let href = attrs.iter().find(|(k, _)| k == "href").map(|(_, v)| v.clone()).unwrap_or_default();
                        if rel.contains("stylesheet") {
                            if let Some((p, _)) = resolve_href(&dir, &href) {
                                if ar.has(&p) && !c.css.contains(&p) {
                                    c.css.push(p);
                                }
                            }
                        }
                    }
                    html::Token::Start { name, .. } if name == "body" => break,
                    _ => {}
                }
            }
        }
    }

    Ok(Book { path: path.to_path_buf(), format: Format::Epub, meta, chapters, toc, cover, package: None })
}

fn toc_target(dir: &str, href: &str, index: &HashMap<String, usize>) -> Option<(usize, Option<String>)> {
    let (p, frag) = resolve_href(dir, href)?;
    let i = index.get(&p).copied().or_else(|| index.iter().find(|(k, _)| k.eq_ignore_ascii_case(&p)).map(|(_, v)| *v))?;
    Some((i, frag))
}

fn parse_nav(text: &str, dir: &str, index: &HashMap<String, usize>) -> Vec<TocEntry> {
    let text = html::xmlify(text);
    let Ok(doc) = parse_xml(&text) else { return Vec::new() };
    let navs: Vec<_> = doc.descendants().filter(|n| local(n) == "nav").collect();
    let nav = navs
        .iter()
        .find(|n| n.attributes().any(|a| a.name() == "type" && a.value().split_whitespace().any(|v| v == "toc")))
        .or_else(|| navs.first());
    let Some(nav) = nav else { return Vec::new() };
    let Some(ol) = nav.children().find(|n| local(n) == "ol") else { return Vec::new() };
    let mut out = Vec::new();
    walk_nav_ol(&ol, 0, dir, index, &mut out);
    out
}

fn walk_nav_ol(ol: &roxmltree::Node<'_, '_>, level: u32, dir: &str, index: &HashMap<String, usize>, out: &mut Vec<TocEntry>) {
    for li in ol.children().filter(|n| local(n) == "li") {
        let label = li.children().find(|n| matches!(local(n).as_str(), "a" | "span"));
        if let Some(a) = label {
            let title = node_text(&a);
            let target = attr(&a, "href").and_then(|h| toc_target(dir, h, index));
            if let (false, Some((chapter, anchor))) = (title.is_empty(), target) {
                out.push(TocEntry { title, chapter, anchor, level });
            }
        }
        if let Some(sub) = li.children().find(|n| local(n) == "ol") {
            walk_nav_ol(&sub, level + 1, dir, index, out);
        }
    }
}

fn parse_ncx(text: &str, dir: &str, index: &HashMap<String, usize>) -> Vec<TocEntry> {
    let text = html::xmlify(text);
    let Ok(doc) = parse_xml(&text) else { return Vec::new() };
    let Some(map) = doc.descendants().find(|n| local(n) == "navmap") else { return Vec::new() };
    let mut out = Vec::new();
    walk_ncx(&map, 0, dir, index, &mut out);
    out
}

fn walk_ncx(parent: &roxmltree::Node<'_, '_>, level: u32, dir: &str, index: &HashMap<String, usize>, out: &mut Vec<TocEntry>) {
    for p in parent.children().filter(|n| local(n) == "navpoint") {
        let title = p.children().find(|n| local(n) == "navlabel").map(|n| node_text(&n)).unwrap_or_default();
        let src = p.children().find(|n| local(n) == "content").and_then(|n| attr(&n, "src"));
        if let (false, Some((chapter, anchor))) = (title.is_empty(), src.and_then(|s| toc_target(dir, s, index))) {
            out.push(TocEntry { title, chapter, anchor, level });
        }
        walk_ncx(&p, level + 1, dir, index, out);
    }
}

/* ── Plain text ───────────────────────────────────────────── */

pub fn title_from_path(path: &Path) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("Book");
    let s = stem.replace(['_'], " ");
    html::collapse(&s)
}

fn read_capped(path: &Path) -> Result<Vec<u8>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if meta.len() > MAX_TEXT {
        return Err("the file is too large to open as a book".into());
    }
    std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Is this line a chapter heading of a plain text ("Chapter 3", "CAPITOLO
/// II", "PART ONE")?
fn is_text_heading(line: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || t.chars().count() > 60 {
        return false;
    }
    let lower = t.to_lowercase();
    const WORDS: &[&str] = &["chapter", "capitolo", "chapitre", "kapitel", "capítulo", "capitulo", "part ", "parte ", "book ", "libro ", "prologue", "epilogue", "prologo", "epilogo"];
    if WORDS.iter().any(|w| lower.starts_with(w)) {
        let first = lower.split_whitespace().next().unwrap_or("");
        let rest = lower[first.len()..].trim();
        return rest.chars().count() < 40;
    }
    false
}

fn text_paragraphs_html(text: &str) -> String {
    let mut out = String::new();
    for para in text.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
        // Hard-wrapped lines (Project Gutenberg) join into one paragraph;
        // short indented lines (verse) keep their breaks.
        let lines: Vec<&str> = para.lines().collect();
        let verse = lines.len() >= 3 && lines.iter().all(|l| l.trim().chars().count() < 45);
        out.push_str("<p>");
        for (i, l) in lines.iter().enumerate() {
            if i > 0 {
                out.push_str(if verse { "<br>" } else { " " });
            }
            out.push_str(&html::escape_text(l.trim()));
        }
        out.push_str("</p>\n");
    }
    out
}

/// Cut a long text without headings into parts at paragraph breaks.
fn split_parts(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    for para in text.split("\n\n") {
        if cur.len() > TEXT_PART {
            parts.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push_str("\n\n");
        }
        cur.push_str(para);
    }
    if !cur.trim().is_empty() || parts.is_empty() {
        parts.push(cur);
    }
    parts
}

fn open_txt(path: &Path) -> Result<Book, String> {
    let text = decode_text(&read_capped(path)?).replace("\r\n", "\n").replace('\r', "\n");
    let mut meta = Meta { title: title_from_path(path), ..Default::default() };
    // Project Gutenberg header lines.
    for line in text.lines().take(80) {
        if let Some(v) = line.strip_prefix("Title:") {
            meta.title = v.trim().to_string();
        } else if let Some(v) = line.strip_prefix("Author:") {
            meta.authors = vec![v.trim().to_string()];
        } else if let Some(v) = line.strip_prefix("Language:") {
            meta.language = v.trim().to_lowercase().chars().take(2).collect();
        }
    }
    let lines: Vec<&str> = text.lines().collect();
    let heads: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(i, l)| {
            is_text_heading(l) && (*i == 0 || lines[i - 1].trim().is_empty()) && lines.get(i + 1).map(|n| n.trim().is_empty()).unwrap_or(true)
        })
        .map(|(i, _)| i)
        .collect();
    let mut chapters = Vec::new();
    let mut toc = Vec::new();
    if heads.len() >= 2 {
        let mut bounds = heads.clone();
        if bounds[0] > 0 {
            bounds.insert(0, 0);
        }
        bounds.push(lines.len());
        for w in bounds.windows(2) {
            let body = lines[w[0]..w[1]].join("\n");
            let is_head = heads.contains(&w[0]);
            let title = if is_head { lines[w[0]].trim().to_string() } else { String::new() };
            let mut html_out = String::new();
            let rest = if is_head {
                html_out.push_str(&format!("<h2>{}</h2>\n", html::escape_text(&title)));
                lines[w[0] + 1..w[1]].join("\n")
            } else {
                body
            };
            html_out.push_str(&text_paragraphs_html(&rest));
            if is_head {
                toc.push(TocEntry { title: title.clone(), chapter: chapters.len(), anchor: None, level: 0 });
            }
            chapters.push(Chapter { title, html: Some(html_out), ..Default::default() });
        }
    } else {
        let parts = split_parts(&text);
        let n = parts.len();
        for (i, p) in parts.into_iter().enumerate() {
            let title = if n > 1 { format!("{} {}", meta.title, i + 1) } else { meta.title.clone() };
            chapters.push(Chapter { title, html: Some(text_paragraphs_html(&p)), ..Default::default() });
        }
    }
    Ok(Book { path: path.to_path_buf(), format: Format::Txt, meta, chapters, toc, cover: None, package: None })
}

fn open_md(path: &Path) -> Result<Book, String> {
    let text = decode_text(&read_capped(path)?).replace("\r\n", "\n");
    let doc = markdown::split(&text);
    let mut meta = Meta { title: doc.title.clone().unwrap_or_else(|| title_from_path(path)), ..Default::default() };
    if let Some(a) = doc.author.clone() {
        meta.authors = vec![a];
    }
    let mut chapters = Vec::new();
    let mut toc = Vec::new();
    for (i, part) in doc.parts.iter().enumerate() {
        let html_out = markdown::render(&part.body, &|src| {
            resolve_href("", src).filter(|(p, _)| !p.is_empty() && is_image(p)).map(|(p, _)| p)
        });
        let title = part.title.clone().unwrap_or_else(|| if doc.parts.len() > 1 { format!("{} {}", meta.title, i + 1) } else { meta.title.clone() });
        if part.title.is_some() {
            toc.push(TocEntry { title: title.clone(), chapter: i, anchor: None, level: 0 });
        }
        chapters.push(Chapter { title, html: Some(html_out), ..Default::default() });
    }
    Ok(Book { path: path.to_path_buf(), format: Format::Md, meta, chapters, toc, cover: None, package: None })
}

/// Natural order: "page2" before "page10".
fn natural_key(s: &str) -> Vec<(u8, u64, String)> {
    let mut out = Vec::new();
    let mut num = String::new();
    let mut txt = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_digit() {
            if !txt.is_empty() {
                out.push((1, 0, std::mem::take(&mut txt)));
            }
            num.push(c);
        } else {
            if !num.is_empty() {
                out.push((0, num.parse().unwrap_or(u64::MAX), String::new()));
                num.clear();
            }
            txt.push(c);
        }
    }
    if !num.is_empty() {
        out.push((0, num.parse().unwrap_or(u64::MAX), String::new()));
    }
    if !txt.is_empty() {
        out.push((1, 0, txt));
    }
    out
}

fn open_cbz(path: &Path) -> Result<Book, String> {
    let mut ar = Archive::open(path)?;
    let mut pages: Vec<String> = ar
        .names()
        .into_iter()
        .filter(|n| is_image(n) && !n.ends_with('/') && !n.starts_with("__MACOSX") && !n.rsplit('/').next().unwrap_or("").starts_with('.'))
        .collect();
    pages.sort_by_key(|a| natural_key(a));
    if pages.is_empty() {
        return Err("the comic has no pages".into());
    }
    let mut meta = Meta { title: title_from_path(path), ..Default::default() };
    if let Ok(info) = ar.text("ComicInfo.xml") {
        if let Ok(doc) = parse_xml(&html::xmlify(&info)) {
            let get = |tag: &str| doc.descendants().find(|n| local(n) == tag).map(|n| node_text(&n)).filter(|s| !s.is_empty());
            if let Some(t) = get("title") {
                meta.title = t;
            }
            if let Some(s) = get("series") {
                meta.series = Some(s);
                meta.series_index = get("number").and_then(|n| n.parse().ok());
            }
            if let Some(w) = get("writer") {
                meta.authors = w.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            }
            meta.language = get("languageiso").unwrap_or_default();
            meta.publisher = get("publisher").unwrap_or_default();
            meta.description = get("summary").unwrap_or_default();
        }
    }
    let chapters = pages
        .iter()
        .enumerate()
        .map(|(i, p)| Chapter { href: p.clone(), title: format!("{}", i + 1), html: None, css: Vec::new() })
        .collect();
    Ok(Book { path: path.to_path_buf(), format: Format::Cbz, meta, chapters, toc: Vec::new(), cover: pages.first().cloned(), package: None })
}

/// Parse a book file.
pub fn open(path: &Path) -> Result<Book, String> {
    match Format::from_path(path) {
        Some(Format::Epub) => open_epub(path),
        Some(Format::Txt) => open_txt(path),
        Some(Format::Md) => open_md(path),
        Some(Format::Cbz) => open_cbz(path),
        Some(Format::Pdf) => {
            // A PDF read in the Reader is its reflowed conversion, when made.
            if let Some(pkg) = crate::reflow::cached_package(path) {
                if let Ok(mut b) = open_epub(&pkg) {
                    b.path = path.to_path_buf();
                    b.format = Format::Pdf;
                    if b.meta.title.trim().is_empty() || b.meta.title == title_from_path(&pkg) {
                        b.meta.title = title_from_path(path);
                    }
                    b.package = Some(pkg);
                    return Ok(b);
                }
            }
            Ok(Book {
                path: path.to_path_buf(),
                format: Format::Pdf,
                meta: Meta { title: title_from_path(path), ..Default::default() },
                chapters: Vec::new(),
                toc: Vec::new(),
                cover: None,
                package: None,
            })
        }
        None => Err("not a book format the reader opens (EPUB, TXT, MD, CBZ)".into()),
    }
}

/* ── Chapters and resources ───────────────────────────────── */

/// Where a book's resources are served.
pub fn resource_url(book_id: &str, archive_path: &str) -> String {
    format!("/api/reader/books/{book_id}/res?p={}", percent_encode(archive_path))
}

struct ChapterResolver<'a> {
    book: &'a Book,
    book_id: &'a str,
    dir: String,
    index: usize,
    exists: &'a dyn Fn(&str) -> bool,
}

impl Resolver for ChapterResolver<'_> {
    fn image(&self, href: &str) -> Option<String> {
        let (p, _) = resolve_href(&self.dir, href)?;
        if p.is_empty() || !(self.exists)(&p) {
            return None;
        }
        Some(resource_url(self.book_id, &p))
    }

    fn link(&self, href: &str) -> Option<(usize, Option<String>)> {
        let (p, frag) = resolve_href(&self.dir, href)?;
        if p.is_empty() {
            // A fragment in the same document.
            return Some((self.index, frag));
        }
        let i = self.book.chapters.iter().position(|c| c.href == p || c.href.eq_ignore_ascii_case(&p))?;
        Some((i, frag))
    }
}

impl Book {
    /// The archive chapters and resources come from.
    pub fn archive_path(&self) -> &Path {
        self.package.as_deref().unwrap_or(&self.path)
    }

    /// A PDF shown through its reflowed conversion.
    pub fn is_reflowed(&self) -> bool {
        self.format == Format::Pdf && self.package.is_some()
    }

    pub fn title_or_file(&self) -> String {
        if self.meta.title.trim().is_empty() { title_from_path(&self.path) } else { self.meta.title.clone() }
    }

    /// The chapter's sanitized HTML.
    pub fn chapter_html(&self, index: usize, book_id: &str) -> Result<String, String> {
        let ch = self.chapters.get(index).ok_or("no such chapter")?;
        if self.format == Format::Cbz {
            return Ok(format!(
                "<figure class=\"reader-comic\"><img src=\"{}\" alt=\"{}\"></figure>",
                html::escape_attr(&resource_url(book_id, &ch.href)),
                html::escape_attr(&ch.title)
            ));
        }
        if let Some(h) = &ch.html {
            if self.format == Format::Md {
                // Markdown images point at files next to the document.
                return Ok(h.replace("data-md-src=\"", &format!("src=\"/api/reader/books/{book_id}/res?p=")));
            }
            return Ok(h.clone());
        }
        let mut ar = Archive::open(self.archive_path())?;
        let text = ar.text(&ch.href)?;
        let names: std::collections::HashSet<String> = ar.names().into_iter().map(|n| n.to_lowercase()).collect();
        let exists = move |p: &str| names.contains(&p.to_lowercase());
        let res = ChapterResolver { book: self, book_id, dir: dir_of(&ch.href).to_string(), index, exists: &exists };
        Ok(html::sanitize(&text, &res))
    }

    /// A resource of the book: an archive entry (EPUB, CBZ) or a picture next
    /// to a markdown document.
    pub fn resource(&self, path: &str) -> Result<(String, Vec<u8>), String> {
        match self.format {
            Format::Epub | Format::Cbz | Format::Pdf if self.format != Format::Pdf || self.package.is_some() => {
                let mut ar = Archive::open(self.archive_path())?;
                let bytes = ar.bytes(path)?;
                if path.to_ascii_lowercase().ends_with(".css") {
                    return Ok(("text/css; charset=utf-8".into(), crate::css::sanitize_css(&decode_text(&bytes)).into_bytes()));
                }
                if !is_image(path) {
                    return Err("only pictures and stylesheets are served".into());
                }
                Ok((mime_for(path).into(), bytes))
            }
            Format::Md => {
                let (rel, _) = resolve_href("", path).ok_or("bad path")?;
                if rel.is_empty() || !is_image(&rel) {
                    return Err("only pictures are served".into());
                }
                let dir = self.path.parent().ok_or("no folder")?;
                let full = dir.join(&rel);
                let bytes = std::fs::read(&full).map_err(|e| format!("{rel}: {e}"))?;
                Ok((mime_for(&rel).into(), bytes))
            }
            _ => Err("this book has no resources".into()),
        }
    }

    /// The cover image bytes, if the book has one.
    pub fn cover_bytes(&self) -> Option<(String, Vec<u8>)> {
        let c = self.cover.as_ref()?;
        let mut ar = Archive::open(self.archive_path()).ok()?;
        let bytes = ar.bytes(c).ok()?;
        Some((mime_for(c).to_string(), bytes))
    }
}

/* ── Cache ────────────────────────────────────────────────── */

/// A parsed book and, once computed, the text of every chapter.
pub struct Loaded {
    pub book: Book,
    texts: OnceLock<Vec<ChapterText>>,
}

#[derive(Debug, Clone, Default)]
pub struct ChapterText {
    /// `textContent` of the chapter: locations are offsets in this (chars).
    pub flat: String,
    /// Readable text for the assistant.
    pub readable: String,
    /// `flat` length in characters.
    pub len: usize,
    pub words: usize,
}

impl Loaded {
    /// Every chapter's text (computed on first use).
    pub fn texts(&self, book_id: &str) -> &Vec<ChapterText> {
        self.texts.get_or_init(|| {
            (0..self.book.chapters.len())
                .map(|i| {
                    let h = if self.book.format == Format::Cbz { String::new() } else { self.book.chapter_html(i, book_id).unwrap_or_default() };
                    let flat = html::flat_text(&h);
                    let readable = html::readable_text(&h);
                    ChapterText { len: flat.chars().count(), words: readable.split_whitespace().count(), flat, readable }
                })
                .collect()
        })
    }

    /// Fraction of the whole book read at `(chapter, fraction in chapter)`,
    /// weighting chapters by their length.
    pub fn progress(&self, book_id: &str, chapter: usize, fraction: f64) -> f64 {
        let n = self.book.chapters.len();
        if n == 0 {
            return 0.0;
        }
        let fraction = fraction.clamp(0.0, 1.0);
        if self.book.format == Format::Cbz {
            return ((chapter as f64 + fraction) / n as f64).clamp(0.0, 1.0);
        }
        let texts = self.texts(book_id);
        let total: usize = texts.iter().map(|t| t.len.max(1)).sum();
        let before: usize = texts.iter().take(chapter.min(n)).map(|t| t.len.max(1)).sum();
        let here = texts.get(chapter).map(|t| t.len.max(1)).unwrap_or(0) as f64 * fraction;
        ((before as f64 + here) / total as f64).clamp(0.0, 1.0)
    }

    /// The inverse: `(chapter, fraction)` for a fraction of the book.
    pub fn locate(&self, book_id: &str, progress: f64) -> (usize, f64) {
        let n = self.book.chapters.len();
        if n == 0 {
            return (0, 0.0);
        }
        let p = progress.clamp(0.0, 1.0);
        if self.book.format == Format::Cbz {
            let page = ((p * n as f64) as usize).min(n - 1);
            return (page, 0.0);
        }
        let texts = self.texts(book_id);
        let total: f64 = texts.iter().map(|t| t.len.max(1) as f64).sum();
        let mut target = p * total;
        for (i, t) in texts.iter().enumerate() {
            let l = t.len.max(1) as f64;
            if target < l || i == n - 1 {
                return (i, (target / l).clamp(0.0, 1.0));
            }
            target -= l;
        }
        (n - 1, 1.0)
    }
}

type CacheEntry = (PathBuf, Option<SystemTime>, Arc<Loaded>);

fn cache() -> &'static Mutex<Vec<CacheEntry>> {
    static C: OnceLock<Mutex<Vec<CacheEntry>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(Vec::new()))
}

const CACHE_SIZE: usize = 6;

/// Drop a parsed book from the cache (its reflowed conversion appeared).
pub fn forget(path: &Path) {
    cache().lock().unwrap_or_else(|e| e.into_inner()).retain(|(p, _, _)| p != path);
}

/// The parsed book at `path`, from the cache when the file did not change.
pub fn load(path: &Path) -> Result<Arc<Loaded>, String> {
    let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
    {
        let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(pos) = c.iter().position(|(p, m, _)| p == path && *m == mtime) {
            let entry = c.remove(pos);
            let loaded = entry.2.clone();
            c.push(entry);
            return Ok(loaded);
        }
    }
    let book = open(path)?;
    let loaded = Arc::new(Loaded { book, texts: OnceLock::new() });
    let mut c = cache().lock().unwrap_or_else(|e| e.into_inner());
    c.retain(|(p, _, _)| p != path);
    c.push((path.to_path_buf(), mtime, loaded.clone()));
    while c.len() > CACHE_SIZE {
        c.remove(0);
    }
    Ok(loaded)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Write;

    /// Write a small EPUB 3 (nav + NCX) into `dir` and return its path.
    pub fn sample_epub(dir: &Path, name: &str) -> PathBuf {
        let path = dir.join(name);
        let f = std::fs::File::create(&path).unwrap();
        let mut z = zip::ZipWriter::new(f);
        let o = zip::write::FileOptions::default();
        let files: Vec<(&str, String)> = vec![
            ("mimetype", "application/epub+zip".into()),
            ("META-INF/container.xml", r#"<?xml version="1.0"?><container xmlns="urn:oasis:names:tc:opendocument:xmlns:container" version="1.0"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#.into()),
            ("OEBPS/content.opf", r##"<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id">
<metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
<dc:title>The Test Book</dc:title><dc:creator>Ada Writer</dc:creator><dc:language>en</dc:language>
<dc:identifier id="id">urn:test:1</dc:identifier><dc:description>&lt;p&gt;A &lt;b&gt;fine&lt;/b&gt; book.&lt;/p&gt;</dc:description>
<meta property="belongs-to-collection" id="c1">Tests</meta><meta refines="#c1" property="group-position">2</meta>
</metadata>
<manifest>
<item id="nav" href="nav.xhtml" media-type="application/xhtml+xml" properties="nav"/>
<item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/>
<item id="c1" href="text/ch1.xhtml" media-type="application/xhtml+xml"/>
<item id="c2" href="text/ch%202.xhtml" media-type="application/xhtml+xml"/>
<item id="css" href="style.css" media-type="text/css"/>
<item id="cov" href="img/cover.png" media-type="image/png" properties="cover-image"/>
</manifest>
<spine toc="ncx"><itemref idref="c1"/><itemref idref="c2"/></spine>
</package>"##.into()),
            ("OEBPS/nav.xhtml", r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="text/ch1.xhtml">One&nbsp;Start</a></li><li><a href="text/ch%202.xhtml#s2">Two</a><ol><li><a href="text/ch%202.xhtml#deep">Deep</a></li></ol></li></ol></nav></body></html>"#.into()),
            ("OEBPS/toc.ncx", r#"<?xml version="1.0"?><ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><navMap><navPoint id="a"><navLabel><text>NCX One</text></navLabel><content src="text/ch1.xhtml"/></navPoint></navMap></ncx>"#.into()),
            ("OEBPS/text/ch1.xhtml", r#"<?xml version="1.0"?><html xmlns="http://www.w3.org/1999/xhtml"><head><link rel="stylesheet" href="../style.css"/><script>bad()</script></head><body><h1>Chapter One</h1><p>It was a dark and stormy night.</p><p><img src="../img/cover.png" alt="pic"/> <a href="ch%202.xhtml#deep">jump</a></p></body></html>"#.into()),
            ("OEBPS/text/ch 2.xhtml", r#"<html><body><h1 id="s2">Chapter Two</h1><p id="deep">The storm went on. The night was long.</p></body></html>"#.into()),
            ("OEBPS/style.css", "body{color:red;margin:0} p{text-indent:1em}".into()),
            ("OEBPS/img/cover.png", "PNGDATA".into()),
        ];
        for (n, body) in files {
            z.start_file(n, o).unwrap();
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        path
    }

    #[test]
    fn href_resolution() {
        assert_eq!(resolve_href("OEBPS/text", "../img/a%20b.png#x"), Some(("OEBPS/img/a b.png".into(), Some("x".into()))));
        assert_eq!(resolve_href("", "a.xhtml"), Some(("a.xhtml".into(), None)));
        assert_eq!(resolve_href("a", "../../x"), None);
        assert_eq!(resolve_href("a", "https://x"), None);
        assert_eq!(resolve_href("a", "#f"), Some(("".into(), Some("f".into()))));
    }

    #[test]
    fn epub_is_parsed() {
        let dir = tempfile::tempdir().unwrap();
        let p = sample_epub(dir.path(), "t.epub");
        let b = open(&p).unwrap();
        assert_eq!(b.meta.title, "The Test Book");
        assert_eq!(b.meta.authors, vec!["Ada Writer"]);
        assert_eq!(b.meta.series.as_deref(), Some("Tests"));
        assert_eq!(b.meta.series_index, Some(2.0));
        assert_eq!(b.meta.description, "A fine book.");
        assert_eq!(b.chapters.len(), 2);
        assert_eq!(b.chapters[1].href, "OEBPS/text/ch 2.xhtml");
        assert_eq!(b.cover.as_deref(), Some("OEBPS/img/cover.png"));
        assert_eq!(b.toc.len(), 3, "{:?}", b.toc);
        assert_eq!(b.toc[0].title, "One Start");
        assert_eq!(b.toc[2], TocEntry { title: "Deep".into(), chapter: 1, anchor: Some("deep".into()), level: 1 });
        assert_eq!(b.chapters[0].css, vec!["OEBPS/style.css"]);
        let h = b.chapter_html(0, "B1").unwrap();
        assert!(!h.contains("bad()"));
        assert!(h.contains(r#"src="/api/reader/books/B1/res?p=OEBPS/img/cover.png""#), "{h}");
        assert!(h.contains(r#"data-chapter="1" data-anchor="rd-deep""#), "{h}");
        let (mime, css) = b.resource("OEBPS/style.css").unwrap();
        assert!(mime.starts_with("text/css"));
        assert!(String::from_utf8(css).unwrap().contains(".reader-pub p { text-indent: 1em; }"));
        assert!(b.resource("OEBPS/text/ch1.xhtml").is_err());
        let l = load(&p).unwrap();
        let texts = l.texts("B1");
        assert!(texts[0].flat.contains("It was a dark and stormy night."));
        let pr = l.progress("B1", 1, 0.0);
        assert!(pr > 0.3 && pr < 0.8, "{pr}");
        let (c, f) = l.locate("B1", pr);
        assert_eq!(c, 1);
        assert!(f < 0.01);
    }

    #[test]
    fn plain_text_splits_chapters() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("moby_dick.txt");
        std::fs::write(&p, "Title: Moby Dick\nAuthor: Herman Melville\n\nCHAPTER 1. Loomings.\n\nCall me Ishmael. Some years\nago, never mind.\n\nCHAPTER 2. The Carpet-Bag.\n\nI stuffed a shirt.\n").unwrap();
        let b = open(&p).unwrap();
        assert_eq!(b.meta.title, "Moby Dick");
        assert_eq!(b.meta.authors, vec!["Herman Melville"]);
        assert_eq!(b.chapters.len(), 3);
        assert_eq!(b.toc.len(), 2);
        assert_eq!(b.toc[0].title, "CHAPTER 1. Loomings.");
        let h = b.chapter_html(1, "x").unwrap();
        assert!(h.contains("<p>Call me Ishmael. Some years ago, never mind.</p>"), "{h}");
    }

    #[test]
    fn markdown_book() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("notes.md");
        std::fs::write(&p, "# Guide\n\nIntro\n\n## Part A\n\nText *a* ![x](img/p.png)\n\n## Part B\n\nText b\n").unwrap();
        let b = open(&p).unwrap();
        assert_eq!(b.meta.title, "Guide");
        assert_eq!(b.chapters.len(), 3);
        assert_eq!(b.chapters[1].title, "Part A");
        let h = b.chapter_html(1, "M").unwrap();
        assert!(h.contains(r#"src="/api/reader/books/M/res?p=img/p.png""#), "{h}");
    }

    #[test]
    fn comic_pages_in_natural_order() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("c.cbz");
        let mut z = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
        for n in ["p10.jpg", "p2.jpg", "p1.jpg", "ComicInfo.xml"] {
            z.start_file(n, zip::write::FileOptions::default()).unwrap();
            let body = if n.ends_with(".xml") { "<ComicInfo><Title>Hero</Title><Series>Heroes</Series><Number>3</Number><Writer>A, B</Writer></ComicInfo>" } else { "x" };
            z.write_all(body.as_bytes()).unwrap();
        }
        z.finish().unwrap();
        let b = open(&path).unwrap();
        let pages: Vec<_> = b.chapters.iter().map(|c| c.href.as_str()).collect();
        assert_eq!(pages, vec!["p1.jpg", "p2.jpg", "p10.jpg"]);
        assert_eq!(b.meta.title, "Hero");
        assert_eq!(b.meta.series_index, Some(3.0));
        assert_eq!(b.meta.authors, vec!["A", "B"]);
        assert_eq!(b.cover.as_deref(), Some("p1.jpg"));
    }
}
