//! Thumbnails and picture sizes, made off the UI thread.
//!
//! One worker thread takes the latest wanted list from the window (what is on
//! screen, replaced on every paint that misses, so a fast scroll never queues
//! work for rows already gone) and answers through a channel plus a byte on a
//! socket the window polls. Thumbnails are cached on disk in
//! `~/.cache/lite/thumbnails`, named by the file's path, size, mtime and the
//! size asked (an edited file never shows a stale picture), at two sizes
//! only: 256 px for the Atom's gallery boxes, 384 px for bigger ones. A JPEG
//! is decoded at an eighth, a quarter or half its size straight from the DCT
//! (`JpegDecoder::scale`), so a 12 MP photo never becomes 48 MB of pixels.
//! The pixmap handed back is cut to the box (cover) at its exact size: the
//! paint is a plain copy.
//!
//! The window keeps the pixmaps in a small LRU (about 10 MB) and forgets the
//! files that gave no picture.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};

use image::{DynamicImage, GenericImageView};
use lite_files_core::{fs_util, preview};
use lite_ui::tiny_skia::{IntSize, Pixmap};

/// Pixels a source picture may have (decoding more would eat the netbook's RAM).
const MAX_PIXELS: u64 = 50_000_000;
/// The memory the window keeps pixmaps in.
const BUDGET: usize = 10 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Image,
    Video,
    Pdf,
}

/// A thumbnail wanted at `w` x `h`.
#[derive(Clone, Debug)]
pub struct Req {
    pub rel: String,
    pub path: PathBuf,
    pub len: u64,
    pub mtime: i64,
    pub w: u32,
    pub h: u32,
    pub src: Source,
    /// Corner radius cut into the picture (0: square).
    pub round: f32,
}

pub type Key = (String, u32, u32);

enum Done {
    Thumb(Key, Option<Pixmap>),
    /// Picture sizes of folder generation `gen`.
    Dims(u64, Vec<(String, u32, u32)>),
}

#[derive(Default)]
struct Queue {
    reqs: VecDeque<Req>,
    dims: Option<(u64, Vec<(String, PathBuf)>)>,
    /// The folder whose sizes are wanted (0: none).
    dims_gen: u64,
    quit: bool,
}

pub struct Thumbs {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    rx: Receiver<Done>,
    wake: UnixStream,
    cache: HashMap<Key, (Rc<Pixmap>, u64)>,
    bytes: usize,
    clock: u64,
    /// Asked and not answered yet.
    pending: HashSet<Key>,
    /// Files that gave no picture (by path and mtime).
    failed: HashSet<(String, i64)>,
    /// Picture sizes read so far, by path and mtime.
    pub dims: HashMap<(String, i64), (u32, u32)>,
    /// The folder the last sizes were asked for.
    dims_gen: u64,
}

/// The disk cache.
pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    base.join("lite").join("thumbnails")
}

