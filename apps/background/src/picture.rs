//! `lite-background picture FILE`: a picture of the user's as the wallpaper.
//!
//! It is turned upright, made no larger than the largest screen needs and kept beside
//! the settings as a PNG: from then on every program that draws the wallpaper (the
//! desktop, the lock screen, the glass) reads a small file with no codec, and the
//! desktop does not change when the original is moved or deleted.
//!
//! One that moves (GIF, WebP) becomes a [`crate::film`] beside it afterwards: the still,
//! its first frame, is on screen at once. Frames are decoded one at a time and scaled
//! once, no larger than the screens need, with a cap on the frame rate and on the disk
//! that depends on the machine ([`Plan`]). What cannot be had cheaply stays a still.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use image::codecs::{gif::GifDecoder, webp::WebPDecoder};
use image::imageops::FilterType;
use image::{AnimationDecoder, DynamicImage, ImageDecoder, RgbaImage};
use lite_core::{bus, displays, wallpaper, Settings};

use crate::film::Writer;

/// The most pixels a picture may have (a bomb must not fill the memory).
const MAX_PIXELS: u64 = 120_000_000;
/// The kept picture's size when the screens cannot be asked.
const FALLBACK: (u32, u32) = (1920, 1200);

/// The size that covers `room` with a `(w, h)` picture, never enlarged.
fn target((w, h): (u32, u32), room: (u32, u32)) -> (u32, u32) {
    let k = (room.0 as f32 / w as f32).max(room.1 as f32 / h as f32).min(1.0);
    (((w as f32 * k).round() as u32).max(1), ((h as f32 * k).round() as u32).max(1))
}

/// The picture as its EXIF orientation says it stands.
fn upright(img: DynamicImage, orientation: u32) -> DynamicImage {
    match orientation {
        2 => img.fliph(),
        3 => img.rotate180(),
        4 => img.flipv(),
        5 => img.rotate90().fliph(),
        6 => img.rotate90(),
        7 => img.rotate270().fliph(),
        8 => img.rotate270(),
        _ => img,
    }
}

fn orientation(data: &[u8]) -> u32 {
    let read = exif::Reader::new().read_from_container(&mut std::io::Cursor::new(data));
    read.ok().and_then(|e| e.get_field(exif::Tag::Orientation, exif::In::PRIMARY)?.value.get_uint(0)).unwrap_or(1)
}

fn load(file: &Path, room: (u32, u32)) -> Result<image::RgbImage, String> {
    let data = std::fs::read(file).map_err(|e| e.to_string())?;
    let open = || image::io::Reader::new(std::io::Cursor::new(&data)).with_guessed_format().map_err(|e| e.to_string());
    let (w, h) = open()?.into_dimensions().map_err(|e| e.to_string())?;
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_PIXELS {
        return Err(format!("{w} x {h} pixels are too many"));
    }
    let img = upright(open()?.decode().map_err(|e| e.to_string())?, orientation(&data));
    let size = (img.width(), img.height());
    let to = target(size, room);
    let img = if to == size { img } else { img.resize_exact(to.0, to.1, FilterType::Triangle) };
    // Nothing shines through a wallpaper: transparent parts are black.
    let mut out = image::RgbaImage::from_pixel(to.0, to.1, image::Rgba([0, 0, 0, 255]));
    image::imageops::overlay(&mut out, &img.to_rgba8(), 0, 0);
    Ok(DynamicImage::ImageRgba8(out).to_rgb8())
}

/// How a moving picture is kept.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Plan {
    /// The shortest time a frame stays; shorter ones are left out.
    min_ms: u32,
    /// The largest film, in pixels.
    pixels: u64,
    /// The screen it is made for: scaled and cut to it, so that showing it is a plain
    /// copy. Without one the compositor scales.
    exact: Option<(u32, u32)>,
    /// The most pixels that change in a second, and the largest file.
    speed: u64,
    disk: u64,
}

/// The plans to try, best first. The netbook class has no GPU to scale with, and one
/// frame of a whole screen takes it 20 ms.
fn plans(slow: bool, room: (u32, u32)) -> Vec<Plan> {
    if slow {
        let p = Plan { min_ms: 100, pixels: 1024 * 768, exact: Some(room), speed: 3_500_000, disk: 48 << 20 };
        return vec![p, Plan { min_ms: 200, ..p }];
    }
    let p = Plan { min_ms: 33, pixels: 1920 * 1200, exact: None, speed: 72_000_000, disk: 128 << 20 };
    vec![p, Plan { min_ms: 50, pixels: p.pixels / 2, ..p }, Plan { min_ms: 80, pixels: p.pixels / 4, ..p }]
}

