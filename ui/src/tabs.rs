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

use crate::access::{self, Info, Role};
use crate::canvas::{fill_rrect, Canvas};
use crate::geom::R;
use crate::icons::IconFn;
use crate::text::{Metrics, Text, Weight};
use crate::theme;
use crate::widgets::{self, segment_cell, segment_ground};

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
    let at = segment_ground(cv, &th, r, tabs.len(), selected, |i| rect(r, tabs.len(), i));
    for (i, tab) in tabs.iter().enumerate() {
        let sr = rect(r, tabs.len(), i);
        access::add(cv, sr, || Info::new(Role::Choice, tab.label).on(i == selected));
        let fg = segment_cell(cv, &th, sr, i, i == selected, at, hover(i));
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

/// A section of an app in its header (LiteAura's Music and Videos): a pill with
/// its icon by name and `label`, the icon alone when `label` is empty.
#[allow(clippy::too_many_arguments)]
pub fn section(cv: &mut Canvas, text: &mut Text, r: R, icon: &str, label: &str, selected: bool, hover: f32) {
    access::add(cv, r, || Info::new(Role::Choice, label).icon(icon).on(selected));
    let th = theme::current();
    let radius = r.3 / 2.0;
    if selected {
        crate::motion::chosen(cv, r);
        fill_rrect(cv, r.0, r.1, r.2, r.3, radius, crate::data::selected_fill());
    } else {
        widgets::highlight(cv, r, radius, 0.07, hover);
    }
    let ink = th.color(if selected { "palette.accent" } else { "palette.muted" });
    let cy = r.1 + r.3 / 2.0;
    if label.is_empty() {
        crate::icon::draw(cv, icon, r.0 + r.2 / 2.0, cy, ICON + 2.0, ink);
        return;
    }
    crate::icon::draw(cv, icon, r.0 + 19.0, cy, ICON, ink);
    let fg = th.color(if selected { "palette.text" } else { "palette.muted" });
    text.draw(cv, label, r.0 + 34.0, (cy + 13.5 * 0.36).round(), 13.5, Weight::Medium, fg);
}

// ---------- Document tabs ----------

/// The strip of a window holding several documents (LiteAura's `tabStrip` and
/// `tab`, as in Terminal and Editor): flat mono capitals, the active tab a
/// pill, a close button on the active and the hovered tab, a dot before an
/// unsaved document's name, and a + after the last tab. It is meant as the
/// window's top bar ([`STRIP_H`] tall).
///
/// ```ignore
/// strip.layout(&text, (8.0, 0.0, w - 60.0, tabs::STRIP_H), names.iter().map(|n| (n.as_str(), dirty)), active, true);
/// strip.paint(cv, &mut text, active, |part| fx.get(part));
/// match strip.hit(x, y) { Some(StripHit::Close(i)) => close(i), Some(StripHit::Tab(i)) => select(i), Some(StripHit::Add) => new(), None => {} }
/// ```
pub const STRIP_H: f32 = 34.0;
const TAB_H: f32 = 24.0;
const TAB_SIZE: f32 = 10.5;
const TAB_SPACING: f32 = 0.63;
const TAB_MAX: f32 = 200.0;
const TAB_MIN: f32 = 64.0;
const CLOSE: f32 = 18.0;
const DOT: f32 = 6.0;
const ADD: f32 = 28.0;

/// A part of the strip under the pointer.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum StripHit {
    Tab(usize),
    Close(usize),
    Add,
}

/// One laid out tab.
#[derive(Clone, Debug, Default)]
pub struct StripTab {
    /// The label in capitals.
    pub label: String,
    pub dirty: bool,
    pub rect: R,
    pub close: R,
    /// The room for the label.
    label_w: f32,
}

/// The laid out strip; keep it in the app and lay it out again when the tabs
/// or the width change.
#[derive(Clone, Debug, Default)]
pub struct Strip {
    pub tabs: Vec<StripTab>,
    pub add: Option<R>,
    /// The first tab shown when they do not all fit.
    pub first: usize,
    area: R,
}

fn spaced_width(text: &impl Metrics, s: &str) -> f32 {
    crate::emoji::pieces(s).map(|c| text.piece(c.1, TAB_SIZE, Weight::Mono) + TAB_SPACING).sum::<f32>() - if s.is_empty() { 0.0 } else { TAB_SPACING }
}

