//! One toolbar, two sizes. LiteAura: `compact.js` (`compactToolbar`).
//!
//! A toolbar is laid out for a wide window. In a narrow one (up to
//! [`COMPACT_MAX`] px) the same bar keeps every command but takes less room:
//!
//! - every action with an icon drops its text and shows the icon alone, round;
//!   captions and status text step back (the app asks [`is_compact`]);
//! - the trailing actions that still do not fit fold, from the end of the bar
//!   backwards, into one shared "More" (⋯) menu at the end of the bar. Nothing
//!   is removed and no bar scrolls sideways. An action marked
//!   [`Action::keep`] never folds, so put the primary actions first.
//!
//! A bar that overflows while wide folds the same way, so nothing is ever cut.
//!
//! ```ignore
//! let acts = [
//!     Action::icon(Tool::Pin, icons::pin, t("pin")).active(pinned),
//!     Action::icon(Tool::Delete, icons::trash, t("delete")).kind(ButtonKind::Danger),
//! ];
//! bar.layout(&text, &acts, r, compact::is_compact(w));      // at layout
//! for p in &bar.placed { hits.push((p.rect, Hit::Tool(p.id))) }
//! if let Some(r) = bar.more { hits.push((r, Hit::More)) }
//! bar.paint(cv, &mut text, &acts, |id| fx.get(Hit::Tool(id)), fx.get(Hit::More));
//! // a press on More: bar.toggle_menu(&text, &acts, (w, h)), then repaint
//! // over everything: bar.paint_menu(cv, &mut text, &acts, |i| fx.get(Hit::MoreRow(i)))
//! ```

use resvg::tiny_skia::Color;

use crate::access::{self, Info};
use crate::button::{icon_button, Button, ButtonKind};
use crate::canvas::Canvas;
use crate::geom::{inside, R};
use crate::icons::{self, IconFn};
use crate::menu::Menu;
use crate::text::{Metrics, Text};
use crate::theme;

/// Window width at or under which a window is compact (LiteAura's
/// `COMPACT_MAX`, the same rule as its 700 px container query).
pub const COMPACT_MAX: f32 = 700.0;

/// Whether a window `width` px wide is compact (0: not laid out yet, wide).
pub fn is_compact(width: f32) -> bool {
    compact_at(width, COMPACT_MAX)
}

fn compact_at(width: f32, max: f32) -> bool {
    width > 0.0 && width <= max
}

/// The compact state of a window, followed from its width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Compact {
    on: bool,
    max: f32,
}

impl Default for Compact {
    fn default() -> Self {
        Compact::new(COMPACT_MAX)
    }
}

impl Compact {
    /// Compact at or under `max` px (most windows: [`COMPACT_MAX`]).
    pub fn new(max: f32) -> Compact {
        Compact { on: false, max }
    }

    /// Follows a new width; true when the window switched between wide and compact.
    pub fn update(&mut self, width: f32) -> bool {
        let on = compact_at(width, self.max);
        let changed = on != self.on;
        self.on = on;
        changed
    }

    pub fn get(&self) -> bool {
        self.on
    }
}

/// One command of a toolbar.
#[derive(Clone, Copy, Debug)]
pub struct Action<'a, K> {
    pub id: K,
    /// Shown on the button while wide (unless `icon_only`) and in the More menu.
    pub label: &'a str,
    pub icon: Option<IconFn>,
    /// Its icon by catalog name instead (`ui/search`); empty: `icon`'s.
    pub glyph: &'a str,
    pub kind: ButtonKind,
    /// A round icon even while wide (the label still names it in the More menu).
    pub icon_only: bool,
    /// Never folds into the More menu.
    pub keep: bool,
    /// On (a pin that is set): the icon in the accent.
    pub active: bool,
    /// Drawn faint; its menu row does nothing.
    pub disabled: bool,
    /// Always in the More menu, never on the bar (a section switch that folded
    /// whole, say).
    pub in_menu: bool,
}

impl<'a, K> Action<'a, K> {
    /// A round icon button, named `label` in the More menu.
    pub fn icon(id: K, icon: IconFn, label: &'a str) -> Action<'a, K> {
        Action { id, label, icon: Some(icon), glyph: "", kind: ButtonKind::Ghost, icon_only: true, keep: false, active: false, disabled: false, in_menu: false }
    }

    /// A round icon button with a catalog icon by name.
    pub fn named(id: K, glyph: &'a str, label: &'a str) -> Action<'a, K> {
        Action { id, label, icon: None, glyph, kind: ButtonKind::Ghost, icon_only: true, keep: false, active: false, disabled: false, in_menu: false }
    }

