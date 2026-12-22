//! A row of chips that never wraps: when the chips are wider than the row it
//! scrolls sideways (wheel, drag, a glide to a chip) and fades at the edge
//! that has more. LiteAura: `.music-chips--scroll` and `.music-home-chips`
//! (one filter row over a grid, its overflow masked at the right).
//!
//! The strip keeps the chips' places along the row and the sideways offset;
//! the app keeps the row's rectangle (`view`), paints the chips inside it
//! (clipped) and gives the pointer to the strip. A press on a chip should act
//! on release, when [`ChipStrip::release`] says it was not a drag.
//!
//! ```ignore
//! strip.layout(chips.iter().map(|c| data::chip_width(&text, &c.label, false, false)), view.2);
//! clipped(cv, view, |cv| for (i, r) in strip.visible(view) { data::chip(cv, text, r, ..) });
//! strip.paint_fades(cv, view, theme::current().color("palette.panel"));
//! // pointer: strip.wheel(dy), strip.press(x), strip.drag(x), strip.release()
//! ```

use resvg::tiny_skia::Color;

use crate::canvas::{fill_rect, Canvas};
use crate::color::fade;
use crate::geom::R;
use crate::scroll::Scroll;

/// Space between two chips.
pub const GAP: f32 = 6.0;
/// Width of the fade at an edge with more chips behind it (LiteAura's 24 px mask).
pub const FADE: f32 = 24.0;
/// How far the pointer moves before a press becomes a drag: a hand on a
/// touchpad moves a few pixels while it clicks, and that is still a click
/// (GTK's drag threshold is 8 px too).
pub const SLOP: f32 = 8.0;

#[derive(Debug, Default)]
pub struct ChipStrip {
    /// Each chip's start and width along the row, from 0.
    items: Vec<(f32, f32)>,
    scroll: Scroll,
    content: f32,
    view_w: f32,
    /// A press: where it started, the offset then, whether it moved enough to drag.
    press: Option<(f32, f32, bool)>,
}

impl ChipStrip {
    /// Places chips of `widths` along a row `view_w` wide; the offset stays in range.
    pub fn layout(&mut self, widths: impl IntoIterator<Item = f32>, view_w: f32) {
        self.items.clear();
        let mut x = 0.0;
        for w in widths {
            self.items.push((x, w));
            x += w + GAP;
        }
        self.content = if self.items.is_empty() { 0.0 } else { x - GAP };
        self.view_w = view_w;
        self.scroll.layout(self.content, view_w);
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// The width of all the chips.
    pub fn content(&self) -> f32 {
        self.content
    }

    /// How far the row is moved left now.
    pub fn offset(&self) -> f32 {
        self.scroll.offset()
    }

    /// Whether the chips are wider than the row.
    pub fn scrolls(&self) -> bool {
        self.scroll.scrolls()
    }

    /// Chip `i` on screen, for a row in `view` (it may lie outside the row).
    pub fn rect(&self, i: usize, view: R) -> R {
        let (x, w) = self.items.get(i).copied().unwrap_or((0.0, 0.0));
        (view.0 + x - self.offset(), view.1, w, view.3)
    }

    /// The chips that show in `view`, with their rectangles on screen.
    pub fn visible(&self, view: R) -> impl Iterator<Item = (usize, R)> + '_ {
        (0..self.items.len()).map(move |i| (i, self.rect(i, view))).filter(move |(_, r)| r.0 + r.2 > view.0 && r.0 < view.0 + view.2)
    }

    /// A wheel or touchpad move of `d` (positive: toward the end). False when
    /// there is nothing to scroll, so the page under it can take the move.
    pub fn wheel(&mut self, d: f32) -> bool {
        self.scrolls() && self.scroll.by(d)
    }

    /// A press at `x` inside the row.
    pub fn press(&mut self, x: f32) {
        self.press = Some((x, self.offset(), false));
    }

    /// Whether a press is held on the row.
    pub fn pressed(&self) -> bool {
        self.press.is_some()
    }

