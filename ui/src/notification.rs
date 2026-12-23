//! Notifications: a banner (the card that slides in at the top of the screen)
//! and a history row (the notification center's list). LiteAura:
//! `web/ui/components/notifications.js` (the banner: an icon tile, the app's
//! name in small capitals, the title, the body, action buttons and a close
//! button) and `web/js/notificationCenter.js` (`buildRow`: the icon, the app
//! and when, the title and the body, a remove button).
//!
//! Layout and painting only: the caller keeps the notifications, the hover
//! state and the hits ([`Layout`] gives every rectangle). No allocation while
//! painting; [`Banner::layout`] allocates its line list once per change.
//!
//! ```ignore
//! let b = Banner { app: "Mail", title: "Ann", body: "Lunch?", actions: &["Reply"], critical: false };
//! let l = b.layout(&text, x, y, notification::WIDTH);
//! b.paint(cv, &mut text, &l, Hover::default(), |cv, r| icon::draw(cv, "ui/mail", r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 18.0, accent));
//! ```

use resvg::tiny_skia::Color;

use crate::access::{self, Info, Role};
use crate::button::{Button, ButtonKind};
use crate::canvas::{fill_circle, fill_rrect, Canvas};
use crate::geom::R;
use crate::text::{Text, Weight};
use crate::{icons, theme, widgets};

/// A banner's width (LiteAura: `min(400px, 100vw - 32px)`).
pub const WIDTH: f32 = 400.0;
/// Gap between stacked banners.
pub const GAP: f32 = 10.0;
/// The most body lines a banner shows; the last is cut with an ellipsis.
pub const BODY_LINES: usize = 4;
/// The most body lines a history row shows.
pub const ROW_LINES: usize = 2;

const PAD: f32 = 14.0;
const ICON: f32 = 34.0;
const APP: f32 = 10.5;
const TITLE: f32 = 14.0;
const BODY: f32 = 12.5;
const BODY_LH: f32 = 18.0;
const ACTION_H: f32 = 30.0;
const CLOSE: f32 = 24.0;

/// What a banner shows.
#[derive(Clone, Copy, Debug, Default)]
pub struct Banner<'a> {
    /// The app's name (shown in small capitals above the title).
    pub app: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    /// Action buttons' labels, in order.
    pub actions: &'a [&'a str],
    /// Critical (an alarm): an accent edge, and it stays until dismissed.
    pub critical: bool,
}

/// Where a banner's parts are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// The card (the whole banner is clickable).
    pub card: R,
    pub icon: R,
    pub close: R,
    /// One rectangle per action.
    pub actions: Vec<R>,
    /// The body's lines, as byte ranges, at most [`BODY_LINES`].
    pub lines: Vec<(usize, usize)>,
    /// Whether the last line was cut.
    pub cut: bool,
}

/// How lit each part is (0..1, the hover fades).
#[derive(Clone, Copy, Debug, Default)]
pub struct Hover {
    pub card: f32,
    pub close: f32,
    /// The action under the pointer and its fade.
    pub action: Option<(usize, f32)>,
}

/// The body lines of `s` at `size` within `max`, at most `limit`; whether
/// more text followed.
fn lines(text: &Text, s: &str, size: f32, max: f32, limit: usize) -> (Vec<(usize, usize)>, bool) {
    let mut all = Vec::new();
    text.wrap(s, size, Weight::Regular, max, &mut all);
    let cut = all.len() > limit;
    all.truncate(limit);
    (all, cut)
}

fn caps(s: &str) -> String {
    s.to_uppercase()
}

