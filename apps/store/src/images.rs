//! Icons and screenshots made off the UI thread, at the size they have on the screen.
//!
//! The window hands over what it would draw now (replacing the previous
//! list, so a fast scroll never queues pictures already gone). A few worker
//! threads, started on demand and gone after half a minute with nothing to do,
//! read each source (a file of the system's icon caches, or an AppStream URL
//! fetched once and kept as it came in `~/.cache/lite/store/media2`, with a copy of
//! at most [`MEDIUM`] px beside a large one, so a page opens as fast as with small
//! pictures), and answers with a premultiplied pixmap of the device pixels drawn,
//! through a channel and a byte on a socket the window polls. The window keeps the
//! pixmaps in a small LRU, and the viewer's apart: one, made from the full picture,
//! dropped when the viewer closes. Reductions read a PNG row by row
//! ([`crate::resample`]), so a large screenshot never lies whole in memory.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use image::ImageDecoder;
use lite_store_core::fetch::{self, Miss};
use lite_store_core::media;
use lite_ui::tiny_skia::Pixmap;

use crate::resample::{self, Rows};

/// The longest side of the copy kept beside a larger picture, for shelves and heads.
const MEDIUM: u32 = 1280;
/// The folder of the kept pictures, and the ones of earlier versions, thrown away: they
/// held reduced copies in place of the pictures.
const MEDIA: &str = "media2";
const MEDIA_OLD: [&str; 1] = ["media"];
const MAX_PIXELS: u64 = 40_000_000;
const MAX_BYTES: usize = 8 << 20;
/// Memory the window keeps pixmaps in.
const BUDGET: usize = 8 << 20;
const DISK_BUDGET: u64 = 120 << 20;
/// Requests waiting at most: about two screens of pictures.
const QUEUE_MAX: usize = 32;
const IDLE: Duration = Duration::from_secs(30);
/// Pictures fetched at once. They wait for the network; one at a time is decoded.
const WORKERS: usize = 4;
/// A picture the network did not bring is asked for again after this, then after twice as
/// long each time; the window wakes for it so many times.
const RETRY: Duration = Duration::from_secs(15);
const RETRIES: u32 = 5;

/// A picture: its source (a path or a URL), the box it is drawn in (`w`, `h`:
/// it fits inside, keeping its shape) and the corner radius, all in device pixels.
pub type Key = (String, u32, u32, u32);

/// What is known of a picture that did not come.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Failure {
    /// The server does not have it, or it is no picture: not again in this session.
    Gone,
    /// The network failed it so many times: not before then.
    Waits(u32, Instant),
    /// It may be asked for again.
    Again(u32),
}

/// The key, whether it is the viewer's, and the picture.
struct Done(Key, bool, Result<Pixmap, Miss>);

/// The viewer's picture: what it asked for last, and what came (for a moment the same
/// picture at the size before, while the window is resized).
struct Large {
    key: Key,
    made: Option<Rc<Pixmap>>,
    asked: bool,
}

