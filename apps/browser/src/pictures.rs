//! The pictures of the start page: the desktop's behind the time, and those of the news,
//! fetched, read and cut away from the window's thread.

use std::rc::Rc;

use lite_browser_core::news::NewsCard;
use lite_ui::backdrop::{self, Backdrop, Fade, Look, Spec};
use lite_ui::color;
use lite_ui::tiny_skia::Pixmap;

use crate::state::Browser;

/// The most pixels a picture of the net may have.
const MAX_PIXELS: u64 = 40_000_000;

/// The desktop's picture, as large as a start page needs it.
pub fn wallpaper(which: usize) -> Option<Pixmap> {
    let mut pm = Pixmap::new(1280, 800)?;
    lite_core::wallpaper::paint(&mut pm, which, false);
    Some(pm)
}

/// The picture of the news card `i`, `size` large: once it is there. A story without one
/// gets a quiet ground in a color of its source.
pub fn news(b: &mut Browser, i: usize, card: &NewsCard, (w, h): (f32, f32), scale: f32) -> Option<Rc<Backdrop>> {
    let grey = lite_ui::tint::grey();
    let look = Look { dark: true, veil: 1.0, grey: None };
    let spec = Spec { w, h, scale, radius: lite_ui::media::Shape::Photo.radius(w), fade: Fade::None, look };
    let url = card.image.clone().unwrap_or_default();
    // The colors tell a story without a picture from the next one, but not in greys.
    let id = format!("{url} {} {grey}", card.source);
    let ground = if grey { color::oklch(0.42, 0.0, 0.0) } else { color::of_name(&card.source, 0.5) };
    let (rt, kept) = (b.worker.rt.handle().clone(), b.news_bytes.clone());
    b.news_backs.get(i as u64, &id, &spec, || {
        Box::new(move |w, h| {
            let bytes = (!url.is_empty()).then(|| {
                // Another size of the window does not fetch it again.
                let had = kept.lock().ok().and_then(|k| k.get(&url).cloned());
                had.or_else(|| {
                    let got: std::sync::Arc<[u8]> = rt.block_on(lite_browser_core::preview::picture(&url))?.into();
                    if let Ok(mut k) = kept.lock() {
                        k.insert(url.clone(), got.clone());
                    }
                    Some(got)
                })
            });
            let read = bytes.flatten().and_then(|b| read(&b));
            match read {
                Some(pm) => backdrop::cover(&pm, w, h),
                None => backdrop::tinted(ground, w, h),
            }
        })
    })
}

/// A picture of any of the usual kinds; none when it is not one, or is far too large.
fn read(bytes: &[u8]) -> Option<Pixmap> {
    let open = || image::io::Reader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok();
    let (w, h) = open()?.into_dimensions().ok()?;
    if w == 0 || h == 0 || w as u64 * h as u64 > MAX_PIXELS {
        return None;
    }
    let img = open()?.decode().ok()?;
    let img = if w > 960 { img.thumbnail(960, 960) } else { img };
    let rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    let mut data = rgba.into_raw();
    for px in data.as_chunks_mut::<4>().0 {
        let a = px[3] as u16;
        if a < 255 {
            px[..3].iter_mut().for_each(|c| *c = ((*c as u16 * a + 127) / 255) as u8);
        }
    }
    Pixmap::from_vec(data, lite_ui::tiny_skia::IntSize::from_wh(w, h)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_read_and_anything_else_is_not() {
        let mut png = Vec::new();
        let img = image::RgbaImage::from_pixel(1200, 60, image::Rgba([200, 100, 0, 128]));
        img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageOutputFormat::Png).unwrap();
        let pm = read(&png).unwrap();
        assert_eq!((pm.width(), pm.height()), (960, 48));
        assert_eq!(pm.data()[0], 100);
        assert!(read(b"<html>").is_none());
    }
}
