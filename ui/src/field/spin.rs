//! A number spinner: a value between two chevron buttons, for times and
//! durations (hours, minutes, seconds). The wheel or the chevrons step it; when
//! focused, Up and Down step it and digits type a new value. It stands for
//! `<input type="time">` and `<input type="number">`.
//!
//! [`Spin`] holds the value; [`spin`] draws it with the value already formatted
//! by the caller ("07", "1:30"), so it needs no allocation.
//!
//! ```ignore
//! let mut minutes = Spin::new(30, 59, true);
//! minutes.step(1);                       // a click on spin_parts(r).up, or the wheel
//! minutes.key(&key);                     // while focused
//! field::spin(cv, &mut text, r, two_digits(minutes.value), focused, [h_up, h_value, h_down]);
//! ```

use crate::canvas::{fill_rrect, Canvas};
use crate::geom::R;
use crate::icons;
use crate::keys::{self, Key};
use crate::text::{Text, Weight};
use crate::theme;
use crate::widgets;

/// A spinner's usual width.
pub const SPIN_W: f32 = 72.0;
/// A spinner's usual height.
pub const SPIN_H: f32 = 124.0;
const ARROW: f32 = 28.0;
const SIZE: f32 = 32.0;

/// A number from 0 to `max`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spin {
    pub value: u32,
    pub max: u32,
    /// Stepping past an end goes round to the other (minutes) instead of stopping.
    pub wrap: bool,
    /// Digits typed since it was focused.
    typed: u8,
}

/// The three parts of a spinner drawn in `r`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpinParts {
    pub up: R,
    pub value: R,
    pub down: R,
}

/// The up chevron, the value and the down chevron of a spinner in `r`.
pub fn spin_parts(r: R) -> SpinParts {
    SpinParts {
        up: (r.0, r.1, r.2, ARROW),
        value: (r.0, r.1 + ARROW + 4.0, r.2, r.3 - 2.0 * (ARROW + 4.0)),
        down: (r.0, r.1 + r.3 - ARROW, r.2, ARROW),
    }
}

impl Spin {
    pub fn new(value: u32, max: u32, wrap: bool) -> Spin {
        Spin { value: value.min(max), max, wrap, typed: 0 }
    }

    /// Moves by `d` steps.
    pub fn step(&mut self, d: i32) {
        let n = self.max as i64 + 1;
        let v = self.value as i64 + d as i64;
        self.value = if self.wrap { v.rem_euclid(n) as u32 } else { v.clamp(0, self.max as i64) as u32 };
        self.typed = 0;
    }

    /// Types a digit: the first replaces the value, the next ones append while the
    /// value stays in range (then the digit starts a new value).
    pub fn type_digit(&mut self, d: u32) {
        let next = self.value * 10 + d;
        self.value = if self.typed > 0 && self.typed < 2 && next <= self.max { next } else { d.min(self.max) };
        self.typed = if self.typed > 0 && self.typed < 2 && next <= self.max { 2 } else { 1 };
    }

    /// Focus left: typing starts over next time.
    pub fn blur(&mut self) {
        self.typed = 0;
    }

    /// Handles a key while focused; false when the key is not for it.
    pub fn key(&mut self, k: &Key) -> bool {
        match k.code {
            keys::code::UP => self.step(1),
            keys::code::DOWN => self.step(-1),
            keys::code::BACKSPACE => {
                self.value /= 10;
                self.typed = 0;
            }
            _ => match k.ch {
                Some(c @ '0'..='9') => self.type_digit(c as u32 - '0' as u32),
                _ => return false,
            },
        }
        true
    }
}

/// Paints a spinner in `r` showing `value` (already formatted); `hover` gives the
/// hover of the up chevron, the value and the down chevron.
pub fn spin(cv: &mut Canvas, text: &mut Text, r: R, value: &str, focused: bool, hover: [f32; 3]) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let p = spin_parts(r);
    let radius = th.num("style.control_radius");
    let muted = th.color("palette.muted");
    for (pr, h, up) in [(p.up, hover[0], true), (p.down, hover[2], false)] {
        widgets::highlight(cv, pr, radius, 0.10, h);
        let (cx, cy) = (pr.0 + pr.2 / 2.0, pr.1 + pr.3 / 2.0);
        if up {
            icons::chevron_up(cv, cx, cy, 20.0, muted);
        } else {
            icons::chevron_down(cv, cx, cy, 20.0, muted);
        }
    }
    let v = p.value;
    let border = th.color(if focused { "control.field_focus" } else { "control.field_border" });
    fill_rrect(cv, v.0, v.1, v.2, v.3, radius, border);
    fill_rrect(cv, v.0 + 1.0, v.1 + 1.0, v.2 - 2.0, v.3 - 2.0, (radius - 1.0).max(0.0), th.color("control.field"));
    widgets::highlight(cv, v, radius, 0.05, hover[1]);
    let w = text.width(value, SIZE, Weight::Medium);
    text.draw(cv, value, (v.0 + (v.2 - w) / 2.0).round(), (v.1 + v.3 / 2.0 + SIZE * 0.36).round(), SIZE, Weight::Medium, th.color("palette.text"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_and_typing() {
        let mut m = Spin::new(58, 59, true);
        m.step(1);
        m.step(1);
        assert_eq!(m.value, 0);
        m.step(-1);
        assert_eq!(m.value, 59);
        let mut h = Spin::new(5, 23, false);
        h.step(30);
        assert_eq!(h.value, 23);
        h.type_digit(1);
        assert_eq!(h.value, 1);
        h.type_digit(9);
        assert_eq!(h.value, 19);
        // A third digit starts again.
        h.type_digit(7);
        assert_eq!(h.value, 7);
        // Out of range: the digit alone.
        h.type_digit(9);
        assert_eq!(h.value, 9);
        h.blur();
        h.type_digit(2);
        h.type_digit(3);
        assert_eq!(h.value, 23);
        // Backspace drops the last digit.
        h.key(&Key { code: keys::code::BACKSPACE, ch: None, letter: None, ctrl: false, shift: false, alt: false });
        assert_eq!(h.value, 2);
        assert!(!h.key(&Key { code: 0, ch: Some('x'), letter: Some('x'), ctrl: false, shift: false, alt: false }));
    }

    #[test]
    fn parts_split_the_column() {
        let p = spin_parts((0.0, 0.0, SPIN_W, SPIN_H));
        assert_eq!(p.up, (0.0, 0.0, SPIN_W, 28.0));
        assert_eq!(p.value, (0.0, 32.0, SPIN_W, SPIN_H - 64.0));
        assert_eq!(p.down, (0.0, SPIN_H - 28.0, SPIN_W, 28.0));
    }
}
