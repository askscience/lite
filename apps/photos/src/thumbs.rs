//! Pictures made off the UI thread: grid thumbnails, the viewer's
//! screen-sized decode and the editor's preview.
//!
//! One worker thread takes jobs in priority order: the editor's preview
//! (only the latest), then the viewer's pictures (the photo on screen, then
//! its neighbours ahead), then the grid's thumbnails (the latest wanted
//! list, replaced on every paint that misses, so a fast scroll never queues
//! work for rows already gone). It answers through a channel plus a byte on
//! a socket the window polls.
//!
//! Thumbnails come from the disk cache Lite's Files keeps in
//! `~/.cache/lite/thumbnails` (same names, same sizes: a photo browsed in
//! either app is decoded once), made on a miss from a JPEG decoded straight
//! at an eighth, a quarter or half its size. The viewer decodes the photo
//! for the box it fills (`decode_for_box`, the DCT scale again), so a 12 MP
//! photo on the netbook's 1024 x 600 screen is 1.5 MB of pixels, not 48.
//!
//! The window keeps the grid pixmaps in a small LRU (about 12 MB) and the
//! viewer's in another bounded one (three pictures, 40 MB at most).

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use image::{DynamicImage, GenericImageView, RgbaImage};
use lite_photos_core::doubt::{self, Sign};
use lite_photos_core::edit::{self, Recipe};
use lite_photos_core::thumbs::{self as core_thumbs, Source};
use lite_ui::tiny_skia::{IntSize, Pixmap};

/// The memory the window keeps grid pixmaps in.
const BUDGET: usize = 12 * 1024 * 1024;
/// The viewer's pictures: at most this many, and this many bytes.
const FULL_COUNT: usize = 3;
const FULL_BUDGET: usize = 40 * 1024 * 1024;

/// A grid thumbnail: photo id and the square cell's side.
pub type Key = (i64, u32);

/// A screen-sized decode of a photo: (id, version, box width, box height).
pub type FullKey = (i64, i64, u32, u32);

#[derive(Clone, Debug)]
pub struct Req {
    pub id: i64,
    pub src: Source,
    pub cell: u32,
}

enum Job {
    Thumb(Req),
    Full(FullKey, Source),
    /// The editor's source picture, as RGBA for the recipe.
    Base(u64, Source, u32, u32),
    Render(u64, Arc<RgbaImage>, Recipe, f32),
}

enum Done {
    Thumb(Key, Option<Pixmap>, Option<Sign>),
    Full(FullKey, Option<(Pixmap, (u32, u32))>),
    Base(u64, Option<Arc<RgbaImage>>),
    Render(u64, Option<Pixmap>),
}

#[derive(Default)]
struct Queue {
    thumbs: VecDeque<Req>,
    full: VecDeque<(FullKey, Source)>,
    base: Option<(u64, Source, u32, u32)>,
    render: Option<(u64, Arc<RgbaImage>, Recipe, f32)>,
    quit: bool,
}

/// Decode times, for `LITE_UI_TRACE` and `debug stats`.
#[derive(Default, Debug, Clone, Copy)]
pub struct Stats {
    pub thumbs_cached: (u32, f32),
    pub thumbs_made: (u32, f32),
    pub full: (u32, f32),
    pub render: (u32, f32),
}

pub struct Thumbs {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    rx: Receiver<Done>,
    wake: UnixStream,
    cache: HashMap<Key, (Rc<Pixmap>, u64)>,
    bytes: usize,
    clock: u64,
    pending: HashSet<Key>,
    failed: HashSet<i64>,
    /// What the pictures made so far say of their photos.
    pub signs: HashMap<i64, Sign>,
    /// The viewer's pictures, most recent last, with the source's own size.
    pub full: Vec<(FullKey, Rc<Pixmap>, (u32, u32))>,
    full_pending: HashSet<FullKey>,
    pub full_failed: HashSet<i64>,
    pub stats: Arc<Mutex<Stats>>,
}

impl Thumbs {
    pub fn start() -> Option<Thumbs> {
        let (wake, wake_tx) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let shared = Arc::new((Mutex::new(Queue::default()), Condvar::new()));
        let (tx, rx) = channel();
        let stats = Arc::new(Mutex::new(Stats::default()));
        let (sh, st) = (shared.clone(), stats.clone());
        std::thread::Builder::new().name("thumbs".into()).spawn(move || worker(sh, tx, wake_tx, st)).ok()?;
        Some(Thumbs {
            shared,
            rx,
            wake,
            cache: HashMap::new(),
            bytes: 0,
            clock: 0,
            pending: HashSet::new(),
            failed: HashSet::new(),
            signs: HashMap::new(),
            full: Vec::new(),
            full_pending: HashSet::new(),
            full_failed: HashSet::new(),
            stats,
        })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    fn with_queue(&self, f: impl FnOnce(&mut Queue)) {
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut q);
        cv.notify_one();
    }

