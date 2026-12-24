//! Objects on a canvas with handles (LiteAura's Impress `elements.js`): which one is
//! under the pointer, dragging and resizing with snapping, the frame around the
//! chosen one. The app keeps the objects; this module works in the page's units and
//! is told how many pixels one is.

use resvg::tiny_skia::{PathBuilder, Stroke, Transform};

use crate::canvas::{fill_circle, fill_rect, Canvas};
use crate::{theme, R};

/// A handle: the sides it moves (-1 left or top, 0 none, 1 right or bottom). A line
/// has two, one per end.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Handle {
    Box(i8, i8),
    Start,
    End,
}

const BOX: [Handle; 8] = [Handle::Box(-1, -1), Handle::Box(0, -1), Handle::Box(1, -1), Handle::Box(-1, 0), Handle::Box(1, 0), Handle::Box(-1, 1), Handle::Box(0, 1), Handle::Box(1, 1)];

/// The handles of an object and where each is.
pub fn handles(r: R, line: bool) -> Vec<(Handle, f32, f32)> {
    if line {
        return vec![(Handle::Start, r.0, r.1), (Handle::End, r.0 + r.2, r.1 + r.3)];
    }
    let at = |s: i8, a: f32, w: f32| a + w * (f32::from(s) + 1.0) / 2.0;
    BOX.iter().map(|h| if let Handle::Box(x, y) = *h { (*h, at(x, r.0, r.2), at(y, r.1, r.3)) } else { (*h, 0.0, 0.0) }).collect()
}

/// The handle within `reach` of a point.
pub fn handle_at(r: R, line: bool, x: f32, y: f32, reach: f32) -> Option<Handle> {
    // Corners win over sides on a small object.
    let mut list = handles(r, line);
    list.sort_by_key(|(h, ..)| matches!(h, Handle::Box(0, _) | Handle::Box(_, 0)));
    list.into_iter().find(|(_, hx, hy)| (hx - x).abs() <= reach && (hy - y).abs() <= reach).map(|h| h.0)
}

/// Whether a point is on an object: in its box, or near its line.
pub fn on(r: R, line: bool, x: f32, y: f32, reach: f32) -> bool {
    if !line {
        return x >= r.0 - reach && x <= r.0 + r.2 + reach && y >= r.1 - reach && y <= r.1 + r.3 + reach;
    }
    let len = r.2 * r.2 + r.3 * r.3;
    let t = if len > 0.0 { (((x - r.0) * r.2 + (y - r.1) * r.3) / len).clamp(0.0, 1.0) } else { 0.0 };
    let (dx, dy) = (x - r.0 - r.2 * t, y - r.1 - r.3 * t);
    dx * dx + dy * dy <= (reach * 1.5) * (reach * 1.5)
}

/// The guide a move or a resize snapped to: a vertical (`true`) line at a place.
pub type Guide = (bool, f32);

/// Moves `v` onto the nearest of `to` within `reach`.
fn snap(v: f32, to: &[f32], reach: f32) -> Option<f32> {
    to.iter().copied().filter(|t| (t - v).abs() <= reach).min_by(|a, b| (a - v).abs().total_cmp(&(b - v).abs()))
}

/// `r` moved by (`dx`, `dy`), its edges or center snapped to the page's (and to
/// `others`' edges), unless `reach` is 0.
pub fn moved(r: R, dx: f32, dy: f32, page: (f32, f32), others: &[R], reach: f32) -> (R, Vec<Guide>) {
    let mut out = (r.0 + dx, r.1 + dy, r.2, r.3);
    let mut guides = Vec::new();
    if reach > 0.0 {
        let lines = |of: fn(&R) -> [f32; 2], size: f32| -> Vec<f32> { [0.0, size / 2.0, size].into_iter().chain(others.iter().flat_map(of)).collect() };
        let xs = lines(|o| [o.0, o.0 + o.2], page.0);
        let ys = lines(|o| [o.1, o.1 + o.3], page.1);
        for (at, size, to, vertical) in [(&mut out.0, r.2, xs, true), (&mut out.1, r.3, ys, false)] {
            let best = [0.0, size / 2.0, size].iter().filter_map(|o| snap(*at + o, &to, reach).map(|t| (t - o - *at, t))).min_by(|a, b| a.0.abs().total_cmp(&b.0.abs()));
            if let Some((d, t)) = best {
                *at += d;
                guides.push((vertical, t));
            }
        }
    }
    (out, guides)
}

