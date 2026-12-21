//! The drawing target.
//!
//! A [`Canvas`] stands for a rectangle (the clip) of a surface of logical size
//! `width()`×`height()`. Painting code always uses surface coordinates; the canvas
//! moves them into its own pixels and skips calls that fall outside the clip, so the
//! same painting code serves a full frame and a small damaged area.

use resvg::tiny_skia::{
    Color, FillRule, Mask, Paint, Path, PathBuilder, Pixmap, PixmapMut, PixmapPaint, PixmapRef, Rect, Shader, Stroke,
    Transform,
};

use crate::geom::R;

pub struct Canvas<'a> {
    pm: PixmapMut<'a>,
    ox: f32,
    oy: f32,
    w: u32,
    h: u32,
}

pub fn paint(color: Color) -> Paint<'static> {
    let mut p = Paint::default();
    p.shader = Shader::SolidColor(color);
    p.anti_alias = true;
    // Opaque solid fills take tiny-skia's fast path.
    p.force_hq_pipeline = false;
    p
}

impl<'a> Canvas<'a> {
    /// A canvas whose pixels are the area at (`ox`, `oy`) of a `w`×`h` surface.
    pub fn new(pm: PixmapMut<'a>, ox: u32, oy: u32, w: u32, h: u32) -> Canvas<'a> {
        Canvas { pm, ox: ox as f32, oy: oy as f32, w, h }
    }

    /// Surface width (not the clip's).
    pub fn width(&self) -> u32 {
        self.w
    }

    pub fn height(&self) -> u32 {
        self.h
    }

    /// The area of the surface this canvas paints.
    pub fn clip(&self) -> R {
        (self.ox, self.oy, self.pm.width() as f32, self.pm.height() as f32)
    }

    /// Whether anything inside `(x, y, w, h)` can show on this canvas.
    #[inline]
    pub fn visible(&self, x: f32, y: f32, w: f32, h: f32) -> bool {
        x < self.ox + self.pm.width() as f32 && y < self.oy + self.pm.height() as f32 && x + w > self.ox && y + h > self.oy
    }

    #[inline]
    fn shift(&self, t: Transform) -> Transform {
        if self.ox == 0.0 && self.oy == 0.0 {
            t
        } else {
            t.post_translate(-self.ox, -self.oy)
        }
    }

    fn path_visible(&self, path: &Path, t: Transform, pad: f32) -> bool {
        let b = path.bounds();
        match b.transform(t) {
            Some(b) => self.visible(b.x() - pad, b.y() - pad, b.width() + 2.0 * pad, b.height() + 2.0 * pad),
            None => true,
        }
    }

    /// Fills the whole clip.
    pub fn fill(&mut self, c: Color) {
        self.pm.fill(c);
    }

    pub fn fill_rect(&mut self, r: Rect, paint: &Paint, t: Transform, mask: Option<&Mask>) {
        if t.is_identity() && !self.visible(r.x(), r.y(), r.width(), r.height()) {
            return;
        }
        let t = self.shift(t);
        self.pm.fill_rect(r, paint, t, mask);
    }

    pub fn fill_path(&mut self, path: &Path, paint: &Paint, rule: FillRule, t: Transform, mask: Option<&Mask>) {
        if !self.path_visible(path, t, 1.0) {
            return;
        }
        let t = self.shift(t);
        self.pm.fill_path(path, paint, rule, t, mask);
    }

    pub fn stroke_path(&mut self, path: &Path, paint: &Paint, stroke: &Stroke, t: Transform, mask: Option<&Mask>) {
        if !self.path_visible(path, t, stroke.width + 1.0) {
            return;
        }
        let t = self.shift(t);
        self.pm.stroke_path(path, paint, stroke, t, mask);
    }

    pub fn draw_pixmap(&mut self, x: i32, y: i32, src: PixmapRef, paint: &PixmapPaint, t: Transform, mask: Option<&Mask>) {
        let (sw, sh) = (src.width() as f32, src.height() as f32);
        if let Some(b) = Rect::from_xywh(x as f32, y as f32, sw, sh).and_then(|r| r.transform(t)) {
            if !self.visible(b.x(), b.y(), b.width(), b.height()) {
                return;
            }
        }
        // Whole-pixel copy at full opacity: integer blend, no pipeline.
        if t.is_identity() && mask.is_none() && paint.opacity >= 1.0 && paint.blend_mode == resvg::tiny_skia::BlendMode::SourceOver {
            return blend_pixmap_px(self, src, 0, 0, src.width(), src.height(), x, y);
        }
        // Whole-pixel moves without scaling: blit with integer offsets.
        if t.is_identity() {
            self.pm.draw_pixmap(x - self.ox as i32, y - self.oy as i32, src, paint, Transform::identity(), mask);
        } else {
            let t = self.shift(t);
            self.pm.draw_pixmap(x, y, src, paint, t, mask);
        }
    }

    /// Raw premultiplied RGBA pixels of the clip, `raw_width()` pixels per row.
    pub fn data_mut(&mut self) -> &mut [u8] {
        self.pm.data_mut()
    }

    pub fn raw_width(&self) -> u32 {
        self.pm.width()
    }

    pub fn raw_height(&self) -> u32 {
        self.pm.height()
    }

    /// Clip origin in surface pixels.
    pub fn origin(&self) -> (i32, i32) {
        (self.ox as i32, self.oy as i32)
    }

    /// The pixmap, for code that draws on its own (resvg); apply [`Canvas::offset`].
    pub fn pixmap_mut(&mut self) -> &mut PixmapMut<'a> {
        &mut self.pm
    }

