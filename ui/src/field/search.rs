//! The search bar (LiteAura: `searchBar`): a pill with a magnifier at the start,
//! a bare one-line field and, while it holds text, a clear button at the end.
//! At rest the pill is a faint plate (`control.search`, `control.search_hover`
//! under the pointer); focused it takes the field color and an accent ring.
//!
//! ```ignore
//! let parts = field::search_bar(cv, &mut text, r, &search, "Search contacts", hover, clear_hover);
//! // hits: the whole pill focuses the field; parts.clear empties it
//! search.click(&text, parts.field, x, 13.5);   // a press on the text
//! ```

use resvg::tiny_skia::{Color, LineCap, PathBuilder, Stroke, Transform};

use super::TextField;
use crate::canvas::{fill_rrect, paint, Canvas};
use crate::color::mix;
use crate::geom::R;
use crate::icons;
use crate::text::{Text, Weight};
use crate::theme;
use crate::widgets;

/// Height of a search bar in a row of window controls (LiteAura: 34 px).
pub const SEARCH_H: f32 = 34.0;
/// Text size of the search field.
const SIZE: f32 = 13.5;
/// The clear button's side.
const CLEAR: f32 = 28.0;

/// Where the parts of a search bar in `r` are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SearchParts {
    /// The rectangle to hand to [`TextField::click`] and
    /// [`TextField::paint_bare`] (its text starts 10 px in).
    pub field: R,
    /// The clear button, while there is text.
    pub clear: Option<R>,
}

/// The parts of a search bar laid out in `r`, with or without text.
pub fn search_parts(r: R, has_text: bool) -> SearchParts {
    let text_x = r.0 + r.3 * 0.9 + 2.0;
    let clear = has_text.then(|| (r.0 + r.2 - 3.0 - CLEAR, r.1 + (r.3 - CLEAR) / 2.0, CLEAR, CLEAR));
    let end = match clear {
        Some(c) => c.0 + 10.0,
        None => r.0 + r.2 - 12.0 + 10.0,
    };
    let x = text_x - 10.0;
    SearchParts { field: (x, r.1, (end - x).max(20.0), r.3), clear }
}

fn magnifier(cv: &mut Canvas, cx: f32, cy: f32, s: f32, color: Color) {
    let r = s * 0.3;
    let (ox, oy) = (cx - s * 0.08, cy - s * 0.08);
    let mut pb = PathBuilder::new();
    pb.push_circle(ox, oy, r);
    pb.move_to(ox + r * 0.72, oy + r * 0.72);
    pb.line_to(cx + s * 0.4, cy + s * 0.4);
    if let Some(path) = pb.finish() {
        let st = Stroke { width: (s * 0.11).max(1.3), line_cap: LineCap::Round, ..Stroke::default() };
        cv.stroke_path(&path, &paint(color), &st, Transform::identity(), None);
    }
}

/// Paints the search bar `f` in `r`, `placeholder` while empty. `hover` is the
/// pill's hover and `clear_hover` the clear button's (0 to 1). Returns its parts.
#[allow(clippy::too_many_arguments)]
pub fn search_bar(cv: &mut Canvas, text: &mut Text, r: R, f: &TextField, placeholder: &str, hover: f32, clear_hover: f32) -> SearchParts {
    let parts = search_parts(r, !f.is_empty());
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return parts;
    }
    let th = theme::current();
    let radius = r.3 / 2.0;
    if f.focused {
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, th.color("control.field_focus"));
        fill_rrect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, radius - 1.0, th.color("control.field"));
    } else {
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, mix(th.color("control.search"), th.color("control.search_hover"), hover));
    }
    let icon = if f.focused { th.color("palette.text") } else { th.color("palette.muted") };
    magnifier(cv, r.0 + r.3 * 0.45 + 2.0, r.1 + r.3 / 2.0, 15.0, icon);
    // The placeholder ends in an ellipsis inside the pill, never under the clear
    // button or a control beside it (typed text is clipped by the field).
    f.paint_bare(cv, text, parts.field, SIZE, "");
    if f.is_empty() && !placeholder.is_empty() {
        let fr = parts.field;
        let base = (fr.1 + fr.3 / 2.0 + SIZE * 0.36).round();
        text.draw_fit(cv, placeholder, fr.0 + 10.0, base, SIZE, Weight::Regular, th.color("palette.faint"), (fr.2 - 18.0).max(0.0));
    }
    if let Some(c) = parts.clear {
        let (cx, cy) = (c.0 + c.2 / 2.0, c.1 + c.3 / 2.0);
        widgets::icon_button(cv, cx, cy, c.2, clear_hover);
        icons::close(cv, cx, cy, 16.0, th.color("palette.muted"));
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_leave_room_for_the_icon_and_the_clear_button() {
        let r = (100.0, 10.0, 240.0, SEARCH_H);
        let empty = search_parts(r, false);
        assert_eq!(empty.clear, None);
        // The text starts after the magnifier (0.9 of the height, plus 2).
        assert!((empty.field.0 + 10.0 - (100.0 + SEARCH_H * 0.9 + 2.0)).abs() < 1e-3);
        // and ends 12 px before the pill's end.
        assert!((empty.field.0 + empty.field.2 - 10.0 - (340.0 - 12.0)).abs() < 1e-3);
        let full = search_parts(r, true);
        let c = full.clear.unwrap();
        assert_eq!(c, (340.0 - 3.0 - CLEAR, 10.0 + (SEARCH_H - CLEAR) / 2.0, CLEAR, CLEAR));
        assert!(full.field.0 + full.field.2 - 10.0 <= c.0 + 0.01);
    }
}
