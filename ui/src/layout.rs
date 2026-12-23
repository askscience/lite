//! Settings-style forms: groups of rows, each a title, a description and a
//! control. LiteAura: `layout.js` (`controlGroup`, `controlCard`) with the
//! settings field rows of `web/js/settings/controls.js` (`field`, the
//! `.settings-label-text` and its hint).
//!
//! A group is a heading over a card; the card is made of rows. Each row is
//! laid out first ([`place`]: pure arithmetic, no drawing), then the app
//! paints its background ([`paint_row`]) and its control in the rectangle it
//! was given. When the row is too narrow for text beside the control, the
//! control goes under the text, full width up to its own (a phone layout).
//!
//! ```ignore
//! y += layout::heading(cv, &mut text, x, y, w, "Dock");
//! let row = Row { title: "Show the dock", desc: "", control: (SWITCH_W, SWITCH_H) };
//! let p = layout::place(&text, x, y, w, &row, &mut lines);
//! layout::paint_row(cv, &mut text, &p, &row, &lines, Pos::First, hover, found);
//! widgets::switch(cv, p.control.0, p.control.1, on);
//! y += p.r.3;
//! ```

use crate::canvas::{fill_rect, fill_rrect, paint, Canvas};
use crate::color::fade;
use crate::geom::R;
use crate::text::{self, Metrics, Text, Weight};
use crate::theme;
use crate::widgets;
use resvg::tiny_skia::{FillRule, Path, PathBuilder, Transform};

/// Inner padding at the sides of a row.
pub const PAD_X: f32 = 14.0;
/// Padding above and under a row's text.
pub const PAD_Y: f32 = 11.0;
/// The lowest a row is.
pub const ROW_MIN_H: f32 = 52.0;
/// Title and description sizes.
pub const TITLE: f32 = 14.0;
pub const DESC: f32 = 12.5;
pub const DESC_LINE: f32 = 17.0;
/// The least room for text beside a control; under it the control goes below.
pub const MIN_TEXT: f32 = 150.0;
/// Gap between the text and the control.
pub const GAP: f32 = 16.0;
/// A group heading's height (the eyebrow and the room under it).
pub const HEADING_H: f32 = 30.0;
/// Space between two groups.
pub const GROUP_GAP: f32 = 18.0;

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
    /// The whole row (its background).
    pub r: R,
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
}

/// Lays out `row` at (x, y) in a group `w` wide; `lines` receives the
/// description's wrapped ranges (reused, no allocation once grown).
pub fn place(m: &impl Metrics, x: f32, y: f32, w: f32, row: &Row, lines: &mut Vec<(usize, usize)>) -> Placed {
    let inner = (w - 2.0 * PAD_X).max(10.0);
    let (cw, ch) = row.control;
    let stacked = cw > 0.0 && inner - cw - GAP < MIN_TEXT;
    let text_w = if stacked || cw <= 0.0 { inner } else { inner - cw - GAP };
    lines.clear();
    if !row.desc.is_empty() {
        text::wrap(m, row.desc, DESC, Weight::Regular, text_w, lines);
    }
    let text_h = theme::line(19.0) + lines.len() as f32 * theme::line(DESC_LINE);
    let tx = x + PAD_X;
    if stacked {
        let cw = cw.min(inner);
        let h = PAD_Y + text_h + 8.0 + ch + PAD_Y;
        let control = (tx, y + PAD_Y + text_h + 8.0, cw, ch);
        return Placed { r: (x, y, w, h), control, stacked, text_x: tx, text_w };
    }
    let h = (text_h + 2.0 * PAD_Y).max(ROW_MIN_H).max(ch + 2.0 * PAD_Y - 4.0);
    let control = (x + w - PAD_X - cw, (y + (h - ch) / 2.0).round(), cw, ch);
    Placed { r: (x, y, w, h), control, stacked, text_x: tx, text_w }
}

