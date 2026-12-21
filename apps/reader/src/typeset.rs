//! The book worker: opening a book, converting and laying out chapters, the
//! chapter lengths progress is weighed with, search, notes. One thread, so
//! the window never waits; it holds the open book (the core's parsed
//! structure, no chapter text), the publisher sheets, the natural sizes of the
//! pictures and the last converted chapters.
//!
//! A chapter is laid out whole for a column (a few hundred lines even for a
//! long one) and paginated there: turning a page inside it is only painting,
//! and the window asks for the chapters on each side right after the one on
//! screen, so crossing into the next one is instant too.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lite_reader_core::book::{self, Format, Loaded, TocEntry};
use lite_reader_core::{reading, reflow};
use lite_ui::richtext::{self, Align, Block, Family, Layout, Opts};
use lite_ui::text::{Metrics, Weight};
use lite_ui::Text;

use crate::convert::{self, Chapter};
use crate::css::Sheet;
use crate::worker::Reply;

/// What a chapter is laid out for.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct LayKey {
    /// Column width and page height, px.
    pub width: u32,
    pub page_h: u32,
    /// Body size, hundredths of a px.
    pub base: u32,
    /// Line height, hundredths.
    pub lead: u32,
    pub family: Family,
    pub justify: bool,
    pub publisher: bool,
    /// The theme's text scale, thousandths (the worker measures unscaled).
    pub scale: u32,
    /// Pictures fill the page (comics).
    pub comic: bool,
}

/// The open book as the window needs it.
#[derive(Clone, Debug)]
pub struct Info {
    pub path: PathBuf,
    pub format: Format,
    pub title: String,
    pub authors: Vec<String>,
    pub chapters: Vec<String>,
    pub toc: Vec<TocEntry>,
    pub reflowed: bool,
    /// A reflow cut at the page limit: pages done, pages in all.
    pub partial: Option<(usize, usize)>,
    pub language: String,
}

/// A chapter laid out.
pub struct Laid {
    pub chapter: Chapter,
    pub layout: Layout,
    /// Where each page starts (y).
    pub pages: Vec<f32>,
}

impl Laid {
    /// The page holding source offset `off`.
    pub fn page_of(&self, off: u32) -> usize {
        let y = match self.layout.line_of(off) {
            Some(i) => self.layout.lines[i].y,
            None => self.layout.height,
        };
        self.pages.partition_point(|p| *p <= y).saturating_sub(1)
    }

    /// The first source offset on page `p` (or after it).
    pub fn page_offset(&self, p: usize) -> u32 {
        let y = self.pages.get(p).copied().unwrap_or(0.0);
        let i = self.layout.first_at(y);
        self.layout.lines[i.min(self.layout.lines.len())..].iter().find_map(|l| l.span().map(|s| s.0)).unwrap_or(self.chapter.len)
    }

    /// The y range of page `p`.
    pub fn page_range(&self, p: usize) -> (f32, f32) {
        let a = self.pages.get(p).copied().unwrap_or(0.0);
        let b = self.pages.get(p + 1).copied().unwrap_or(self.layout.height.max(a));
        (a, b)
    }
}

/// A search hit.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub chapter: usize,
    pub offset: u32,
    pub len: u32,
    pub before: String,
    pub text: String,
    pub after: String,
}

pub enum Job {
    Open { gen: u64, path: PathBuf, book_id: String },
    Lay { gen: u64, key: LayKey, chapter: usize },
    Lengths { gen: u64 },
    Search { gen: u64, query: String },
    Note { gen: u64, chapter: usize, anchor: String, from: (f32, f32) },
    Reflow { path: PathBuf },
}

pub enum Answer {
    Opened { gen: u64, result: Result<Info, String>, millis: u128 },
    Laid { gen: u64, key: LayKey, chapter: usize, result: Result<Box<Laid>, String>, millis: u128 },
    Lengths { gen: u64, lengths: Vec<u32> },
    Found { gen: u64, query: String, hits: Vec<Hit> },
    Note { gen: u64, chapter: usize, anchor: String, text: Option<String>, from: (f32, f32) },
    Reflowing { path: PathBuf, done: usize, total: usize },
    Reflowed { path: PathBuf, result: Result<(), String> },
}

/// The worker's state.
pub struct State {
    text: Text,
    book: Option<(PathBuf, String, Arc<Loaded>)>,
    sheets: HashMap<Vec<String>, Arc<Sheet>>,
    sizes: HashMap<String, Option<(u32, u32)>>,
    /// The last chapters converted: (chapter, publisher styles) and the result.
    converted: Vec<((usize, bool), Arc<Chapter>)>,
}