/// `r` with handle `h` dragged to (`x`, `y`): `ratio` keeps its proportions from the
/// corners, `min` is the least size, snapping as in [`moved`].
pub fn resized(r: R, h: Handle, x: f32, y: f32, ratio: bool, min: f32, page: (f32, f32), reach: f32) -> (R, Vec<Guide>) {
    let mut guides = Vec::new();
    let mut to = |v: f32, size: f32, vertical: bool| match snap(v, &[0.0, size / 2.0, size], reach) {
        Some(t) if reach > 0.0 => {
            guides.push((vertical, t));
            t
        }
        _ => v,
    };
    let out = match h {
        Handle::Start => {
            let (x, y) = (to(x, page.0, true), to(y, page.1, false));
            (x, y, r.0 + r.2 - x, r.1 + r.3 - y)
        }
        Handle::End => {
            let (x, y) = (to(x, page.0, true), to(y, page.1, false));
            (r.0, r.1, x - r.0, y - r.1)
        }
        Handle::Box(sx, sy) => {
            let (mut x0, mut y0, mut x1, mut y1) = (r.0, r.1, r.0 + r.2, r.1 + r.3);
            match sx {
                -1 => x0 = to(x, page.0, true).min(x1 - min),
                1 => x1 = to(x, page.0, true).max(x0 + min),
                _ => {}
            }
            match sy {
                -1 => y0 = to(y, page.1, false).min(y1 - min),
                1 => y1 = to(y, page.1, false).max(y0 + min),
                _ => {}
            }
            if ratio && sx != 0 && sy != 0 && r.2 > 0.0 && r.3 > 0.0 {
                // The side dragged further leads.
                let k = ((x1 - x0) / r.2).max((y1 - y0) / r.3).max(min / r.2.min(r.3));
                let (w, h) = (r.2 * k, r.3 * k);
                if sx < 0 { x0 = x1 - w } else { x1 = x0 + w }
                if sy < 0 { y0 = y1 - h } else { y1 = y0 + h }
            }
            (x0, y0, x1 - x0, y1 - y0)
        }
    };
    (out, guides)
}

/// A thin rectangle on whole device pixels, at least one wide: a crisp line at any
/// scale, and a slide's places are fractions.
fn edge(cv: &mut Canvas, x: f32, y: f32, w: f32, h: f32, c: resvg::tiny_skia::Color) {
    let s = cv.scale();
    let on = |a: f32, len: f32| {
        let a0 = (a * s).round();
        (a0 / s, ((a + len) * s).round().max(a0 + 1.0) / s - a0 / s)
    };
    let ((x, w), (y, h)) = (on(x, w), on(y, h));
    fill_rect(cv, x, y, w, h, c);
}

/// The frame and handles around the chosen object, `r` on screen.
pub fn paint(cv: &mut Canvas, r: R, line: bool) {
    let th = theme::current();
    let accent = th.color("palette.accent");
    if !line {
        edge(cv, r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, 1.0, accent);
        edge(cv, r.0 - 1.0, r.1 + r.3, r.2 + 2.0, 1.0, accent);
        edge(cv, r.0 - 1.0, r.1, 1.0, r.3, accent);
        edge(cv, r.0 + r.2, r.1, 1.0, r.3, accent);
    }
    for (_, x, y) in handles(r, line) {
        fill_circle(cv, x, y, 5.5, accent);
        fill_circle(cv, x, y, 3.5, resvg::tiny_skia::Color::WHITE);
    }
}