/// The largest moving picture that is read, in pixels: its canvas is in memory twice
/// while it is made into a film.
fn canvas_max(slow: bool) -> u64 {
    if slow {
        3_000_000
    } else {
        9_000_000
    }
}

/// How often a picture plays (0: for ever), which the decoders do not tell: the word of
/// GIF's looping extension, or of WebP's `ANIM` chunk. `head` is the start of the file.
fn rounds(head: &[u8], webp: bool) -> u32 {
    let find = |w: &[u8]| head.windows(w.len()).position(|x| x == w).map(|i| i + w.len());
    let word = |i: usize| head.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as u32);
    if webp {
        // After its size (4 bytes) and a color (4).
        return find(b"ANIM").and_then(|i| word(i + 8)).unwrap_or(0);
    }
    // A block of 3 bytes, the first a 1. It counts what comes after the first round.
    match find(b"NETSCAPE2.0").filter(|&i| head.get(i..i + 2) == Some(&[3, 1])).and_then(|i| word(i + 2)) {
        Some(0) => 0,
        Some(n) => n + 1,
        None => 1,
    }
}

/// How long a frame stays, as browsers do it: next to nothing means a tenth of a second.
fn stays(d: image::Delay) -> u32 {
    let (n, d) = d.numer_denom_ms();
    match n / d.max(1) {
        0..=10 => 100,
        ms => ms,
    }
}

/// A frame at the film's size, over black.
struct Sizer {
    /// Scaled to this first, then the middle of it cut out.
    to: (u32, u32),
    cut: (u32, u32),
    rgb: Vec<u8>,
}

impl Sizer {
    fn new(size: (u32, u32), p: &Plan) -> Sizer {
        let (w, h) = (size.0 as f64, size.1 as f64);
        let scaled = |k: f64| (((w * k).round() as u32).max(1), ((h * k).round() as u32).max(1));
        if let Some(e) = p.exact {
            let to = scaled((e.0 as f64 / w).max(e.1 as f64 / h));
            let to = (to.0.max(e.0), to.1.max(e.1));
            return Sizer { to, cut: e, rgb: Vec::new() };
        }
        let to = scaled((p.pixels as f64 / (w * h)).sqrt().min(1.0));
        Sizer { to, cut: to, rgb: Vec::new() }
    }

    fn frame(&mut self, img: RgbaImage) -> &[u8] {
        let size = img.dimensions();
        let img = if size == self.to {
            img
        } else if self.to.0 <= size.0 {
            image::imageops::thumbnail(&img, self.to.0, self.to.1)
        } else {
            image::imageops::resize(&img, self.to.0, self.to.1, FilterType::Triangle)
        };
        let (x, y) = ((self.to.0 - self.cut.0) / 2, (self.to.1 - self.cut.1) / 2);
        let (row, w) = (self.to.0 as usize * 4, self.cut.0 as usize * 4);
        self.rgb.clear();
        for line in img.as_raw().chunks_exact(row).skip(y as usize).take(self.cut.1 as usize) {
            for p in line[x as usize * 4..x as usize * 4 + w].chunks_exact(4) {
                match p[3] {
                    255 => self.rgb.extend_from_slice(&p[..3]),
                    0 => self.rgb.extend_from_slice(&[0; 3]),
                    a => self.rgb.extend(p[..3].iter().map(|c| ((*c as u16 * a as u16 + 127) / 255) as u8)),
                }
            }
        }
        &self.rgb
    }
}

/// What became of a plan.
#[derive(Debug, PartialEq)]
enum Made {
    Film,
    /// It has one frame.
    Still,
    /// More than the plan allows.
    TooMuch,
}

/// Writes the frames as a film of `plan` into `to`; `go` says whether it is still wanted.
fn film(frames: image::Frames, size: (u32, u32), rounds: u32, plan: &Plan, to: &Path, go: &dyn Fn() -> bool) -> Result<Made, String> {
    let mut sizer = Sizer::new(size, plan);
    let mut out = Writer::new(to, sizer.cut.0, sizer.cut.1).map_err(|e| e.to_string())?;
    // The frame that waits for its time to be long enough, and that time.
    let mut held: Option<(RgbaImage, u32)> = None;
    let fast = |o: &Writer, ms: u64| o.pixels * 1000 > plan.speed * o.ms.max(ms);
    for (i, f) in frames.enumerate() {
        // A file cut short plays as far as it goes.
        let Ok(f) = f else { break };
        let ms = stays(f.delay());
        match &mut held {
            Some((_, t)) if *t < plan.min_ms => {
                *t += ms;
                continue;
            }
            Some((img, t)) => {
                out.frame(sizer.frame(std::mem::take(img)), *t).map_err(|e| e.to_string())?;
            }
            None => {}
        }
        held = Some((f.into_buffer(), ms));
        // Early on, a busy start may still even out.
        if out.bytes > plan.disk || (out.ms > 4000 && fast(&out, 0)) {
            return Ok(Made::TooMuch);
        }
        if i % 32 == 31 && !go() {
            return Err("another background was chosen meanwhile".into());
        }
    }
    if let Some((img, t)) = held {
        out.frame(sizer.frame(img), t.max(plan.min_ms)).map_err(|e| e.to_string())?;
    }
    if out.bytes > plan.disk || fast(&out, 1000) {
        return Ok(Made::TooMuch);
    }
    Ok(if out.finish(rounds).map_err(|e| e.to_string())? { Made::Film } else { Made::Still })
}