impl Thumbs {
    pub fn start() -> Option<Thumbs> {
        let (wake, wake_tx) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let shared = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let (tx, rx) = channel();
        let sh = shared.clone();
        std::thread::Builder::new().name("thumbs".into()).spawn(move || worker(sh, tx, wake_tx)).ok()?;
        Some(Thumbs { shared, rx, wake, cache: HashMap::new(), bytes: 0, clock: 0, pending: HashSet::new(), failed: HashSet::new(), dims: HashMap::new(), dims_gen: 0 })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// The pixmap for `rel` at `w` x `h`, when made.
    pub fn get(&mut self, rel: &str, w: u32, h: u32) -> Option<Rc<Pixmap>> {
        self.clock += 1;
        let clock = self.clock;
        let key = (rel.to_string(), w, h);
        self.cache.get_mut(&key).map(|(pm, used)| {
            *used = clock;
            pm.clone()
        })
    }

    /// The pixmap of `rel` nearest to `w` x `h`, made for another size: it
    /// stands in, stretched, until the one asked for is ready, so a resize
    /// never falls back to the icon.
    pub fn near(&self, rel: &str, w: u32, h: u32) -> Option<Rc<Pixmap>> {
        let area = w as i64 * h as i64;
        self.cache.iter().filter(|(k, _)| k.0 == rel).min_by_key(|(k, _)| (k.1 as i64 * k.2 as i64 - area).abs()).map(|(_, (pm, _))| pm.clone())
    }

    /// Whether `rel` gave no picture before.
    pub fn failed(&self, rel: &str, mtime: i64) -> bool {
        self.failed.contains(&(rel.to_string(), mtime))
    }

    /// The thumbnails on screen that are missing: replaces what the worker
    /// still had to do (rows scrolled away are not made).
    pub fn want(&mut self, reqs: Vec<Req>) {
        self.queue(reqs, true);
    }

    /// Adds to what the worker has to do (the widgets: several surfaces ask in
    /// turn, none of them replaces another's).
    pub fn add(&mut self, reqs: Vec<Req>) {
        self.queue(reqs, false);
    }

    fn queue(&mut self, reqs: Vec<Req>, replace: bool) {
        let reqs: Vec<Req> = reqs
            .into_iter()
            .filter(|r| !self.failed.contains(&(r.rel.clone(), r.mtime)) && !self.cache.contains_key(&(r.rel.clone(), r.w, r.h)))
            .collect();
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        if replace {
            // Unanswered requests dropped from the queue may be asked again.
            for r in q.reqs.drain(..) {
                self.pending.remove(&(r.rel, r.w, r.h));
            }
        }
        for r in reqs {
            let key = (r.rel.clone(), r.w, r.h);
            if self.pending.insert(key) {
                q.reqs.push_back(r);
            }
        }
        cv.notify_one();
    }

    /// Forget the queue (a new folder).
    pub fn clear_queue(&mut self) {
        let (lock, _) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.reqs.clear();
        q.dims = None;
        q.dims_gen = 0;
        self.pending.clear();
    }

    /// Reads the sizes of `media` (path, absolute path) for folder `gen`, the
    /// ones not known yet.
    pub fn want_dims(&mut self, gen: u64, media: Vec<(String, PathBuf, i64)>) {
        self.dims_gen = gen;
        let missing: Vec<(String, PathBuf)> = media.into_iter().filter(|(rel, _, m)| !self.dims.contains_key(&(rel.clone(), *m))).map(|(r, p, _)| (r, p)).collect();
        if missing.is_empty() {
            return;
        }
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        q.dims = Some((gen, missing));
        q.dims_gen = gen;
        cv.notify_one();
    }

    /// Takes what the worker made. Returns the sizes that arrived for the
    /// folder on screen (the layout needs them) and whether thumbnails came.
    pub fn take(&mut self, mtime_of: impl Fn(&str) -> Option<i64>) -> (Vec<(String, u32, u32)>, bool) {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        let mut dims = Vec::new();
        let mut thumbs = false;
        while let Ok(d) = self.rx.try_recv() {
            match d {
                Done::Thumb(key, pm) => {
                    self.pending.remove(&key);
                    match pm {
                        Some(pm) => {
                            self.bytes += pm.data().len();
                            self.clock += 1;
                            if let Some((old, _)) = self.cache.insert(key, (Rc::new(pm), self.clock)) {
                                self.bytes -= old.data().len();
                            }
                            thumbs = true;
                        }
                        None => {
                            if let Some(m) = mtime_of(&key.0) {
                                self.failed.insert((key.0, m));
                            }
                        }
                    }
                }
                Done::Dims(gen, list) => {
                    for (rel, w, h) in list {
                        if let Some(m) = mtime_of(&rel) {
                            self.dims.insert((rel.clone(), m), (w, h));
                        }
                        if gen == self.dims_gen {
                            dims.push((rel, w, h));
                        }
                    }
                }
            }
        }
        self.trim();
        (dims, thumbs)
    }

    /// Drops the least recently used pixmaps past the budget.
    fn trim(&mut self) {
        let budget = lite_ui::canvas::picture_budget(BUDGET);
        if self.bytes <= budget {
            return;
        }
        let mut by_age: Vec<(u64, Key)> = self.cache.iter().map(|(k, (_, used))| (*used, k.clone())).collect();
        by_age.sort();
        for (_, k) in by_age {
            if self.bytes <= budget * 3 / 4 {
                break;
            }
            if let Some((pm, _)) = self.cache.remove(&k) {
                self.bytes -= pm.data().len();
            }
        }
    }

    /// Forget every pixmap of `rel` (the file changed).
    pub fn forget(&mut self, rel: &str) {
        let keys: Vec<Key> = self.cache.keys().filter(|k| k.0 == rel).cloned().collect();
        for k in keys {
            if let Some((pm, _)) = self.cache.remove(&k) {
                self.bytes -= pm.data().len();
            }
        }
    }

    /// Bytes of pixmaps held.
    pub fn held(&self) -> usize {
        self.bytes
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        let (lock, cv) = &*self.shared;
        lock.lock().unwrap_or_else(|e| e.into_inner()).quit = true;
        cv.notify_one();
    }
}

fn worker(shared: Arc<(Mutex<Queue>, Condvar)>, tx: Sender<Done>, mut wake: UnixStream) {
    let dir = cache_dir();
    loop {
        let job = {
            let (lock, cv) = &*shared;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if q.quit {
                    return;
                }
                if let Some(d) = q.dims.take() {
                    break Err(d);
                }
                if let Some(r) = q.reqs.pop_front() {
                    break Ok(r);
                }
                q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        let done = match job {
            Ok(r) => {
                let pm = make(&dir, &r);
                Done::Thumb((r.rel, r.w, r.h), pm)
            }
            Err((gen, mut list)) => {
                // In slices of 200 in the folder's order: the top of the
                // gallery lays out first, and a new folder takes over fast.
                let rest = list.split_off(list.len().min(200));
                let mut out = Vec::new();
                for (rel, path) in list {
                    if let Some((w, h)) = media_dims(&path) {
                        out.push((rel, w, h));
                    }
                }
                if !rest.is_empty() {
                    let mut q = shared.0.lock().unwrap_or_else(|e| e.into_inner());
                    if q.dims.is_none() && q.dims_gen == gen {
                        q.dims = Some((gen, rest));
                    }
                }
                Done::Dims(gen, out)
            }
        };
        if tx.send(done).is_err() {
            return;
        }
        let _ = wake.write(&[1]);
    }
}

/// A picture's size: from the image header, or ffprobe for a video.
pub fn media_dims(path: &Path) -> Option<(u32, u32)> {
    if preview::is_video(path) {
        return None;
    }
    let (w, h) = preview::image_dimensions(path)?;
    // A JPEG turned by its EXIF tag shows the other way round.
    match exif_orientation(path) {
        Some(5..=8) => Some((h, w)),
        _ => Some((w, h)),
    }
}

/// The cached size for a box: 256 px, 384 and 640 for bigger ones (a HiDPI
/// screen's gallery), 1024 for the preview.
pub fn bucket(w: u32, h: u32) -> u32 {
    match w.max(h) {
        0..=256 => 256,
        257..=384 => 384,
        385..=640 => 640,
        _ => 1024,
    }
}

fn make(dir: &Path, r: &Req) -> Option<Pixmap> {
    let t0 = std::time::Instant::now();
    let b = bucket(r.w, r.h);
    let name = fs_util::thumb_cache_name(&r.rel, r.len, r.mtime.max(0) as u64, b);
    let cached = dir.join(&name);
    let mut made = false;
    let img = match std::fs::read(&cached).ok().and_then(|bytes| image::load_from_memory(&bytes).ok()) {
        Some(img) => img,
        None => {
            made = true;
            let img = match r.src {
                Source::Image => decode_scaled(&r.path, b)?,
                Source::Video => image::load_from_memory(&preview::video_thumbnail(&r.path, b).ok()?).ok()?,
                Source::Pdf => pdf_page(&r.path, b)?,
            };
            let img = if img.width().max(img.height()) > b { img.thumbnail(b, b) } else { img };
            store(dir, &name, &img);
            img
        }
    };
    let mut pm = cover(&img, r.w, r.h)?;
    if r.round > 0.0 {
        lite_ui::canvas::round_corners(&mut pm, r.round);
    }
    if std::env::var_os("LITE_UI_TRACE").is_some() {
        let how = if made { "made" } else { "cached" };
        eprintln!("lite-files: thumb {} {}x{} {how} in {:.1} ms", r.rel, r.w, r.h, t0.elapsed().as_secs_f32() * 1000.0);
    }
    Some(pm)
}

/// Decodes an image no bigger than needed for `max` px: a JPEG straight at a
/// reduced DCT scale, others whole then cut down.
pub fn decode_scaled(path: &Path, max: u32) -> Option<DynamicImage> {
    let (w, h) = preview::image_dimensions(path)?;
    if w as u64 * h as u64 > MAX_PIXELS {
        return None;
    }
    let ext = preview::ext_of(path);
    let img = if matches!(ext.as_str(), "jpg" | "jpeg") {
        let file = std::io::BufReader::new(std::fs::File::open(path).ok()?);
        let mut dec = image::codecs::jpeg::JpegDecoder::new(file).ok()?;
        dec.scale(max.min(u16::MAX as u32) as u16, max.min(u16::MAX as u32) as u16).ok()?;
        let img = DynamicImage::from_decoder(dec).ok()?;
        orient(img, exif_orientation(path))
    } else {
        image::open(path).ok()?
    };
    Some(img)
}

/// The first page of a PDF, through Lite's PDF app or else poppler's
/// `pdftoppm`, when one is installed.
fn pdf_page(path: &Path, max: u32) -> Option<DynamicImage> {
    if lite_core::open::which("lite-pdf").is_some() {
        let out = std::process::Command::new("lite-pdf").args(["--page", "0", &max.to_string()]).arg(path).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output();
        if let Some((pm, (w, h), _)) = out.ok().filter(|o| o.status.success()).and_then(|o| crate::look::load::page_image(o.stdout)) {
            return image::RgbaImage::from_raw(w, h, pm.take()).map(DynamicImage::ImageRgba8);
        }
    }
    poppler_page(path, max)
}

/// Poppler writes to a file (an output root of `-` is a file named `-.png`, not stdout).
fn poppler_page(path: &Path, max: u32) -> Option<DynamicImage> {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!("lite-files-pdf-{}-{n}", std::process::id()));
    let png = root.with_extension("png");
    let ok = std::process::Command::new("pdftoppm")
        .args(["-png", "-f", "1", "-l", "1", "-singlefile", "-scale-to"])
        .arg(max.to_string())
        .arg(path)
        .arg(&root)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    let img = if ok { image::open(&png).ok() } else { None };
    let _ = std::fs::remove_file(&png);
    img
}

fn store(dir: &Path, name: &str, img: &DynamicImage) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let mut bytes = Vec::new();
    let ok = if img.color().has_alpha() {
        img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageOutputFormat::Png).is_ok()
    } else {
        let rgb = img.to_rgb8();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 82).encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ColorType::Rgb8).is_ok()
    };
    if ok {
        let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
        if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, dir.join(name)).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// `img` cut to the shape of `w` x `h` (centered) and scaled to it, as a
