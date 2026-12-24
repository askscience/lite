//! What lies over a window's content: the veil that dims it under a dialog, and
//! the placement of a popover (a menu, a calendar) next to the control that opened
//! it. LiteAura: `overlay.js` and `popover.js`.
//!
//! ```ignore
//! overlay::veil(cv, (0.0, 0.0, w, h));
//! let r = overlay::popover(field_rect, 260.0, 300.0, (w, h)); // under the field, or over it
//! let m = Modal::place((w, h), true, content_h);              // a modal card, its body scrolls
//! let s = Sheet::place((w, h), content_h);                    // narrow windows: a bottom sheet
//! m.paint(cv, &mut text, (w, h), "Edit event", close_hover);
//! ```

use crate::canvas::{fill_rect, Canvas};
use crate::geom::R;
use crate::text::{Text, Weight};
use crate::theme;
use crate::widgets;

/// A translucent layer over `r` (`control.backdrop`) that dims what is under a
/// dialog.
pub fn veil(cv: &mut Canvas, r: R) {
    crate::access::veil(cv);
    crate::motion::next(crate::motion::Kind::Dialog);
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

/// The corners of a dialog, a sheet or a popover at the normal `style.radius`.
pub const DIALOG_R: f32 = 15.0;

// ---------- Modal ----------

/// Text size of a modal's title (LiteAura `ui-title--lg`).
pub const MODAL_TITLE: f32 = 19.0;
const MODAL_HEAD: f32 = 34.0;
const MODAL_GAP: f32 = 20.0;

/// A modal card over a window (LiteAura `modal`): centered, 430 px wide or 560
/// wide, as tall as its content up to the window less 20 px around (720 at most);
/// a title with a close button; the body under it scrolls when it is longer.
/// The app paints the body's content inside [`Modal::body`], clipped, and keeps
/// its scroll.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Modal {
    pub card: R,
    /// The close button (a round icon button).
    pub close: R,
    /// Where the title's baseline starts.
    pub title: (f32, f32),
    /// The body's viewport.
    pub body: R,
}

impl Modal {
    /// Padding inside the card: LiteAura's 28 x 26, less in a narrow window.
    pub fn padding(win_w: f32) -> (f32, f32) {
        if win_w <= 480.0 {
            (18.0, 18.0)
        } else {
            (26.0, 26.0)
        }
    }

    /// The width a modal's body gets in a window of `win_w`.
    pub fn body_width(win_w: f32, wide: bool) -> f32 {
        let (px, _) = Self::padding(win_w);
        Self::card_width(win_w, wide) - 2.0 * px
    }

    fn card_width(win_w: f32, wide: bool) -> f32 {
        (if wide { 560.0_f32 } else { 430.0 }).min(win_w - 24.0).max(0.0).round()
    }

    /// Places a modal whose body content is `content_h` tall.
    pub fn place(win: (f32, f32), wide: bool, content_h: f32) -> Modal {
        let (px, py) = Self::padding(win.0);
        let w = Self::card_width(win.0, wide);
        let max_h = (win.1 - 24.0).clamp(0.0, 720.0);
        let h = (py + MODAL_HEAD + MODAL_GAP + content_h + py).min(max_h).round();
        let card = (((win.0 - w) / 2.0).round(), ((win.1 - h) / 2.0).round(), w, h);
        let body_top = card.1 + py + MODAL_HEAD + MODAL_GAP;
        Modal {
            card,
            close: (card.0 + w - px - 32.0 + 6.0, card.1 + py + 1.0, 32.0, 32.0),
            title: (card.0 + px, (card.1 + py + MODAL_HEAD / 2.0 + MODAL_TITLE * 0.36).round()),
            body: (card.0 + px, body_top, w - 2.0 * px, (card.1 + h - py - body_top).max(0.0)),
        }
    }

