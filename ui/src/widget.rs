//! The pieces of a desktop widget's content. LiteAura: `widget.js` (`widgetHead`,
//! `widgetEmpty`, `widgetRow`, `widgetStat`, `widgetTiles`, `widgetAction`,
//! `widgetMeter`, `fitRows`). The card around them is the host's
//! (`lite_core::widgets::paint_card`); these go inside [`body`].
//!
//! ```ignore
//! let card = lw::paint_card(cv, w, h);
//! let b = widget::body(card);
//! let top = widget::head(cv, &mut text, b, Some(icons::calendar), &label, &count, false);
//! // laid out once (on data or size changes), painted on every frame:
//! let e = widget::empty_layout(&text, (b.0, top, b.2, b.1 + b.3 - top), Some(&open));
//! widget::empty(cv, &mut text, &e, icons::calendar, &msg, Some(&open), hover);
//! widget::row(cv, &mut text, r, Some(Art::Icon(icons::clock, None)), "Dentist", "Tomorrow 10:00", 0.0, hover);
//! let n = widget::fit_rows(heights, widget::ROW_GAP, area.3); // rows that fit
//! ```
//!
//! Colors come from the palette and the controls' keys; the head uses
//! `widget.title` when the app registered it (Lite apps do, through lite-core),
//! else `palette.muted`. Texts are the caller's, already translated.

use resvg::tiny_skia::Color;

use crate::canvas::{fill_circle, fill_rrect, Canvas};
use crate::color::fade;
use crate::geom::R;
use crate::icons::IconFn;
use crate::text::{Text, Weight};
use crate::theme::{self, Theme};
use crate::widgets;

/// Padding of the content inside the card (LiteAura `.ui-widget`: 14 px 16 px).
pub const PAD_X: f32 = 16.0;
pub const PAD_Y: f32 = 14.0;
/// Gap between the head and what follows.
pub const GAP: f32 = 8.0;
/// Height and text size of the head line.
pub const HEAD_H: f32 = 16.0;
pub const HEAD_SIZE: f32 = 11.5;
/// Height of a [`row`] with art (36 px art), and of one without art or subtitle.
pub const ROW_H: f32 = 38.0;
pub const ROW_H_PLAIN: f32 = 22.0;
/// Gap between rows of a list.
pub const ROW_GAP: f32 = 6.0;
/// Side of a [`row`]'s art box.
pub const ART: f32 = 36.0;
/// Side of a tile's round face and of the round [`action`].
pub const TILE: f32 = 44.0;
pub const ACTION: f32 = 56.0;
/// Height of the empty state's button.
pub const EMPTY_BUTTON_H: f32 = 30.0;

const TITLE: f32 = 13.5;
const SUB: f32 = 12.0;
const EMPTY_ICON: f32 = 22.0;
const EMPTY_TEXT: f32 = 13.0;

/// The content box of a widget card `card`.
pub fn body(card: R) -> R {
    (card.0 + PAD_X, card.1 + PAD_Y, card.2 - 2.0 * PAD_X, card.3 - 2.0 * PAD_Y)
}

/// Color of the head line.
pub fn head_color(th: &Theme) -> Color {
    if theme::entry("widget.title").is_some() {
        th.color("widget.title")
    } else {
        th.color("palette.muted")
    }
}

/// The head: a small icon, the label (in capitals, as LiteAura shows it: the
/// caller passes it upper-cased, see [`upper`]) and an optional trailing text at
/// the right. `hover` brightens it (a head that opens the app). Returns the y
/// where the content under it starts.
#[allow(clippy::too_many_arguments)]
pub fn head(cv: &mut Canvas, text: &mut Text, b: R, icon: Option<IconFn>, label: &str, trailing: &str, hover: bool) -> f32 {
    let th = theme::current();
    let col = if hover { th.color("palette.text") } else { head_color(&th) };
    let cy = b.1 + HEAD_H / 2.0;
    let base = (cy + HEAD_SIZE * 0.36).round();
    let mut x = b.0;
    if let Some(icon) = icon {
        icon(cv, x + 6.5, cy, 13.0, col);
        x += 20.0;
    }
    let mut right = b.0 + b.2;
    if !trailing.is_empty() {
        right = text.draw_right(cv, trailing, right, base, HEAD_SIZE, Weight::Regular, head_color(&th)) - 8.0;
    }
    if right > x {
        text.draw_fit(cv, label, x, base, HEAD_SIZE, Weight::Medium, col, right - x);
    }
    b.1 + HEAD_H + GAP
}

/// A head label as LiteAura shows it (`text-transform: uppercase`); call it once
/// when laying out, not on every paint.
pub fn upper(label: &str) -> String {
    label.to_uppercase()
}

