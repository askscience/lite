//! Data display: chips (choices that can be on, quick actions) with the flow
//! layout that wraps them, and list rows (the hover of a row, navigation rows of a
//! sidebar with a count badge). LiteAura: `data.js` (`chip`, `list`, `listItem`).
//!
//! ```ignore
//! let widths = labels.iter().map(|l| data::chip_width(&text, l, false, false));
//! let bottom = data::flow(widths, x, y, max_w, data::CHIP_H, 6.0, &mut rects); // at layout
//! data::chip(cv, &mut text, rects[i], labels[i], None, i == chosen, hover, None);
//! data::row_hover(cv, r, hover);
//! let fg = data::nav_row(cv, &mut text, r, "Today", "3", Tone::Neutral, active, hover);
//! my_icon(cv, r.0 + data::NAV_ICON_X, r.1 + r.3 / 2.0, 16.0, fg);
//! ```

use resvg::tiny_skia::Color;

use crate::canvas::{fill_rrect, Canvas};
use crate::feedback::{badge, Tone};
use crate::geom::R;
use crate::icons::{self, IconFn};
use crate::text::{Text, Weight};
use crate::theme;
use crate::widgets;

/// Chip height.
pub const CHIP_H: f32 = 30.0;
const SIZE: f32 = 13.0;
const ICON: f32 = 14.0;
const CLOSE: f32 = 24.0;

/// The width a [`chip`] with `label` needs (with an icon, with a remove cross).
pub fn chip_width(text: &Text, label: &str, icon: bool, close: bool) -> f32 {
    let mut w = text.width(label, SIZE, Weight::Medium) + 24.0;
    if icon {
        w += ICON + 5.0;
    }
    if close {
        w += CLOSE - 6.0;
    }
    w.ceil()
}

/// The hit area of the remove cross of a chip in `r` drawn with one.
pub fn chip_close_rect(r: R) -> R {
    (r.0 + r.2 - CLOSE - 3.0, r.1 + (r.3 - CLOSE) / 2.0, CLOSE, CLOSE)
}

/// Paints a chip in `r`. `active` tints it with the accent (`control.chip_active`);
/// `close_hover`, when given, draws the remove cross with that hover (0 to 1).
#[allow(clippy::too_many_arguments)]
pub fn chip(cv: &mut Canvas, text: &mut Text, r: R, label: &str, icon: Option<IconFn>, active: bool, hover: f32, close_hover: Option<f32>) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let radius = r.3 / 2.0;
    let (bg, fg) = if active { (th.color("control.chip_active"), th.color("palette.accent")) } else { (th.color("control.button_secondary"), th.color("palette.text")) };
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, bg);
    widgets::highlight(cv, r, radius, 0.08, hover);
    let cy = r.1 + r.3 / 2.0;
    let mut x = r.0 + 12.0;
    if let Some(draw) = icon {
        draw(cv, x + ICON / 2.0, cy, ICON, fg);
        x += ICON + 5.0;
    }
    text.draw(cv, label, x.round(), (cy + SIZE * 0.36).round(), SIZE, Weight::Medium, fg);
    if let Some(h) = close_hover {
        let c = chip_close_rect(r);
        widgets::icon_button(cv, c.0 + c.2 / 2.0, cy, c.2, h);
        icons::close(cv, c.0 + c.2 / 2.0, cy, 16.0, th.color("palette.muted"));
    }
}

/// Places items of `widths` left to right from (x, y), wrapping inside `max_w`,
/// rows `h` high and `gap` apart. Writes each rectangle to `out` (cleared first,
/// its buffer kept) and returns the bottom of the last row (`y` when empty).
pub fn flow(widths: impl IntoIterator<Item = f32>, x: f32, y: f32, max_w: f32, h: f32, gap: f32, out: &mut Vec<R>) -> f32 {
    out.clear();
    let (mut cx, mut cy) = (x, y);
    for w in widths {
        let w = w.min(max_w);
        if cx > x && cx + w > x + max_w {
            cx = x;
            cy += h + gap;
        }
        out.push((cx, cy, w, h));
        cx += w + gap;
    }
    if out.is_empty() {
        y
    } else {
        cy + h
    }
}

/// The hover layer of a row.
pub fn row_hover(cv: &mut Canvas, r: R, hover: f32) {
    widgets::highlight(cv, r, 8.0, 0.06, hover);
}

/// The background of a selected row (`control.row_selected`).
pub fn selected_fill() -> Color {
    theme::current().color("control.row_selected")
}

/// Where the icon's center sits in a [`nav_row`], from the row's left edge.
pub const NAV_ICON_X: f32 = 19.0;
/// Where the label of a [`nav_row`] starts, from the row's left edge.
pub const NAV_LABEL_X: f32 = 38.0;

/// A navigation row in `r`: the selection or hover background, then `label`
/// (already fitted to the room) and `badge` at the right (none when empty).
/// Returns the label color, for the icon the caller draws at [`NAV_ICON_X`].
#[allow(clippy::too_many_arguments)]
pub fn nav_row(cv: &mut Canvas, text: &mut Text, r: R, label: &str, badge_text: &str, tone: Tone, active: bool, hover: f32) -> Color {
    let th = theme::current();
    let radius = th.num("style.control_radius").min(r.3 / 2.0);
    if active {
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("control.row_selected"));
    } else {
        widgets::highlight(cv, r, radius, 0.07, hover);
    }
    let fg = if active || hover > 0.5 { th.color("palette.text") } else { th.color("palette.muted") };
    let cy = r.1 + r.3 / 2.0;
    text.draw(cv, label, r.0 + NAV_LABEL_X, (cy + 13.5 * 0.36).round(), 13.5, Weight::Medium, fg);
    if !badge_text.is_empty() {
        badge(cv, text, r.0 + r.2 - 8.0, cy, badge_text, tone);
    }
    fg
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flow_wraps_rows() {
        let mut out = Vec::new();
        let bottom = flow([40.0, 40.0, 40.0, 200.0], 10.0, 5.0, 100.0, 30.0, 6.0, &mut out);
        assert_eq!(out[0], (10.0, 5.0, 40.0, 30.0));
        assert_eq!(out[1], (56.0, 5.0, 40.0, 30.0));
        // The third does not fit beside them: a new row.
        assert_eq!(out[2], (10.0, 41.0, 40.0, 30.0));
        // Wider than a row: cut to the row, alone on its own.
        assert_eq!(out[3], (10.0, 77.0, 100.0, 30.0));
        assert_eq!(bottom, 107.0);
        assert_eq!(flow([], 0.0, 9.0, 100.0, 30.0, 6.0, &mut out), 9.0);
        assert!(out.is_empty());
    }
}
