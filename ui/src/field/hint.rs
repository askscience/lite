//! A field's hint: the short help under a control, word-wrapped, in the
//! muted color (LiteAura: `field({ hint })`, `.ui-hint` and the settings
//! pages' `settings-hint` lines). An error line is the same text in the
//! danger color.
//!
//! ```ignore
//! let h = hint_height(&text, msg, w, &mut lines);          // at layout
//! let h = hint(cv, &mut text, x, y, w, msg, false, &mut lines);  // paints; same height
//! ```

use crate::canvas::Canvas;
use crate::text::{self, Metrics, Text, Weight};
use crate::theme;

/// Text size and line height of a hint.
pub const HINT_SIZE: f32 = 12.0;
pub const HINT_LINE: f32 = 16.0;
/// Room above a hint, under its control.
pub const HINT_GAP: f32 = 6.0;
/// Height of a one-line field control (text field, select), as LiteAura's 34 px.
pub const CONTROL_H: f32 = 34.0;

/// Height of `msg` wrapped in `w` (0 when empty), the gap above included.
pub fn hint_height(m: &impl Metrics, msg: &str, w: f32, lines: &mut Vec<(usize, usize)>) -> f32 {
    if msg.is_empty() {
        lines.clear();
        return 0.0;
    }
    text::wrap(m, msg, HINT_SIZE, Weight::Regular, w.max(40.0), lines);
    HINT_GAP + lines.len() as f32 * theme::line(HINT_LINE)
}

/// Paints `msg` wrapped in `w` from `y` (the top of the gap above it); muted,
/// or in the danger color when `error`. Returns its height, as [`hint_height`].
#[allow(clippy::too_many_arguments)]
pub fn hint(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, msg: &str, error: bool, lines: &mut Vec<(usize, usize)>) -> f32 {
    let h = hint_height(&*text, msg, w, lines);
    if h == 0.0 || !cv.visible(x, y, w, h) {
        return h;
    }
    let th = theme::current();
    let color = th.color(if error { "palette.danger" } else { "palette.muted" });
    let mut base = y + HINT_GAP + HINT_SIZE;
    for &(a, b) in lines.iter() {
        if let Some(s) = msg.get(a..b) {
            text.draw(cv, s, x, base.round(), HINT_SIZE, Weight::Regular, color);
        }
        base += theme::line(HINT_LINE);
    }
    h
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
    fn wraps_and_measures() {
        let mut lines = Vec::new();
        assert_eq!(hint_height(&Fixed, "", 100.0, &mut lines), 0.0);
        let h = hint_height(&Fixed, "one two three four five six seven", 60.0, &mut lines);
        assert!(lines.len() > 1);
        assert_eq!(h, HINT_GAP + lines.len() as f32 * HINT_LINE);
    }
}
