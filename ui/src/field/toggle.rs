//! A switch with its label and an optional hint under it, the whole row one
//! target (LiteAura: `toggleRow`).
//!
//! ```ignore
//! let mut row = ToggleRow::new("Birthday reminders", "A notification on the day");
//! let h = row.layout(&text, w);                    // at layout: wraps the hint
//! row.paint(cv, &mut text, (x, y, w, h), on_anim, hover);
//! ```

use crate::access::{self, Info, Role};
use crate::canvas::Canvas;
use crate::geom::R;
use crate::text::{self, Metrics, Text, Weight};
use crate::theme;
use crate::widgets::{self, SWITCH_H, SWITCH_W};

const LABEL: f32 = 13.5;
const HINT: f32 = 12.0;
const HINT_LINE: f32 = 16.0;
/// Height of a toggle row without a hint.
pub const TOGGLE_ROW_H: f32 = 40.0;

/// A label, a hint and a switch at the right.
#[derive(Clone, Debug, Default)]
pub struct ToggleRow {
    pub label: String,
    pub hint: String,
    lines: Vec<(usize, usize)>,
    /// Height after [`ToggleRow::layout`].
    pub h: f32,
}

impl ToggleRow {
    pub fn new(label: &str, hint: &str) -> ToggleRow {
        ToggleRow { label: label.to_string(), hint: hint.to_string(), lines: Vec::new(), h: TOGGLE_ROW_H }
    }

    /// Wraps the hint for a row `w` wide; returns the row's height.
    pub fn layout(&mut self, m: &impl Metrics, w: f32) -> f32 {
        let room = (w - SWITCH_W - 16.0).max(40.0);
        text::wrap(m, &self.hint, HINT, Weight::Regular, room, &mut self.lines);
        self.h = if self.lines.is_empty() { TOGGLE_ROW_H } else { 30.0 + self.lines.len() as f32 * theme::line(HINT_LINE) + 6.0 };
        self.h
    }

    /// Paints the row in `r`: `on` from 0 (off) to 1 (on) moves the knob, `hover`
    /// lights the row.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, r: R, on: f32, hover: f32) {
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        access::add(cv, r, || Info::new(Role::Switch, &self.label).on(on > 0.5));
        let _parts = access::quiet(cv);
        widgets::highlight(cv, (r.0 - 6.0, r.1, r.2 + 12.0, r.3), th.num("style.control_radius"), 0.05, hover);
        let room = r.2 - SWITCH_W - 16.0;
        let (label_y, sw_y) = if self.lines.is_empty() { (r.1 + r.3 / 2.0, r.1 + (r.3 - SWITCH_H) / 2.0) } else { (r.1 + 17.0, r.1 + 6.0) };
        text.draw_fit(cv, &self.label, r.0, (label_y + LABEL * 0.36).round(), LABEL, Weight::Medium, th.color("palette.text"), room);
        let muted = th.color("palette.muted");
        let mut y = r.1 + 30.0 + HINT;
        for &(a, b) in &self.lines {
            if let Some(s) = self.hint.get(a..b) {
                text.draw(cv, s, r.0, y.round(), HINT, Weight::Regular, muted);
            }
            y += theme::line(HINT_LINE);
        }
        widgets::switch(cv, r.0 + r.2 - SWITCH_W, sw_y, on);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            6.0
        }
    }

    #[test]
    fn the_hint_makes_the_row_taller() {
        let mut row = ToggleRow::new("On", "");
        assert_eq!(row.layout(&Fixed, 300.0), TOGGLE_ROW_H);
        row.hint = "word ".repeat(30);
        let h = row.layout(&Fixed, 300.0);
        assert!(h > TOGGLE_ROW_H + HINT_LINE);
    }
}
