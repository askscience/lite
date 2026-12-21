//! A QR code drawn from its modules, for links another device should open
//! (LiteAura: the `remote-qr` images of Settings › Remote). The app brings the
//! matrix (any QR encoder: `width`×`width` modules, row-major, `true` dark);
//! this module makes it a crisp picture once, whole pixels per module, dark on
//! white with the four-module quiet zone, and lays it on the canvas.
//!
//! ```ignore
//! let pm = qr::pixmap(m.width, &m.dark, 132);        // once per URL
//! qr::paint(cv, pm.as_ref(), x, y);                   // in paint, a copy
//! ```

use resvg::tiny_skia::{Pixmap, PixmapRef};

use crate::canvas::{blend_pixmap_px, Canvas};

/// Modules of white around the code, as the standard asks.
pub const QUIET: usize = 4;

/// The pixel side of a code of `width` modules drawn at most `max` px wide:
/// a whole number of pixels per module (at least one).
pub fn side(width: usize, max: u32) -> u32 {
    let n = (width + 2 * QUIET) as u32;
    (max / n).max(1) * n
}

/// The code as an opaque picture of [`side`]`(width, max)` pixels. `None` for
/// an empty or malformed matrix.
pub fn pixmap(width: usize, dark: &[bool], max: u32) -> Option<Pixmap> {
    if width == 0 || dark.len() != width * width {
        return None;
    }
    let s = side(width, max);
    let px = (s as usize) / (width + 2 * QUIET);
    let mut pm = Pixmap::new(s, s)?;
    let stride = s as usize * 4;
    let data = pm.data_mut();
    data.fill(255);
    for y in 0..width {
        for x in 0..width {
            if !dark[y * width + x] {
                continue;
            }
            let (x0, y0) = ((x + QUIET) * px, (y + QUIET) * px);
            for row in y0..y0 + px {
                let i = row * stride + x0 * 4;
                for p in data[i..i + px * 4].as_chunks_mut::<4>().0 {
                    p.copy_from_slice(&[0, 0, 0, 255]);
                }
            }
        }
    }
    Some(pm)
}

/// Lays a picture made by [`pixmap`] with its top left corner at (x, y).
pub fn paint(cv: &mut Canvas, pm: PixmapRef, x: f32, y: f32) {
    let (w, h) = (pm.width(), pm.height());
    if !cv.visible(x, y, w as f32, h as f32) {
        return;
    }
    blend_pixmap_px(cv, pm, 0, 0, w, h, x.round() as i32, y.round() as i32);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_pixels_per_module_and_a_quiet_zone() {
        // A 21-module code (version 1) in at most 132 px: 29 modules, 4 px each.
        assert_eq!(side(21, 132), 116);
        assert_eq!(side(21, 10), 29, "never under one pixel per module");
        let mut dark = vec![false; 21 * 21];
        dark[0] = true;
        let pm = pixmap(21, &dark, 132).unwrap();
        assert_eq!(pm.width(), 116);
        let at = |x: u32, y: u32| pm.pixel(x, y).unwrap().red();
        assert_eq!(at(0, 0), 255, "quiet zone");
        assert_eq!(at(16, 16), 0, "first module");
        assert_eq!(at(19, 19), 0);
        assert_eq!(at(20, 20), 255, "second module is light");
        assert!(pixmap(3, &[true; 4], 50).is_none());
    }
}
