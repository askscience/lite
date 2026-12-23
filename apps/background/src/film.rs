//! The file a moving wallpaper plays from: frames already at their size, each holding
//! only what differs from the one before, packed with LZ4.
//!
//! Playing it takes one picture in memory however long the film is: a frame is read,
//! unpacked and laid over the last one. The last record leads from the last frame back
//! to the first, so a loop redraws no more than any other step.
//!
//! ```text
//! "litemov1"  width u32  height u32  rounds u32 (0: for ever)  frames u32
//! frames + 1 records:
//!   length of the rest u32  milliseconds u32  kind u8  colors u16  areas u16
//!   areas (x, y, width, height: u16)  colors (r, g, b)  LZ4 block
//! ```
//!
//! The block holds the areas' pixels, row after row: one byte each, a color of the
//! list (kind 0), or RGB565 with an ordered dither (kind 1) when they have more than
//! 256 colors. Numbers are little endian.

use std::fs::File;
use std::io::{self, Seek, SeekFrom, Write};
use std::os::unix::fs::FileExt;
use std::path::Path;

/// x, y, width, height.
pub type Area = (u32, u32, u32, u32);

const MAGIC: &[u8; 8] = b"litemov1";
const HEADER: u64 = 24;
/// Rows looked at together for what changed.
const BAND: usize = 32;
/// The largest side of a film.
pub const SIDE: u32 = 8192;

const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

/// Where two pictures of RGB pixels, `w` wide, differ.
fn changed(old: &[u8], new: &[u8], w: usize) -> Vec<Area> {
    let mut out: Vec<Area> = Vec::new();
    let row = w * 3;
    for (b, (o, n)) in old.chunks(row * BAND).zip(new.chunks(row * BAND)).enumerate() {
        let (mut x0, mut x1, mut y0, mut y1) = (w, 0, usize::MAX, 0);
        for (y, (o, n)) in o.chunks_exact(row).zip(n.chunks_exact(row)).enumerate() {
            if o == n {
                continue;
            }
            let first = o.iter().zip(n).position(|(a, b)| a != b).unwrap_or(0) / 3;
            let last = o.iter().zip(n).rposition(|(a, b)| a != b).unwrap_or(row - 1) / 3;
            (x0, x1) = (x0.min(first), x1.max(last + 1));
            (y0, y1) = (y0.min(y), y + 1);
        }
        if x1 <= x0 {
            continue;
        }
        let (x, y, aw, ah) = (x0 as u32, (b * BAND + y0) as u32, (x1 - x0) as u32, (y1 - y0) as u32);
        // One area with the band above, where that adds little.
        if let Some(l) = out.last_mut().filter(|l| l.1 + l.3 == y) {
            let (ux, ux1) = (l.0.min(x), (l.0 + l.2).max(x + aw));
            let whole = (ux1 - ux) as u64 * (l.3 + ah) as u64;
            if whole * 4 <= (l.2 as u64 * l.3 as u64 + aw as u64 * ah as u64) * 5 {
                *l = (ux, l.1, ux1 - ux, l.3 + ah);
                continue;
            }
        }
        out.push((x, y, aw, ah));
    }
    out
}

/// Up to 256 colors and the number of each.
struct Colors {
    list: Vec<[u8; 3]>,
    /// Color + 1 (0: free) and its number, by a hash.
    slots: Vec<(u32, u8)>,
}

impl Colors {
    fn new() -> Colors {
        Colors { list: Vec::new(), slots: vec![(0, 0); 1024] }
    }

    fn number(&mut self, c: [u8; 3]) -> Option<u8> {
        let key = u32::from_le_bytes([c[0], c[1], c[2], 0]) + 1;
        let mut at = (key.wrapping_mul(0x9E37_79B1) >> 22) as usize;
        loop {
            let s = self.slots[at];
            if s.0 == key {
                return Some(s.1);
            }
            if s.0 == 0 {
                if self.list.len() == 256 {
                    return None;
                }
                let n = self.list.len() as u8;
                self.list.push(c);
                self.slots[at] = (key, n);
                return Some(n);
            }
            at = (at + 1) & 1023;
        }
    }
}

