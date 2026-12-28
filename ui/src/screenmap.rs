//! The screens of a desk drawn small, to choose one and to drag them into the places
//! they stand in ([`ScreenMap`]), and the geometry behind it: screens touch and never
//! overlap ([`attach`], [`tidy`], [`resized`]).
//!
//! ```no_run
//! # use lite_ui::screenmap::ScreenMap;
//! let mut m = ScreenMap::default();
//! m.layout((0.0, 0.0, 400.0, 150.0), &[(0, 0, 1536, 960), (1536, 0, 2560, 1440)]);
//! m.press(20.0, 40.0);            // the screen under the pointer is chosen
//! m.drag(300.0, 40.0);
//! if let Some(places) = m.release() { /* where each stands now */ }
//! ```

use crate::access::{self, Info, Role};
use crate::canvas::{fill_ring, fill_rrect};
use crate::text::{Text, Weight};
use crate::{color, inside, theme, Canvas, R};

/// A screen's place and size, logical pixels.
pub type Desk = (i32, i32, i32, i32);

/// How near two edges come before they line up, logical pixels.
const SNAP: i32 = 60;
/// How much two neighbours share of an edge, at least.
const SHARE: i32 = 40;
/// The pointer moves so far before a press becomes a drag.
const SLOP: f32 = 4.0;

fn overlap(a: Desk, b: Desk) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// Whether two screens share a piece of an edge, so the pointer goes across.
fn touch(a: Desk, b: Desk) -> bool {
    let along = |p: i32, l: i32, q: i32, m: i32| (p + l).min(q + m) - p.max(q) > 0;
    ((a.0 + a.2 == b.0 || b.0 + b.2 == a.0) && along(a.1, a.3, b.1, b.3)) || ((a.1 + a.3 == b.1 || b.1 + b.3 == a.1) && along(a.0, a.2, b.0, b.2))
}

/// `v` moved onto the nearest of `lines` when one is within [`SNAP`].
fn snap(v: i32, lines: [i32; 3]) -> i32 {
    lines.into_iter().filter(|l| (l - v).abs() <= SNAP).min_by_key(|l| (l - v).abs()).unwrap_or(v)
}

/// The place nearest to `r` where it touches one of `others` and covers none, on the
/// side of the neighbour its middle leans to; its edges and middle line up with the neighbour's when they are near.
pub fn attach(r: Desk, others: &[Desk]) -> (i32, i32) {
    let (w, h) = (r.2, r.3);
    let mut best: Option<(i64, (i32, i32))> = None;
    for o in others {
        let y = snap(r.1, [o.1, o.1 + (o.3 - h) / 2, o.1 + o.3 - h]).clamp(o.1 - h + SHARE.min(h), o.1 + o.3 - SHARE.min(o.3));
        let x = snap(r.0, [o.0, o.0 + (o.2 - w) / 2, o.0 + o.2 - w]).clamp(o.0 - w + SHARE.min(w), o.0 + o.2 - SHARE.min(o.2));
        // How far apart the middles are, by the sizes: the larger one says the side.
        let dx = (2 * r.0 + w - 2 * o.0 - o.2) as i64 * (h + o.3) as i64;
        let dy = (2 * r.1 + h - 2 * o.1 - o.3) as i64 * (w + o.2) as i64;
        let side = if dx.abs() >= dy.abs() { (dx > 0) as usize } else { 2 + (dy > 0) as usize };
        for (n, at) in [(o.0 - w, y), (o.0 + o.2, y), (x, o.1 - h), (x, o.1 + o.3)].into_iter().enumerate() {
            let c = (at.0, at.1, w, h);
            if others.iter().any(|p| overlap(c, *p)) {
                continue;
            }
            let d = (at.0 - r.0) as i64 * (at.0 - r.0) as i64 + (at.1 - r.1) as i64 * (at.1 - r.1) as i64 + if n == side { 0 } else { 1 << 40 };
            if best.is_none_or(|b| d < b.0) {
                best = Some((d, at));
            }
        }
    }
    match best {
        Some((_, at)) => at,
        // Every side of every neighbour is taken: past the right end.
        None => (others.iter().map(|o| o.0 + o.2).max().unwrap_or(0), others.first().map_or(0, |o| o.1)),
    }
}