    /// The grid pixmap of photo `id` in a `cell` px square, when made.
    pub fn get(&mut self, id: i64, cell: u32) -> Option<Rc<Pixmap>> {
        self.clock += 1;
        let clock = self.clock;
        self.cache.get_mut(&(id, cell)).map(|(pm, used)| {
            *used = clock;
            pm.clone()
        })
    }

    /// Any grid pixmap of `id` (the viewer shows it while the real decode runs).
    pub fn any(&self, id: i64) -> Option<Rc<Pixmap>> {
        self.cache.iter().filter(|(k, _)| k.0 == id).max_by_key(|(k, _)| k.1).map(|(_, (pm, _))| pm.clone())
    }

    pub fn failed(&self, id: i64) -> bool {
        self.failed.contains(&id)
    }

    /// The thumbnails on screen that are missing: replaces what the worker
    /// still had to do.
    pub fn want(&mut self, reqs: Vec<Req>) {
        self.queue(reqs, true);
    }

    /// Adds to the worker's list (the widget's surfaces ask in turn).
    pub fn add(&mut self, reqs: Vec<Req>) {
        self.queue(reqs, false);
    }

    fn queue(&mut self, reqs: Vec<Req>, replace: bool) {
        let reqs: Vec<Req> = reqs.into_iter().filter(|r| !self.failed.contains(&r.id) && !self.cache.contains_key(&(r.id, r.cell))).collect();
        let pending = &mut self.pending;
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        if replace {
            for r in q.thumbs.drain(..) {
                pending.remove(&(r.id, r.cell));
            }
        }
        for r in reqs {
            if pending.insert((r.id, r.cell)) {
                q.thumbs.push_back(r);
            }
        }
        cv.notify_one();
    }

    /// The viewer's picture for `key`, when decoded.
    pub fn full(&mut self, key: FullKey) -> Option<(Rc<Pixmap>, (u32, u32))> {
        let i = self.full.iter().position(|(k, _, _)| *k == key)?;
        let e = self.full.remove(i);
        let out = (e.1.clone(), e.2);
        self.full.push(e);
        Some(out)
    }

    /// The best decode held of a photo (any box), for a zoom or a resize.
    pub fn full_any(&self, id: i64, ver: i64) -> Option<(Rc<Pixmap>, (u32, u32))> {
        self.full.iter().filter(|(k, _, _)| k.0 == id && k.1 == ver).max_by_key(|(_, pm, _)| pm.width()).map(|(_, pm, s)| (pm.clone(), *s))
    }

    /// Asks for viewer pictures, the first one first (it goes ahead of the
    /// neighbours asked before).
    pub fn want_full(&mut self, keys: Vec<(FullKey, Source)>) {
        let keys: Vec<(FullKey, Source)> = keys.into_iter().filter(|(k, _)| !self.full_failed.contains(&k.0) && !self.full.iter().any(|(f, _, _)| f == k)).collect();
        if keys.is_empty() {
            return;
        }
        let pending = &mut self.full_pending;
        let (lock, cv) = &*self.shared;
        let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
        for (k, _) in q.full.drain(..) {
            pending.remove(&k);
        }
        for (k, s) in keys {
            if pending.insert(k) {
                q.full.push_back((k, s));
            }
        }
        cv.notify_one();
    }

    pub fn want_base(&mut self, gen: u64, src: Source, w: u32, h: u32) {
        self.with_queue(|q| q.base = Some((gen, src, w, h)));
    }

    pub fn want_render(&mut self, gen: u64, base: Arc<RgbaImage>, r: Recipe, scale: f32) {
        self.with_queue(|q| q.render = Some((gen, base, r, scale)));
    }

