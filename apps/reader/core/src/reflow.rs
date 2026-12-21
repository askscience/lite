//! PDF reflow: a PDF turned into flowing chapters the Reader shows like an
//! e-book (positions, highlights, bookmarks, search, read aloud).
//!
//! The conversion is linked into this binary (it does not need the PDF app):
//! PdfCraft reads each page's paragraphs and pictures ([`export_pages`],
//! ported from `pdfcraft-engine`), `pdfcraft_export::html` turns the pages into
//! one flowing HTML document (headings from larger text, bold and italic runs,
//! tables, pictures), and [`split`] cuts that into chapters at the top heading
//! level (or every [`PAGES_PER_PART`] pages when the PDF has no headings),
//! drops running heads and page numbers, and moves the pictures out of their
//! data URIs. The result is written as an EPUB package
//! ([`crate::epub_write`]) in the reflow cache, keyed by the PDF's path, size
//! and modification time, so a PDF is converted once.
//!
//! Limits: at most [`MAX_PAGES`] pages and [`MAX_SECONDS`] seconds (the rest
//! is left out and the book says so), [`MAX_FILE`] bytes of PDF, a budget for
//! the pictures. The work runs on a blocking thread, never on the async
//! runtime, and a crash in the PDF parser is caught.
//!
//! Reflow is approximate: mathematics, columns and complex layouts may come
//! out imperfectly; the original PDF stays available.

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::epub_write::{self, PackageChapter, PackageImage, PackageMeta, PackageToc};
use crate::html::{self, Token};

/// Most pages converted.
pub const MAX_PAGES: usize = 800;
/// Most time spent converting (then the pages done so far are kept).
pub const MAX_SECONDS: u64 = 180;
/// Largest PDF converted.
pub const MAX_FILE: u64 = 200 * 1024 * 1024;
/// Most bytes of pictures kept (each picture counted once).
pub const IMAGE_BUDGET: usize = 96 * 1024 * 1024;
/// Pages per chapter when the PDF has no headings to cut at.
pub const PAGES_PER_PART: usize = 10;
/// A chapter longer than this many pages is cut again at page breaks.
const MAX_CHAPTER_PAGES: usize = 30;
/// The reflow cache keeps at most this many bytes (oldest packages go first).
const CACHE_MAX_BYTES: u64 = 1024 * 1024 * 1024;

/* ── Cache ────────────────────────────────────────────────── */

/// Where conversions are cached: `SHINY_READER_REFLOW_DIR`, else
/// `data/reader-reflow` (the plugin's data folder, like `data/reader.key`).
pub fn reflow_dir() -> PathBuf {
    std::env::var("SHINY_READER_REFLOW_DIR")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("data/reader-reflow"))
}

fn fnv(bytes: &[u8], mut h: u64) -> u64 {
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// The cache key of a PDF: its path, size and modification time.
pub fn cache_key(pdf: &Path) -> Option<String> {
    let m = std::fs::metadata(pdf).ok()?;
    let mtime = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    let mut h = fnv(pdf.to_string_lossy().as_bytes(), 0xcbf29ce484222325);
    h = fnv(&m.len().to_le_bytes(), h);
    h = fnv(&mtime.to_le_bytes(), h);
    Some(format!("{h:016x}"))
}

/// The cache file for a PDF (whether it exists or not).
pub fn package_path_in(dir: &Path, pdf: &Path) -> Option<PathBuf> {
    Some(dir.join(format!("{}.epub", cache_key(pdf)?)))
}

/// The file beside a package that records a conversion cut at the page
/// limit: "<pages reflowed> <pages in the PDF>".
fn pages_path(package: &Path) -> PathBuf {
    package.with_extension("pages")
}

/// `(pages reflowed, pages in the PDF)` when the cached conversion of `pdf`
/// stopped at the page limit.
pub fn partial(pdf: &Path) -> Option<(usize, usize)> {
    let text = std::fs::read_to_string(pages_path(&cached_package(pdf)?)).ok()?;
    let mut it = text.split_whitespace().filter_map(|n| n.parse().ok());
    Some((it.next()?, it.next()?))
}

/// The cached conversion of a PDF, if there is one.
pub fn cached_package(pdf: &Path) -> Option<PathBuf> {
    package_path_in(&reflow_dir(), pdf).filter(|p| p.is_file())
}

/// Keep the cache under [`CACHE_MAX_BYTES`]: the oldest packages go.
fn prune(dir: &Path, keep: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let p = e.path();
            (m.is_file() && p.extension().is_some_and(|x| x == "epub")).then(|| (m.modified().unwrap_or(UNIX_EPOCH), m.len(), p))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, p) in files {
        if total <= CACHE_MAX_BYTES {
            break;
        }
        if p != keep && std::fs::remove_file(&p).is_ok() {
            let _ = std::fs::remove_file(pages_path(&p));
            total = total.saturating_sub(len);
        }
    }
}

