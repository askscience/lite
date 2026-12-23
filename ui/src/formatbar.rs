//! A formatting row (LiteAura's `.word-format`, `.calc-format`): toggles, value
//! boxes (style, font, size), color tools and buttons in groups, on one line. What
//! does not fit folds from the end into a small panel under a More button, whole
//! groups at a time, so a narrow window keeps every tool.
//!
//! The bar keeps its rectangles between layouts; the app builds the items anew
//! (their labels and states) for each layout and paint.

use resvg::tiny_skia::Color;

use crate::access::{self, Info, Role};
use crate::canvas::{fill_rect, fill_rrect, Canvas};
use crate::color::fade;
use crate::icons::{self, IconFn};
use crate::text::{Metrics, Text, Weight};
use crate::{button, inside, overlay, theme, widgets, R};

/// The row's height; tools are [`TOOL`] square, boxes [`TOOL`] high.
pub const HEIGHT: f32 = 40.0;
pub const TOOL: f32 = 30.0;
const GAP: f32 = 2.0;
const GROUP: f32 = 11.0;
const PAD: f32 = 8.0;
const PANEL_W: f32 = 300.0;
const BOX_TEXT: f32 = 13.0;

#[derive(Clone, Copy)]
pub enum Kind<'a> {
    Tool(IconFn),
    /// A value with a chevron, `w` wide.
    Select { value: &'a str, w: f32 },
    /// A tool with a color line under its icon (`None`: automatic).
    Swatch(IconFn, Option<Color>),
}

#[derive(Clone, Copy)]
pub struct Item<'a, K> {
    pub id: K,
    pub kind: Kind<'a>,
    pub active: bool,
    pub disabled: bool,
    /// The first of a group: a line before it.
    pub group: bool,
}

impl<'a, K> Item<'a, K> {
    pub fn tool(id: K, icon: IconFn) -> Item<'a, K> {
        Item { id, kind: Kind::Tool(icon), active: false, disabled: false, group: false }
    }
    pub fn select(id: K, value: &'a str, w: f32) -> Item<'a, K> {
        Item { id, kind: Kind::Select { value, w }, active: false, disabled: false, group: false }
    }
    pub fn swatch(id: K, icon: IconFn, color: Option<Color>) -> Item<'a, K> {
        Item { id, kind: Kind::Swatch(icon, color), active: false, disabled: false, group: false }
    }
    pub fn active(self, active: bool) -> Item<'a, K> {
        Item { active, ..self }
    }
    pub fn disabled(self, disabled: bool) -> Item<'a, K> {
        Item { disabled, ..self }
    }
    /// Starts a group.
    pub fn group(self) -> Item<'a, K> {
        Item { group: true, ..self }
    }
    fn width(&self) -> f32 {
        match self.kind {
            Kind::Select { w, .. } => crate::theme::line(w),
            _ => TOOL,
        }
    }
}

pub struct FormatBar<K> {
    placed: Vec<(R, usize, K)>,
    folded: Vec<usize>,
    /// The More button, when something is folded.
    pub more: Option<R>,
    panel: Option<(R, Vec<(R, usize, K)>)>,
    area: R,
}

impl<K: Copy + PartialEq> Default for FormatBar<K> {
    fn default() -> Self {
        FormatBar { placed: Vec::new(), folded: Vec::new(), more: None, panel: None, area: (0.0, 0.0, 0.0, 0.0) }
    }
}