impl State {
    pub fn new() -> State {
        State { text: Text::new(), book: None, sheets: HashMap::new(), sizes: HashMap::new(), converted: Vec::new() }
    }
}

/// Measures at the window's text scale (the worker's theme is unscaled).
struct Scaled<'a>(&'a Text, f32);

impl Metrics for Scaled<'_> {
    fn adv(&self, c: char, size: f32, w: Weight) -> f32 {
        self.0.advance(c, size * self.1, w)
    }
}

/// A picture's natural size from its first bytes.
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    image::io::Reader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()
}

fn info_of(l: &Loaded) -> Info {
    let b = &l.book;
    Info {
        path: b.path.clone(),
        format: b.format,
        title: b.title_or_file(),
        authors: b.meta.authors.clone(),
        chapters: b.chapters.iter().map(|c| c.title.clone()).collect(),
        toc: b.toc.clone(),
        reflowed: b.is_reflowed(),
        partial: if b.is_reflowed() { reflow::partial(&b.path) } else { None },
        language: b.meta.language.clone(),
    }
}

/// The chapter's publisher sheet (the stylesheets it links, read once).
fn sheet_for(st: &mut State, l: &Loaded, chapter: usize) -> Option<Arc<Sheet>> {
    let css = &l.book.chapters.get(chapter)?.css;
    if css.is_empty() {
        return None;
    }
    if let Some(s) = st.sheets.get(css) {
        return Some(s.clone());
    }
    let mut sheet = Sheet::default();
    for p in css {
        if let Ok((_, bytes)) = l.book.resource(p) {
            sheet.add(&String::from_utf8_lossy(&bytes));
        }
    }
    let s = Arc::new(sheet);
    st.sheets.insert(css.clone(), s.clone());
    Some(s)
}

fn converted(st: &mut State, l: &Loaded, id: &str, chapter: usize, publisher: bool) -> Result<Arc<Chapter>, String> {
    if let Some((_, c)) = st.converted.iter().find(|(k, _)| *k == (chapter, publisher)) {
        return Ok(c.clone());
    }
    let html = l.book.chapter_html(chapter, id)?;
    let sheet = if publisher { sheet_for(st, l, chapter) } else { None };
    let sizes = std::cell::RefCell::new(&mut st.sizes);
    let book = &l.book;
    let size_of = |p: &str| -> Option<(u32, u32)> {
        if let Some(s) = sizes.borrow().get(p) {
            return *s;
        }
        let s = book.resource(p).ok().and_then(|(_, b)| image_size(&b));
        sizes.borrow_mut().insert(p.to_string(), s);
        s
    };
    let c = convert::convert(&html, sheet.as_deref(), &size_of);
    let c = Arc::new(c);
    st.converted.push(((chapter, publisher), c.clone()));
    if st.converted.len() > 4 {
        st.converted.remove(0);
    }
    Ok(c)
}

/// Lays chapter `chapter` of `l` out for `key`.
pub fn lay(st: &mut State, l: &Loaded, id: &str, chapter: usize, key: &LayKey) -> Result<Laid, String> {
    let ch = converted(st, l, id, chapter, key.publisher)?;
    let mut ch = (*ch).clone();
    if key.justify {
        for b in ch.doc.blocks.iter_mut() {
            if let Block::Text(p) = b {
                if p.align == Align::Start && !p.runs.iter().any(|r| r.style.heading > 0 || r.style.mono) {
                    p.align = Align::Justify;
                }
            }
        }
    }
    let mut o = Opts::new(key.base as f32 / 100.0, key.width as f32);
    o.lead = key.lead as f32 / 100.0;
    o.family = key.family;
    o.center_images = true;
    o.image_max_h = if key.comic { key.page_h as f32 } else { (key.page_h as f32 * 0.92).floor() };
    let m = Scaled(&st.text, key.scale as f32 / 1000.0);
    let layout = richtext::layout_with(&ch.doc, &o, &m);
    let pages = layout.pages(key.page_h as f32);
    Ok(Laid { chapter: ch, layout, pages })
}

fn loaded(st: &State) -> Option<(String, Arc<Loaded>)> {
    st.book.as_ref().map(|(_, id, l)| (id.clone(), l.clone()))
}

