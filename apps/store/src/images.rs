//! Icons and screenshots made off the UI thread.
//!
//! The window hands over what it would draw now (replacing the previous
//! list, so a fast scroll never queues pictures already gone). One worker
//! thread, started on demand and gone after half a minute with nothing to do,
//! reads each source (a file of the system's icon caches, or an AppStream URL
//! fetched once and kept on disk in `~/.cache/lite/store/media`, at most
//! 1000 px wide so a netbook never holds a 1920 px screenshot), and answers with
//! a premultiplied pixmap of the size drawn, through a channel and a byte on a
//! socket the window polls. The window keeps the pixmaps in a small LRU.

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
use lite_store_core::fetch;
use lite_ui::tiny_skia::{IntSize, Pixmap};

/// Widest copy kept on disk.
const DISK_MAX: u32 = 1000;
const MAX_PIXELS: u64 = 40_000_000;
const MAX_BYTES: usize = 8 << 20;
/// Memory the window keeps pixmaps in.
const BUDGET: usize = 8 << 20;
const DISK_BUDGET: u64 = 60 << 20;
/// Requests waiting at most: about two screens of pictures.
const QUEUE_MAX: usize = 32;
const IDLE: Duration = Duration::from_secs(30);

/// A picture: its source (a path or a URL), the box it is drawn in (`w`, `h`:
/// it fits inside, keeping its shape) and the corner radius.
pub type Key = (String, u32, u32, u32);

struct Done(Key, Option<Pixmap>);

#[derive(Default)]
struct Queue {
    reqs: VecDeque<Key>,
    running: bool,
}

pub struct Images {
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
    wanted: Vec<Key>,
}

impl Images {
    pub fn new() -> Option<Images> {
        let (wake, tell) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let (tx, rx) = channel();
        Some(Images {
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
            wanted: Vec::new(),
        })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// The pixmap of `key` when made; otherwise it is noted as wanted (see
    /// [`Images::flush`]).
    pub fn get(&mut self, key: Key) -> Option<Rc<Pixmap>> {
        if key.0.is_empty() {
            return None;
        }
        self.clock += 1;
        let clock = self.clock;
        if let Some((p, used)) = self.cache.get_mut(&key) {
            *used = clock;
            return Some(p.clone());
        }
        if !self.failed.contains(&key.0) {
            self.wanted.push(key);
        }
        None
    }

    /// Whether `src` could not be fetched or decoded.
    pub fn failed(&self, src: &str) -> bool {
        self.failed.contains(src)
    }

    /// Sends what the last paint missed to the worker, after each paint.
    /// The queue keeps the newest requests: pictures scrolled past long ago
    /// are dropped before they are made.
    pub fn flush(&mut self) {
        if self.wanted.is_empty() {
            return;
        }
        let keys = std::mem::take(&mut self.wanted);
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        let new: Vec<Key> = keys.into_iter().filter(|k| !self.cache.contains_key(k) && !self.asked.contains(k)).collect();
        if new.is_empty() {
            return;
        }
        for k in new {
            if self.asked.insert(k.clone()) {
                q.reqs.push_back(k);
            }
        }
        while q.reqs.len() > QUEUE_MAX {
            if let Some(k) = q.reqs.pop_front() {
                self.asked.remove(&k);
            }
        }
        if !q.running {
            q.running = true;
            let (sh, tx, tell) = (self.shared.clone(), self.tx.clone(), self.tell.clone());
            if std::thread::Builder::new().name("images".into()).spawn(move || worker(sh, tx, tell)).is_err() {
                q.running = false;
            }
        }
        cv.notify_one();
    }

    /// Takes the finished pictures: whether any arrived.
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
}

fn worker(shared: Arc<(Mutex<Queue>, Condvar)>, tx: Sender<Done>, tell: Arc<Mutex<UnixStream>>) {
    let dir = lite_store_core::cache_dir().join("media");
    fetch::trim_dir(&dir, DISK_BUDGET);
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

fn make(dir: &Path, key: &Key) -> Option<Pixmap> {
    let (src, w, h, round) = (&key.0, key.1, key.2, key.3);
    if src.ends_with(".svg") {
        let mut pm = lite_ui::image::load_icon(&svg(dir, src)?, w.min(h))?;
        if round > 0 {
            lite_ui::canvas::round_corners(&mut pm, round as f32);
        }
        return Some(pm);
    }
    let img = source(dir, src)?;
    fit(&img, w, h, round as f32)
}

/// The source picture, from the disk copy or the network (then kept on disk
/// at most `DISK_MAX` wide), or a local file.
fn source(dir: &Path, src: &str) -> Option<DynamicImage> {
    if src.starts_with("http://") || src.starts_with("https://") {
        let name = format!("{:016x}", fetch::fnv(src.as_bytes()));
        if let Some(img) = std::fs::read(dir.join(&name)).ok().and_then(|b| image::load_from_memory(&b).ok()) {
            return Some(img);
        }
        let bytes = fetch::get(src, MAX_BYTES).ok()?;
        let img = decode(&bytes, DISK_MAX)?;
        store(dir, &name, &img);
        Some(img)
    } else {
        decode(&std::fs::read(src.strip_prefix("file://").unwrap_or(src)).ok()?, DISK_MAX)
    }
}

/// The whole screenshot `src` for the head of a page, or `small` when the large one does
/// not come. Runs on the heads' own worker.
pub fn whole(src: &str, small: &str) -> Option<Pixmap> {
    let dir = lite_store_core::cache_dir().join("media");
    let img = source(&dir, src).or_else(|| source(&dir, small))?;
    let (w, h) = img.dimensions();
    fit(&img, w, h, 0.0)
}

/// The file of a drawing: its own, or the one kept of a remote one.
fn svg(dir: &Path, src: &str) -> Option<PathBuf> {
    if !src.starts_with("http://") && !src.starts_with("https://") {
        return Some(PathBuf::from(src.strip_prefix("file://").unwrap_or(src)));
    }
    let path = dir.join(format!("{:016x}.svg", fetch::fnv(src.as_bytes())));
    if !path.is_file() {
        let bytes = fetch::get(src, MAX_BYTES).ok()?;
        std::fs::create_dir_all(dir).ok()?;
        lite_core::paths::write_atomic(&path, &bytes).ok()?;
    }
    Some(path)
}

/// Decodes `bytes` no wider than `max` px (a JPEG at a reduced DCT scale).
fn decode(bytes: &[u8], max: u32) -> Option<DynamicImage> {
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

/// `img` scaled to fit in `w`×`h`, premultiplied, with rounded corners.
fn fit(img: &DynamicImage, w: u32, h: u32, round: f32) -> Option<Pixmap> {
    let (iw, ih) = img.dimensions();
    let k = (w as f32 / iw as f32).min(h as f32 / ih as f32);
    let (tw, th) = (((iw as f32 * k).round() as u32).max(1), ((ih as f32 * k).round() as u32).max(1));
    let scaled = if (tw, th) == (iw, ih) { img.to_rgba8() } else { img.resize_exact(tw, th, image::imageops::FilterType::Triangle).to_rgba8() };
    let (sw, sh) = scaled.dimensions();
    let mut data = scaled.into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u16;
        if a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u16 * a + 127) / 255) as u8;
            }
        }
    }
    let mut pm = Pixmap::from_vec(data, IntSize::from_wh(sw, sh)?)?;
    if round > 0.0 {
        lite_ui::canvas::round_corners(&mut pm, round);
    }
    Some(pm)
}
