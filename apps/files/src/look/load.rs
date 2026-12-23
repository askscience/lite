//! What the preview shows, read off the UI thread.
//!
//! One worker with one slot: the window asks for the file on screen and a new
//! request takes the place of one not started, so an arrow held down never
//! queues work. What runs is told too: every step looks at the request's number
//! ([`Loader::stop`] and a newer request raise it) and gives up, and a program
//! started for it (poppler, lite-pdf) is stopped. Answers carry the number; the
//! window drops the ones of a file no longer shown.

use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use image::{AnimationDecoder, DynamicImage};
use lite_files_core::actions::{self, block_on};
use lite_files_core::preview;
use lite_ui::fontsample::FontFile;
use lite_ui::richtext::Doc;
use lite_ui::tiny_skia::{Color, IntSize, Pixmap};
use serde_json::Value;

use crate::model::{self, Class, Entry};
use crate::thumbs;

/// Text shown from a file's start.
pub const TEXT_MAX: usize = 256 * 1024;
/// Rows of a folder.
const ROWS_MAX: usize = 500;
/// A sound longer than this gets a plain bar: its waveform takes the whole
/// file decoded.
const WAVE_MAX_S: f64 = 15.0 * 60.0;
/// Buckets of a waveform.
const PEAKS: usize = 600;
/// Files and folders counted for a folder's size.
const COUNT_MAX: usize = 500_000;

/// How a file is previewed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Picture,
    Video,
    Audio,
    Pdf,
    /// Plain text or code.
    Text,
    Markdown,
    /// The text of a word processor's file.
    Document,
    /// Another office file: the picture some of them carry inside.
    Office,
    Archive,
    Folder,
    Font,
    Unknown,
}

impl Kind {
    pub fn of(e: &Entry) -> Kind {
        let ext = e.ext.as_str();
        match e.class {
            Class::Folder => Kind::Folder,
            Class::Image => Kind::Picture,
            Class::Video => Kind::Video,
            Class::Audio => Kind::Audio,
            Class::Pdf => Kind::Pdf,
            _ if matches!(ext, "md" | "markdown") => Kind::Markdown,
            _ if matches!(ext, "docx" | "dotx" | "odt" | "ott") => Kind::Document,
            _ if matches!(ext, "xlsx" | "pptx" | "ods" | "odp" | "odg") => Kind::Office,
            _ if matches!(ext, "ttf" | "otf" | "ttc" | "otc") => Kind::Font,
            _ if e.is_archive() => Kind::Archive,
            Class::Text => Kind::Text,
            // Formats the listing has no class for, but ffmpeg plays.
            _ if matches!(ext, "avi" | "wmv" | "flv" | "mpg" | "mpeg" | "mts" | "m2ts" | "3gp") => Kind::Video,
            _ if matches!(ext, "opus" | "wma" | "aif" | "aiff" | "ape" | "amr") => Kind::Audio,
            _ if lite_ui::code::syntax::detect(&e.name) != "plain" => Kind::Text,
            _ => Kind::Unknown,
        }
    }

    /// Its thumbnail stands in until the content is there.
    pub fn has_thumb(self) -> bool {
        matches!(self, Kind::Picture | Kind::Video | Kind::Pdf)
    }
}

/// What to read.
#[derive(Clone, Debug)]
pub struct Req {
    pub gen: u64,
    pub kind: Kind,
    pub path: PathBuf,
    pub rel: String,
    pub home: PathBuf,
    /// The longest side worth decoding, in device pixels, and the width there is.
    pub px: u32,
    pub width: f32,
    /// The page of a document, from 0.
    pub page: usize,
    /// The colour a font sample is drawn in, and the device scale.
    pub ink: Color,
    pub scale: f32,
    /// Skip what only a faster machine should do (a waveform).
    pub small: bool,
}

/// A row of a folder or an archive: name, folder, size.
pub type Row = (String, bool, u64);

