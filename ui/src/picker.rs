//! A color picker: a saturation and brightness square, a hue bar and an
//! opacity bar.
//!
//! The picker keeps hue, saturation, value and alpha apart, so moving to grey or
//! black and back does not lose the hue. The square and the bars are painted
//! once per hue (or color, for the opacity bar) and then only copied.
//!
//! The app calls [`ColorPicker::press`] on a click, [`ColorPicker::drag`] while the
//! button is held and [`ColorPicker::release`] when it is let go; each returns the
//! new color when it changed.

use resvg::tiny_skia::{Color, Pixmap, PremultipliedColorU8};

use crate::access::{self, Info, Role};
use crate::canvas::{blend_pixmap_px, fill_circle, fill_rrect, round_corners, Canvas};
use crate::color::{from_hsv, hsv_rgb, to_hsv};
use crate::geom::{inside, R};
use crate::theme;
use crate::widgets::checkerboard;

/// Height of the hue and opacity bars.
pub const BAR_H: f32 = 14.0;
/// Space between the parts.
pub const GAP: f32 = 10.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Part {
    Square,
    Hue,
    Alpha,
}

pub struct ColorPicker {
    pub h: f32,
    pub s: f32,
    pub v: f32,
    pub a: f32,
    /// The part being dragged.
    drag: Option<Part>,
    /// Painted square and its hue and size.
    square: Option<(Pixmap, f32)>,
    hue_bar: Option<Pixmap>,
    alpha_bar: Option<(Pixmap, [u8; 3])>,
    /// Where it was last drawn.
    area: R,
}

impl ColorPicker {
    pub fn new(c: Color) -> ColorPicker {
        let (h, s, v) = to_hsv(c);
        ColorPicker { h, s, v, a: c.alpha(), drag: None, square: None, hue_bar: None, alpha_bar: None, area: (0.0, 0.0, 0.0, 0.0) }
    }

    pub fn color(&self) -> Color {
        from_hsv(self.h, self.s, self.v, self.a)
    }

