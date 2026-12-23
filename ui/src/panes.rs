//! One window, several panes, one of them at a time when narrow. LiteAura:
//! `components/panes.js` (`paneStack`).
//!
//! A wide window lays its panes out side by side (a rail, a list, a detail) with
//! its own layout code, and [`PaneStack::show`] changes nothing on screen. In a
//! narrow window (at most [`COMPACT_MAX`] px by default) the same panes become a
//! stack: the first pane is the floor and fills the content area; every other
//! pane slides in over it from the right when shown and slides out on Back.
//! While stacked, a pane above the floor has an icon-only Back button at the
//! start of its header bar ([`back_button`]); Escape pops the top pane too.
//!
//! The app lays out every pane at rest (a stacked pane fills the whole area) and
//! paints what [`PaneStack::frame`] says: one pane, or during a slide the pane
//! under it and the moving pane shifted with [`Canvas::shifted`]. Only the
//! window repaints while a slide runs ([`PaneStack::running`]); with the theme's
//! animations off, panes switch at once.
//!
//! ```ignore
//! let mut nav = PaneStack::new(&[Pane::List, Pane::Note]);
//! nav.resize(w);                       // in configured: true when the layout switched
//! nav.show(Pane::Note);                // a row was opened: slides in when stacked
//! nav.back();                          // Back button or Escape
//! match nav.frame(area.2) {
//!     Frame::Still(p) => paint_pane(cv, p),
//!     Frame::Slide { under, over, dx } => {
//!         paint_pane(cv, under);
//!         panes::edge(cv, area, dx);
//!         cv.shifted(dx, 0.0, |cv| paint_pane(cv, over));
//!     }
//! }
//! ```

use crate::anim::{Anim, Ease, SLOW};
use crate::button::IconButton;
use crate::canvas::{fill_rect, Canvas};
use crate::color::fade;
use crate::compact::COMPACT_MAX;
use crate::geom::R;
use crate::icons;
use crate::theme;

/// What to paint now in a stacked window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Frame<P> {
    /// One pane, at rest.
    Still(P),
    /// `over` is moving: it is `dx` px right of its rest place, over `under`.
    Slide { under: P, over: P, dx: f32 },
}

/// The panes of a window and which ones are open.
#[derive(Clone, Debug)]
pub struct PaneStack<P> {
    panes: Vec<P>,
    /// The panes above the floor, bottom first.
    open: Vec<P>,
    stacked: bool,
    max: f32,
    /// Where the moving pane is: 0 in place, 1 a whole width to the right.
    slide: Anim,
    /// The pane sliding in or out, and the one under it.
    moving: Option<(P, P)>,
}

impl<P: Copy + PartialEq> PaneStack<P> {
    /// The panes, floor first. Stacked at or under [`COMPACT_MAX`] px.
    pub fn new(panes: &[P]) -> PaneStack<P> {
        assert!(!panes.is_empty(), "a pane stack needs a floor");
        PaneStack { panes: panes.to_vec(), open: Vec::new(), stacked: false, max: COMPACT_MAX, slide: Anim::new(0.0), moving: None }
    }

    /// Stacked at or under `max` px instead (Tasks: 760).
    pub fn max_width(self, max: f32) -> PaneStack<P> {
        PaneStack { max, ..self }
    }

    /// Follows the window's (or the panes' area's) width. True when the layout
    /// switched between side by side and stacked; the switch does not slide.
    pub fn resize(&mut self, width: f32) -> bool {
        let want = width > 0.0 && width <= self.max;
        if want == self.stacked {
            return false;
        }
        self.stacked = want;
        self.settle();
        true
    }

    pub fn is_stacked(&self) -> bool {
        self.stacked
    }

    pub fn floor(&self) -> P {
        self.panes[0]
    }

    /// The pane on top (the floor when nothing is open).
    pub fn top(&self) -> P {
        self.open.last().copied().unwrap_or(self.panes[0])
    }

    /// Whether `p` is the floor or on the stack.
    pub fn is_open(&self, p: P) -> bool {
        p == self.panes[0] || self.open.contains(&p)
    }

    /// The panes above the floor.
    pub fn depth(&self) -> usize {
        self.open.len()
    }