pub enum Loaded {
    /// A picture or a page: its pixels, its own size, and the pages there are.
    Picture { pm: Pixmap, size: (u32, u32), page: usize, pages: usize },
    /// The frames of an animation, and how long each shows.
    Frames(Vec<(Pixmap, Duration)>),
    Video(Box<lite_video::Source>),
    /// A video, and no ffmpeg to play it.
    NoPlayer,
    /// `source` when only ffmpeg can play it (Opus, WMA).
    Audio { tags: Box<lite_audio::decode::Tags>, cover: Option<Pixmap>, source: Option<Box<lite_video::Source>> },
    Peaks { min: Vec<i8>, max: Vec<i8> },
    Text(String),
    Doc(Box<Doc>),
    Archive(Value),
    Folder { rows: Vec<Row>, count: usize },
    FolderSize { bytes: u64, files: u64 },
    Font { name: String, glyphs: usize, lines: Vec<Pixmap> },
    Failed,
}

struct Shared {
    slot: Mutex<(Option<Req>, bool)>,
    cv: Condvar,
    /// The request that counts; anything older gives up.
    gen: AtomicU64,
}

pub struct Loader {
    shared: Arc<Shared>,
    rx: Receiver<(u64, Loaded)>,
    wake: UnixStream,
}

/// A request's right to go on.
pub struct Ticket<'a> {
    gen: u64,
    now: &'a AtomicU64,
}

impl Ticket<'_> {
    pub fn stopped(&self) -> bool {
        self.now.load(Ordering::Relaxed) != self.gen
    }
}

impl Loader {
    pub fn start() -> Option<Loader> {
        let (wake, wake_tx) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let shared = Arc::new(Shared { slot: Mutex::new((None, false)), cv: Condvar::new(), gen: AtomicU64::new(0) });
        let (tx, rx) = channel();
        let sh = shared.clone();
        std::thread::Builder::new().name("preview".into()).spawn(move || worker(sh, tx, wake_tx)).ok()?;
        Some(Loader { shared, rx, wake })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// Reads this instead of whatever was asked before.
    pub fn ask(&self, req: Req) {
        self.shared.gen.store(req.gen, Ordering::Relaxed);
        self.shared.slot.lock().unwrap_or_else(|e| e.into_inner()).0 = Some(req);
        self.shared.cv.notify_one();
    }

    /// Nothing is wanted any more.
    pub fn stop(&self) {
        self.shared.gen.store(u64::MAX, Ordering::Relaxed);
        self.shared.slot.lock().unwrap_or_else(|e| e.into_inner()).0 = None;
    }

    pub fn take(&mut self) -> Vec<(u64, Loaded)> {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        self.rx.try_iter().collect()
    }
}

impl Drop for Loader {
    fn drop(&mut self) {
        self.stop();
        self.shared.slot.lock().unwrap_or_else(|e| e.into_inner()).1 = true;
        self.shared.cv.notify_one();
    }
}

fn worker(sh: Arc<Shared>, tx: Sender<(u64, Loaded)>, mut wake: UnixStream) {
    use std::io::Write;
    loop {
        let req = {
            let mut s = sh.slot.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                if s.1 {
                    return;
                }
                if let Some(r) = s.0.take() {
                    break r;
                }
                s = sh.cv.wait(s).unwrap_or_else(|e| e.into_inner());
            }
        };
        let gen = req.gen;
        let ticket = Ticket { gen, now: &sh.gen };
        let t0 = Instant::now();
        load(&req, &ticket, &mut |l| {
            if !ticket.stopped() && tx.send((gen, l)).is_ok() {
                let _ = wake.write(&[1]);
            }
        });
        if std::env::var_os("LITE_UI_TRACE").is_some() {
            eprintln!("lite-files: preview {:?} {} in {:.1} ms{}", req.kind, req.rel, t0.elapsed().as_secs_f32() * 1000.0, if ticket.stopped() { " (given up)" } else { "" });
        }
    }
}

/// Reads one file, handing over what is ready as it comes.
pub fn load(r: &Req, go: &Ticket, out: &mut dyn FnMut(Loaded)) {
    let done = match r.kind {
        Kind::Picture => picture(r, go, out),
        Kind::Pdf => pdf(r, go).map(&mut *out),
        Kind::Video => {
            out(video(&r.path));
            Some(())
        }
        Kind::Audio => audio(r, go, out),
        Kind::Text => read_head(&r.path, TEXT_MAX).map(|s| out(Loaded::Text(s))),
        Kind::Markdown => read_head(&r.path, TEXT_MAX).map(|s| out(Loaded::Doc(Box::new(lite_ui::markdown::parse(&s))))),
        Kind::Document => super::office::read(&r.path).map(|d| out(Loaded::Doc(Box::new(d)))),
        Kind::Office => super::office::thumbnail(&r.path).and_then(|b| from_image(image::load_from_memory(&b).ok()?, r.px)).map(|(pm, size)| out(Loaded::Picture { pm, size, page: 0, pages: 1 })),
        Kind::Archive => block_on(actions::list_archive(&r.home, &r.rel)).ok().map(|v| out(Loaded::Archive(v))),
        Kind::Folder => folder(&r.path, go, out),
        Kind::Font => font(r).map(&mut *out),
        // Many files without a known name are text (README, .conf).
        Kind::Unknown => std::fs::metadata(&r.path).ok().filter(|m| m.is_file() && m.len() > 0).and_then(|_| read_head(&r.path, TEXT_MAX)).filter(|s| !s.contains('\u{fffd}')).map(|s| out(Loaded::Text(s))),
    };
    if done.is_none() {
        out(Loaded::Failed);
    }
}

