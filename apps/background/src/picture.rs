//! `lite-background picture FILE`: a picture of the user's as the wallpaper.
//!
//! It is turned upright, made no larger than the largest screen needs and kept beside
//! the settings as a PNG: from then on every program that draws the wallpaper (the
//! desktop, the lock screen, the glass) reads a small file with no codec, and the
//! desktop does not change when the original is moved or deleted.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use image::imageops::FilterType;
use image::DynamicImage;
use lite_core::{bus, displays, wallpaper, Settings};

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

/// Keeps the picture `file` and makes it the wallpaper.
pub fn choose(file: &Path) -> Result<(), String> {
    let on = displays::screens_now();
    let room = on.iter().map(|s| match (s.mode, s.turned) {
        (Some(m), false) => (m.width, m.height),
        (Some(m), true) => (m.height, m.width),
        _ => (0, 0),
    }).fold((0, 0), |a, b| (a.0.max(b.0), a.1.max(b.1)));
    let img = load(file, if room.0 < 640 { FALLBACK } else { room })?;
    let which = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs() as usize;
    let to = wallpaper::picture_file(which);
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    img.save(&to).map_err(|e| e.to_string())?;
    let mut s = Settings::load();
    let old = std::mem::replace(&mut s.wallpaper, which);
    s.save();
    bus::settings_changed();
    // The one before is of no use any more (a preset has no file).
    if wallpaper::is_picture(old) && old != which {
        let _ = std::fs::remove_file(wallpaper::picture_file(old));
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

    #[test]
    fn turned_upright() {
        let img = DynamicImage::ImageRgb8(image::RgbImage::from_fn(2, 1, |x, _| image::Rgb([x as u8 * 255, 0, 0])));
        let up = upright(img, 6).to_rgb8();
        assert_eq!((up.dimensions(), up.get_pixel(0, 0).0[0], up.get_pixel(0, 1).0[0]), ((1, 2), 0, 255));
    }
}
