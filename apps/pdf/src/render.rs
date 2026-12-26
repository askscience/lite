//! Pages made into pixels off the UI thread, and kept in bounded caches.
//!
//! PdfCraft's `RenderPool` parses the document once and renders on worker
//! threads, most urgent request first; the window lists what it wants on every
//! change of view ([`Renderer::want`]: thumbnails of the visible pages, which
//! also stand in for pages not drawn yet, then the visible pages sharp at the
//! zoom, then the next pages, then text layers for search), and the pool drops
//! whatever left the list. Results are polled while work is pending
//! ([`Renderer::busy`]), so an idle window sleeps.
//!
//! A page is rendered whole up to [`TILE_ABOVE`] pixels; beyond (a deep zoom)
//! it is cut in [`TILE`] px tiles and only the visible ones are made. Pixmaps
//! live in an LRU of [`PAGE_BUDGET`] bytes (thumbnails in their own
//! [`THUMB_BUDGET`]); text layers in a short LRU, since a dense page's glyphs
//! weigh half a megabyte.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use lite_ui::tiny_skia::{IntSize, Pixmap};
use pdfcraft_render::{PageText, RenderConfig, RenderPool, RenderRequest, RequestKind, Tile};

/// Thumbnails are this many pixels wide (the rail's box, also the placeholder).
pub const THUMB_PX: f32 = 96.0;
/// Pages bigger than this many pixels are made in tiles.
pub const TILE_ABOVE: f32 = 3_000_000.0;
pub const TILE: u32 = 512;
/// Bytes of page pixmaps kept (about seven A4 pages at 120 %).
pub const PAGE_BUDGET: usize = 28 * 1024 * 1024;
pub const THUMB_BUDGET: usize = 6 * 1024 * 1024;

/// The page budget for this machine: half of [`PAGE_BUDGET`] on a slow one
/// (two physical cores or fewer, like the Atom netbook), where memory is short.
pub fn page_budget() -> usize {
    if lite_ui::machine::is_slow() {
        PAGE_BUDGET / 2
    } else {
        PAGE_BUDGET
    }
}

/// Bytes of page pixmaps kept at the screen's scale.
pub fn pages_kept() -> usize {
    lite_ui::canvas::picture_budget(page_budget())
}

/// Bytes of a whole page `w` x `h` points at `scale`.
pub fn page_bytes(w: f32, h: f32, scale: f32) -> usize {
    pdfcraft_render::device_pixels(w, scale) as usize * pdfcraft_render::device_pixels(h, scale) as usize * 4
}

/// Text layers kept.
const TEXTS_KEPT: usize = 12;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Thumb(usize),
    /// A whole page at a scale (thousandths of a pixel per point).
    Page(usize, u32),
    /// A tile of a page at a scale: column and row.
    Tile(usize, u32, u32, u32),
}

impl Key {
    pub fn page(self) -> usize {
        match self {
            Key::Thumb(p) | Key::Page(p, _) | Key::Tile(p, ..) => p,
        }
    }
}

/// What came back from a poll.
#[derive(Debug, PartialEq)]
pub enum Done {
    Pixels(Key, u32),
    Text(usize),
    Failed(Key, String),
}

pub fn scale_key(scale: f32) -> u32 {
    (scale * 1000.0).round().max(1.0) as u32
}

pub fn thumb_scale(page_w: f32) -> f32 {
    THUMB_PX / page_w.max(1.0)
}

/// Whether a page `w` x `h` points is made in tiles at `scale`.
pub fn tiled(w: f32, h: f32, scale: f32) -> bool {
    w * h * scale * scale > TILE_ABOVE
}

/// Tiles of a page at `scale` that meet the page area `vis` (pixels from the
/// page's top left): (column, row, tile).
pub fn tiles_in(w: f32, h: f32, scale: f32, vis: (f32, f32, f32, f32)) -> Vec<(u32, u32, Tile)> {
    let pw = pdfcraft_render::device_pixels(w, scale);
    let ph = pdfcraft_render::device_pixels(h, scale);
    let c0 = (vis.0.max(0.0) as u32) / TILE;
    let r0 = (vis.1.max(0.0) as u32) / TILE;
    let c1 = (((vis.0 + vis.2).max(0.0) as u32).min(pw.saturating_sub(1))) / TILE;
    let r1 = (((vis.1 + vis.3).max(0.0) as u32).min(ph.saturating_sub(1))) / TILE;
    let mut out = Vec::new();
    for r in r0..=r1 {
        for c in c0..=c1 {
            let (x, y) = (c * TILE, r * TILE);
            out.push((c, r, Tile { x, y, w: TILE.min(pw - x), h: TILE.min(ph - y) }));
        }
    }
    out
}

