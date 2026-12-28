//! Small pictures of files, made off the UI thread: a picture cut or fitted to
//! a box, the first page of a PDF (through `pdftoppm` when it is installed), or
//! the first lines of a text file. One worker thread, started on demand, takes
//! the newest request first; what it made is kept in memory up to
//! [`KEPT_BYTES`]. Files larger than [`MAX_FILE`] or [`MAX_PIXELS`] are not
//! decoded, so the slowest machine is never asked for more than it has.
//!
//! The owner asks with [`Thumbs::get`] while painting, and after
//! [`Thumbs::take`] answers true it paints again. It learns of that from
//! [`Thumbs::fd`] in its poll, or by ticking while [`Thumbs::pending`].

use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;

/// Memory kept for finished thumbnails.
pub const KEPT_BYTES: usize = 24 << 20;
/// Larger files are shown by their icon.
pub const MAX_FILE: u64 = 40 << 20;
/// Larger pictures are shown by their icon (decoding takes four bytes a pixel).
pub const MAX_PIXELS: u64 = 40_000_000;
/// Requests kept waiting; the oldest are dropped.
const MAX_QUEUE: usize = 48;
/// How much of a text file is read for its first lines.
const TEXT_HEAD: usize = 4096;
const TEXT_LINES: usize = 40;

/// What a file can be shown as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Picture,
    Pdf,
    Text,
}

/// What `name` can be shown as, by its extension.
pub fn kind(name: &str) -> Option<Kind> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
    Some(match ext.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" => Kind::Picture,
        "pdf" => Kind::Pdf,
        "txt" | "md" | "markdown" | "json" | "toml" | "yaml" | "yml" | "rs" | "py" | "js" | "ts" | "c" | "h" | "cpp" | "sh" | "csv" | "log" | "html" | "css" | "xml" | "ini" | "conf" | "desktop" | "tex" => Kind::Text,
        _ => return None,
    })
}

/// Cut to fill the box, or whole inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fit {
    Cover,
    Contain,
}

/// What to make of one file: `w`x`h` device pixels, with corners of `radius`.
/// `stamp` is the file's time of change and length: a changed file is made again.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Want {
    pub path: PathBuf,
    pub stamp: (i64, u64),
    pub w: u32,
    pub h: u32,
    pub fit: Fit,
    pub radius: u32,
}

/// The time of change and the length of a file, as [`Want::stamp`].
pub fn stamp(path: &Path) -> (i64, u64) {
    let Ok(m) = std::fs::metadata(path) else { return (0, 0) };
    let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
    (t, m.len())
}

/// A made thumbnail.
pub enum Thumb {
    /// The picture, and the size of the whole one (zero for a PDF's page).
    Picture(Pixmap, (u32, u32)),
    Text(Vec<String>),
}

impl Thumb {
    fn bytes(&self) -> usize {
        match self {
            Thumb::Picture(p, _) => p.data().len(),
            Thumb::Text(l) => l.iter().map(String::len).sum(),
        }
    }
}

enum State {
    Waiting,
    Ready(Rc<Thumb>),
    Failed,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Want>,
    running: bool,
}

pub struct Thumbs {
    queue: Arc<Mutex<Queue>>,
    tx: Sender<(Want, Option<Thumb>)>,
    rx: Receiver<(Want, Option<Thumb>)>,
    wake: UnixStream,
    tell: Arc<Mutex<UnixStream>>,
    made: HashMap<Want, State>,
    /// Ready and failed ones, oldest first.
    order: VecDeque<Want>,
    bytes: usize,
    waiting: usize,
}

impl Thumbs {
    pub fn new() -> std::io::Result<Thumbs> {
        let (wake, tell) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        let (tx, rx) = channel();
        Ok(Thumbs { queue: Default::default(), tx, rx, wake, tell: Arc::new(Mutex::new(tell)), made: HashMap::new(), order: VecDeque::new(), bytes: 0, waiting: 0 })
    }

    /// Readable when one is finished.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// Whether some are still being made.
    pub fn pending(&self) -> bool {
        self.waiting > 0
    }