pub struct Writer {
    out: io::BufWriter<File>,
    size: (usize, usize),
    first: Vec<u8>,
    prev: Vec<u8>,
    raw: Vec<u8>,
    packed: Vec<u8>,
    /// The record of the last frame: it waits, for its time grows with a frame that
    /// is the same.
    rec: Vec<u8>,
    frames: u32,
    first_ms: u32,
    /// Bytes written, pixels changed and milliseconds, so far.
    pub bytes: u64,
    pub pixels: u64,
    pub ms: u64,
}

impl Writer {
    pub fn new(path: &Path, w: u32, h: u32) -> io::Result<Writer> {
        if w == 0 || h == 0 || w > SIDE || h > SIDE {
            return Err(io::Error::other(format!("{w} x {h} pixels")));
        }
        let mut out = io::BufWriter::new(File::create(path)?);
        out.write_all(&[0; HEADER as usize])?;
        Ok(Writer { out, size: (w as usize, h as usize), first: Vec::new(), prev: Vec::new(), raw: Vec::new(), packed: Vec::new(), rec: Vec::new(), frames: 0, first_ms: 0, bytes: HEADER, pixels: 0, ms: 0 })
    }

    /// The next frame, RGB, shown for `ms`.
    pub fn frame(&mut self, rgb: &[u8], ms: u32) -> io::Result<()> {
        let (w, h) = self.size;
        if rgb.len() != w * h * 3 {
            return Err(io::Error::other("a frame of another size"));
        }
        self.ms += ms as u64;
        let areas = if self.frames == 0 { vec![(0, 0, w as u32, h as u32)] } else { changed(&self.prev, rgb, w) };
        if areas.is_empty() {
            let old = u32::from_le_bytes(self.rec[4..8].try_into().unwrap());
            self.rec[4..8].copy_from_slice(&old.saturating_add(ms).to_le_bytes());
            return Ok(());
        }
        self.flush_record()?;
        self.record(rgb, &areas, ms);
        if self.frames == 0 {
            self.first = rgb.to_vec();
            self.prev = rgb.to_vec();
        } else {
            self.pixels += areas.iter().map(|a| a.2 as u64 * a.3 as u64).sum::<u64>();
            self.prev.copy_from_slice(rgb);
        }
        self.frames += 1;
        Ok(())
    }

    fn flush_record(&mut self) -> io::Result<()> {
        if self.frames == 1 && !self.rec.is_empty() {
            self.first_ms = u32::from_le_bytes(self.rec[4..8].try_into().unwrap());
        }
        self.bytes += self.rec.len() as u64;
        self.out.write_all(&self.rec)?;
        self.rec.clear();
        Ok(())
    }