/* ── Pages (ported from PdfCraft) ─────────────────────────── */

/// Limits of one conversion (tests use smaller ones).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_pages: usize,
    pub max_time: Duration,
    pub image_budget: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { max_pages: MAX_PAGES, max_time: Duration::from_secs(MAX_SECONDS), image_budget: IMAGE_BUDGET }
    }
}

/// What reading the PDF gave.
pub struct Pages {
    pub pages: Vec<pdfcraft_export::Page>,
    /// Pages in the PDF.
    pub total: usize,
    pub title: Option<String>,
    pub author: Option<String>,
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_else(|| "unknown error".into())
}

/// An image already encoded for the page: its MIME type and bytes.
type EncodedImage = (&'static str, Arc<[u8]>);

/// The pages of a PDF as paragraphs and pictures, for `pdfcraft_export`.
///
/// Ported from PdfCraft's `pdfcraft-engine` (`crates/engine/src/compare.rs`,
/// `Document::export_pages_checked`, revision f137a289), so the Reader does
/// not link the whole engine. PdfCraft: Copyright (c) 2026 ArtCraft Team and
/// the PdfCraft contributors, licensed under the MIT License or the Apache
/// License, Version 2.0, at your option.
pub fn export_pages(bytes: Arc<Vec<u8>>, limits: Limits, progress: &dyn Fn(usize, usize)) -> Result<Pages, String> {
    let started = Instant::now();
    let info = catch_unwind(AssertUnwindSafe(|| pdfcraft_render::inspect(bytes.clone(), None)))
        .map_err(|p| format!("the PDF could not be read ({})", panic_text(&*p)))?
        .map_err(|e| format!("the PDF could not be read ({e})"))?;
    if info.encrypted && info.pages.is_empty() {
        return Err("the PDF is protected by a password".into());
    }
    let cos = catch_unwind(AssertUnwindSafe(|| pdfcraft_cos::Document::open(bytes.clone())))
        .map_err(|p| format!("the PDF could not be read ({})", panic_text(&*p)))?
        .map_err(|e| format!("the PDF could not be read ({e})"))?;
    let total = info.pages.len();
    let want = total.min(limits.max_pages);
    let mut encoded: HashMap<pdfcraft_cos::ObjRef, Option<EncodedImage>> = HashMap::new();
    let mut image_bytes = limits.image_budget;
    let mut pages = Vec::with_capacity(want);
    progress(0, want);
    for (i, page_info) in info.pages.iter().enumerate().take(want) {
        if i > 0 && started.elapsed() > limits.max_time {
            break;
        }
        let page = catch_unwind(AssertUnwindSafe(|| {
            // Export uses the visible page in points, y up. Raw PDF coordinates include
            // CropBox offsets and precede /Rotate and /UserUnit.
            let visible_rect = |r: [f64; 4]| {
                let a = page_info.user_to_view(r[0] as f32, r[1] as f32);
                let b = page_info.user_to_view(r[2] as f32, r[3] as f32);
                [a[0].min(b[0]) as f64, (page_info.height - a[1].max(b[1])) as f64, a[0].max(b[0]) as f64, (page_info.height - a[1].min(b[1])) as f64]
            };
            let crop_width = f64::from(page_info.crop[2] - page_info.crop[0]);
            let display_width = f64::from(if page_info.rotation % 180 == 0 { page_info.width } else { page_info.height });
            let unit = if crop_width > 0.0 && crop_width.is_finite() && display_width.is_finite() { display_width / crop_width } else { 1.0 };
            let reading = pdfcraft_edit::reading_blocks_checked(&cos, i).unwrap_or_default();
            let blocks = reading
                .blocks
                .into_iter()
                // Rotated text (a side stamp, a vertical label) does not flow.
                .filter(|b| !b.text.trim().is_empty() && !b.invisible && {
                    let r = (b.rotation - f64::from(page_info.rotation)).rem_euclid(360.0);
                    !(3.0..=357.0).contains(&r)
                })
                .map(|b| {
                    let f = b.base_font.to_ascii_lowercase();
                    let space_around = [b.editor_text.starts_with(char::is_whitespace), b.editor_text.ends_with(char::is_whitespace)];
                    pdfcraft_export::Block {
                        space_around,
                        text: b.text,
                        rect: visible_rect(b.rect),
                        size: b.size * unit,
                        bold: b.bold || f.contains("bold") || f.contains("black") || f.contains("heavy"),
                        italic: b.italic || f.contains("italic") || f.contains("oblique"),
                        color: b.color,
                        rotation: b.rotation - f64::from(page_info.rotation),
                    }
                })
                .collect();
            let placed = pdfcraft_edit::reading_images(&cos, i).unwrap_or_default();
            let images = placed
                .iter()
                .filter_map(|im| {
                    let object = im.object?;
                    let prepared = encoded.entry(object).or_insert_with(|| {
                        let (ext, bytes) = pdfcraft_create::image_file(&cos, object).ok()?;
                        image_bytes = image_bytes.checked_sub(bytes.len())?;
                        Some((if ext == "jpg" { "jpg" } else { "png" }, Arc::from(bytes)))
                    });
                    let (ext, bytes) = prepared.clone()?;
                    Some(pdfcraft_export::Image {
                        ext,
                        bytes,
                        rect: visible_rect(im.rect),
                        size: [im.matrix[0].hypot(im.matrix[1]) * unit, im.matrix[2].hypot(im.matrix[3]) * unit],
                        rotation: im.matrix[1].atan2(im.matrix[0]).to_degrees() - f64::from(page_info.rotation),
                    })
                })
                .collect();
            pdfcraft_export::Page { width: page_info.width as f64, height: page_info.height as f64, blocks, images, background: None }
        }))
        .unwrap_or_else(|_| pdfcraft_export::Page { width: page_info.width as f64, height: page_info.height as f64, ..Default::default() });
        pages.push(page);
        progress(i + 1, want);
    }
    Ok(Pages { pages, total, title: info.title.filter(|t| !t.trim().is_empty()), author: info.author.filter(|t| !t.trim().is_empty()) })
}

/* ── Splitting the flowing HTML into chapters ─────────────── */

#[derive(Debug, Clone, PartialEq)]
enum Item {
    Heading { level: u8, text: String, html: String },
    Block(String),
    PageBreak,
}

/// The top-level items of `pdfcraft_export::html`'s body: one per line
/// (tables span lines until `</table>`).
fn items(doc: &str) -> Vec<Item> {
    let body = match (doc.find("<body>"), doc.rfind("</body>")) {
        (Some(a), Some(b)) if b > a => &doc[a + 6..b],
        _ => doc,
    };
    let mut out: Vec<Item> = Vec::new();
    let mut table: Option<String> = None;
    for line in body.lines() {
        if let Some(t) = table.as_mut() {
            t.push_str(line);
            t.push('\n');
            if line.trim_start().starts_with("</table>") {
                out.push(Item::Block(table.take().unwrap_or_default()));
            }
            continue;
        }
        let l = line.trim_start();
        if l.starts_with("<table") {
            let mut t = String::from(line);
            t.push('\n');
            if l.contains("</table>") {
                out.push(Item::Block(t));
            } else {
                table = Some(t);
            }
        } else if l.starts_with("<hr") {
            out.push(Item::PageBreak);
        } else if l.len() > 3 && l.starts_with("<h") && l.as_bytes()[2].is_ascii_digit() {
            let level = l.as_bytes()[2] - b'0';
            out.push(Item::Heading { level, text: html::strip_tags(l), html: line.to_string() });
        } else if l.starts_with('<') {
            out.push(Item::Block(line.to_string()));
        } else if let Some(last) = out.last_mut() {
            // A paragraph's text carried a line break.
            match last {
                Item::Block(s) | Item::Heading { html: s, .. } => {
                    s.push('\n');
                    s.push_str(line);
                    if let Item::Heading { text, html, .. } = last {
                        *text = html::strip_tags(html);
                    }
                }
                Item::PageBreak => {}
            }
        }
    }
    if let Some(t) = table {
        out.push(Item::Block(t));
    }
    out
}

/// Short lines repeated on many pages (running heads and feet) and bare page
/// numbers: left out of the reflowed text.
fn repeated_lines(items: &[Item], pages: usize) -> std::collections::HashSet<String> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut page_seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    for it in items {
        match it {
            Item::PageBreak => page_seen.clear(),
            Item::Block(h) | Item::Heading { html: h, .. } => {
                let t = html::strip_tags(h);
                if !t.is_empty() && t.chars().count() <= 80 && !h.contains("<table") && !h.contains("<img") {
                    let key: String = t.chars().filter(|c| !c.is_ascii_digit()).collect::<String>().trim().to_lowercase();
                    if !key.is_empty() && page_seen.insert(key.clone()) {
                        *seen.entry(key).or_default() += 1;
                    }
                }
            }
        }
    }
    let threshold = (pages * 2 / 5).max(3);
    seen.into_iter().filter(|(_, n)| pages >= 4 && *n >= threshold).map(|(k, _)| k).collect()
}

