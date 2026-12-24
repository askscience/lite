//! Covers made off the UI thread: album art from the library's cover cache,
//! station logos and Discover artwork from the network.
//!
//! The window hands over what it would draw now (replacing the previous list
//! on every paint that misses, so a fast scroll never queues covers already
//! gone). One worker thread, started on demand and gone after half a minute
//! with nothing to do, decodes each source no larger than needed (a JPEG
//! straight at a reduced DCT scale), keeps a copy at most 320 px wide on disk
//! in `~/.cache/lite/music/thumbs` (so the next start decodes a 20 kB file,
//! not a 2 MB embedded scan) and answers with a premultiplied pixmap of the
//! exact size drawn, through a channel and a byte on a socket the window
//! polls. The window keeps the pixmaps in a small LRU (about 6 MB).

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use image::{DynamicImage, GenericImageView};
use lite_music_core::{covers as core_covers, paths};
use lite_ui::tiny_skia::{IntSize, Pixmap};

/// Widest copy kept on disk.
const DISK_MAX: u32 = 320;
/// The largest side of a picture for the head of a page.
const WHOLE_MAX: u32 = 1200;
/// Pixels a source may have before decoding is refused.
const MAX_PIXELS: u64 = 40_000_000;
/// Bytes a network picture may have.
const MAX_BYTES: usize = 6 * 1024 * 1024;
/// Memory the window keeps pixmaps in.
const BUDGET: usize = 6 * 1024 * 1024;
/// The disk cache is trimmed to this size (oldest first) when the worker starts.
const DISK_BUDGET: u64 = 40 * 1024 * 1024;
/// The worker leaves after this long with nothing to do.
const IDLE: Duration = Duration::from_secs(30);

/// A cover: its source (a cover-cache key, a file or an http(s) URL), the side of
/// the square drawn and the corner radius (`side / 2` makes a round one).
pub type Key = (String, u32, u32);

/// The source of a library cover URL (`/api/music/cover/<key>`), or the URL.
pub fn source_of(url: &str) -> Option<String> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    if let Some(k) = url.strip_prefix("/api/music/cover/") {
        let k = k.split(['?', '.']).next().unwrap_or("");
        return core_covers::valid_key(k).then(|| k.to_string());
    }
    (url.starts_with("https://") || url.starts_with("http://") || url.starts_with('/')).then(|| url.to_string())
}

/// Whether two sizes of a picture have the same outline (round or not).
fn same_shape(a: &Key, b: &Key) -> bool {
    (a.2 * 2 + 1 >= a.1) == (b.2 * 2 + 1 >= b.1)
}

struct Done(Key, Option<Pixmap>);

#[derive(Default)]
struct Queue {
    reqs: VecDeque<Key>,
    running: bool,
}

pub struct Covers {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    wake: UnixStream,
    tell: Arc<Mutex<UnixStream>>,
    cache: HashMap<Key, (Rc<Pixmap>, u64)>,
    bytes: usize,
    clock: u64,
    asked: HashSet<Key>,
    failed: HashSet<String>,
}