/// The same turned by `angle` degrees about its middle; without `handles` it can only
/// be moved.
pub fn paint_turned(cv: &mut Canvas, r: R, line: bool, angle: f32, with_handles: bool) {
    if angle == 0.0 && with_handles {
        return paint(cv, r, line);
    }
    let accent = theme::current().color("palette.accent");
    let mid = (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    let corners = [(r.0, r.1), (r.0 + r.2, r.1), (r.0 + r.2, r.1 + r.3), (r.0, r.1 + r.3)].map(|p| turned(p, mid, angle));
    let mut b = PathBuilder::new();
    b.move_to(corners[0].0, corners[0].1);
    if line {
        b.line_to(corners[2].0, corners[2].1);
    } else {
        corners[1..].iter().for_each(|p| b.line_to(p.0, p.1));
        b.close();
    }
    if let Some(p) = b.finish() {
        cv.stroke_path(&p, &crate::canvas::paint(accent), &Stroke::default(), Transform::identity(), None);
    }
    for (_, x, y) in handles(r, line).into_iter().filter(|_| with_handles) {
        let (x, y) = turned((x, y), mid, angle);
        fill_circle(cv, x, y, 5.5, accent);
        fill_circle(cv, x, y, 3.5, resvg::tiny_skia::Color::WHITE);
    }
}

/// `p` turned by `angle` degrees clockwise about `mid`.
pub fn turned(p: (f32, f32), mid: (f32, f32), angle: f32) -> (f32, f32) {
    let (sn, cs) = angle.to_radians().sin_cos();
    let (x, y) = (p.0 - mid.0, p.1 - mid.1);
    (mid.0 + x * cs - y * sn, mid.1 + x * sn + y * cs)
}

/// `now` is `was` sized in its own directions while it stands turned by `angle`: put so
/// that the side that was not dragged stays where it was.
pub fn settled(was: R, now: R, angle: f32) -> R {
    let mid = |r: R| (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    let c = turned(mid(now), mid(was), angle);
    (c.0 - now.2 / 2.0, c.1 - now.3 / 2.0, now.2, now.3)
}

/// The guides being snapped to, over a page shown at `page` with `z` pixels a unit.
pub fn paint_guides(cv: &mut Canvas, page: R, z: f32, guides: &[Guide]) {
    let c = theme::current().color("palette.accent");
    for (vertical, at) in guides {
        if *vertical {
            edge(cv, (page.0 + at * z).round(), page.1, 1.0, page.3, c);
        } else {
            edge(cv, page.0, (page.1 + at * z).round(), page.2, 1.0, c);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: (f32, f32) = (640.0, 360.0);
    const O: R = (100.0, 100.0, 200.0, 100.0);

    #[test]
    fn a_frame_at_a_fraction_of_a_pixel_is_drawn_whole() {
        use resvg::tiny_skia::Pixmap;
        for i in 0..40 {
            let k = i as f32 * 0.037;
            for s in [1.0, 1.5, 2.0] {
                let mut pm = Pixmap::new(120, 90).unwrap();
                let mut cv = Canvas::scaled(pm.as_mut(), 0, 0, 60, 45, s);
                paint(&mut cv, (10.0 + k, 9.0 + k, 30.3 + k, 20.7), false);
                paint_guides(&mut cv, (2.0, 2.0, 50.0, 40.0), 0.3 + k, &[(true, 20.0), (false, 11.0)]);
                assert!(pm.pixels().iter().any(|p| p.alpha() == 255));
            }
        }
    }

    #[test]
    fn moving_snaps_to_the_middle() {
        let (r, g) = moved(O, 117.0, 3.0, PAGE, &[], 6.0);
        assert_eq!(r, (220.0, 103.0, 200.0, 100.0));
        assert_eq!(g, vec![(true, 320.0)]);
        assert_eq!(moved(O, 117.0, 3.0, PAGE, &[], 0.0).0, (217.0, 103.0, 200.0, 100.0));
        assert_eq!(moved(O, 3.0, 0.0, PAGE, &[(105.0, 300.0, 10.0, 10.0)], 6.0).0 .0, 105.0);
    }

    #[test]
    fn a_turned_object_keeps_its_other_side() {
        let near = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01;
        assert!(near(turned((10.0, 0.0), (0.0, 0.0), 90.0), (0.0, 10.0)));
        // Made wider to the right, standing on its end: the top stays.
        let was = (100.0, 100.0, 100.0, 40.0);
        let r = settled(was, (100.0, 100.0, 160.0, 40.0), 90.0);
        let top = |r: R| turned((r.0, r.1 + r.3 / 2.0), (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0), 90.0);
        assert!(near(top(was), top(r)) && (r.2, r.3) == (160.0, 40.0), "{r:?}");
        assert_eq!(settled(was, (90.0, 100.0, 110.0, 40.0), 0.0), (90.0, 100.0, 110.0, 40.0));
    }

    #[test]
    fn resizing_keeps_a_side_and_the_ratio() {
        let (r, _) = resized(O, Handle::Box(1, 1), 400.0, 210.0, false, 4.0, PAGE, 0.0);
        assert_eq!(r, (100.0, 100.0, 300.0, 110.0));
        let (r, _) = resized(O, Handle::Box(-1, -1), 0.0, 90.0, true, 4.0, PAGE, 0.0);
        assert_eq!(r, (0.0, 50.0, 300.0, 150.0));
        let (r, _) = resized(O, Handle::Box(1, 0), 0.0, 0.0, false, 4.0, PAGE, 0.0);
        assert_eq!(r.2, 4.0, "never inside out");
        let (r, _) = resized((10.0, 10.0, 50.0, 0.0), Handle::End, 5.0, 60.0, false, 4.0, PAGE, 0.0);
        assert_eq!(r, (10.0, 10.0, -5.0, 50.0));
    }

    #[test]
    fn hits() {
        assert_eq!(handle_at(O, false, 301.0, 199.0, 6.0), Some(Handle::Box(1, 1)));
        assert_eq!(handle_at(O, false, 200.0, 150.0, 6.0), None);
        assert!(on(O, false, 150.0, 150.0, 2.0) && !on(O, false, 90.0, 150.0, 2.0));
        let l = (0.0, 0.0, 100.0, 100.0);
        assert!(on(l, true, 50.0, 52.0, 4.0) && !on(l, true, 80.0, 20.0, 4.0));
    }
}
