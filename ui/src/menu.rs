//! A select control and its drop-down menu. LiteAura: `menu.js` (`menuSurface`,
//! `menuItem`) and `selectControl` of `field.js`.
//!
//! [`select_button`] draws the closed control (the chosen value; the caller draws
//! the chevron where it says); [`Menu`] is the list that opens from it, placed
//! below the control (above when there is no room) and kept inside the window.
//! The app owns the menu, hands it pointer positions and paints it last, over
//! everything.
//!
//! ```ignore
//! let (cx, cy) = menu::select_button(cv, &mut text, r, &label, hover, open);
//! icons::chevron_down(cv, cx, cy, 16.0, muted);
//! // on click:
//! let m = Menu::open(&text, &names, Some(chosen), r, (win_w, win_h));
//! // over everything:
//! m.paint(cv, &mut text, |i| fx.get(i), |cv, x, y| icons::check(cv, x, y, 16.0, accent));
//! ```

use crate::canvas::{fill_rrect, Canvas};
use crate::geom::{inside, R};
use crate::overlay;
use crate::text::{cut_with, Metrics, Text, Weight};
use crate::theme;
use crate::widgets;

/// Height of a menu row.
pub const ROW_H: f32 = 32.0;
const PAD: f32 = 6.0;
const MAX_ROWS: usize = 9;

/// The closed control in `r`: the field look with `label` (fitted by the caller).
/// Returns the center of the chevron's place, at the right.
pub fn select_button(cv: &mut Canvas, text: &mut Text, r: R, label: &str, hover: f32, open: bool) -> (f32, f32) {
    let th = theme::current();
    let radius = th.num("style.control_radius").min(r.3 / 2.0);
    let border = th.color(if open { "control.field_focus" } else { "control.field_border" });
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, border);
    fill_rrect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, (radius - 1.0).max(0.0), th.color("control.field"));
    widgets::highlight(cv, r, radius, 0.05, hover);
    text.draw(cv, label, r.0 + 10.0, (r.1 + r.3 / 2.0 + 13.5 * 0.36).round(), 13.5, Weight::Regular, th.color("palette.text"));
    (r.0 + r.2 - 16.0, r.1 + r.3 / 2.0)
}

/// A drop-down list of choices.
#[derive(Clone, Debug)]
pub struct Menu {
    /// The labels, fitted to the menu's width.
    pub items: Vec<String>,
    pub selected: Option<usize>,
    /// The card.
    pub rect: R,
    /// First row shown (a long menu scrolls by rows).
    pub first: usize,
}

impl Menu {
    /// A menu for `items` under (or over) `anchor`, inside a window of `bounds`
    /// (`text` measures the labels). A long menu shows nine rows, scrolled so the
    /// selected one shows.
    pub fn open(text: &impl Metrics, items: &[String], selected: Option<usize>, anchor: R, bounds: (f32, f32)) -> Menu {
        let widest = items.iter().map(|s| text.width(s, 13.5, Weight::Regular)).fold(0.0, f32::max);
        let w = (widest + 44.0).max(anchor.2).min(bounds.0 - 16.0);
        let rows = items.len().min(MAX_ROWS);
        let h = rows as f32 * ROW_H + 2.0 * PAD;
        let rect = overlay::popover(anchor, w, h, bounds);
        let fitted = items
            .iter()
            .map(|s| match cut_with(text, s, 13.5, Weight::Regular, w - 44.0) {
                None => s.clone(),
                Some(i) => format!("{}…", &s[..i]),
            })
            .collect();
        let first = selected.map(|s| s.saturating_sub(MAX_ROWS - 1)).unwrap_or(0).min(items.len().saturating_sub(rows));
        Menu { items: fitted, selected, rect, first }
    }

    fn rows(&self) -> usize {
        self.items.len().min(MAX_ROWS)
    }