    /// Takes what the worker made.
    pub fn take(&mut self) -> Vec<Made> {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        let mut out = Vec::new();
        while let Ok(d) = self.rx.try_recv() {
            match d {
                Done::Thumb(key, pm, sign) => {
                    self.pending.remove(&key);
                    self.signs.extend(sign.map(|s| (key.0, s)));
                    match pm {
                        Some(pm) => {
                            self.bytes += pm.data().len();
                            self.clock += 1;
                            if let Some((old, _)) = self.cache.insert(key, (Rc::new(pm), self.clock)) {
                                self.bytes -= old.data().len();
                            }
                            out.push(Made::Thumb(key.0));
                        }
                        None => {
                            self.failed.insert(key.0);
                        }
                    }
                }
                Done::Full(key, pm) => {
                    // A decode the viewer no longer waits for (it closed) is dropped.
                    if !self.full_pending.remove(&key) {
                        continue;
                    }
                    match pm {
                        Some((pm, size)) => {
                            self.full.retain(|(k, _, _)| *k != key);
                            self.full.push((key, Rc::new(pm), size));
                            out.push(Made::Full(key));
                        }
                        None => {
                            self.full_failed.insert(key.0);
                            out.push(Made::Full(key));
                        }
                    }
                }
                Done::Base(gen, img) => out.push(Made::Base(gen, img)),
                Done::Render(gen, pm) => out.push(Made::Render(gen, pm)),
            }
        }
        self.trim();
        out
    }

    /// Drops the least recently used pixmaps past the budgets.
    fn trim(&mut self) {
        let budget = lite_ui::canvas::picture_budget(BUDGET);
        if self.bytes > budget {
            let mut by_age: Vec<(u64, Key)> = self.cache.iter().map(|(k, (_, used))| (*used, *k)).collect();
            by_age.sort_unstable();
            for (_, k) in by_age {
                if self.bytes <= budget * 3 / 4 {
                    break;
                }
                if let Some((pm, _)) = self.cache.remove(&k) {
                    self.bytes -= pm.data().len();
                }
            }
        }
        let full_bytes = |v: &Vec<(FullKey, Rc<Pixmap>, (u32, u32))>| v.iter().map(|(_, pm, _)| pm.data().len()).sum::<usize>();
        while self.full.len() > FULL_COUNT || (self.full.len() > 1 && full_bytes(&self.full) > FULL_BUDGET) {
            self.full.remove(0);
        }
    }

    /// Forget every picture of `id` (rotated, edited).
    pub fn forget(&mut self, id: i64) {
        let keys: Vec<Key> = self.cache.keys().filter(|k| k.0 == id).copied().collect();
        for k in keys {
            if let Some((pm, _)) = self.cache.remove(&k) {
                self.bytes -= pm.data().len();
            }
        }
        self.full.retain(|(k, _, _)| k.0 != id);
        self.failed.remove(&id);
        self.full_failed.remove(&id);
    }

    /// Drops the viewer's pictures (the viewer closed).
    pub fn drop_full(&mut self) {
        self.full.clear();
        self.with_queue(|q| q.full.clear());
        self.full_pending.clear();
    }

    /// Bytes of pixmaps held (grid, viewer).
    pub fn held(&self) -> (usize, usize) {
        (self.bytes, self.full.iter().map(|(_, pm, _)| pm.data().len()).sum())
    }
}

/// What arrived from the worker.
pub enum Made {
    Thumb(i64),
    Full(FullKey),
    Base(u64, Option<Arc<RgbaImage>>),
    Render(u64, Option<Pixmap>),
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        self.with_queue(|q| q.quit = true);
    }
}

fn trace() -> bool {
    std::env::var_os("LITE_UI_TRACE").is_some()
}

