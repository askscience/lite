//! The small pieces the pages of every app are made of, on the page's soft fills and in
//! its accent: tiles, rows of a list and its column heads, events, letters in a square,
//! a ring with its figure, meters with their names, names and values in columns, and the
//! ground of a column at the side.
//!
//! ```ignore
//! parts::tile(cv, r);
//! parts::tile_title(cv, &mut text, r, "Memory");
//! parts::ring(cv, &mut text, (x, y, parts::RING, parts::RING), 0.41, "41%", "6.5 GB");
//! let h = parts::pairs(cv, &mut text, x + 124.0, y, 200.0, &[("In use", "6.5 GB"), ("Cache", "5.1 GB")]);
//! parts::meter_row(cv, &mut text, r, "CPU", 0.58, "58°");
//! // a list
//! parts::column_heads(cv, &mut text, head, &columns);
//! data::row_ground(cv, r, selected, hover);
//! parts::letter(cv, &mut text, (r.0 + parts::ROW_PAD, r.1 + 11.0, 36.0, 36.0), "B");
//! parts::row_text(cv, &mut text, r, r.0 + 62.0, room, "lite-browser", "user", selected);
//! ```

use resvg::tiny_skia::Color;

use crate::access::{self, Info, Role};
use crate::canvas::{fill_rect, fill_rrect, Canvas};
use crate::chart;
use crate::chrome::NARROW;
use crate::geom::R;
use crate::text::{baseline, Text, Weight};
use crate::theme;

/// From the sides of a page to what is on it.
pub fn page_pad(w: f32) -> f32 {
    if w <= NARROW { 20.0 } else { 34.0 }
}

// ---------- tiles ----------

/// Padding of a [`tile`], at its sides and at its top.
pub const TILE_X: f32 = 18.0;
pub const TILE_Y: f32 = 16.0;
/// The space between two tiles.
pub const TILE_GAP: f32 = 14.0;
const TILE_R: f32 = 16.0;
/// Under the title of a tile, from the tile's top: where its content starts.
pub const TILE_TITLED: f32 = 50.0;

/// A soft surface with no edge: a card of a page.
pub fn tile(cv: &mut Canvas, r: R) {
    let th = theme::current();
    fill_rrect(cv, r.0, r.1, r.2, r.3, th.round(TILE_R), th.color("palette.soft"));
}

/// The title of a tile, at its top.
pub fn tile_title(cv: &mut Canvas, text: &mut Text, r: R, title: &str) {
    let ink = theme::current().color("palette.text");
    text.draw_fit(cv, title, r.0 + TILE_X, baseline(r.1 + TILE_Y, 21.75, 15.0), 15.0, Weight::Bold, ink, r.2 - 2.0 * TILE_X);
}

// ---------- columns at the side ----------

/// Width of a column of sections at the left of a window ([`crate::sidecolumn`]), and of
/// one with the details of what is chosen at its right.
pub const SIDE_W: f32 = 250.0;
pub const SIDE_PAD: f32 = 12.0;
pub const DETAILS_PAD: f32 = 16.0;
/// Where the content of such a column starts: under the window's top.
pub const SIDE_TOP: f32 = 64.0;
pub const DETAILS_TOP: f32 = 76.0;

/// Width of the column of details of a window `w` wide; none in a narrow one, where the
/// details are a page of their own ([`crate::panes`]).
pub fn details_w(w: f32) -> Option<f32> {
    (w > NARROW).then_some(if w <= 960.0 { 270.0 } else { 320.0 })
}

/// The ground of a column at the side: soft, from the window's top to its foot, with no
/// line beside it.
pub fn side_ground(cv: &mut Canvas, r: R) {
    fill_rect(cv, r.0, r.1, r.2, r.3, theme::current().color("palette.soft"));
}

// ---------- rows ----------

/// From the edge of a row (its hover) to its content.
pub const ROW_PAD: f32 = 12.0;
/// Height of a row of one line, of two, and one line of it.
pub const ROW_ONE: f32 = 38.3;
pub const ROW_TWO: f32 = 58.6;
const LINE: f32 = 20.3;
const TITLE: f32 = 14.0;
pub const SMALL: f32 = 12.5;

/// The title of a row and a small line under it (may be empty) from `x`, in the middle of
/// `r`; in the accent when `on`.
#[allow(clippy::too_many_arguments)]
pub fn row_text(cv: &mut Canvas, text: &mut Text, r: R, x: f32, room: f32, title: &str, small: &str, on: bool) {
    let th = theme::current();
    let line = theme::line(LINE);
    let n = if small.is_empty() { 1.0 } else { 2.0 };
    let y = r.1 + (r.3 - n * line) / 2.0;
    let ink = if on { th.accent_ink() } else { th.color("palette.text") };
    text.draw_fit(cv, title, x, baseline(y, line, TITLE), TITLE, Weight::Medium, ink, room);
    if !small.is_empty() {
        text.draw_fit(cv, small, x, baseline(y + line, line, TITLE), SMALL, Weight::Regular, th.color("palette.muted"), room);
    }
}

