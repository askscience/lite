//! A color palette popup (LiteAura's swatch popovers in Word and Calc): rows of
//! ready colors, an "Automatic" (or "None") row on top and a custom color at the end.
//!
//! [`dot`] is one color of a row laid out in the page itself (LiteAura's
//! `swatches`), placed with [`crate::data::flow`].

use resvg::tiny_skia::Color;

use crate::access::{self, Info, Role};
use crate::canvas::{fill_circle, fill_rrect, Canvas};
use crate::color::fade;
use crate::text::{Text, Weight};
use crate::{icons, inside, overlay, theme, widgets, R};

/// Side of a [`dot`].
pub const DOT: f32 = 28.0;

/// A round swatch in `r`: `color`, or a crossed circle for none. The chosen one
/// has a ring in the accent.
pub fn dot(cv: &mut Canvas, r: R, color: Option<Color>, chosen: bool, hover: f32) {
    if !cv.visible(r.0, r.1, r.2, r.3) {
        return;
    }
    let th = theme::current();
    let (cx, cy, rad) = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0, r.2 / 2.0);
    if chosen {
        fill_circle(cv, cx, cy, rad, th.color("palette.accent"));
        fill_circle(cv, cx, cy, rad - 2.0, th.color("palette.panel"));
    } else if hover > 0.0 {
        fill_circle(cv, cx, cy, rad, fade(th.color("palette.text"), 0.18 * hover));
    }
    fill_circle(cv, cx, cy, rad - 3.5, th.color("control.field_border"));
    fill_circle(cv, cx, cy, rad - 4.5, color.unwrap_or_else(|| th.color("palette.panel")));
    if color.is_none() {
        icons::close(cv, cx, cy, rad, th.color("palette.muted"));
    }
}

const CELL: f32 = 24.0;
const GAP: f32 = 4.0;
const PAD: f32 = 10.0;
const ROW: f32 = 30.0;
const COLS: usize = 8;

/// Ink colors, light to dark in each column.
pub const COLORS: [[u8; 3]; 40] = [
    [0, 0, 0], [68, 68, 68], [102, 102, 102], [153, 153, 153], [187, 187, 187], [221, 221, 221], [243, 243, 243], [255, 255, 255],
    [192, 0, 0], [230, 81, 0], [191, 144, 0], [56, 118, 29], [19, 121, 121], [17, 85, 204], [90, 50, 160], [166, 28, 110],
    [229, 57, 53], [251, 140, 0], [253, 216, 53], [67, 160, 71], [0, 172, 193], [30, 136, 229], [126, 87, 194], [216, 27, 96],
    [239, 154, 154], [255, 204, 128], [255, 241, 118], [165, 214, 167], [128, 222, 234], [144, 202, 249], [179, 157, 219], [244, 143, 177],
    [255, 235, 238], [255, 243, 224], [255, 253, 231], [232, 245, 233], [224, 247, 250], [227, 242, 253], [237, 231, 246], [252, 228, 236],
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    /// The first row: automatic, or no color.
    Auto,
    Color([u8; 3]),
    /// The last row: a color of one's own.
    Custom,
}

pub struct Swatches {
    pub r: R,
    auto: String,
    custom: String,
    chosen: Option<[u8; 3]>,
    hover: Option<Pick>,
    colors: &'static [[u8; 3]],
}

impl Swatches {
    /// Opens next to `anchor`; `custom` empty leaves the last row out.
    pub fn open(anchor: R, win: (f32, f32), auto: &str, custom: &str, chosen: Option<[u8; 3]>) -> Swatches {
        Swatches::with(&COLORS, anchor, win, auto, custom, chosen)
    }

    /// The same with colors of the app's own (a word processor's highlighters).
    pub fn with(colors: &'static [[u8; 3]], anchor: R, win: (f32, f32), auto: &str, custom: &str, chosen: Option<[u8; 3]>) -> Swatches {
        let w = PAD * 2.0 + COLS as f32 * (CELL + GAP) - GAP;
        let rows = colors.len().div_ceil(COLS);
        let h = PAD * 2.0 + ROW + rows as f32 * (CELL + GAP) + if custom.is_empty() { 0.0 } else { ROW };
        Swatches { r: overlay::popover(anchor, w, h, win), auto: auto.to_string(), custom: custom.to_string(), chosen, hover: None, colors }
    }