    /// Brings `p` to the top: while stacked it slides in over the pane on top;
    /// while wide nothing moves, but the stack remembers it, so a window made
    /// narrow shows it. A pane already on the stack drops the ones above it;
    /// the floor resets. True when the top changed.
    pub fn show(&mut self, p: P) -> bool {
        if !self.panes.contains(&p) || p == self.top() {
            return false;
        }
        if p == self.panes[0] {
            return self.reset();
        }
        if let Some(at) = self.open.iter().position(|&o| o == p) {
            self.open.truncate(at + 1);
            self.settle();
            return true;
        }
        let under = self.top();
        self.open.push(p);
        if self.stacked {
            self.slide.set(1.0);
            self.slide.to(0.0, SLOW, Ease::OutCubic);
            self.moving = Some((p, under));
            if !self.slide.running() {
                self.moving = None;
            }
        }
        true
    }

    /// Pops the top pane (it slides out while stacked). False with nothing open.
    pub fn back(&mut self) -> bool {
        let Some(p) = self.open.pop() else { return false };
        if self.stacked {
            // A pane still sliding in turns back from where it is.
            let from = match self.moving {
                Some((m, _)) if m == p => self.slide.value(),
                _ => 0.0,
            };
            self.slide.set(from);
            self.slide.to(1.0, SLOW, Ease::OutCubic);
            self.moving = Some((p, self.top()));
            if !self.slide.running() {
                self.moving = None;
            }
        }
        true
    }

    /// Takes `p` and every pane above it off the stack (a detail that closed);
    /// slides it out when it was on top. False when it was not open.
    pub fn close(&mut self, p: P) -> bool {
        let Some(at) = self.open.iter().position(|&o| o == p) else { return false };
        self.open.truncate(at + 1);
        self.back()
    }

    /// Back to the floor, at once. False when it was already there.
    pub fn reset(&mut self) -> bool {
        if self.open.is_empty() {
            return false;
        }
        self.open.clear();
        self.settle();
        true
    }

    /// Ends a running slide where it was going (a click during the slide acts
    /// on the panes at rest).
    pub fn settle(&mut self) {
        self.moving = None;
        self.slide.set(0.0);
    }

    /// Whether a slide runs: repaint the window each frame while it does.
    pub fn running(&self) -> bool {
        self.moving.is_some()
    }

    /// Call once per frame (in `tick`): forgets a slide that ended. True while
    /// the window must be repainted (the slide ran this frame).
    pub fn tick(&mut self) -> bool {
        if self.moving.is_none() {
            return false;
        }
        if !self.slide.running() {
            self.moving = None;
        }
        true
    }

    /// Whether `p` shows now. Wide: whether it is open (the app's own layout
    /// decides where); stacked: the top pane, and the one under a slide.
    pub fn shows(&self, p: P) -> bool {
        if !self.stacked {
            return self.is_open(p);
        }
        match self.moving {
            Some((over, under)) => p == over || p == under,
            None => p == self.top(),
        }
    }

    /// What to paint in a stacked area `width` px wide.
    pub fn frame(&self, width: f32) -> Frame<P> {
        self.frame_at(width, self.slide.value())
    }

    fn frame_at(&self, width: f32, v: f32) -> Frame<P> {
        match self.moving {
            Some((over, under)) if self.stacked => {
                // The panes move: no blend over them.
                crate::motion::busy();
                Frame::Slide { under, over, dx: (v.clamp(0.0, 1.0) * width).round() }
            }
            _ => Frame::Still(self.top()),
        }
    }

    /// How far right of its rest place `p` is now (0 unless it slides).
    pub fn offset(&self, p: P, width: f32) -> f32 {
        match self.frame(width) {
            Frame::Slide { over, dx, .. } if over == p => dx,
            _ => 0.0,
        }
    }
}

/// The shade the moving pane casts on the one under it, left of its edge at
/// `area.0 + dx`.
pub fn edge(cv: &mut Canvas, area: R, dx: f32) {
    if dx <= 0.0 || dx >= area.2 {
        return;
    }
    let c = theme::current().color("control.pane_shadow");
    let x = area.0 + dx;
    // A soft edge in four steps, darkest at the pane.
    for i in 0..4 {
        let w = 3.0 * (i + 1) as f32;
        fill_rect(cv, x - w, area.1, 3.0, area.3, fade(c, (4 - i) as f32 / 4.0));
    }
}

/// Size of the Back button at the start of a pane's header bar.
pub const BACK: f32 = 32.0;