fn is_page_number(text: &str) -> bool {
    let t = text.trim();
    !t.is_empty() && t.len() <= 12 && t.chars().all(|c| c.is_ascii_digit() || c.is_whitespace() || "-–/.ivxlcdmIVXLCDM".contains(c))
        && t.chars().any(|c| c.is_ascii_digit() || "ivxIVX".contains(c))
        && t.split_whitespace().count() <= 3
}

/// The picture data URIs of a chunk of HTML moved into package files.
fn extract_images(h: &str, images: &mut Vec<PackageImage>) -> String {
    let mut out = String::with_capacity(h.len().min(1 << 20));
    let mut rest = h;
    while let Some(at) = rest.find("src=\"data:image/") {
        out.push_str(&rest[..at]);
        let uri_start = at + 5;
        let Some(len) = rest[uri_start..].find('"') else { break };
        let uri = &rest[uri_start..uri_start + len];
        let (mime, data) = uri.trim_start_matches("data:").split_once(";base64,").unwrap_or(("", ""));
        let ext = if mime == "image/jpeg" { "jpg" } else { "png" };
        match epub_write::base64_decode(data) {
            Some(bytes) if !bytes.is_empty() && (mime == "image/png" || mime == "image/jpeg") => {
                let name = format!("p{:04}.{ext}", images.len() + 1);
                images.push(PackageImage { name: name.clone(), mime: mime.to_string(), bytes });
                out.push_str(&format!("src=\"images/{name}\""));
            }
            _ => out.push_str("src=\"\""),
        }
        rest = &rest[uri_start + len + 1..];
    }
    out.push_str(rest);
    out
}