    /// The transform that brings surface coordinates into the pixmap.
    pub fn offset(&self) -> Transform {
        self.shift(Transform::identity())
    }

    /// Runs `draw` with everything it paints moved `dx` pixels right and `dy`
    /// down (whole pixels): a pane laid out at rest is painted where a slide has
    /// it, with no new layout. What lands outside the surface is cut off.
    pub fn shifted(&mut self, dx: f32, dy: f32, draw: impl FnOnce(&mut Canvas)) {
        let (dx, dy) = (dx.round(), dy.round());
        self.ox -= dx;
        self.oy -= dy;
        draw(self);
        self.ox += dx;
        self.oy += dy;
    }
}

// ---------- shapes ----------

/// src-over of one premultiplied color on whole pixels, two channels per multiply
/// (SWAR): several times faster than the general pipeline for translucent fills.
fn blend_px(cv: &mut Canvas, x: i32, y: i32, w: i32, h: i32, c: Color) {
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    let x0 = (x - ox).max(0);
    let y0 = (y - oy).max(0);
    let x1 = (x + w - ox).min(rw);
    let y1 = (y + h - oy).min(rh);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let p = c.premultiply().to_color_u8();
    let src = [p.red(), p.green(), p.blue(), p.alpha()];
    let inv = 255 - p.alpha() as u16;
    let stride = rw as usize * 4;
    let data = cv.data_mut();
    // 16 bytes (4 pixels) per step, in 16-bit lanes: the compiler turns this into
    // SSE2 multiplies (pmullw), which every x86-64 CPU has.
    let mut src16 = [0u8; 16];
    for (i, b) in src16.iter_mut().enumerate() {
        *b = src[i & 3];
    }
    for row in y0..y1 {
        let line = &mut data[row as usize * stride + x0 as usize * 4..row as usize * stride + x1 as usize * 4];
        if inv == 0 {
            for px in line.chunks_exact_mut(4) {
                px.copy_from_slice(&src);
            }
            continue;
        }
        let mut chunks = line.chunks_exact_mut(16);
        for c in &mut chunks {
            let c: &mut [u8; 16] = c.try_into().unwrap();
            for j in 0..16 {
                let t = c[j] as u16 * inv + 128;
                c[j] = src16[j].wrapping_add(((t + (t >> 8)) >> 8) as u8);
            }
        }
        for (j, b) in chunks.into_remainder().iter_mut().enumerate() {
            let t = *b as u16 * inv + 128;
            *b = src[j & 3].wrapping_add(((t + (t >> 8)) >> 8) as u8);
        }
    }
}