    /// Paints the veil over the window, the card, the title and the close button
    /// (`close_hover` 0..=1). The app paints the body after it.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, win: (f32, f32), title: &str, close_hover: f32) {
        veil(cv, (0.0, 0.0, win.0, win.1));
        let th = theme::current();
        widgets::card(cv, self.card, th.round(DIALOG_R), th.color("palette.tone"));
        let room = self.close.0 - 8.0 - self.title.0;
        text.draw_fit(cv, title, self.title.0, self.title.1, MODAL_TITLE, Weight::Bold, th.color("palette.text"), room);
        crate::button::IconButton::new("ui/close").size(16.0).color(th.color("palette.muted")).paint(cv, self.close, close_hover);
    }
}

/// A sheet over a narrow window (LiteAura `sheet`): it rises from the bottom
/// edge, full width, as tall as its content up to 82% of the window, its top
/// corners rounded, a grip on top and no title. A press outside it closes it;
/// the body scrolls when it is longer. The app paints the body's content
/// inside [`Sheet::body`], clipped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sheet {
    pub card: R,
    pub grip: R,
    /// The body's viewport.
    pub body: R,
}

/// LiteAura's sheet padding (22 px top and bottom, 20 at the sides) and grip.
const SHEET_PAD: (f32, f32) = (20.0, 22.0);
const GRIP: (f32, f32) = (36.0, 4.0);
const GRIP_GAP: f32 = 16.0;

impl Sheet {
    /// The width a sheet's body gets in a window of `win_w`.
    pub fn body_width(win_w: f32) -> f32 {
        (win_w - 2.0 * SHEET_PAD.0).max(0.0)
    }

    /// Places a sheet whose body content is `content_h` tall.
    pub fn place(win: (f32, f32), content_h: f32) -> Sheet {
        let (px, py) = SHEET_PAD;
        let head = py + GRIP.1 + GRIP_GAP;
        let h = (head + content_h + py).min((win.1 * 0.82).floor()).round();
        let card = (0.0, (win.1 - h).round(), win.0, h);
        Sheet {
            card,
            grip: (((win.0 - GRIP.0) / 2.0).round(), card.1 + py, GRIP.0, GRIP.1),
            body: (px, card.1 + head, Self::body_width(win.0), (h - head - py).max(0.0)),
        }
    }

    /// Paints the veil over the window, the card and its grip. The app paints
    /// the body after it.
    pub fn paint(&self, cv: &mut Canvas, win: (f32, f32)) {
        veil(cv, (0.0, 0.0, win.0, win.1));
        let th = theme::current();
        let radius = th.round(DIALOG_R);
        let c = self.card;
        crate::motion::next(crate::motion::Kind::Sheet);
        // The bottom corners hang below the window: only the top ones show.
        widgets::card(cv, (c.0, c.1, c.2, c.3 + radius), radius, th.color("palette.tone"));
        let g = self.grip;
        crate::canvas::fill_rrect(cv, g.0, g.1, g.2, g.3, g.3 / 2.0, th.color("control.separator"));
    }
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

    #[test]
    fn modal_fits_its_content_and_the_window() {
        let m = Modal::place((800.0, 600.0), true, 100.0);
        assert_eq!(m.card.2, 560.0);
        assert_eq!(m.body.3, 100.0);
        assert_eq!(m.card.0, 120.0);
        // Taller than the window: the body is cut and scrolls.
        let m = Modal::place((360.0, 500.0), false, 900.0);
        assert_eq!(m.card.2, 336.0);
        assert_eq!(m.card.3, 476.0);
        assert!(m.body.1 + m.body.3 <= m.card.1 + m.card.3);
        assert_eq!(Modal::body_width(360.0, false), m.body.2);
    }

    #[test]
    fn sheet_sits_on_the_bottom_edge() {
        let s = Sheet::place((400.0, 600.0), 200.0);
        assert_eq!(s.card.1 + s.card.3, 600.0);
        assert_eq!(s.body.3, 200.0);
        assert_eq!(s.body.2, Sheet::body_width(400.0));
        // Never more than 82% of the window: the body is cut and scrolls.
        let s = Sheet::place((400.0, 600.0), 2000.0);
        assert_eq!(s.card.3, 492.0);
        assert!(s.body.1 + s.body.3 <= 600.0);
    }
}
