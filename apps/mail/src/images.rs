//! Pictures from the web in an HTML mail, fetched and decoded off the UI
//! thread once the user allowed them for the message or its sender (adapted
//! from lite-feeds' picture worker, with the same safe fetch of
//! lite-feeds-core: no cookies, no referrer, a size cap, no private
//! addresses).
//!
//! The window hands over what it would draw now (replacing the previous list
//! on every paint that misses, so a fast scroll never queues pictures already
//! gone); one worker thread, started on demand and gone after half a minute
//! with nothing to do, fetches each source once (no cookies, no referrer, the
//! generic user agent, 12 MB at most, no SVG, no private addresses unless the
//! sender: a mail never reaches into the local network), decodes it no larger than needed (a JPEG straight
//! at a reduced DCT scale), keeps a copy at most 800 px wide on disk in
//! `~/.cache/lite/mail/images` and answers with a premultiplied pixmap of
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
    /// Exactly this large: a picture of a mail laid out by its sender.
    Exact { w: u32, h: u32 },
}

pub type Key = (String, Fit);

/// Pictures that came inside the open message, by the address its text uses (`cid:`).
pub type Own = Arc<Mutex<HashMap<String, Arc<Vec<u8>>>>>;

#[derive(Clone, Debug)]
pub struct Req {
    pub url: String,
    pub fit: Fit,
}

/// A finished picture: its key, the pixmap and the source's natural size.
struct Done(Key, Option<(Pixmap, u32, u32)>);

#[derive(Default)]
struct Queue {
    reqs: VecDeque<Req>,
    running: bool,
}

pub struct Images {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    wake: UnixStream,
    tell: Arc<Mutex<UnixStream>>,
    cache: HashMap<Key, (Rc<Pixmap>, u64)>,
    /// Natural sizes of the sources seen, by URL.
    pub sizes: HashMap<String, (u32, u32)>,
    bytes: usize,
    clock: u64,
    asked: HashSet<Key>,
    failed: HashSet<Key>,
    dir: PathBuf,
    pub own: Own,
}

/// Draws `pm` into `r`: whole pixels when it has the box's size, scaled otherwise.
pub fn draw_picture(cv: &mut lite_ui::Canvas, pm: &Pixmap, r: lite_ui::R) {
    use lite_ui::tiny_skia::{FilterQuality, PixmapPaint, Transform};
    let (x, y) = (r.0.round(), r.1.round());
    if (pm.width() as f32 - r.2).abs() < 1.0 && (pm.height() as f32 - r.3).abs() < 1.0 {
        cv.draw_pixmap(x as i32, y as i32, pm.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
    } else {
        let (kx, ky) = (r.2 / pm.width().max(1) as f32, r.3 / pm.height().max(1) as f32);
        let paint = PixmapPaint { quality: FilterQuality::Bilinear, ..PixmapPaint::default() };
        cv.draw_pixmap(0, 0, pm.as_ref(), &paint, Transform::from_row(kx, 0.0, 0.0, ky, x, y), None);
    }
}

pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp")).join(".cache"));
    base.join("lite/mail/images")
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
            own: Own::default(),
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

    /// The picture at `url` in the size nearest to `w` wide of those made already.
    pub fn nearest(&self, url: &str, w: u32) -> Option<Rc<Pixmap>> {
        self.cache.iter().filter(|(k, _)| k.0 == url).min_by_key(|(_, (pm, _))| pm.width().abs_diff(w)).map(|(_, (pm, _))| pm.clone())
    }

    /// Another message is open: the pictures inside the last one go.
    pub fn forget_own(&mut self) {
        if let Ok(mut o) = self.own.lock() {
            o.clear();
        }
        let gone = |u: &str| u.starts_with("cid:");
        self.cache.retain(|k, _| !gone(&k.0));
        self.bytes = self.cache.values().map(|(pm, _)| pm.data().len()).sum();
        self.sizes.retain(|u, _| !gone(u));
        self.failed.retain(|k| !gone(&k.0));
    }

    /// The pictures wanted now, in order, replacing the earlier list; those made
    /// or failed already are left out.
    pub fn want(&mut self, reqs: Vec<Req>) {
        let fresh: Vec<Req> = reqs.into_iter().filter(|r| {
            let k = (r.url.clone(), r.fit);
            !self.cache.contains_key(&k) && !self.failed.contains(&k)
        }).collect();
        // Those not wanted any more are not being made.
        self.asked.retain(|k| fresh.iter().any(|r| r.url == k.0 && r.fit == k.1));
        if fresh.is_empty() {
            if let Ok(mut q) = self.shared.0.lock() {
                q.reqs.clear();
            }
            return;
        }
        for r in &fresh {
            self.asked.insert((r.url.clone(), r.fit));
        }
        let start = {
            let Ok(mut q) = self.shared.0.lock() else { return };
            q.reqs = fresh.into();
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
            let own = self.own.clone();
            let spawned = std::thread::Builder::new().name("mail-images".into()).spawn(move || work(shared, tx, tell, dir, own));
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
            any = true;
            match res {
                Some((pm, w, h)) => {
                    self.sizes.insert(key.0.clone(), (w, h));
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

    fn trim(&mut self) {
        let budget = lite_ui::canvas::picture_budget(BUDGET);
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

fn work(shared: Arc<(Mutex<Queue>, Condvar)>, tx: Sender<Done>, tell: Arc<Mutex<UnixStream>>, dir: PathBuf, own: Own) {
    trim_disk(&dir);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().ok();
    loop {
        let req = {
            let (lock, cv) = &*shared;
            let Ok(mut q) = lock.lock() else { return };
            loop {
                if let Some(r) = q.reqs.pop_front() {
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
        let out = rt.as_ref().and_then(|rt| make(rt, &dir, &own, &req));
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
    if let Some(img) = std::fs::read(dir.join(&name)).ok().and_then(|b| image::load_from_memory(&b).ok()) {
        return Some(img);
    }
    let u = fetch::check_url(&req.url).ok()?;
    if fetch::is_private_host(&u) {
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

fn make(rt: &tokio::runtime::Runtime, dir: &Path, own: &Own, req: &Req) -> Option<(Pixmap, u32, u32)> {
    let img = if req.url.starts_with("cid:") {
        let bytes = own.lock().ok()?.get(&req.url).cloned()?;
        decode(&bytes, 2 * DISK_MAX)?
    } else {
        source(rt, dir, req)?
    };
    let (sw, sh) = img.dimensions();
    let pm = match req.fit {
        Fit::Width { room, base } => {
            let (w, h) = lite_ui::richtext::image_box(sw, sh, room as f32, base as f32);
            scaled(&img, w as u32, h as u32, 8.0)?
        }
        Fit::Exact { w, h } => scaled(&img, w.min(3000), h.min(3000), 0.0)?,
    };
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
    fn width_fits_its_box() {
        let img = decode(&png(300, 100), 800).unwrap();
        let (w, h) = lite_ui::richtext::image_box(300, 100, 200.0, 16.0);
        let pm = scaled(&img, w as u32, h as u32, 8.0).unwrap();
        assert_eq!((pm.width(), pm.height()), (200, 67));
    }
}