// ---------- pictures ----------

/// An image cut down to `px` on its long side, premultiplied, and its own size.
fn from_image(img: DynamicImage, px: u32) -> Option<(Pixmap, (u32, u32))> {
    let size = (img.width(), img.height());
    let img = if size.0.max(size.1) > px.max(16) { img.resize(px.max(16), px.max(16), image::imageops::FilterType::Triangle) } else { img };
    Some((premultiplied(img.to_rgba8().into_raw(), img.width(), img.height())?, size))
}

pub fn premultiplied(mut data: Vec<u8>, w: u32, h: u32) -> Option<Pixmap> {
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

fn picture(r: &Req, go: &Ticket, out: &mut dyn FnMut(Loaded)) -> Option<()> {
    let ext = preview::ext_of(&r.path);
    if ext == "svg" {
        let pm = lite_ui::image::load_icon(&r.path, r.px.clamp(64, 2048))?;
        let size = (pm.width(), pm.height());
        out(Loaded::Picture { pm, size, page: 0, pages: 1 });
        return Some(());
    }
    let size = thumbs::media_dims(&r.path)?;
    let img = thumbs::decode_scaled(&r.path, r.px)?;
    if go.stopped() {
        return Some(());
    }
    let (pm, _) = from_image(img, r.px)?;
    out(Loaded::Picture { pm, size, page: 0, pages: 1 });
    if ext == "gif" && !go.stopped() {
        if let Some(f) = frames(r, go) {
            out(Loaded::Frames(f));
        }
    }
    Some(())
}

/// The frames of an animated GIF, each cut down to the room there is, within
/// the memory a preview may take (a longer one shows its start, over and over).
fn frames(r: &Req, go: &Ticket) -> Option<Vec<(Pixmap, Duration)>> {
    let budget = if r.small { 12 << 20 } else { 64 << 20 };
    let file = std::io::BufReader::new(std::fs::File::open(&r.path).ok()?);
    let dec = image::codecs::gif::GifDecoder::new(file).ok()?;
    let (mut out, mut bytes) = (Vec::new(), 0usize);
    for f in dec.into_frames() {
        if go.stopped() {
            return None;
        }
        let Ok(f) = f else { break };
        let (num, den) = f.delay().numer_denom_ms();
        let ms = num as u64 / den.max(1) as u64;
        // Browsers play a GIF without delays, or with tiny ones, at ten a second.
        let ms = if ms < 20 { 100 } else { ms };
        let (pm, _) = from_image(DynamicImage::ImageRgba8(f.into_buffer()), r.px)?;
        bytes += pm.data().len();
        out.push((pm, Duration::from_millis(ms)));
        if bytes > budget {
            break;
        }
    }
    (out.len() > 1).then_some(out)
}

// ---------- PDF ----------

/// Runs a program to its end and gives its output, or stops it when the
/// preview moves on (or after a minute).
fn run(cmd: &mut Command, go: &Ticket) -> Option<Vec<u8>> {
    let mut child = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = pipe.read_to_end(&mut v);
        v
    });
    let t0 = Instant::now();
    let ok = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s.success(),
            Ok(None) if go.stopped() || t0.elapsed() > Duration::from_secs(60) => {
                let _ = child.kill();
                let _ = child.wait();
                break false;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(8)),
            Err(_) => break false,
        }
    };
    let bytes = reader.join().ok()?;
    ok.then_some(bytes)
}