/// Where the parts of an empty state go, worked out once by [`empty_layout`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EmptyBox {
    /// Center of the icon.
    pub icon: (f32, f32),
    /// Center x and baseline of the line.
    pub line: (f32, f32),
    /// Width the line may take.
    pub line_w: f32,
    /// The button, when there is one and it fits.
    pub button: Option<R>,
}

/// Lays out an empty state centered in `area`: an icon, a line and an optional
/// button (LiteAura `widgetEmpty`). A button that does not fit is left out.
pub fn empty_layout(text: &Text, area: R, action: Option<&str>) -> EmptyBox {
    let with_button = action.is_some();
    let full = EMPTY_ICON + GAP + 16.0 + if with_button { GAP + EMPTY_BUTTON_H } else { 0.0 };
    let button_fits = with_button && area.3 >= full;
    let h = if button_fits { full } else { EMPTY_ICON + GAP + 16.0 };
    let top = (area.1 + (area.3 - h).max(0.0) / 2.0).round();
    let cx = (area.0 + area.2 / 2.0).round();
    let button = match action {
        Some(a) if button_fits => {
            let bw = (text.width(a, EMPTY_TEXT, Weight::Medium) + 28.0).min(area.2).round();
            Some(((cx - bw / 2.0).round(), top + EMPTY_ICON + GAP + 16.0 + GAP, bw, EMPTY_BUTTON_H))
        }
        _ => None,
    };
    EmptyBox {
        icon: (cx, top + EMPTY_ICON / 2.0),
        line: (cx, top + EMPTY_ICON + GAP + 12.0),
        line_w: area.2,
        button,
    }
}

/// Paints an empty state laid out by [`empty_layout`] with the same `action`.
#[allow(clippy::too_many_arguments)]
pub fn empty(cv: &mut Canvas, text: &mut Text, e: &EmptyBox, icon: IconFn, msg: &str, action: Option<&str>, hover: bool) {
    let th = theme::current();
    let muted = th.color("palette.muted");
    icon(cv, e.icon.0, e.icon.1, EMPTY_ICON, muted);
    let w = text.width(msg, EMPTY_TEXT, Weight::Regular).min(e.line_w);
    text.draw_fit(cv, msg, (e.line.0 - w / 2.0).round(), e.line.1, EMPTY_TEXT, Weight::Regular, muted, e.line_w);
    if let (Some(b), Some(label)) = (e.button, action) {
        let fg = th.color("palette.text");
        fill_rrect(cv, b.0, b.1, b.2, b.3, b.3 / 2.0, if hover { fade(fg, 0.85) } else { fg });
        let base = (b.1 + b.3 / 2.0 + EMPTY_TEXT * 0.36).round();
        let lw = text.width(label, EMPTY_TEXT, Weight::Medium).min(b.2 - 28.0);
        text.draw_fit(cv, label, (b.0 + (b.2 - lw) / 2.0).round(), base, EMPTY_TEXT, Weight::Medium, th.color("palette.background"), b.2 - 28.0);
    }
}

/// What a [`row`] shows at its left.
#[derive(Clone, Copy)]
pub enum Art {
    /// An icon on a soft square; the color tints the square (a calendar's color,
    /// say), else it is the neutral one.
    Icon(IconFn, Option<Color>),
    /// A colored dot (8 px), with no square.
    Dot(Color),
}

/// A list row (LiteAura `widgetRow`): art, a title and an optional subtitle, cut to
/// fit. `trailing_w` keeps room at the right for something the caller draws
/// there. `hover` (0..=1) highlights a row that opens something.
#[allow(clippy::too_many_arguments)]
pub fn row(cv: &mut Canvas, text: &mut Text, r: R, art: Option<Art>, title: &str, sub: &str, trailing_w: f32, hover: f32) {
    if !cv.visible(r.0 - 4.0, r.1 - 2.0, r.2 + 8.0, r.3 + 4.0) {
        return;
    }
    let th = theme::current();
    if hover > 0.0 {
        widgets::highlight(cv, (r.0 - 4.0, r.1 - 2.0, r.2 + 8.0, r.3 + 4.0), 10.0, 0.06, hover);
    }
    let cy = r.1 + r.3 / 2.0;
    let mut x = r.0;
    match art {
        Some(Art::Icon(icon, tint)) => {
            let bg = match tint {
                Some(c) => fade(c, 0.22),
                None => th.color("control.button_secondary"),
            };
            let side = ART.min(r.3);
            fill_rrect(cv, x, cy - side / 2.0, side, side, 8.0, bg);
            icon(cv, x + side / 2.0, cy, 16.0, tint.unwrap_or(th.color("palette.muted")));
            x += side + 10.0;
        }
        Some(Art::Dot(c)) => {
            fill_circle(cv, x + 4.0, cy, 4.0, c);
            x += 8.0 + 10.0;
        }
        None => {}
    }
    let room = (r.0 + r.2 - trailing_w - x).max(0.0);
    let fg = th.color("palette.text");
    if sub.is_empty() {
        text.draw_fit(cv, title, x, (cy + TITLE * 0.36).round(), TITLE, Weight::Medium, fg, room);
    } else {
        // Two lines of 17 + 15 px, centered together.
        let top = cy - 16.0;
        text.draw_fit(cv, title, x, (top + 13.0).round(), TITLE, Weight::Medium, fg, room);
        text.draw_fit(cv, sub, x, (top + 30.0).round(), SUB, Weight::Regular, th.color("palette.muted"), room);
    }
}