/// src-over of an area of a premultiplied pixmap on whole pixels.
pub fn blend_pixmap_px(cv: &mut Canvas, src: PixmapRef, sx: u32, sy: u32, w: u32, h: u32, x: i32, y: i32) {
    let (ox, oy) = cv.origin();
    let (rw, rh) = (cv.raw_width() as i32, cv.raw_height() as i32);
    // The part of the source that lands on the canvas, worked out once.
    let (i0, i1) = ((ox - x).max(0), (rw + ox - x).min(w as i32));
    let (j0, j1) = ((oy - y).max(0), (rh + oy - y).min(h as i32));
    if i0 >= i1 || j0 >= j1 {
        return;
    }
    let sw = src.width() as usize;
    let sdata = src.data();
    let stride = rw as usize * 4;
    let data = cv.data_mut();
    let n = (i1 - i0) as usize * 4;
    for j in j0..j1 {
        let si = ((sy as usize + j as usize) * sw + sx as usize + i0 as usize) * 4;
        let di = (y + j - oy) as usize * stride + (x + i0 - ox) as usize * 4;
        blend_row(&mut data[di..di + n], &sdata[si..si + n]);
    }
}

/// Lays a row of premultiplied pixels over another: runs of opaque pixels are
/// copied whole (a window's inside is mostly opaque), clear ones skipped.
#[inline]
fn blend_row(d: &mut [u8], s: &[u8]) {
    let len = s.len();
    let mut k = 0;
    while k < len {
        let a = s[k + 3];
        if a == 255 {
            let mut e = k + 4;
            while e < len && s[e + 3] == 255 {
                e += 4;
            }
            d[k..e].copy_from_slice(&s[k..e]);
            k = e;
            continue;
        }
        if a != 0 {
            let inv = 255 - a as u16;
            for c in 0..4 {
                let t = d[k + c] as u16 * inv + 128;
                d[k + c] = s[k + c].wrapping_add(((t + (t >> 8)) >> 8) as u8);
            }
        }
        k += 4;
    }
}

pub fn fill_rect(cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32, color: Color) {
    if !cv.visible(x, y, w, h) {
        return;
    }
    // Whole pixels: no anti-aliasing to do, blend directly.
    if x.fract() == 0.0 && y.fract() == 0.0 && w.fract() == 0.0 && h.fract() == 0.0 {
        return blend_px(cv, x as i32, y as i32, w as i32, h as i32, color);
    }
    if let Some(r) = Rect::from_xywh(x, y, w, h) {
        let mut p = paint(color);
        // Rectangles on whole pixels need no anti-aliasing.
        p.anti_alias = !(x.fract() == 0.0 && y.fract() == 0.0 && w.fract() == 0.0 && h.fract() == 0.0);
        cv.fill_rect(r, &p, Transform::identity(), None);
    }
}

pub fn rrect_path(x: f32, y: f32, w: f32, h: f32, r: f32) -> Option<Path> {
    let r = r.min(w / 2.0).min(h / 2.0).max(0.0);
    // Cubic corners (kappa) look rounder than quadratics at the same cost.
    let k = r * 0.447_715;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - k, y, x + w, y + k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - k, x + w - k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + k, y + h, x, y + h - k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + k, x + k, y, x + r, y);
    pb.close();
    pb.finish()
}