/// A page, drawn by Lite's own PDF app (`lite-pdf --page`) or else by poppler.
fn pdf(r: &Req, go: &Ticket) -> Option<Loaded> {
    let px = r.px.clamp(64, 3000);
    if lite_core::open::which("lite-pdf").is_some() {
        if let Some((pm, size, pages)) = run(Command::new("lite-pdf").arg("--page").arg(r.page.to_string()).arg(px.to_string()).arg(&r.path), go).and_then(page_image) {
            return Some(Loaded::Picture { pm, size, page: r.page, pages });
        }
    }
    if go.stopped() {
        return None;
    }
    let n = (r.page + 1).to_string();
    let bytes = run(Command::new("pdftoppm").args(["-f", &n, "-l", &n, "-singlefile", "-scale-to", &px.to_string()]).arg(&r.path), go)?;
    let img = image_of_ppm(&bytes)?;
    let info = run(Command::new("pdfinfo").arg(&r.path), go).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let pages = info.lines().find_map(|l| l.strip_prefix("Pages:")).and_then(|n| n.trim().parse().ok()).unwrap_or(r.page + 1);
    let size = (img.width(), img.height());
    Some(Loaded::Picture { pm: img, size, page: r.page, pages })
}

/// `lite-pdf --page`'s answer: "LPAGE <width> <height> <pages>\n" and the
/// pixels, RGBA already premultiplied.
pub fn page_image(mut b: Vec<u8>) -> Option<(Pixmap, (u32, u32), usize)> {
    let end = b.iter().take(80).position(|&c| c == b'\n')?;
    let head = String::from_utf8(b[..end].to_vec()).ok()?;
    let mut it = head.strip_prefix("LPAGE ")?.split(' ');
    let (w, h): (u32, u32) = (it.next()?.parse().ok()?, it.next()?.parse().ok()?);
    let pages = it.next()?.parse().ok()?;
    b.drain(..=end);
    if b.len() != w as usize * h as usize * 4 {
        return None;
    }
    Some((Pixmap::from_vec(b, IntSize::from_wh(w, h)?)?, (w, h), pages))
}

/// poppler's P6 output (its PPM goes to stdout, unlike its PNG).
fn image_of_ppm(b: &[u8]) -> Option<Pixmap> {
    let mut at = 0;
    let mut word = || -> Option<&str> {
        while b.get(at)?.is_ascii_whitespace() {
            at += 1;
        }
        let from = at;
        while !b.get(at)?.is_ascii_whitespace() {
            at += 1;
        }
        std::str::from_utf8(&b[from..at]).ok()
    };
    if word()? != "P6" {
        return None;
    }
    let (w, h, max): (u32, u32, u32) = (word()?.parse().ok()?, word()?.parse().ok()?, word()?.parse().ok()?);
    let px = b.get(at + 1..)?;
    if max != 255 || px.len() < w as usize * h as usize * 3 {
        return None;
    }
    let data = px.chunks_exact(3).take(w as usize * h as usize).flat_map(|p| [p[0], p[1], p[2], 255]).collect();
    Pixmap::from_vec(data, IntSize::from_wh(w, h)?)
}

// ---------- video and sound ----------

fn video(path: &Path) -> Loaded {
    let missing = lite_core::open::which(&lite_video::ffmpeg()).is_none();
    if missing {
        return Loaded::NoPlayer;
    }
    let input = lite_video::Input::new(path.to_string_lossy());
    match lite_video::probe(&lite_video::ffprobe(), &input) {
        Some(s) if s.has_video => Loaded::Video(Box::new(s)),
        _ => Loaded::Failed,
    }
}

fn audio(r: &Req, go: &Ticket, out: &mut dyn FnMut(Loaded)) -> Option<()> {
    use lite_audio::decode::{self, Decoder};
    let Ok(mut tags) = decode::tags(&r.path) else {
        let input = lite_video::Input::new(r.path.to_string_lossy());
        let s = lite_video::probe(&lite_video::ffprobe(), &input).filter(|s| s.has_audio)?;
        let tags = decode::Tags { duration: Some(s.duration).filter(|d| *d > 0.0), ..Default::default() };
        out(Loaded::Audio { tags: Box::new(tags), cover: None, source: Some(Box::new(lite_video::Source { has_video: false, ..s })) });
        return Some(());
    };
    let cover = tags.cover.take().and_then(|b| from_image(image::load_from_memory(&b).ok()?, r.px.min(640))).map(|(pm, _)| pm);
    let long = tags.duration;
    out(Loaded::Audio { tags: Box::new(tags), cover, source: None });
    let secs = long.unwrap_or(0.0);
    if r.small || secs <= 0.0 || secs > WAVE_MAX_S {
        return Some(());
    }
    let mut dec = Decoder::open_file(&r.path).ok()?;
    let total = (secs * dec.rate as f64) as usize;
    let mut p = Peaks::new(total);
    let mut pcm = Vec::new();
    while matches!(dec.next(&mut pcm, 1.0), Ok(true)) {
        if go.stopped() {
            return Some(());
        }
        p.add(&pcm);
        pcm.clear();
    }
    let (min, max) = p.done();
    out(Loaded::Peaks { min, max });
    Some(())
}