/// The same screens with no gap and no overlap, the top left corner of them all at
/// (0, 0). `fixed` stays where it is among them (the screen just moved).
pub fn tidy(rects: &[Desk], fixed: Option<usize>) -> Vec<Desk> {
    let mut out = rects.to_vec();
    if out.is_empty() {
        return out;
    }
    let first = fixed.unwrap_or_else(|| (0..out.len()).min_by_key(|&i| (rects[i].0, rects[i].1)).unwrap_or(0));
    let mut placed = vec![first];
    while placed.len() < out.len() {
        let done: Vec<Desk> = placed.iter().map(|&i| out[i]).collect();
        // The one nearest to those already placed.
        let gap = |r: &Desk| {
            done.iter()
                .map(|o| ((o.0 - r.0 - r.2).max(r.0 - o.0 - o.2).max(0) + (o.1 - r.1 - r.3).max(r.1 - o.1 - o.3).max(0)) as i64)
                .min()
                .unwrap_or(0)
        };
        let next = (0..out.len()).filter(|i| !placed.contains(i)).min_by_key(|&i| (gap(&out[i]), out[i].0, out[i].1)).expect("one left");
        let r = out[next];
        if done.iter().any(|o| overlap(r, *o)) || !done.iter().any(|o| touch(r, *o)) {
            let at = attach(r, &done);
            out[next] = (at.0, at.1, r.2, r.3);
        }
        placed.push(next);
    }
    origin(&mut out);
    out
}

/// The screens after number `i` got the size `to`: those to its right and below move
/// with its edges, so neighbours stay neighbours.
pub fn resized(rects: &[Desk], i: usize, to: (i32, i32)) -> Vec<Desk> {
    let Some(&old) = rects.get(i) else { return rects.to_vec() };
    let mut out = rects.to_vec();
    out[i] = (old.0, old.1, to.0, to.1);
    for (k, r) in out.iter_mut().enumerate().filter(|(k, _)| *k != i) {
        if rects[k].0 >= old.0 + old.2 {
            r.0 += to.0 - old.2;
        }
        if rects[k].1 >= old.1 + old.3 {
            r.1 += to.1 - old.3;
        }
    }
    tidy(&out, Some(i))
}

fn origin(v: &mut [Desk]) {
    let (x, y) = (v.iter().map(|r| r.0).min().unwrap_or(0), v.iter().map(|r| r.1).min().unwrap_or(0));
    for r in v {
        r.0 -= x;
        r.1 -= y;
    }
}

/// The map: see the module.
#[derive(Default)]
pub struct ScreenMap {
    area: R,
    desks: Vec<Desk>,
    /// Map pixels for one logical pixel, and where the desk's (0, 0) is.
    k: f32,
    zero: (f32, f32),
    /// The screen held, the pointer's offset in it, where the press was, whether it moves.
    held: Option<(usize, (f32, f32), (f32, f32), bool)>,
    at: (f32, f32),
}

impl ScreenMap {
    /// Fits the screens into `area`. While one is dragged the scale stays.
    pub fn layout(&mut self, area: R, desks: &[Desk]) {
        if self.held.is_some_and(|h| h.3) && self.area == area && self.desks.len() == desks.len() {
            return;
        }
        self.area = area;
        self.desks = desks.to_vec();
        let (x0, y0) = (desks.iter().map(|r| r.0).min().unwrap_or(0), desks.iter().map(|r| r.1).min().unwrap_or(0));
        let (x1, y1) = (desks.iter().map(|r| r.0 + r.2).max().unwrap_or(1), desks.iter().map(|r| r.1 + r.3).max().unwrap_or(1));
        let (w, h) = ((x1 - x0).max(1) as f32, (y1 - y0).max(1) as f32);
        // Room around them, to drag one to the other side.
        self.k = ((area.2 - 24.0) / (w * 1.35)).min((area.3 - 24.0) / (h * 1.25)).max(0.0001);
        self.zero = (area.0 + (area.2 - w * self.k) / 2.0 - x0 as f32 * self.k, area.1 + (area.3 - h * self.k) / 2.0 - y0 as f32 * self.k);
    }