    fn record(&mut self, rgb: &[u8], areas: &[Area], ms: u32) {
        let w = self.size.0;
        let rows = |a: &Area| {
            let a = *a;
            (a.1 as usize..(a.1 + a.3) as usize).map(move |y| (a.0 as usize, y, &rgb[(y * w + a.0 as usize) * 3..(y * w + (a.0 + a.2) as usize) * 3]))
        };
        let mut colors = Colors::new();
        self.raw.clear();
        let fits = areas.iter().flat_map(rows).all(|(_, _, row)| {
            row.chunks_exact(3).all(|p| match colors.number([p[0], p[1], p[2]]) {
                Some(n) => {
                    self.raw.push(n);
                    true
                }
                None => false,
            })
        });
        if !fits {
            colors.list.clear();
            self.raw.clear();
            for (x0, y, row) in areas.iter().flat_map(rows) {
                for (i, p) in row.chunks_exact(3).enumerate() {
                    let d = BAYER[y & 3][(x0 + i) & 3] as u32 * 2 + 1;
                    let level = |v: u8, top: u32| (v as u32 * top * 32 + d * 255) / (255 * 32);
                    let [r, g, b] = [level(p[0], 31), level(p[1], 63), level(p[2], 31)];
                    self.raw.extend_from_slice(&((r << 11 | g << 5 | b) as u16).to_le_bytes());
                }
            }
        }
        self.packed.resize(lz4_flex::block::get_maximum_output_size(self.raw.len()), 0);
        let packed = lz4_flex::block::compress_into(&self.raw, &mut self.packed).expect("the buffer has the largest size");
        let r = &mut self.rec;
        r.clear();
        r.extend_from_slice(&[0; 4]);
        r.extend_from_slice(&ms.to_le_bytes());
        r.push(!fits as u8);
        r.extend_from_slice(&(colors.list.len() as u16).to_le_bytes());
        r.extend_from_slice(&(areas.len() as u16).to_le_bytes());
        for a in areas {
            for v in [a.0, a.1, a.2, a.3] {
                r.extend_from_slice(&(v as u16).to_le_bytes());
            }
        }
        r.extend(colors.list.iter().flatten());
        r.extend_from_slice(&self.packed[..packed]);
        let len = r.len() as u32 - 4;
        r[..4].copy_from_slice(&len.to_le_bytes());
    }

    /// Ends the film; false when it does not move (one frame), and is of no use.
    pub fn finish(mut self, rounds: u32) -> io::Result<bool> {
        if self.frames < 2 {
            return Ok(false);
        }
        self.flush_record()?;
        let back = changed(&self.prev, &self.first, self.size.0);
        // The same picture at both ends: a record of one pixel, not of none.
        let back = if back.is_empty() { vec![(0, 0, 1, 1)] } else { back };
        let (first, ms) = (std::mem::take(&mut self.first), self.first_ms);
        self.record(&first, &back, ms);
        self.flush_record()?;
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(MAGIC)?;
        for v in [self.size.0 as u32, self.size.1 as u32, rounds, self.frames] {
            self.out.write_all(&v.to_le_bytes())?;
        }
        self.out.flush()?;
        Ok(true)
    }
}

/// A film being played.
pub struct Film {
    file: File,
    pub size: (u32, u32),
    rounds: u32,
    frames: u32,
    /// The next record and where it is; where the second one is.
    next: u32,
    at: u64,
    second: u64,
    round: u32,
    rec: Vec<u8>,
    raw: Vec<u8>,
    /// What the last frame changed.
    pub areas: Vec<Area>,
}

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "a damaged film")
}

fn short(b: &[u8], at: usize) -> usize {
    u16::from_le_bytes([b[at], b[at + 1]]) as usize
}

impl Film {
    pub fn open(path: &Path) -> io::Result<Film> {
        let file = File::open(path)?;
        let mut h = [0u8; HEADER as usize];
        file.read_exact_at(&mut h, 0)?;
        let n = |i: usize| u32::from_le_bytes(h[8 + i * 4..12 + i * 4].try_into().unwrap());
        let size = (n(0), n(1));
        if &h[..8] != MAGIC || size.0 == 0 || size.1 == 0 || size.0 > SIDE || size.1 > SIDE || n(3) < 2 {
            return Err(bad());
        }
        Ok(Film { file, size, rounds: n(2), frames: n(3), next: 0, at: HEADER, second: HEADER, round: 0, rec: Vec::new(), raw: Vec::new(), areas: Vec::new() })
    }

    /// Pixels of a picture for [`Film::step`].
    pub fn canvas_len(&self) -> usize {
        self.size.0 as usize * self.size.1 as usize
    }