/// premultiplied pixmap.
pub fn cover(img: &DynamicImage, w: u32, h: u32) -> Option<Pixmap> {
    let (w, h) = (w.max(1), h.max(1));
    let (sw, sh) = img.dimensions();
    if sw == 0 || sh == 0 {
        return None;
    }
    let want = w as f32 / h as f32;
    let have = sw as f32 / sh as f32;
    let (cw, ch) = if have > want { (((sh as f32) * want).round().max(1.0) as u32, sh) } else { (sw, ((sw as f32) / want).round().max(1.0) as u32) };
    let (cx, cy) = ((sw - cw.min(sw)) / 2, (sh - ch.min(sh)) / 2);
    let cut = img.crop_imm(cx, cy, cw.min(sw), ch.min(sh));
    let scaled = if (cw, ch) == (w, h) { cut.to_rgba8() } else { image::imageops::resize(&cut.to_rgba8(), w, h, image::imageops::FilterType::Triangle) };
    let mut data = scaled.into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u16;
        if a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u16 * a + 127) / 255) as u8;
            }
        }
    }
    Pixmap::from_vec(data, IntSize::from_wh(w, h)?)
}

/// The EXIF orientation of a JPEG (1 to 8), read from its APP1 segment.
pub fn exif_orientation(path: &Path) -> Option<u16> {
    let ext = preview::ext_of(path);
    if !matches!(ext.as_str(), "jpg" | "jpeg") {
        return None;
    }
    let mut f = std::fs::File::open(path).ok()?;
    let mut head = vec![0u8; 64 * 1024];
    let n = f.read(&mut head).ok()?;
    parse_orientation(&head[..n])
}