    /// A button with a label (and an icon from [`Action::with_icon`], which it
    /// keeps alone when compact).
    pub fn button(id: K, label: &'a str, kind: ButtonKind) -> Action<'a, K> {
        Action { id, label, icon: None, glyph: "", kind, icon_only: false, keep: false, active: false, disabled: false, in_menu: false }
    }

    pub fn with_icon(self, icon: IconFn) -> Action<'a, K> {
        Action { icon: Some(icon), ..self }
    }

    pub fn kind(self, kind: ButtonKind) -> Action<'a, K> {
        Action { kind, ..self }
    }

    /// Pinned to the bar: never folds.
    pub fn keep(self) -> Action<'a, K> {
        Action { keep: true, ..self }
    }

    pub fn active(self, active: bool) -> Action<'a, K> {
        Action { active, ..self }
    }

    pub fn disabled(self, disabled: bool) -> Action<'a, K> {
        Action { disabled, ..self }
    }

    /// The same command under another id (a part of the window with keys of its own).
    pub fn map<L>(self, f: impl FnOnce(K) -> L) -> Action<'a, L> {
        Action { id: f(self.id), label: self.label, icon: self.icon, glyph: self.glyph, kind: self.kind, icon_only: self.icon_only, keep: self.keep, active: self.active, disabled: self.disabled, in_menu: self.in_menu }
    }

    fn draw_icon(&self, cv: &mut Canvas, cx: f32, cy: f32, px: f32, ink: Color) {
        if !self.glyph.is_empty() {
            crate::icon::draw(cv, self.glyph, cx, cy, px, ink);
        } else if let Some(draw) = self.icon {
            draw(cv, cx, cy, px, ink);
        }
    }

    /// Only in the More menu (it never shows on the bar).
    pub fn in_menu(self) -> Action<'a, K> {
        Action { in_menu: true, ..self }
    }
}

/// Where the buttons gather in the bar's rectangle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Start,
    End,
}

/// An action on the bar after layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed<K> {
    pub id: K,
    pub rect: R,
    /// Drawn as a round icon.
    pub icon_only: bool,
}

/// The layout of a toolbar and its More menu. Keep one per bar: its lists are
/// reused from layout to layout.
#[derive(Clone, Debug)]
pub struct Toolbar<K> {
    pub align: Align,
    /// Space between buttons.
    pub gap: f32,
    /// Width of a round icon button; 0: the bar's height.
    pub icon_w: f32,
    /// Size of the icon in a round button; 0: 59% of the bar's height.
    pub icon_size: f32,
    /// Text size of labelled buttons.
    pub text_size: f32,
    /// The actions on the bar, in bar order.
    pub placed: Vec<Placed<K>>,
    /// The actions in the More menu, in bar order.
    pub folded: Vec<K>,
    /// The More button, when anything folded.
    pub more: Option<R>,
    /// The More menu while open.
    pub menu: Option<Menu>,
    /// Whether the last layout was compact.
    pub compact: bool,
    widths: Vec<f32>,
    fold: Vec<bool>,
    before: Vec<K>,
}

impl<K: Copy + PartialEq> Default for Toolbar<K> {
    fn default() -> Self {
        Toolbar::new(Align::Start)
    }
}

impl<K: Copy + PartialEq> Toolbar<K> {
    pub fn new(align: Align) -> Toolbar<K> {
        Toolbar {
            align,
            gap: 4.0,
            icon_w: 0.0,
            icon_size: 0.0,
            text_size: 13.5,
            placed: Vec::new(),
            folded: Vec::new(),
            more: None,
            menu: None,
            compact: false,
            widths: Vec::new(),
            fold: Vec::new(),
            before: Vec::new(),
        }
    }

    fn round_w(&self, r: R) -> f32 {
        if self.icon_w > 0.0 {
            self.icon_w
        } else {
            r.3
        }
    }

    /// Whether `a` shows as a round icon with this layout.
    fn shows_icon_only(a: &Action<K>, compact: bool) -> bool {
        (a.icon.is_some() || !a.glyph.is_empty()) && (a.icon_only || compact || a.label.is_empty())
    }