/// The lowest and highest sample of each of [`PEAKS`] slices of a sound.
struct Peaks {
    min: Vec<i8>,
    max: Vec<i8>,
    /// Frames in a slice, and frames seen.
    each: usize,
    at: usize,
}

impl Peaks {
    fn new(total: usize) -> Peaks {
        Peaks { min: vec![0; PEAKS], max: vec![0; PEAKS], each: total.div_ceil(PEAKS).max(1), at: 0 }
    }

    fn add(&mut self, stereo: &[i16]) {
        for f in stereo.as_chunks::<2>().0 {
            let v = ((f[0] as i32 + f[1] as i32) >> 9) as i8;
            let k = (self.at / self.each).min(PEAKS - 1);
            self.min[k] = self.min[k].min(v);
            self.max[k] = self.max[k].max(v);
            self.at += 1;
        }
    }

    /// Scaled so that the loudest slice is full height: a quiet recording
    /// shows its shape too.
    fn done(mut self) -> (Vec<i8>, Vec<i8>) {
        let top = self.min.iter().map(|v| v.unsigned_abs()).chain(self.max.iter().map(|v| v.unsigned_abs())).max().unwrap_or(0) as i32;
        if top > 0 {
            for v in self.min.iter_mut().chain(self.max.iter_mut()) {
                *v = (*v as i32 * 127 / top) as i8;
            }
        }
        (self.min, self.max)
    }
}

// ---------- text, folders, fonts ----------

