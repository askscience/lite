//! The rulers of a page editor: the page's length with its margins shaded, the
//! paragraph's indents and tab stops as markers, all to drag. WordCraft and Word
//! show the same marks.
//!
//! The app says where the page is on screen and what the caret's paragraph has;
//! places are points from the page's left (or top) edge. Nothing is kept here but
//! what a drag needs, which the app holds as a [`Grab`].

use resvg::tiny_skia::{FillRule, PathBuilder, Transform};

use crate::canvas::{clipped, fill_rect, paint as ink, Canvas};
use crate::color::fade;
use crate::text::{Text, Weight};
use crate::{theme, R};

/// How thick a ruler is.
pub const SIZE: f32 = 18.0;
/// Pixels a marker reaches to each side for the pointer.
const REACH: f32 = 6.0;
/// The least text a margin leaves, points.
const LEAST: f32 = 36.0;

/// A page's length along a ruler.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Ruler {
    pub r: R,
    pub upright: bool,
    /// The page's edge on screen.
    pub from: f32,
    /// Pixels of a point.
    pub px: f32,
    /// The page's length, and where its text starts and ends.
    pub page: f32,
    pub text: (f32, f32),
    pub inches: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Left,
    Center,
    Right,
    Decimal,
}

/// What the caret's paragraph has: places on the page.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Marks {
    /// Where its lines may start and end: a column, a cell. Tab stops count from here.
    pub start: f32,
    pub end: f32,
    pub first: f32,
    pub left: f32,
    pub right: f32,
    pub tabs: Vec<(f32, Tab)>,
    /// Lines run from the right: everything counts from `end`.
    pub rtl: bool,
}

/// What a drag moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grab {
    /// The page's margins: where the text starts, where it ends.
    From,
    To,
    First,
    Left,
    Right,
    Tab(usize),
}

impl Ruler {
    /// The place under the pointer, in points.
    pub fn at(&self, x: f32, y: f32) -> f32 {
        (if self.upright { y } else { x } - self.from) / self.px.max(0.01)
    }

    fn screen(&self, pt: f32) -> f32 {
        self.from + pt * self.px
    }

    /// One unit in points, and its parts.
    fn unit(&self) -> (f32, u32) {
        if self.inches { (72.0, 8) } else { (72.0 / 2.54, 4) }
    }

    /// `pt` on the ruler's small marks, counted from `zero`.
    pub fn snap(&self, pt: f32, zero: f32) -> f32 {
        let (unit, parts) = self.unit();
        let step = unit / parts as f32;
        zero + ((pt - zero) / step).round() * step
    }

    /// Whether the pointer is far enough off the ruler to take a tab stop away.
    pub fn off(&self, x: f32, y: f32) -> bool {
        let (v, a, n) = if self.upright { (x, self.r.0, self.r.2) } else { (y, self.r.1, self.r.3) };
        v < a - 14.0 || v > a + n + 22.0
    }

    /// The marker under the pointer. The small ones win over the margins they stand on.
    pub fn hit(&self, m: Option<&Marks>, x: f32, y: f32) -> Option<Grab> {
        if !crate::inside(self.r, x, y) {
            return None;
        }
        let along = if self.upright { y } else { x };
        let near = |pt: f32| (self.screen(pt) - along).abs();
        if let Some(m) = m {
            let low = y > self.r.1 + self.r.3 / 2.0;
            let mut list: Vec<(Grab, f32)> = m.tabs.iter().enumerate().map(|(i, t)| (Grab::Tab(i), near(t.0))).collect();
            list.push(if low { (Grab::Left, near(m.left)) } else { (Grab::First, near(m.first)) });
            if low {
                list.push((Grab::Right, near(m.right)));
            }
            if let Some(g) = list.into_iter().filter(|g| g.1 <= REACH).min_by(|a, b| a.1.total_cmp(&b.1)) {
                return Some(g.0);
            }
        }
        [(Grab::From, near(self.text.0)), (Grab::To, near(self.text.1))].into_iter().filter(|g| g.1 <= REACH).min_by(|a, b| a.1.total_cmp(&b.1)).map(|g| g.0)
    }

