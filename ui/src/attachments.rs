//! Files that go with a message: a tile for a picture or a page, a card with
//! an icon, the name and a line under it for the rest. [`flow`] lays them out
//! in rows, [`paint`] draws one.

use crate::canvas::fill_rrect;
use crate::geom::R;
use crate::icon;
use crate::text::{Text, Weight};
use crate::{theme, Canvas};

/// The side of a tile and the height of a card.
pub const CHIP_H: f32 = 56.0;
/// A card's width.
pub const CARD_W: f32 = 200.0;
/// The corners.
pub const RADIUS: f32 = 10.0;
/// The room of the button that takes a file away.
const REMOVE: f32 = 20.0;
pub const GAP: f32 = 6.0;

/// Where the button that takes a file away is, on the corner of `r`.
pub fn remove_rect(r: R) -> R {
    (r.0 + r.2 - REMOVE + 4.0, r.1 - 4.0, REMOVE, REMOVE)
}

/// Rects for items of these sizes in rows `w` wide, each row against the right
/// edge when `right`, and the height they take. An item never is wider than `w`.
pub fn flow(sizes: &[(f32, f32)], w: f32, right: bool) -> (Vec<R>, f32) {
    let mut out: Vec<R> = Vec::with_capacity(sizes.len());
    let (mut x, mut y, mut row_h, mut start) = (0.0f32, 0.0f32, 0.0f32, 0usize);
    let shift = |out: &mut [R], used: f32| {
        if right {
            for r in out {
                r.0 += w - used;
            }
        }
    };
    for &(iw, ih) in sizes {
        let iw = iw.min(w);
        if x > 0.0 && x + iw > w {
            shift(&mut out[start..], x - GAP);
            start = out.len();
            (x, y, row_h) = (0.0, y + row_h + GAP, 0.0);
        }
        out.push((x, y, iw, ih));
        x += iw + GAP;
        row_h = row_h.max(ih);
    }
    if x > 0.0 {
        shift(&mut out[start..], x - GAP);
        y += row_h;
    }
    (out, y)
}

/// One file as it is shown.
pub struct Chip<'a> {
    pub name: &'a str,
    /// Under the name on a card.
    pub line: &'a str,
    pub icon: &'a str,
    /// Its picture, as large as the tile in device pixels.
    pub picture: Option<&'a resvg::tiny_skia::Pixmap>,
    /// A picture's tile: the picture alone, an icon while it is made.
    pub tile: bool,
    /// The button that takes it away, and how much the pointer is on it.
    pub remove: Option<f32>,
}

/// Draws a chip in `r`; `hover` is how much the pointer is on it.
pub fn paint(cv: &mut Canvas, text: &mut Text, r: R, chip: &Chip, hover: f32) {
    let th = theme::current();
    let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
    if chip.tile {
        match chip.picture {
            Some(pm) => crate::image::blend_scaled(cv, pm.as_ref(), r, 1.0),
            None => {
                fill_rrect(cv, r.0, r.1, r.2, r.3, RADIUS, th.color("palette.tone"));
                icon::draw(cv, chip.icon, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, 22.0, muted);
            }
        }
    } else {
        fill_rrect(cv, r.0, r.1, r.2, r.3, RADIUS, th.color("palette.tone"));
        let side = r.3 - 12.0;
        let pic = (r.0 + 6.0, r.1 + 6.0, side, side);
        match chip.picture {
            Some(pm) => crate::image::blend_scaled(cv, pm.as_ref(), pic, 1.0),
            None => {
                icon::draw(cv, chip.icon, pic.0 + side / 2.0, pic.1 + side / 2.0, 22.0, accent);
            }
        }
        let x = pic.0 + side + 8.0;
        let room = (r.0 + r.2 - 10.0 - x).max(0.0);
        let cy = r.1 + r.3 / 2.0;
        text.draw_fit(cv, chip.name, x, (cy - 3.0).round(), 13.0, Weight::Medium, fg, room);
        text.draw_fit(cv, chip.line, x, (cy + 14.0).round(), 11.5, Weight::Regular, muted, room);
    }
    crate::widgets::highlight(cv, r, RADIUS, 0.08, hover);
    if let Some(on) = chip.remove {
        let b = remove_rect(r);
        fill_rrect(cv, b.0, b.1, b.2, b.3, b.2 / 2.0, th.color("palette.panel"));
        crate::widgets::highlight(cv, b, b.2 / 2.0, 0.14, on);
        crate::icons::close(cv, b.0 + b.2 / 2.0, b.1 + b.3 / 2.0, 12.0, fg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_wrap_and_keep_to_the_side() {
        let (r, h) = flow(&[(56.0, 56.0), (200.0, 56.0), (56.0, 56.0)], 300.0, false);
        assert_eq!(h, 56.0 * 2.0 + GAP);
        assert_eq!((r[0].0, r[1].0, r[2].0, r[2].1), (0.0, 62.0, 0.0, 62.0));
        let (r, _) = flow(&[(56.0, 56.0)], 300.0, true);
        assert_eq!(r[0].0 + r[0].2, 300.0);
        assert_eq!(flow(&[(500.0, 10.0)], 100.0, false).0[0].2, 100.0);
        assert_eq!(flow(&[], 100.0, false).1, 0.0);
    }
}