struct Entry {
    pix: Rc<Pixmap>,
    used: u64,
}

#[derive(Default)]
pub struct Renderer {
    pool: Option<RenderPool>,
    /// Requests sent and not answered, in priority order.
    wanted: Vec<(Option<Key>, RenderRequest)>,
    pix: HashMap<Key, Entry>,
    page_bytes: usize,
    thumb_bytes: usize,
    texts: HashMap<usize, (Arc<PageText>, u64)>,
    failed: HashSet<Key>,
    text_failed: HashSet<usize>,
    clock: u64,
    /// How long the last renders took (ms), by key: for `debug stats`.
    pub times: Vec<(Key, u32)>,
}

/// Render threads: two on the Atom (two cores, four threads), three at most.
pub fn threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get()).div_ceil(2).clamp(1, 3)
}

/// A rendered page's premultiplied RGBA as a pixmap (the same layout).
pub fn to_pixmap(w: u32, h: u32, rgba: &[u8]) -> Option<Pixmap> {
    Pixmap::from_vec(rgba.to_vec(), IntSize::from_wh(w, h)?)
}

/// Page `page` (from 0) with its long side `px` pixels, as `lite-pdf --page`
/// prints it: "LPAGE <width> <height> <pages>", a line feed, then the pixels
/// (RGBA, premultiplied).
pub fn page_answer(bytes: Arc<Vec<u8>>, page: usize, px: f32) -> Result<Vec<u8>, String> {
    let pages = crate::doc::scan(&bytes)?;
    let p = pages.get(page).ok_or("no such page")?;
    let scale = px.clamp(16.0, 4096.0) / p.width.max(p.height).max(1.0);
    let out = pdfcraft_render::PageRenderer::new(bytes, RenderConfig::default().on_screen()).render(RenderRequest { page, scale, ..Default::default() });
    if let Some(e) = out.error {
        return Err(e.to_string());
    }
    let mut v = format!("LPAGE {} {} {}\n", out.width, out.height, pages.len()).into_bytes();
    v.extend_from_slice(&out.rgba);
    Ok(v)
}

/// `lite-pdf --page <n from 0> <px> <file>`: Files shows a PDF with this, so
/// the renderer's memory is a short-lived process's and not the file manager's.
pub fn print_page(args: &[String]) -> i32 {
    use std::io::Write;
    let [page, px, path] = args else {
        eprintln!("usage: lite-pdf --page <n from 0> <px> <file.pdf>");
        return 2;
    };
    let (Ok(page), Ok(px)) = (page.parse(), px.parse()) else { return 2 };
    let answer = std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| page_answer(Arc::new(b), page, px));
    match answer {
        Ok(v) => i32::from(std::io::stdout().write_all(&v).is_err()),
        Err(e) => {
            eprintln!("{path}: {e}");
            1
        }
    }
}

impl Renderer {
    /// A new document: everything made for the old one is dropped.
    pub fn open(&mut self, bytes: Arc<Vec<u8>>) {
        self.pool = Some(RenderPool::new(bytes, threads(), RenderConfig::default().on_screen()));
        self.wanted.clear();
        self.pix.clear();
        self.page_bytes = 0;
        self.thumb_bytes = 0;
        self.texts.clear();
        self.failed.clear();
        self.text_failed.clear();
    }

    /// The same pages, new bytes (an edit that kept every page): the old pixels
    /// stay as placeholders until the new ones come.
    pub fn reopen_keep(&mut self, bytes: Arc<Vec<u8>>) -> HashMap<Key, Rc<Pixmap>> {
        let old: HashMap<Key, Rc<Pixmap>> = self.pix.drain().map(|(k, e)| (k, e.pix)).collect();
        self.open(bytes);
        old
    }

    pub fn close(&mut self) {
        self.pool = None;
        self.open_none();
    }

    fn open_none(&mut self) {
        self.wanted.clear();
        self.pix.clear();
        self.texts.clear();
        self.page_bytes = 0;
        self.thumb_bytes = 0;
    }