pub fn fill_rrect(cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32, r: f32, color: Color) {
    if w <= 0.0 || h <= 0.0 || !cv.visible(x - 1.0, y - 1.0, w + 2.0, h + 2.0) {
        return;
    }
    if r < 0.5 {
        return fill_rect(cv, x, y, w, h, color);
    }
    let r = r.min(w / 2.0).min(h / 2.0);
    let whole = |v: f32| v.fract() == 0.0;
    if color.alpha() < 1.0 && whole(x) && whole(y) && whole(w) && whole(h) && whole(r) && w > 2.0 * r && h > 2.0 * r {
        // Translucent on whole pixels: the straight parts are plain rectangles (fast
        // blend), only the four corners go through the rasterizer. Their straight
        // sides fall on pixel edges, so there is no seam.
        fill_rect(cv, x, y + r, w, h - 2.0 * r, color);
        fill_rect(cv, x + r, y, w - 2.0 * r, r, color);
        fill_rect(cv, x + r, y + h - r, w - 2.0 * r, r, color);
        let k = r * 0.447_715;
        for (cx, cy, sx, sy) in [(x + r, y + r, -1.0, -1.0), (x + w - r, y + r, 1.0, -1.0), (x + r, y + h - r, -1.0, 1.0), (x + w - r, y + h - r, 1.0, 1.0)] {
            if !cv.visible(cx.min(cx + sx * r), cy.min(cy + sy * r), r, r) {
                continue;
            }
            let mut pb = PathBuilder::new();
            pb.move_to(cx, cy);
            pb.line_to(cx + sx * r, cy);
            pb.cubic_to(cx + sx * r, cy + sy * (r - k), cx + sx * (r - k), cy + sy * r, cx, cy + sy * r);
            pb.close();
            if let Some(path) = pb.finish() {
                cv.fill_path(&path, &paint(color), FillRule::Winding, Transform::identity(), None);
            }
        }
        return;
    }
    if let Some(path) = rrect_path(x, y, w, h, r) {
        cv.fill_path(&path, &paint(color), FillRule::Winding, Transform::identity(), None);
    }
}

pub fn fill_circle(cv: &mut Canvas, cx: f32, cy: f32, r: f32, color: Color) {
    if !cv.visible(cx - r - 1.0, cy - r - 1.0, 2.0 * r + 2.0, 2.0 * r + 2.0) {
        return;
    }
    if let Some(path) = PathBuilder::from_circle(cx, cy, r) {
        cv.fill_path(&path, &paint(color), FillRule::Winding, Transform::identity(), None);
    }
}

/// The area between two rounded rectangles (`inner` inside `outer`): only the band
/// is rasterized, not the hidden middle.
pub fn fill_ring(cv: &mut Canvas, outer: (f32, f32, f32, f32, f32), inner: (f32, f32, f32, f32, f32), color: Color) {
    let (x, y, w, h, _) = outer;
    if !cv.visible(x - 1.0, y - 1.0, w + 2.0, h + 2.0) {
        return;
    }
    let mut pb = PathBuilder::new();
    for (x, y, w, h, r) in [outer, inner] {
        if let Some(p) = rrect_path(x, y, w, h, r) {
            pb.push_path(&p);
        }
    }
    if let Some(path) = pb.finish() {
        cv.fill_path(&path, &paint(color), FillRule::EvenOdd, Transform::identity(), None);
    }
}