/// XHTML from the export's HTML: `<br>` and `<img>` closed, named entities
/// already numeric (the export only writes the XML five).
fn xhtml(h: &str) -> String {
    let mut out = String::with_capacity(h.len());
    for t in html::tokenize(h) {
        match t {
            Token::Text(s) => out.push_str(&html::escape_text(&html::decode_entities(s))),
            Token::CData(s) => out.push_str(&html::escape_text(s)),
            Token::Start { name, attrs, self_closing } => {
                out.push('<');
                out.push_str(&name);
                for (k, v) in &attrs {
                    if k == "style" {
                        continue;
                    }
                    out.push_str(&format!(" {k}=\"{}\"", html::escape_attr(v)));
                }
                if self_closing || matches!(name.as_str(), "br" | "img" | "hr") {
                    out.push_str("/>");
                } else {
                    out.push('>');
                }
            }
            Token::End(name) => {
                if !matches!(name.as_str(), "br" | "img" | "hr") {
                    out.push_str(&format!("</{name}>"));
                }
            }
        }
    }
    out
}

/// The reflowed book: chapters, table of contents and pictures.
#[derive(Debug, Default)]
pub struct Split {
    pub chapters: Vec<PackageChapter>,
    pub toc: Vec<PackageToc>,
    pub images: Vec<PackageImage>,
}

/// Cut the export's HTML into chapters: at the top heading level when it
/// marks at least two parts, else every `per_part` pages.
pub fn split(doc: &str, pages: usize, per_part: usize) -> Split {
    let all = items(doc);
    let skip = repeated_lines(&all, pages);
    let keep = |h: &str| {
        let t = html::strip_tags(h);
        if is_page_number(&t) {
            return false;
        }
        let key: String = t.chars().filter(|c| !c.is_ascii_digit()).collect::<String>().trim().to_lowercase();
        !skip.contains(&key)
    };
    let items: Vec<Item> = all
        .into_iter()
        .filter(|it| match it {
            Item::PageBreak => true,
            Item::Block(h) => h.contains("<img") || h.contains("<table") || keep(h),
            Item::Heading { html: h, text, .. } => !text.is_empty() && keep(h),
        })
        .collect();
    // The level to cut at: the highest that occurs at least twice (one title
    // heading alone does not make chapters).
    let mut counts = [0usize; 7];
    for it in &items {
        if let Item::Heading { level, .. } = it {
            counts[(*level as usize).min(6)] += 1;
        }
    }
    let cut_level = (1..=6).find(|l| counts[*l] >= 2 && counts[*l] <= 400).map(|l| l as u8);
    let mut out = Split::default();
    let mut cur = String::new();
    let mut cur_title = String::new();
    let mut cur_pages = 0usize;
    let mut page = 1usize;
    let mut part_start = 1usize;
    let mut anchor_n = 0usize;
    let mut sub_toc: Vec<PackageToc> = Vec::new();
    let flush = |out: &mut Split, cur: &mut String, title: &str, sub: &mut Vec<PackageToc>, first: usize, last: usize| {
        if html::strip_tags(cur).is_empty() && !cur.contains("<img") {
            cur.clear();
            sub.clear();
            return;
        }
        let index = out.chapters.len();
        let title = if title.is_empty() { if first == last { format!("p. {first}") } else { format!("p. {first}-{last}") } } else { title.to_string() };
        out.toc.push(PackageToc { title: title.clone(), chapter: index, anchor: None, level: 0 });
        for mut e in sub.drain(..) {
            e.chapter = index;
            out.toc.push(e);
        }
        let body = xhtml(&extract_images(cur, &mut out.images));
        out.chapters.push(PackageChapter { title, body });
        cur.clear();
    };
    for it in &items {
        match it {
            Item::PageBreak => {
                page += 1;
                cur_pages += 1;
                let limit = if cut_level.is_some() { MAX_CHAPTER_PAGES } else { per_part.max(1) };
                if cur_pages >= limit {
                    let t = if cut_level.is_some() && !cur_title.is_empty() { cur_title.clone() } else { String::new() };
                    flush(&mut out, &mut cur, &t, &mut sub_toc, part_start, page - 1);
                    part_start = page;
                    cur_pages = 0;
                }
            }
            Item::Heading { level, text, html: h } => {
                if Some(*level) == cut_level {
                    let t = std::mem::take(&mut cur_title);
                    flush(&mut out, &mut cur, &t, &mut sub_toc, part_start, page);
                    part_start = page;
                    cur_pages = 0;
                    cur_title = html::collapse(text);
                    cur.push_str(h);
                    cur.push('\n');
                } else if cut_level.is_some_and(|c| *level == c + 1) {
                    anchor_n += 1;
                    let id = format!("h{anchor_n}");
                    let tag = format!("<h{level}");
                    cur.push_str(&h.replacen(&tag, &format!("{tag} id=\"{id}\""), 1));
                    cur.push('\n');
                    sub_toc.push(PackageToc { title: html::collapse(text), chapter: 0, anchor: Some(id), level: 1 });
                } else {
                    cur.push_str(h);
                    cur.push('\n');
                }
            }
            Item::Block(h) => {
                cur.push_str(h);
                cur.push('\n');
            }
        }
    }
    let t = cur_title.clone();
    flush(&mut out, &mut cur, &t, &mut sub_toc, part_start, page);
    out
}

