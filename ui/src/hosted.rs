//! lite-ui drawn inside another toolkit's window.
//!
//! An app whose window belongs to another toolkit (lite-browser: Qt, which owns
//! the window because Qt WebEngine renders the page into it) still draws its
//! own parts with lite-ui: the host gives each part a rectangle, asks
//! [`Hosted::paint`] for the pixels of the area it has to repaint and shows them
//! (a `QImage` over [`Hosted::data`], `Format_RGBA8888_Premultiplied`, at the
//! device pixel ratio). The pixels are tiny-skia's: RGBA, premultiplied, one
//! buffer per part, kept between frames, so only the damaged area is painted.
//!
//! There is no Wayland here: input comes from the host as logical coordinates
//! and [`crate::Key`]s, and the host decides when to repaint (it collects the
//! areas the app marks). [`turn`] wraps one burst of work so the animation clock
//! and the paint scale are the ones the runtime's loop would set.

use resvg::tiny_skia::PixmapMut;

use crate::canvas::Canvas;
use crate::geom::R;

/// One part's pixels: `w`×`h` logical pixels at `scale` device pixels each.
pub struct Hosted {
    w: u32,
    h: u32,
    scale: f32,
    /// Device size.
    dw: u32,
    dh: u32,
    buf: Vec<u8>,
    /// A partial repaint is drawn here, then copied into `buf`.
    scratch: Vec<u8>,
}

impl Default for Hosted {
    fn default() -> Self {
        Hosted::new()
    }
}

impl Hosted {
    pub fn new() -> Hosted {
        Hosted { w: 0, h: 0, scale: 1.0, dw: 0, dh: 0, buf: Vec::new(), scratch: Vec::new() }
    }

    /// Sets the size and scale; true when they changed (everything is stale).
    pub fn resize(&mut self, w: u32, h: u32, scale: f32) -> bool {
        let scale = if scale > 0.0 { scale } else { 1.0 };
        if (w, h) == (self.w, self.h) && scale == self.scale && !self.buf.is_empty() {
            return false;
        }
        self.w = w;
        self.h = h;
        self.scale = scale;
        self.dw = ((w as f32 * scale).ceil() as u32).max(1);
        self.dh = ((h as f32 * scale).ceil() as u32).max(1);
        self.buf = vec![0; self.dw as usize * self.dh as usize * 4];
        true
    }