    /// The thumbnail, if it is made; else it is asked for (once).
    pub fn get(&mut self, want: &Want) -> Option<Rc<Thumb>> {
        match self.made.get(want) {
            Some(State::Ready(t)) => return Some(t.clone()),
            Some(_) => return None,
            None => {}
        }
        if want.w == 0 || want.h == 0 {
            return None;
        }
        self.made.insert(want.clone(), State::Waiting);
        self.waiting += 1;
        let mut q = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        q.jobs.push_back(want.clone());
        while q.jobs.len() > MAX_QUEUE {
            if let Some(old) = q.jobs.pop_front() {
                self.made.remove(&old);
                self.waiting -= 1;
            }
        }
        if !q.running {
            q.running = true;
            let (queue, tx, tell) = (self.queue.clone(), self.tx.clone(), self.tell.clone());
            if std::thread::Builder::new().name("thumbs".into()).spawn(move || work(queue, tx, tell)).is_err() {
                q.running = false;
            }
        }
        None
    }

    /// Takes the finished ones; whether something has to be painted again.
    pub fn take(&mut self) -> bool {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        let mut any = false;
        while let Ok((want, thumb)) = self.rx.try_recv() {
            if !matches!(self.made.get(&want), Some(State::Waiting)) {
                continue;
            }
            self.waiting -= 1;
            any = true;
            let state = match thumb {
                Some(t) => {
                    self.bytes += t.bytes();
                    State::Ready(Rc::new(t))
                }
                None => State::Failed,
            };
            self.made.insert(want.clone(), state);
            self.order.push_back(want);
        }
        while (self.bytes > KEPT_BYTES || self.order.len() > 512) && self.order.len() > 1 {
            let Some(old) = self.order.pop_front() else { break };
            if let Some(State::Ready(t)) = self.made.remove(&old) {
                self.bytes -= t.bytes();
            }
        }
        any
    }
}

fn work(queue: Arc<Mutex<Queue>>, tx: Sender<(Want, Option<Thumb>)>, tell: Arc<Mutex<UnixStream>>) {
    loop {
        let job = {
            let mut q = queue.lock().unwrap_or_else(|e| e.into_inner());
            let Some(j) = q.jobs.pop_back() else {
                q.running = false;
                return;
            };
            j
        };
        let made = render(&job);
        if tx.send((job, made)).is_err() {
            return;
        }
        let _ = tell.lock().unwrap_or_else(|e| e.into_inner()).write_all(b"t");
    }
}

/// Makes the thumbnail now: slow, for a thread.
pub fn render(want: &Want) -> Option<Thumb> {
    let name = want.path.file_name()?.to_string_lossy().into_owned();
    let meta = std::fs::metadata(&want.path).ok()?;
    if !meta.is_file() {
        return None;
    }
    match kind(&name)? {
        Kind::Text => text_head(&want.path).map(Thumb::Text),
        Kind::Pdf => {
            let data = pdf_page(&want.path, want.w.max(want.h))?;
            let page = Pixmap::decode_png(&data).ok()?;
            let size = (page.width(), page.height());
            let pm = sized(page, size, want)?;
            Some(Thumb::Picture(pm, (0, 0)))
        }
        Kind::Picture => {
            if meta.len() > MAX_FILE {
                return None;
            }
            let data = Arc::new(std::fs::read(&want.path).ok()?);
            picture(data, want)
        }
    }
}