/// A soft drop shadow around a rounded rectangle that will be painted opaque on
/// top: `layers` growing rings of `alpha`, drawn only where they show.
pub fn shadow(cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32, r: f32, layers: u32, alpha: f32, dy: f32) {
    let spread = layers as f32 * 2.0;
    if !cv.visible(x - spread, y - spread + dy, w + 2.0 * spread, h + 2.0 * spread) {
        return;
    }
    let c = crate::color::rgba(0, 0, 0, alpha);
    for i in 1..=layers {
        let d = i as f32 * 2.0;
        fill_ring(cv, (x - d, y - d + dy, w + 2.0 * d, h + 2.0 * d, r + d), (x, y, w, h, r), c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::tiny_skia::Pixmap;

    /// The row blend gives the very bytes of the plain per-pixel loop, clipped
    /// at every side of the canvas.
    #[test]
    fn blend_pixmap_matches_reference() {
        #[allow(clippy::too_many_arguments)]
        fn reference(dst: &mut [u8], dw: i32, dh: i32, ox: i32, oy: i32, src: &[u8], sw: usize, (sx, sy, w, h, x, y): (u32, u32, u32, u32, i32, i32)) {
            for j in 0..h as i32 {
                let ty = y + j - oy;
                if ty < 0 || ty >= dh {
                    continue;
                }
                for i in 0..w as i32 {
                    let tx = x + i - ox;
                    if tx < 0 || tx >= dw {
                        continue;
                    }
                    let si = ((sy as usize + j as usize) * sw + sx as usize + i as usize) * 4;
                    let s = &src[si..si + 4];
                    let a = s[3] as u16;
                    if a == 0 {
                        continue;
                    }
                    let di = (ty * dw + tx) as usize * 4;
                    let d = &mut dst[di..di + 4];
                    if a == 255 {
                        d.copy_from_slice(s);
                        continue;
                    }
                    let inv = 255 - a;
                    for k in 0..4 {
                        let t = d[k] as u16 * inv + 128;
                        d[k] = s[k].wrapping_add(((t + (t >> 8)) >> 8) as u8);
                    }
                }
            }
        }
        // A source with opaque, clear and translucent runs (premultiplied).
        let (sw, sh) = (23u32, 17u32);
        let mut src = Pixmap::new(sw, sh).unwrap();
        let mut seed = 7u32;
        let data = src.data_mut();
        for k in (0..data.len()).step_by(4) {
            let px = &mut data[k..k + 4];
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let a = match (seed >> 16) % 4 {
                0 | 1 => 255,
                2 => 0,
                _ => ((seed >> 8) & 0xff) as u8,
            };
            for c in &mut px[..3] {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                *c = (((seed >> 16) & 0xff) as u16 * a as u16 / 255) as u8;
            }
            px[3] = a;
        }
        for (ox, oy, x, y, sx, sy, w, h) in [(0, 0, 0, 0, 0, 0, 23, 17), (5, 3, 0, 0, 2, 1, 20, 15), (0, 0, -4, -6, 0, 0, 23, 17), (10, 8, 12, 9, 3, 2, 18, 12), (0, 0, 40, 40, 0, 0, 5, 5)] {
            let (dw, dh) = (19, 13);
            let mut base = Pixmap::new(dw, dh).unwrap();
            base.fill(Color::from_rgba8(30, 60, 90, 255));
            let mut want = base.data().to_vec();
            reference(&mut want, dw as i32, dh as i32, ox, oy, src.data(), sw as usize, (sx, sy, w, h, x, y));
            let mut got = base.clone();
            blend_pixmap_px(&mut Canvas::new(got.as_mut(), ox as u32, oy as u32, 64, 64), src.as_ref(), sx, sy, w, h, x, y);
            assert_eq!(got.data(), &want[..], "case {ox},{oy} at {x},{y}");
        }
    }

    /// The integer blend matches tiny-skia within one step per channel.
    #[test]
    fn blend_matches_pipeline() {
        for (base, c) in [
            ((20, 23, 32, 255), crate::color::rgba(0, 0, 0, 0.18)),
            ((200, 100, 50, 255), crate::color::rgba(255, 255, 255, 0.10)),
            ((0, 0, 0, 0), crate::color::rgba(9, 11, 17, 0.86)),
            ((10, 200, 30, 128), crate::color::rgba(111, 168, 255, 1.0)),
        ] {
            let mut a = Pixmap::new(4, 4).unwrap();
            let mut b = Pixmap::new(4, 4).unwrap();
            let bc = Color::from_rgba8(base.0, base.1, base.2, base.3);
            a.fill(bc);
            b.fill(bc);
            fill_rect(&mut Canvas::new(a.as_mut(), 0, 0, 4, 4), 0.0, 0.0, 4.0, 4.0, c);
            b.fill_rect(Rect::from_xywh(0.0, 0.0, 4.0, 4.0).unwrap(), &paint(c), Transform::identity(), None);
            for (x, y) in a.data().iter().zip(b.data()) {
                assert!((*x as i32 - *y as i32).abs() <= 1, "{:?} vs {:?}", &a.data()[..4], &b.data()[..4]);
            }
        }
    }
}

/// Runs `draw` on a canvas that only shows inside `r` (surface pixels), then lays
/// the result on `cv`. For content that scrolls under a fixed frame: what `draw`
/// paints outside `r` is cut off. Only the part of `r` that `cv` shows is drawn.
///
/// When the damaged area does not touch `r`, `draw` does not run at all, so never
/// collect hit zones (or any other state) inside it: build them from the layout.
pub fn clipped(cv: &mut Canvas, r: R, draw: impl FnOnce(&mut Canvas)) {
    let c = cv.clip();
    let x0 = r.0.max(c.0).floor().max(0.0);
    let y0 = r.1.max(c.1).floor().max(0.0);
    let x1 = (r.0 + r.2).min(c.0 + c.2).ceil();
    let y1 = (r.1 + r.3).min(c.1 + c.3).ceil();
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let (w, h) = ((x1 - x0) as u32, (y1 - y0) as u32);
    let Some(mut layer) = Pixmap::new(w, h) else { return };
    {
        let mut sub = Canvas::new(layer.as_mut(), x0 as u32, y0 as u32, cv.width(), cv.height());
        draw(&mut sub);
    }
    blend_pixmap_px(cv, layer.as_ref(), 0, 0, w, h, x0 as i32, y0 as i32);
}

/// Rounds the corners of a `w`×`h` card on a part of it: `data` holds premultiplied
/// RGBA rows `stride` pixels wide for the card area at (`ox`, `oy`). Only pixels in
/// the four corner squares are touched, so a part away from the corners costs nothing.
pub fn round_corners_at(data: &mut [u8], stride: u32, ox: u32, oy: u32, w: u32, h: u32, r: f32) {
    let n = (r.ceil() as u32).min(w / 2).min(h / 2);
    if n == 0 {
        return;
    }
    let rows = (data.len() / 4) as u32 / stride.max(1);
    let (ax, ay, aw, ah) = (ox, oy, stride, rows);
    // Corner squares in card pixels, with the pixel that is the corner's own (0, 0).
    for (cx0, cy0, flip_x, flip_y) in [(0, 0, false, false), (w - n, 0, true, false), (0, h - n, false, true), (w - n, h - n, true, true)] {
        let x_lo = cx0.max(ax);
        let x_hi = (cx0 + n).min(ax + aw);
        let y_lo = cy0.max(ay);
        let y_hi = (cy0 + n).min(ay + ah);
        if x_lo >= x_hi || y_lo >= y_hi {
            continue;
        }
        for y in y_lo..y_hi {
            let j = if flip_y { h - 1 - y } else { y };
            let row = ((y - ay) * stride) as usize * 4;
            for x in x_lo..x_hi {
                let i = if flip_x { w - 1 - x } else { x };
                let (fx, fy) = (i as f32 + 0.5, j as f32 + 0.5);
                let d = ((fx - r).powi(2) + (fy - r).powi(2)).sqrt();
                let keep = (r + 0.5 - d).clamp(0.0, 1.0);
                if keep >= 1.0 || fx >= r || fy >= r {
                    continue;
                }
                let k = row + (x - ax) as usize * 4;
                if keep <= 0.0 {
                    data[k..k + 4].fill(0);
                } else {
                    let q = (keep * 256.0) as u32;
                    for c in &mut data[k..k + 4] {
                        *c = ((*c as u32 * q) >> 8) as u8;
                    }
                }
            }
        }
    }
}

/// Fades out the pixels of `p` outside a rounded rectangle of radius `r` that
/// fills it: rounds the corners of a picture.
pub fn round_corners(p: &mut Pixmap, r: f32) {
    let (pw, ph) = (p.width(), p.height());
    let n = (r.ceil() as u32).min(pw / 2).min(ph / 2);
    let pixels = p.pixels_mut();
    for j in 0..n {
        for i in 0..n {
            let (x, y) = (i as f32 + 0.5, j as f32 + 0.5);
            let d = ((x - r).powi(2) + (y - r).powi(2)).sqrt();
            let keep = (r + 0.5 - d).clamp(0.0, 1.0);
            if keep >= 1.0 {
                continue;
            }
            for (cx, cy) in [(i, j), (pw - 1 - i, j), (i, ph - 1 - j), (pw - 1 - i, ph - 1 - j)] {
                let k = &mut pixels[(cy * pw + cx) as usize];
                let q = |c: u8| (c as f32 * keep) as u8;
                *k = resvg::tiny_skia::PremultipliedColorU8::from_rgba(q(k.red()), q(k.green()), q(k.blue()), q(k.alpha()))
                    .unwrap_or(resvg::tiny_skia::PremultipliedColorU8::TRANSPARENT);
            }
        }
    }
}

