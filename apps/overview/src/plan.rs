//! Where the workspaces and their windows go: pure geometry.

use lite_ui::R;

/// The search field and the margins of the stage.
pub const SEARCH_H: f32 = 40.0;
const TOP: f32 = 14.0;
const PAD: f32 = 24.0;
const GAP: f32 = 16.0;
/// A workspace's head line, above its windows.
pub const HEAD: f32 = 30.0;
const INNER: f32 = 10.0;
/// The strip of the new workspace.
const PLUS_W: f32 = 72.0;
/// No tile is wider: one window does not fill the screen.
const TILE_MAX: f32 = 440.0;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub search: R,
    /// One area for each workspace.
    pub desks: Vec<R>,
    /// The windows' tiles, by workspace.
    pub tiles: Vec<Vec<R>>,
    /// Where a window goes to a workspace of its own.
    pub plus: R,
}

/// `n` equal boxes of shape `aspect` (width / height) in `area`, in the number of
/// columns that makes them largest, each at most `max_w` wide; rows are centered.
pub fn boxes(n: usize, area: R, aspect: f32, gap: f32, max_w: f32) -> Vec<R> {
    if n == 0 || area.2 <= 0.0 || area.3 <= 0.0 {
        return Vec::new();
    }
    let mut best = (0.0f32, 1usize);
    for cols in 1..=n {
        let rows = n.div_ceil(cols);
        let w = (area.2 - (cols - 1) as f32 * gap) / cols as f32;
        let h = (area.3 - (rows - 1) as f32 * gap) / rows as f32;
        let w = w.min(h * aspect).min(max_w);
        if w > best.0 + 0.5 {
            best = (w, cols);
        }
    }
    let (w, cols) = (best.0.max(1.0), best.1);
    let h = w / aspect;
    let rows = n.div_ceil(cols);
    let y0 = area.1 + (area.3 - rows as f32 * h - (rows - 1) as f32 * gap) / 2.0;
    (0..n)
        .map(|i| {
            let (r, c) = (i / cols, i % cols);
            let in_row = if r + 1 == rows { n - r * cols } else { cols };
            let x0 = area.0 + (area.2 - in_row as f32 * w - (in_row - 1) as f32 * gap) / 2.0;
            ((x0 + c as f32 * (w + gap)).round(), (y0 + r as f32 * (h + gap)).round(), w.floor(), h.floor())
        })
        .collect()
}

/// `n` areas that share all of `area`, near the screen's shape.
fn cells(n: usize, area: R) -> Vec<R> {
    let mut best = (f32::MAX, 1);
    for cols in 1..=n.max(1) {
        let rows = n.max(1).div_ceil(cols);
        let (w, h) = ((area.2 - (cols - 1) as f32 * GAP) / cols as f32, (area.3 - (rows - 1) as f32 * GAP) / rows as f32);
        // How far from a 16:10 screen, and the room a short last row wastes.
        let off = ((w / h.max(1.0)) / 1.6).ln().abs() + (rows * cols - n.max(1)) as f32 * 0.12;
        if off < best.0 {
            best = (off, cols);
        }
    }
    let cols = best.1;
    let rows = n.max(1).div_ceil(cols);
    let h = (area.3 - (rows - 1) as f32 * GAP) / rows as f32;
    (0..n)
        .map(|i| {
            let (r, c) = (i / cols, i % cols);
            // A short last row takes the whole width.
            let in_row = if r + 1 == rows { n - r * cols } else { cols };
            let w = (area.2 - (in_row - 1) as f32 * GAP) / in_row as f32;
            ((area.0 + c as f32 * (w + GAP)).round(), (area.1 + r as f32 * (h + GAP)).round(), w.floor(), h.floor())
        })
        .collect()
}

/// The stage of a `w`×`h` surface for workspaces with `counts` windows each.
pub fn plan(counts: &[usize], w: f32, h: f32) -> Plan {
    let sw = 460.0f32.min(w - 2.0 * PAD);
    let search = (((w - sw) / 2.0).round(), TOP, sw, SEARCH_H);
    let top = TOP + SEARCH_H + GAP;
    let bottom = h - PAD;
    let plus = (w - PAD - PLUS_W, top, PLUS_W, bottom - top);
    let area = (PAD, top, plus.0 - GAP - PAD, bottom - top);
    let desks = cells(counts.len(), area);
    let tiles = desks.iter().zip(counts).map(|(d, n)| boxes(*n, (d.0 + INNER, d.1 + HEAD, d.2 - 2.0 * INNER, d.3 - HEAD - INNER), 1.5, 10.0, TILE_MAX)).collect();
    Plan { search, desks, tiles, plus }
}

/// The tile that an arrow key reaches from `from`: the nearest one that way.
pub fn step(tiles: &[R], from: usize, dx: i32, dy: i32) -> Option<usize> {
    let mid = |r: &R| (r.0 + r.2 / 2.0, r.1 + r.3 / 2.0);
    let (x, y) = mid(tiles.get(from)?);
    let mut best: Option<(f32, usize)> = None;
    for (i, r) in tiles.iter().enumerate() {
        let (tx, ty) = mid(r);
        let (along, across) = if dx != 0 { ((tx - x) * dx as f32, (ty - y).abs()) } else { ((ty - y) * dy as f32, (tx - x).abs()) };
        if i == from || along < 4.0 {
            continue;
        }
        let d = along + across * 2.0;
        if best.is_none_or(|b| d < b.0) {
            best = Some((d, i));
        }
    }
    best.map(|b| b.1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_ui::overlaps;

    #[test]
    fn everything_fits_and_nothing_overlaps() {
        for (w, h) in [(1024.0, 570.0), (1536.0, 930.0), (640.0, 450.0), (1080.0, 1890.0)] {
            for counts in [vec![0], vec![1], vec![6, 1], vec![2, 0, 3], vec![1; 9], vec![12, 3, 4, 1]] {
                let p = plan(&counts, w, h);
                let all: Vec<R> = p.desks.iter().copied().chain([p.plus, p.search]).collect();
                for (i, a) in all.iter().enumerate() {
                    assert!(a.0 >= 0.0 && a.1 >= 0.0 && a.0 + a.2 <= w && a.1 + a.3 <= h, "{counts:?} {a:?}");
                    assert!(all[i + 1..].iter().all(|b| !overlaps(*a, *b)), "{counts:?}");
                }
                for (d, ts) in p.desks.iter().zip(&p.tiles) {
                    for (i, t) in ts.iter().enumerate() {
                        assert!(t.0 >= d.0 && t.1 >= d.1 + HEAD - 1.0 && t.0 + t.2 <= d.0 + d.2 && t.1 + t.3 <= d.1 + d.3, "{counts:?} {t:?} in {d:?}");
                        assert!(ts[i + 1..].iter().all(|b| !overlaps(*t, *b)));
                        assert!(t.2 >= 40.0, "{counts:?} at {w}x{h}: {t:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn arrows_go_to_the_neighbour() {
        let t = boxes(6, (0.0, 0.0, 600.0, 400.0), 1.5, 10.0, 400.0);
        assert_eq!(step(&t, 0, 1, 0), Some(1));
        assert_eq!(step(&t, 0, -1, 0), None);
        let below = step(&t, 0, 0, 1).unwrap();
        assert!(t[below].1 > t[0].1 && (t[below].0 - t[0].0).abs() < 1.0);
        assert_eq!(step(&t, below, 0, -1), Some(0));
    }
}