impl Banner<'_> {
    /// Lays the banner out with its top-left corner at (x, y), `w` wide.
    pub fn layout(&self, text: &Text, x: f32, y: f32, w: f32) -> Layout {
        let tx = x + PAD + ICON + 12.0;
        let tw = (x + w - 40.0 - tx).max(40.0);
        let (lines, cut) = if self.body.is_empty() { (Vec::new(), false) } else { lines(text, self.body, BODY, tw, BODY_LINES) };
        let mut h = PAD;
        if !self.app.is_empty() {
            h += 15.0;
        }
        if !self.title.is_empty() {
            h += 20.0;
        }
        h += lines.len() as f32 * theme::line(BODY_LH);
        let mut actions = Vec::with_capacity(self.actions.len());
        if !self.actions.is_empty() {
            h += 10.0;
            let mut ax = tx;
            for a in self.actions {
                let aw = (Button::new(a, ButtonKind::Secondary).size(12.0).width(text)).max(64.0).min(x + w - PAD - ax);
                actions.push((ax, y + h, aw, ACTION_H));
                ax += aw + 8.0;
            }
            h += ACTION_H;
        }
        h = (h + PAD).max(PAD * 2.0 + ICON);
        Layout {
            card: (x, y, w, h.round()),
            icon: (x + PAD, y + PAD, ICON, ICON),
            close: (x + w - 8.0 - CLOSE, y + 8.0, CLOSE, CLOSE),
            actions,
            lines,
            cut,
        }
    }

    /// Paints the banner laid out as `l`; `icon` draws the app's icon inside
    /// its tile's rectangle (over the accent tint).
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, l: &Layout, hover: Hover, icon: impl FnOnce(&mut Canvas, R)) {
        let c = l.card;
        if !cv.visible(c.0 - 12.0, c.1 - 12.0, c.2 + 24.0, c.3 + 24.0) {
            return;
        }
        let th = theme::current();
        let radius = th.num("style.radius").round().min(16.0);
        crate::glass::card(cv, crate::glass::Kind::Menu, c, radius, th.color("palette.panel"));
        if self.critical {
            fill_rrect(cv, c.0, c.1 + 10.0, 3.0, c.3 - 20.0, 1.5, th.color("palette.accent"));
        }
        let accent = th.color("palette.accent");
        let mut soft = accent;
        soft.set_alpha(0.16);
        fill_rrect(cv, l.icon.0, l.icon.1, l.icon.2, l.icon.3, 8.0, soft);
        icon(cv, l.icon);
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let title_fg = if hover.card > 0.0 { mix(fg, accent, hover.card * 0.8) } else { fg };
        let tx = l.icon.0 + ICON + 12.0;
        let tw = l.close.0 - 4.0 - tx;
        let mut y = c.1 + PAD;
        if !self.app.is_empty() {
            text.draw_fit(cv, &caps(self.app), tx, y + 10.0, APP, Weight::Medium, muted, tw);
            y += 15.0;
        }
        if !self.title.is_empty() {
            text.draw_fit(cv, self.title, tx, y + 15.0, TITLE, Weight::Medium, title_fg, tw);
            y += 20.0;
        }
        let second = mix(fg, muted, 0.45);
        let n = l.lines.len();
        for (i, &(a, b)) in l.lines.iter().enumerate() {
            let line = self.body[a..b].trim_end();
            let base = y + 13.0;
            if i + 1 == n && l.cut {
                text.draw_fit(cv, &format!("{line} …"), tx, base, BODY, Weight::Regular, second, c.0 + c.2 - 40.0 - tx);
            } else {
                text.draw(cv, line, tx, base, BODY, Weight::Regular, second);
            }
            y += theme::line(BODY_LH);
        }
        for (i, (r, label)) in l.actions.iter().zip(self.actions).enumerate() {
            let hv = hover.action.filter(|(a, _)| *a == i).map_or(0.0, |(_, t)| t);
            Button::new(label, ButtonKind::Secondary).size(12.0).paint(cv, text, *r, hv);
        }
        let (cx, cy) = (l.close.0 + CLOSE / 2.0, l.close.1 + CLOSE / 2.0);
        crate::button::tool_button(cv, cx, cy, CLOSE, icons::close, muted, hover.close);
    }
}

/// Mixes `a` toward `b` by `t`.
fn mix(a: Color, b: Color, t: f32) -> Color {
    let t = t.clamp(0.0, 1.0);
    let m = |x: f32, y: f32| x + (y - x) * t;
    Color::from_rgba(m(a.red(), b.red()), m(a.green(), b.green()), m(a.blue(), b.blue()), m(a.alpha(), b.alpha())).unwrap_or(a)
}

/// A row of the notification center: what [`Row::layout`] needs.
#[derive(Clone, Copy, Debug, Default)]
pub struct Row<'a> {
    pub app: &'a str,
    /// When, already formatted ("5 min", "Yesterday").
    pub when: &'a str,
    pub title: &'a str,
    pub body: &'a str,
    pub unread: bool,
    pub critical: bool,
}

/// Where a row's parts are.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowLayout {
    pub rect: R,
    pub icon: R,
    pub remove: R,
    pub lines: Vec<(usize, usize)>,
    pub cut: bool,
}

const ROW_ICON: f32 = 30.0;

