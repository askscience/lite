//! Pictures (article images, list thumbnails, feed icons), fetched and decoded
//! off the UI thread.
//!
//! The window hands over what it would draw now (replacing the previous list
//! on every paint that misses, so a fast scroll never queues pictures already
//! gone); one worker thread, started on demand and gone after half a minute
//! with nothing to do, fetches each source once (no cookies, no referrer, the
//! generic user agent, 12 MB at most, no SVG, no private addresses unless the
//! feed itself is on one), decodes it no larger than needed (a JPEG straight
//! at a reduced DCT scale), keeps a copy at most 800 px wide on disk in
//! `~/.cache/lite/feeds/images` and answers with a premultiplied pixmap of
//! the exact size drawn, through a channel and a byte on a socket the window
//! polls. The window keeps the pixmaps in a small LRU (about 8 MB).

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
use lite_feeds_core::{fetch, parse};
use lite_ui::tiny_skia::{IntSize, Pixmap};

/// Widest copy kept on disk.
const DISK_MAX: u32 = 800;
/// Pixels a source may have before decoding is refused.
const MAX_PIXELS: u64 = 40_000_000;
/// Memory the window keeps pixmaps in.
const BUDGET: usize = 8 * 1024 * 1024;
/// The disk cache is trimmed to this size (oldest first) when the worker starts.
const DISK_BUDGET: u64 = 60 * 1024 * 1024;
/// The worker leaves after this long with nothing to do.
const IDLE: Duration = Duration::from_secs(30);

/// How a picture fills its box.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Fit {
    /// Article pictures: the whole picture inside `room` px wide (no larger than
    /// it is), its height from its shape (`lite_ui::richtext::image_box`).
    Width { room: u32, base: u32 },
    /// Thumbnails and icons: cut to fill `w` x `h`, `round` px corners.
    Cover { w: u32, h: u32, round: u32 },
}

impl Fit {
    /// A box cut to size, in the pixels of a screen at scale `s`. A whole picture is
    /// kept no wider than [`DISK_MAX`] and stays as it is.
    pub fn at(self, s: f32) -> Fit {
        let px = |v: u32| (v as f32 * s).round() as u32;
        match self {
            Fit::Cover { w, h, round } => Fit::Cover { w: px(w), h: px(h), round: px(round) },
            whole => whole,
        }
    }
}

pub type Key = (String, Fit);

#[derive(Clone, Debug)]
pub struct Req {
    pub url: String,
    pub fit: Fit,
    /// The feed is on a private address: its pictures may be too.
    pub private_ok: bool,
}

/// A finished picture: its key, the pixmap and the source's natural size.
struct Done(Key, Option<(Pixmap, u32, u32)>);

#[derive(Default)]
struct Queue {
    reqs: VecDeque<Req>,
    /// Being made, or made and not taken yet: not to be made again.
    out: HashSet<Key>,
    running: bool,
}

pub struct Images {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    wake: UnixStream,
    tell: Arc<Mutex<UnixStream>>,
    cache: HashMap<Key, (Rc<Pixmap>, u64)>,
    /// Natural sizes of the sources an article shows, by URL.
    pub sizes: HashMap<String, (u32, u32)>,
    bytes: usize,
    clock: u64,
    asked: HashSet<Key>,
    failed: HashSet<Key>,
    dir: PathBuf,
}

pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp")).join(".cache"));
    base.join("lite/feeds/images")
}

impl Images {
    pub fn new() -> std::io::Result<Images> {
        let (wake, tell) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let (tx, rx) = channel();
        Ok(Images {
            shared: Arc::new((Mutex::new(Queue::default()), Condvar::new())),
            tx,
            rx,
            wake,
            tell: Arc::new(Mutex::new(tell)),
            cache: HashMap::new(),
            sizes: HashMap::new(),
            bytes: 0,
            clock: 0,
            asked: HashSet::new(),
            failed: HashSet::new(),
            dir: cache_dir(),
        })
    }

    /// Readable when pictures are ready.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// A pixmap made already (and marks it used).
    pub fn get(&mut self, key: &Key) -> Option<Rc<Pixmap>> {
        self.clock += 1;
        let clock = self.clock;
        self.cache.get_mut(key).map(|(pm, used)| {
            *used = clock;
            pm.clone()
        })
    }

    /// Whether a picture is ready, being made or gave nothing.
    pub fn known(&self, key: &Key) -> bool {
        self.cache.contains_key(key) || self.asked.contains(key) || self.failed.contains(key)
    }