fn text_head(path: &Path) -> Option<Vec<String>> {
    let mut buf = vec![0u8; TEXT_HEAD];
    let mut f = std::fs::File::open(path).ok()?;
    let mut n = 0;
    while n < buf.len() {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    buf.truncate(n);
    if buf.contains(&0) {
        return None;
    }
    let lines: Vec<String> = String::from_utf8_lossy(&buf).lines().take(TEXT_LINES).map(|l| l.replace('\t', "    ").chars().filter(|c| !c.is_control()).take(120).collect()).collect();
    (!lines.is_empty()).then_some(lines)
}

/// The first page of a PDF as a PNG, at most `side` pixels on its long side.
fn pdf_page(path: &Path, side: u32) -> Option<Vec<u8>> {
    let out = Command::new("timeout")
        .args(["20", "pdftoppm", "-png", "-singlefile", "-f", "1", "-l", "1", "-scale-to"])
        .arg((side.clamp(64, 1024)).to_string())
        .arg(path)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    (out.status.success() && !out.stdout.is_empty()).then_some(out.stdout)
}

/// The size of a picture as its header says, before its orientation.
pub(crate) fn header_size(data: &[u8]) -> Option<(u32, u32)> {
    let be = |i: usize| data.get(i..i + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]));
    let be16 = |i: usize| data.get(i..i + 2).map(|b| u16::from_be_bytes([b[0], b[1]]) as u32);
    let le16 = |i: usize| data.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32);
    let le24 = |i: usize| data.get(i..i + 3).map(|b| b[0] as u32 | (b[1] as u32) << 8 | (b[2] as u32) << 16);
    match data {
        [0x89, b'P', b'N', b'G', ..] => Some((be(16)?, be(20)?)),
        [b'G', b'I', b'F', b'8', ..] => Some((le16(6)?, le16(8)?)),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => match data.get(12..16)? {
            b"VP8X" => Some((le24(24)? + 1, le24(27)? + 1)),
            b"VP8 " => Some((le16(26)? & 0x3fff, le16(28)? & 0x3fff)),
            b"VP8L" => {
                let v = le16(21)? | le16(23)? << 16;
                Some(((v & 0x3fff) + 1, ((v >> 14) & 0x3fff) + 1))
            }
            _ => None,
        },
        [0xff, 0xd8, ..] => {
            let mut i = 2;
            loop {
                if *data.get(i)? != 0xff {
                    return None;
                }
                let m = *data.get(i + 1)?;
                if m == 0xff {
                    i += 1;
                    continue;
                }
                if (0xc0..=0xcf).contains(&m) && ![0xc4, 0xc8, 0xcc].contains(&m) {
                    return Some((be16(i + 7)?, be16(i + 5)?));
                }
                if (0xd0..=0xd9).contains(&m) || m == 1 {
                    i += 2;
                    continue;
                }
                i += 2 + be16(i + 2)? as usize;
            }
        }
        _ => None,
    }
}