/// Text size of a [`stat`]'s number for a card `card_h` tall (LiteAura
/// `clamp(26px, 22cqh, 52px)`).
pub fn stat_size(card_h: f32) -> f32 {
    (card_h * 0.22).clamp(26.0, 52.0)
}

/// A big number with a line under it (LiteAura `widgetStat`): unread mail,
/// updates. `size` from [`stat_size`]; (x, top) is its top left. Returns the
/// height it took.
#[allow(clippy::too_many_arguments)]
pub fn stat(cv: &mut Canvas, text: &mut Text, x: f32, top: f32, w: f32, size: f32, value: &str, label: &str, icon: Option<IconFn>) -> f32 {
    let th = theme::current();
    let base = (top + size * 0.82).round();
    text.draw_fit(cv, value, x, base, size, Weight::Medium, th.color("palette.text"), w);
    let ly = top + size + 2.0;
    let muted = th.color("palette.muted");
    let mut lx = x;
    if let Some(icon) = icon {
        icon(cv, lx + 6.5, ly + 8.0, 13.0, muted);
        lx += 18.0;
    }
    text.draw_fit(cv, label, lx, (ly + 12.0).round(), SUB, Weight::Regular, muted, (x + w - lx).max(0.0));
    size + 2.0 + 16.0
}

/// The initials of a name: the first letters of its first and last words,
/// upper-cased; `?` for an empty one (LiteAura's tile fallback).
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace();
    let first = words.next().and_then(|w| w.chars().next());
    let last = words.last().and_then(|w| w.chars().next());
    let out: String = first.into_iter().chain(last).flat_map(char::to_uppercase).collect();
    if out.is_empty() {
        "?".into()
    } else {
        out
    }
}

/// Places `n` tiles in `area` (LiteAura `widgetTiles`): `columns` per line, or as
/// many 52 px columns as fit when 0; only whole lines that fit are kept. Each
/// rectangle is a tile: the face on top, its line under it.
pub fn tiles_layout(area: R, n: usize, columns: usize, with_text: bool, out: &mut Vec<R>) {
    out.clear();
    let (gap_x, gap_y) = (8.0, 10.0);
    let cols = if columns > 0 { columns } else { (((area.2 + gap_x) / (52.0 + gap_x)).floor() as usize).max(1) };
    let cw = (area.2 - gap_x * (cols - 1) as f32) / cols as f32;
    let th = TILE + if with_text { 5.0 + 15.0 } else { 0.0 };
    let lines = (((area.3 + gap_y) / (th + gap_y)).floor() as usize).max(1);
    for i in 0..n.min(cols * lines) {
        let (c, l) = (i % cols, i / cols);
        out.push((area.0 + c as f32 * (cw + gap_x), area.1 + l as f32 * (th + gap_y), cw, th));
    }
}

/// One tile laid out by [`tiles_layout`]: a round face with an icon or `face`
/// (initials), and `label` under it when given.
#[allow(clippy::too_many_arguments)]
pub fn tile(cv: &mut Canvas, text: &mut Text, r: R, icon: Option<IconFn>, face: &str, label: &str, hover: bool) {
    let th = theme::current();
    let cx = r.0 + r.2 / 2.0;
    let rad = TILE / 2.0 * if hover { 1.06 } else { 1.0 };
    let cy = r.1 + TILE / 2.0;
    fill_circle(cv, cx, cy, rad, th.color("control.chip_active"));
    let fg = th.color("palette.text");
    match icon {
        Some(icon) => icon(cv, cx, cy, 18.0, fg),
        None => {
            text.draw_center(cv, face, cx, (cy + 15.0 * 0.36).round(), 15.0, Weight::Medium, fg);
        }
    }
    if !label.is_empty() {
        let w = text.width(label, 11.5, Weight::Regular).min(r.2);
        text.draw_fit(cv, label, (cx - w / 2.0).round(), (r.1 + TILE + 5.0 + 11.0).round(), 11.5, Weight::Regular, th.color("palette.muted"), r.2);
    }
}

/// Color of a round [`action`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Accent,
    Danger,
    Neutral,
}