    /// What the window wants now, most urgent first: pixels (`key`, scale,
    /// tile) and text layers (pages). Cached and failed ones are skipped; the
    /// pool forgets what is not listed.
    pub fn want(&mut self, pixels: &[(Key, f32, Option<Tile>)], texts: &[usize]) {
        let Some(pool) = &self.pool else { return };
        // What is wanted and already made counts as used, the most urgent last:
        // else a page made ahead is dropped for the next one, and made again.
        for (key, ..) in pixels.iter().rev() {
            if let Some(e) = self.pix.get_mut(key) {
                self.clock += 1;
                e.used = self.clock;
            }
        }
        let mut list: Vec<(Option<Key>, RenderRequest)> = Vec::with_capacity(pixels.len() + texts.len());
        for &(key, scale, tile) in pixels {
            if self.pix.contains_key(&key) || self.failed.contains(&key) {
                continue;
            }
            let preview = matches!(key, Key::Thumb(_));
            list.push((Some(key), RenderRequest { page: key.page(), kind: RequestKind::Pixels, tile, scale, tag: 0, preview }));
        }
        for &p in texts {
            if self.texts.contains_key(&p) || self.text_failed.contains(&p) {
                continue;
            }
            list.push((None, RenderRequest { page: p, kind: RequestKind::Text, tile: None, scale: 1.0, tag: 0, preview: false }));
        }
        if list.iter().map(|w| w.1).eq(self.wanted.iter().map(|w| w.1)) {
            return;
        }
        pool.set_queue(list.iter().map(|w| w.1).collect());
        self.wanted = list;
    }

    /// Whether answers are still to come (poll while so).
    pub fn busy(&self) -> bool {
        self.pool.is_some() && !self.wanted.is_empty()
    }

    /// Takes the answers that arrived.
    pub fn poll(&mut self) -> Vec<Done> {
        let mut out = Vec::new();
        let Some(pool) = &self.pool else { return out };
        let mut got = Vec::new();
        while let Some(page) = pool.try_recv() {
            got.push(page);
        }
        for page in got {
            let req = page.request;
            let Some(pos) = self.wanted.iter().position(|w| w.1.page == req.page && w.1.kind == req.kind && w.1.tile == req.tile && w.1.scale.to_bits() == req.scale.to_bits()) else {
                continue;
            };
            let (key, _) = self.wanted.remove(pos);
            match key {
                None => {
                    if let Some(t) = page.text {
                        self.clock += 1;
                        self.texts.insert(req.page, (t, self.clock));
                        out.push(Done::Text(req.page));
                    } else {
                        self.text_failed.insert(req.page);
                    }
                }
                Some(key) => {
                    let pm = if page.error.is_none() { to_pixmap(page.width, page.height, &page.rgba) } else { None };
                    match pm {
                        Some(pm) => {
                            self.times.push((key, page.millis));
                            if self.times.len() > 64 {
                                self.times.remove(0);
                            }
                            self.insert(key, pm);
                            out.push(Done::Pixels(key, page.millis));
                        }
                        None => {
                            self.failed.insert(key);
                            out.push(Done::Failed(key, page.error.unwrap_or_else(|| "empty page".into())));
                        }
                    }
                }
            }
        }
        self.trim_texts();
        out
    }

    fn insert(&mut self, key: Key, pm: Pixmap) {
        self.clock += 1;
        let size = pm.data().len();
        if matches!(key, Key::Thumb(_)) {
            self.thumb_bytes += size;
        } else {
            self.page_bytes += size;
        }
        if let Some(old) = self.pix.insert(key, Entry { pix: Rc::new(pm), used: self.clock }) {
            let n = old.pix.data().len();
            if matches!(key, Key::Thumb(_)) {
                self.thumb_bytes -= n;
            } else {
                self.page_bytes -= n;
            }
        }
        self.trim();
    }

    /// Drops the least recently used pixmaps over the budgets (never the one
    /// just made).
    fn trim(&mut self) {
        for thumbs in [false, true] {
            let budget = if thumbs { THUMB_BUDGET } else { pages_kept() };
            while (if thumbs { self.thumb_bytes } else { self.page_bytes }) > budget {
                let oldest = self.pix.iter().filter(|(k, _)| matches!(k, Key::Thumb(_)) == thumbs).min_by_key(|(_, e)| e.used).map(|(k, e)| (*k, e.used));
                let Some((k, used)) = oldest else { break };
                if used == self.clock {
                    break;
                }
                let e = self.pix.remove(&k).expect("listed");
                if thumbs {
                    self.thumb_bytes -= e.pix.data().len();
                } else {
                    self.page_bytes -= e.pix.data().len();
                }
            }
        }
    }

    fn trim_texts(&mut self) {
        while self.texts.len() > TEXTS_KEPT {
            let Some(p) = self.texts.iter().min_by_key(|(_, (_, u))| *u).map(|(p, _)| *p) else { break };
            self.texts.remove(&p);
        }
    }

