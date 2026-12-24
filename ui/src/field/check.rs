//! Check controls: a round "done" check (a task row), a square checkbox, and a
//! square box drawn in the text color for surfaces over the wallpaper.
//!
//! ```ignore
//! field::checkbox(cv, (x, y, 18.0, 18.0), step.done, hover);
//! field::round_check(cv, cx, cy, 22.0, task.done, None, 1.5, hover);
//! ```

use resvg::tiny_skia::Color;

use crate::access::{self, Info, Role};
use crate::canvas::{fill_circle, fill_ring, fill_rrect, Canvas};
use crate::color::{fade, mix};
use crate::geom::R;
use crate::icons;
use crate::theme;

/// A round check of diameter `d` centered on (cx, cy): a ring that fills with the
/// accent and shows a check mark when `done`. `ring` is the ring's color when not
/// done (a priority color, or `None` for `control.check_ring`), `width` its line,
/// `hover` 0..=1 brightens the ring and hints the check.
#[allow(clippy::too_many_arguments)]
pub fn round_check(cv: &mut Canvas, cx: f32, cy: f32, d: f32, done: bool, ring: Option<Color>, width: f32, hover: f32) {
    access::add(cv, (cx - d / 2.0, cy - d / 2.0, d, d), || Info::new(Role::Switch, "").on(done));
    let r = d / 2.0;
    if !cv.visible(cx - r - 1.0, cy - r - 1.0, d + 2.0, d + 2.0) {
        return;
    }
    let th = theme::current();
    if done {
        let accent = th.color("palette.accent");
        fill_circle(cv, cx, cy, r, accent);
        icons::check(cv, cx, cy, d * 0.62, th.color("palette.on_accent"));
        return;
    }
    let base = ring.unwrap_or_else(|| th.color("control.check_ring"));
    let col = if ring.is_none() { mix(base, th.color("palette.muted"), hover) } else { base };
    fill_ring(cv, (cx - r, cy - r, d, d, r), (cx - r + width, cy - r + width, d - 2.0 * width, d - 2.0 * width, r - width), col);
    if hover > 0.01 {
        icons::check(cv, cx, cy, d * 0.62, fade(th.color("palette.muted"), hover));
    }
}

/// A square checkbox filling `r` (20 px, rounded by a third of its side).
pub fn checkbox(cv: &mut Canvas, r: R, checked: bool, hover: f32) {
    access::add(cv, r, || Info::new(Role::Switch, "").on(checked));
    if !cv.visible(r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0) {
        return;
    }
    let th = theme::current();
    let rad = th.round(r.2 * 0.35).min(r.2 / 2.0);
    if checked {
        fill_rrect(cv, r.0, r.1, r.2, r.3, rad, th.color("palette.accent"));
        icons::check(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2 * 0.8, th.color("palette.on_accent"));
        return;
    }
    let border = mix(th.color("palette.muted"), th.color("palette.text"), hover);
    fill_ring(cv, (r.0, r.1, r.2, r.3, rad), (r.0 + 1.7, r.1 + 1.7, r.2 - 3.4, r.3 - 3.4, (rad - 1.7).max(0.0)), border);
}

/// A square check box drawn in the text color (for a widget over the wallpaper): a ring of
/// `border` (`None` for the text at 40%) `width` thick, rounded 6 px; when
/// `checked`, filled with the text color and a check in `ink` (the surface's
/// background). `hover` 0..=1 brightens the ring and hints the check.
pub fn text_box(cv: &mut Canvas, r: R, checked: bool, border: Option<Color>, width: f32, ink: Color, hover: f32) {
    access::add(cv, r, || Info::new(Role::Switch, "").on(checked));
    if !cv.visible(r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 2.0) {
        return;
    }
    let th = theme::current();
    let text = th.color("palette.text");
    let rad = 6.0_f32.min(r.2 / 2.0);
    let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    if checked {
        fill_rrect(cv, r.0, r.1, r.2, r.3, rad, text);
        icons::check(cv, cx, cy, r.2 * 0.7, ink);
        return;
    }
    let ring = border.unwrap_or_else(|| mix(fade(text, 0.4), th.color("palette.muted"), hover));
    fill_ring(cv, (r.0, r.1, r.2, r.3, rad), (r.0 + width, r.1 + width, r.2 - 2.0 * width, r.3 - 2.0 * width, (rad - width).max(0.0)), ring);
    if hover > 0.01 {
        icons::check(cv, cx, cy, r.2 * 0.7, fade(text, 0.35 * hover));
    }
}
