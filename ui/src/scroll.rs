//! Vertical scrolling for content taller than its view: wheel and touchpad moves
//! that glide, a thin scrollbar, and a way to bring a row into view.
//!
//! The app keeps a [`Scroll`] per list, tells it the content and view heights when
//! it lays out, draws its content moved up by [`Scroll::offset`] (inside
//! [`crate::canvas::clipped`]) and repaints while [`Scroll::running`].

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
}

impl Default for Scroll {
    fn default() -> Scroll {
        Scroll { pos: Anim::new(0.0), content: 0.0, view: 0.0 }
    }
}

impl Scroll {
    /// How far the content is moved up now.
    pub fn offset(&self) -> f32 {
        self.pos.value().round()
    }

    fn max(&self) -> f32 {
        (self.content - self.view).max(0.0)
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
        crate::motion::pane(cv, view, self.offset());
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