    /// Screen `i` on the map.
    pub fn rect(&self, i: usize) -> R {
        let Some(d) = self.desks.get(i) else { return (0.0, 0.0, 0.0, 0.0) };
        let (w, h) = (d.2 as f32 * self.k, d.3 as f32 * self.k);
        match self.held {
            Some((n, off, _, true)) if n == i => (self.at.0 - off.0, self.at.1 - off.1, w, h),
            _ => (self.zero.0 + d.0 as f32 * self.k, self.zero.1 + d.1 as f32 * self.k, w, h),
        }
    }

    pub fn at(&self, x: f32, y: f32) -> Option<usize> {
        (0..self.desks.len()).rev().find(|&i| inside(self.rect(i), x, y))
    }

    /// Takes hold of the screen at the pointer, and tells which.
    pub fn press(&mut self, x: f32, y: f32) -> Option<usize> {
        let i = self.at(x, y)?;
        let r = self.rect(i);
        self.at = (x, y);
        self.held = Some((i, (x - r.0, y - r.1), (x, y), false));
        Some(i)
    }

    /// The pointer moved; true when the map changed.
    pub fn drag(&mut self, x: f32, y: f32) -> bool {
        let Some(h) = &mut self.held else { return false };
        if !h.3 && (self.desks.len() < 2 || (x - h.2 .0).hypot(y - h.2 .1) < SLOP) {
            return false;
        }
        h.3 = true;
        let a = self.area;
        self.at = (x.clamp(a.0, a.0 + a.2), y.clamp(a.1, a.1 + a.3));
        true
    }

    pub fn holding(&self) -> bool {
        self.held.is_some()
    }

    /// Lets go: the places of all the screens when one was moved to another.
    pub fn release(&mut self) -> Option<Vec<Desk>> {
        let (i, off, _, moved) = self.held?;
        if !moved {
            self.held = None;
            return None;
        }
        self.held = None;
        let d = *self.desks.get(i)?;
        let to = (((self.at.0 - off.0 - self.zero.0) / self.k).round() as i32, ((self.at.1 - off.1 - self.zero.1) / self.k).round() as i32);
        self.placed(i, (to.0, to.1, d.2, d.3))
    }

    /// Moves screen `i` past its neighbour in a direction (the arrow keys):
    /// (-1, 0) left, (1, 0) right, (0, -1) up, (0, 1) down.
    pub fn step(&mut self, i: usize, dir: (i32, i32)) -> Option<Vec<Desk>> {
        let d = *self.desks.get(i)?;
        let o = self.desks.iter().enumerate().filter(|(k, _)| *k != i).map(|(_, r)| *r).min_by_key(|r| (r.0 - d.0).abs() + (r.1 - d.1).abs())?;
        let to = match dir {
            (-1, _) => (o.0 - d.2, o.1),
            (1, _) => (o.0 + o.2, o.1),
            (_, -1) => (o.0, o.1 - d.3),
            _ => (o.0, o.1 + o.3),
        };
        self.placed(i, (to.0, to.1, d.2, d.3))
    }

    fn placed(&mut self, i: usize, to: Desk) -> Option<Vec<Desk>> {
        let others: Vec<Desk> = self.desks.iter().enumerate().filter(|(k, _)| *k != i).map(|(_, r)| *r).collect();
        if others.is_empty() {
            return None;
        }
        let at = attach(to, &others);
        let mut all = self.desks.clone();
        all[i] = (at.0, at.1, to.2, to.3);
        let all = tidy(&all, Some(i));
        let mut was = self.desks.clone();
        origin(&mut was);
        (all != was).then_some(all)
    }