    /// Places `actions` in `r`; compact drops the labels of actions with an
    /// icon. What does not fit folds into the More menu, from the end backwards,
    /// skipping the kept ones. An open menu closes when what it holds changed.
    pub fn layout(&mut self, m: &impl Metrics, actions: &[Action<K>], r: R, compact: bool) {
        self.compact = compact;
        let round = self.round_w(r);
        self.widths.clear();
        for a in actions {
            let w = if Self::shows_icon_only(a, compact) {
                round
            } else {
                let b = Button::new(a.label, a.kind).size(self.text_size).named(a.glyph);
                let b = match a.icon {
                    Some(i) => b.icon(i),
                    None => b,
                };
                b.width(m)
            };
            self.widths.push(w);
        }
        self.fold.clear();
        self.fold.extend(actions.iter().map(|a| a.in_menu));
        let gap = self.gap;
        let mut sum: f32 = self.widths.iter().zip(&self.fold).filter(|(_, &f)| !f).map(|(w, _)| w).sum();
        let mut count = self.fold.iter().filter(|&&f| !f).count();
        let menu_only = count < actions.len();
        let used = |sum: f32, count: usize, more: bool| {
            let items = count + more as usize;
            sum + if more { round } else { 0.0 } + gap * items.saturating_sub(1) as f32
        };
        if used(sum, count, menu_only) > r.2 {
            for i in (0..actions.len()).rev() {
                if used(sum, count, true) <= r.2 {
                    break;
                }
                if actions[i].keep || self.fold[i] {
                    continue;
                }
                self.fold[i] = true;
                sum -= self.widths[i];
                count -= 1;
            }
        }
        std::mem::swap(&mut self.before, &mut self.folded);
        self.folded.clear();
        self.placed.clear();
        let any = self.fold.iter().any(|&f| f);
        let total = used(sum, count, any);
        let mut x = match self.align {
            Align::Start => r.0,
            Align::End => r.0 + r.2 - total,
        }
        .round();
        for (i, a) in actions.iter().enumerate() {
            if self.fold[i] {
                self.folded.push(a.id);
                continue;
            }
            let w = self.widths[i];
            self.placed.push(Placed { id: a.id, rect: (x, r.1, w, r.3), icon_only: Self::shows_icon_only(a, compact) });
            x += w + gap;
        }
        self.more = any.then_some((x, r.1, round, r.3));
        if self.before != self.folded {
            self.menu = None;
        }
    }

    /// The rectangle of action `id` on the bar (`None`: folded or not there).
    pub fn rect_of(&self, id: K) -> Option<R> {
        self.placed.iter().find(|p| p.id == id).map(|p| p.rect)
    }