/// The first `max` bytes of a text file, when they read as text.
pub fn read_head(path: &Path, max: usize) -> Option<String> {
    let mut buf = Vec::new();
    std::fs::File::open(path).ok()?.take(max as u64).read_to_end(&mut buf).ok()?;
    // UTF-16, as Windows writes it.
    if buf.starts_with(&[0xff, 0xfe]) || buf.starts_with(&[0xfe, 0xff]) {
        let le = buf[0] == 0xff;
        let units: Vec<u16> = buf[2..].as_chunks::<2>().0.iter().map(|b| if le { u16::from_le_bytes(*b) } else { u16::from_be_bytes(*b) }).collect();
        return Some(String::from_utf16_lossy(&units));
    }
    if buf.contains(&0) {
        return None;
    }
    // A character cut in two at the end is not shown as damaged.
    if buf.len() == max {
        while buf.last().is_some_and(|b| b & 0xc0 == 0x80) {
            buf.pop();
        }
        if buf.last().is_some_and(|b| *b >= 0xc0) {
            buf.pop();
        }
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn folder(path: &Path, go: &Ticket, out: &mut dyn FnMut(Loaded)) -> Option<()> {
    let mut rows: Vec<Row> = Vec::new();
    let mut count = 0;
    for e in std::fs::read_dir(path).ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        count += 1;
        if rows.len() < 20_000 {
            let dir = e.file_type().is_ok_and(|t| t.is_dir() || t.is_symlink() && e.path().is_dir());
            rows.push((name, dir, 0));
        }
        if go.stopped() {
            return Some(());
        }
    }
    rows.sort_by_cached_key(|r| (!r.1, model::fold(&r.0)));
    rows.truncate(ROWS_MAX);
    for r in rows.iter_mut().filter(|r| !r.1) {
        r.2 = std::fs::metadata(path.join(&r.0)).map(|m| m.len()).unwrap_or(0);
    }
    out(Loaded::Folder { rows, count });
    if let Some((bytes, files)) = tree_size(path, || go.stopped()) {
        out(Loaded::FolderSize { bytes, files });
    }
    Some(())
}

/// Bytes and files under `dir` (links not followed), unless told to stop.
fn tree_size(dir: &Path, stop: impl Fn() -> bool) -> Option<(u64, u64)> {
    let (mut bytes, mut files, mut seen) = (0u64, 0u64, 0usize);
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if stop() {
            return None;
        }
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > COUNT_MAX {
                return Some((bytes, files));
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else {
                files += 1;
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    Some((bytes, files))
}

fn font(r: &Req) -> Option<Loaded> {
    let len = std::fs::metadata(&r.path).ok()?.len();
    if len > 64 << 20 {
        return None;
    }
    let f = FontFile::read(std::fs::read(&r.path).ok()?, 0)?;
    let (big, line) = if f.has("Aabcdefghijklmnopqrstuvwxyz") { ("Aa Bb Cc".to_string(), "The quick brown fox jumps over the lazy dog".to_string()) } else { (f.some(8), f.some(40)) };
    let max = (r.width * r.scale).max(40.0);
    let mut lines = Vec::new();
    let mut add = |s: &str, px: f32| lines.extend(f.line(s, px * r.scale, max, r.ink));
    add(&big, 56.0);
    for px in [36.0, 26.0, 19.0, 14.0] {
        add(&line, px);
    }
    for s in ["ABCDEFGHIJKLMNOPQRSTUVWXYZ", "abcdefghijklmnopqrstuvwxyz", "0123456789 .,;:!?&@%()"] {
        if f.has(s) {
            add(s, 22.0);
        }
    }
    let style = if f.style.is_empty() { String::new() } else { format!(" {}", f.style) };
    let name = format!("{}{style}", f.family);
    (!lines.is_empty()).then_some(Loaded::Font { name, glyphs: f.glyphs, lines })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lite-files-look-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn req(d: &Path, name: &str) -> Req {
        let path = d.join(name);
        let kind = Kind::of(&Entry::read(&path, name.into()).unwrap());
        Req { gen: 1, kind, path, rel: name.into(), home: d.into(), px: 400, width: 400.0, page: 0, ink: Color::BLACK, scale: 1.0, small: false }
    }

    fn all(r: &Req) -> Vec<Loaded> {
        let now = AtomicU64::new(r.gen);
        let mut v = Vec::new();
        load(r, &Ticket { gen: r.gen, now: &now }, &mut |l| v.push(l));
        v
    }

    #[test]
    fn kinds() {
        let d = dir("kinds");
        std::fs::create_dir(d.join("sub")).unwrap();
        for (name, kind) in [("a.md", Kind::Markdown), ("a.rs", Kind::Text), ("a.docx", Kind::Document), ("a.odt", Kind::Document), ("a.ttf", Kind::Font), ("a.zip", Kind::Archive), ("a.mp4", Kind::Video), ("a.flac", Kind::Audio), ("a.pdf", Kind::Pdf), ("a.gif", Kind::Picture), ("a.bin", Kind::Unknown)] {
            std::fs::write(d.join(name), b"x").unwrap();
            assert_eq!(req(&d, name).kind, kind, "{name}");
        }
        assert_eq!(req(&d, "sub").kind, Kind::Folder);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_picture_is_cut_down_and_a_gif_moves() {
        let d = dir("pictures");
        image::RgbImage::from_pixel(1200, 600, image::Rgb([200, 40, 40])).save(d.join("a.png")).unwrap();
        let got = all(&req(&d, "a.png"));
        let [Loaded::Picture { pm, size, .. }] = &got[..] else { panic!("one picture") };
        assert_eq!(((pm.width(), pm.height()), *size), ((400, 200), (1200, 600)));
        let mut buf = Vec::new();
        {
            let mut enc = image::codecs::gif::GifEncoder::new(&mut buf);
            let frame = |c: u8| image::Frame::from_parts(image::RgbaImage::from_pixel(40, 20, image::Rgba([c, 0, 0, 255])), 0, 0, image::Delay::from_numer_denom_ms(80, 1));
            enc.encode_frames([frame(10), frame(200), frame(90)]).unwrap();
        }
        std::fs::write(d.join("b.gif"), buf).unwrap();
        let got = all(&req(&d, "b.gif"));
        let [Loaded::Picture { .. }, Loaded::Frames(f)] = &got[..] else { panic!("a still, then the frames") };
        assert_eq!((f.len(), f[0].1), (3, Duration::from_millis(80)));
        std::fs::write(d.join("c.png"), b"not a picture").unwrap();
        assert!(matches!(all(&req(&d, "c.png"))[..], [Loaded::Failed]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_folder_lists_folders_first_and_counts_what_is_under_it() {
        let d = dir("folder");
        std::fs::create_dir_all(d.join("x/Zed")).unwrap();
        std::fs::write(d.join("x/Zed/in.txt"), b"12345").unwrap();
        std::fs::write(d.join("x/a.txt"), b"123").unwrap();
        std::fs::write(d.join("x/.hidden"), b"1").unwrap();
        let got = all(&req(&d, "x"));
        let [Loaded::Folder { rows, count }, Loaded::FolderSize { bytes, files }] = &got[..] else { panic!() };
        assert_eq!(rows, &vec![("Zed".to_string(), true, 0), ("a.txt".to_string(), false, 3)]);
        assert_eq!((*count, *bytes, *files), (2, 9, 3));
        // Told to stop, it does.
        let now = AtomicU64::new(9);
        let mut n = 0;
        load(&req(&d, "x"), &Ticket { gen: 1, now: &now }, &mut |_| n += 1);
        assert_eq!(n, 0);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_sound_has_a_length_and_a_shape() {
        let d = dir("sound");
        // A second of mono 8 kHz PCM: silence, then a loud half.
        let pcm: Vec<u8> = (0..8000i32).flat_map(|i| (if i < 4000 { 0i16 } else if i % 20 < 10 { 12000 } else { -12000 }).to_le_bytes()).collect();
        let mut w = b"RIFF".to_vec();
        w.extend((36 + pcm.len() as u32).to_le_bytes());
        w.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        w.extend(8000u32.to_le_bytes());
        w.extend(16000u32.to_le_bytes());
        w.extend(b"\x02\0\x10\0data");
        w.extend((pcm.len() as u32).to_le_bytes());
        w.extend(pcm);
        std::fs::write(d.join("a.wav"), w).unwrap();
        let got = all(&req(&d, "a.wav"));
        let [Loaded::Audio { tags, cover: None, .. }, Loaded::Peaks { min, max }] = &got[..] else { panic!("{}", got.len()) };
        assert!((tags.duration.unwrap() - 1.0).abs() < 0.01);
        assert_eq!((max[10], min[10]), (0, 0));
        assert!(max[PEAKS - 100] > 100 && min[PEAKS - 100] < -100);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn text_heads() {
        let d = dir("text");
        std::fs::write(d.join("a.txt"), "a€€€").unwrap();
        // Cut inside the last character: that one goes.
        assert_eq!(read_head(&d.join("a.txt"), 8).unwrap(), "a€€");
        assert_eq!(read_head(&d.join("a.txt"), 100).unwrap(), "a€€€");
        std::fs::write(d.join("b.txt"), b"\xff\xfeh\0i\0").unwrap();
        assert_eq!(read_head(&d.join("b.txt"), 100).unwrap(), "hi");
        std::fs::write(d.join("c.txt"), b"a\0b").unwrap();
        assert!(read_head(&d.join("c.txt"), 100).is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn page_answers() {
        let mut b = b"LPAGE 2 1 7\n".to_vec();
        b.extend([1, 2, 3, 255, 4, 5, 6, 255]);
        let (pm, size, pages) = page_image(b).unwrap();
        assert_eq!((pm.width(), size, pages), (2, (2, 1), 7));
        assert!(page_image(b"LPAGE 2 2 7\nxx".to_vec()).is_none());
        let pm = image_of_ppm(b"P6\n2 1\n255\n\x01\x02\x03\x04\x05\x06").unwrap();
        assert_eq!(pm.data(), &[1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn a_newer_request_takes_over() {
        let d = dir("latest");
        for i in 0..50 {
            std::fs::write(d.join(format!("{i}.txt")), format!("file {i}")).unwrap();
        }
        let mut l = Loader::start().unwrap();
        for i in 0..50u64 {
            l.ask(Req { gen: i + 1, ..req(&d, &format!("{i}.txt")) });
        }
        let t0 = Instant::now();
        let mut got = Vec::new();
        while !got.iter().any(|(g, _)| *g == 50) && t0.elapsed() < Duration::from_secs(10) {
            got.extend(l.take());
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(matches!(got.last(), Some((50, Loaded::Text(s))) if s == "file 49"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