    /// The pointer moved to `x` while pressed: drags the row. True when it moved.
    pub fn drag(&mut self, x: f32) -> bool {
        let Some((x0, off, moved)) = self.press else { return false };
        // A row that fits has nothing to drag: the press stays a click.
        if !self.scrolls() {
            return false;
        }
        let moved = moved || (x - x0).abs() > SLOP;
        self.press = Some((x0, off, moved));
        if !moved {
            return false;
        }
        let before = self.offset();
        self.scroll.jump(off - (x - x0));
        self.offset() != before
    }

    /// The press ended: true when it was a drag (the chip under it does not act).
    pub fn release(&mut self) -> bool {
        self.press.take().is_some_and(|(_, _, moved)| moved)
    }

    /// Glides so that chip `i` shows whole in the row.
    pub fn reveal(&mut self, i: usize) -> bool {
        let Some((x, w)) = self.items.get(i).copied() else { return false };
        self.scroll.reveal((x - FADE).max(0.0), x + w + FADE)
    }

    /// Back to the start.
    pub fn reset(&mut self) {
        self.scroll.reset();
        self.press = None;
    }

    /// While gliding (repaint the row).
    pub fn running(&self) -> bool {
        self.scroll.running()
    }

    /// Fades the edges of `view` that have chips behind them into `bg` (the
    /// color under the row): the right one while there is more, the left one
    /// once moved.
    pub fn paint_fades(&self, cv: &mut Canvas, view: R, bg: Color) {
        if !self.scrolls() {
            return;
        }
        let (x0, y, h) = (view.0.round(), view.1.round(), view.3.round());
        let end = (view.0 + view.2).round();
        // Whole-pixel columns: the fast blend, no shader, nothing allocated.
        let steps = FADE as i32 / 2;
        let ramp = |k: i32| fade(bg, (k as f32 + 0.5) / steps as f32);
        if self.offset() > 0.5 {
            for k in 0..steps {
                fill_rect(cv, x0 + (steps - 1 - k) as f32 * 2.0, y, 2.0, h, ramp(k));
            }
        }
        if self.offset() < self.scroll_max() - 0.5 {
            for k in 0..steps {
                fill_rect(cv, end - (steps - k) as f32 * 2.0, y, 2.0, h, ramp(k));
            }
        }
    }

    fn scroll_max(&self) -> f32 {
        (self.content - self.view_w).max(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strip(n: usize, view_w: f32) -> ChipStrip {
        let mut s = ChipStrip::default();
        s.layout(std::iter::repeat_n(100.0, n), view_w);
        s
    }

    #[test]
    fn one_row_that_scrolls_only_when_wider() {
        let s = strip(3, 400.0);
        assert!(!s.scrolls());
        assert_eq!(s.rect(2, (10.0, 5.0, 400.0, 30.0)), (222.0, 5.0, 100.0, 30.0));
        let s = strip(6, 400.0);
        assert!(s.scrolls());
        assert_eq!(s.visible((0.0, 0.0, 400.0, 30.0)).count(), 4);
    }

    #[test]
    fn a_row_that_fits_keeps_a_wobbly_click() {
        let mut s = strip(3, 400.0);
        s.press(200.0);
        assert!(!s.drag(230.0));
        assert!(!s.release());
    }

    #[test]
    fn drag_moves_and_swallows_the_click() {
        let mut s = strip(10, 300.0);
        s.press(200.0);
        assert!(!s.drag(206.0));
        assert!(!s.release());
        s.press(200.0);
        assert!(s.drag(100.0));
        assert_eq!(s.offset(), 100.0);
        assert!(s.release());
        // Kept in range.
        s.press(10.0);
        s.drag(-5000.0);
        assert_eq!(s.offset(), 10.0 * 106.0 - 6.0 - 300.0);
        s.release();
    }

    #[test]
    fn wheel_passes_through_when_it_fits() {
        let mut s = strip(2, 400.0);
        assert!(!s.wheel(50.0));
        let mut s = strip(8, 400.0);
        assert!(s.wheel(50.0));
    }
}