/// Makes the film of a picture that moves; false for one that does not, or that would
/// cost too much.
fn animate(file: &Path, to: &Path, slow: bool, room: (u32, u32), go: &dyn Fn() -> bool) -> Result<bool, String> {
    let mut head = Vec::new();
    File::open(file).and_then(|f| f.take(1 << 16).read_to_end(&mut head)).map_err(|e| e.to_string())?;
    let webp = match image::guess_format(&head) {
        Ok(image::ImageFormat::Gif) => false,
        Ok(image::ImageFormat::WebP) => true,
        _ => return Ok(false),
    };
    let tmp = to.with_extension("tmp");
    for plan in plans(slow, room) {
        let data = BufReader::new(File::open(file).map_err(|e| e.to_string())?);
        let (size, frames) = if webp {
            let d = WebPDecoder::new(data).map_err(|e| e.to_string())?;
            if !d.has_animation() {
                return Ok(false);
            }
            (d.dimensions(), d.into_frames())
        } else {
            let d = GifDecoder::new(data).map_err(|e| e.to_string())?;
            (d.dimensions(), d.into_frames())
        };
        if size.0 == 0 || size.1 == 0 || size.0 as u64 * size.1 as u64 > canvas_max(slow) {
            return Ok(false);
        }
        let made = film(frames, size, rounds(&head, webp), &plan, &tmp, go);
        if made == Ok(Made::Film) {
            std::fs::rename(&tmp, to).map_err(|e| e.to_string())?;
            return Ok(true);
        }
        let _ = std::fs::remove_file(&tmp);
        if made? == Made::Still {
            return Ok(false);
        }
    }
    Ok(false)
}