    /// A pixmap, marked as just used.
    pub fn get(&mut self, key: Key) -> Option<Rc<Pixmap>> {
        self.clock += 1;
        let e = self.pix.get_mut(&key)?;
        e.used = self.clock;
        Some(e.pix.clone())
    }

    pub fn has(&self, key: Key) -> bool {
        self.pix.contains_key(&key)
    }

    pub fn failed(&self, key: Key) -> bool {
        self.failed.contains(&key)
    }

    /// The sharpest whole page or thumbnail of `page` there is: a stand-in.
    pub fn any_of(&self, page: usize) -> Option<Rc<Pixmap>> {
        self.pix.iter().filter(|(k, _)| matches!(k, Key::Thumb(p) | Key::Page(p, _) if *p == page)).max_by_key(|(_, e)| e.pix.width()).map(|(_, e)| e.pix.clone())
    }

    /// The text layer of a page, when made (and kept in use).
    pub fn text(&mut self, page: usize) -> Option<Arc<PageText>> {
        self.clock += 1;
        let e = self.texts.get_mut(&page)?;
        e.1 = self.clock;
        Some(e.0.clone())
    }

    pub fn text_failed(&self, page: usize) -> bool {
        self.text_failed.contains(&page)
    }

    /// Bytes held in pixmaps (pages, thumbnails).
    pub fn held(&self) -> (usize, usize) {
        (self.page_bytes, self.thumb_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_cover_the_visible_part_only() {
        // A4 at 400 %: 2380 x 3368 px.
        let t = tiles_in(595.0, 842.0, 4.0, (0.0, 0.0, 600.0, 400.0));
        assert_eq!(t.len(), 2);
        assert_eq!(t[0].2, Tile { x: 0, y: 0, w: 512, h: 512 });
        let t = tiles_in(595.0, 842.0, 4.0, (2300.0, 3300.0, 600.0, 400.0));
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].2.w, 2380 - 2048);
        assert!(tiled(595.0, 842.0, 4.0) && !tiled(595.0, 842.0, 1.5));
    }

    #[test]
    fn a_page_for_files() {
        let bytes = Arc::new(lite_pdf_core::ops::create("# Hello\n\nSome text on a page.", "", "markdown").unwrap());
        let v = page_answer(bytes.clone(), 0, 400.0).unwrap();
        let end = v.iter().position(|&b| b == b'\n').unwrap();
        let head = std::str::from_utf8(&v[..end]).unwrap();
        let n: Vec<usize> = head.strip_prefix("LPAGE ").unwrap().split(' ').map(|n| n.parse().unwrap()).collect();
        assert!((399..=401).contains(&n[0].max(n[1])) && n[2] == 1, "{head}");
        assert_eq!(v.len() - end - 1, n[0] * n[1] * 4);
        assert!(page_answer(bytes, 7, 400.0).is_err());
    }

    #[test]
    fn renders_and_keeps_within_the_budget() {
        let bytes = lite_pdf_core::ops::create("# Hello\n\nSome text on a page.", "", "markdown").unwrap();
        let mut r = Renderer::default();
        r.open(Arc::new(bytes));
        r.want(&[(Key::Thumb(0), thumb_scale(595.0), None), (Key::Page(0, 1000), 1.0, None)], &[0]);
        let start = std::time::Instant::now();
        let mut got = Vec::new();
        while r.busy() && start.elapsed().as_secs() < 30 {
            got.extend(r.poll());
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(got.iter().any(|d| matches!(d, Done::Pixels(Key::Page(0, 1000), _))), "{got:?}");
        assert!(got.contains(&Done::Text(0)));
        let pm = r.get(Key::Page(0, 1000)).unwrap();
        assert!(pm.width() >= 595);
        assert!(r.text(0).unwrap().plain_text().contains("Hello"));
        assert!(r.any_of(0).is_some());
        // Asking for what is cached keeps it longest.
        r.want(&[(Key::Page(0, 1000), 1.0, None), (Key::Thumb(0), thumb_scale(595.0), None)], &[]);
        assert!(r.pix[&Key::Page(0, 1000)].used > r.pix[&Key::Thumb(0)].used);
        assert_eq!(page_bytes(595.0, 842.0, 1.0), 595 * 842 * 4);
        // Asking again for what is cached sends nothing.
        r.want(&[(Key::Page(0, 1000), 1.0, None)], &[]);
        assert!(!r.busy());
    }
}