    fn cell(&self, i: usize) -> R {
        let (x, y) = (self.r.0 + PAD, self.r.1 + PAD + ROW);
        (x + (i % COLS) as f32 * (CELL + GAP), y + (i / COLS) as f32 * (CELL + GAP), CELL, CELL)
    }

    fn row(&self, last: bool) -> R {
        let y = if last { self.r.1 + self.r.3 - PAD - ROW + 4.0 } else { self.r.1 + PAD - 4.0 };
        (self.r.0 + PAD - 4.0, y, self.r.2 - PAD * 2.0 + 8.0, ROW)
    }

    pub fn at(&self, x: f32, y: f32) -> Option<Pick> {
        if inside(self.row(false), x, y) {
            return Some(Pick::Auto);
        }
        if !self.custom.is_empty() && inside(self.row(true), x, y) {
            return Some(Pick::Custom);
        }
        (0..self.colors.len()).find(|&i| inside(self.cell(i), x, y)).map(|i| Pick::Color(self.colors[i]))
    }

    /// Follows the pointer; true when the hovered cell changed.
    pub fn pointer(&mut self, x: f32, y: f32) -> bool {
        let h = self.at(x, y);
        std::mem::replace(&mut self.hover, h) != h
    }

    pub fn paint(&self, cv: &mut Canvas, text: &mut Text) {
        let th = theme::current();
        let (fg, accent) = (th.color("palette.text"), th.color("palette.accent"));
        widgets::card(cv, self.r, 12.0, th.color("palette.panel"));
        access::menu(cv, self.r, 0, 0);
        for (last, label, pick) in [(false, &self.auto, Pick::Auto), (true, &self.custom, Pick::Custom)] {
            if label.is_empty() {
                continue;
            }
            let r = self.row(last);
            access::add(cv, r, || Info::new(Role::MenuItem, label));
            if self.hover == Some(pick) {
                fill_rrect(cv, r.0, r.1, r.2, r.3, 7.0, fade(fg, 0.08));
            }
            let icon = if last { icons::plus } else { icons::close };
            icon(cv, r.0 + 14.0, r.1 + r.3 / 2.0, 13.0, th.color("palette.muted"));
            text.draw_fit(cv, label, r.0 + 28.0, r.1 + r.3 / 2.0 + 4.5, 13.0, Weight::Regular, fg, r.2 - 36.0);
        }
        for (i, c) in self.colors.iter().enumerate() {
            let r = self.cell(i);
            let on = self.chosen == Some(*c);
            access::add(cv, r, || Info::new(Role::MenuItem, &format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])).on(on));
            if on || self.hover == Some(Pick::Color(*c)) {
                fill_rrect(cv, r.0 - 2.0, r.1 - 2.0, r.2 + 4.0, r.3 + 4.0, 7.0, if on { accent } else { fade(fg, 0.4) });
            }
            fill_rrect(cv, r.0, r.1, r.2, r.3, 5.0, fade(fg, 0.25));
            fill_rrect(cv, r.0 + 1.0, r.1 + 1.0, r.2 - 2.0, r.3 - 2.0, 4.0, Color::from_rgba8(c[0], c[1], c[2], 255));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks() {
        let mut s = Swatches::open((10.0, 10.0, 30.0, 30.0), (800.0, 600.0), "Automatic", "Custom", None);
        let c = s.cell(17);
        assert_eq!(s.at(c.0 + 3.0, c.1 + 3.0), Some(Pick::Color(COLORS[17])));
        let a = s.row(false);
        assert_eq!(s.at(a.0 + 3.0, a.1 + 3.0), Some(Pick::Auto));
        let l = s.row(true);
        assert_eq!(s.at(l.0 + 3.0, l.1 + 10.0), Some(Pick::Custom));
        assert!(s.pointer(c.0 + 3.0, c.1 + 3.0) && !s.pointer(c.0 + 4.0, c.1 + 3.0));
        assert!(s.cell(39).1 + CELL < l.1);
    }
}