    /// The pictures wanted now, in order, replacing the earlier list; those made
    /// or failed already are left out.
    pub fn want(&mut self, reqs: Vec<Req>) {
        // What is wanted and already made counts as used, the most urgent last: else it is
        // dropped for the next one, and made again.
        let mut fresh: Vec<Req> = Vec::new();
        for r in reqs.into_iter().rev() {
            let k = (r.url.clone(), r.fit);
            if self.get(&k).is_none() && !self.failed.contains(&k) {
                fresh.push(r);
            }
        }
        fresh.reverse();
        let start = {
            let Ok(mut q) = self.shared.0.lock() else { return };
            fresh.retain(|r| !q.out.contains(&(r.url.clone(), r.fit)));
            // Those not wanted any more are not being made.
            self.asked = q.out.iter().cloned().chain(fresh.iter().map(|r| (r.url.clone(), r.fit))).collect();
            q.reqs = fresh.into();
            if q.reqs.is_empty() {
                return;
            }
            let start = !q.running;
            q.running = true;
            start
        };
        self.shared.1.notify_one();
        if start {
            let shared = self.shared.clone();
            let tx = self.tx.clone();
            let tell = self.tell.clone();
            let dir = self.dir.clone();
            let spawned = std::thread::Builder::new().name("feeds-images".into()).spawn(move || work(shared, tx, tell, dir));
            if spawned.is_err() {
                if let Ok(mut q) = self.shared.0.lock() {
                    q.running = false;
                }
            }
        }
    }

    /// Takes the finished pictures; true when any arrived.
    pub fn take(&mut self) -> bool {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        let mut any = false;
        while let Ok(Done(key, res)) = self.rx.try_recv() {
            self.asked.remove(&key);
            if let Ok(mut q) = self.shared.0.lock() {
                q.out.remove(&key);
            }
            any = true;
            match res {
                Some((pm, w, h)) => {
                    if matches!(key.1, Fit::Width { .. }) {
                        self.sizes.insert(key.0.clone(), (w, h));
                    }
                    if let Some((old, _)) = self.cache.get(&key) {
                        self.bytes = self.bytes.saturating_sub(old.data().len());
                    }
                    self.bytes += pm.data().len();
                    self.clock += 1;
                    self.cache.insert(key, (Rc::new(pm), self.clock));
                }
                None => {
                    self.failed.insert(key);
                }
            }
        }
        self.trim();
        any
    }

    /// Bytes of pixmaps kept at the screen's size.
    pub fn budget() -> usize {
        lite_ui::canvas::picture_budget(BUDGET)
    }

    fn trim(&mut self) {
        let budget = Images::budget();
        while self.bytes > budget && self.cache.len() > 1 {
            let Some(old) = self.cache.iter().min_by_key(|(_, (_, used))| *used).map(|(k, _)| k.clone()) else { break };
            if let Some((pm, _)) = self.cache.remove(&old) {
                self.bytes = self.bytes.saturating_sub(pm.data().len());
            }
        }
    }

    /// Forgets the pixmaps (theme change: corners may differ) but not the sizes.
    pub fn clear(&mut self) {
        self.cache.clear();
        self.bytes = 0;
    }
}

fn work(shared: Arc<(Mutex<Queue>, Condvar)>, tx: Sender<Done>, tell: Arc<Mutex<UnixStream>>, dir: PathBuf) {
    trim_disk(&dir);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok();
    loop {
        let req = {
            let (lock, cv) = &*shared;
            let Ok(mut q) = lock.lock() else { return };
            loop {
                if let Some(r) = q.reqs.pop_front() {
                    q.out.insert((r.url.clone(), r.fit));
                    break r;
                }
                let (g, timeout) = match cv.wait_timeout(q, IDLE) {
                    Ok(x) => x,
                    Err(_) => return,
                };
                q = g;
                if timeout.timed_out() && q.reqs.is_empty() {
                    q.running = false;
                    return;
                }
            }
        };
        let out = rt.as_ref().and_then(|rt| make(rt, &dir, &req));
        let _ = tx.send(Done((req.url, req.fit), out));
        if let Ok(mut s) = tell.lock() {
            let _ = s.write_all(b"1");
        }
    }
}

fn disk_name(url: &str) -> String {
    format!("{:016x}", parse::fnv(url))
}