fn parse_orientation(b: &[u8]) -> Option<u16> {
    if b.len() < 4 || b[0] != 0xFF || b[1] != 0xD8 {
        return None;
    }
    let mut i = 2;
    while i + 4 <= b.len() {
        if b[i] != 0xFF {
            return None;
        }
        let marker = b[i + 1];
        let len = u16::from_be_bytes([b[i + 2], b[i + 3]]) as usize;
        if marker == 0xE1 && i + 4 + len <= b.len() + 2 && b.get(i + 4..i + 10) == Some(b"Exif\0\0") {
            let t = &b[i + 10..(i + 2 + len).min(b.len())];
            if t.len() < 8 {
                return None;
            }
            let le = &t[..2] == b"II";
            let u16_at = |o: usize| t.get(o..o + 2).map(|s| if le { u16::from_le_bytes([s[0], s[1]]) } else { u16::from_be_bytes([s[0], s[1]]) });
            let u32_at = |o: usize| t.get(o..o + 4).map(|s| if le { u32::from_le_bytes([s[0], s[1], s[2], s[3]]) } else { u32::from_be_bytes([s[0], s[1], s[2], s[3]]) });
            let ifd = u32_at(4)? as usize;
            let count = u16_at(ifd)? as usize;
            for k in 0..count.min(64) {
                let e = ifd + 2 + k * 12;
                if u16_at(e)? == 0x0112 {
                    return u16_at(e + 8).filter(|v| (1..=8).contains(v));
                }
            }
            return None;
        }
        if marker == 0xDA {
            return None;
        }
        i += 2 + len;
    }
    None
}