/// A small muted text ending at `right`, in the middle of row `r`: a time, a size.
/// Returns its left edge.
pub fn row_note(cv: &mut Canvas, text: &mut Text, r: R, right: f32, note: &str) -> f32 {
    let ink = theme::current().color("palette.muted");
    text.draw_right(cv, note, right, baseline(r.1, r.3, SMALL), SMALL, Weight::Regular, ink)
}

/// A number ending at `right`, in the middle of row `r`.
pub fn row_figure(cv: &mut Canvas, text: &mut Text, r: R, right: f32, figure: &str) -> f32 {
    let ink = theme::current().color("palette.text");
    text.draw_right(cv, figure, right, baseline(r.1, r.3, TITLE), TITLE, Weight::Regular, ink)
}

/// One letter for what has no picture, in the accent on a soft square.
pub fn letter(cv: &mut Canvas, text: &mut Text, r: R, letter: &str) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    fill_rrect(cv, r.0, r.1, r.2, r.3, th.round(if r.3 >= 50.0 { 20.0 } else { 11.0 }), th.color("palette.soft2"));
    let size = if r.3 >= 50.0 { (r.3 * 0.406).round() } else { (r.3 * 0.39).round().max(10.0) };
    text.draw_center(cv, letter, r.0 + r.2 / 2.0, baseline(r.1, r.3, size), size, Weight::Bold, th.accent_ink());
}

/// The letter of `name` for [`letter`].
pub fn letter_of(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into())
}

/// The name over a column of a list.
#[derive(Clone, Copy, Debug)]
pub struct ColumnHead<'a> {
    pub label: &'a str,
    /// Where the column is across the window.
    pub x: f32,
    pub w: f32,
    /// Its values end at its right edge (numbers).
    pub end: bool,
    /// The list is in the order of this one.
    pub sorted: bool,
    pub hover: f32,
}

/// Paints the names over the columns of a list, in a row `y`, `h`; a press on one
/// (`x`, `w`) sorts by it.
pub fn column_heads(cv: &mut Canvas, text: &mut Text, y: f32, h: f32, heads: &[ColumnHead]) {
    let th = theme::current();
    let (muted, ink) = (th.color("palette.muted"), th.color("palette.text"));
    for c in heads {
        access::add(cv, (c.x, y, c.w, h), || Info::button(c.label).on(c.sorted));
        let (w, col) = if c.sorted { (Weight::Bold, th.accent_ink()) } else { (Weight::Regular, crate::color::mix(muted, ink, c.hover)) };
        let at = baseline(y, h, SMALL);
        if c.end {
            let s = text.fit(c.label, SMALL, w, c.w);
            text.draw_right(cv, &s, c.x + c.w, at, SMALL, w, col);
        } else {
            text.draw_fit(cv, c.label, c.x, at, SMALL, w, col, c.w);
        }
    }
}

/// Something of a calendar in `r`: a wash and a strip of its own `color`, a title and a
/// small line.
#[allow(clippy::too_many_arguments)]
pub fn event(cv: &mut Canvas, text: &mut Text, r: R, color: Color, title: &str, small: &str, hover: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    access::add(cv, r, || Info::new(Role::Row, title));
    let _q = access::quiet(cv);
    let th = theme::current();
    let (wash, strip) = crate::tint::wash(color);
    let radius = th.round(13.0);
    fill_rrect(cv, r.0, r.1, r.2, r.3, radius, wash);
    crate::widgets::highlight(cv, r, radius, 0.05, hover);
    fill_rrect(cv, r.0 + 14.0, r.1 + 11.0, 4.0, (r.3 - 22.0).max(4.0), 2.0, strip);
    let x = r.0 + 30.0;
    row_text(cv, text, r, x, r.0 + r.2 - 12.0 - x, title, small, false);
}

/// Height of an [`event`] with two lines.
pub const EVENT_H: f32 = 62.6;

// ---------- figures ----------

/// Side of a [`ring`].
pub const RING: f32 = 104.0;
const RING_W: f32 = 10.0;

/// A ring filled to `frac` from the top, with a figure and a small line inside.
pub fn ring(cv: &mut Canvas, text: &mut Text, r: R, frac: f32, figure: &str, small: &str) {
    ring_toned(cv, text, r, frac, chart::Tone::Normal, figure, small);
}