    /// Where `g` goes when the pointer is at `pt`: on a small mark, and never past what
    /// stands against it. `free` leaves the marks out.
    pub fn moved(&self, g: Grab, pt: f32, m: Option<&Marks>, free: bool) -> f32 {
        let zero = match (g, m) {
            (Grab::From | Grab::To, _) | (_, None) => 0.0,
            (_, Some(m)) if m.rtl => m.end,
            (_, Some(m)) => m.start,
        };
        let at = if free { pt } else { self.snap(pt, zero) };
        let (lo, hi) = match (g, m) {
            (Grab::From, _) => (0.0, self.text.1 - LEAST),
            (Grab::To, _) => (self.text.0 + LEAST, self.page),
            (Grab::First | Grab::Left, Some(m)) if m.rtl => (m.right + LEAST / 2.0, self.page),
            (Grab::Right, Some(m)) if m.rtl => (0.0, m.first.min(m.left) - LEAST / 2.0),
            (Grab::Tab(_), Some(m)) if m.rtl => (0.0, m.end),
            (Grab::First | Grab::Left, Some(m)) => (0.0, m.right - LEAST / 2.0),
            (Grab::Right, Some(m)) => (m.first.max(m.left) + LEAST / 2.0, self.page),
            (Grab::Tab(_), Some(m)) => (m.start, self.page),
            _ => (0.0, self.page),
        };
        at.clamp(lo.min(hi), hi.max(lo))
    }

    /// The marks along the ruler: place, and the number it has. Between two numbers
    /// there are at least 26 pixels, between two marks 5.
    pub fn scale(&self) -> Vec<(f32, Option<i32>)> {
        let (unit, parts) = self.unit();
        let mut every = 1i32;
        while (unit * every as f32) * self.px < 26.0 && every < 64 {
            every *= 2;
        }
        let mut parts = parts;
        while parts > 1 && unit / parts as f32 * self.px < 5.0 {
            parts /= 2;
        }
        let step = unit / parts as f32;
        let (a, b) = ((-self.text.0 / step).ceil() as i32, ((self.page - self.text.0) / step).floor() as i32);
        (a.max(-2000)..=b.min(2000))
            .filter(|n| *n != 0)
            .map(|n| {
                let whole = n % parts as i32 == 0;
                (self.text.0 + n as f32 * step, (whole && (n / parts as i32) % every == 0).then_some((n / parts as i32).abs()))
            })
            .collect()
    }