/// The background of a row: the group's card, rounded at its ends, with a
/// hairline over every row but the first.
pub fn row_background(cv: &mut Canvas, r: R, pos: Pos) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let rad = (th.num("style.control_radius") + 2.0).min(r.3 / 2.0);
    let fill = th.color("control.group");
    let (top, bottom) = match pos {
        Pos::Only => (true, true),
        Pos::First => (true, false),
        Pos::Middle => (false, false),
        Pos::Last => (false, true),
    };
    match (top, bottom) {
        (true, true) => fill_rrect(cv, r.0, r.1, r.2, r.3, rad, fill),
        (false, false) => fill_rect(cv, r.0, r.1, r.2, r.3, fill),
        // One pass over the shape: the fill is translucent, so no overlap.
        _ => {
            if let Some(path) = part_path(r, rad, top) {
                cv.fill_path(&path, &paint(fill), FillRule::Winding, Transform::identity(), None);
            }
        }
    }
    if matches!(pos, Pos::Middle | Pos::Last) {
        fill_rect(cv, r.0 + PAD_X, r.1, r.2 - 2.0 * PAD_X, 1.0, th.color("control.separator"));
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
pub fn paint_row(cv: &mut Canvas, text: &mut Text, p: &Placed, row: &Row, lines: &[(usize, usize)], pos: Pos, hover: f32, found: f32) {
    let r = p.r;
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    row_background(cv, r, pos);
    let th = theme::current();
    if hover > 0.0 {
        widgets::highlight(cv, (r.0 + 3.0, r.1 + 3.0, r.2 - 6.0, r.3 - 6.0), th.num("style.control_radius"), 0.05, hover);
    }
    if found > 0.0 {
        fill_rrect(cv, r.0 + 2.0, r.1 + 2.0, r.2 - 4.0, r.3 - 4.0, th.num("style.control_radius"), fade(th.color("palette.accent"), 0.22 * found));
    }
    let text_h = theme::line(19.0) + lines.len() as f32 * theme::line(DESC_LINE);
    let top = if p.stacked { r.1 + PAD_Y } else { r.1 + ((r.3 - text_h) / 2.0).max(PAD_Y) };
    text.draw_fit(cv, row.title, p.text_x, (top + 14.0 + (theme::line(19.0) - 19.0) / 2.0).round(), TITLE, Weight::Medium, th.color("palette.text"), p.text_w);
    let muted = th.color("palette.muted");
    let mut y = top + theme::line(19.0) + DESC * 0.95 + (theme::line(DESC_LINE) - DESC_LINE) / 2.0;
    for &(a, b) in lines {
        if let Some(s) = row.desc.get(a..b) {
            text.draw(cv, s, p.text_x, y.round(), DESC, Weight::Regular, muted);
        }
        y += theme::line(DESC_LINE);
    }
}

/// A group's heading (LiteAura's `.settings-subhead`): small muted capitals
/// over the card. Returns the height it takes.
pub fn heading(cv: &mut Canvas, text: &mut Text, x: f32, y: f32, w: f32, title: &str) -> f32 {
    if cv.visible(x, y, w, HEADING_H) {
        let th = theme::current();
        text.draw_fit(cv, title, x + 4.0, y + 18.0, 12.0, Weight::Medium, th.color("palette.muted"), w - 8.0);
    }
    HEADING_H
}

/// A free card in a group (a preview, a grid of tiles): the group's fill.
pub fn group_card(cv: &mut Canvas, r: R, pos: Pos) {
    row_background(cv, r, pos);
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
        let row = Row { title: "Icon size", desc: "", control: (200.0, 28.0) };
        let p = place(&Fixed, 0.0, 0.0, 520.0, &row, &mut lines);
        assert!(!p.stacked);
        assert_eq!(p.r.3, ROW_MIN_H);
        assert_eq!(p.control.0, 520.0 - PAD_X - 200.0);
        let p = place(&Fixed, 0.0, 0.0, 320.0, &row, &mut lines);
        assert!(p.stacked);
        assert_eq!(p.control.0, PAD_X);
        assert!(p.control.1 > p.r.1 + PAD_Y);
        assert!(p.r.3 > ROW_MIN_H);
    }

    #[test]
    fn a_description_makes_the_row_taller() {
        let mut lines = Vec::new();
        let short = place(&Fixed, 0.0, 0.0, 500.0, &Row { title: "A", desc: "", control: (40.0, 22.0) }, &mut lines);
        let long = place(&Fixed, 0.0, 0.0, 500.0, &Row { title: "A", desc: &"word ".repeat(40), control: (40.0, 22.0) }, &mut lines);
        assert!(lines.len() > 1);
        assert!(long.r.3 > short.r.3);
    }

    #[test]
    fn positions() {
        assert_eq!(Pos::of(0, 1), Pos::Only);
        assert_eq!(Pos::of(0, 3), Pos::First);
        assert_eq!(Pos::of(1, 3), Pos::Middle);
        assert_eq!(Pos::of(2, 3), Pos::Last);
    }
}