impl Covers {
    pub fn new() -> Option<Covers> {
        let (wake, tell) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let (tx, rx) = channel();
        Some(Covers {
            shared: Arc::new((Mutex::new(Queue::default()), Condvar::new())),
            tx,
            rx,
            wake,
            tell: Arc::new(Mutex::new(tell)),
            cache: HashMap::new(),
            bytes: 0,
            clock: 0,
            asked: HashSet::new(),
            failed: HashSet::new(),
        })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// The pixmap of `key`, when made.
    pub fn get(&mut self, key: &Key) -> Option<Rc<Pixmap>> {
        self.clock += 1;
        let clock = self.clock;
        self.cache.get_mut(key).map(|(p, used)| {
            *used = clock;
            p.clone()
        })
    }

    /// The pixmap of the same picture and shape whose size is the closest to
    /// `key`'s: it stands in while a window is being resized, until the exact
    /// one is made.
    pub fn near(&mut self, key: &Key) -> Option<Rc<Pixmap>> {
        let best = self.cache.keys().filter(|k| k.0 == key.0 && same_shape(k, key)).min_by_key(|k| k.1.abs_diff(key.1)).cloned()?;
        self.get(&best)
    }

    /// Whether `key` will never come (the source failed).
    pub fn missing(&self, key: &Key) -> bool {
        self.failed.contains(&key.0)
    }

    /// The covers the window would draw now: the ones neither cached nor
    /// asked for already go to the worker, replacing what it had queued.
    pub fn want(&mut self, keys: Vec<Key>) {
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        // What is still queued is dropped unless asked for again; what the
        // worker is making now stays asked.
        for k in q.reqs.drain(..) {
            self.asked.remove(&k);
        }
        let new: Vec<Key> = keys.into_iter().filter(|k| !self.cache.contains_key(k) && !self.asked.contains(k) && !self.failed.contains(&k.0)).collect();
        if new.is_empty() {
            return;
        }
        for k in new {
            self.asked.insert(k.clone());
            q.reqs.push_back(k);
        }
        if !q.running {
            q.running = true;
            let (sh, tx, tell) = (self.shared.clone(), self.tx.clone(), self.tell.clone());
            if std::thread::Builder::new().name("covers".into()).spawn(move || worker(sh, tx, tell)).is_err() {
                q.running = false;
            }
        }
        cv.notify_one();
    }

    /// Takes the finished covers: whether any arrived.
    pub fn take(&mut self) -> bool {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        let mut any = false;
        while let Ok(Done(key, pm)) = self.rx.try_recv() {
            self.asked.remove(&key);
            any = true;
            match pm {
                Some(pm) => {
                    self.clock += 1;
                    self.bytes += pm.data().len();
                    self.cache.insert(key, (Rc::new(pm), self.clock));
                }
                None => {
                    self.failed.insert(key.0);
                }
            }
        }
        let budget = lite_ui::canvas::picture_budget(BUDGET);
        while self.bytes > budget && self.cache.len() > 1 {
            let Some(old) = self.cache.iter().min_by_key(|(_, (_, used))| *used).map(|(k, _)| k.clone()) else { break };
            if let Some((pm, _)) = self.cache.remove(&old) {
                self.bytes -= pm.data().len();
            }
        }
        any
    }

    /// Forgets the failures (the network came back, the library changed).
    pub fn retry(&mut self) {
        self.failed.clear();
    }
}

fn worker(shared: Arc<(Mutex<Queue>, Condvar)>, tx: Sender<Done>, tell: Arc<Mutex<UnixStream>>) {
    crate::indexer::low_priority();
    let dir = paths::cache_dir(&crate::home_dir()).join("thumbs");
    trim_disk(&dir);
    loop {
        let key = {
            let (lock, cv) = &*shared;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(k) = q.reqs.pop_front() {
                    break k;
                }
                let (g, timeout) = match cv.wait_timeout(q, IDLE) {
                    Ok(r) => r,
                    Err(_) => return,
                };
                q = g;
                if timeout.timed_out() && q.reqs.is_empty() {
                    q.running = false;
                    return;
                }
            }
        };
        let out = make(&dir, &key);
        let _ = tx.send(Done(key, out));
        if let Ok(mut s) = tell.lock() {
            let _ = s.write_all(b"1");
        }
    }
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// The bytes of a source on this machine: a file or a key of the cover cache.
fn original(src: &str) -> Option<Vec<u8>> {
    if src.starts_with('/') {
        return std::fs::read(src).ok();
    }
    let path: PathBuf = core_covers::find(&paths::covers_dir(&crate::home_dir()), src)?;
    std::fs::read(path).ok()
}

/// A picture from the network.
fn fetch(url: &str) -> Option<Vec<u8>> {
    let resp = lite_audio::http::get(url, 0, false).ok()?;
    let ct = resp.content_type();
    if ct.contains("svg") || ct.starts_with("text/") {
        return None;
    }
    resp.bytes(MAX_BYTES).ok()
}

/// The source picture, from the disk copy, the cover cache or the network
/// (then kept on disk at most `DISK_MAX` wide).
fn source(dir: &Path, src: &str) -> Option<DynamicImage> {
    let name = format!("{:016x}", fnv(src));
    if let Some(img) = std::fs::read(dir.join(&name)).ok().and_then(|b| image::load_from_memory(&b).ok()) {
        return Some(img);
    }
    let bytes = if src.starts_with("http://") || src.starts_with("https://") { fetch(src)? } else { original(src)? };
    let img = decode(&bytes, DISK_MAX)?;
    store(dir, &name, &img);
    Some(img)
}

/// Decodes `bytes` no wider than `max` px (a JPEG at a reduced DCT scale).
pub fn decode(bytes: &[u8], max: u32) -> Option<DynamicImage> {
    let reader = image::io::Reader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let format = reader.format()?;
    let (w, h) = image::io::Reader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_PIXELS {
        return None;
    }
    let img = if format == image::ImageFormat::Jpeg {
        let mut dec = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(bytes)).ok()?;
        let side = max.min(u16::MAX as u32) as u16;
        dec.scale(side, side).ok()?;
        DynamicImage::from_decoder(dec).ok()?
    } else {
        reader.decode().ok()?
    };
    let (iw, ih) = img.dimensions();
    Some(if iw > max { img.resize(max, (ih as u64 * max as u64 / iw as u64).max(1) as u32, image::imageops::FilterType::Triangle) } else { img })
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
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 85).encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ColorType::Rgb8).is_ok()
    };
    if ok {
        let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
        if std::fs::write(&tmp, &bytes).is_ok() && std::fs::rename(&tmp, dir.join(name)).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

/// Keeps the disk cache under its budget, removing the least recently written.
fn trim_disk(dir: &Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.modified().ok()?, m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= DISK_BUDGET {
        return;
    }
    files.sort();
    for (_, len, p) in files {
        if total <= DISK_BUDGET * 3 / 4 {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
}

/// The larger picture a service has behind the address of a small one, for the head of a
/// page, which is far wider than the rows' covers.
pub fn large(src: &str) -> Option<String> {
    if !src.starts_with("https://") {
        return None;
    }
    if src.contains("audius") || src.contains("/content/") {
        return src.contains("/480x480.").then(|| src.replace("/480x480.", "/1000x1000."));
    }
    if src.starts_with("https://usercontent.jamendo.com/") {
        return src.contains("width=300").then(|| src.replace("width=300", "width=600"));
    }
    None
}

/// The whole picture `src` at most [`WHOLE_MAX`] px a side, for the head of a page; one
/// from the network is kept on disk at that size too. Runs on the heads' own worker.
pub fn whole(src: &str) -> Option<Pixmap> {
    crate::indexer::low_priority();
    let dir = paths::cache_dir(&crate::home_dir()).join("thumbs");
    let img = if src.starts_with("http") {
        let name = format!("{:016x}-w", fnv(src));
        match std::fs::read(dir.join(&name)).ok().and_then(|b| image::load_from_memory(&b).ok()) {
            Some(img) => img,
            None => {
                let img = decode(&fetch(src)?, WHOLE_MAX)?;
                store(&dir, &name, &img);
                img
            }
        }
    } else {
        decode(&original(src)?, WHOLE_MAX)?
    };
    premultiplied(img.to_rgba8(), 0.0)
}

/// The picture `src` cut and scaled to `w` x `h`, from the disk copy when it is large
/// enough, for the widgets' own worker.
pub fn picture(src: &str, w: u32, h: u32) -> Option<Pixmap> {
    crate::indexer::low_priority();
    let dir = paths::cache_dir(&crate::home_dir()).join("thumbs");
    let img = if w.max(h) <= DISK_MAX || src.starts_with("http") { source(&dir, src)? } else { decode(&original(src)?, w.max(h).min(1200)).or_else(|| source(&dir, src))? };
    cover(&img, w, h, 0.0)
}

fn make(dir: &Path, key: &Key) -> Option<Pixmap> {
    let img = source(dir, &key.0)?;
    cover(&img, key.1, key.1, key.2 as f32)
}

fn premultiplied(rgba: image::RgbaImage, round: f32) -> Option<Pixmap> {
    let (w, h) = rgba.dimensions();
    let mut data = rgba.into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u16;
        if a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u16 * a + 127) / 255) as u8;
            }
        }
    }
    let mut pm = Pixmap::from_vec(data, IntSize::from_wh(w, h)?)?;
    if round > 0.0 {
        lite_ui::canvas::round_corners(&mut pm, round);
    }
    Some(pm)
}