    /// Lays the next frame over `canvas` (XRGB8888) and says how many
    /// milliseconds it stays; [`Film::areas`] are what changed. `None`: the last round
    /// is over, and its last frame stays.
    pub fn step(&mut self, canvas: &mut [u32]) -> io::Result<Option<u32>> {
        let back = self.next == self.frames;
        if back {
            self.round += 1;
            if self.rounds != 0 && self.round >= self.rounds {
                self.areas.clear();
                return Ok(None);
            }
        }
        let mut len = [0u8; 4];
        self.file.read_exact_at(&mut len, self.at)?;
        let len = u32::from_le_bytes(len) as usize;
        // No record is larger than its pixels at two bytes each and some room.
        if !(9..=self.canvas_len() * 3 + (1 << 20)).contains(&len) {
            return Err(bad());
        }
        self.rec.resize(len, 0);
        self.file.read_exact_at(&mut self.rec, self.at + 4)?;
        self.at += 4 + len as u64;
        if back {
            (self.at, self.next) = (self.second, 1);
        } else {
            if self.next == 0 {
                self.second = self.at;
            }
            self.next += 1;
        }
        self.lay(canvas).map(Some)
    }

    fn lay(&mut self, canvas: &mut [u32]) -> io::Result<u32> {
        let r = &self.rec;
        let ms = u32::from_le_bytes(r[..4].try_into().unwrap());
        let (kind, colors, areas) = (r[4], short(r, 5), short(r, 7));
        let from = 9 + areas * 8;
        let body = from + colors * 3;
        if body > r.len() || colors > 256 || kind > 1 || canvas.len() != self.canvas_len() {
            return Err(bad());
        }
        let (w, h) = (self.size.0 as usize, self.size.1 as usize);
        self.areas.clear();
        let mut pixels = 0;
        for i in 0..areas {
            let a = 9 + i * 8;
            let (x, y, aw, ah) = (short(r, a), short(r, a + 2), short(r, a + 4), short(r, a + 6));
            if aw == 0 || ah == 0 || x + aw > w || y + ah > h {
                return Err(bad());
            }
            pixels += aw * ah;
            self.areas.push((x as u32, y as u32, aw as u32, ah as u32));
        }
        // The areas never lie over each other.
        if pixels > w * h {
            return Err(bad());
        }
        self.raw.resize(pixels << kind, 0);
        if lz4_flex::block::decompress_into(&r[body..], &mut self.raw).ok() != Some(self.raw.len()) {
            return Err(bad());
        }
        let mut list = [0u32; 256];
        for (l, c) in list.iter_mut().zip(r[from..body].chunks_exact(3)) {
            *l = u32::from_be_bytes([255, c[0], c[1], c[2]]);
        }
        let mut rest = &self.raw[..];
        for a in &self.areas {
            let (x, aw) = (a.0 as usize, a.2 as usize);
            for y in a.1 as usize..(a.1 + a.3) as usize {
                let to = &mut canvas[y * w + x..y * w + x + aw];
                let (row, more) = rest.split_at(aw << kind);
                rest = more;
                if kind == 0 {
                    for (t, n) in to.iter_mut().zip(row) {
                        *t = list[*n as usize];
                    }
                } else {
                    for (t, p) in to.iter_mut().zip(row.chunks_exact(2)) {
                        let v = u16::from_le_bytes([p[0], p[1]]) as u32;
                        let (r, g, b) = (v >> 11, v >> 5 & 63, v & 31);
                        *t = 0xff00_0000 | (r << 3 | r >> 2) << 16 | (g << 2 | g >> 4) << 8 | b << 3 | b >> 2;
                    }
                }
            }
        }
        Ok(ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("lite-film-{name}-{}", std::process::id()))
    }

    /// A ground with a square at `x`.
    fn square(x: usize, (w, h): (usize, usize)) -> Vec<u8> {
        (0..w * h).flat_map(|i| if (x..x + 10).contains(&(i % w)) && (40..50).contains(&(i / w)) { [250, 20, 10] } else { [1, 2, 3] }).collect()
    }

    fn rgb(canvas: &[u32]) -> Vec<u8> {
        canvas.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect()
    }

