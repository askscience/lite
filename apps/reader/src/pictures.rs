//! Covers and the pictures inside books, decoded off the UI thread.
//!
//! The window asks for what it would draw now, at the size it draws it; one
//! worker reads the cover (or the picture) from the book, decodes it no
//! larger than needed (a JPEG straight at a reduced DCT scale), scales it to
//! the box and answers with a premultiplied pixmap. Covers are also kept on
//! disk at that size (`~/.cache/lite/reader/covers`, raw pixels: reading one
//! back is a copy), so a library opens without decoding. The window keeps the
//! pixmaps in two small LRUs.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use image::{DynamicImage, GenericImageView};
use lite_reader_core::book;
use lite_ui::tiny_skia::{IntSize, Pixmap};

use crate::worker::{Reply, Worker};

/// Pixels a source may have before decoding is refused.
const MAX_PIXELS: u64 = 40_000_000;

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct CoverKey {
    pub id: String,
    pub stamp: i64,
    /// The size on screen in device pixels, and the radius of the corners.
    pub w: u32,
    pub h: u32,
    pub r: u32,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub struct ImageKey {
    pub book: PathBuf,
    pub path: String,
    pub w: u32,
    pub h: u32,
}

pub enum Job {
    Cover(CoverKey, PathBuf),
    Image(ImageKey),
}

pub enum Answer {
    Cover(CoverKey, Option<Pixmap>),
    Image(ImageKey, Option<Pixmap>),
}

pub struct Lru<K> {
    map: HashMap<K, (Rc<Pixmap>, u64)>,
    bytes: usize,
    budget: usize,
    clock: u64,
}

impl<K: Clone + Eq + Hash> Lru<K> {
    pub fn new(budget: usize) -> Lru<K> {
        Lru { map: HashMap::new(), bytes: 0, budget, clock: 0 }
    }

    pub fn get(&mut self, k: &K) -> Option<Rc<Pixmap>> {
        self.clock += 1;
        let c = self.clock;
        self.map.get_mut(k).map(|e| {
            e.1 = c;
            e.0.clone()
        })
    }

    pub fn put(&mut self, k: K, p: Pixmap) {
        self.clock += 1;
        self.bytes += p.data().len();
        if let Some((old, _)) = self.map.insert(k, (Rc::new(p), self.clock)) {
            self.bytes -= old.data().len();
        }
        let budget = lite_ui::canvas::picture_budget(self.budget);
        while self.bytes > budget && self.map.len() > 1 {
            let Some(oldest) = self.map.iter().min_by_key(|(_, (_, u))| *u).map(|(k, _)| k.clone()) else { break };
            if let Some((p, _)) = self.map.remove(&oldest) {
                self.bytes -= p.data().len();
            }
        }
    }

    fn clear(&mut self) {
        self.map.clear();
        self.bytes = 0;
    }
}

pub struct Pictures {
    worker: Worker<Job, Answer>,
    covers: Lru<CoverKey>,
    images: Lru<ImageKey>,
    /// Asked and not answered yet, or answered with nothing.
    asked: HashSet<CoverKey>,
    asked_images: HashSet<ImageKey>,
}

impl Pictures {
    pub fn new() -> Pictures {
        let slow = lite_ui::machine::is_slow();
        Pictures {
            worker: Worker::spawn("reader-pictures", || (), |_, job, reply: &Reply<Answer>| reply.send(make(job))),
            covers: Lru::new(if slow { 4 << 20 } else { 8 << 20 }),
            images: Lru::new(if slow { 6 << 20 } else { 12 << 20 }),
            asked: HashSet::new(),
            asked_images: HashSet::new(),
        }
    }

    pub fn fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.worker.fd()
    }

    pub fn busy(&self) -> bool {
        self.worker.busy()
    }

    /// The cover if it is here; otherwise it is asked for (once).
    pub fn cover(&mut self, key: &CoverKey, path: &Path) -> Option<Rc<Pixmap>> {
        if let Some(p) = self.covers.get(key) {
            return Some(p);
        }
        if self.asked.insert(key.clone()) {
            self.worker.send(Job::Cover(key.clone(), path.to_path_buf()));
        }
        None
    }

    /// The cover of a book without one: LiteAura's gradient in the hue of its title.
    pub fn blank(&mut self, key: &CoverKey, title: &str) -> Option<Rc<Pixmap>> {
        if let Some(p) = self.covers.get(key) {
            return Some(p);
        }
        self.covers.put(key.clone(), crate::widget::placeholder(crate::widget::hue_for(title) as f32, key.w, key.h, key.r as f32)?);
        self.covers.get(key)
    }

    pub fn image(&mut self, key: &ImageKey) -> Option<Rc<Pixmap>> {
        if let Some(p) = self.images.get(key) {
            return Some(p);
        }
        if self.asked_images.insert(key.clone()) {
            self.worker.urgent(Job::Image(key.clone()));
        }
        None
    }

    /// Covers not drawn any more are not made (a fast scroll).
    pub fn keep_covers(&mut self, wanted: &HashSet<CoverKey>) {
        let mut dropped = Vec::new();
        self.worker.retain(|j| match j {
            Job::Cover(k, _) if !wanted.contains(k) => {
                dropped.push(k.clone());
                false
            }
            _ => true,
        });
        for k in dropped {
            self.asked.remove(&k);
        }
    }

    /// Answers that came: true when something new can be drawn.
    pub fn take(&mut self) -> bool {
        let mut any = false;
        for a in self.worker.take() {
            match a {
                Answer::Cover(k, Some(p)) => {
                    self.covers.put(k, p);
                    any = true;
                }
                Answer::Image(k, Some(p)) => {
                    self.images.put(k, p);
                    any = true;
                }
                // Nothing to draw: the placeholder stays (asked stays set).
                Answer::Cover(..) | Answer::Image(..) => {}
            }
        }
        any
    }

    /// A book closed: its pictures go.
    pub fn drop_images(&mut self) {
        self.images.clear();
        self.asked_images.clear();
        self.worker.retain(|j| !matches!(j, Job::Image(_)));
    }

    /// A cover changed (a reflow): ask again.
    pub fn forget_cover(&mut self, id: &str) {
        self.asked.retain(|k| k.id != id);
        self.covers.map.retain(|k, _| k.id != id);
    }
}