/// Chapter lengths in flat characters (what progress weighs), from a
/// cache beside the covers when the file did not change.
fn lengths(l: &Loaded, id: &str) -> Vec<u32> {
    let path = &l.book.path;
    let stamp = std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let file = crate::data::cache_dir().join("lengths").join(format!("{id}-{stamp}.json"));
    if let Ok(v) = std::fs::read(&file).map_err(|_| ()).and_then(|b| serde_json::from_slice::<Vec<u32>>(&b).map_err(|_| ())) {
        if v.len() == l.book.chapters.len() {
            return v;
        }
    }
    let v: Vec<u32> = (0..l.book.chapters.len())
        .map(|i| {
            if l.book.format == Format::Cbz {
                return 1;
            }
            let h = l.book.chapter_html(i, id).unwrap_or_default();
            lite_reader_core::html::flat_text(&h).chars().count() as u32
        })
        .collect();
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
        let _ = lite_core::paths::write_atomic(&file, serde_json::to_string(&v).unwrap_or_default().as_bytes());
    }
    v
}

pub fn work(st: &mut State, job: Job, reply: &Reply<Answer>) {
    match job {
        Job::Open { gen, path, book_id } => {
            let t = std::time::Instant::now();
            let result = book::load(&path).map(|l| {
                let info = info_of(&l);
                if st.book.as_ref().is_none_or(|(p, _, _)| *p != path) {
                    st.sheets.clear();
                    st.sizes.clear();
                    st.converted.clear();
                }
                st.book = Some((path.clone(), book_id, l));
                info
            });
            reply.send(Answer::Opened { gen, result, millis: t.elapsed().as_millis() });
        }
        Job::Lay { gen, key, chapter } => {
            let t = std::time::Instant::now();
            let Some((id, l)) = loaded(st) else { return };
            let result = lay(st, &l, &id, chapter, &key).map(Box::new);
            reply.send(Answer::Laid { gen, key, chapter, result, millis: t.elapsed().as_millis() });
        }
        Job::Lengths { gen } => {
            let Some((id, l)) = loaded(st) else { return };
            reply.send(Answer::Lengths { gen, lengths: lengths(&l, &id) });
        }
        Job::Search { gen, query } => {
            let Some((id, l)) = loaded(st) else { return };
            let hits = reading::search(&l, &id, &query, 200)
                .into_iter()
                .map(|h| Hit {
                    chapter: h["chapter"].as_u64().unwrap_or(0) as usize,
                    offset: h["offset"].as_u64().unwrap_or(0) as u32,
                    len: h["length"].as_u64().unwrap_or(0) as u32,
                    before: h["before"].as_str().unwrap_or("").to_string(),
                    text: h["match"].as_str().unwrap_or("").to_string(),
                    after: h["after"].as_str().unwrap_or("").to_string(),
                })
                .collect();
            // The chapter texts search needed go: the book is parsed again without them.
            let path = l.book.path.clone();
            drop(l);
            book::forget(&path);
            if let Ok(fresh) = book::load(&path) {
                if let Some(b) = st.book.as_mut() {
                    b.2 = fresh;
                }
            }
            reply.send(Answer::Found { gen, query, hits });
        }
        Job::Note { gen, chapter, anchor, from } => {
            let Some((id, l)) = loaded(st) else { return };
            let text = l.book.chapter_html(chapter, &id).ok().and_then(|h| convert::note_text(&h, &anchor));
            reply.send(Answer::Note { gen, chapter, anchor, text, from });
        }
        Job::Reflow { path } => {
            let p2 = path.clone();
            let r = reflow::convert(&path, &|done, total| {
                reply.send(Answer::Reflowing { path: p2.clone(), done, total });
            });
            book::forget(&path);
            reply.send(Answer::Reflowed { path, result: r.map(|_| ()) });
        }
    }
}

