//! The edges of a window: a thin band along its sides, and longer corners, that
//! resize it with the plain mouse. The runtime ([`crate::app`]) runs them for every
//! window, so no app knows of them.
//!
//! Where the window has a margin for its shadow, most of the band lies out there,
//! beside the card, and little of the card is taken; where the compositor draws
//! the shadow the whole band is inside. Either way it is thin: a scroll bar or a
//! button a few pixels from the edge gets its clicks.

use wayland_protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::Shape;
use wayland_protocols::xdg::shell::client::xdg_toplevel::ResizeEdge;

/// How far the band reaches out of the card, where there is a margin.
pub const OUTSIDE: f32 = 7.0;
/// How much of each side of a tile lets the pointer through to what is under it: the
/// strip in the gap that resizes the tiles (lite-bar). With the usual gap of 4 px it is
/// 12 px wide, as LiteAura's.
pub const PASS: f32 = 4.0;
/// How far along both sides a corner reaches.
const CORNER: f32 = 16.0;

/// How deep the band is outside and inside the card.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Band {
    outside: f32,
    inside: f32,
}

impl Band {
    /// For a window with a shadow margin of its own.
    pub const AROUND: Band = Band { outside: OUTSIDE, inside: 3.0 };
    /// For one whose surface ends at the card.
    pub const WITHIN: Band = Band { outside: 0.0, inside: 6.0 };
}

/// A side or a corner: -1, 0 or 1 across (left, none, right) and down.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Edge(i8, i8);

impl Edge {
    /// The edge without the axes that cannot change; `None` when none is left.
    pub fn but_fixed(self, fixed: (bool, bool)) -> Option<Edge> {
        let e = Edge(if fixed.0 { 0 } else { self.0 }, if fixed.1 { 0 } else { self.1 });
        (e != Edge(0, 0)).then_some(e)
    }

    /// Which side across (-1 left, 1 right) and down (-1 top, 1 bottom).
    pub fn sides(self) -> (i8, i8) {
        (self.0, self.1)
    }

    pub fn toplevel(self) -> ResizeEdge {
        match self {
            Edge(0, -1) => ResizeEdge::Top,
            Edge(0, 1) => ResizeEdge::Bottom,
            Edge(-1, 0) => ResizeEdge::Left,
            Edge(1, 0) => ResizeEdge::Right,
            Edge(-1, -1) => ResizeEdge::TopLeft,
            Edge(1, -1) => ResizeEdge::TopRight,
            Edge(-1, 1) => ResizeEdge::BottomLeft,
            Edge(1, 1) => ResizeEdge::BottomRight,
            _ => ResizeEdge::None,
        }
    }

    pub fn cursor(self) -> Shape {
        match self {
            Edge(0, -1) => Shape::NResize,
            Edge(0, 1) => Shape::SResize,
            Edge(-1, 0) => Shape::WResize,
            Edge(1, 0) => Shape::EResize,
            Edge(-1, -1) => Shape::NwResize,
            Edge(1, -1) => Shape::NeResize,
            Edge(-1, 1) => Shape::SwResize,
            Edge(1, 1) => Shape::SeResize,
            _ => Shape::Default,
        }
    }
}

/// The edge of a card of `size` with corners of `radius` at (`x`, `y`), in the
/// card's coordinates.
pub fn at(size: (f32, f32), radius: f32, band: Band, x: f32, y: f32) -> Option<Edge> {
    // How far inside the card, from the nearer side of each axis.
    let side = |v: f32, len: f32| if v < len / 2.0 { (v, -1) } else { (len - v, 1) };
    let ((dx, ex), (dy, ey)) = (side(x, size.0), side(y, size.1));
    if dx < -band.outside || dy < -band.outside {
        return None;
    }
    // What a rounded corner cuts off belongs to the corner, and a little of the
    // card along the curve.
    let r = radius.clamp(0.0, CORNER);
    let curve = dx < r && dy < r && (r - dx).hypot(r - dy) > r - band.inside;
    if dx >= band.inside && dy >= band.inside && !curve {
        return None;
    }
    // Along both sides near a corner.
    let (nx, ny) = (dx < CORNER, dy < CORNER);
    Some(if nx && ny {
        Edge(ex, ey)
    } else if nx {
        Edge(ex, 0)
    } else {
        Edge(0, ey)
    })
}

/// The pointer and the edges, kept by the runtime.
#[derive(Default)]
pub(crate) struct Edges {
    /// The edge under the pointer.
    pub over: Option<Edge>,
    /// The left button went down in the app: its drag goes on over the edges.
    pub held: bool,
    serial: u32,
}

impl Edges {
    /// The pointer came onto a surface: the serial a cursor needs.
    pub fn entered(&mut self, serial: u32) {
        *self = Edges { serial, ..Edges::default() };
    }

    pub fn serial(&self) -> u32 {
        self.serial
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CARD: (f32, f32) = (400.0, 300.0);

    fn edge(band: Band, x: f32, y: f32) -> Option<(i8, i8)> {
        at(CARD, 16.0, band, x, y).map(|e| (e.0, e.1))
    }

    #[test]
    fn every_side_and_corner() {
        for band in [Band::AROUND, Band::WITHIN] {
            let k = 1.0;
            assert_eq!(edge(band, 200.0, k), Some((0, -1)));
            assert_eq!(edge(band, 200.0, 300.0 - k), Some((0, 1)));
            assert_eq!(edge(band, k, 150.0), Some((-1, 0)));
            assert_eq!(edge(band, 400.0 - k, 150.0), Some((1, 0)));
            assert_eq!(edge(band, k, k), Some((-1, -1)));
            assert_eq!(edge(band, 400.0 - k, k), Some((1, -1)));
            assert_eq!(edge(band, k, 300.0 - k), Some((-1, 1)));
            assert_eq!(edge(band, 400.0 - k, 300.0 - k), Some((1, 1)));
            // Along a side, still the corner's.
            assert_eq!(edge(band, 14.0, k), Some((-1, -1)));
            assert_eq!(edge(band, k, 14.0), Some((-1, -1)));
            assert_eq!(edge(band, 17.0, k), Some((0, -1)));
            assert_eq!(edge(band, 200.0, 150.0), None);
        }
    }

    #[test]
    fn the_band_is_outside_where_there_is_room() {
        assert_eq!(edge(Band::AROUND, -6.0, 150.0), Some((-1, 0)));
        assert_eq!(edge(Band::AROUND, -9.0, 150.0), None);
        assert_eq!(edge(Band::AROUND, 406.0, 306.0), Some((1, 1)));
        // A scroll bar 4 px from the side keeps its clicks.
        assert_eq!(edge(Band::AROUND, 396.0, 150.0), None);
        assert_eq!(edge(Band::WITHIN, 393.0, 150.0), None);
        // The window's controls start 10 px in.
        assert_eq!(edge(Band::WITHIN, 12.0, 14.0), None);
    }

    #[test]
    fn a_fixed_axis_has_no_edges() {
        let corner = at(CARD, 16.0, Band::WITHIN, 1.0, 1.0).unwrap();
        assert_eq!(corner.but_fixed((true, false)), Some(Edge(0, -1)));
        assert_eq!(corner.but_fixed((true, true)), None);
        assert_eq!(corner.toplevel(), ResizeEdge::TopLeft);
        assert_eq!(corner.cursor(), Shape::NwResize);
    }
}