fn make(job: Job) -> Answer {
    match job {
        Job::Cover(k, path) => {
            let p = cover(&k, &path);
            Answer::Cover(k, p)
        }
        Job::Image(k) => {
            let p = book::load(&k.book).ok().and_then(|l| l.book.resource(&k.path).ok()).and_then(|(_, bytes)| decode(&bytes, k.w.max(k.h))).and_then(|img| scaled(&img, k.w, k.h));
            Answer::Image(k, p)
        }
    }
}

pub fn covers_dir() -> PathBuf {
    crate::data::cache_dir().join("covers")
}

fn cover_file(k: &CoverKey) -> PathBuf {
    covers_dir().join(format!("{}-{}-{}x{}r{}.rgba", k.id, k.stamp, k.w, k.h, k.r))
}

/// Covers smaller than this (the one in the bar) are not kept on disk.
const KEPT: u32 = 64;

/// The whole cover of a book, for the head of the page.
pub fn whole(path: &Path) -> Option<Pixmap> {
    let (_, bytes) = book::open(path).ok()?.cover_bytes()?;
    premultiplied(decode(&bytes, 1600)?.to_rgba8())
}

/// A cover at its box size: from the disk cache, else from the book.
pub fn cover(k: &CoverKey, path: &Path) -> Option<Pixmap> {
    let file = cover_file(k);
    if let Ok(bytes) = std::fs::read(&file) {
        if bytes.len() == 8 + (k.w * k.h * 4) as usize {
            return Pixmap::from_vec(bytes[8..].to_vec(), IntSize::from_wh(k.w, k.h)?);
        }
    }
    // The structure only (not the shared cache: covers must not evict the open book).
    let b = book::open(path).ok()?;
    let (_, bytes) = b.cover_bytes()?;
    let img = decode(&bytes, k.w.max(k.h) * 2)?;
    let mut pm = cover_fit(&img, k.w, k.h)?;
    lite_ui::canvas::round_corners(&mut pm, k.r as f32);
    if k.w < KEPT {
        return Some(pm);
    }
    let mut out = Vec::with_capacity(8 + pm.data().len());
    out.extend_from_slice(&k.w.to_le_bytes());
    out.extend_from_slice(&k.h.to_le_bytes());
    out.extend_from_slice(pm.data());
    let dir = covers_dir();
    let _ = std::fs::create_dir_all(&dir);
    // One size per book on disk: the sizes a window had before go.
    let prefix = format!("{}-", k.id);
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().starts_with(&prefix) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let _ = lite_core::paths::write_atomic(&file, &out);
    Some(pm)
}