impl Row<'_> {
    pub fn layout(&self, text: &Text, x: f32, y: f32, w: f32) -> RowLayout {
        let tx = x + 10.0 + ROW_ICON + 10.0;
        let tw = (x + w - 34.0 - tx).max(40.0);
        let (lines, cut) = if self.body.is_empty() { (Vec::new(), false) } else { lines(text, self.body, BODY, tw, ROW_LINES) };
        let mut h = 10.0 + 14.0;
        if !self.title.is_empty() {
            h += 19.0;
        }
        h += lines.len() as f32 * theme::line(17.0) + 10.0;
        let h = h.max(10.0 * 2.0 + ROW_ICON);
        RowLayout { rect: (x, y, w, h.round()), icon: (x + 10.0, y + 10.0, ROW_ICON, ROW_ICON), remove: (x + w - 30.0, y + 8.0, 24.0, 24.0), lines, cut }
    }

    /// Paints the row; `hover` lights it (when it opens something) and
    /// `remove` its remove button, shown only while the row is hovered.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, l: &RowLayout, hover: f32, remove: Option<f32>, icon: impl FnOnce(&mut Canvas, R)) {
        let r = l.rect;
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        access::add(cv, r, || Info::new(Role::Row, self.title));
        widgets::highlight(cv, r, 10.0, 0.08, hover);
        let accent = th.color("palette.accent");
        let mut soft = accent;
        soft.set_alpha(0.14);
        fill_rrect(cv, l.icon.0, l.icon.1, l.icon.2, l.icon.3, 8.0, soft);
        icon(cv, l.icon);
        if self.unread {
            fill_circle(cv, l.icon.0 + l.icon.2 - 1.0, l.icon.1 + 1.0, 4.0, accent);
        }
        let (fg, muted) = (th.color("palette.text"), th.color("palette.muted"));
        let tx = l.icon.0 + ROW_ICON + 10.0;
        let right = r.0 + r.2 - 34.0;
        let ww = text.width(self.when, 11.0, Weight::Regular);
        text.draw_right(cv, self.when, right, r.1 + 21.0, 11.0, Weight::Regular, muted);
        text.draw_fit(cv, &caps(self.app), tx, r.1 + 21.0, APP, Weight::Medium, if self.critical { accent } else { muted }, right - ww - 8.0 - tx);
        let mut y = r.1 + 24.0;
        if !self.title.is_empty() {
            text.draw_fit(cv, self.title, tx, y + 14.0, 13.5, Weight::Medium, fg, right - tx);
            y += 19.0;
        }
        let second = mix(fg, muted, 0.45);
        let n = l.lines.len();
        for (i, &(a, b)) in l.lines.iter().enumerate() {
            let line = self.body[a..b].trim_end();
            if i + 1 == n && l.cut {
                text.draw_fit(cv, &format!("{line} …"), tx, y + 13.0, BODY, Weight::Regular, second, right - tx);
            } else {
                text.draw(cv, line, tx, y + 13.0, BODY, Weight::Regular, second);
            }
            y += theme::line(17.0);
        }
        if let Some(hv) = remove {
            let (cx, cy) = (l.remove.0 + 12.0, l.remove.1 + 12.0);
            crate::button::tool_button(cv, cx, cy, 24.0, icons::close, muted, hv);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_out_banners_and_rows() {
        let text = Text::new();
        let plain = Banner { app: "Store", title: "3 updates", body: "", actions: &[], critical: false };
        let l = plain.layout(&text, 10.0, 20.0, WIDTH);
        assert_eq!(l.card.0, 10.0);
        assert!(l.card.3 >= PAD * 2.0 + ICON);
        assert!(l.actions.is_empty());
        let long = "word ".repeat(200);
        let b = Banner { app: "Mail", title: "Ann", body: &long, actions: &["Update", "Later"], critical: true };
        let l2 = b.layout(&text, 0.0, 0.0, WIDTH);
        assert_eq!(l2.lines.len(), BODY_LINES);
        assert!(l2.cut);
        assert_eq!(l2.actions.len(), 2);
        assert!(l2.actions[1].0 > l2.actions[0].0 + l2.actions[0].2);
        assert!(l2.card.3 > l.card.3);
        let r = Row { app: "Mail", when: "5 min", title: "Ann", body: &long, unread: true, critical: false };
        let rl = r.layout(&text, 0.0, 0.0, 360.0);
        assert_eq!(rl.lines.len(), ROW_LINES);
        assert!(rl.remove.0 + rl.remove.2 <= 360.0);
    }
}
