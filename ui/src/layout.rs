//! Settings-style forms: groups of rows, each a title, a description and a
//! control. LiteAura: `layout.js` (`controlGroup`, `controlCard`) with the
//! settings field rows of `web/js/settings/controls.js` (`field`, the
//! `.settings-label-text` and its hint).
//!
//! A group is a card (a [`crate::parts::tile`]) made of rows, with a title at its top or
//! none. Each row is laid out first ([`place`]: pure arithmetic, no drawing), then the app
//! paints its background ([`paint_row`]) and its control in the rectangle it was given.
//! When there is no room beside the text, the control goes under it.
//!
//! ```ignore
//! y += layout::heading(cv, &mut text, x, y, w, "Dock");
//! let row = Row { title: "Show the dock", desc: "", control: (SWITCH_W, SWITCH_H) };
//! // The title is the card's first part: the rows under it come after it.
//! let p = layout::place(&text, x, y, w, &row, Pos::First.titled(), &mut lines);
//! layout::paint_row(cv, &mut text, &p, &row, &lines, hover, found);
//! widgets::switch(cv, p.control.0, p.control.1, on);
//! y += p.r.3;
//! ```
//!
//! A row whose control is as wide as the card and that is alone in it (a slider) is a tile
//! with its name as its title. For what is no row, [`Tiles`] draws the cards of content
//! whose height is known only once it is drawn.

use crate::canvas::{fill_rect, fill_rrect, paint, Canvas};
use crate::color::fade;
use crate::geom::R;
use crate::parts;
use crate::text::{self, Metrics, Text, Weight};
use crate::theme;
use crate::widgets;
use resvg::tiny_skia::{FillRule, Path, PathBuilder, Transform};

/// Inner padding at the sides of a card.
pub const PAD_X: f32 = parts::TILE_X;
/// Padding above and under a row's text.
pub const PAD_Y: f32 = 9.0;
/// The room a card has over its first row and under its last one.
pub const EDGE: f32 = parts::TILE_Y;
/// The lowest a row is, without the card's edges.
pub const ROW_MIN_H: f32 = 44.0;
/// Title and description sizes.
pub const TITLE: f32 = 14.0;
pub const TITLE_LINE: f32 = 20.3;
pub const DESC: f32 = 12.5;
pub const DESC_LINE: f32 = 18.1;
/// The least room for text beside a control; under it the control goes below.
pub const MIN_TEXT: f32 = 80.0;
/// Gap between the text and the control.
pub const GAP: f32 = 14.0;
/// The height of a group's title: the top of its card.
pub const HEADING_H: f32 = parts::TILE_TITLED - PAD_Y;
/// Space between two groups.
pub const GROUP_GAP: f32 = 12.0;

/// A row's content: the title, a description (may be empty) and the size of
/// its control (`(0, 0)`: none, a row that only says something or links).
#[derive(Clone, Copy, Debug)]
pub struct Row<'a> {
    pub title: &'a str,
    pub desc: &'a str,
    pub control: (f32, f32),
}

/// Where a row and its control are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    /// The whole row (its background), with the card's edge over the first and under the
    /// last one.
    pub r: R,
    /// The row itself: its hover.
    pub inner: R,
    pub pos: Pos,
    /// The control's rectangle.
    pub control: R,
    /// The control is under the text.
    pub stacked: bool,
    /// Where the text column is (x, width).
    pub text_x: f32,
    pub text_w: f32,
}

/// The row's place in its group: its background rounds the group's corners.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pos {
    Only,
    First,
    Middle,
    Last,
}

impl Pos {
    /// The position of row `i` of `n`.
    pub fn of(i: usize, n: usize) -> Pos {
        match (i, n) {
            (_, 0 | 1) => Pos::Only,
            (0, _) => Pos::First,
            (i, n) if i + 1 == n => Pos::Last,
            _ => Pos::Middle,
        }
    }

    /// The same row in a card that starts with a title ([`heading`]).
    pub fn titled(self) -> Pos {
        match self {
            Pos::First => Pos::Middle,
            Pos::Only => Pos::Last,
            p => p,
        }
    }

    fn first(self) -> bool {
        matches!(self, Pos::First | Pos::Only)
    }

    fn last(self) -> bool {
        matches!(self, Pos::Last | Pos::Only)
    }
}

