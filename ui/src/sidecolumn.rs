//! The column of entries at the side of a window (sections, views, folders): it
//! scrolls by itself when the window is too short for it, and keeps the chosen entry
//! in view.
//!
//! The app says where the column is and how tall its entries are
//! ([`SideColumn::place`], at every layout), asks where each one stands
//! ([`SideColumn::row`]) and draws them inside [`SideColumn::paint`], which cuts what
//! is scrolled out and shows the scrollbar. A column that fits costs nothing more than
//! drawing its entries.
//!
//! ```ignore
//! side.place(area, rows as f32 * 38.0, Some((chosen * 38.0, chosen * 38.0 + 36.0)));
//! hits.extend((0..rows).filter_map(|i| Some((side.seen(side.row(i as f32 * 38.0, 36.0, 8.0))?, Hit::View(i)))));
//! side.paint(cv, |cv| { /* data::nav_row(cv, .., side.row(..), ..) */ });
//! // Pointer::Scroll: if side.wheel(x, y, dy) { side.mark(cx, id) }
//! // tick: side.mark(cx, id); animating: side.running()
//! ```
//!
//! In a narrow window the column is the first pane of a [`crate::panes::PaneStack`],
//! or a strip of icons ([`crate::data::nav_icon`]); both scroll the same way.

use crate::app::{App, Cx, Id};
use crate::canvas::{clipped, Canvas};
use crate::geom::{inside, R};
use crate::scroll::Scroll;

/// How much more than the chosen entry is brought into view.
const ROOM: f32 = 8.0;

#[derive(Debug, Default)]
pub struct SideColumn {
    area: R,
    content: f32,
    chosen: Option<(f32, f32)>,
    scroll: Scroll,
}

impl SideColumn {
    /// Sets the column's area, the height of its entries and where the chosen one is
    /// among them (top, bottom). The chosen entry comes into view when it changes
    /// (gliding) and when the column gets another size (at once); between that the user
    /// scrolls as they like.
    pub fn place(&mut self, area: R, content: f32, chosen: Option<(f32, f32)>) {
        let resized = area.3 != self.area.3 || content != self.content;
        let changed = chosen != self.chosen;
        self.area = area;
        self.content = content;
        self.chosen = chosen;
        self.scroll.layout(content, area.3);
        if let Some((a, b)) = chosen.filter(|_| resized || changed) {
            if self.scroll.reveal((a - ROOM).max(0.0), (b + ROOM).min(content.max(b))) && resized {
                self.scroll.settle();
            }
        }
    }

    pub fn area(&self) -> R {
        self.area
    }

    /// The entry at `y` (from the top of the first one), `h` tall, `inset` px in from
    /// both sides, where it is on the surface now.
    pub fn row(&self, y: f32, h: f32, inset: f32) -> R {
        (self.area.0 + inset, self.area.1 + y - self.scroll.offset(), (self.area.2 - 2.0 * inset).max(0.0), h)
    }

    /// The part of `r` that shows, for the app's hit list.
    pub fn seen(&self, r: R) -> Option<R> {
        let a = self.area;
        let (y0, y1) = (r.1.max(a.1), (r.1 + r.3).min(a.1 + a.3));
        (y1 - y0 > 1.0 && r.2 > 0.0).then_some((r.0, y0, r.2, y1 - y0))
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        inside(self.area, x, y)
    }

    /// A wheel or touchpad move with the pointer at (`x`, `y`): true when the column
    /// is there and moved.
    pub fn wheel(&mut self, x: f32, y: f32, dy: f32) -> bool {
        self.contains(x, y) && self.scroll.by(dy)
    }

    /// Whether it moves: repaint [`SideColumn::area`] each frame meanwhile.
    pub fn running(&self) -> bool {
        self.scroll.running()
    }

    /// Whether the entries are taller than the column.
    pub fn scrolls(&self) -> bool {
        self.scroll.scrolls()
    }

    /// Back to the top.
    pub fn reset(&mut self) {
        self.scroll.reset();
    }

    /// Repaints the column of surface `id` after a step of its scroll, moving the entries
    /// that are there already ([`crate::slide`]); at rest it does nothing.
    pub fn mark<A: App>(&self, cx: &mut Cx<A>, id: Id) {
        cx.mark_scroll(id, self.area, &self.scroll);
    }

    /// Draws the entries, cut to the column, and the scrollbar. `draw` does not run
    /// when the column is not in the damaged area.
    pub fn paint(&self, cv: &mut Canvas, draw: impl FnOnce(&mut Canvas)) {
        let a = self.area;
        if !cv.visible(a.0, a.1, a.2, a.3) {
            return;
        }
        self.scroll.pane(cv, a);
        if self.scrolls() {
            clipped(cv, a, draw);
        } else {
            draw(cv);
        }
        self.scroll.paint_bar(cv, a);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: R = (10.0, 50.0, 180.0, 200.0);

    #[test]
    fn the_chosen_entry_is_in_view() {
        let mut s = SideColumn::default();
        s.place(AREA, 600.0, Some((0.0, 34.0)));
        assert_eq!(s.row(0.0, 34.0, 8.0), (18.0, 50.0, 164.0, 34.0));
        // Another one, under the edge: it glides there.
        s.place(AREA, 600.0, Some((400.0, 434.0)));
        s.scroll.settle();
        let r = s.row(400.0, 34.0, 8.0);
        assert!(r.1 >= AREA.1 && r.1 + r.3 <= AREA.1 + AREA.3, "{r:?}");
        // The user scrolls away, and stays there.
        assert!(s.wheel(20.0, 60.0, -1000.0));
        s.scroll.settle();
        s.place(AREA, 600.0, Some((400.0, 434.0)));
        assert_eq!(s.row(0.0, 34.0, 0.0).1, AREA.1);
        // The window gets shorter: in view again, with no glide.
        let short = (AREA.0, AREA.1, AREA.2, 120.0);
        s.place(short, 600.0, Some((400.0, 434.0)));
        assert!(!s.running());
        assert!(s.seen(s.row(400.0, 34.0, 0.0)).is_some_and(|r| r.3 == 34.0));
    }

    #[test]
    fn only_what_shows_can_be_pressed() {
        let mut s = SideColumn::default();
        s.place(AREA, 600.0, None);
        assert_eq!(s.seen(s.row(190.0, 34.0, 0.0)), Some((10.0, 240.0, 180.0, 10.0)));
        assert_eq!(s.seen(s.row(300.0, 34.0, 0.0)), None);
        assert!(!s.wheel(500.0, 60.0, 40.0), "the pointer is elsewhere");
        // Everything fits: nothing scrolls.
        s.place(AREA, 150.0, None);
        assert!(!s.scrolls() && !s.wheel(20.0, 60.0, 40.0));
    }
}