#[derive(Default)]
struct Queue {
    reqs: VecDeque<Key>,
    /// The viewer's, before all others.
    large: Option<Key>,
    running: usize,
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
    failed: HashMap<String, Failure>,
    /// How many pictures came after the network had failed them (see [`Images::recovered`]).
    recovered: u32,
    wanted: Vec<Key>,
    large: Option<Large>,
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
            failed: HashMap::new(),
            recovered: 0,
            wanted: Vec::new(),
            large: None,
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
        if !self.failed(&key.0) {
            self.wanted.push(key);
        }
        None
    }

    /// The picture of the viewer, made from the full one to fit the key's box, never
    /// larger than it is. One at a time, outside the cache; see [`Images::close_large`].
    pub fn large(&mut self, key: Key) -> Option<Rc<Pixmap>> {
        match &mut self.large {
            Some(l) if l.key == key => {}
            Some(l) if l.key.0 == key.0 => (l.key, l.asked) = (key, false),
            l => *l = Some(Large { key, made: None, asked: false }),
        }
        self.large.as_ref().and_then(|l| l.made.clone())
    }

    /// The viewer is closed: its picture goes.
    pub fn close_large(&mut self) {
        if self.large.take().is_some() {
            self.shared.0.lock().unwrap_or_else(|e| e.into_inner()).large = None;
        }
    }

    /// Whether `src` could not be fetched or decoded, and is not to be asked for now.
    pub fn failed(&self, src: &str) -> bool {
        match self.failed.get(src) {
            Some(Failure::Gone) => true,
            Some(Failure::Waits(_, until)) => *until > Instant::now(),
            _ => false,
        }
    }

    /// Goes up when a picture comes that the network had failed: others may come too.
    pub fn recovered(&self) -> u32 {
        self.recovered
    }

    /// When the window should paint again to ask for a failed picture: see [`Images::due`].
    pub fn retry_in(&self) -> Option<Duration> {
        self.failed.values().filter_map(|f| if let Failure::Waits(n, until) = f { (*n <= RETRIES).then_some(*until) } else { None }).min().map(|t| t.saturating_duration_since(Instant::now()))
    }

    /// Whether failed pictures may be asked for again since the last time.
    pub fn due(&mut self) -> bool {
        let now = Instant::now();
        let mut any = false;
        for f in self.failed.values_mut() {
            if let Failure::Waits(n, until) = f {
                if *until <= now {
                    any = true;
                    *f = Failure::Again(*n);
                }
            }
        }
        any
    }

    fn miss(&mut self, src: String, why: Miss) {
        let next = match (why, self.failed.get(&src)) {
            (Miss::Gone(_), _) => Failure::Gone,
            (Miss::Failed(_), Some(Failure::Waits(n, _) | Failure::Again(n))) => Failure::Waits(n + 1, Instant::now() + RETRY * (1 << (*n).min(5))),
            (Miss::Failed(_), _) => Failure::Waits(1, Instant::now() + RETRY),
        };
        self.failed.insert(src, next);
    }

    fn came(&mut self, src: &str) {
        if self.failed.remove(src).is_some() {
            self.recovered += 1;
        }
    }

    /// Sends what the last paint missed to the worker, after each paint.
    /// The queue keeps the newest requests: pictures scrolled past long ago
    /// are dropped before they are made.
    pub fn flush(&mut self) {
        let blocked = self.large.as_ref().is_some_and(|l| self.failed(&l.key.0));
        let large = self.large.as_mut().filter(|l| !l.asked && !blocked).map(|l| {
            l.asked = true;
            l.key.clone()
        });
        if self.wanted.is_empty() && large.is_none() {
            return;
        }
        let keys = std::mem::take(&mut self.wanted);
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        let new: Vec<Key> = keys.into_iter().filter(|k| !self.cache.contains_key(k) && !self.asked.contains(k)).collect();
        if new.is_empty() && large.is_none() {
            return;
        }
        if large.is_some() {
            q.large = large;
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
        while q.running < WORKERS.min(q.reqs.len() + q.large.is_some() as usize) {
            let (sh, tx, tell, first) = (self.shared.clone(), self.tx.clone(), self.tell.clone(), q.running == 0);
            if std::thread::Builder::new().name("images".into()).spawn(move || worker(sh, tx, tell, first)).is_err() {
                break;
            }
            q.running += 1;
        }
        cv.notify_all();
    }

    /// Takes the finished pictures: whether any arrived.
    pub fn take(&mut self) -> bool {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        let mut any = false;
        while let Ok(Done(key, large, pm)) = self.rx.try_recv() {
            any = true;
            if large {
                match pm {
                    Ok(pm) => {
                        self.came(&key.0);
                        if let Some(l) = self.large.as_mut().filter(|l| l.key == key) {
                            l.made = Some(Rc::new(pm));
                        }
                    }
                    Err(e) => {
                        if let Some(l) = self.large.as_mut().filter(|l| l.key == key) {
                            l.asked = false;
                        }
                        self.miss(key.0, e);
                    }
                }
                continue;
            }
            self.asked.remove(&key);
            match pm {
                Ok(pm) => {
                    self.came(&key.0);
                    self.clock += 1;
                    self.bytes += pm.data().len();
                    self.cache.insert(key, (Rc::new(pm), self.clock));
                }
                Err(e) => self.miss(key.0, e),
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

fn worker(shared: Arc<(Mutex<Queue>, Condvar)>, tx: Sender<Done>, tell: Arc<Mutex<UnixStream>>, first: bool) {
    let dir = lite_store_core::cache_dir().join(MEDIA);
    if first {
        for old in MEDIA_OLD {
            let _ = std::fs::remove_dir_all(lite_store_core::cache_dir().join(old));
        }
        fetch::trim_dir(&dir, DISK_BUDGET);
    }
    let timing = std::env::var_os("LITE_STORE_TIMING").is_some();
    loop {
        let (key, large) = {
            let (lock, cv) = &*shared;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if let Some(k) = q.large.take() {
                    break (k, true);
                }
                if let Some(k) = q.reqs.pop_front() {
                    break (k, false);
                }
                let (g, timeout) = match cv.wait_timeout(q, IDLE) {
                    Ok(r) => r,
                    Err(_) => return,
                };
                q = g;
                if timeout.timed_out() && q.reqs.is_empty() && q.large.is_none() {
                    q.running -= 1;
                    if q.running == 0 {
                        fetch::rest();
                    }
                    return;
                }
            }
        };
        let from = Instant::now();
        let out = make(&dir, &key, large);
        if timing {
            let size = out.as_ref().map_or((0, 0), |p| (p.width(), p.height()));
            eprintln!("lite-store: {} {}x{} in {} ms: {}", if large { "viewer" } else { "picture" }, size.0, size.1, from.elapsed().as_millis(), key.0);
        }
        let _ = tx.send(Done(key, large, out));
        if let Ok(mut s) = tell.lock() {
            let _ = s.write_all(b"1");
        }
    }
}

fn unusable(src: &str) -> Miss {
    Miss::Gone(format!("{src}: not a picture"))
}

fn make(dir: &Path, key: &Key, large: bool) -> Result<Pixmap, Miss> {
    let (src, w, h, round) = (&key.0, key.1, key.2, key.3);
    let mut pm = if src.ends_with(".svg") {
        lite_ui::image::load_icon(&svg(dir, src)?, w.min(h)).ok_or_else(|| unusable(src))?
    } else {
        scaled(&file(dir, src)?, !large, |iw, ih| {
            let k = (w as f32 / iw as f32).min(h as f32 / ih as f32);
            if large { k.min(1.0) } else { k }
        })
        .ok_or_else(|| unusable(src))?
    };
    if round > 0 {
        lite_ui::canvas::round_corners(&mut pm, round as f32);
    }
    Ok(pm)
}

/// The screenshot `src` for the head of a page of `w` x `h` device pixels, which it covers
/// (never larger than it is), or `small` when the large one does not come. Runs on the
/// heads' own worker.
pub fn whole(src: &str, small: &str, (w, h): (u32, u32)) -> Option<Pixmap> {
    let dir = lite_store_core::cache_dir().join(MEDIA);
    let of = |src: &str| scaled(&file(&dir, src).ok()?, true, |iw, ih| (w as f32 / iw as f32).max(h as f32 / ih as f32).min(1.0));
    of(src).or_else(|| of(small))
}

/// The file of a picture: its own, or the one kept of a remote one, as it was sent.
fn file(dir: &Path, src: &str) -> Result<PathBuf, Miss> {
    if !src.starts_with("http://") && !src.starts_with("https://") {
        return Ok(PathBuf::from(src.strip_prefix("file://").unwrap_or(src)));
    }
    let path = dir.join(format!("{:016x}", fetch::fnv(src.as_bytes())));
    // The head and the shelf show the same one: fetched once.
    let _one = media::alone(&path.to_string_lossy());
    if !path.is_file() {
        keep(&path, src)?;
    }
    Ok(path)
}

/// Fetches `src` into `path`, with its medium copy when it is much larger.
fn keep(path: &Path, src: &str) -> Result<(), Miss> {
    let bytes = media::get(&path.with_file_name("moved"), src, MAX_BYTES)?;
    let (w, h) = dimensions(&bytes).ok_or_else(|| unusable(src))?;
    let full = |e: std::io::Error| Miss::Failed(format!("{}: {e}", path.display()));
    std::fs::create_dir_all(path.parent().unwrap_or(path)).map_err(full)?;
    // A picture not much larger than the copy would be is read as it is.
    let k = MEDIUM as f32 / w.max(h) as f32;
    if k < 0.8 {
        let copy = pixmap(&bytes, |_, _| k).and_then(|pm| encoded(&pm)).ok_or_else(|| unusable(src))?;
        lite_core::paths::write_atomic(&medium(path), &copy).map_err(full)?;
    }
    lite_core::paths::write_atomic(path, &bytes).map_err(full)
}

fn medium(path: &Path) -> PathBuf {
    path.with_extension("medium")
}

/// The picture in `path` made `factor(width, height)` times its size; from its medium copy
/// when that is `enough`, asked for, and has the pixels.
fn scaled(path: &Path, enough: bool, factor: impl Fn(u32, u32) -> f32) -> Option<Pixmap> {
    if enough {
        // Larger than the copy: the full picture.
        if let Some(pm) = std::fs::read(medium(path)).ok().filter(|b| dimensions(b).is_some_and(|(w, h)| factor(w, h) <= 1.0)).and_then(|b| pixmap(&b, &factor)) {
            return Some(pm);
        }
    }
    pixmap(&std::fs::read(path).ok()?, factor)
}

/// The file of a drawing: its own, or the one kept of a remote one.
fn svg(dir: &Path, src: &str) -> Result<PathBuf, Miss> {
    if !src.starts_with("http://") && !src.starts_with("https://") {
        return Ok(PathBuf::from(src.strip_prefix("file://").unwrap_or(src)));
    }
    let path = dir.join(format!("{:016x}.svg", fetch::fnv(src.as_bytes())));
    if !path.is_file() {
        let bytes = media::get(&dir.join("moved"), src, MAX_BYTES)?;
        let full = |e: std::io::Error| Miss::Failed(format!("{}: {e}", path.display()));
        std::fs::create_dir_all(dir).map_err(full)?;
        lite_core::paths::write_atomic(&path, &bytes).map_err(full)?;
    }
    Ok(path)
}

/// The size of the picture in `bytes`, unless it has none or too many pixels.
fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let (w, h) = image::io::Reader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;
    (w > 0 && h > 0 && w as u64 * h as u64 <= MAX_PIXELS).then_some((w, h))
}

/// `bytes` decoded and made `factor(width, height)` times their size, premultiplied: a PNG
/// row by row, a JPEG at a reduced DCT scale that still leaves the filter twice the pixels.
fn pixmap(bytes: &[u8], factor: impl Fn(u32, u32) -> f32) -> Option<Pixmap> {
    // One at a time, whatever number of workers waits for downloads: a photograph is
    // decoded whole.
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let (w, h) = dimensions(bytes)?;
    let k = factor(w, h);
    let to = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
    match image::guess_format(bytes).ok()? {
        image::ImageFormat::Png => {
            let dec = image::codecs::png::PngDecoder::new(std::io::Cursor::new(bytes)).ok()?;
            let color = dec.color_type();
            if matches!(color, image::ColorType::L8 | image::ColorType::La8 | image::ColorType::Rgb8 | image::ColorType::Rgba8) {
                #[allow(deprecated)] // the only way in image 0.24 to have a PNG's rows one at a time
                let mut rows = dec.into_reader().ok()?;
                return resample::fit(Rows { read: &mut rows, channels: color.channel_count() as usize, size: (w, h) }, to);
            }
        }
        image::ImageFormat::Jpeg => {
            let mut dec = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(bytes)).ok()?;
            let side = |v: u32| (2 * v).min(u16::MAX as u32) as u16;
            dec.scale(side(to.0), side(to.1)).ok()?;
            let img = image::DynamicImage::from_decoder(dec).ok()?.into_rgb8();
            return resample::fit(Rows { read: &mut img.as_raw().as_slice(), channels: 3, size: img.dimensions() }, to);
        }
        _ => {}
    }
    let img = image::load_from_memory(bytes).ok()?.into_rgba8();
    resample::fit(Rows { read: &mut img.as_raw().as_slice(), channels: 4, size: img.dimensions() }, to)
}

/// `pm` as a file: a JPEG with its colors whole (4:4:4), a PNG where it is see-through.
fn encoded(pm: &Pixmap) -> Option<Vec<u8>> {
    if pm.pixels().iter().any(|p| p.alpha() < 255) {
        return pm.encode_png().ok();
    }
    let rgb: Vec<u8> = pm.data().as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92).encode(&rgb, pm.width(), pm.height(), image::ColorType::Rgb8).ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A screenshot of `w` x `h`: stripes one pixel wide in its left half, grey in the right.
    fn striped(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_fn(w, h, |x, _| image::Rgb(if x >= w / 2 { [128; 3] } else if x % 2 == 0 { [255; 3] } else { [0; 3] }));
        let mut out = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageOutputFormat::Png).unwrap();
        out
    }

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lite-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_viewer_has_the_full_picture_and_the_shelf_the_copy() {
        let dir = folder("viewer");
        let shot = dir.join("shot.png");
        std::fs::write(&shot, striped(2560, 1600)).unwrap();
        let path = dir.join("kept");
        keep(&path, &format!("file://{}", shot.display())).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), std::fs::read(&shot).unwrap(), "kept as it was sent");
        assert_eq!(dimensions(&std::fs::read(medium(&path)).unwrap()), Some((1280, 800)));
        // On a screen with room for all of it, pixel for pixel: the stripes are there.
        let full = make(&dir, &(path.display().to_string(), 3000, 1700, 0), true).unwrap();
        assert_eq!((full.width(), full.height()), (2560, 1600), "never larger than it is");
        assert_eq!([full.pixel(10, 9).unwrap().red(), full.pixel(11, 9).unwrap().red()], [255, 0]);
        let window = make(&dir, &(path.display().to_string(), 1488, 900, 0), true).unwrap();
        assert_eq!((window.width(), window.height()), (1440, 900));
        // The shelf at scale 2.
        let shelf = make(&dir, &(path.display().to_string(), 704, 440, 30), false).unwrap();
        assert_eq!((shelf.width(), shelf.height()), (704, 440));
        assert_eq!(shelf.pixel(0, 0).unwrap().alpha(), 0, "round corners");
        assert!(shelf.pixel(500, 200).unwrap().red().abs_diff(128) <= 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_small_picture_has_no_copy() {
        let dir = folder("small");
        let shot = dir.join("shot.png");
        std::fs::write(&shot, striped(840, 1520)).unwrap();
        let path = dir.join("kept");
        keep(&path, &format!("file://{}", shot.display())).unwrap();
        assert!(!medium(&path).exists());
        std::fs::write(&shot, b"no picture").unwrap();
        assert!(matches!(keep(&dir.join("bad"), &format!("file://{}", shot.display())), Err(Miss::Gone(_))));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_new_window_size_keeps_the_picture_shown_and_a_closed_viewer_drops_it() {
        let mut im = Images::new().unwrap();
        let key = |src: &str, w: u32| (src.to_string(), w, 500, 0);
        assert!(im.large(key("a", 800)).is_none());
        im.large.as_mut().unwrap().made = Pixmap::new(8, 5).map(Rc::new);
        assert!(im.large(key("a", 900)).is_some(), "the last one until the next is made");
        assert!(!im.large.as_ref().unwrap().asked);
        assert!(im.large(key("b", 900)).is_none(), "another picture: one at a time");
        im.close_large();
        assert!(im.large.is_none());
    }

    #[test]
    fn a_picture_the_network_failed_is_asked_for_again() {
        let mut im = Images::new().unwrap();
        let key = |src: &str| (src.to_string(), 8, 8, 0);
        im.miss("a".into(), Miss::Failed("no network".into()));
        im.miss("b".into(), Miss::Gone("404".into()));
        assert!(im.failed("a") && im.failed("b"));
        assert!(im.get(key("a")).is_none() && im.wanted.is_empty(), "not at once");
        assert!(im.retry_in().is_some_and(|t| t <= RETRY));
        assert!(!im.due());
        im.failed.insert("a".into(), Failure::Waits(1, Instant::now()));
        assert!(im.due(), "the window paints again");
        assert!(im.get(key("a")).is_none() && im.wanted.len() == 1);
        assert!(im.failed("b") && im.retry_in().is_none(), "a missing one is not");
        im.miss("a".into(), Miss::Failed("no network".into()));
        assert!(im.retry_in().is_some_and(|t| t > RETRY), "later each time");
        im.came("a");
        assert_eq!((im.failed("a"), im.recovered()), (false, 1));
    }
}