/* ── The whole conversion ─────────────────────────────────── */

/// What a conversion made.
#[derive(Debug, Clone)]
pub struct Converted {
    pub package: PathBuf,
    pub chapters: usize,
    pub pages_done: usize,
    pub pages_total: usize,
}

/// Convert `pdf` into the package at `dest` (blocking).
/// Latin ligature characters spelled out.
fn unligature(s: &str) -> String {
    if !s.chars().any(|c| ('\u{FB00}'..='\u{FB06}').contains(&c)) {
        return s.to_string();
    }
    s.replace('\u{FB00}', "ff")
        .replace('\u{FB01}', "fi")
        .replace('\u{FB02}', "fl")
        .replace('\u{FB03}', "ffi")
        .replace('\u{FB04}', "ffl")
        .replace(['\u{FB05}', '\u{FB06}'], "st")
}

/// Join a paragraph to the next when it clearly goes on: the export starts a
/// new `<p>` where the font changes inside a line (an inline formula, a
/// symbol), which reads as a paragraph break after "a power of". A paragraph
/// of 40 characters or more that ends without closing punctuation (a letter,
/// a digit or a comma) continues in the next plain `<p>`.
fn join_broken_paragraphs(doc: &str) -> String {
    let mut out = String::with_capacity(doc.len());
    let mut rest = doc;
    let mut para_start = 0usize; // in `out`: where the current paragraph's text starts
    while let Some(i) = rest.find("</p>") {
        let (head, tail) = rest.split_at(i);
        if let Some(open) = head.rfind("<p") {
            let after = head[open..].find('>').map(|k| out.len() + open + k + 1);
            if let Some(a) = after {
                para_start = a;
            }
        }
        out.push_str(head);
        let after_close = &tail[4..];
        let next = after_close.trim_start();
        let text = html::collapse(&html::decode_entities(&html::strip_tags(&out[para_start.min(out.len())..])));
        let goes_on = text.chars().count() >= 40 && text.chars().last().is_some_and(|c| c.is_alphanumeric() || c == ',');
        if goes_on && next.starts_with("<p>") {
            out.push(' ');
            rest = &next[3..];
            continue;
        }
        out.push_str("</p>");
        rest = after_close;
    }
    out.push_str(rest);
    out
}

/// Whether a PDF's metadata title reads as a title (not a stamp, a file
/// name or a placeholder).
fn plausible_title(t: &str) -> bool {
    let t = t.trim();
    let low = t.to_lowercase();
    let len = t.chars().count();
    (3..=300).contains(&len)
        && !low.starts_with("arxiv:")
        && !low.starts_with("microsoft word")
        && !low.starts_with("untitled")
        && ![".pdf", ".doc", ".docx", ".dvi", ".tex", ".ps", ".indd", ".odt"].iter().any(|e| low.ends_with(e))
}

/// The text of the first `<h1>` of the converted document, when short enough
/// to be a title.
fn first_heading(doc: &str) -> Option<String> {
    let start = doc.find("<h1")?;
    let open_end = start + doc[start..].find('>')? + 1;
    let close = open_end + doc[open_end..].find("</h1>")?;
    let text = html::collapse(&html::decode_entities(&html::strip_tags(&doc[open_end..close])));
    let len = text.chars().count();
    (3..=300).contains(&len).then_some(text)
}