/// Whether a path is a PDF not converted yet (it opens in the PDF app, or is reflowed first).
pub fn needs_reflow(path: &Path) -> bool {
    Format::from_path(path) == Some(Format::Pdf) && reflow::cached_package(path).is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chapter_lays_out_and_pages_map_offsets() {
        let dir = std::env::temp_dir().join(format!("lite-reader-typeset-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.md");
        let body = (0..80).map(|i| format!("Paragraph {i} with some words to wrap around the column a few times.")).collect::<Vec<_>>().join("\n\n");
        std::fs::write(&p, format!("# Book\n\n{body}\n")).unwrap();
        let l = book::load(&p).unwrap();
        let mut st = State::new();
        let key = LayKey { width: 300, page_h: 200, base: 1600, lead: 150, family: Family::Serif, justify: true, publisher: true, scale: 1000, comic: false };
        let laid = lay(&mut st, &l, "B", 0, &key).unwrap();
        assert!(laid.pages.len() > 5, "{}", laid.pages.len());
        let off = laid.page_offset(3);
        assert_eq!(laid.page_of(off), 3);
        let flat = lite_reader_core::html::flat_text(&l.book.chapter_html(0, "B").unwrap());
        assert_eq!(laid.chapter.len as usize, flat.chars().count());
        assert!(laid.layout.lines.iter().any(|l| l.frags.iter().any(|f| f.gap > 0.0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A small EPUB: a stylesheet, a picture, a note, two chapters.
    fn epub(path: &Path) {
        use std::io::Write;
        let png = {
            let img = image::RgbaImage::from_pixel(40, 20, image::Rgba([10, 120, 200, 255]));
            let mut out = Vec::new();
            image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut out), image::ImageOutputFormat::Png).unwrap();
            out
        };
        let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let stored = zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
        z.start_file("mimetype", stored).unwrap();
        z.write_all(b"application/epub+zip").unwrap();
        let files: Vec<(&str, Vec<u8>)> = vec![
            ("META-INF/container.xml", br#"<?xml version="1.0"?><container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#.to_vec()),
            ("OEBPS/content.opf", br#"<?xml version="1.0"?><package xmlns="http://www.idpf.org/2007/opf" version="3.0" unique-identifier="id"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:identifier id="id">t</dc:identifier><dc:title>Test</dc:title></metadata><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.xhtml" media-type="application/xhtml+xml"/><item id="s" href="s.css" media-type="text/css"/><item id="p" href="p.png" media-type="image/png"/></manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>"#.to_vec()),
            ("OEBPS/s.css", b"p { text-indent: 2em; margin: 0 } p.c { text-align: center }".to_vec()),
            ("OEBPS/a.xhtml", br##"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><head><link rel="stylesheet" href="s.css"/></head><body><h1>One</h1><p>First words<a epub:type="noteref" href="#n1">1</a> and more.</p><p class="c">Centered</p><img src="p.png" alt="pic"/><p><a href="b.xhtml#x">Next</a></p><aside epub:type="footnote" id="n1"><p>The note text.</p></aside></body></html>"##.to_vec()),
            ("OEBPS/b.xhtml", br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><h1>Two</h1><p id="x">Target here.</p></body></html>"#.to_vec()),
            ("OEBPS/p.png", png),
        ];
        let deflate = zip::write::FileOptions::default();
        for (name, data) in files {
            z.start_file(name, deflate).unwrap();
            z.write_all(&data).unwrap();
        }
        z.finish().unwrap();
    }

    #[test]
    fn an_epub_lays_out_with_its_styles_pictures_links_and_notes() {
        let dir = std::env::temp_dir().join(format!("lite-reader-typeset-epub-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("t.epub");
        epub(&p);
        let l = book::load(&p).unwrap();
        assert_eq!(l.book.chapters.len(), 2);
        let mut st = State::new();
        let key = LayKey { width: 300, page_h: 400, base: 1600, lead: 150, family: Family::Sans, justify: false, publisher: true, scale: 1000, comic: false };
        let laid = lay(&mut st, &l, "B", 0, &key).unwrap();
        // The picture, at its natural size (it fits the column).
        let pics: Vec<_> = laid.layout.images().collect();
        assert_eq!(pics.len(), 1);
        assert_eq!((pics[0].1 .2, pics[0].1 .3), (40.0, 20.0));
        assert_eq!(laid.chapter.images, vec!["OEBPS/p.png".to_string()]);
        // The publisher's indent and centering came through.
        assert!(laid.chapter.doc.blocks.iter().any(|b| matches!(b, Block::Text(p) if p.align == Align::Center)));
        assert!(laid.chapter.doc.blocks.iter().any(|b| matches!(b, Block::Text(p) if (p.indent - 2.0).abs() < 1e-3)));
        // The note call and the link into the next chapter.
        assert!(laid.chapter.links.iter().any(|k| matches!(k, convert::Link::Internal { note: true, .. })));
        let next = laid.chapter.links.iter().find_map(|k| match k {
            convert::Link::Internal { chapter, anchor, note: false } => Some((*chapter, anchor.clone())),
            _ => None,
        });
        let (ch, anchor) = next.expect("a link to chapter two");
        assert_eq!(ch, 1);
        let two = lay(&mut st, &l, "B", 1, &key).unwrap();
        let off = two.chapter.anchor(anchor.as_deref().unwrap()).expect("the anchor");
        let flat = lite_reader_core::html::flat_text(&l.book.chapter_html(1, "B").unwrap());
        assert!(flat.chars().skip(off as usize).collect::<String>().starts_with("Target"));
        // Publisher styles off: no indent.
        let plain = lay(&mut st, &l, "B", 0, &LayKey { publisher: false, ..key }).unwrap();
        assert!(!plain.chapter.doc.blocks.iter().any(|b| matches!(b, Block::Text(p) if (p.indent - 2.0).abs() < 1e-3)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
