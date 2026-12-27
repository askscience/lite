//! The rectangle drawn on empty ground to select what it touches: clips, notes, files.
//!
//! The app keeps a [`Marquee`] while the button is down, in the coordinates of what
//! scrolls, so that the rectangle holds its start while the view moves under it
//! ([`pull`]). What was selected before is the app's to keep: [`picked`] says what is
//! selected now, with Shift or Ctrl held or not.

use crate::canvas::{fill_rect, Canvas};
use crate::color::fade;
use crate::geom::{overlaps, R};
use crate::theme;

/// How far the pointer goes before a press is a rectangle and not a click.
const FAR: f32 = 4.0;
/// How near an edge the view starts to move, and the most it moves in a frame.
const EDGE: f32 = 24.0;
const FASTEST: f32 = 18.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marquee {
    from: (f32, f32),
    to: (f32, f32),
    drawn: bool,
}

impl Marquee {
    pub fn press(x: f32, y: f32) -> Marquee {
        Marquee { from: (x, y), to: (x, y), drawn: false }
    }

    /// The pointer is at a point now; true when the rectangle changed.
    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        self.drawn |= (x - self.from.0).abs().max((y - self.from.1).abs()) >= FAR;
        let was = std::mem::replace(&mut self.to, (x, y));
        self.drawn && was != self.to
    }

    /// Whether it is a rectangle yet: let go before, it was a click.
    pub fn is_drawn(&self) -> bool {
        self.drawn
    }

    /// The rectangle, once it is one.
    pub fn rect(&self) -> Option<R> {
        let (a, b) = (self.from, self.to);
        self.drawn.then_some((a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs().max(1.0), (a.1 - b.1).abs().max(1.0)))
    }

    pub fn touches(&self, r: R) -> bool {
        self.rect().is_some_and(|m| overlaps(m, r))
    }

    pub fn paint(&self, cv: &mut Canvas) {
        let Some(r) = self.rect() else { return };
        let accent = theme::current().color("palette.accent");
        // On whole pixels, so that its lines are sharp.
        let (x, y) = (r.0.round(), r.1.round());
        let r = (x, y, ((r.0 + r.2).round() - x).max(1.0), ((r.1 + r.3).round() - y).max(1.0));
        fill_rect(cv, r.0, r.1, r.2, r.3, fade(accent, 0.14));
        for l in [(r.0, r.1, r.2, 1.0), (r.0, r.1 + r.3 - 1.0, r.2, 1.0), (r.0, r.1, 1.0, r.3), (r.0 + r.2 - 1.0, r.1, 1.0, r.3)] {
            fill_rect(cv, l.0, l.1, l.2, l.3, fade(accent, 0.8));
        }
    }
}

/// How much to scroll in this frame while the pointer is at, or past, the edges of
/// `area`: right and down are more.
pub fn pull(area: R, x: f32, y: f32) -> (f32, f32) {
    let one = |at: f32, from: f32, len: f32| {
        let edge = EDGE.min(len / 4.0);
        let past = if at < from + edge { at - from - edge } else { (at - (from + len - edge)).max(0.0) };
        (past * 0.35).clamp(-FASTEST, FASTEST)
    };
    (one(x, area.0, area.2), one(y, area.1, area.3))
}

/// What is selected: what the rectangle touches or, with `add` (Shift or Ctrl), what was
/// selected before with what it touches turned over.
pub fn picked<T: PartialEq + Copy>(before: &[T], touched: &[T], add: bool) -> Vec<T> {
    if !add {
        return touched.to_vec();
    }
    let mut v: Vec<T> = before.iter().filter(|b| !touched.contains(b)).copied().collect();
    v.extend(touched.iter().filter(|t| !before.contains(t)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_click_is_not_a_rectangle() {
        let mut m = Marquee::press(100.0, 50.0);
        assert!(!m.drag(102.0, 51.0) && m.rect().is_none() && !m.touches((0.0, 0.0, 500.0, 500.0)));
        // Backwards too, and it stays one when it comes back.
        assert!(m.drag(60.0, 20.0));
        assert_eq!(m.rect(), Some((60.0, 20.0, 40.0, 30.0)));
        assert!(m.touches((0.0, 0.0, 61.0, 21.0)) && !m.touches((101.0, 0.0, 10.0, 90.0)));
        m.drag(100.0, 50.0);
        assert!(m.is_drawn());
    }

    #[test]
    fn the_view_moves_at_its_edges_only() {
        let a = (10.0, 10.0, 400.0, 200.0);
        assert_eq!(pull(a, 200.0, 100.0), (0.0, 0.0));
        let (x, y) = pull(a, 412.0, 5.0);
        assert!(x > 0.0 && y < 0.0);
        assert_eq!(pull(a, 9000.0, 100.0).0, FASTEST);
    }

    #[test]
    fn shift_turns_over_what_it_touches() {
        assert_eq!(picked(&[1, 2], &[2, 3], false), [2, 3]);
        assert_eq!(picked(&[1, 2], &[2, 3], true), [1, 3]);
    }
}
