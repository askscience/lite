//! Vertical scrolling for content taller than its view: wheel and touchpad moves
//! that glide, a thin scrollbar, and a way to bring a row into view.
//!
//! The app keeps a [`Scroll`] per list, tells it the content and view heights when
//! it lays out, draws its content moved up by [`Scroll::offset`] (inside
//! [`crate::canvas::clipped`]) and repaints while [`Scroll::running`].

use std::cell::Cell;
use std::time::Duration;

use crate::access::{self, Info, Role};
use crate::anim::{Anim, Ease};
use crate::canvas::{fill_rrect, Canvas};
use crate::geom::R;
use crate::theme;

const GLIDE: Duration = Duration::from_millis(140);

#[derive(Debug)]
pub struct Scroll {
    pos: Anim,
    content: f32,
    view: f32,
    /// The page stands at multiples of this: at a scale with a fraction (1.25, 1.5) only
    /// those are whole device pixels too, and only then its pixels can be moved.
    grid: Cell<f32>,
}

/// The smallest whole step that is whole device pixels as well at scale `s`; 1 when there
/// is none small enough to look smooth.
pub(crate) fn grid(s: f32) -> f32 {
    (1..=5).map(|g| g as f32).find(|g| ((g * s).round() - g * s).abs() < 1e-3).unwrap_or(1.0)
}

impl Default for Scroll {
    fn default() -> Scroll {
        Scroll { pos: Anim::new(0.0), content: 0.0, view: 0.0, grid: Cell::new(1.0) }
    }
}

impl Scroll {
    /// How far the content is moved up now.
    pub fn offset(&self) -> f32 {
        let g = self.grid.get();
        (self.pos.value() / g).round() * g
    }

    fn max(&self) -> f32 {
        let (max, g) = ((self.content - self.view).max(0.0), self.grid.get());
        // The end is on the grid as well, a pixel or two below the last row.
        if g > 1.0 && max > 0.5 {
            (max / g).ceil() * g
        } else {
            max
        }
    }

    /// Sets the sizes; the position stays inside the new range.
    pub fn layout(&mut self, content: f32, view: f32) {
        self.content = content;
        self.view = view;
        let t = self.pos.target();
        if t > self.max() {
            self.pos.set(self.max());
        }
    }

    /// Moves by `dy` pixels (positive: down), gliding.
    pub fn by(&mut self, dy: f32) -> bool {
        let to = (self.pos.target() + dy).clamp(0.0, self.max());
        if (to - self.pos.target()).abs() < 0.5 {
            return false;
        }
        self.pos.to(to, GLIDE, Ease::OutCubic);
        true
    }

    /// Where it is going, or stands.
    pub fn target(&self) -> f32 {
        self.pos.target()
    }

    /// Jumps to `y` (kept in range), with no glide: a view that opens scrolled.
    pub fn jump(&mut self, y: f32) {
        self.pos.set(y.clamp(0.0, self.max()));
    }

    /// Jumps to the top.
    pub fn reset(&mut self) {
        self.pos.set(0.0);
    }

    /// Scrolls the least needed so that the content rows `top..bottom` show.
    pub fn reveal(&mut self, top: f32, bottom: f32) -> bool {
        let t = self.pos.target();
        let to = if top < t {
            top
        } else if bottom > t + self.view {
            bottom - self.view
        } else {
            return false;
        };
        self.pos.to(to.clamp(0.0, self.max()), GLIDE, Ease::OutCubic);
        true
    }

    /// [`Scroll::reveal`] for a view whose every frame is a full repaint of a page:
    /// on a slow machine it goes there at once, one frame instead of the glide's.
    pub fn reveal_page(&mut self, top: f32, bottom: f32) -> bool {
        let moved = self.reveal(top, bottom);
        if moved && crate::machine::is_slow() {
            self.pos.set(self.pos.target());
        }
        moved
    }

    /// Ends a glide where it was going.
    pub fn settle(&mut self) {
        self.pos.set(self.pos.target());
    }

    pub fn running(&self) -> bool {
        self.pos.running()
    }

    /// Whether there is anything to scroll.
    pub fn scrolls(&self) -> bool {
        self.max() > 0.5
    }

    /// Says that `view` shows the content this far scrolled: called with each paint, also
    /// one of another area, so that the next step can move the pixels
    /// ([`crate::app::Cx::mark_scroll`], [`crate::slide`]).
    pub fn pane(&self, cv: &Canvas, view: R) {
        // Where this paint has it; the next one knows the scale.
        crate::motion::pane(cv, view, self.offset());
        self.grid.set(grid(cv.scale()));
    }

    /// The scrollbar at the right edge of view `r`, when the content is taller. Call
    /// it always: the keyboard learns from it which part scrolls ([`crate::access`]).
    pub fn paint_bar(&self, cv: &mut Canvas, r: R) {
        access::add(cv, r, || Info { role: Some(Role::Scroll), value: self.pos.value(), max: self.max(), moving: self.running(), ..Info::default() });
        if !self.scrolls() {
            return;
        }
        crate::slide::fixed(cv, (r.0 + r.2 - 5.0, r.1, 3.0, r.3), false);
        let th = (r.3 * self.view / self.content).max(24.0);
        // Where the page is painted: a glide's last fraction of a pixel moves neither.
        let y = r.1 + (r.3 - th) * (self.offset() / self.max()).clamp(0.0, 1.0);
        fill_rrect(cv, r.0 + r.2 - 5.0, y, 3.0, th, 1.5, theme::current().color("control.scrollbar"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stays_in_range_and_reveals() {
        let mut s = Scroll::default();
        s.layout(1000.0, 300.0);
        assert!(!s.by(-50.0));
        s.by(5000.0);
        assert_eq!(s.pos.target(), 700.0);
        s.layout(400.0, 300.0);
        assert_eq!(s.pos.target(), 100.0);
        s.reset();
        assert!(s.reveal(350.0, 390.0));
        assert_eq!(s.pos.target(), 90.0);
        assert!(!s.reveal(100.0, 120.0));
    }

    #[test]
    fn stands_on_whole_device_pixels() {
        assert_eq!([1.0, 1.25, 1.5, 1.75, 2.0, 2.25, 2.5, 3.5, 1.2].map(grid), [1.0, 4.0, 2.0, 4.0, 1.0, 4.0, 2.0, 2.0, 5.0]);
        assert_eq!(grid(1.0083), 1.0);
        let mut s = Scroll::default();
        s.layout(1001.0, 300.0);
        s.grid.set(grid(1.25));
        s.jump(61.0);
        assert_eq!(s.offset(), 60.0);
        s.jump(5000.0);
        assert_eq!(s.offset(), 704.0);
        s.layout(200.0, 300.0);
        assert!(!s.scrolls() && s.offset() == 0.0);
    }

    #[test]
    fn jump_lands_at_once_and_in_range() {
        let mut s = Scroll::default();
        s.layout(1000.0, 300.0);
        s.jump(300.0);
        assert_eq!(s.offset(), 300.0);
        assert!(!s.running());
        s.jump(5000.0);
        assert_eq!(s.offset(), 700.0);
    }
}
