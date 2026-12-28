//! Pictures on their way to a phone: small JPEGs, in base64.

use std::path::Path;

use base64::Engine;
use image::{imageops::FilterType, DynamicImage, GenericImageView};

const MAX_FILE: u64 = 40 * 1024 * 1024;
const MAX_PIXELS: u64 = 80_000_000;

/// The picture at `path`, its long side at most `side`.
pub fn picture(path: &Path, side: u32) -> Option<String> {
    let m = std::fs::metadata(path).ok()?;
    if !m.is_file() || m.len() > MAX_FILE {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let format = image::guess_format(&data).ok()?;
    let (w, h) = image::io::Reader::with_format(std::io::Cursor::new(&data), format).into_dimensions().ok()?;
    if w as u64 * h as u64 > MAX_PIXELS {
        return None;
    }
    encode(&image::load_from_memory_with_format(&data, format).ok()?, side)
}

pub fn encode(img: &DynamicImage, side: u32) -> Option<String> {
    let (w, h) = img.dimensions();
    let img = if w.max(h) > side { img.resize(side, side, FilterType::Triangle) } else { img.clone() };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82).encode_image(&img.to_rgb8()).ok()?;
    Some(base64::engine::general_purpose::STANDARD.encode(out))
}

/// The wallpaper of the session: what changes with it, and how to draw it.
pub fn wallpaper_mark() -> String {
    lite_core::Settings::load().wallpaper.to_string()
}

pub fn wallpaper(side: u32) -> Option<String> {
    let (w, h) = (side, side * 10 / 16);
    let mut pm = lite_ui::tiny_skia::Pixmap::new(w, h)?;
    lite_core::wallpaper::paint(&mut pm, lite_core::Settings::load().wallpaper, false);
    let rgb: Vec<u8> = pm.data().chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    encode(&DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, rgb)?), side)
}
