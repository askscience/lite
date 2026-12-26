//! A picture that zooms and pans (the Photos viewer's stage and the photo
//! editor's canvas in LiteAura): fitted to its view at first, zoomed around
//! the pointer by the wheel or `+` and `-`, a double click toggling fit and
//! actual size, dragged when zoomed, never pushed past its edges.
//!
//! The app keeps an [`ImageView`] with the picture's full size (its pixels in
//! the original file), tells it the view rectangle, and paints whatever
//! decode it holds of the picture with [`ImageView::paint`]: a pixmap of any
//! size standing for the whole picture (a thumbnail while the real decode
//! runs, a screen-sized decode at fit, a finer one when zoomed in). Only the
//! damaged part of the view is sampled, straight into the canvas: nearest
//! pixel while something moves ([`Quality::Fast`]), bilinear at rest; a
//! pixmap already at the drawn size is copied as it is.
//!
//! ```ignore
//! iv.set_source(4000, 3000);
//! iv.layout((0.0, 48.0, w, h - 48.0));
//! iv.zoom_at(iv.zoom() * 1.25, px, py);        // the wheel
//! iv.pan(dx, dy);                               // a drag
//! iv.paint(cv, decoded.as_ref(), Quality::Best);
//! let want = iv.wanted_scale();                 // how fine a decode is worth having
//! ```

use resvg::tiny_skia::PixmapRef;

use crate::canvas::{blend_device, Canvas};
use crate::geom::R;

/// The most a picture is enlarged, against its actual size.
pub const MAX_ACTUAL: f32 = 8.0;
/// A wheel notch or a `+`/`-` key.
pub const STEP: f32 = 1.25;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    /// Nearest pixel: for frames while zooming or dragging.
    Fast,
    /// Bilinear.
    Best,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ImageView {
    view: R,
    /// The picture's own size.
    src: (u32, u32),
    /// 1.0 = fitted.
    zoom: f32,
    /// The picture's centre against the view's centre, in screen pixels.
    off: (f32, f32),
    /// Fit enlarges a picture smaller than the view (an editor does; a
    /// viewer shows small pictures at their size).
    pub upscale: bool,
}

impl Default for ImageView {
    fn default() -> ImageView {
        ImageView { view: (0.0, 0.0, 0.0, 0.0), src: (1, 1), zoom: 1.0, off: (0.0, 0.0), upscale: false }
    }
}

impl ImageView {
    /// A new picture: fitted again.
    pub fn set_source(&mut self, w: u32, h: u32) {
        let src = (w.max(1), h.max(1));
        if src != self.src {
            self.src = src;
            self.reset();
        }
    }

    pub fn source(&self) -> (u32, u32) {
        self.src
    }

    /// The view rectangle (the zoom and pan are kept, then clamped).
    pub fn layout(&mut self, view: R) {
        self.view = view;
        self.clamp();
    }

    pub fn view(&self) -> R {
        self.view
    }

