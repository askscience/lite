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
