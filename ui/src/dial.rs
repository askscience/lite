//! A rotary number control (LiteAura's `dial.js`, `ui-dial`): a round knob
//! with a 270 degree track, an accent arc from the resting value to the
//! current one, the value in the middle and a small capitals label under it.
//!
//! Drag up or down to turn it (160 px is the whole range; five times finer
//! with Shift), the wheel nudges it by five steps (one with Shift), a double
//! click puts it back to rest. The app keeps a [`Dial`] per control, hands it
//! the pointer and paints it with [`paint`]; [`Dial::release`] says when a
//! drag ended (LiteAura's `onChange`, where an edit is committed).
//!
//! ```ignore
//! let mut d = Dial::new(-100.0, 100.0, 1.0, 0.0);
//! d.press(y);                                    // a press in its rect
//! if d.drag(y, shift) { preview(d.value()) }     // pointer motion
//! if d.release() { commit(d.value()) }
//! dial::paint(cv, &mut text, r, &d, "BRIGHTNESS", &format!("{}", d.value()), hover);
//! ```

use resvg::tiny_skia::{LineCap, PathBuilder, Stroke, Transform};

use crate::canvas::{fill_circle, paint as solid, Canvas};
use crate::color::fade;
use crate::geom::R;
use crate::text::{Text, Weight};
use crate::theme;

/// The control's width and height (knob, value, label).
pub const W: f32 = 58.0;
pub const H: f32 = 72.0;
/// The knob's diameter.
pub const KNOB: f32 = 54.0;
/// Pixels of drag for the whole range.
pub const DRAG_RANGE: f32 = 160.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Dial {
    pub min: f32,
    pub max: f32,
    pub step: f32,
    /// The resting value (the arc starts there; double click goes back).
    pub rest: f32,
    value: f32,
    drag: Option<(f32, f32)>,
}

impl Dial {
    pub fn new(min: f32, max: f32, step: f32, rest: f32) -> Dial {
        Dial { min, max, step, rest, value: rest, drag: None }
    }

    pub fn value(&self) -> f32 {
        self.value
    }

    /// Sets the value, snapped to the step and kept in range; true when it changed.
    pub fn set(&mut self, v: f32) -> bool {
        let v = self.snap(v);
        let changed = (v - self.value).abs() > f32::EPSILON;
        self.value = v;
        changed
    }

    fn snap(&self, v: f32) -> f32 {
        let v = if v.is_finite() { v } else { self.rest };
        let v = if self.step > 0.0 { (v / self.step).round() * self.step } else { v };
        // Clean float noise (0.1 + 0.2), then the range.
        ((v * 1e6).round() / 1e6).clamp(self.min, self.max)
    }