    /// Back to fit.
    pub fn reset(&mut self) {
        self.zoom = 1.0;
        self.off = (0.0, 0.0);
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    pub fn is_fit(&self) -> bool {
        (self.zoom - 1.0).abs() < 1e-4
    }

    /// Screen pixels per picture pixel at fit.
    pub fn fit_scale(&self) -> f32 {
        let (vw, vh) = (self.view.2.max(1.0), self.view.3.max(1.0));
        let s = (vw / self.src.0 as f32).min(vh / self.src.1 as f32);
        if self.upscale {
            s
        } else {
            s.min(1.0)
        }
    }

    /// Screen pixels per picture pixel now.
    pub fn scale(&self) -> f32 {
        self.fit_scale() * self.zoom
    }

    /// The zoom showing the picture at its actual size.
    pub fn actual_zoom(&self) -> f32 {
        1.0 / self.fit_scale().max(1e-6)
    }

    fn max_zoom(&self) -> f32 {
        (self.actual_zoom() * MAX_ACTUAL).max(1.0)
    }

    /// Where the picture lands on screen (may reach past the view).
    pub fn dest(&self) -> R {
        let (x, y, w, h) = self.exact();
        (x.round(), y.round(), w.round().max(1.0), h.round().max(1.0))
    }

    fn exact(&self) -> R {
        let s = self.scale();
        let (w, h) = (self.src.0 as f32 * s, self.src.1 as f32 * s);
        let cx = self.view.0 + self.view.2 / 2.0 + self.off.0;
        let cy = self.view.1 + self.view.3 / 2.0 + self.off.1;
        (cx - w / 2.0, cy - h / 2.0, w, h)
    }

    /// The picture point (in its own pixels) under the screen point.
    pub fn to_source(&self, x: f32, y: f32) -> (f32, f32) {
        let d = self.exact();
        let s = self.scale().max(1e-6);
        ((x - d.0) / s, (y - d.1) / s)
    }

    /// The screen point of a picture point.
    pub fn to_screen(&self, sx: f32, sy: f32) -> (f32, f32) {
        let d = self.exact();
        let s = self.scale();
        (d.0 + sx * s, d.1 + sy * s)
    }

    /// Zooms to `z` (1 = fit) keeping the picture point under `(px, py)` in
    /// place; true when it changed.
    pub fn zoom_at(&mut self, z: f32, px: f32, py: f32) -> bool {
        let z = z.clamp(1.0, self.max_zoom());
        if (z - self.zoom).abs() < 1e-5 {
            return false;
        }
        let (sx, sy) = self.to_source(px, py);
        self.zoom = z;
        let (nx, ny) = self.to_screen(sx, sy);
        self.off.0 += px - nx;
        self.off.1 += py - ny;
        self.clamp();
        true
    }

    /// The wheel around the pointer (negative `dy`: in), a touchpad and a finger as far as
    /// they move. Exactly 1 or -1 is a whole [`STEP`]: a key.
    pub fn wheel(&mut self, dy: f32, px: f32, py: f32) -> bool {
        let n = if dy.abs() == 1.0 { dy } else { crate::wheel::turns(dy) };
        self.zoom_at(self.zoom * STEP.powf(-n), px, py)
    }

    /// Fit, or actual size around the point (a double click, `0`).
    pub fn toggle(&mut self, px: f32, py: f32) -> bool {
        if self.is_fit() {
            let z = self.actual_zoom().max(2.0f32.min(self.max_zoom()));
            self.zoom_at(z, px, py)
        } else {
            self.reset();
            true
        }
    }

    /// Moves the picture by a drag; true when it moved.
    pub fn pan(&mut self, dx: f32, dy: f32) -> bool {
        let before = self.off;
        self.off.0 += dx;
        self.off.1 += dy;
        self.clamp();
        before != self.off
    }

    /// Whether a drag would move it (it is larger than the view).
    pub fn can_pan(&self) -> bool {
        let d = self.dest();
        d.2 > self.view.2 + 0.5 || d.3 > self.view.3 + 0.5
    }

    /// Keeps the picture over the view: centred on an axis where it is
    /// smaller, its edges never inside the view where it is larger.
    fn clamp(&mut self) {
        let s = self.scale();
        let (w, h) = (self.src.0 as f32 * s, self.src.1 as f32 * s);
        let lim = |size: f32, view: f32| ((size - view) / 2.0).max(0.0);
        let (lx, ly) = (lim(w, self.view.2), lim(h, self.view.3));
        self.off.0 = self.off.0.clamp(-lx, lx);
        self.off.1 = self.off.1.clamp(-ly, ly);
    }

    /// The scale (pixels of decode per picture pixel) worth decoding for
    /// the current zoom: 1 at actual size and beyond.
    pub fn wanted_scale(&self) -> f32 {
        self.scale().min(1.0)
    }

    /// Paints `pm` (the whole picture, at any resolution) where the picture
    /// is, inside the view and the canvas's damage only.
    pub fn paint(&self, cv: &mut Canvas, pm: PixmapRef, q: Quality) {
        let d = self.dest();
        paint_scaled(cv, pm, d, self.view, q);
    }
}

/// Paints all of `pm` stretched over `dest`, clipped to `clip` and the
/// canvas. A pixmap already `dest`'s size is copied.
pub fn paint_scaled(cv: &mut Canvas, pm: PixmapRef, dest: R, clip: R, q: Quality) {
    let (pw, ph) = (pm.width() as usize, pm.height() as usize);
    if pw == 0 || ph == 0 || dest.2 < 1.0 || dest.3 < 1.0 {
        return;
    }
    // In device pixels: a picture bigger than its logical box stays sharp on HiDPI.
    let k = cv.scale();
    let (dest, clip) = if k == 1.0 { (dest, clip) } else { ((dest.0 * k, dest.1 * k, dest.2 * k, dest.3 * k), (clip.0 * k, clip.1 * k, clip.2 * k, clip.3 * k)) };
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let (dx, dy, dw, dh) = (dest.0.round() as i32, dest.1.round() as i32, dest.2.round() as i32, dest.3.round() as i32);
    // The part to fill: dest, the clip and the canvas.
    let x0 = dx.max(clip.0.floor() as i32).max(ox);
    let y0 = dy.max(clip.1.floor() as i32).max(oy);
    let x1 = (dx + dw).min((clip.0 + clip.2).ceil() as i32).min(ox + rw);
    let y1 = (dy + dh).min((clip.1 + clip.3).ceil() as i32).min(oy + rh);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    if dw as usize == pw && dh as usize == ph {
        blend_device(cv, pm, (x0 - dx) as u32, (y0 - dy) as u32, (x1 - x0) as u32, (y1 - y0) as u32, x0, y0);
        return;
    }
    let src = pm.data();
    let stride = rw as usize * 4;
    let n = (x1 - x0) as usize;
    let data = cv.data_mut();
    // 16.16 fixed point: source position of each destination pixel's centre.
    let fx = ((pw as u64) << 16) / dw.max(1) as u64;
    let fy = ((ph as u64) << 16) / dh.max(1) as u64;
    match q {
        Quality::Fast => {
            let cols: Vec<usize> = (x0..x1).map(|x| ((((x - dx) as u64 * 2 + 1) * fx / 2) >> 16).min(pw as u64 - 1) as usize).collect();
            for y in y0..y1 {
                let sy = ((((y - dy) as u64 * 2 + 1) * fy / 2) >> 16).min(ph as u64 - 1) as usize;
                let row = &src[sy * pw * 4..(sy + 1) * pw * 4];
                let di = (y - oy) as usize * stride + (x0 - ox) as usize * 4;
                let out = &mut data[di..di + n * 4];
                for (k, &c) in cols.iter().enumerate() {
                    put(&mut out[k * 4..k * 4 + 4], [row[c * 4], row[c * 4 + 1], row[c * 4 + 2], row[c * 4 + 3]]);
                }
            }
        }
        Quality::Best => {
            // Per column: the left source pixel and the weight of the right one (0..256).
            let cols: Vec<(usize, u32)> = (x0..x1)
                .map(|x| {
                    let p = (((x - dx) as i64 * 2 + 1) * fx as i64 / 2 - 0x8000).max(0);
                    let i = ((p >> 16) as usize).min(pw - 1);
                    (i, ((p & 0xffff) >> 8) as u32)
                })
                .collect();
            for y in y0..y1 {
                let p = (((y - dy) as i64 * 2 + 1) * fy as i64 / 2 - 0x8000).max(0);
                let j = ((p >> 16) as usize).min(ph - 1);
                let wy = ((p & 0xffff) >> 8) as u32;
                let j2 = (j + 1).min(ph - 1);
                let r0 = &src[j * pw * 4..(j + 1) * pw * 4];
                let r1 = &src[j2 * pw * 4..(j2 + 1) * pw * 4];
                let di = (y - oy) as usize * stride + (x0 - ox) as usize * 4;
                let out = &mut data[di..di + n * 4];
                for (k, &(i, wx)) in cols.iter().enumerate() {
                    let i2 = (i + 1).min(pw - 1);
                    let mut px = [0u8; 4];
                    for c in 0..4 {
                        let a = r0[i * 4 + c] as u32 * (256 - wx) + r0[i2 * 4 + c] as u32 * wx;
                        let b = r1[i * 4 + c] as u32 * (256 - wx) + r1[i2 * 4 + c] as u32 * wx;
                        px[c] = ((a * (256 - wy) + b * wy + 32768) >> 16) as u8;
                    }
                    put(&mut out[k * 4..k * 4 + 4], px);
                }
            }
        }
    }
}

/// A premultiplied pixel over the canvas.
#[inline]
fn put(d: &mut [u8], s: [u8; 4]) {
    let a = s[3];
    if a == 255 {
        d.copy_from_slice(&s);
    } else if a != 0 {
        let inv = 255 - a as u16;
        for c in 0..4 {
            let t = d[c] as u16 * inv + 128;
            d[c] = s[c].wrapping_add(((t + (t >> 8)) >> 8) as u8);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::tiny_skia::Pixmap;

    fn view() -> ImageView {
        let mut iv = ImageView::default();
        iv.set_source(4000, 3000);
        iv.layout((0.0, 0.0, 800.0, 600.0));
        iv
    }

    #[test]
    fn fits_then_zooms_around_the_pointer() {
        let mut iv = view();
        assert_eq!(iv.dest(), (0.0, 0.0, 800.0, 600.0));
        assert!((iv.actual_zoom() - 5.0).abs() < 1e-4);
        let before = iv.to_source(200.0, 150.0);
        assert!(iv.wheel(-1.0, 200.0, 150.0));
        let after = iv.to_source(200.0, 150.0);
        assert!((before.0 - after.0).abs() < 1.0 && (before.1 - after.1).abs() < 1.0, "the point under the pointer stays");
        assert!(iv.can_pan());
        // Never past the edges: the left edge stays at or left of the view.
        iv.pan(10_000.0, 0.0);
        assert_eq!(iv.dest().0, 0.0);
        assert!(!iv.wheel(1.0, 0.0, 0.0) || iv.zoom() >= 1.0);
        while iv.wheel(1.0, 400.0, 300.0) {}
        assert!(iv.is_fit());
        assert!(!iv.can_pan());
        assert!(iv.toggle(400.0, 300.0));
        assert!((iv.scale() - 1.0).abs() < 1e-4, "a double click shows the actual size");
        assert_eq!(iv.wanted_scale(), 1.0);
        assert!(iv.toggle(0.0, 0.0) && iv.is_fit());
        // A small picture is not enlarged by fit unless asked.
        let mut small = ImageView::default();
        small.set_source(100, 50);
        small.layout((0.0, 0.0, 800.0, 600.0));
        assert_eq!(small.dest(), (350.0, 275.0, 100.0, 50.0));
        small.upscale = true;
        assert_eq!(small.dest().2, 800.0);
    }

    #[test]
    fn paints_only_the_damage_with_both_samplers() {
        let mut src = Pixmap::new(2, 1).unwrap();
        src.data_mut().copy_from_slice(&[255, 0, 0, 255, 0, 0, 255, 255]);
        for q in [Quality::Fast, Quality::Best] {
            let mut buf = Pixmap::new(10, 4).unwrap();
            {
                let mut cv = Canvas::new(buf.as_mut(), 0, 0, 10, 4);
                paint_scaled(&mut cv, src.as_ref(), (0.0, 0.0, 10.0, 2.0), (0.0, 0.0, 10.0, 4.0), q);
            }
            let px = |x: usize, y: usize| &buf.data()[(y * 10 + x) * 4..(y * 10 + x) * 4 + 4];
            assert_eq!(px(0, 0), &[255, 0, 0, 255]);
            assert_eq!(px(9, 1), &[0, 0, 255, 255]);
            assert_eq!(px(5, 2), &[0, 0, 0, 0], "nothing under dest");
        }
    }
}