pub fn convert_to(pdf: &Path, dest: &Path, limits: Limits, progress: &dyn Fn(usize, usize)) -> Result<Converted, String> {
    let meta = std::fs::metadata(pdf).map_err(|e| format!("cannot read {}: {e}", pdf.display()))?;
    if meta.len() > MAX_FILE {
        return Err(format!("the PDF is too large to reflow ({} MB max)", MAX_FILE / (1024 * 1024)));
    }
    let bytes = std::fs::read(pdf).map_err(|e| format!("cannot read {}: {e}", pdf.display()))?;
    if !bytes.starts_with(b"%PDF") && !bytes.windows(5).take(1024).any(|w| w == b"%PDF-") {
        return Err("this file is not a PDF".into());
    }
    let pages = export_pages(Arc::new(bytes), limits, progress)?;
    let done = pages.pages.len();
    if pages.pages.iter().all(|p| p.blocks.is_empty()) {
        return Err("this PDF has no text to reflow (a scan?): open the original".into());
    }
    let fallback = pages.title.clone().filter(|t| plausible_title(t)).unwrap_or_else(|| crate::book::title_from_path(pdf));
    let doc = catch_unwind(AssertUnwindSafe(|| pdfcraft_export::html(&pages.pages, &fallback))).map_err(|p| format!("the PDF could not be converted ({})", panic_text(&*p)))?;
    // Typographic ligatures (ﬁ, ﬂ, …) as letters, so search and read aloud work.
    let doc = join_broken_paragraphs(&unligature(&doc));
    // The PDF's own title when it is one; else the first big heading of the
    // first page (arXiv stamps "arXiv:<id> <date>" into the metadata, word
    // processors "Microsoft Word - x.doc"); else the file name.
    let title = match pages.title.clone().filter(|t| plausible_title(t)) {
        Some(t) => t,
        None => first_heading(&doc).unwrap_or(fallback),
    };
    drop(pages.pages);
    let mut s = split(&doc, done, PAGES_PER_PART);
    let meta = PackageMeta {
        title,
        authors: pages.author.into_iter().collect(),
        language: String::new(),
        identifier: format!("urn:liteaura:reflow:{}", cache_key(pdf).unwrap_or_default()),
        source: pdf.to_string_lossy().into_owned(),
        ..Default::default()
    };
    let chapters = s.chapters.len();
    epub_write::write(dest, &meta, &s.chapters, &std::mem::take(&mut s.toc), &s.images)?;
    // A cut conversion says so beside the package (the window shows a
    // translated note; nothing English is written into the book).
    let side = pages_path(dest);
    if done < pages.total {
        std::fs::write(&side, format!("{done} {}", pages.total)).map_err(|e| format!("cannot write {}: {e}", side.display()))?;
    } else {
        let _ = std::fs::remove_file(&side);
    }
    Ok(Converted { package: dest.to_path_buf(), chapters, pages_done: done, pages_total: pages.total })
}

/// Convert `pdf` into the reflow cache (blocking), unless it is there.
pub fn convert(pdf: &Path, progress: &dyn Fn(usize, usize)) -> Result<Converted, String> {
    let dir = reflow_dir();
    let dest = package_path_in(&dir, pdf).ok_or_else(|| format!("cannot read {}", pdf.display()))?;
    if dest.is_file() {
        let chapters = crate::book::open(&dest).map(|b| b.chapters.len()).unwrap_or(0);
        return Ok(Converted { package: dest, chapters, pages_done: 0, pages_total: 0 });
    }
    let r = convert_to(pdf, &dest, Limits::default(), progress)?;
    prune(&dir, &dest);
    crate::book::forget(pdf);
    Ok(r)
}