    /// Paints the ruler. `moving`: what is dragged and where it is now.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, m: Option<&Marks>, moving: Option<(Grab, f32)>) {
        let r = self.r;
        if !cv.visible(r.0, r.1, r.2, r.3) {
            return;
        }
        let th = theme::current();
        let (fg, muted, accent) = (th.color("palette.text"), th.color("palette.muted"), th.color("palette.accent"));
        let mut me = *self;
        let mut m = m.cloned();
        if let Some((g, at)) = moving {
            match (g, &mut m) {
                (Grab::From, _) => me.text.0 = at,
                (Grab::To, _) => me.text.1 = at,
                (Grab::First, Some(m)) => m.first = at,
                (Grab::Left, Some(m)) => {
                    m.first += at - m.left;
                    m.left = at;
                }
                (Grab::Right, Some(m)) => m.right = at,
                (Grab::Tab(i), Some(m)) => {
                    if let Some(t) = m.tabs.get_mut(i) {
                        t.0 = at;
                    }
                }
                _ => {}
            }
        }
        clipped(cv, r, |cv| {
            let bar = |cv: &mut Canvas, a: f32, b: f32, c| {
                let (a, b) = (self.screen(a).round(), self.screen(b).round());
                if self.upright {
                    fill_rect(cv, r.0 + 3.0, a, r.2 - 6.0, b - a, c);
                } else {
                    fill_rect(cv, a, r.1 + 3.0, b - a, r.3 - 6.0, c);
                }
            };
            bar(cv, 0.0, self.page, fade(fg, 0.07));
            bar(cv, me.text.0, me.text.1, fade(fg, 0.12));
            // Part of the page, at its size.
            let _page = crate::theme::unscaled();
            let mid = if self.upright { r.0 + r.2 / 2.0 } else { r.1 + r.3 / 2.0 };
            // On whole pixels: sharp, and many times cheaper than one blurred over two.
            let tick = (mid - 1.5).round();
            for (pt, n) in self.scale() {
                let at = self.screen(pt).round();
                let edge = if self.upright { (r.1, r.1 + r.3) } else { (r.0, r.0 + r.2) };
                if at < edge.0 - 10.0 || at > edge.1 + 10.0 {
                    continue;
                }
                match n {
                    Some(n) => {
                        let s = n.to_string();
                        if self.upright {
                            text.draw_center(cv, &s, mid, at + 3.0, 9.0, Weight::Regular, muted);
                        } else {
                            text.draw_center(cv, &s, at, mid + 3.0, 9.0, Weight::Regular, muted);
                        }
                    }
                    None if self.upright => fill_rect(cv, tick, at, 3.0, 1.0, fade(muted, 0.6)),
                    None => fill_rect(cv, at, tick, 1.0, 3.0, fade(muted, 0.6)),
                }
            }
            let Some(m) = &m else { return };
            let on = |g: Grab| if moving.is_some_and(|d| d.0 == g) { accent } else { fg };
            // Down from the top: the first line. Up from the bottom: the others, the end.
            let (top, low) = (r.1 + 1.0, r.1 + r.3 - 1.0);
            let point = |cv: &mut Canvas, x: f32, base: f32, tip: f32, c| {
                let mut p = PathBuilder::new();
                p.move_to(x - 4.5, base);
                p.line_to(x + 4.5, base);
                p.line_to(x, tip);
                p.close();
                if let Some(p) = p.finish() {
                    cv.fill_path(&p, &ink(c), FillRule::Winding, Transform::identity(), None);
                }
            };
            point(cv, self.screen(m.first), top, top + 6.0, on(Grab::First));
            point(cv, self.screen(m.left), low, low - 6.0, on(Grab::Left));
            point(cv, self.screen(m.right), low, low - 6.0, on(Grab::Right));
            for (i, (pt, kind)) in m.tabs.iter().enumerate() {
                let (x, c) = (self.screen(*pt).round(), on(Grab::Tab(i)));
                let foot = match kind {
                    Tab::Left => (x, 6.0),
                    Tab::Right => (x - 4.0, 6.0),
                    Tab::Center | Tab::Decimal => (x - 4.0, 10.0),
                };
                fill_rect(cv, x, low - 7.0, 2.0, 7.0, c);
                fill_rect(cv, foot.0, low - 2.0, foot.1, 2.0, c);
                if *kind == Tab::Decimal {
                    fill_rect(cv, x + 4.0, low - 6.0, 2.0, 2.0, c);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ruler() -> Ruler {
        // An A4 page at 100 % with margins of 2 cm.
        Ruler { r: (0.0, 0.0, 900.0, SIZE), upright: false, from: 50.0, px: 96.0 / 72.0, page: 595.3, text: (56.7, 538.6), inches: false }
    }

    #[test]
    fn numbers_and_marks_thin_out() {
        let r = ruler();
        let s = r.scale();
        let n: Vec<i32> = s.iter().filter_map(|m| m.1).collect();
        assert_eq!((n[0], n[1], n[2], *n.last().unwrap()), (2, 1, 1, 19), "from the text's start, both ways");
        let small = Ruler { px: 0.2, ..r }.scale();
        assert!(small.iter().filter(|m| m.1.is_some()).count() < 8 && small.len() < 25);
        let inch = Ruler { inches: true, ..r }.scale();
        assert_eq!(inch.iter().filter_map(|m| m.1).max(), Some(7));
    }

    #[test]
    fn markers_are_found_and_kept_in_order() {
        let r = ruler();
        let m = Marks { start: 56.7, end: 538.6, first: 85.0, left: 56.7, right: 538.6, tabs: vec![(200.0, Tab::Left)], rtl: false };
        let x = |pt: f32| 50.0 + pt * r.px;
        assert_eq!(r.hit(Some(&m), x(85.0), 3.0), Some(Grab::First));
        assert_eq!(r.hit(Some(&m), x(85.0), 15.0), None);
        assert_eq!(r.hit(Some(&m), x(56.7), 15.0), Some(Grab::Left));
        assert_eq!(r.hit(Some(&m), x(56.7), 3.0), Some(Grab::From), "the margin above the indent on it");
        assert_eq!(r.hit(Some(&m), x(200.0), 9.0), Some(Grab::Tab(0)));
        assert_eq!(r.hit(None, x(538.6), 9.0), Some(Grab::To));
        assert!((r.moved(Grab::Left, 90.0, Some(&m), false) - (56.7 + 35.43)).abs() < 0.1, "on the marks of its column");
        assert_eq!(r.moved(Grab::Left, 90.0, Some(&m), true), 90.0);
        assert!(r.moved(Grab::From, 600.0, None, false) < 510.0, "some text stays");
        assert!(r.moved(Grab::Right, 0.0, Some(&m), false) > 85.0);
        let m = Marks { first: 500.0, left: 538.6, right: 56.7, rtl: true, ..m };
        assert_eq!(r.moved(Grab::Left, 510.0, Some(&m), true), 510.0, "from the right for the other direction");
        assert!(r.off(100.0, 60.0) && !r.off(100.0, 20.0));
    }
}