/// The picture cut to the shape of `w` x `h` (centered) and scaled to it.
pub fn cover(img: &DynamicImage, w: u32, h: u32, round: f32) -> Option<Pixmap> {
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
    let rgba = if (cw, ch) == (w, h) { cut.to_rgba8() } else { image::imageops::resize(&cut.to_rgba8(), w, h, image::imageops::FilterType::Triangle) };
    premultiplied(rgba, round)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_size_stands_in() {
        let mut c = Covers::new().unwrap();
        let key = |side: u32, r: u32| ("a".to_string(), side, r);
        for (side, r) in [(100, 8), (160, 8), (150, 75)] {
            c.cache.insert(key(side, r), (Rc::new(Pixmap::new(side, side).unwrap()), 0));
        }
        assert_eq!(c.near(&key(152, 8)).unwrap().width(), 160);
        assert_eq!(c.near(&key(101, 8)).unwrap().width(), 100);
        // A round picture never stands in for a square one, nor another source.
        assert_eq!(c.near(&key(160, 80)).unwrap().width(), 150);
        assert!(c.near(&("b".to_string(), 100, 8)).is_none());
    }

    #[test]
    fn sources() {
        let k = "0123456789abcdef0123456789abcdef";
        assert_eq!(source_of(&format!("/api/music/cover/{k}")).as_deref(), Some(k));
        assert_eq!(source_of("/api/music/cover/nope"), None);
        assert_eq!(source_of("https://x.org/a.png").as_deref(), Some("https://x.org/a.png"));
        assert_eq!(source_of(""), None);
        assert_eq!(source_of("data:image/png;base64,xx"), None);
    }

    #[test]
    fn a_head_asks_for_the_larger_picture() {
        assert_eq!(large("https://node.audius.co/content/abc/480x480.jpg").as_deref(), Some("https://node.audius.co/content/abc/1000x1000.jpg"));
        assert_eq!(large("https://usercontent.jamendo.com/?type=album&id=1&width=300").as_deref(), Some("https://usercontent.jamendo.com/?type=album&id=1&width=600"));
        assert_eq!(large("https://archive.org/services/img/x"), None);
        assert_eq!(large("/home/a/480x480.jpg"), None);
    }

    #[test]
    fn cover_is_cut_square() {
        let img = DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(60, 30, image::Rgba([200, 10, 10, 255])));
        let pm = cover(&img, 24, 24, 0.0).unwrap();
        assert_eq!((pm.width(), pm.height()), (24, 24));
    }
}