/// [`convert`] on a blocking thread, reporting `(pages done, pages)` to
/// `progress` from the async side while it runs.
pub async fn convert_async(pdf: PathBuf, progress: &(dyn Fn(u64, Option<u64>) + Send + Sync)) -> Result<Converted, String> {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let done = Arc::new(AtomicUsize::new(0));
    let total = Arc::new(AtomicUsize::new(0));
    let (d2, t2) = (done.clone(), total.clone());
    let mut handle = tokio::task::spawn_blocking(move || {
        convert(&pdf, &move |d, t| {
            d2.store(d, Ordering::Relaxed);
            t2.store(t, Ordering::Relaxed);
        })
    });
    let mut tick = tokio::time::interval(Duration::from_millis(250));
    loop {
        tokio::select! {
            r = &mut handle => {
                let t = total.load(Ordering::Relaxed);
                if t > 0 {
                    progress(t as u64, Some(t as u64));
                }
                return r.map_err(|e| format!("reflow: {e}"))?;
            }
            _ = tick.tick() => {
                let t = total.load(Ordering::Relaxed);
                if t > 0 {
                    progress(done.load(Ordering::Relaxed) as u64, Some(t as u64));
                }
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A small PDF with a title, two sections with headings, paragraphs and
    /// a running head and page number on each page (built by hand: objects,
    /// xref and trailer).
    /// One line of a sample page: x, y, size, bold, text.
    pub type Line<'a> = (f32, f32, f32, bool, &'a str);

    pub fn sample_pdf(pages: &[Vec<Line>]) -> Vec<u8> {
        let mut objs: Vec<String> = Vec::new();
        objs.push("<< /Type /Catalog /Pages 2 0 R >>".into());
        let n = pages.len();
        let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", 5 + i * 2)).collect();
        objs.push(format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")));
        objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>".into());
        objs.push("<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>".into());
        for lines in pages {
            let mut content = String::new();
            for (x, y, size, bold, text) in lines {
                let font = if *bold { "F2" } else { "F1" };
                let esc = text.replace('\\', "\\\\").replace('(', "\\(").replace(')', "\\)");
                content.push_str(&format!("BT /{font} {size} Tf {x} {y} Td ({esc}) Tj ET\n"));
            }
            let page_no = objs.len() + 1;
            objs.push(format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {} 0 R >>",
                page_no + 1
            ));
            objs.push(format!("<< /Length {} >>\nstream\n{content}endstream", content.len()));
        }
        let mut out = b"%PDF-1.4\n".to_vec();
        let mut offsets = Vec::new();
        for (i, o) in objs.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{o}\nendobj\n", i + 1).as_bytes());
        }
        let xref = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", objs.len() + 1).as_bytes());
        for o in offsets {
            out.extend_from_slice(format!("{o:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n", objs.len() + 1).as_bytes());
        out
    }

    pub fn paper_pdf() -> Vec<u8> {
        let body = "The quick brown fox jumps over the lazy dog again and again in this paragraph.";
        let mut pages = Vec::new();
        for p in 0..4 {
            let mut lines: Vec<(f32, f32, f32, bool, &str)> = vec![(72.0, 810.0, 9.0, false, "Journal of Reflow Studies")];
            if p == 0 {
                lines.push((72.0, 740.0, 22.0, true, "A Study of Reflow"));
            }
            if p == 0 || p == 2 {
                lines.push((72.0, 690.0, 16.0, true, if p == 0 { "Introduction" } else { "Results" }));
            }
            let mut y = 660.0;
            for _ in 0..6 {
                lines.push((72.0, y, 11.0, false, body));
                y -= 14.0;
            }
            y -= 20.0;
            for _ in 0..5 {
                lines.push((72.0, y, 11.0, false, "Another paragraph with enough words to be body text here."));
                y -= 14.0;
            }
            lines.push((290.0, 40.0, 9.0, false, ["1", "2", "3", "4"][p]));
            pages.push(lines);
        }
        sample_pdf(&pages)
    }

    #[test]
    fn reflow_makes_headings_paragraphs_and_chapters() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("study.pdf");
        std::fs::write(&pdf, paper_pdf()).unwrap();
        let dest = dir.path().join("out.epub");
        let seen = std::sync::Mutex::new(Vec::new());
        let r = convert_to(&pdf, &dest, Limits::default(), &|d, t| seen.lock().unwrap().push((d, t))).unwrap();
        assert_eq!((r.pages_done, r.pages_total), (4, 4));
        assert_eq!(seen.lock().unwrap().last().copied(), Some((4, 4)));
        let b = crate::book::open(&dest).unwrap();
        let titles: Vec<&str> = b.chapters.iter().map(|c| c.title.as_str()).collect();
        assert!(titles.contains(&"Introduction") && titles.contains(&"Results"), "{titles:?}");
        let all: String = (0..b.chapters.len()).map(|i| b.chapter_html(i, "B").unwrap()).collect();
        assert!(all.contains("<p>") && all.contains("quick brown fox"), "{all}");
        assert!(all.contains(">Introduction</h"), "{all}");
        // Running heads and page numbers are left out.
        assert!(!all.contains("Journal of Reflow Studies"), "{all}");
        assert!(!all.contains("<p>3</p>"), "{all}");
    }

    #[test]
    fn page_limit_and_parts_without_headings() {
        let dir = tempfile::tempdir().unwrap();
        let pdf = dir.path().join("plain.pdf");
        let line = "Plain body text without any heading at all, set in one size.";
        let pages: Vec<Vec<Line>> = (0..25).map(|_| (0..8).map(|k| (72.0, 700.0 - k as f32 * 14.0, 11.0, false, line)).collect()).collect();
        std::fs::write(&pdf, sample_pdf(&pages)).unwrap();
        let dest = dir.path().join("o.epub");
        let r = convert_to(&pdf, &dest, Limits { max_pages: 22, ..Default::default() }, &|_, _| {}).unwrap();
        assert_eq!((r.pages_done, r.pages_total), (22, 25));
        let b = crate::book::open(&dest).unwrap();
        let titles: Vec<&str> = b.chapters.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, vec!["p. 1-10", "p. 11-20", "p. 21-22"]);
        assert!(!b.chapter_html(2, "B").unwrap().contains("Only the first"));
        assert_eq!(std::fs::read_to_string(dir.path().join("o.pages")).unwrap(), "22 25");
    }

    #[test]
    fn titles_from_metadata_or_the_first_heading() {
        assert!(plausible_title("The Large N Limit of Superconformal Field Theories"));
        assert!(!plausible_title("arXiv:hep-th/9711200v3  22 Jan 1998"));
        assert!(!plausible_title("Microsoft Word - thesis.doc"));
        assert!(!plausible_title("main.dvi"));
        assert!(!plausible_title(" "));
        assert_eq!(first_heading("<p>x</p><h1 id=\"a\">The <b>Large</b> N&amp;M\n Limit</h1><h1>Other</h1>").as_deref(), Some("The Large N&M Limit"));
        assert_eq!(first_heading("<p>no heading</p>"), None);
        let joined = join_broken_paragraphs("<h1>T</h1>\n<p>The curvature of the sphere is a (positive) power of</p>\n<p>1/N. Therefore it holds.</p>\n<p>Short</p>\n<p>Next one.</p>");
        assert_eq!(joined, "<h1>T</h1>\n<p>The curvature of the sphere is a (positive) power of 1/N. Therefore it holds.</p>\n<p>Short</p>\n<p>Next one.</p>");
        assert_eq!(unligature("\u{FB01}eld \u{FB02}ow e\u{FB03}cient"), "field flow efficient");
    }

    #[test]
    fn split_cuts_at_the_level_that_repeats() {
        let doc = "<body>\n<h1>Title</h1>\n<p>Lead.</p>\n<h2>One</h2>\n<p>a</p>\n<h3>One point one</h3>\n<p>b</p>\n<hr>\n<h2>Two</h2>\n<p>c<br>d</p>\n<p><img alt=\"\" src=\"data:image/png;base64,aGVsbG8=\"></p>\n</body>";
        let s = split(doc, 2, 10);
        let titles: Vec<&str> = s.chapters.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(titles, vec!["p. 1", "One", "Two"]);
        assert!(s.toc.iter().any(|e| e.title == "One point one" && e.level == 1 && e.anchor.as_deref() == Some("h1")));
        assert_eq!(s.images.len(), 1);
        assert_eq!(s.images[0].bytes, b"hello");
        assert!(s.chapters[2].body.contains("src=\"images/p0001.png\"") && s.chapters[2].body.contains("<br/>"), "{}", s.chapters[2].body);
    }

    #[test]
    fn not_a_pdf_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("x.pdf");
        std::fs::write(&p, b"hello").unwrap();
        assert!(convert_to(&p, &dir.path().join("o.epub"), Limits::default(), &|_, _| {}).is_err());
    }

    #[test]
    fn a_reflowed_pdf_opens_through_its_cache() {
        let dir = tempfile::tempdir().unwrap();
        std::env::set_var("SHINY_READER_REFLOW_DIR", dir.path().join("cache"));
        let pdf = dir.path().join("Study.pdf");
        std::fs::write(&pdf, paper_pdf()).unwrap();
        let before = crate::book::load(&pdf).unwrap();
        assert!(before.book.chapters.is_empty() && !before.book.is_reflowed());
        let r = convert(&pdf, &|_, _| {}).unwrap();
        assert!(r.package.starts_with(dir.path().join("cache")));
        let l = crate::book::load(&pdf).unwrap();
        assert!(l.book.is_reflowed());
        assert_eq!(l.book.format, crate::book::Format::Pdf);
        assert!(l.book.chapters.len() >= 2);
        assert!(l.texts("B").iter().any(|t| t.readable.contains("quick brown fox")));
        // A second request uses the cache.
        let again = convert(&pdf, &|_, _| panic!("converted twice")).unwrap();
        assert_eq!(again.package, r.package);
        std::env::remove_var("SHINY_READER_REFLOW_DIR");
    }

    /// Reflow a PDF given by `READER_REFLOW_PDF` into `READER_REFLOW_OUT`
    /// (a manual check on real files): `cargo test -p shiny-reader-plugin -- --ignored reflow_file_from_env --nocapture`.
    #[test]
    #[ignore]
    fn reflow_file_from_env() {
        let (Ok(pdf), Ok(out)) = (std::env::var("READER_REFLOW_PDF"), std::env::var("READER_REFLOW_OUT")) else { return };
        let t = Instant::now();
        let r = convert_to(Path::new(&pdf), Path::new(&out), Limits::default(), &|_, _| {}).unwrap();
        let b = crate::book::open(Path::new(&out)).unwrap();
        println!("{} of {} pages in {:?}: {:?}", r.pages_done, r.pages_total, t.elapsed(), b.chapters.iter().map(|c| c.title.clone()).collect::<Vec<_>>());
    }
}