    pub fn size(&self) -> (u32, u32) {
        (self.w, self.h)
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// The device size of [`Hosted::data`].
    pub fn device_size(&self) -> (u32, u32) {
        (self.dw, self.dh)
    }

    /// Bytes per row of [`Hosted::data`].
    pub fn stride(&self) -> usize {
        self.dw as usize * 4
    }

    /// The pixels: RGBA, premultiplied, `device_size`, rows of `stride` bytes.
    pub fn data(&self) -> &[u8] {
        &self.buf
    }

    /// Repaints the logical area `r` (clamped to the part): the area is
    /// cleared and `paint` draws it in the part's own coordinates, as a lite-ui
    /// app paints a surface. Returns the device rectangle that changed
    /// `(x, y, w, h)`, or `None` when `r` is empty.
    pub fn paint(&mut self, r: R, paint: impl FnOnce(&mut Canvas)) -> Option<(u32, u32, u32, u32)> {
        let s = self.scale;
        let x0 = ((r.0 * s).floor().max(0.0) as u32).min(self.dw);
        let y0 = ((r.1 * s).floor().max(0.0) as u32).min(self.dh);
        let x1 = (((r.0 + r.2) * s).ceil().max(0.0) as u32).min(self.dw);
        let y1 = (((r.1 + r.3) * s).ceil().max(0.0) as u32).min(self.dh);
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (dw, dh) = (x1 - x0, y1 - y0);
        crate::canvas::set_paint_target(s, self.dw, self.dh);
        let stride = self.stride();
        if x0 == 0 && dw == self.dw {
            let rows = &mut self.buf[y0 as usize * stride..y1 as usize * stride];
            rows.fill(0);
            if let Some(pm) = PixmapMut::from_bytes(rows, dw, dh) {
                paint(&mut Canvas::scaled(pm, 0, y0, self.w, self.h, s));
            }
        } else {
            let len = dw as usize * dh as usize * 4;
            if self.scratch.len() < len {
                self.scratch.resize(len, 0);
            }
            let area = &mut self.scratch[..len];
            area.fill(0);
            if let Some(pm) = PixmapMut::from_bytes(area, dw, dh) {
                paint(&mut Canvas::scaled(pm, x0, y0, self.w, self.h, s));
            }
            let row = dw as usize * 4;
            for i in 0..dh as usize {
                let dst = (y0 as usize + i) * stride + x0 as usize * 4;
                self.buf[dst..dst + row].copy_from_slice(&self.scratch[i * row..(i + 1) * row]);
            }
        }
        Some((x0, y0, dw, dh))
    }
}

/// Fills a hosted part's whole body with `color`, opaque: a lite-ui window
/// lays the theme's panel color under the app's paint (opaque unless the
/// compositor blurs), and a hosted part has no runtime under it, so the same
/// base is laid here. The host's window holds no blur either way, so the body
/// never shows the desktop through a translucent theme color.
pub fn fill_body(cv: &mut Canvas, color: resvg::tiny_skia::Color) {
    let mut base = crate::theme::current().color("palette.panel");
    base.set_alpha(1.0);
    cv.fill(base);
    if color.alpha() > 0.0 {
        cv.fill(color);
    }
}

/// The window frame of a hosted window, for a host that draws it itself
/// (where the compositor does not, see [`crate::app::window_frame`]): the
/// smallest card with its shadow, [`crate::app::FRAME`] around it, as lite-ui
/// windows paint theirs. The host stretches it in nine pieces: each corner
/// piece is [`frame_corner`] logical pixels square, the middle row and column
/// are 2 pixels.
pub fn frame_tile(scale: f32) -> Hosted {
    let radius = frame_radius();
    let card = 2 * radius + 4;
    let side = card + 2 * crate::app::FRAME;
    let mut tile = Hosted::new();
    tile.resize(side, side, scale);
    let mut scratch = Vec::new();
    tile.paint((0.0, 0.0, side as f32, side as f32), |cv| crate::app::paint_window(cv, (card, card), &mut scratch, |_| {}));
    tile
}

/// The corners' radius of a window card, in logical pixels.
pub fn frame_radius() -> u32 {
    crate::theme::current().num("style.radius").round().max(0.0) as u32
}

/// The side of a corner piece of [`frame_tile`], in logical pixels.
pub fn frame_corner() -> u32 {
    crate::app::FRAME + frame_radius() + 1
}

/// Rounds the two top corners of a card `card_w` logical pixels wide whose top
/// part `cv` paints (a hosted toolbar that is the top of a framed window), and
/// lays the shadow of `tile` ([`frame_tile`], same scale) under the pixels the
/// rounding left see-through, so the part can be shown as is, opaque.
pub fn round_top_corners(cv: &mut Canvas, card_w: u32, tile: &Hosted) {
    let s = cv.scale();
    let r = frame_radius() as f32 * s;
    let n = r.ceil() as u32;
    if n == 0 {
        return;
    }
    let card_dw = (card_w as f32 * s).ceil() as u32;
    let (ox, oy) = cv.origin();
    let (ox, oy) = (ox.max(0) as u32, oy.max(0) as u32);
    let (rw, rh) = (cv.raw_width(), cv.raw_height());
    if oy >= n || card_dw < 2 * n {
        return;
    }
    // The bottom corners of this "card" fall far below the part.
    let tall = oy + rh + 4 * n;
    crate::canvas::round_corners_at(cv.data_mut(), rw, ox, oy, card_dw, tall, r);
    // The tile's card, in its device pixels.
    let m = (crate::app::FRAME as f32 * s).round() as u32;
    let (tw, th) = tile.device_size();
    let tile_card_w = tw.saturating_sub(2 * m);
    let tstride = tw as usize * 4;
    let src = tile.data();
    let data = cv.data_mut();
    for y in oy..(oy + rh).min(n) {
        for (x_lo, x_hi, from_right) in [(0, n, false), (card_dw - n, card_dw, true)] {
            for x in x_lo.max(ox)..x_hi.min(ox + rw) {
                let tx = if from_right { m + tile_card_w - (card_dw - x) } else { m + x };
                let ty = m + y;
                if tx >= tw || ty >= th {
                    continue;
                }
                let d = ((y - oy) * rw + (x - ox)) as usize * 4;
                let t = ty as usize * tstride + tx as usize * 4;
                let keep = 255 - data[d + 3] as u32;
                for c in 0..4 {
                    data[d + c] = (data[d + c] as u32 + (src[t + c] as u32 * keep + 127) / 255).min(255) as u8;
                }
            }
        }
    }
}

/// Runs one burst of the app's work (an input event, a timer, a repaint) the
/// way the runtime's loop turn does: animations read one clock for the whole
/// burst.
pub fn turn<T>(f: impl FnOnce() -> T) -> T {
    crate::anim::begin_turn();
    let r = f();
    crate::anim::end_turn();
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::fill_rect;
    use crate::rgba;

    #[test]
    fn a_partial_repaint_touches_only_its_area() {
        let mut h = Hosted::new();
        assert!(h.resize(10, 10, 2.0));
        assert!(!h.resize(10, 10, 2.0));
        assert_eq!(h.device_size(), (20, 20));
        let d = h.paint((2.0, 2.0, 3.0, 3.0), |cv| fill_rect(cv, 0.0, 0.0, 10.0, 10.0, rgba(255, 0, 0, 1.0)));
        assert_eq!(d, Some((4, 4, 6, 6)));
        let px = |x: usize, y: usize| h.data()[(y * h.stride()) + x * 4];
        assert_eq!(px(5, 5), 255);
        assert_eq!(px(0, 0), 0);
        assert_eq!(px(12, 12), 0);
        assert_eq!(h.paint((20.0, 20.0, 5.0, 5.0), |_| {}), None);
    }

    #[test]
    fn a_framed_toolbar_has_round_top_corners_over_the_shadow() {
        let tile = frame_tile(1.0);
        let k = frame_corner();
        assert_eq!(tile.size().0, 2 * k + 2);
        let r = frame_radius();
        assert!(r > 0);
        let (w, h) = (200, 40);
        let mut bar = Hosted::new();
        bar.resize(w, h, 1.0);
        bar.paint((0.0, 0.0, w as f32, h as f32), |cv| {
            fill_rect(cv, 0.0, 0.0, w as f32, h as f32, rgba(10, 20, 30, 1.0));
            round_top_corners(cv, w, &tile);
        });
        let px = |x: u32, y: u32| {
            let i = (y * w + x) as usize * 4;
            bar.data()[i..i + 4].to_vec()
        };
        // The corner pixel is the tile's (shadow or nothing), not the toolbar.
        let m = crate::app::FRAME as usize;
        let t = (m * tile.stride()) + m * 4;
        assert_eq!(px(0, 0), tile.data()[t..t + 4].to_vec());
        assert_ne!(px(0, 0), vec![10, 20, 30, 255]);
        assert_ne!(px(w - 1, 0), vec![10, 20, 30, 255]);
        // Inside the curve and the bottom corners: the toolbar as painted.
        assert_eq!(px(r, 2), vec![10, 20, 30, 255]);
        assert_eq!(px(0, h - 1), vec![10, 20, 30, 255]);
        assert_eq!(px(w - 1, h - 1), vec![10, 20, 30, 255]);
    }
}