impl<K: Copy + PartialEq> FormatBar<K> {
    /// Places `items` in the row `r`; closes the panel.
    pub fn layout(&mut self, items: &[Item<K>], r: R) {
        self.placed.clear();
        self.folded.clear();
        self.more = None;
        self.panel = None;
        self.area = r;
        let y = (r.1 + (r.3 - TOOL) / 2.0).round();
        let total: f32 = PAD * 2.0 + items.iter().enumerate().map(|(i, t)| t.width() + if i == 0 { 0.0 } else if t.group { GROUP } else { GAP }).sum::<f32>();
        let mut cut = items.len();
        if total > r.2 {
            // The widest run of whole groups that leaves room for More.
            let room = r.2 - PAD - TOOL - GAP;
            let mut x = PAD;
            cut = 0;
            for (i, t) in items.iter().enumerate() {
                if i > 0 {
                    if t.group {
                        cut = i;
                    }
                    x += if t.group { GROUP } else { GAP };
                }
                x += t.width();
                if x > room {
                    break;
                }
            }
            if cut == 0 {
                // Not even one group fits: single tools then.
                let mut x = PAD;
                while cut < items.len() && x + items[cut].width() <= room {
                    x += items[cut].width() + GAP;
                    cut += 1;
                }
            }
        }
        let mut x = r.0 + PAD;
        for (i, t) in items[..cut].iter().enumerate() {
            if i > 0 {
                x += if t.group { GROUP } else { GAP };
            }
            self.placed.push(((x, y, t.width(), TOOL), i, t.id));
            x += t.width();
        }
        self.folded.extend(cut..items.len());
        if !self.folded.is_empty() {
            self.more = Some((r.0 + r.2 - PAD - TOOL, y, TOOL, TOOL));
        }
    }

    pub fn area(&self) -> R {
        self.area
    }

    /// Where tool `id` is (on the row, or on the open panel).
    pub fn rect_of(&self, id: K) -> Option<R> {
        let find = |v: &[(R, usize, K)]| v.iter().find(|p| p.2 == id).map(|p| p.0);
        find(&self.placed).or_else(|| find(&self.panel.as_ref()?.1)).or(if self.placed.is_empty() { None } else { self.more })
    }

    /// The tool under (x, y); the panel is over the row.
    pub fn at(&self, x: f32, y: f32) -> Option<K> {
        let find = |v: &[(R, usize, K)]| v.iter().find(|p| inside(p.0, x, y)).map(|p| p.2);
        if let Some((r, v)) = &self.panel {
            if inside(*r, x, y) {
                return find(v);
            }
        }
        find(&self.placed)
    }

    pub fn on_more(&self, x: f32, y: f32) -> bool {
        self.more.is_some_and(|r| inside(r, x, y))
    }

    pub fn panel(&self) -> Option<R> {
        self.panel.as_ref().map(|p| p.0)
    }

    /// Opens the panel of folded tools under the More button; the area to repaint.
    pub fn open_panel(&mut self, items: &[Item<K>], win: (f32, f32)) -> Option<R> {
        let more = self.more?;
        let w = PANEL_W.min(win.0 - 16.0);
        let (mut x, mut y) = (PAD, PAD);
        let mut rel = Vec::new();
        for (n, &i) in self.folded.iter().enumerate() {
            let Some(t) = items.get(i) else { continue };
            // A new group takes a new line once the line is half full.
            if n > 0 && (x + t.width() > w - PAD || (t.group && x > w * 0.55)) {
                x = PAD;
                y += TOOL + 6.0;
            } else if n > 0 && t.group {
                x += GROUP - GAP;
            }
            rel.push(((x, y, t.width(), TOOL), i, t.id));
            x += t.width() + GAP;
        }
        let r = overlay::popover(more, w, y + TOOL + PAD, win);
        let v = rel.into_iter().map(|(p, i, k)| ((p.0 + r.0, p.1 + r.1, p.2, p.3), i, k)).collect();
        self.panel = Some((r, v));
        Some(r)
    }

    pub fn close_panel(&mut self) -> Option<R> {
        self.panel.take().map(|p| p.0)
    }

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, items: &[Item<K>], hover: impl Fn(K) -> f32, more_hover: f32) {
        let a = self.area;
        if !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        let th = theme::current();
        for (n, (r, i, _)) in self.placed.iter().enumerate() {
            let Some(t) = items.get(*i) else { continue };
            if t.group && n > 0 {
                fill_rect(cv, r.0 - (GROUP / 2.0).ceil(), r.1 + 6.0, 1.0, r.3 - 12.0, th.color("control.separator"));
            }
            paint_item(cv, text, *r, t, hover(t.id));
        }
        if let Some(r) = self.more {
            button::tool_button(cv, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, TOOL, icons::more, th.color("palette.muted"), if self.panel.is_some() { 1.0 } else { more_hover });
        }
    }

    /// The open panel, over everything else.
    pub fn paint_panel(&self, cv: &mut Canvas, text: &mut Text, items: &[Item<K>], hover: impl Fn(K) -> f32) {
        let Some((r, v)) = &self.panel else { return };
        widgets::card(cv, *r, 12.0, theme::current().color("palette.panel"));
        access::add(cv, *r, || Info::new(Role::Dialog, ""));
        for (r, i, k) in v {
            if let Some(t) = items.get(*i) {
                paint_item(cv, text, *r, t, hover(*k));
            }
        }
    }
}