/// Whether `row` is a tile of its own: alone, its control as wide as the card.
fn alone(row: &Row, inner: f32, pos: Pos) -> bool {
    pos == Pos::Only && row.control.0 >= inner
}

/// Lays out `row` at (x, y) in a group `w` wide; `lines` receives the
/// description's wrapped ranges (reused, no allocation once grown).
pub fn place(m: &impl Metrics, x: f32, y: f32, w: f32, row: &Row, pos: Pos, lines: &mut Vec<(usize, usize)>) -> Placed {
    let inner = (w - 2.0 * PAD_X).max(10.0);
    let (cw, ch) = row.control;
    // The title is never cut for a control that can go under it.
    let least = m.width(row.title, TITLE, Weight::Medium).max(MIN_TEXT).min(inner);
    let stacked = cw > 0.0 && inner - cw - GAP < least;
    let text_w = if stacked || cw <= 0.0 { inner } else { inner - cw - GAP };
    lines.clear();
    if !row.desc.is_empty() {
        text::wrap(m, row.desc, DESC, Weight::Regular, text_w, lines);
    }
    let text_h = text_height(row, lines.len());
    let tx = x + PAD_X;
    let top = if pos.first() { EDGE } else { 0.0 };
    let foot = if pos.last() { EDGE } else { 0.0 };
    let pad = if alone(row, inner, pos) { 0.0 } else { PAD_Y };
    let under = if text_h > 0.0 { 8.0 } else { 0.0 };
    let h = if stacked { text_h + under + ch + 2.0 * pad } else { (text_h.max(ch) + 2.0 * PAD_Y).max(ROW_MIN_H) }.round();
    let iy = y + top;
    let control = if stacked { (tx, (iy + pad + text_h + under).round(), cw.min(inner), ch) } else { (x + w - PAD_X - cw, (iy + (h - ch) / 2.0).round(), cw, ch) };
    Placed { r: (x, y, w, top + h + foot), inner: (x, iy, w, h), pos, control, stacked, text_x: tx, text_w }
}

fn text_height(row: &Row, lines: usize) -> f32 {
    let title = if row.title.is_empty() { 0.0 } else { theme::line(TITLE_LINE) };
    title + lines as f32 * theme::line(DESC_LINE)
}

/// The background of a row: the group's soft surface, rounded at its ends, with no line
/// between the rows.
pub fn row_background(cv: &mut Canvas, r: R, pos: Pos) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let rad = th.round(16.0).min(r.3 / 2.0);
    let fill = th.color("control.group");
    match (pos.first(), pos.last()) {
        (true, true) => fill_rrect(cv, r.0, r.1, r.2, r.3, rad, fill),
        (false, false) => fill_rect(cv, r.0, r.1, r.2, r.3, fill),
        // One pass over the shape: the fill is translucent, so no overlap.
        _ => {
            if let Some(path) = part_path(r, rad, pos.first()) {
                cv.fill_path(&path, &paint(fill), FillRule::Winding, Transform::identity(), None);
            }
        }
    }
}

/// A rectangle with only its top (or only its bottom) corners rounded.
fn part_path(r: R, rad: f32, top: bool) -> Option<Path> {
    let (x, y, w, h) = r;
    let k = rad * 0.447_715;
    let mut pb = PathBuilder::new();
    if top {
        pb.move_to(x, y + h);
        pb.line_to(x, y + rad);
        pb.cubic_to(x, y + k, x + k, y, x + rad, y);
        pb.line_to(x + w - rad, y);
        pb.cubic_to(x + w - k, y, x + w, y + k, x + w, y + rad);
        pb.line_to(x + w, y + h);
    } else {
        pb.move_to(x, y);
        pb.line_to(x + w, y);
        pb.line_to(x + w, y + h - rad);
        pb.cubic_to(x + w, y + h - k, x + w - k, y + h, x + w - rad, y + h);
        pb.line_to(x + rad, y + h);
        pb.cubic_to(x + k, y + h, x, y + h - k, x, y + h - rad);
    }
    pb.close();
    pb.finish()
}