impl Strip {
    /// Lays out `labels` (name, unsaved) in `r`: tabs shrink to fit, and when
    /// they still do not, the strip starts late enough to show `active`.
    pub fn layout<'a>(&mut self, text: &impl Metrics, r: R, labels: impl Iterator<Item = (&'a str, bool)>, active: usize, add: bool) {
        self.area = r;
        let mut tabs: Vec<StripTab> = labels.map(|(l, dirty)| StripTab { label: l.to_uppercase(), dirty, ..StripTab::default() }).collect();
        let pad = 10.0 + 2.0 + CLOSE;
        let natural: Vec<f32> = tabs
            .iter()
            .map(|t| (pad + spaced_width(text, &t.label).min(160.0) + if t.dirty { DOT + 6.0 } else { 0.0 }).ceil().min(TAB_MAX))
            .collect();
        let room = r.2 - if add { ADD + 4.0 } else { 0.0 };
        let gap = 2.0;
        let n = tabs.len();
        let total: f32 = natural.iter().sum::<f32>() + gap * n.saturating_sub(1) as f32;
        // Shrink the widest first, down to TAB_MIN.
        let mut widths = natural.clone();
        if total > room && n > 0 {
            let mut lo = TAB_MIN;
            let mut hi = TAB_MAX;
            for _ in 0..24 {
                let mid = (lo + hi) / 2.0;
                let t: f32 = natural.iter().map(|w| w.min(mid)).sum::<f32>() + gap * (n - 1) as f32;
                if t > room {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            for w in widths.iter_mut() {
                *w = w.min(lo).max(TAB_MIN.min(*w));
            }
        }
        // Which tabs show: all, or a run holding the active one.
        let fits = |from: usize, to: usize| widths[from..to].iter().sum::<f32>() + gap * (to - from).saturating_sub(1) as f32 <= room;
        let mut first = self.first.min(n.saturating_sub(1));
        if fits(0, n) {
            first = 0;
        } else {
            if active < first {
                first = active;
            }
            while first < active && !fits(first, active + 1) {
                first += 1;
            }
        }
        self.first = first;
        let mut x = r.0;
        let cy = r.1 + r.3 / 2.0;
        for (i, t) in tabs.iter_mut().enumerate() {
            if i < first || x + widths[i] > r.0 + room + 0.5 {
                t.rect = (0.0, 0.0, 0.0, 0.0);
                t.close = t.rect;
                continue;
            }
            let w = widths[i].round();
            t.rect = (x.round(), (cy - TAB_H / 2.0).round(), w, TAB_H);
            t.close = (x + w - 3.0 - CLOSE, (cy - CLOSE / 2.0).round(), CLOSE, CLOSE);
            t.label_w = w - pad - if t.dirty { DOT + 6.0 } else { 0.0 };
            x += w + gap;
        }
        self.add = add.then(|| ((x + 2.0).round(), (cy - ADD / 2.0).round(), ADD, ADD));
        self.tabs = tabs;
    }

    /// The part at (x, y).
    pub fn hit(&self, x: f32, y: f32) -> Option<StripHit> {
        let inside = |r: R| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3;
        if self.add.is_some_and(inside) {
            return Some(StripHit::Add);
        }
        for (i, t) in self.tabs.iter().enumerate() {
            if t.rect.2 > 0.0 && inside(t.rect) {
                return Some(if inside(t.close) { StripHit::Close(i) } else { StripHit::Tab(i) });
            }
        }
        None
    }

    /// Every part with its rectangle (hit areas, repaint areas).
    pub fn parts(&self) -> Vec<(R, StripHit)> {
        let mut v = Vec::with_capacity(self.tabs.len() * 2 + 1);
        for (i, t) in self.tabs.iter().enumerate() {
            if t.rect.2 > 0.0 {
                v.push((t.rect, StripHit::Tab(i)));
                v.push((t.close, StripHit::Close(i)));
            }
        }
        if let Some(a) = self.add {
            v.push((a, StripHit::Add));
        }
        v
    }

    /// Paints the strip; `hover(part)` goes from 0 to 1.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, active: usize, hover: impl Fn(StripHit) -> f32) {
        let r = self.area;
        if !cv.visible(r.0, r.1, r.2 + ADD + 8.0, r.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        for (i, t) in self.tabs.iter().enumerate() {
            let tr = t.rect;
            if tr.2 <= 0.0 || !cv.visible(tr.0, tr.1, tr.2, tr.3) {
                continue;
            }
            let on = i == active;
            access::add(cv, tr, || Info::new(Role::Choice, &t.label).on(on));
            if on {
                access::add(cv, t.close, || Info::button("").icon("ui/close"));
            }
            let h = hover(StripHit::Tab(i)).max(hover(StripHit::Close(i)));
            if on {
                crate::motion::chosen(cv, tr);
                fill_rrect(cv, tr.0, tr.1, tr.2, tr.3, tr.3 / 2.0, th.color("control.button_secondary"));
            }
            let color = if on { fg } else { crate::color::mix(muted, fg, h) };
            let mut x = tr.0 + 10.0;
            let cy = tr.1 + tr.3 / 2.0;
            if t.dirty {
                crate::canvas::fill_circle(cv, x + DOT / 2.0, cy, DOT / 2.0, accent);
                x += DOT + 6.0;
            }
            // The label, cut with an ellipsis, letter-spaced like LiteAura's.
            let base = (cy + TAB_SIZE * 0.36).round();
            let ell = '\u{2026}';
            let full = spaced_width(text, &t.label);
            let max = t.label_w.max(0.0);
            let mut pen = x;
            let limit = if full > max + 1.0 { max - text.advance(ell, TAB_SIZE, Weight::Mono) } else { f32::MAX };
            let mut buf = [0u8; 4];
            for (_, c) in crate::emoji::pieces(&t.label) {
                let a = text.piece(c, TAB_SIZE, Weight::Mono);
                if pen + a - x > limit {
                    text.draw(cv, ell.encode_utf8(&mut buf), pen, base, TAB_SIZE, Weight::Mono, color);
                    break;
                }
                text.draw(cv, c, pen, base, TAB_SIZE, Weight::Mono, color);
                pen += a + TAB_SPACING;
            }
            // The close button: on the active tab and on hover.
            let ch = hover(StripHit::Close(i));
            let shown = if on { 0.6 } else { 0.6 * h };
            if !on && ch <= 0.01 && shown <= 0.01 {
                continue;
            }
            {
                let _q = access::quiet(cv);
                let c = t.close;
                crate::widgets::highlight(cv, c, CLOSE / 2.0, 0.12, ch);
                let alpha = shown + (1.0 - shown) * ch;
                crate::icon::draw(cv, "ui/close", c.0 + CLOSE / 2.0, c.1 + CLOSE / 2.0, 12.0, crate::color::fade(color, alpha));
            }
        }
        if let Some(a) = self.add {
            crate::button::tool_button(cv, a.0 + a.2 / 2.0, a.1 + a.3 / 2.0, a.2, crate::icons::plus, muted, hover(StripHit::Add));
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

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _c: char, _size: f32, _w: Weight) -> f32 {
            7.0
        }
    }

    #[test]
    fn document_strip_fits_and_scrolls() {
        let mut s = Strip::default();
        let names = ["main.rs", "lib.rs", "notes.md"];
        s.layout(&Fixed, (8.0, 0.0, 600.0, STRIP_H), names.iter().map(|n| (*n, false)), 0, true);
        assert!(s.tabs.iter().all(|t| t.rect.2 > 0.0));
        assert_eq!(s.tabs[0].label, "MAIN.RS");
        let t = &s.tabs[1];
        assert_eq!(s.hit(t.rect.0 + 4.0, t.rect.1 + 4.0), Some(StripHit::Tab(1)));
        assert_eq!(s.hit(t.close.0 + 2.0, t.close.1 + 2.0), Some(StripHit::Close(1)));
        let a = s.add.unwrap();
        assert_eq!(s.hit(a.0 + 2.0, a.1 + 2.0), Some(StripHit::Add));
        // Thirty tabs in 300 px: they shrink, then a run around the active one shows.
        let many: Vec<String> = (0..30).map(|i| format!("file-{i}.txt")).collect();
        s.layout(&Fixed, (0.0, 0.0, 300.0, STRIP_H), many.iter().map(|n| (n.as_str(), i_dirty(n))), 25, true);
        assert!(s.tabs[25].rect.2 >= 60.0);
        assert!(s.tabs[0].rect.2 == 0.0);
        assert!(s.first <= 25);
    }

    fn i_dirty(n: &str) -> bool {
        n.ends_with("3.txt")
    }
}