fn orient(img: DynamicImage, o: Option<u16>) -> DynamicImage {
    match o {
        Some(2) => img.fliph(),
        Some(3) => img.rotate180(),
        Some(4) => img.flipv(),
        Some(5) => img.rotate90().fliph(),
        Some(6) => img.rotate90(),
        Some(7) => img.rotate270().fliph(),
        Some(8) => img.rotate270(),
        _ => img,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cover_cuts_to_the_box() {
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(400, 200, image::Rgba([10, 20, 30, 255])));
        let pm = cover(&img, 100, 100).unwrap();
        assert_eq!((pm.width(), pm.height()), (100, 100));
        assert_eq!(&pm.data()[..4], &[10, 20, 30, 255]);
        let half = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(10, 10, image::Rgba([200, 100, 0, 128])));
        let pm = cover(&half, 10, 10).unwrap();
        assert_eq!(&pm.data()[..4], &[100, 50, 0, 128]);
    }

    #[test]
    fn buckets() {
        assert_eq!(bucket(178, 120), 256);
        assert_eq!(bucket(300, 178), 384);
        assert_eq!(bucket(450, 300), 640);
        assert_eq!(bucket(900, 600), 1024);
    }

    #[test]
    fn a_resize_shows_the_nearest_size_until_its_own_comes() {
        let mut t = Thumbs::start().unwrap();
        for w in [100u32, 200, 400] {
            t.cache.insert(("a.jpg".into(), w, w / 2), (Rc::new(Pixmap::new(w, w / 2).unwrap()), 0));
        }
        assert!(t.get("a.jpg", 210, 105).is_none());
        assert_eq!(t.near("a.jpg", 210, 105).unwrap().width(), 200);
        assert_eq!(t.near("a.jpg", 900, 450).unwrap().width(), 400);
        assert!(t.near("b.jpg", 210, 105).is_none());
    }

    #[test]
    fn makes_and_caches_a_jpeg_thumbnail() {
        let dir = std::env::temp_dir().join(format!("lite-files-thumbs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("photo.jpg");
        let big = image::RgbImage::from_fn(1600, 1200, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 90]));
        DynamicImage::ImageRgb8(big).save(&src).unwrap();
        let cache = dir.join("cache");
        let r = Req { rel: "photo.jpg".into(), path: src.clone(), len: 1, mtime: 7, w: 178, h: 133, src: Source::Image, round: 8.0 };
        let pm = make(&cache, &r).unwrap();
        assert_eq!((pm.width(), pm.height()), (178, 133));
        let files: Vec<_> = std::fs::read_dir(&cache).unwrap().collect();
        assert_eq!(files.len(), 1);
        // Read back from the disk cache, at another box size.
        let r2 = Req { w: 120, h: 120, ..r };
        assert_eq!(make(&cache, &r2).unwrap().width(), 120);
        assert_eq!(media_dims(&src), Some((1600, 1200)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_exif_orientation() {
        // SOI, APP1 with a little-endian TIFF holding Orientation = 6.
        let mut tiff = b"II*\0".to_vec();
        tiff.extend_from_slice(&8u32.to_le_bytes());
        tiff.extend_from_slice(&1u16.to_le_bytes());
        tiff.extend_from_slice(&0x0112u16.to_le_bytes());
        tiff.extend_from_slice(&3u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&6u16.to_le_bytes());
        tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        let mut app1 = b"Exif\0\0".to_vec();
        app1.extend_from_slice(&tiff);
        let mut b = vec![0xFF, 0xD8, 0xFF, 0xE1];
        b.extend_from_slice(&((app1.len() + 2) as u16).to_be_bytes());
        b.extend_from_slice(&app1);
        b.extend_from_slice(&[0xFF, 0xDA, 0, 2]);
        assert_eq!(parse_orientation(&b), Some(6));
        assert_eq!(parse_orientation(&[0xFF, 0xD8, 0xFF, 0xDA, 0, 2]), None);
    }
}