impl Tone {
    /// The disc's color and its icon's.
    fn colors(self, th: &Theme) -> (Color, Color) {
        match self {
            Tone::Accent => (th.color("palette.accent"), th.color("palette.on_accent")),
            Tone::Danger => (th.color("palette.danger"), th.color("palette.text")),
            Tone::Neutral => (th.color("palette.text"), th.color("palette.background")),
        }
    }
}

/// A round action of diameter `d` centered on (cx, cy) with a catalog icon and
/// no glow: play over a cover, record in a small card. [`action`] is the big one.
#[allow(clippy::too_many_arguments)]
pub fn disc(cv: &mut Canvas, cx: f32, cy: f32, d: f32, name: &str, tone: Tone, hover: bool) {
    let (bg, fg) = tone.colors(&theme::current());
    fill_circle(cv, cx, cy, d / 2.0 * if hover { 1.05 } else { 1.0 }, bg);
    crate::icon::draw(cv, name, cx, cy, (d * 0.42).round().max(11.0), fg);
}

/// One big round action centered on (cx, cy), icon only (LiteAura
/// `widgetAction`): record, capture, play.
pub fn action(cv: &mut Canvas, cx: f32, cy: f32, icon: IconFn, tone: Tone, hover: bool) {
    let th = theme::current();
    let (bg, fg) = tone.colors(&th);
    let r = ACTION / 2.0 * if hover { 1.05 } else { 1.0 };
    if tone != Tone::Neutral && th.flag("style.shadows") {
        fill_circle(cv, cx, cy + 4.0, r + 2.0, fade(bg, 0.18));
    }
    fill_circle(cv, cx, cy, r, bg);
    icon(cv, cx, cy, 22.0, fg);
}

/// A thin progress bar (LiteAura `widgetMeter`), 4 px tall at the top of `r`;
/// `value` 0..=1.
pub fn meter(cv: &mut Canvas, r: R, value: f32) {
    let th = theme::current();
    let h = 4.0;
    fill_rrect(cv, r.0, r.1, r.2, h, 2.0, th.color("control.slider_track"));
    let v = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
    if v > 0.0 {
        fill_rrect(cv, r.0, r.1, (r.2 * v).max(h), h, 2.0, th.color("palette.accent"));
    }
}

/// How many rows of `heights`, `gap` apart, fit in `room` (LiteAura `fitRows`):
/// always at least one when there is any.
pub fn fit_rows(heights: impl IntoIterator<Item = f32>, gap: f32, room: f32) -> usize {
    let mut used = 0.0;
    let mut n = 0;
    for h in heights {
        let next = if n == 0 { h } else { used + gap + h };
        if n > 0 && next > room + 0.5 {
            break;
        }
        used = next;
        n += 1;
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials_like_liteaura() {
        assert_eq!(initials("Ada Lovelace"), "AL");
        assert_eq!(initials("  grace  brewster  hopper "), "GH");
        assert_eq!(initials("émile"), "É");
        assert_eq!(initials("   "), "?");
    }

    #[test]
    fn fit_rows_keeps_one() {
        assert_eq!(fit_rows([38.0, 38.0, 38.0], 6.0, 100.0), 2);
        assert_eq!(fit_rows([38.0, 38.0], 6.0, 82.0), 2);
        assert_eq!(fit_rows([80.0, 38.0], 6.0, 20.0), 1);
        assert_eq!(fit_rows(std::iter::empty(), 6.0, 20.0), 0);
    }

    #[test]
    fn tiles_fill_whole_lines() {
        let mut out = Vec::new();
        tiles_layout((0.0, 0.0, 200.0, 140.0), 10, 0, true, &mut out);
        // 200 px: three 52 px columns; 64 px tiles, 10 px apart: two lines.
        assert_eq!(out.len(), 6);
        assert_eq!(out[3].1, 74.0);
        tiles_layout((0.0, 0.0, 200.0, 10.0), 2, 4, false, &mut out);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn stat_size_is_clamped() {
        assert_eq!(stat_size(50.0), 26.0);
        assert_eq!(stat_size(1000.0), 52.0);
        assert!((stat_size(150.0) - 33.0).abs() < 1e-4);
    }

    #[test]
    fn empty_drops_a_button_that_does_not_fit() {
        let t = Text::new();
        let e = empty_layout(&t, (0.0, 0.0, 200.0, 40.0), Some("Open"));
        assert!(e.button.is_none());
        let e = empty_layout(&t, (0.0, 0.0, 200.0, 200.0), Some("Open"));
        let b = e.button.unwrap();
        assert!(b.1 + b.3 <= 200.0 && b.0 >= 0.0);
        assert!(e.icon.1 < e.line.1 && e.line.1 < b.1);
    }
}