    /// Takes a color typed elsewhere. Hue and saturation stay put when the new color
    /// has none (grey) so the next move starts from where the user was.
    pub fn set(&mut self, c: Color) {
        let (h, s, v) = to_hsv(c);
        if s > 0.001 && v > 0.001 {
            self.h = h;
        }
        if v > 0.001 {
            self.s = s;
        }
        self.v = v;
        self.a = c.alpha();
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// Height the picker takes for a square of height `square_h`.
    pub fn height(square_h: f32) -> f32 {
        square_h + 2.0 * (GAP + BAR_H)
    }

    fn parts(r: R) -> (R, R, R) {
        let sq_h = r.3 - 2.0 * (GAP + BAR_H);
        let sq = (r.0, r.1, r.2, sq_h);
        let hue = (r.0, r.1 + sq_h + GAP, r.2, BAR_H);
        let alpha = (r.0, hue.1 + BAR_H + GAP, r.2, BAR_H);
        (sq, hue, alpha)
    }

    /// Draws the picker filling `r` (see [`ColorPicker::height`]).
    pub fn paint(&mut self, cv: &mut Canvas, r: R) {
        self.area = r;
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let (sq, hue, alpha) = Self::parts(r);
        let pad = crate::nav::SLIDER_PAD;
        for (b, v) in [(hue, self.h / 360.0), (alpha, self.a)] {
            access::add(cv, (b.0 - pad, b.1 - 4.0, b.2 + 2.0 * pad, b.3 + 8.0), || Info::new(Role::Slider, "").value(v));
        }
        let (sw, sh) = (sq.2.max(1.0) as u32, sq.3.max(1.0) as u32);
        let stale = !self.square.as_ref().is_some_and(|(p, h)| *h == self.h && p.width() == sw && p.height() == sh);
        if stale {
            self.square = square(self.h, sw, sh).map(|p| (p, self.h));
        }
        if let Some((p, _)) = &self.square {
            blend_pixmap_px(cv, p.as_ref(), 0, 0, sw, sh, sq.0 as i32, sq.1 as i32);
        }
        let (bw, bh) = (hue.2.max(1.0) as u32, BAR_H as u32);
        if !self.hue_bar.as_ref().is_some_and(|p| p.width() == bw) {
            self.hue_bar = bar(bw, bh, |t| {
                let (r, g, b) = hsv_rgb(t * 360.0, 1.0, 1.0);
                [r, g, b, 1.0]
            });
        }
        if let Some(p) = &self.hue_bar {
            blend_pixmap_px(cv, p.as_ref(), 0, 0, bw, bh, hue.0 as i32, hue.1 as i32);
        }
        // Opacity bar: the color from clear to full over a checkerboard.
        let rgb = {
            let c = from_hsv(self.h, self.s, self.v, 1.0).to_color_u8();
            [c.red(), c.green(), c.blue()]
        };
        if !self.alpha_bar.as_ref().is_some_and(|(p, k)| *k == rgb && p.width() == bw) {
            let (r, g, b) = (rgb[0] as f32 / 255.0, rgb[1] as f32 / 255.0, rgb[2] as f32 / 255.0);
            self.alpha_bar = bar(bw, bh, |t| [r, g, b, t]).map(|p| (p, rgb));
        }
        checkerboard(cv, alpha, 7.0);
        if let Some((p, _)) = &self.alpha_bar {
            blend_pixmap_px(cv, p.as_ref(), 0, 0, bw, bh, alpha.0 as i32, alpha.1 as i32);
        }
        // Knobs.
        let th = theme::current();
        let ring = th.color("palette.veil");
        let shade = th.color("palette.shade");
        let knob = |cv: &mut Canvas, x: f32, y: f32, fill: Color| {
            fill_circle(cv, x, y, 8.5, shade);
            fill_circle(cv, x, y, 7.5, ring);
            fill_circle(cv, x, y, 5.5, fill);
        };
        knob(cv, sq.0 + self.s * sq.2, sq.1 + (1.0 - self.v) * sq.3, from_hsv(self.h, self.s, self.v, 1.0));
        knob(cv, hue.0 + self.h / 360.0 * hue.2, hue.1 + BAR_H / 2.0, from_hsv(self.h, 1.0, 1.0, 1.0));
        let ax = alpha.0 + self.a * alpha.2;
        fill_rrect(cv, ax - 3.0, alpha.1 - 3.0, 6.0, BAR_H + 6.0, 3.0, shade);
        fill_rrect(cv, ax - 2.0, alpha.1 - 2.0, 4.0, BAR_H + 4.0, 2.0, ring);
    }

    /// A press at (x, y): starts dragging the part under it.
    pub fn press(&mut self, x: f32, y: f32) -> Option<Color> {
        let (sq, hue, alpha) = Self::parts(self.area);
        let grow = |r: R| (r.0 - 6.0, r.1 - 6.0, r.2 + 12.0, r.3 + 12.0);
        self.drag = if inside(grow(sq), x, y) {
            Some(Part::Square)
        } else if inside(grow(hue), x, y) {
            Some(Part::Hue)
        } else if inside(grow(alpha), x, y) {
            Some(Part::Alpha)
        } else {
            None
        };
        self.drag?;
        self.drag(x, y)
    }

    /// The pointer moved with the button held.
    pub fn drag(&mut self, x: f32, y: f32) -> Option<Color> {
        let (sq, hue, alpha) = Self::parts(self.area);
        let before = (self.h, self.s, self.v, self.a);
        let along = |r: R| ((x - r.0) / r.2.max(1.0)).clamp(0.0, 1.0);
        match self.drag? {
            Part::Square => {
                self.s = along(sq);
                self.v = 1.0 - ((y - sq.1) / sq.3.max(1.0)).clamp(0.0, 1.0);
            }
            Part::Hue => self.h = (along(hue) * 360.0).min(359.9),
            Part::Alpha => self.a = (along(alpha) * 100.0).round() / 100.0,
        }
        (before != (self.h, self.s, self.v, self.a)).then(|| self.color())
    }

    /// The button was let go.
    pub fn release(&mut self) {
        self.drag = None;
    }

    /// Where the picker was last drawn.
    pub fn area(&self) -> R {
        self.area
    }
}

fn px(r: f32, g: f32, b: f32, a: f32) -> PremultipliedColorU8 {
    let q = |x: f32| (x * a * 255.0 + 0.5) as u8;
    PremultipliedColorU8::from_rgba(q(r), q(g), q(b), (a * 255.0 + 0.5) as u8).unwrap_or(PremultipliedColorU8::TRANSPARENT)
}

/// The square of hue `h`: saturation grows to the right, value to the top.
fn square(h: f32, w: u32, ht: u32) -> Option<Pixmap> {
    let mut p = Pixmap::new(w, ht)?;
    let (hr, hg, hb) = hsv_rgb(h, 1.0, 1.0);
    let pixels = p.pixels_mut();
    for y in 0..ht {
        let v = 1.0 - y as f32 / (ht.max(2) - 1) as f32;
        for x in 0..w {
            let s = x as f32 / (w.max(2) - 1) as f32;
            // From white to the hue across, then toward black down.
            let l = |c: f32| (1.0 + (c - 1.0) * s) * v;
            pixels[(y * w + x) as usize] = px(l(hr), l(hg), l(hb), 1.0);
        }
    }
    round_corners(&mut p, 6.0);
    Some(p)
}

/// A horizontal gradient bar with rounded ends; `f(t)` gives RGBA at t in 0..=1.
fn bar(w: u32, h: u32, f: impl Fn(f32) -> [f32; 4]) -> Option<Pixmap> {
    let mut p = Pixmap::new(w, h)?;
    let pixels = p.pixels_mut();
    for x in 0..w {
        let [r, g, b, a] = f(x as f32 / (w.max(2) - 1) as f32);
        let c = px(r, g, b, a);
        for y in 0..h {
            pixels[(y * w + x) as usize] = c;
        }
    }
    round_corners(&mut p, h as f32 / 2.0);
    Some(p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::color::rgba;

    #[test]
    fn drag_changes_color_and_keeps_hue_on_grey() {
        let mut p = ColorPicker::new(rgba(111, 168, 255, 1.0));
        let mut pm = Pixmap::new(220, 200).unwrap();
        let r = (10.0, 10.0, 200.0, ColorPicker::height(120.0));
        p.paint(&mut Canvas::new(pm.as_mut(), 0, 0, 220, 200), r);
        let h = p.h;
        // Drag to the left edge of the square: no saturation, grey.
        assert!(p.press(10.0, 40.0).is_some());
        assert!(p.s < 0.01);
        p.release();
        assert_eq!(p.h, h);
        // Opacity bar at its middle.
        let (_, _, alpha) = ColorPicker::parts(r);
        p.press(alpha.0 + alpha.2 / 2.0, alpha.1 + 4.0);
        assert!((p.a - 0.5).abs() < 0.02);
    }
}