    /// Draws the screens with their `labels`; the chosen one in the accent.
    pub fn paint(&self, cv: &mut Canvas, text: &mut Text, labels: &[String], chosen: usize, hover: impl Fn(usize) -> f32) {
        let t = theme::current();
        let (accent, ink) = (t.color("palette.accent"), t.color("palette.text"));
        let field = t.color("palette.field");
        // The one held is drawn over the others.
        let held = self.held.filter(|h| h.3).map(|h| h.0);
        let order = (0..self.desks.len()).filter(|i| Some(*i) != held).chain(held);
        for i in order {
            let r = self.rect(i);
            let r = (r.0.round() + 1.0, r.1.round() + 1.0, r.2.round() - 2.0, r.3.round() - 2.0);
            if !cv.visible(r.0, r.1, r.2, r.3) {
                continue;
            }
            let on = i == chosen;
            access::add(cv, r, || Info::new(Role::Row, labels.get(i).map(String::as_str).unwrap_or("")).on(on));
            fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, field);
            fill_rrect(cv, r.0, r.1, r.2, r.3, 6.0, color::fade(accent, if on { 0.22 } else { 0.06 + 0.08 * hover(i) }));
            let line = if on { accent } else { color::fade(ink, 0.35) };
            let e = if on { 2.0 } else { 1.0 };
            fill_ring(cv, (r.0, r.1, r.2, r.3, 6.0), (r.0 + e, r.1 + e, r.2 - 2.0 * e, r.3 - 2.0 * e, 6.0 - e), line);
            if let Some(l) = labels.get(i) {
                let max = r.2 - 12.0;
                let w = text.width(l, 12.5, Weight::Medium).min(max);
                text.draw_fit(cv, l, (r.0 + (r.2 - w) / 2.0).round(), (r.1 + r.3 / 2.0 + 4.5).round(), 12.5, Weight::Medium, ink, max);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Desk = (0, 0, 1536, 960);
    const B: Desk = (1536, 0, 2560, 1440);

    fn good(v: &[Desk]) {
        for (i, a) in v.iter().enumerate() {
            assert!(v.iter().enumerate().all(|(k, b)| k == i || !overlap(*a, *b)), "{v:?}");
            assert!(v.len() == 1 || v.iter().enumerate().any(|(k, b)| k != i && touch(*a, *b)), "{v:?}");
        }
        assert_eq!((v.iter().map(|r| r.0).min(), v.iter().map(|r| r.1).min()), (Some(0), Some(0)));
    }

    #[test]
    fn a_screen_sticks_to_its_neighbour() {
        // Near the right edge, tops almost level: lined up.
        assert_eq!(attach((1600, 30, 2560, 1440), &[A]), (1536, 0));
        // Mostly above.
        assert_eq!(attach((100, -900, 1536, 960), &[A]), (100, -960));
        // On top of it: the nearest free side.
        let at = attach((700, 10, 800, 600), &[A]);
        assert!(!overlap((at.0, at.1, 800, 600), A));
    }

    #[test]
    fn gaps_and_overlaps_go() {
        let v = tidy(&[(0, 0, 1000, 600), (1500, 80, 800, 600), (400, 100, 900, 700)], None);
        good(&v);
        assert_eq!(tidy(&[A, B], None), [A, B], "what is right stays");
        good(&tidy(&[(200, 300, 100, 100)], None));
    }

    #[test]
    fn neighbours_follow_a_new_size() {
        // The left screen at a larger scale: the right one comes nearer.
        assert_eq!(resized(&[A, B], 0, (1024, 640)), [(0, 0, 1024, 640), (1024, 0, 2560, 1440)]);
        let below = [(0, 0, 1536, 960), (0, 960, 1920, 1080)];
        assert_eq!(resized(&below, 0, (1024, 640))[1], (0, 640, 1920, 1080));
    }

    #[test]
    fn dragging_moves_a_screen_to_the_other_side() {
        let mut m = ScreenMap::default();
        m.layout((0.0, 0.0, 500.0, 200.0), &[A, B]);
        let r = m.rect(1);
        assert_eq!(m.press(r.0 + 10.0, r.1 + 10.0), Some(1));
        assert!(!m.drag(r.0 + 11.0, r.1 + 10.0), "a click is not a drag");
        assert!(m.drag(2.0, r.1 + 10.0));
        let v = m.release().unwrap();
        good(&v);
        assert_eq!(v, [(2560, 0, 1536, 960), (0, 0, 2560, 1440)]);
        // The arrows do the same.
        assert_eq!(m.step(1, (-1, 0)), Some(v));
        assert_eq!(m.step(1, (1, 0)), None, "it is there already");
        // A click moves nothing.
        m.press(r.0 + 10.0, r.1 + 10.0);
        assert_eq!(m.release(), None);
    }

    #[test]
    fn a_screen_unplugged_while_it_is_dragged() {
        let mut m = ScreenMap { desks: vec![A], ..ScreenMap::default() };
        m.held = Some((2, (0.0, 0.0), (0.0, 0.0), true));
        assert!(m.release().is_none());
        assert!(m.held.is_none());
    }
}
