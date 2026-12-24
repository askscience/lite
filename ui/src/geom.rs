//! Rectangles as `(x, y, w, h)` tuples of surface pixels.

pub type R = (f32, f32, f32, f32);

pub fn inside(r: R, x: f32, y: f32) -> bool {
    x >= r.0 && y >= r.1 && x < r.0 + r.2 && y < r.1 + r.3
}

pub fn overlaps(a: R, b: R) -> bool {
    a.0 < b.0 + b.2 && b.0 < a.0 + a.2 && a.1 < b.1 + b.3 && b.1 < a.1 + a.3
}

/// Whether `inner` lies wholly inside `outer`.
pub fn contains(outer: R, inner: R) -> bool {
    inner.0 >= outer.0 && inner.1 >= outer.1 && inner.0 + inner.2 <= outer.0 + outer.2 && inner.1 + inner.3 <= outer.1 + outer.3
}

/// The smallest rectangle holding both.
pub fn union(a: R, b: R) -> R {
    let x0 = a.0.min(b.0);
    let y0 = a.1.min(b.1);
    let x1 = (a.0 + a.2).max(b.0 + b.2);
    let y1 = (a.1 + a.3).max(b.1 + b.3);
    (x0, y0, x1 - x0, y1 - y0)
}

pub fn inflate(r: R, d: f32) -> R {
    (r.0 - d, r.1 - d, r.2 + 2.0 * d, r.3 + 2.0 * d)
}

/// Puts back into `hits` the clickable areas of `region` from the last paint
/// (`prev`, the list before this paint started), for a paint that skips
/// `region` because it does not redraw it.
///
/// The runtime paints only damaged areas, one call each, and an app rebuilds
/// its hit list on every call: a part skipped with `cv.visible(..)` before its
/// hits were pushed would lose them, and a click there would find nothing
/// until that part is painted again. Push hits before such an early return, or
/// call this there. An area belongs to `region` when its center is inside it
/// and it is no bigger than `region` (a modal's whole-window area never does).
pub fn keep_hits<H: Copy>(hits: &mut Vec<(R, H)>, prev: &[(R, H)], region: R) {
    hits.extend(prev.iter().filter(|(r, _)| r.2 <= region.2 && r.3 <= region.3 && inside(region, r.0 + r.2 / 2.0, r.1 + r.3 / 2.0)));
}

/// An integer rectangle, clipped to a surface.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct IRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl IRect {
    pub fn full(w: u32, h: u32) -> IRect {
        IRect { x: 0, y: 0, w, h }
    }

    /// The pixels `r` touches, inside a `w`×`h` surface; None when it misses it.
    pub fn cover(r: R, w: u32, h: u32) -> Option<IRect> {
        let x0 = r.0.floor().max(0.0) as i64;
        let y0 = r.1.floor().max(0.0) as i64;
        let x1 = ((r.0 + r.2).ceil() as i64).min(w as i64);
        let y1 = ((r.1 + r.3).ceil() as i64).min(h as i64);
        (x1 > x0 && y1 > y0).then(|| IRect { x: x0 as u32, y: y0 as u32, w: (x1 - x0) as u32, h: (y1 - y0) as u32 })
    }

    pub fn union(self, o: IRect) -> IRect {
        let x0 = self.x.min(o.x);
        let y0 = self.y.min(o.y);
        let x1 = (self.x + self.w).max(o.x + o.w);
        let y1 = (self.y + self.h).max(o.y + o.h);
        IRect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
    }

    pub fn area(self) -> u64 {
        self.w as u64 * self.h as u64
    }
}

/// `v` on the nearest whole pixel, the same one whichever way the page is scrolled: halves
/// go down the page also above its top, and so do those a sum of fractions missed by a hair.
#[inline]
pub fn px(v: f32) -> f32 {
    (v + 0.502).floor()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_pixels_do_not_depend_on_the_scroll() {
        for i in 0..200 {
            let at = i as f32 * 58.6 + 7.3;
            for off in [0.0, 13.0, 640.0, 9000.0] {
                assert_eq!(px(at - off), px(at) - off, "{at} {off}");
            }
        }
        assert_eq!((px(10.5), px(-9.5), px(3.49), px(-0.2)), (11.0, -9.0, 3.0, 0.0));
    }

    #[test]
    fn keep_hits_puts_back_the_areas_of_a_skipped_part() {
        let prev = [((0.0, 0.0, 100.0, 100.0), 0), ((10.0, 10.0, 20.0, 20.0), 1), ((60.0, 10.0, 20.0, 20.0), 2), ((45.0, 10.0, 20.0, 20.0), 3)];
        let mut hits = Vec::new();
        keep_hits(&mut hits, &prev, (0.0, 0.0, 50.0, 50.0));
        // The small area in the part, not the whole-window one nor the one
        // whose center lies outside.
        assert_eq!(hits.iter().map(|h| h.1).collect::<Vec<_>>(), [1]);
    }
}
