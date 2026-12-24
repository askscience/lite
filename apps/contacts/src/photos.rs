//! Contact photos on screen. The core stores each photo as a JPEG of at most
//! 512 px; here it is decoded at the smallest scale the JPEG decoder offers for
//! the size shown (1/8 of the pixels for a list avatar), made round once by
//! `lite_ui::data::avatar_photo` and kept, so scrolling never decodes again.

use std::collections::HashMap;
use std::io::Cursor;

use image::codecs::jpeg::JpegDecoder;
use image::DynamicImage;
use lite_compat::Db;
use lite_contacts_core::store;
use lite_ui::data;
use lite_ui::tiny_skia::{IntSize, Pixmap};

use crate::USER;

/// Decodes an image to straight RGBA, at least `min_side` px on its short side
/// when the format can decode smaller (JPEG), else at full size.
pub fn decode(bytes: &[u8], min_side: u32) -> Option<(Vec<u8>, u32, u32)> {
    let img = match JpegDecoder::new(Cursor::new(bytes)) {
        Ok(mut dec) => {
            let _ = dec.scale(min_side.min(u16::MAX as u32) as u16, min_side.min(u16::MAX as u32) as u16);
            DynamicImage::from_decoder(dec).ok()?
        }
        Err(_) => image::load_from_memory(bytes).ok()?,
    };
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some((rgba.into_raw(), w, h))
}

/// The whole photo, for the head of the contact's page.
pub fn picture(bytes: &[u8]) -> Option<Pixmap> {
    let (mut px, w, h) = decode(bytes, u16::MAX as u32)?;
    for p in px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = (*c as u32 * a / 255) as u8;
        }
    }
    Pixmap::from_vec(px, IntSize::from_wh(w, h)?)
}

/// Round photos by contact id, then (photo revision, diameter); `None`
/// remembers a photo that could not be read. Looking one up allocates nothing.
#[derive(Default)]
pub struct Photos {
    cache: HashMap<String, Vec<(i64, u32, Option<Pixmap>)>>,
    count: usize,
}

impl Photos {
    /// The round photo of contact `id` at diameter `d`, read from the store the
    /// first time.
    pub fn get(&mut self, db: &Db, id: &str, rev: i64, d: u32) -> Option<&Pixmap> {
        let known = self.cache.get(id).is_some_and(|v| v.iter().any(|e| e.0 == rev && e.1 == d));
        if !known {
            if self.count > 600 {
                self.cache.clear();
                self.count = 0;
            }
            let p = store::get_photo(db, USER, id).ok().flatten().and_then(|b| decode(&b, d)).and_then(|(px, w, h)| data::avatar_photo(&px, w, h, d));
            let list = self.cache.entry(id.to_string()).or_default();
            // An older revision is gone for good.
            list.retain(|e| e.0 == rev);
            list.push((rev, d, p));
            self.count += 1;
        }
        self.cache.get(id)?.iter().find(|e| e.0 == rev && e.1 == d).and_then(|e| e.2.as_ref())
    }

    /// Forgets every photo (the theme changed nothing here, but the data may).
    pub fn clear(&mut self) {
        self.cache.clear();
        self.count = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpegs_decode_at_a_smaller_scale() {
        let img = image::RgbImage::from_pixel(512, 512, image::Rgb([200, 100, 50]));
        let mut buf = Cursor::new(Vec::new());
        DynamicImage::ImageRgb8(img).write_to(&mut buf, image::ImageOutputFormat::Jpeg(85)).unwrap();
        let (px, w, h) = decode(buf.get_ref(), 36).unwrap();
        // 1/8 of 512 is 64, the smallest scale not under 36.
        assert_eq!((w, h), (64, 64));
        assert_eq!(px.len(), 64 * 64 * 4);
        assert!(decode(b"not an image", 36).is_none());
        let whole = picture(buf.get_ref()).unwrap();
        assert_eq!((whole.width(), whole.height()), (512, 512));
    }
}