    /// The bar's buttons and the More button: their hit areas and what they are.
    pub fn hits(&self) -> impl Iterator<Item = (R, Option<K>)> + '_ {
        self.placed.iter().map(|p| (p.rect, Some(p.id))).chain(self.more.map(|r| (r, None)))
    }

    /// The area the bar's buttons cover (to repaint it).
    pub fn area(&self) -> Option<R> {
        let first = self.placed.first().map(|p| p.rect).or(self.more)?;
        let last = self.more.or(self.placed.last().map(|p| p.rect))?;
        Some((first.0, first.1, last.0 + last.2 - first.0, first.3))
    }

    /// Paints the bar. `hover(id)` and `more_hover` go from 0 to 1.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, actions: &[Action<K>], hover: impl Fn(K) -> f32, more_hover: f32) {
        self.paint_with(cv, text, actions, hover, more_hover, |_, _, _, _, _, _| false);
    }

    /// Like [`Toolbar::paint`]; `icon(cv, text, id, cx, cy, color)` may draw the
    /// icon of a round button itself (a swatch of the current color, a letter)
    /// and return true, or return false for the action's own icon.
    pub fn paint_with(&self, cv: &mut Canvas, text: &mut Text, actions: &[Action<K>], hover: impl Fn(K) -> f32, more_hover: f32, mut icon: impl FnMut(&mut Canvas, &mut Text, K, f32, f32, Color) -> bool) {
        let th = theme::current();
        for p in &self.placed {
            let r = p.rect;
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let Some(a) = actions.iter().find(|a| a.id == p.id) else { continue };
            let hv = if a.disabled { 0.0 } else { hover(a.id) };
            if !p.icon_only || matches!(a.kind, ButtonKind::Primary | ButtonKind::Secondary) {
                let label = if p.icon_only { "" } else { a.label };
                access::add(cv, r, || Info::button(a.label).disabled(a.disabled));
                let mut b = Button::new(label, a.kind).size(self.text_size).disabled(a.disabled);
                (b.icon, b.glyph) = (a.icon, a.glyph);
                b.paint(cv, text, r, hv);
                continue;
            }
            let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
            access::add(cv, r, || Info::button(a.label).on(a.active).disabled(a.disabled));
            icon_button(cv, cx, cy, r.2.min(r.3), hv);
            let fg = tone(&th, a);
            if !icon(cv, text, a.id, cx, cy, fg) {
                a.draw_icon(cv, cx, cy, self.icon_px(r), fg);
            }
        }
        if let Some(r) = self.more {
            if cv.visible(r.0, r.1, r.2, r.3) {
                let (cx, cy) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
                access::add(cv, r, || Info::button("").icon("ui/more").on(self.menu.is_some()));
                icon_button(cv, cx, cy, r.2.min(r.3), more_hover);
                let fg = if self.menu.is_some() { th.accent_ink() } else { cv.ink_over(r.0 + 1.0, r.1 + 1.0, th.color("palette.text")) };
                icons::more(cv, cx, cy, self.icon_px(r), fg);
            }
        }
    }

    fn icon_px(&self, r: R) -> f32 {
        if self.icon_size > 0.0 {
            self.icon_size
        } else {
            (r.3 * 0.588).round()
        }
    }

    /// Opens the More menu under its button, or closes it. Returns the area to
    /// repaint (the menu's card, open or just closed).
    pub fn toggle_menu(&mut self, m: &impl Metrics, actions: &[Action<K>], bounds: (f32, f32)) -> Option<R> {
        if self.menu.is_some() {
            return self.close_menu();
        }
        let anchor = self.more?;
        let labels: Vec<String> = self.folded.iter().filter_map(|id| actions.iter().find(|a| a.id == *id)).map(|a| a.label.to_string()).collect();
        let menu = Menu::open_with_icons(m, &labels, anchor, bounds);
        let r = menu.rect;
        self.menu = Some(menu);
        Some(r)
    }

    /// Closes the More menu; the area to repaint, when it was open.
    pub fn close_menu(&mut self) -> Option<R> {
        self.menu.take().map(|m| m.rect)
    }

    pub fn menu_open(&self) -> bool {
        self.menu.is_some()
    }

    /// Scrolls a long More menu (nine rows show) by a row; whether it moved.
    pub fn scroll_menu(&mut self, dy: f32) -> bool {
        self.menu.as_mut().is_some_and(|m| m.scroll(dy))
    }

    /// The rows of the open menu: their hit areas and row numbers.
    pub fn menu_rows(&self) -> impl Iterator<Item = (R, usize)> + '_ {
        self.menu.iter().flat_map(|m| (0..m.items.len()).filter_map(move |i| m.row_rect(i).map(|r| (r, i))))
    }

    /// The action of menu row `i`; `None` when it is disabled.
    pub fn menu_action(&self, actions: &[Action<K>], i: usize) -> Option<K> {
        let id = *self.folded.get(i)?;
        actions.iter().find(|a| a.id == id).filter(|a| !a.disabled).map(|a| a.id)
    }

    /// Whether (x, y) is on the open menu.
    pub fn menu_contains(&self, x: f32, y: f32) -> bool {
        self.menu.as_ref().is_some_and(|m| inside(m.rect, x, y))
    }

    /// Paints the open menu, over everything. `hover(i)` is row `i`'s.
    pub fn paint_menu(&self, cv: &mut Canvas, text: &mut Text, actions: &[Action<K>], hover: impl Fn(usize) -> f32) {
        self.paint_menu_with(cv, text, actions, hover, |_, _, _, _, _, _| false);
    }

    /// Like [`Toolbar::paint_menu`], with the icon override of [`Toolbar::paint_with`].
    pub fn paint_menu_with(&self, cv: &mut Canvas, text: &mut Text, actions: &[Action<K>], hover: impl Fn(usize) -> f32, mut icon: impl FnMut(&mut Canvas, &mut Text, K, f32, f32, Color) -> bool) {
        let Some(m) = &self.menu else { return };
        let th = theme::current();
        let action = |i: usize| self.folded.get(i).and_then(|id| actions.iter().find(|a| a.id == *id));
        m.paint_actions(
            cv,
            text,
            |i| if action(i).is_some_and(|a| a.disabled) { 0.0 } else { hover(i) },
            |i| action(i).map(|a| tone(&th, a)).unwrap_or(th.color("palette.text")),
            |cv, text, i, cx, cy, fg| {
                let Some(a) = action(i) else { return };
                if !icon(cv, text, a.id, cx, cy, fg) {
                    a.draw_icon(cv, cx, cy, 16.0, fg);
                }
            },
        );
    }
}