/// Removes the pictures kept before `which`, their films and what an interrupted
/// choice left.
fn forget_others(which: usize) {
    let mine = format!("wallpaper-{which}.");
    for e in std::fs::read_dir(lite_core::settings::config_dir()).into_iter().flatten().flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let number = name.strip_prefix("wallpaper-").and_then(|n| n.split_once('.'));
        if !name.starts_with(&mine) && number.is_some_and(|(n, ext)| n.parse::<usize>().is_ok() && ["png", "film", "tmp"].contains(&ext)) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Keeps the picture `file` and makes it the wallpaper.
pub fn choose(file: &Path) -> Result<(), String> {
    let on = displays::screens_now();
    let room = on.iter().map(|s| match (s.mode, s.turned) {
        (Some(m), false) => (m.width, m.height),
        (Some(m), true) => (m.height, m.width),
        _ => (0, 0),
    }).fold((0, 0), |a, b| (a.0.max(b.0), a.1.max(b.1)));
    let room = if room.0 < 640 { FALLBACK } else { room };
    let img = load(file, room)?;
    let which = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs() as usize;
    let to = wallpaper::picture_file(which);
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    img.save(&to).map_err(|e| e.to_string())?;
    let mut s = Settings::load();
    s.wallpaper = which;
    s.save();
    bus::settings_changed();
    forget_others(which);
    let wanted = || Settings::load().wallpaper == which;
    let film = wallpaper::film_file(which);
    if animate(file, &film, lite_ui::machine::is_slow(), room, &wanted)? {
        bus::settings_changed();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_and_never_grows() {
        assert_eq!(target((4000, 3000), (1024, 600)), (1024, 768));
        assert_eq!(target((3000, 4000), (1024, 600)), (1024, 1365));
        assert_eq!(target((800, 600), (1920, 1200)), (800, 600));
    }

    /// A GIF of a white square that steps over a transparent canvas, 60 x 40.
    fn gif(steps: u32, ms: u32, to: &Path) {
        let mut e = image::codecs::gif::GifEncoder::new(File::create(to).unwrap());
        e.set_repeat(image::codecs::gif::Repeat::Infinite).unwrap();
        for i in 0..steps {
            let img = RgbaImage::from_fn(60, 40, |x, y| if x / 10 == i % 6 && y < 10 { image::Rgba([255; 4]) } else { image::Rgba([0; 4]) });
            e.encode_frame(image::Frame::from_parts(img, 0, 0, image::Delay::from_numer_denom_ms(ms, 1))).unwrap();
        }
    }

    fn play(film: &Path, n: usize) -> ((u32, u32), Vec<(u32, usize)>) {
        let mut f = crate::film::Film::open(film).unwrap();
        let mut c = vec![0; f.canvas_len()];
        let w = f.size.0 as usize;
        // Each frame's time and the column of its first white pixel.
        (f.size, (0..n).filter_map(|_| Some((f.step(&mut c).unwrap()?, c.chunks_exact(4).position(|p| p[0] > 200).unwrap() % w))).collect())
    }

    #[test]
    fn a_gif_becomes_a_film() {
        let dir = std::env::temp_dir().join(format!("lite-moving-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (src, to) = (dir.join("a.gif"), dir.join("a.film"));
        gif(3, 200, &src);
        assert!(animate(&src, &to, false, (1920, 1200), &|| true).unwrap());
        // The square is where each frame has it (nothing of the one before stays), and
        // it starts again.
        assert_eq!(play(&to, 4), ((60, 40), vec![(200, 0), (200, 10), (200, 20), (200, 0)]));
        // The netbook: at its screen's size, cut to its shape.
        assert!(animate(&src, &to, true, (120, 60), &|| true).unwrap());
        let (size, frames) = play(&to, 3);
        assert_eq!(size, (120, 60));
        assert!(frames[1].0 == 200 && frames[1].1.abs_diff(20) <= 1, "{frames:?}");
        // Faster than it may: every other frame, the time stays the same.
        gif(6, 20, &src);
        assert!(animate(&src, &to, false, (1920, 1200), &|| true).unwrap());
        assert_eq!(play(&to, 3).1, [(40, 0), (40, 20), (40, 40)]);
        // One frame does not move.
        gif(1, 100, &src);
        assert!(!animate(&src, &to, false, (1920, 1200), &|| true).unwrap());
        assert!(!to.with_extension("tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn too_much_is_a_still() {
        let to = std::env::temp_dir().join(format!("lite-much-{}.tmp", std::process::id()));
        // Noise, all of it new in every frame.
        let noise = |k: u32| RgbaImage::from_fn(200, 100, |x, y| image::Rgba([(x * 7 + y * 13 + k * 31) as u8, (x * y + k) as u8, (x + k * 5) as u8, 255]));
        let frames = || image::Frames::new(Box::new((0..20u32).map(move |k| Ok(image::Frame::from_parts(noise(k), 0, 0, image::Delay::from_numer_denom_ms(100, 1))))));
        let p = Plan { min_ms: 33, pixels: 1 << 20, exact: None, speed: 1 << 40, disk: 1 << 30 };
        let made = |p: &Plan| film(frames(), (200, 100), 0, p, &to, &|| true).unwrap();
        assert_eq!(made(&p), Made::Film);
        assert_eq!(made(&Plan { disk: 50_000, ..p }), Made::TooMuch);
        assert_eq!(made(&Plan { speed: 100_000, ..p }), Made::TooMuch);
        assert_eq!(made(&Plan { speed: 210_000, ..p }), Made::Film);
        std::fs::remove_file(&to).unwrap();
    }

    #[test]
    fn how_often_it_plays() {
        assert_eq!(rounds(b"GIF89a..!\xff\x0bNETSCAPE2.0\x03\x01\x00\x00\x00", false), 0);
        assert_eq!(rounds(b"GIF89a..!\xff\x0bNETSCAPE2.0\x03\x01\x02\x00\x00", false), 3);
        assert_eq!(rounds(b"GIF89a", false), 1);
        assert_eq!(rounds(b"RIFF....WEBPVP8X..ANIM\x06\x00\x00\x00\x00\x00\x00\x00\x05\x00", true), 5);
        assert_eq!(stays(image::Delay::from_numer_denom_ms(10, 1)), 100);
        assert_eq!(stays(image::Delay::from_numer_denom_ms(20, 1)), 20);
    }

    #[test]
    fn turned_upright() {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(2, 1, |x, _| image::Rgb([x as u8 * 255, 0, 0])));
        let up = upright(img, 6).to_rgb8();
        assert_eq!((up.dimensions(), up.get_pixel(0, 0).0[0], up.get_pixel(0, 1).0[0]), ((1, 2), 0, 255));
    }
}