/// The source, from the disk cache or the network (then kept on disk).
fn source(rt: &tokio::runtime::Runtime, dir: &Path, req: &Req) -> Option<DynamicImage> {
    let name = disk_name(&req.url);
    if let Some(img) = std::fs::read(dir.join(&name)).ok().and_then(|b| kept(&b, req.fit)) {
        return Some(img);
    }
    let u = fetch::check_url(&req.url).ok()?;
    if fetch::is_private_host(&u) && !req.private_ok {
        return None;
    }
    let bytes = rt.block_on(async {
        let resp = fetch::client().get(u).header("Accept", "image/avif,image/webp,image/*;q=0.9").send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let ct = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
        if (!ct.is_empty() && !ct.starts_with("image/") && !ct.starts_with("application/octet-stream")) || ct.contains("svg") {
            return None;
        }
        if resp.content_length().is_some_and(|l| l as usize > fetch::MAX_IMAGE) {
            return None;
        }
        let b = resp.bytes().await.ok()?;
        (b.len() <= fetch::MAX_IMAGE).then(|| b.to_vec())
    })?;
    let img = decode(&bytes, DISK_MAX)?;
    store(dir, &name, &img);
    Some(img)
}

/// A copy from the disk, a JPEG read at a reduced scale when `fit` is a small box.
fn kept(bytes: &[u8], fit: Fit) -> Option<DynamicImage> {
    if let (Fit::Cover { w, h, .. }, Ok(image::ImageFormat::Jpeg)) = (fit, image::guess_format(bytes)) {
        let mut dec = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(bytes)).ok()?;
        // Twice the box: the last halving is the filter's, which is smoother.
        let side = |v: u32| (v * 2).clamp(1, u16::MAX as u32) as u16;
        dec.scale(side(w), side(h)).ok()?;
        return DynamicImage::from_decoder(dec).ok();
    }
    image::load_from_memory(bytes).ok()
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
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut bytes, 82).encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ColorType::Rgb8).is_ok()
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

/// The picture at `url` cut to `w` x `h`, fetched and decoded here: for the widgets'
/// own worker.
pub fn picture(url: &str, w: u32, h: u32) -> Option<Pixmap> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
    let req = Req { url: url.to_string(), fit: Fit::Cover { w, h, round: 0 }, private_ok: false };
    make(&rt, &cache_dir(), &req).map(|(pm, ..)| pm)
}

/// The whole picture at `url`, as large as it is kept: for a page's head, off the UI thread.
pub fn whole(url: &str, private_ok: bool) -> Option<Pixmap> {
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok()?;
    let img = source(&rt, &cache_dir(), &Req { url: url.to_string(), fit: Fit::Width { room: DISK_MAX, base: 16 }, private_ok })?;
    premultiplied(img.to_rgba8(), 0.0)
}

fn make(rt: &tokio::runtime::Runtime, dir: &Path, req: &Req) -> Option<(Pixmap, u32, u32)> {
    let img = source(rt, dir, req)?;
    let (sw, sh) = img.dimensions();
    let pm = match req.fit {
        Fit::Width { room, base } => {
            let (w, h) = lite_ui::richtext::image_box(sw, sh, room as f32, base as f32);
            scaled(&img, w as u32, h as u32, 8.0)
        }
        Fit::Cover { w, h, round } => cover(&img, w, h, round as f32),
    }?;
    Some((pm, sw, sh))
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

/// The whole picture at `w` x `h`.
fn scaled(img: &DynamicImage, w: u32, h: u32, round: f32) -> Option<Pixmap> {
    let (w, h) = (w.max(1), h.max(1));
    let rgba = if img.dimensions() == (w, h) { img.to_rgba8() } else { image::imageops::resize(&img.to_rgba8(), w, h, image::imageops::FilterType::Triangle) };
    premultiplied(rgba, round)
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

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_pixel(w, h, image::Rgb([200, 30, 30])));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageOutputFormat::Png).unwrap();
        out
    }

    #[test]
    fn decode_caps_the_width() {
        let img = decode(&png(1600, 400), 800).unwrap();
        assert_eq!(img.dimensions(), (800, 200));
        let small = decode(&png(40, 30), 800).unwrap();
        assert_eq!(small.dimensions(), (40, 30));
        assert!(decode(b"not an image", 800).is_none());
    }

    #[test]
    fn cover_and_width_fit_their_boxes() {
        let img = decode(&png(300, 100), 800).unwrap();
        let pm = cover(&img, 56, 56, 8.0).unwrap();
        assert_eq!((pm.width(), pm.height()), (56, 56));
        let (w, h) = lite_ui::richtext::image_box(300, 100, 200.0, 16.0);
        let pm = scaled(&img, w as u32, h as u32, 8.0).unwrap();
        assert_eq!((pm.width(), pm.height()), (200, 67));
    }
}
