//! Contact photos: whatever the user uploads (or a vCard carries) is decoded,
//! cropped to a centred square, scaled to at most 512 px and stored as JPEG.
//! The window crops on the client first, so the centre crop here only
//! matters for imports and tools.

use base64::Engine;
use lite_compat::errors::AppError;

/// Largest input accepted (bytes, after base64 decoding).
pub const MAX_INPUT: usize = 15 * 1024 * 1024;
/// Side of the stored square.
pub const SIDE: u32 = 512;

/// Bytes from a `data:image/...;base64,...` URL or bare base64.
pub fn from_data_url(s: &str) -> Result<Vec<u8>, AppError> {
    let b64 = match s.trim().strip_prefix("data:") {
        Some(rest) => rest.split_once(',').map(|(_, d)| d).ok_or_else(|| AppError::BadRequest("invalid data URL".into()))?,
        None => s.trim(),
    };
    let clean: String = b64.chars().filter(|c| !c.is_whitespace()).collect();
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(clean.as_bytes())
        .map_err(|_| AppError::BadRequest("photo is not valid base64".into()))?;
    if bytes.len() > MAX_INPUT {
        return Err(AppError::BadRequest("photo is too large (15 MB max)".into()));
    }
    Ok(bytes)
}

/// Decode, crop square, scale and re-encode as JPEG.
pub fn normalize(bytes: &[u8]) -> Result<Vec<u8>, AppError> {
    if bytes.len() > MAX_INPUT {
        return Err(AppError::BadRequest("photo is too large (15 MB max)".into()));
    }
    let img = image::load_from_memory(bytes)
        .map_err(|e| AppError::BadRequest(format!("unsupported image: {e}")))?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return Err(AppError::BadRequest("empty image".into()));
    }
    let side = w.min(h);
    let square = img.crop_imm((w - side) / 2, (h - side) / 2, side, side);
    let out = if side > SIDE {
        square.resize_exact(SIDE, SIDE, image::imageops::FilterType::Lanczos3)
    } else {
        square
    };
    let rgb = out.to_rgb8();
    let mut buf = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut buf, 86)
        .encode(rgb.as_raw(), rgb.width(), rgb.height(), image::ColorType::Rgb8)
        .map_err(|e| AppError::Internal(format!("photo encode: {e}")))?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb([200, 100, 50]));
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgb8(img).write_to(&mut buf, image::ImageOutputFormat::Png).unwrap();
        buf.into_inner()
    }

    #[test]
    fn crops_square_and_scales_down() {
        let out = normalize(&png(1200, 800)).unwrap();
        let img = image::load_from_memory(&out).unwrap();
        assert_eq!((img.width(), img.height()), (SIDE, SIDE));
        let small = image::load_from_memory(&normalize(&png(100, 60)).unwrap()).unwrap();
        assert_eq!((small.width(), small.height()), (60, 60));
    }

    #[test]
    fn data_urls_decode() {
        let b64 = base64::engine::general_purpose::STANDARD.encode(png(4, 4));
        let bytes = from_data_url(&format!("data:image/png;base64,{b64}")).unwrap();
        assert!(normalize(&bytes).is_ok());
        assert!(normalize(b"not an image").is_err());
        assert!(from_data_url("data:image/png;base64,@@@").is_err());
    }
}