    /// The rectangle of item `i`, when it shows.
    pub fn row_rect(&self, i: usize) -> Option<R> {
        if i < self.first || i >= self.first + self.rows() {
            return None;
        }
        let r = self.rect;
        Some((r.0 + PAD, r.1 + PAD + (i - self.first) as f32 * ROW_H, r.2 - 2.0 * PAD, ROW_H))
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        inside(self.rect, x, y)
    }

    /// Scrolls a long menu by whole rows; true when it moved.
    pub fn scroll(&mut self, dy: f32) -> bool {
        let max = self.items.len().saturating_sub(self.rows());
        let to = if dy > 0.0 { (self.first + 1).min(max) } else { self.first.saturating_sub(1) };
        let moved = to != self.first;
        self.first = to;
        moved
    }

    /// Paints the menu; `mark(cv, cx, cy)` draws the check of the chosen item.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, hover: impl Fn(usize) -> f32, mut mark: impl FnMut(&mut Canvas, f32, f32)) {
        let th = theme::current();
        let r = self.rect;
        widgets::card(cv, r, th.num("style.control_radius") + 2.0, th.color("palette.panel"));
        let fg = th.color("palette.text");
        for i in self.first..self.first + self.rows() {
            let Some(rr) = self.row_rect(i) else { continue };
            widgets::highlight(cv, rr, th.num("style.control_radius") - 2.0, 0.09, hover(i));
            let base = (rr.1 + rr.3 / 2.0 + 13.5 * 0.36).round();
            text.draw(cv, &self.items[i], rr.0 + 10.0, base, 13.5, Weight::Regular, fg);
            if self.selected == Some(i) {
                mark(cv, rr.0 + rr.2 - 16.0, rr.1 + rr.3 / 2.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character is 10 px wide.
    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            10.0
        }
    }

    fn items(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("item {i}")).collect()
    }

    #[test]
    fn opens_below_or_above_inside_the_window() {
        let anchor = (100.0, 50.0, 120.0, 30.0);
        let m = Menu::open(&Fixed, &items(3), None, anchor, (800.0, 600.0));
        // Below the anchor, as wide as the anchor at least.
        assert_eq!(m.rect, (100.0, 84.0, 120.0, 3.0 * ROW_H + 2.0 * PAD));
        // No room below: above it.
        let low = (100.0, 500.0, 120.0, 30.0);
        let m = Menu::open(&Fixed, &items(3), None, low, (800.0, 600.0));
        assert_eq!(m.rect.1, 500.0 - m.rect.3 - 4.0);
        // Near the right edge: pulled back inside.
        let right = (760.0, 50.0, 120.0, 30.0);
        let m = Menu::open(&Fixed, &items(3), None, right, (800.0, 600.0));
        assert_eq!(m.rect.0, 800.0 - m.rect.2 - 8.0);
    }

    #[test]
    fn long_menus_scroll_by_rows() {
        let mut m = Menu::open(&Fixed, &items(20), Some(15), (0.0, 0.0, 100.0, 30.0), (800.0, 600.0));
        // The selected row shows: the last of the nine.
        assert_eq!(m.first, 7);
        assert!(m.row_rect(15).is_some());
        assert!(m.row_rect(6).is_none());
        assert!(m.scroll(1.0));
        assert_eq!(m.first, 8);
        for _ in 0..20 {
            m.scroll(1.0);
        }
        assert_eq!(m.first, 11);
        assert!(!m.scroll(1.0));
        assert!(m.scroll(-1.0));
        assert_eq!(m.first, 10);
    }

    #[test]
    fn labels_are_fitted() {
        let long = vec!["a".repeat(100)];
        let m = Menu::open(&Fixed, &long, None, (0.0, 0.0, 100.0, 30.0), (300.0, 600.0));
        // 284 px wide, 240 for the label: 23 characters and the ellipsis.
        assert_eq!(m.rect.2, 284.0);
        assert_eq!(m.items[0].chars().count(), 24);
        assert!(m.items[0].ends_with('…'));
    }
}