/// A [`ring`] in the color of `tone`: something nearly full.
#[allow(clippy::too_many_arguments)]
pub fn ring_toned(cv: &mut Canvas, text: &mut Text, r: R, frac: f32, tone: chart::Tone, figure: &str, small: &str) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let d = r.2.min(r.3);
    let (cx, cy, mid) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, (d - RING_W) / 2.0);
    let top = -std::f32::consts::FRAC_PI_2;
    let turn = std::f32::consts::TAU;
    crate::dial::stroke_ring(cv, cx, cy, mid, top, top + turn, RING_W, th.color("palette.soft2"));
    let frac = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    crate::dial::stroke_ring(cv, cx, cy, mid, top, top + turn * frac, RING_W, chart::tone_color(tone, th.color("palette.accent")));
    let k = d / RING;
    let (big, low) = ((20.0 * k).round(), (11.7 * k).max(10.0));
    let (bh, sh) = (big * 1.2, if small.is_empty() { 0.0 } else { low * 1.2 });
    let y = cy - (bh + sh) / 2.0;
    text.draw_center(cv, figure, cx, baseline(y, bh, big), big, Weight::Bold, th.color("palette.text"));
    if !small.is_empty() {
        let s = text.fit(small, low, Weight::Regular, d - 2.0 * RING_W - 8.0);
        text.draw_center(cv, &s, cx, baseline(y + bh, sh, low), low, Weight::Regular, th.color("palette.muted"));
    }
}

/// Height of a [`meter_row`].
pub const METER_ROW: f32 = 30.3;

/// A name, a line filled to `frac` and a value, across `r`.
pub fn meter_row(cv: &mut Canvas, text: &mut Text, r: R, label: &str, frac: f32, tone: chart::Tone, value: &str) {
    let th = theme::current();
    let (label_w, value_w) = (86.0_f32.min(r.2 * 0.35), 34.0_f32.max(text.width(value, TITLE, Weight::Medium)));
    text.draw_fit(cv, label, r.0, baseline(r.1, r.3, TITLE), TITLE, Weight::Regular, th.color("palette.muted"), label_w);
    let w = (r.2 - label_w - value_w - 24.0).max(0.0);
    chart::meter(cv, (r.0 + label_w + 12.0, (r.1 + r.3 / 2.0 - 2.0).round(), w, chart::METER_H), frac, tone);
    text.draw_right(cv, value, r.0 + r.2, baseline(r.1, r.3, TITLE), TITLE, Weight::Medium, th.color("palette.text"));
}

/// Height of a row of [`pairs`] with the space under it.
pub const PAIR_ROW: f32 = 25.3;

/// Names and their values in two columns from (`x`, `y`), `w` wide, a row each `row`
/// apart ([`PAIR_ROW`]; 29.3 in a column of details). Returns the height.
#[allow(clippy::too_many_arguments)]
pub fn pairs(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, row: f32, list: &[(&str, &str)]) -> f32 {
    let th = theme::current();
    let names = list.iter().map(|(k, _)| text.width(k, TITLE, Weight::Regular)).fold(0.0, f32::max).min(w * 0.6);
    let row = theme::line(row);
    for (i, (k, v)) in list.iter().enumerate() {
        let at = baseline(y + i as f32 * row, LINE, TITLE);
        text.draw_fit(cv, k, x, at, TITLE, Weight::Regular, th.color("palette.muted"), names + 1.0);
        text.draw_fit(cv, v, x + names + 14.0, at, TITLE, Weight::Medium, th.color("palette.text"), (w - names - 14.0).max(10.0));
    }
    list.len() as f32 * row
}

/// Height of a [`pairs_line`].
pub const PAIRS_LINE: f32 = LINE;

/// Names and their values side by side on one line of a tile, sharing `w` out.
pub fn pairs_line(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, list: &[(&str, &str)]) {
    const GAP: f32 = 14.0;
    if list.is_empty() {
        return;
    }
    let th = theme::current();
    let n = list.len() as f32;
    let names: f32 = list.iter().map(|(k, _)| text.width(k, TITLE, Weight::Regular)).sum();
    let room = ((w - names - (2.0 * n - 1.0) * GAP) / n).max(20.0);
    let at = baseline(y, theme::line(LINE), TITLE);
    let mut x = x;
    for (k, v) in list {
        x = text.draw(cv, k, x, at, TITLE, Weight::Regular, th.color("palette.muted")) + GAP;
        text.draw_fit(cv, v, x, at, TITLE, Weight::Medium, th.color("palette.text"), room);
        x += room + GAP;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use resvg::tiny_skia::Pixmap;

    #[test]
    fn a_ring_fills_from_the_top_clockwise() {
        let mut pm = Pixmap::new(104, 104).unwrap();
        let mut text = Text::new();
        ring(&mut Canvas::new(pm.as_mut(), 0, 0, 104, 104), &mut text, (0.0, 0.0, RING, RING), 0.25, "", "");
        let a = |x: u32, y: u32| pm.pixel(x, y).unwrap().alpha();
        assert!(a(85, 18) > 240, "the first quarter is filled");
        assert!((10..120).contains(&a(18, 85)), "the rest is its track");
        assert_eq!(a(52, 30), 0);
    }

    #[test]
    fn letters() {
        assert_eq!(letter_of("lite-music"), "L");
        assert_eq!(letter_of("(sd-pam)"), "S");
        assert_eq!(letter_of(""), "?");
    }
}