/// The EXIF orientation of a JPEG (1 when it says nothing).
pub fn orientation(data: &[u8]) -> u8 {
    fn read(data: &[u8]) -> Option<u8> {
        if !data.starts_with(&[0xff, 0xd8]) {
            return None;
        }
        let mut i = 2;
        loop {
            let (ff, m) = (*data.get(i)?, *data.get(i + 1)?);
            if ff != 0xff || m == 0xda {
                return None;
            }
            let len = u16::from_be_bytes([*data.get(i + 2)?, *data.get(i + 3)?]) as usize;
            if m == 0xe1 && data.get(i + 4..i + 10) == Some(b"Exif\0\0") {
                let t = data.get(i + 10..i + 2 + len)?;
                let little = t.starts_with(b"II");
                let u16at = |j: usize| t.get(j..j + 2).map(|b| if little { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
                let u32at = |j: usize| t.get(j..j + 4).map(|b| if little { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
                let ifd = u32at(4)? as usize;
                for k in 0..u16at(ifd)? as usize {
                    let e = ifd + 2 + 12 * k;
                    if u16at(e)? == 0x0112 {
                        return u16at(e + 8).map(|v| v as u8).filter(|v| (1..=8).contains(v));
                    }
                }
                return None;
            }
            i += 2 + len;
        }
    }
    read(data).unwrap_or(1)
}

/// The size a picture is shown at (its orientation applied), read from the start
/// of the file: cheap enough for a layout.
pub fn dimensions(path: &Path) -> Option<(u32, u32)> {
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(256 * 1024).read_to_end(&mut head).ok()?;
    let (w, h) = header_size(&head)?;
    Some(if orientation(&head) >= 5 { (h, w) } else { (w, h) })
}

/// The largest size with the proportions of `of` inside `w`x`h`, never larger
/// than `of` itself.
pub fn contain(of: (u32, u32), w: f32, h: f32) -> (f32, f32) {
    let (ow, oh) = (of.0.max(1) as f32, of.1.max(1) as f32);
    let k = (w / ow).min(h / oh).min(1.0);
    ((ow * k).round().max(1.0), (oh * k).round().max(1.0))
}

/// `pm` turned as its EXIF orientation asks.
fn turned(pm: Pixmap, o: u8) -> Option<Pixmap> {
    if o <= 1 {
        return Some(pm);
    }
    let (w, h) = (pm.width(), pm.height());
    let (ow, oh) = if o >= 5 { (h, w) } else { (w, h) };
    let mut out = Pixmap::new(ow, oh)?;
    let (src, dst) = (pm.data(), out.data_mut());
    for y in 0..oh {
        for x in 0..ow {
            let (sx, sy) = match o {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            let (from, to) = (((sy * w + sx) * 4) as usize, ((y * ow + x) * 4) as usize);
            dst[to..to + 4].copy_from_slice(&src[from..from + 4]);
        }
    }
    Some(out)
}

/// Cuts the corners of a finished picture round.
fn round(pm: &mut Pixmap, r: u32) {
    let (w, h) = (pm.width(), pm.height());
    let r = r.min(w / 2).min(h / 2);
    if r == 0 {
        return;
    }
    let data = pm.data_mut();
    let rf = r as f32;
    for y in 0..r {
        for x in 0..r {
            let (dx, dy) = (rf - x as f32 - 0.5, rf - y as f32 - 0.5);
            let a = (rf - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
            if a >= 1.0 {
                continue;
            }
            for (cx, cy) in [(x, y), (w - 1 - x, y), (x, h - 1 - y), (w - 1 - x, h - 1 - y)] {
                let i = ((cy * w + cx) * 4) as usize;
                for c in &mut data[i..i + 4] {
                    *c = (*c as f32 * a) as u8;
                }
            }
        }
    }
}

/// `pm` (of a picture `of` that size) cut or fitted as `want` asks.
fn sized(pm: Pixmap, of: (u32, u32), want: &Want) -> Option<Pixmap> {
    let (w, h) = match want.fit {
        Fit::Cover => (want.w, want.h),
        Fit::Contain => {
            let (w, h) = contain(of, want.w as f32, want.h as f32);
            (w as u32, h as u32)
        }
    };
    let pm = crate::image::halved(pm, (w as f32, h as f32));
    let mut pm = crate::backdrop::cover_at(&pm, w, h, 0.5)?;
    round(&mut pm, want.radius);
    Some(pm)
}

fn picture(data: Arc<Vec<u8>>, want: &Want) -> Option<Thumb> {
    let svg = !data.starts_with(&[0x89]) && !data.starts_with(&[0xff, 0xd8]) && !data.starts_with(b"GIF8") && !data.starts_with(b"RIFF");
    // Nothing is read but this file, whatever is in it.
    let nothing = usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(|_, _| None) };
    if svg {
        if !crate::image::reasonable(&data) {
            return None;
        }
        let tree = usvg::Tree::from_data(&data, &usvg::Options { image_href_resolver: nothing, ..usvg::Options::default() }).ok()?;
        let s = tree.size();
        let k = match want.fit {
            Fit::Cover => (want.w as f32 / s.width()).max(want.h as f32 / s.height()),
            Fit::Contain => (want.w as f32 / s.width()).min(want.h as f32 / s.height()),
        };
        let (w, h) = ((s.width() * k).round().clamp(1.0, 2048.0) as u32, (s.height() * k).round().clamp(1.0, 2048.0) as u32);
        let mut pm = Pixmap::new(w, h)?;
        resvg::render(&tree, Transform::from_scale(k, k), &mut pm.as_mut());
        let pm = sized(pm, (w, h), want)?;
        return Some(Thumb::Picture(pm, (s.width().round() as u32, s.height().round() as u32)));
    }
    let (w, h) = header_size(&data)?;
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_PIXELS {
        return None;
    }
    let o = orientation(&data);
    let natural = if o >= 5 { (h, w) } else { (w, h) };
    let kind = match &data[..] {
        [0xff, 0xd8, ..] => usvg::ImageKind::JPEG(data.clone()),
        [0x89, ..] => usvg::ImageKind::PNG(data.clone()),
        [b'G', ..] => usvg::ImageKind::GIF(data.clone()),
        _ => usvg::ImageKind::WEBP(data.clone()),
    };
    let options = usvg::Options {
        image_href_resolver: usvg::ImageHrefResolver { resolve_data: Box::new(|_, _, _| None), resolve_string: Box::new(move |_, _| Some(kind.clone())) },
        ..usvg::Options::default()
    };
    // Drawn a few times larger than asked, then made small with every pixel counted.
    let turned_want = if o >= 5 { (want.h, want.w) } else { (want.w, want.h) };
    let (kw, kh) = (turned_want.0 as f32 / w as f32, turned_want.1 as f32 / h as f32);
    let k = match want.fit {
        Fit::Cover => kw.max(kh),
        Fit::Contain => kw.min(kh),
    };
    let k = (k.min(1.0) * 4.0).min(1.0);
    let (mw, mh) = (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1));
    let tree = usvg::Tree::from_str(
        &format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="{mw}" height="{mh}"><image width="{mw}" height="{mh}" preserveAspectRatio="none" href="picture"/></svg>"#),
        &options,
    )
    .ok()?;
    let mut pm = Pixmap::new(mw, mh)?;
    resvg::render(&tree, Transform::identity(), &mut pm.as_mut());
    // A file that is no picture draws nothing.
    if pm.pixels().iter().all(|p| p.alpha() == 0) {
        return None;
    }
    let small = crate::image::halved(pm, (turned_want.0 as f32, turned_want.1 as f32));
    let pm = turned(small, o)?;
    let pm = sized(pm, natural, want)?;
    Some(Thumb::Picture(pm, natural))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, data: &[u8]) -> PathBuf {
        let p = std::env::temp_dir().join(format!("lite-thumbs-{}-{name}", std::process::id()));
        std::fs::write(&p, data).unwrap();
        p
    }

    /// A 40x20 picture, red on the left and blue on the right.
    fn png() -> Vec<u8> {
        let mut pm = Pixmap::new(40, 20).unwrap();
        for (i, p) in pm.data_mut().chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(if i % 40 < 20 { &[255, 0, 0, 255] } else { &[0, 0, 255, 255] });
        }
        pm.encode_png().unwrap()
    }

    fn want(path: &Path, w: u32, h: u32, fit: Fit) -> Want {
        Want { path: path.to_path_buf(), stamp: stamp(path), w, h, fit, radius: 0 }
    }

    #[test]
    fn a_picture_is_fitted_or_cut() {
        let p = file("a.png", &png());
        assert_eq!(dimensions(&p), Some((40, 20)));
        let Some(Thumb::Picture(pm, natural)) = render(&want(&p, 20, 20, Fit::Contain)) else { panic!("contain") };
        assert_eq!((pm.width(), pm.height(), natural), (20, 10, (40, 20)));
        assert!(pm.pixel(2, 5).unwrap().red() > 200 && pm.pixel(17, 5).unwrap().blue() > 200);
        let Some(Thumb::Picture(pm, _)) = render(&want(&p, 16, 16, Fit::Cover)) else { panic!("cover") };
        assert_eq!((pm.width(), pm.height()), (16, 16));
        std::fs::remove_file(p).unwrap();
    }

    #[test]
    fn text_has_first_lines_and_binary_has_none() {
        let t = file("a.txt", b"one\n\ttwo\n");
        let Some(Thumb::Text(l)) = render(&want(&t, 10, 10, Fit::Contain)) else { panic!("text") };
        assert_eq!(l, ["one", "    two"]);
        let b = file("b.txt", &[1, 0, 2]);
        assert!(render(&want(&b, 10, 10, Fit::Contain)).is_none());
        let bad = file("c.png", b"not a picture");
        assert!(render(&want(&bad, 10, 10, Fit::Contain)).is_none());
        for p in [t, b, bad] {
            std::fs::remove_file(p).unwrap();
        }
    }

    #[test]
    fn exif_orientation_is_read_and_applied() {
        // SOI, APP1 with one IFD entry: orientation 6, little endian.
        let mut j = vec![0xff, 0xd8, 0xff, 0xe1, 0, 34];
        j.extend_from_slice(b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0");
        assert_eq!(orientation(&j), 6);
        let mut pm = Pixmap::new(2, 1).unwrap();
        pm.data_mut().copy_from_slice(&[255, 0, 0, 255, 0, 0, 255, 255]);
        let t = turned(pm, 6).unwrap();
        assert_eq!((t.width(), t.height()), (1, 2));
        assert_eq!(t.pixel(0, 0).unwrap().red(), 255);
    }

    #[test]
    fn made_on_a_thread_and_kept() {
        let p = file("d.png", &png());
        let mut t = Thumbs::new().unwrap();
        let w = want(&p, 16, 16, Fit::Cover);
        assert!(t.get(&w).is_none() && t.pending());
        for _ in 0..500 {
            if t.take() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(t.get(&w).is_some() && !t.pending());
        std::fs::remove_file(p).unwrap();
    }
}
