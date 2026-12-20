//! What lies over a window's content: the veil that dims it under a dialog, and
//! the placement of a popover (a menu, a calendar) next to the control that opened
//! it. LiteAura: `overlay.js` and `popover.js`.
//!
//! ```ignore
//! overlay::veil(cv, (0.0, 0.0, w, h));
//! let r = overlay::popover(field_rect, 260.0, 300.0, (w, h)); // under the field, or over it
//! ```

use crate::canvas::{fill_rect, Canvas};
use crate::geom::R;
use crate::theme;

/// A translucent layer over `r` (`control.backdrop`) that dims what is under a
/// dialog.
pub fn veil(cv: &mut Canvas, r: R) {
    fill_rect(cv, r.0, r.1, r.2, r.3, theme::current().color("control.backdrop"));
}

/// Where a popover `w` x `h` opened from `anchor` goes in a window of `bounds`:
/// 4 px under the anchor, or over it when there is no room below; its left edge
/// on the anchor's, moved left to stay 8 px inside the window.
pub fn popover(anchor: R, w: f32, h: f32, bounds: (f32, f32)) -> R {
    let x = anchor.0.min(bounds.0 - w - 8.0).max(8.0);
    let below = anchor.1 + anchor.3 + 4.0;
    let y = if below + h <= bounds.1 - 8.0 { below } else { (anchor.1 - h - 4.0).max(8.0) };
    (x, y, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popover_stays_inside() {
        let b = (800.0, 600.0);
        assert_eq!(popover((100.0, 50.0, 120.0, 30.0), 200.0, 100.0, b), (100.0, 84.0, 200.0, 100.0));
        // No room below: over the anchor.
        assert_eq!(popover((100.0, 500.0, 120.0, 30.0), 200.0, 100.0, b).1, 396.0);
        // Near the right edge: pulled back inside.
        assert_eq!(popover((700.0, 50.0, 120.0, 30.0), 200.0, 100.0, b).0, 592.0);
        // Taller than the window: kept at the top.
        assert_eq!(popover((100.0, 50.0, 120.0, 30.0), 200.0, 700.0, b).1, 8.0);
    }
}