    /// Away from rest (LiteAura's `is-set`).
    pub fn is_set(&self) -> bool {
        (self.value - self.rest).abs() > f32::EPSILON
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    /// A press at height `y` starts a drag.
    pub fn press(&mut self, y: f32) {
        self.drag = Some((y, self.value));
    }

    /// The pointer moved to `y` while pressed; true when the value changed.
    pub fn drag(&mut self, y: f32, fine: bool) -> bool {
        let Some((y0, v0)) = self.drag else { return false };
        let span = (self.max - self.min).max(f32::EPSILON);
        let per = DRAG_RANGE * if fine { 5.0 } else { 1.0 };
        self.set(v0 + (y0 - y) / per * span)
    }

    /// The button came up: true when a drag was running (commit then).
    pub fn release(&mut self) -> bool {
        self.drag.take().is_some()
    }

    /// The wheel (positive `dy`: down); true when the value changed.
    pub fn wheel(&mut self, dy: f32, fine: bool) -> bool {
        let step = if self.step > 0.0 { self.step } else { (self.max - self.min) / 100.0 };
        // Five steps for a click of the wheel, one with Shift.
        let n = if fine { crate::wheel::steps(dy, crate::wheel::CLICK, 1) } else { crate::wheel::steps(dy, crate::wheel::CLICK / 5.0, 5) };
        self.set(self.value - step * n as f32)
    }

    /// Back to rest (double click, Delete); true when it changed.
    pub fn reset(&mut self) -> bool {
        self.drag = None;
        self.set(self.rest)
    }

    /// Where the value sits along the track (0..=1).
    pub fn fraction(&self) -> f32 {
        ((self.value - self.min) / (self.max - self.min).max(f32::EPSILON)).clamp(0.0, 1.0)
    }

    fn rest_fraction(&self) -> f32 {
        ((self.rest - self.min) / (self.max - self.min).max(f32::EPSILON)).clamp(0.0, 1.0)
    }
}

/// An arc of the circle `(cx, cy, r)` from angle `a0` to `a1` (radians,
/// clockwise from the x axis, screen coordinates), in cubics of at most 90 degrees.
fn arc(pb: &mut PathBuilder, cx: f32, cy: f32, r: f32, a0: f32, a1: f32) {
    let n = ((a1 - a0).abs() / std::f32::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let da = (a1 - a0) / n as f32;
    let k = 4.0 / 3.0 * (da / 4.0).tan() * r;
    pb.move_to(cx + r * a0.cos(), cy + r * a0.sin());
    for i in 0..n {
        let (s, e) = (a0 + da * i as f32, a0 + da * (i + 1) as f32);
        let (x0, y0) = (cx + r * s.cos(), cy + r * s.sin());
        let (x1, y1) = (cx + r * e.cos(), cy + r * e.sin());
        pb.cubic_to(x0 - k * s.sin(), y0 + k * s.cos(), x1 + k * e.sin(), y1 - k * e.cos(), x1, y1);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn stroke_arc(cv: &mut Canvas, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, width: f32, color: resvg::tiny_skia::Color) {
    if (a1 - a0).abs() < 0.01 {
        return;
    }
    let mut pb = PathBuilder::new();
    arc(&mut pb, cx, cy, r, a0, a1);
    if let Some(path) = pb.finish() {
        let st = Stroke { width, line_cap: LineCap::Round, ..Stroke::default() };
        cv.stroke_path(&path, &solid(color), &st, Transform::identity(), None);
    }
}

/// The same with square ends: a part of a ring.
#[allow(clippy::too_many_arguments)]
pub(crate) fn stroke_ring(cv: &mut Canvas, cx: f32, cy: f32, r: f32, a0: f32, a1: f32, width: f32, color: resvg::tiny_skia::Color) {
    if (a1 - a0).abs() < 0.001 {
        return;
    }
    let mut pb = PathBuilder::new();
    arc(&mut pb, cx, cy, r, a0, a1);
    if let Some(path) = pb.finish() {
        let st = Stroke { width, ..Stroke::default() };
        cv.stroke_path(&path, &solid(color), &st, Transform::identity(), None);
    }
}

/// Paints the dial in `r` (at least [`W`] x [`H`]; centred in it). `hover`
/// 0..=1; `label` is shown in capitals as given.
pub fn paint(cv: &mut Canvas, text: &mut Text, r: R, d: &Dial, label: &str, value: &str, hover: f32) {
    paint_sized(cv, text, r, KNOB, d, label, value, hover);
}

/// The same with a smaller knob, for dense panels (a mixer's strip): `r` is
/// `knob + 18` tall at least.
#[allow(clippy::too_many_arguments)]
pub fn paint_sized(cv: &mut Canvas, text: &mut Text, r: R, knob: f32, d: &Dial, label: &str, value: &str, hover: f32) {
    paint_colored(cv, text, r, knob, d, label, value, hover, None);
}

/// The same in a color of its own (`None`: the accent), to tell families of
/// knobs apart. The value stays readable on light and dark grounds.
#[allow(clippy::too_many_arguments)]
pub fn paint_colored(cv: &mut Canvas, text: &mut Text, r: R, knob: f32, d: &Dial, label: &str, value: &str, hover: f32, color: Option<crate::tiny_skia::Color>) {
    crate::touch::grabs(cv, r);
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let accent = color.unwrap_or(th.color("palette.accent"));
    let cx = r.0 + r.2 / 2.0;
    let cy = r.1 + knob / 2.0;
    let set = d.is_set() || d.dragging();
    // The knob's plate: the hover glass, accent-tinted when set.
    if set {
        fill_circle(cv, cx, cy, knob / 2.0, fade(accent, 0.12));
    } else if hover > 0.0 {
        fill_circle(cv, cx, cy, knob / 2.0, fade(th.color("palette.text"), 0.06 * hover));
    }
    // 44-unit viewBox, radius 18: scaled to the knob.
    let s = knob / 44.0;
    let rad = 18.0 * s;
    let start = 135f32.to_radians();
    let sweep = 270f32.to_radians();
    let ring = color.map_or(th.color("control.separator"), |c| fade(c, 0.32));
    stroke_arc(cv, cx, cy, rad, start, start + sweep, 3.0 * s * 0.8, ring);
    let (f, n) = (d.fraction(), d.rest_fraction());
    let (lo, hi) = (f.min(n), f.max(n));
    stroke_arc(cv, cx, cy, rad, start + sweep * lo, start + sweep * hi, 3.0 * s * 0.8, accent);
    let ink = th.color("palette.text");
    let fg = match (set, color) {
        (true, None) => accent,
        (true, Some(c)) => crate::color::mix(c, ink, 0.45),
        (false, _) => ink,
    };
    text.draw_center(cv, value, cx, (cy + 4.0).round(), if knob < 44.0 { 9.5 } else { 11.0 }, Weight::Regular, fg);
    let (ly, max, muted) = (r.1 + knob + if knob < 44.0 { 11.0 } else { 14.0 }, r.2 + 6.0, th.color("palette.muted"));
    if text.width(label, 9.0, Weight::Medium) <= max {
        text.draw_center(cv, label, cx, ly, 9.0, Weight::Medium, muted);
    } else {
        text.draw_fit(cv, label, cx - max / 2.0, ly, 9.0, Weight::Medium, muted, max);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drags_snap_and_stay_in_range() {
        let mut d = Dial::new(-100.0, 100.0, 1.0, 0.0);
        d.press(200.0);
        assert!(d.drag(120.0, false), "80 px up is half the range");
        assert_eq!(d.value(), 100.0);
        assert!(d.drag(200.0, false));
        assert_eq!(d.value(), 0.0);
        assert!(d.drag(184.0, true));
        assert_eq!(d.value(), 4.0, "Shift is five times finer");
        assert!(d.release());
        assert!(!d.release());
        assert!(d.is_set());
        assert!(d.wheel(-15.0, false));
        assert_eq!(d.value(), 9.0);
        assert!(d.reset());
        assert!(!d.is_set());
        let mut e = Dial::new(-2.0, 2.0, 0.05, 0.0);
        e.set(0.1 + 0.2);
        assert_eq!(e.value(), 0.3);
        e.set(9.0);
        assert_eq!(e.value(), 2.0);
        assert_eq!(e.fraction(), 1.0);
    }
}