    #[test]
    fn plays_what_was_written_and_changes_only_what_moves() {
        let (path, size) = (tmp("plays"), (120, 100));
        let mut f = Writer::new(&path, 120, 100).unwrap();
        f.frame(&square(0, size), 40).unwrap();
        f.frame(&square(20, size), 50).unwrap();
        // The same again: it only lasts longer.
        f.frame(&square(20, size), 25).unwrap();
        f.frame(&square(60, size), 60).unwrap();
        assert!(f.finish(0).unwrap());
        let mut f = Film::open(&path).unwrap();
        let mut c = vec![0; f.canvas_len()];
        assert_eq!(f.step(&mut c).unwrap(), Some(40));
        assert_eq!((rgb(&c), &f.areas[..]), (square(0, size), &[(0, 0, 120, 100)][..]));
        for _ in 0..3 {
            assert_eq!(f.step(&mut c).unwrap(), Some(75));
            assert_eq!((rgb(&c), &f.areas[..]), (square(20, size), &[(0, 40, 30, 10)][..]));
            assert_eq!(f.step(&mut c).unwrap(), Some(60));
            assert_eq!(rgb(&c), square(60, size));
            // Back to the first, with no whole picture.
            assert_eq!(f.step(&mut c).unwrap(), Some(40));
            assert_eq!((rgb(&c), &f.areas[..]), (square(0, size), &[(0, 40, 70, 10)][..]));
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn ends_after_its_rounds_on_the_last_frame() {
        let (path, size) = (tmp("rounds"), (64, 60));
        let mut f = Writer::new(&path, 64, 60).unwrap();
        f.frame(&square(0, size), 10).unwrap();
        f.frame(&square(30, size), 10).unwrap();
        f.finish(2).unwrap();
        let mut f = Film::open(&path).unwrap();
        let mut c = vec![0; f.canvas_len()];
        let mut n = 0;
        while f.step(&mut c).unwrap().is_some() {
            n += 1;
        }
        assert_eq!((n, rgb(&c)), (4, square(30, size)));
        assert_eq!(f.step(&mut c).unwrap(), None);
        // One frame is no film.
        let mut f = Writer::new(&path, 64, 60).unwrap();
        f.frame(&square(0, size), 10).unwrap();
        f.frame(&square(0, size), 10).unwrap();
        assert!(!f.finish(0).unwrap());
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn many_colors_stay_close() {
        let path = tmp("colors");
        let ramp = |k: usize| (0..100 * 40).flat_map(|i| [(i % 251) as u8, (i / 17 + k) as u8, (i % 199) as u8]).collect::<Vec<u8>>();
        let mut f = Writer::new(&path, 100, 40).unwrap();
        f.frame(&ramp(0), 10).unwrap();
        f.frame(&ramp(3), 10).unwrap();
        f.finish(0).unwrap();
        let mut f = Film::open(&path).unwrap();
        let mut c = vec![0; f.canvas_len()];
        for k in [0, 3, 0] {
            f.step(&mut c).unwrap();
            assert!(rgb(&c).iter().zip(ramp(k)).all(|(a, b)| a.abs_diff(b) <= 9), "frame {k}");
        }
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn a_damaged_film_is_an_error() {
        let (path, size) = (tmp("damaged"), (64, 60));
        let mut f = Writer::new(&path, 64, 60).unwrap();
        f.frame(&square(0, size), 10).unwrap();
        f.frame(&square(30, size), 10).unwrap();
        f.finish(0).unwrap();
        let good = std::fs::read(&path).unwrap();
        for at in (24..good.len()).step_by(3) {
            let mut b = good.clone();
            b[at] ^= 0xff;
            std::fs::write(&path, &b[..if at % 2 == 0 { b.len() } else { at }]).unwrap();
            let mut f = Film::open(&path).unwrap();
            let mut c = vec![0; f.canvas_len()];
            for _ in 0..6 {
                if f.step(&mut c).is_err() {
                    break;
                }
            }
        }
        std::fs::write(&path, b"litemov1").unwrap();
        assert!(Film::open(&path).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