fn paint_item<K>(cv: &mut Canvas, text: &mut Text, r: R, t: &Item<K>, hover: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    access::add(cv, r, || Info::new(if matches!(t.kind, Kind::Select { .. }) { Role::Select } else { Role::Button }, "").on(t.active).disabled(t.disabled));
    let th = theme::current();
    let (fg, accent) = (th.color("palette.text"), th.color("palette.accent"));
    let dim = |c: Color| if t.disabled { fade(c, 0.35) } else { c };
    let h = if t.disabled { 0.0 } else { hover };
    let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    if t.active {
        fill_rrect(cv, r.0, r.1, r.2, r.3, 7.0, fade(accent, 0.18));
    } else if h > 0.0 || matches!(t.kind, Kind::Select { .. }) {
        let base = if matches!(t.kind, Kind::Select { .. }) { 0.05 } else { 0.0 };
        fill_rrect(cv, r.0, r.1, r.2, r.3, 7.0, fade(fg, base + 0.07 * h));
    }
    match t.kind {
        Kind::Tool(icon) => icon(cv, cx, cy, 17.0, dim(if t.active { accent } else { fg })),
        Kind::Swatch(icon, c) => {
            icon(cv, cx, cy - 2.0, 15.0, dim(fg));
            fill_rrect(cv, cx - 8.0, r.1 + r.3 - 7.0, 16.0, 3.0, 1.5, dim(c.unwrap_or(fg)));
        }
        Kind::Select { value, .. } => {
            text.draw_fit(cv, value, r.0 + 9.0, (cy + BOX_TEXT * 0.35).round(), BOX_TEXT, Weight::Regular, dim(fg), r.2 - 26.0);
            icons::chevron_down(cv, r.0 + r.2 - 11.0, cy + 0.5, 10.0, dim(th.color("palette.muted")));
        }
    }
}

/// The width a value box needs for `value` (between `min` and `max`).
pub fn select_width(m: &impl Metrics, value: &str, min: f32, max: f32) -> f32 {
    (m.width(value, BOX_TEXT, Weight::Regular) + 28.0).ceil().clamp(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items() -> Vec<Item<'static, u8>> {
        let mut v = vec![Item::select(0, "Normal", 120.0)];
        for i in 1..12 {
            let t = Item::tool(i, icons::plus);
            v.push(if i % 4 == 1 { t.group() } else { t });
        }
        v
    }

    #[test]
    fn folds_whole_groups() {
        let it = items();
        let mut b = FormatBar::default();
        b.layout(&it, (0.0, 0.0, 900.0, HEIGHT));
        assert!(b.more.is_none() && b.placed.len() == 12);
        b.layout(&it, (0.0, 0.0, 330.0, HEIGHT));
        // The box and the first group of four; the other two groups fold.
        assert_eq!(b.placed.len(), 5);
        assert_eq!(b.folded, (5..12).collect::<Vec<_>>());
        let more = b.more.unwrap();
        assert!(b.placed.iter().all(|p| p.0 .0 + p.0 .2 <= more.0));
        assert_eq!(b.at(more.0 + 5.0, more.1 + 5.0), None);
        assert!(b.on_more(more.0 + 5.0, more.1 + 5.0));
        let r = b.open_panel(&it, (330.0, 400.0)).unwrap();
        assert!(r.0 >= 0.0 && r.0 + r.2 <= 330.0);
        let nine = b.rect_of(9).unwrap();
        assert!(crate::geom::contains(r, nine));
        assert_eq!(b.at(nine.0 + 2.0, nine.1 + 2.0), Some(9));
        // Too narrow for a group: single tools, all of them reachable.
        b.layout(&it[1..], (0.0, 0.0, 120.0, HEIGHT));
        assert_eq!(b.placed.len(), 2);
        assert_eq!(b.placed.len() + b.folded.len(), 11);
    }
}
