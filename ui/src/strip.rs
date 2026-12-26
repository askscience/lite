//! Controls for a narrow strip worked by one finger, like the Touch Bar: every target is as
//! tall as the strip, and the ground is black, which on an OLED is a pixel that is off. The
//! caller lays the pieces out from [`key`] boxes and their widths, and asks [`along`] where
//! on a slider the finger is.

use resvg::tiny_skia::Color;

use crate::canvas::{fill_circle, fill_rrect, Canvas};
use crate::color::{fade, mix, on_dark, over, rgba};
use crate::geom::R;
use crate::text::{baseline, Text, Weight};
use crate::{icon, theme};

/// The height of a strip in logical pixels.
pub const H: f32 = 30.0;
/// The width of a key that is only an icon.
pub const KEY: f32 = 40.0;
/// Between two keys.
pub const GAP: f32 = 4.0;
/// Between two groups.
pub const APART: f32 = 12.0;
/// Side of an icon.
pub const ICON: f32 = 17.0;
/// Size of the text.
pub const TEXT: f32 = 12.5;
/// The width of an app's place.
pub const APP: f32 = 36.0;
const RADIUS: f32 = 8.0;

/// The colors on black, the same in every theme.
#[derive(Clone, Copy, Debug)]
pub struct Ink {
    pub text: Color,
    pub dim: Color,
    pub plate: Color,
    /// The theme's accent, light enough for black.
    pub accent: Color,
}

pub fn black() -> Color {
    rgba(0, 0, 0, 1.0)
}

impl Ink {
    pub fn now() -> Ink {
        let accent = on_dark(theme::current().color("palette.accent"), black());
        Ink { text: rgba(240, 243, 250, 1.0), dim: rgba(240, 243, 250, 0.62), plate: rgba(255, 255, 255, 0.11), accent }
    }
}

/// The box of a key `w` wide at `x`.
pub fn key(x: f32, w: f32) -> R {
    (x, 1.0, w, H - 2.0)
}

/// The baseline of text of `size` in the middle of the strip.
pub fn middle(size: f32) -> f32 {
    baseline(0.0, H, size)
}

/// The ground of a key.
pub fn plate(cv: &mut Canvas, r: R, color: Color, pressed: bool) {
    fill_rrect(cv, r.0, r.1, r.2, r.3, RADIUS, if pressed { over(color, rgba(255, 255, 255, 0.18)) } else { color });
}

/// The corner of [`plate`].
pub fn radius() -> f32 {
    RADIUS
}

/// A key: an icon, a name, or both.
#[derive(Clone, Copy, Debug, Default)]
pub struct Key<'a> {
    pub icon: Option<&'a str>,
    pub label: &'a str,
    /// The name beside the icon ([`Key::width`] has the room for it).
    pub named: bool,
    pub on: bool,
    /// The one thing the window is for: filled with the color.
    pub main: bool,
    pub disabled: bool,
    pub pressed: bool,
}

impl Key<'_> {
    pub fn width(&self, text: &Text) -> f32 {
        let says = (self.named || self.icon.is_none()).then(|| text.width(self.label, TEXT, Weight::Medium));
        match (self.icon.is_some(), says) {
            (true, Some(w)) => 10.0 + ICON + 6.0 + w + 12.0,
            (false, Some(w)) => (w + 22.0).max(KEY),
            _ => KEY,
        }
    }

    /// Paints it in `r`; `hue` is the color of what is on.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, r: R, hue: Color, ink: &Ink) {
        let (ground, color) = if self.main {
            (hue, rgba(12, 14, 20, 1.0))
        } else if self.on {
            (fade(hue, 0.34), mix(hue, ink.text, 0.7))
        } else {
            (ink.plate, ink.text)
        };
        let color = if self.disabled { fade(color, 0.4) } else { color };
        plate(cv, r, ground, self.pressed && !self.disabled);
        let (cx, cy) = (r.0 + r.2 / 2.0, H / 2.0);
        match self.icon {
            Some(g) if !self.named => {
                icon::draw(cv, g, cx, cy, ICON, color);
            }
            Some(g) => {
                icon::draw(cv, g, r.0 + 10.0 + ICON / 2.0, cy, ICON, color);
                text.draw(cv, self.label, r.0 + 10.0 + ICON + 6.0, middle(TEXT), TEXT, Weight::Medium, color);
            }
            None => {
                text.draw_center(cv, self.label, cx, middle(TEXT), TEXT, Weight::Medium, color);
            }
        }
    }
}

/// An app's place: a mark under it while it runs, longer and in `hue` for the one in use.
/// Returns where its picture goes.
pub fn app(cv: &mut Canvas, r: R, running: bool, focused: bool, pressed: bool, hue: Color, ink: &Ink) -> R {
    if focused || pressed {
        fill_rrect(cv, r.0 + 1.0, r.1, r.2 - 2.0, r.3, RADIUS, if focused { fade(hue, 0.30) } else { ink.plate });
    }
    let (cx, side) = (r.0 + r.2 / 2.0, 20.0);
    if running {
        let w = if focused { 10.0 } else { 3.0 };
        fill_rrect(cv, cx - w / 2.0, 25.2, w, 2.2, 1.1, if focused { hue } else { ink.dim });
    }
    (cx - side / 2.0, if running { 3.5 } else { (H - side) / 2.0 }, side, side)
}

/// A slider as wide as `r`: a thick track filled up to `value`, with a round handle.
pub fn slider(cv: &mut Canvas, r: R, value: f32, color: Color, ink: &Ink) {
    let (h, y) = (14.0, (H - 14.0) / 2.0);
    fill_rrect(cv, r.0, y, r.2, h, h / 2.0, ink.plate);
    let end = r.0 + h + (r.2 - h) * value.clamp(0.0, 1.0);
    fill_rrect(cv, r.0, y, end - r.0, h, h / 2.0, color);
    fill_circle(cv, end - h / 2.0, H / 2.0, 10.0, rgba(255, 255, 255, 1.0));
}

/// The value a finger at `x` means on [`slider`] painted in `r`.
pub fn along(r: R, x: f32) -> f32 {
    ((x - r.0 - 7.0) / (r.2 - 14.0).max(1.0)).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_handle_stays_under_the_finger() {
        let r = (50.0, 0.0, 400.0, H);
        assert_eq!(along(r, 0.0), 0.0);
        assert_eq!(along(r, 900.0), 1.0);
        // The middle of the handle for a value is where the value is read again.
        let x = r.0 + 14.0 + (r.2 - 14.0) * 0.3 - 7.0;
        assert!((along(r, x) - 0.3).abs() < 0.001);
    }
}