/// Paints a placed row: background, hover, the "found" mark of a search
/// (`found` 0..1, fading), title and description. The control is the app's.
#[allow(clippy::too_many_arguments)]
pub fn paint_row(cv: &mut Canvas, text: &mut Text, p: &Placed, row: &Row, lines: &[(usize, usize)], hover: f32, found: f32) {
    let r = p.r;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    row_background(cv, r, p.pos);
    let th = theme::current();
    let i = p.inner;
    let ground = (i.0 + PAD_X - parts::ROW_PAD, i.1, i.2 - 2.0 * (PAD_X - parts::ROW_PAD), i.3);
    if hover > 0.0 {
        widgets::highlight(cv, ground, th.round(11.0), 0.05, hover);
    }
    if found > 0.0 {
        fill_rrect(cv, ground.0, ground.1, ground.2, ground.3, th.round(11.0), fade(th.color("palette.accent"), 0.22 * found));
    }
    let alone = alone(row, p.r.2 - 2.0 * PAD_X, p.pos);
    let mut y = match (p.stacked, alone) {
        (true, true) => i.1,
        (true, false) => i.1 + PAD_Y,
        _ => i.1 + (i.3 - text_height(row, lines.len())) / 2.0,
    };
    if !row.title.is_empty() {
        let line = theme::line(TITLE_LINE);
        let weight = if alone { Weight::Bold } else { Weight::Medium };
        text.draw_fit(cv, row.title, p.text_x, text::baseline(y, line, TITLE), TITLE, weight, th.color("palette.text"), p.text_w);
        y += line;
    }
    let muted = th.color("palette.muted");
    let line = theme::line(DESC_LINE);
    for &(a, b) in lines {
        if let Some(s) = row.desc.get(a..b) {
            text.draw(cv, s, p.text_x, text::baseline(y, line, DESC), DESC, Weight::Regular, muted);
        }
        y += line;
    }
}

/// A group's title: the top of its card. Returns the height it takes; the rows after it are
/// placed as [`Pos::titled`].
pub fn heading(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, title: &str) -> f32 {
    let r = (x, y, w, HEADING_H);
    if cv.visible(x, y, w, HEADING_H) {
        row_background(cv, r, Pos::First);
        parts::tile_title(cv, text, r, title);
    }
    HEADING_H
}

/// The height of a [`section`].
pub const SECTION_H: f32 = 48.0;

/// The title of a part of a page that is made of cards of its own.
pub fn section(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, title: &str) -> f32 {
    if cv.visible(x, y, w, SECTION_H) {
        text.draw_fit(cv, title, x, text::baseline(y + 10.0, 26.0, 18.0), 18.0, Weight::Bold, theme::current().color("palette.text"), w);
    }
    SECTION_H
}

/// A free card in a group (a preview, a grid of tiles): the group's fill.
pub fn group_card(cv: &mut Canvas, r: R, pos: Pos) {
    row_background(cv, r, pos);
}

/// Cards around content whose height is known once it is drawn: each one is painted as high
/// as it was the last time, and [`Tiles::end`] says when that was wrong and the page is to
/// be painted again.
///
/// ```ignore
/// tiles.begin();
/// let mut y = tiles.open(cv, &mut text, x, y, w, "Speech");   // where the content starts
/// y = /* fields, from x + PAD_X, w - 2 PAD_X wide */;
/// y = tiles.close(y);                                         // where the next tile starts
/// if tiles.end() { cx.mark(id) }
/// ```
#[derive(Debug, Default)]
pub struct Tiles {
    heights: Vec<f32>,
    at: usize,
    top: f32,
    stale: bool,
}

impl Tiles {
    pub fn begin(&mut self) {
        self.at = 0;
        self.stale = false;
    }

    /// Starts the next card at (`x`, `y`), with a title or none (""); returns where its
    /// content starts.
    pub fn open(&mut self, cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, title: &str) -> f32 {
        self.top = y;
        let r = (x, y, w, self.heights.get(self.at).copied().unwrap_or(0.0));
        if r.3 > 0.0 && cv.visible(r.0, r.1, r.2, r.3) {
            parts::tile(cv, r);
            if !title.is_empty() {
                parts::tile_title(cv, text, r, title);
            }
        }
        y + if title.is_empty() { EDGE } else { parts::TILE_TITLED }
    }