fn worker(shared: Arc<(Mutex<Queue>, Condvar)>, tx: Sender<Done>, mut wake: UnixStream, stats: Arc<Mutex<Stats>>) {
    let dir = core_thumbs::cache_dir();
    loop {
        let job = {
            let (lock, cv) = &*shared;
            let mut q = lock.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if q.quit {
                    return;
                }
                if let Some((g, b, r, s)) = q.render.take() {
                    break Job::Render(g, b, r, s);
                }
                if let Some((g, s, w, h)) = q.base.take() {
                    break Job::Base(g, s, w, h);
                }
                if let Some((k, s)) = q.full.pop_front() {
                    break Job::Full(k, s);
                }
                if let Some(r) = q.thumbs.pop_front() {
                    break Job::Thumb(r);
                }
                q = cv.wait(q).unwrap_or_else(|e| e.into_inner());
            }
        };
        let t0 = Instant::now();
        let ms = || t0.elapsed().as_secs_f32() * 1000.0;
        let add = |slot: fn(&mut Stats) -> &mut (u32, f32), v: f32| {
            if let Ok(mut s) = stats.lock() {
                let e = slot(&mut s);
                e.0 += 1;
                e.1 += v;
            }
        };
        let done = match job {
            Job::Thumb(r) => {
                let b = core_thumbs::bucket(r.cell, r.cell);
                let made = core_thumbs::load(&dir, &r.src, b);
                let mut pm = made.as_ref().and_then(|(img, _)| cover(img, r.cell, r.cell));
                if let Some(pm) = &mut pm {
                    // The corners are cut here, once, not by each paint.
                    lite_ui::canvas::round_corners(pm, lite_ui::media::Shape::Square.radius(r.cell as f32));
                }
                let made_new = made.as_ref().is_some_and(|(_, m)| *m);
                let t = ms();
                add(if made_new { |s: &mut Stats| &mut s.thumbs_made } else { |s: &mut Stats| &mut s.thumbs_cached }, t);
                if trace() {
                    eprintln!("lite-photos: thumb {} {}px {} in {t:.1} ms", r.id, r.cell, if made_new { "made" } else { "cached" });
                }
                let sign = made.filter(|_| r.src.kind == lite_photos_core::media::Kind::Photo).map(|(img, _)| doubt::sign(&img.to_rgba8()));
                Done::Thumb((r.id, r.cell), pm, sign)
            }
            Job::Full(key, src) => {
                let img = core_thumbs::decode_for_box(&src, key.2, key.3);
                let size = core_thumbs::dimensions(&src.path).map(|(w, h)| if lite_photos_core::meta::swaps_axes(src.orientation) ^ (src.rotation.rem_euclid(180) == 90) { (h, w) } else { (w, h) });
                let pm = img.and_then(|img| {
                    let fitted = fit_within(img, key.2, key.3);
                    let s = size.unwrap_or(fitted.dimensions());
                    to_pixmap(fitted.to_rgba8()).map(|pm| (pm, s))
                });
                let t = ms();
                add(|s| &mut s.full, t);
                if trace() {
                    eprintln!("lite-photos: full {} for {}x{} in {t:.1} ms", key.0, key.2, key.3);
                }
                Done::Full(key, pm)
            }
            Job::Base(gen, src, w, h) => {
                let img = core_thumbs::decode_for_box(&src, w, h).map(|img| Arc::new(fit_within(img, w, h).to_rgba8()));
                Done::Base(gen, img)
            }
            Job::Render(gen, base, recipe, scale) => {
                let out = edit::render((*base).clone(), &recipe, scale);
                let pm = to_pixmap(out);
                let t = ms();
                add(|s| &mut s.render, t);
                if trace() {
                    eprintln!("lite-photos: preview {}x{} in {t:.1} ms", base.width(), base.height());
                }
                Done::Render(gen, pm)
            }
        };
        if tx.send(done).is_err() {
            return;
        }
        let _ = wake.write(&[1]);
    }
}

/// `img` no bigger than the box (decodes come at a DCT scale at or above it).
/// The photo for the head of a page, from the disk cache. Runs on the heads' own worker.
pub fn whole(src: &Source) -> Option<Pixmap> {
    let (img, _) = core_thumbs::load(&core_thumbs::cache_dir(), src, 1024)?;
    to_pixmap(img.to_rgba8())
}

pub fn fit_within(img: DynamicImage, w: u32, h: u32) -> DynamicImage {
    let (iw, ih) = img.dimensions();
    if iw <= w.max(1) && ih <= h.max(1) {
        return img;
    }
    let s = (w as f32 / iw as f32).min(h as f32 / ih as f32);
    let (nw, nh) = (((iw as f32 * s).round() as u32).max(1), ((ih as f32 * s).round() as u32).max(1));
    DynamicImage::ImageRgba8(image::imageops::resize(&img.to_rgba8(), nw, nh, image::imageops::FilterType::Triangle))
}

/// An RGBA image as a premultiplied pixmap.
pub fn to_pixmap(img: RgbaImage) -> Option<Pixmap> {
    let (w, h) = img.dimensions();
    let mut data = img.into_raw();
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

/// `img` cut to the shape of `w` x `h` (centred) and scaled to it.
pub fn cover(img: &DynamicImage, w: u32, h: u32) -> Option<Pixmap> {
    let (w, h) = (w.max(1), h.max(1));
    let (sw, sh) = img.dimensions();
    if sw == 0 || sh == 0 {
        return None;
    }
    let want = w as f32 / h as f32;
    let have = sw as f32 / sh as f32;
    let (cw, ch) = if have > want { (((sh as f32) * want).round().max(1.0) as u32, sh) } else { (sw, ((sw as f32) / want).round().max(1.0) as u32) };
    let (cw, ch) = (cw.min(sw), ch.min(sh));
    let cut = img.crop_imm((sw - cw) / 2, (sh - ch) / 2, cw, ch);
    let scaled = if (cw, ch) == (w, h) { cut.to_rgba8() } else { image::imageops::resize(&cut.to_rgba8(), w, h, image::imageops::FilterType::Triangle) };
    to_pixmap(scaled)
}