/// The color of an action's icon and menu row.
fn tone<K>(th: &theme::Theme, a: &Action<K>) -> Color {
    if a.disabled {
        th.color("palette.faint")
    } else if a.active {
        th.accent_ink()
    } else if a.kind == ButtonKind::Danger {
        th.color("palette.danger")
    } else {
        th.color("palette.text")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::Weight;

    /// Every character is 10 px wide.
    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            10.0
        }
    }

    fn dot(_: &mut Canvas, _: f32, _: f32, _: f32, _: Color) {}

    fn five() -> [Action<'static, u8>; 5] {
        [
            Action::icon(0, dot, "zero"),
            Action::icon(1, dot, "one"),
            Action::icon(2, dot, "two"),
            Action::icon(3, dot, "three"),
            Action::icon(4, dot, "four"),
        ]
    }

    #[test]
    fn compact_follows_the_width() {
        assert!(!is_compact(0.0));
        assert!(is_compact(360.0));
        assert!(is_compact(700.0));
        assert!(!is_compact(701.0));
        let mut c = Compact::default();
        assert!(!c.update(900.0));
        assert!(c.update(500.0));
        assert!(c.get());
        assert!(!c.update(600.0));
        assert!(c.update(800.0));
        let mut tasks = Compact::new(760.0);
        assert!(tasks.update(740.0) && tasks.get());
    }

    #[test]
    fn everything_fits_in_bar_order() {
        let mut bar = Toolbar::new(Align::Start);
        let acts = five();
        // 5 x 32 + 4 x 4 = 176.
        bar.layout(&Fixed, &acts, (10.0, 0.0, 176.0, 32.0), false);
        assert!(bar.folded.is_empty() && bar.more.is_none());
        let xs: Vec<f32> = bar.placed.iter().map(|p| p.rect.0).collect();
        assert_eq!(xs, [10.0, 46.0, 82.0, 118.0, 154.0]);
        // Packed to the end.
        let mut end = Toolbar::new(Align::End);
        end.layout(&Fixed, &acts, (0.0, 0.0, 300.0, 32.0), false);
        assert_eq!(end.placed[4].rect.0 + 32.0, 300.0);
        assert_eq!(end.area(), Some((124.0, 0.0, 176.0, 32.0)));
    }

    #[test]
    fn folds_from_the_end_backwards() {
        let mut bar = Toolbar::new(Align::Start);
        let acts = five();
        // Room for three buttons and More: 4 x 32 + 3 x 4 = 140.
        bar.layout(&Fixed, &acts, (0.0, 0.0, 150.0, 32.0), true);
        let ids: Vec<u8> = bar.placed.iter().map(|p| p.id).collect();
        assert_eq!(ids, [0, 1, 2]);
        assert_eq!(bar.folded, [3, 4]);
        assert_eq!(bar.more, Some((108.0, 0.0, 32.0, 32.0)));
        // One pixel short of the whole bar: folding one action is not enough,
        // since More takes its place.
        bar.layout(&Fixed, &acts, (0.0, 0.0, 175.0, 32.0), true);
        assert_eq!(bar.folded, [3, 4]);
        assert_eq!(bar.placed.len(), 3);
    }

    #[test]
    fn kept_actions_stay() {
        let mut bar = Toolbar::new(Align::End);
        let mut acts = five();
        acts[4] = acts[4].keep();
        acts[3] = acts[3].keep();
        bar.layout(&Fixed, &acts, (0.0, 0.0, 150.0, 32.0), true);
        let ids: Vec<u8> = bar.placed.iter().map(|p| p.id).collect();
        assert_eq!(ids, [0, 3, 4]);
        assert_eq!(bar.folded, [1, 2]);
        // More is last, at the end of the bar.
        let more = bar.more.unwrap();
        assert_eq!(more.0 + more.2, 150.0);
        // Too narrow even for the kept ones: they stay, everything else folds.
        bar.layout(&Fixed, &acts, (0.0, 0.0, 40.0, 32.0), true);
        let ids: Vec<u8> = bar.placed.iter().map(|p| p.id).collect();
        assert_eq!(ids, [3, 4]);
        assert_eq!(bar.folded, [0, 1, 2]);
    }

    #[test]
    fn menu_only_actions_stay_in_the_menu() {
        let mut bar = Toolbar::new(Align::Start);
        let mut acts = five();
        acts[1] = acts[1].in_menu();
        // Room for everything, yet one is only in the menu: four buttons and More.
        bar.layout(&Fixed, &acts, (0.0, 0.0, 400.0, 32.0), false);
        let ids: Vec<u8> = bar.placed.iter().map(|p| p.id).collect();
        assert_eq!(ids, [0, 2, 3, 4]);
        assert_eq!(bar.folded, [1]);
        assert_eq!(bar.more, Some((144.0, 0.0, 32.0, 32.0)));
        // Narrow: the others fold after it, in bar order.
        bar.layout(&Fixed, &acts, (0.0, 0.0, 104.0, 32.0), true);
        assert_eq!(bar.folded, [1, 3, 4]);
    }

    #[test]
    fn compact_drops_labels() {
        let acts = [Action::button(0u8, "Save", ButtonKind::Primary).with_icon(dot), Action::button(1, "Later", ButtonKind::Secondary)];
        let mut bar = Toolbar::new(Align::Start);
        bar.layout(&Fixed, &acts, (0.0, 0.0, 400.0, 32.0), false);
        // 4 characters, the icon, the gap and the padding; a text-only one keeps its text.
        assert_eq!(bar.placed[0].rect.2, 100.0);
        assert!(!bar.placed[0].icon_only);
        bar.layout(&Fixed, &acts, (0.0, 0.0, 400.0, 32.0), true);
        assert_eq!(bar.placed[0].rect.2, 32.0);
        assert!(bar.placed[0].icon_only);
        assert_eq!(bar.placed[1].rect.2, 86.0);
        assert!(!bar.placed[1].icon_only);
    }

    #[test]
    fn the_more_menu_holds_the_folded_actions() {
        let mut bar = Toolbar::new(Align::Start);
        let mut acts = five();
        acts[4] = acts[4].disabled(true);
        bar.layout(&Fixed, &acts, (0.0, 0.0, 150.0, 32.0), true);
        let r = bar.toggle_menu(&Fixed, &acts, (800.0, 600.0)).unwrap();
        let m = bar.menu.as_ref().unwrap();
        assert_eq!(m.items, ["three", "four"]);
        assert_eq!(m.rect, r);
        assert_eq!(bar.menu_rows().count(), 2);
        assert_eq!(bar.menu_action(&acts, 0), Some(3));
        // A disabled action does nothing from the menu.
        assert_eq!(bar.menu_action(&acts, 1), None);
        let (row, _) = bar.menu_rows().next().unwrap();
        assert!(bar.menu_contains(row.0 + 1.0, row.1 + 1.0));
        // The same layout keeps it open; another folding closes it.
        bar.layout(&Fixed, &acts, (0.0, 0.0, 150.0, 32.0), true);
        assert!(bar.menu_open());
        bar.layout(&Fixed, &acts, (0.0, 0.0, 400.0, 32.0), true);
        assert!(!bar.menu_open() && bar.more.is_none());
        // Toggling twice closes it.
        bar.layout(&Fixed, &acts, (0.0, 0.0, 150.0, 32.0), true);
        assert!(bar.toggle_menu(&Fixed, &acts, (800.0, 600.0)).is_some());
        assert_eq!(bar.toggle_menu(&Fixed, &acts, (800.0, 600.0)), Some(r));
        assert!(!bar.menu_open());
    }

    #[test]
    fn hits_list_the_bar_and_more() {
        let mut bar = Toolbar::new(Align::Start);
        let acts = five();
        bar.layout(&Fixed, &acts, (0.0, 0.0, 150.0, 32.0), true);
        let hits: Vec<Option<u8>> = bar.hits().map(|(_, k)| k).collect();
        assert_eq!(hits, [Some(0), Some(1), Some(2), None]);
        assert_eq!(bar.rect_of(1), Some((36.0, 0.0, 32.0, 32.0)));
        assert_eq!(bar.rect_of(4), None);
    }
}