/// Paints the icon-only Back button of a stacked pane centered at (cx, cy).
pub fn back_button(cv: &mut Canvas, cx: f32, cy: f32, hover: f32) {
    IconButton::draw(icons::back).size(20.0).paint(cv, (cx - BACK / 2.0, cy - BACK / 2.0, BACK, BACK), hover);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Debug)]
    enum P {
        Rail,
        List,
        Detail,
    }

    fn stack() -> PaneStack<P> {
        PaneStack::new(&[P::Rail, P::List, P::Detail])
    }

    #[test]
    fn wide_and_narrow() {
        let mut s = stack();
        assert!(!s.resize(1024.0));
        assert!(!s.is_stacked());
        assert!(s.resize(700.0));
        assert!(s.is_stacked());
        assert!(!s.resize(360.0));
        assert!(s.resize(701.0));
        let mut t = stack().max_width(760.0);
        assert!(t.resize(740.0) && t.is_stacked());
        // Not laid out yet: wide.
        let mut u = stack();
        assert!(!u.resize(0.0));
    }

    #[test]
    fn show_back_reset() {
        let mut s = stack();
        s.resize(400.0);
        assert_eq!(s.top(), P::Rail);
        assert!(!s.back());
        assert!(s.show(P::List));
        assert!(!s.show(P::List));
        assert!(s.show(P::Detail));
        assert_eq!(s.top(), P::Detail);
        assert_eq!(s.depth(), 2);
        assert!(s.back());
        assert_eq!(s.top(), P::List);
        assert!(s.is_open(P::List) && !s.is_open(P::Detail));
        s.show(P::Detail);
        // Showing a pane already on the stack drops the ones above it.
        assert!(s.show(P::List));
        assert_eq!(s.depth(), 1);
        // The floor resets.
        s.show(P::Detail);
        assert!(s.show(P::Rail));
        assert_eq!(s.depth(), 0);
        assert!(!s.reset());
        s.show(P::Detail);
        assert!(s.reset());
        assert_eq!(s.top(), P::Rail);
    }

    #[test]
    fn close_takes_a_pane_and_those_above() {
        let mut s = stack();
        s.show(P::List);
        s.show(P::Detail);
        assert!(s.close(P::List));
        assert_eq!(s.top(), P::Rail);
        assert!(!s.close(P::Detail));
    }

    #[test]
    fn wide_remembers_without_moving() {
        let mut s = stack();
        s.resize(1200.0);
        assert!(s.show(P::List));
        assert!(!s.running());
        assert!(s.shows(P::Rail) && s.shows(P::List) && !s.shows(P::Detail));
        assert_eq!(s.frame(1200.0), Frame::Still(P::List));
        // Made narrow: the list is on top, nothing slides.
        assert!(s.resize(500.0));
        assert!(!s.running());
        assert!(s.shows(P::List) && !s.shows(P::Rail));
    }

    #[test]
    fn slides_in_and_out() {
        let mut s = stack();
        s.resize(400.0);
        s.show(P::List);
        if s.running() {
            // Just started: far right, over the floor.
            match s.frame_at(400.0, 1.0) {
                Frame::Slide { under, over, dx } => assert_eq!((under, over, dx), (P::Rail, P::List, 400.0)),
                f => panic!("{f:?}"),
            }
            assert_eq!(s.frame_at(400.0, 0.25), Frame::Slide { under: P::Rail, over: P::List, dx: 100.0 });
            assert!(s.shows(P::Rail) && s.shows(P::List) && !s.shows(P::Detail));
        }
        s.settle();
        assert_eq!(s.frame(400.0), Frame::Still(P::List));
        assert_eq!(s.offset(P::List, 400.0), 0.0);
        assert!(!s.shows(P::Rail));
        assert!(!s.tick());
        // Back: the list slides out over the rail, which shows under it.
        s.back();
        if s.running() {
            assert_eq!(s.frame_at(400.0, 0.5), Frame::Slide { under: P::Rail, over: P::List, dx: 200.0 });
            assert!(s.shows(P::List));
            assert!(s.tick());
        }
        s.settle();
        assert_eq!(s.frame(400.0), Frame::Still(P::Rail));
        // A switch to wide ends a slide.
        s.show(P::List);
        s.resize(900.0);
        assert!(!s.running());
    }
}