    /// Ends the card with its content down to `y`; returns where the next one starts.
    pub fn close(&mut self, y: f32) -> f32 {
        let h = (y + EDGE - self.top).round();
        match self.heights.get_mut(self.at) {
            Some(was) => {
                self.stale |= *was != h;
                *was = h;
            }
            None => {
                self.stale = true;
                self.heights.push(h);
            }
        }
        self.at += 1;
        self.top + h + GROUP_GAP
    }

    /// Whether a card was painted with the wrong height: paint once more.
    pub fn end(&mut self) -> bool {
        self.heights.truncate(self.at);
        std::mem::take(&mut self.stale)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed;
    impl Metrics for Fixed {
        fn adv(&self, _: char, _: f32, _: Weight) -> f32 {
            7.0
        }
    }

    #[test]
    fn a_control_sits_beside_the_text_until_it_is_too_narrow() {
        let mut lines = Vec::new();
        let row = Row { title: "Icon size", desc: "", control: (200.0, 26.0) };
        let p = place(&Fixed, 0.0, 0.0, 520.0, &row, Pos::Middle, &mut lines);
        assert!(!p.stacked);
        assert_eq!(p.r.3, ROW_MIN_H);
        assert_eq!(p.control.0, 520.0 - PAD_X - 200.0);
        let p = place(&Fixed, 0.0, 0.0, 320.0, &row, Pos::Middle, &mut lines);
        assert!(p.stacked);
        assert_eq!(p.control.0, PAD_X);
        assert!(p.control.1 > p.r.1 + PAD_Y);
        assert!(p.r.3 > ROW_MIN_H);
    }

    #[test]
    fn a_description_makes_the_row_taller() {
        let mut lines = Vec::new();
        let short = place(&Fixed, 0.0, 0.0, 500.0, &Row { title: "A", desc: "", control: (40.0, 22.0) }, Pos::Middle, &mut lines);
        let long = place(&Fixed, 0.0, 0.0, 500.0, &Row { title: "A", desc: &"word ".repeat(40), control: (40.0, 22.0) }, Pos::Middle, &mut lines);
        assert!(lines.len() > 1);
        assert!(long.r.3 > short.r.3);
    }

    #[test]
    fn positions() {
        assert_eq!(Pos::of(0, 1), Pos::Only);
        assert_eq!(Pos::of(0, 3), Pos::First);
        assert_eq!(Pos::of(1, 3), Pos::Middle);
        assert_eq!(Pos::of(2, 3), Pos::Last);
        assert_eq!((Pos::First.titled(), Pos::Only.titled(), Pos::Last.titled()), (Pos::Middle, Pos::Last, Pos::Last));
    }

    #[test]
    fn the_first_and_the_last_row_have_the_edge_of_the_card() {
        let mut lines = Vec::new();
        let row = Row { title: "A", desc: "", control: (44.0, 26.0) };
        let mut at = |pos| place(&Fixed, 0.0, 0.0, 500.0, &row, pos, &mut lines);
        assert_eq!(at(Pos::Middle).r.3, ROW_MIN_H);
        assert_eq!((at(Pos::First).r.3, at(Pos::First).inner.1), (ROW_MIN_H + EDGE, EDGE));
        assert_eq!(at(Pos::Only).r.3, ROW_MIN_H + 2.0 * EDGE);
        // A slider alone in its card stands right under its name.
        let wide = Row { title: "A", desc: "", control: (464.0, 26.0) };
        let p = place(&Fixed, 0.0, 0.0, 500.0, &wide, Pos::Only, &mut lines);
        assert!(p.stacked && p.r.3 < 90.0 && p.control.3 == 26.0, "{p:?}");
    }

    #[test]
    fn a_title_is_not_cut_for_its_control() {
        let mut lines = Vec::new();
        let row = Row { title: "Colour from the content", desc: "", control: (218.0, 30.0) };
        assert!(place(&Fixed, 0.0, 0.0, 350.0, &row, Pos::Middle, &mut lines).stacked);
        assert!(!place(&Fixed, 0.0, 0.0, 572.0, &row, Pos::Middle, &mut lines).stacked);
    }

    #[test]
    fn tiles_learn_their_height() {
        let mut t = Tiles::default();
        for (round, stale) in [(0, true), (1, false), (2, false)] {
            t.begin();
            t.top = 10.0;
            assert_eq!(t.close(60.0), 10.0 + 66.0 + GROUP_GAP, "{round}");
            assert_eq!(t.end(), stale, "{round}");
        }
    }
}
