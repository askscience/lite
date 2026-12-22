//! A step sequencer's grid (LiteAura's Studio editor): rows of cells, one per
//! sixteenth, a number over each, the beats set apart, the hits filled.
//!
//! Geometry in content pixels, (0, 0) at the first cell: the app scrolls and
//! keeps the rows' heads beside it and [`numbers`] above.

use resvg::tiny_skia::Color;

use crate::canvas::{fill_rrect, Canvas};
use crate::color::fade;
use crate::geom::R;
use crate::text::{Text, Weight};
use crate::theme;

/// Height of the row of numbers.
pub const NUMBERS_H: f32 = 20.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StepGrid {
    pub steps: usize,
    pub rows: usize,
    /// A cell's width and height, the gap included.
    pub cell: (f32, f32),
}

impl StepGrid {
    pub fn size(&self) -> (f32, f32) {
        (self.steps as f32 * self.cell.0, self.rows as f32 * self.cell.1)
    }

    pub fn rect(&self, row: usize, step: usize) -> R {
        (step as f32 * self.cell.0 + 1.0, row as f32 * self.cell.1 + 1.0, self.cell.0 - 2.0, self.cell.1 - 2.0)
    }

    /// The column of a step, cells and number.
    pub fn column(&self, step: usize) -> R {
        (step as f32 * self.cell.0, 0.0, self.cell.0, self.rows as f32 * self.cell.1)
    }

    /// Row and step under a point.
    pub fn at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        if x < 0.0 || y < 0.0 {
            return None;
        }
        let (step, row) = ((x / self.cell.0) as usize, (y / self.cell.1) as usize);
        (step < self.steps && row < self.rows).then_some((row, step))
    }

    /// Paints the cells the damaged area touches: `cell(row, step)` gives a
    /// hit's color and the text in it, `playing` lights its column up.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, playing: Option<usize>, hover: Option<(usize, usize)>, mut cell: impl FnMut(usize, usize) -> (Option<Color>, String)) {
        let th = theme::current();
        let (off, fg) = (th.color("control.button_secondary"), th.color("palette.text"));
        let clip = cv.clip();
        let c0 = (clip.0 / self.cell.0).floor().max(0.0) as usize;
        let c1 = (((clip.0 + clip.2) / self.cell.0).ceil().max(0.0) as usize).min(self.steps);
        let r0 = (clip.1 / self.cell.1).floor().max(0.0) as usize;
        let r1 = (((clip.1 + clip.3) / self.cell.1).ceil().max(0.0) as usize).min(self.rows);
        for row in r0..r1 {
            for step in c0..c1 {
                let r = self.rect(row, step);
                let (on, label) = cell(row, step);
                // Every other beat a shade stronger, so the eye counts.
                let base = if step / 4 % 2 == 0 { off } else { fade(off, 0.55) };
                let c = on.unwrap_or(base);
                let c = if hover == Some((row, step)) { crate::color::mix(c, fg, 0.15) } else { c };
                fill_rrect(cv, r.0, r.1, r.2, r.3, 4.0, c);
                if playing == Some(step) {
                    fill_rrect(cv, r.0, r.1, r.2, r.3, 4.0, fade(fg, 0.18));
                }
                if !label.is_empty() {
                    text.draw_center(cv, &label, r.0 + r.2 / 2.0, (r.1 + r.3 / 2.0 + 4.0).round(), 10.5, Weight::Medium, th.color("palette.on_accent"));
                }
            }
        }
    }

    /// The steps' numbers in a row at `top`.
    pub fn numbers(&self, cv: &mut Canvas, text: &mut Text, top: f32, playing: Option<usize>) {
        let th = theme::current();
        let clip = cv.clip();
        let c0 = (clip.0 / self.cell.0).floor().max(0.0) as usize;
        let c1 = (((clip.0 + clip.2) / self.cell.0).ceil().max(0.0) as usize).min(self.steps);
        for step in c0..c1 {
            let c = if playing == Some(step) {
                th.color("palette.accent")
            } else if step % 4 == 0 {
                th.color("palette.text")
            } else {
                th.color("palette.muted")
            };
            text.draw_center(cv, &(step + 1).to_string(), (step as f32 + 0.5) * self.cell.0, top + 14.0, 9.5, Weight::Regular, c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_are_where_they_are_hit() {
        let g = StepGrid { steps: 16, rows: 3, cell: (32.0, 28.0) };
        assert_eq!(g.size(), (512.0, 84.0));
        for (row, step) in [(0, 0), (2, 15), (1, 7)] {
            let r = g.rect(row, step);
            assert_eq!(g.at(r.0 + 1.0, r.1 + r.3 - 1.0), Some((row, step)));
        }
        assert_eq!((g.at(-1.0, 5.0), g.at(513.0, 5.0), g.at(5.0, 90.0)), (None, None, None));
        assert_eq!(g.column(2), (64.0, 0.0, 32.0, 84.0));
    }
}
