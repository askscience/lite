//! The search bar (LiteAura: `searchBar`): a field with a magnifier at the start
//! and, while it holds text, a clear button at the end. At rest it is a soft plate
//! (`control.search`, `control.search_hover` under the pointer); focused it takes the
//! field color and an accent ring.
//!
//! ```ignore
//! let parts = field::search_bar(cv, &mut text, r, &search, "Search contacts", hover, clear_hover);
//! // hits: the whole pill focuses the field; parts.clear empties it
//! search.click(&text, parts.field, x, 13.5);   // a press on the text
//! ```


use super::{TextField, INSET};
use crate::button::IconButton;
use crate::access::{self, Info, Role};
use crate::canvas::{fill_rrect, Canvas};
use crate::color::mix;
use crate::geom::R;
use crate::icons;
use crate::text::{Text, Weight};
use crate::theme;

/// Height of a search bar in a row of window controls (LiteAura: 34 px).
pub const SEARCH_H: f32 = 34.0;
/// Text size of the search field.
const SIZE: f32 = 13.5;
/// Where the magnifier's middle and the text are, from the left edge.
const GLASS: f32 = 23.0;
const TEXT: f32 = 41.0;
/// The clear button's side.
const CLEAR: f32 = 28.0;

/// Where the parts of a search bar in `r` are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SearchParts {
    /// The rectangle to hand to [`TextField::click`] and
    /// [`TextField::paint_bare`] (its text starts [`super::INSET`] px in).
    pub field: R,
    /// The clear button, while there is text.
    pub clear: Option<R>,
}

/// The parts of a search bar laid out in `r`, with or without text.
pub fn search_parts(r: R, has_text: bool) -> SearchParts {
    let text_x = r.0 + TEXT;
    let clear = has_text.then(|| (r.0 + r.2 - 3.0 - CLEAR, r.1 + (r.3 - CLEAR) / 2.0, CLEAR, CLEAR));
    let end = match clear {
        Some(c) => c.0 + INSET,
        None => r.0 + r.2 - 12.0 + INSET,
    };
    let x = text_x - INSET;
    SearchParts { field: (x, r.1, (end - x).max(20.0), r.3), clear }
}

/// The pill of a search bar and its magnifier, for one with another field inside
/// ([`search_parts`] says where).
pub fn search_ground(cv: &mut Canvas, r: R, focused: bool, hover: f32) {
    let th = theme::current();
    let radius = super::radius(r.3);
    if focused {
        super::frame(cv, r, radius, true);
    } else {
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, mix(th.color("control.search"), th.color("control.search_hover"), hover));
    }
    let icon = if focused { th.color("palette.text") } else { th.color("palette.muted") };
    icons::search(cv, r.0 + GLASS, r.1 + r.3 / 2.0, 16.0, icon);
}

/// Paints the search bar `f` in `r`, `placeholder` while empty. `hover` is the
/// pill's hover and `clear_hover` the clear button's (0 to 1). Returns its parts.
#[allow(clippy::too_many_arguments)]
pub fn search_bar(cv: &mut Canvas, text: &mut Text, r: R, f: &TextField, placeholder: &str, hover: f32, clear_hover: f32) -> SearchParts {
    let parts = search_parts(r, !f.is_empty());
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return parts;
    }
    search_ground(cv, r, f.focused && !access::elsewhere(), hover);
    let th = theme::current();
    // The placeholder ends in an ellipsis inside the pill, never under the clear
    // button or a control beside it (typed text is clipped by the field).
    access::add(cv, r, || Info::new(Role::Field, placeholder).on(f.focused));
    {
        let _parts = access::quiet(cv);
        f.paint_bare(cv, text, parts.field, SIZE, "");
    }
    if f.is_empty() && !placeholder.is_empty() {
        let fr = parts.field;
        let base = (fr.1 + fr.3 / 2.0 + SIZE * 0.36).round();
        text.draw_fit(cv, placeholder, fr.0 + INSET, base, SIZE, Weight::Regular, th.color("palette.muted"), (fr.2 - 2.0 * INSET).max(0.0));
    }
    if let Some(c) = parts.clear {
        IconButton::new("ui/close").size(16.0).color(th.color("palette.muted")).paint(cv, c, clear_hover);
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
        // The text starts after the magnifier.
        assert!((empty.field.0 + INSET - (100.0 + TEXT)).abs() < 1e-3);
        // and ends 12 px before the pill's end.
        assert!((empty.field.0 + empty.field.2 - INSET - (340.0 - 12.0)).abs() < 1e-3);
        let full = search_parts(r, true);
        let c = full.clear.unwrap();
        assert_eq!(c, (340.0 - 3.0 - CLEAR, 10.0 + (SEARCH_H - CLEAR) / 2.0, CLEAR, CLEAR));
        assert!(full.field.0 + full.field.2 - INSET <= c.0 + 0.01);
    }
}
