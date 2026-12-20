//! A tab strip: equal segments with an icon and a label, the selected one filled
//! with the accent; when the labels do not fit, icons only. It is
//! [`crate::widgets::segmented`] with icons, and shares its look.
//!
//! ```ignore
//! let tabs = [Tab { label: "Alarms", icon: my_icons::alarm }, Tab { label: "Timers", icon: my_icons::timer }];
//! let labels = tabs::labels_fit(&text, r, &tabs); // at layout
//! tabs::paint(cv, &mut text, r, &tabs, selected, labels, |i| fx.get(i));
//! let hit = tabs::rect(r, tabs.len(), i);
//! ```

use crate::canvas::{fill_rrect, Canvas};
use crate::geom::R;
use crate::icons::IconFn;
use crate::text::{Text, Weight};
use crate::theme;
use crate::widgets::segment_cell;

/// One tab: its label and icon.
#[derive(Clone, Copy, Debug)]
pub struct Tab<'a> {
    pub label: &'a str,
    pub icon: IconFn,
}

const SIZE: f32 = 13.0;
const ICON: f32 = 16.0;

/// Segment `i` of `n` in `r`, on whole pixels.
pub fn rect(r: R, n: usize, i: usize) -> R {
    let w = r.2 / n.max(1) as f32;
    ((r.0 + i as f32 * w).round(), r.1, w.round(), r.3)
}

/// Whether every label fits beside its icon in a strip `r`.
pub fn labels_fit(text: &Text, r: R, tabs: &[Tab]) -> bool {
    let w = r.2 / tabs.len().max(1) as f32;
    tabs.iter().all(|t| text.width(t.label, SIZE, Weight::Medium) + ICON + 6.0 + 16.0 <= w)
}

/// Whether the strip shows its labels: never in a compact window (LiteAura's
/// rule for a segmented control with icons), else when they fit.
pub fn labels_shown(text: &Text, r: R, tabs: &[Tab], compact: bool) -> bool {
    !compact && labels_fit(text, r, tabs)
}

/// Paints the strip in `r` (a pill), `selected` filled; with `labels` false, icons
/// only. `hover(i)` goes from 0 to 1.
pub fn paint(cv: &mut Canvas, text: &mut Text, r: R, tabs: &[Tab], selected: usize, labels: bool, hover: impl Fn(usize) -> f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    fill_rrect(cv, r.0, r.1, r.2, r.3, r.3 / 2.0, th.color("control.segment"));
    for (i, tab) in tabs.iter().enumerate() {
        let sr = rect(r, tabs.len(), i);
        let fg = segment_cell(cv, &th, sr, i == selected, hover(i));
        let cy = sr.1 + sr.3 / 2.0;
        if labels {
            let lw = text.width(tab.label, SIZE, Weight::Medium);
            let x = (sr.0 + (sr.2 - lw - ICON - 6.0) / 2.0).round();
            (tab.icon)(cv, x + ICON / 2.0, cy, ICON, fg);
            text.draw(cv, tab.label, x + ICON + 6.0, (cy + SIZE * 0.36).round(), SIZE, Weight::Medium, fg);
        } else {
            (tab.icon)(cv, sr.0 + sr.2 / 2.0, cy, ICON + 2.0, fg);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_cover_the_strip() {
        let r = (10.0, 0.0, 301.0, 36.0);
        assert_eq!(rect(r, 4, 0), (10.0, 0.0, 75.0, 36.0));
        assert_eq!(rect(r, 4, 3).0, 236.0);
        assert_eq!(rect(r, 0, 0).2, 301.0);
    }
}