/// Decodes a picture no wider or taller than about `max` (a JPEG at a reduced DCT scale).
pub fn decode(bytes: &[u8], max: u32) -> Option<DynamicImage> {
    let reader = image::io::Reader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let format = reader.format()?;
    let (w, h) = image::io::Reader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()?;
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_PIXELS {
        return None;
    }
    if format == image::ImageFormat::Jpeg {
        let mut dec = image::codecs::jpeg::JpegDecoder::new(std::io::Cursor::new(bytes)).ok()?;
        let side = max.clamp(1, u16::MAX as u32) as u16;
        dec.scale(side, side).ok()?;
        DynamicImage::from_decoder(dec).ok()
    } else {
        reader.decode().ok()
    }
}

fn premultiplied(rgba: image::RgbaImage) -> Option<Pixmap> {
    let (w, h) = rgba.dimensions();
    let mut data = rgba.into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u32;
        if a < 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    Pixmap::from_vec(data, IntSize::from_wh(w, h)?)
}

/// The whole picture in `w` x `h`.
pub fn scaled(img: &DynamicImage, w: u32, h: u32) -> Option<Pixmap> {
    let (iw, ih) = img.dimensions();
    let r = if (iw, ih) == (w, h) { img.to_rgba8() } else { img.resize_exact(w.max(1), h.max(1), image::imageops::FilterType::Triangle).to_rgba8() };
    premultiplied(r)
}

/// The picture cut to fill `w` x `h` (a cover in its frame).
pub fn cover_fit(img: &DynamicImage, w: u32, h: u32) -> Option<Pixmap> {
    let (iw, ih) = img.dimensions();
    let k = (w as f32 / iw as f32).max(h as f32 / ih as f32);
    let (sw, sh) = (((w as f32 / k).round() as u32).clamp(1, iw), ((h as f32 / k).round() as u32).clamp(1, ih));
    let (sx, sy) = ((iw - sw) / 2, (ih - sh) / 2);
    let crop = img.crop_imm(sx, sy, sw, sh);
    premultiplied(crop.resize_exact(w, h, image::imageops::FilterType::Triangle).to_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 100, 50, 255]));
        let mut out = Vec::new();
        DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut out), image::ImageOutputFormat::Png).unwrap();
        out
    }

    #[test]
    fn pictures_fit_their_boxes() {
        let img = decode(&png(300, 600), 400).unwrap();
        let c = cover_fit(&img, 90, 135).unwrap();
        assert_eq!((c.width(), c.height()), (90, 135));
        let s = scaled(&img, 50, 100).unwrap();
        assert_eq!((s.width(), s.height()), (50, 100));
        assert!(decode(b"nope", 100).is_none());
        assert_eq!(crate::typeset::image_size(&png(30, 20)), Some((30, 20)));
    }
}
