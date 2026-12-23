//! Where things go: pure geometry.

use lite_ui::R;

/// Air at the sides of the stage.
const PAD: f32 = 28.0;
/// Air between two windows, side by side.
const GAP: f32 = 28.0;

/// What a screen of the overview is divided into.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stage {
    pub search: R,
    /// The room of the windows.
    pub area: R,
    /// The workspaces, small, in one row; their names go under them.
    pub minis: Vec<R>,
    /// The one to come, after them.
    pub plus: Option<R>,
    /// The side of an app's icon at the foot of its window.
    pub icon: f32,
}

/// The height of a workspace's name under its miniature.
pub const NAME_H: f32 = 24.0;

impl Stage {
    /// What a window's icon and title take under it.
    pub fn label(&self) -> f32 {
        self.icon / 2.0 + 24.0
    }
}

/// The smallest step in logical pixels that is whole in device pixels too: things
/// placed on its multiples are drawn pixel for pixel.
pub fn snap_of(scale: f32) -> f32 {
    (1..=8).map(|q| q as f32).find(|q| (q * scale - (q * scale).round()).abs() < 1e-3).unwrap_or(1.0)
}

fn snapped(v: f32, q: f32) -> f32 {
    (v / q).round() * q
}

fn snap(r: R, q: f32) -> R {
    (snapped(r.0, q), snapped(r.1, q), snapped(r.2, q).max(q), snapped(r.3, q).max(q))
}

/// A `w`×`h` surface that shows `desks` workspaces of a screen of shape `aspect`
/// (width / height), and one more with `plus`.
pub fn stage(w: f32, h: f32, desks: usize, plus: bool, aspect: f32, q: f32) -> Stage {
    let small = h < 700.0;
    let pad = PAD.min(w * 0.03);
    let search_h = if small { 36.0 } else { 40.0 };
    let top = if small { 10.0 } else { 20.0 };
    let sw = 420.0f32.min(w - 2.0 * pad);
    let search = snap(((w - sw) / 2.0, top, sw, search_h), q);
    // One workspace is nothing to look at: its row stays small.
    let n = (desks + plus as usize).max(1) as f32;
    let share = if desks > 1 { 0.125 } else { 0.08 };
    let gap = if small { 12.0 } else { 18.0 };
    let mh = (h * share).clamp(40.0, 170.0);
    let mw = (mh * aspect).min((w - 2.0 * pad - (n - 1.0) * gap) / n).max(8.0);
    let mh = mw / aspect;
    let foot = if small { 6.0 } else { 14.0 };
    let y = h - foot - NAME_H - mh;
    let x0 = (w - n * mw - (n - 1.0) * gap) / 2.0;
    let mut all: Vec<R> = (0..n as usize).map(|i| snap((x0 + i as f32 * (mw + gap), y, mw, mh), q)).collect();
    let plus = if plus { all.pop() } else { None };
    all.truncate(desks);
    let area_top = search.1 + search.3 + if small { 12.0 } else { 26.0 };
    let bottom = y - if small { 8.0 } else { 20.0 };
    Stage { search, area: (pad, area_top, w - 2.0 * pad, (bottom - area_top).max(40.0)), minis: all, plus, icon: if small { 30.0 } else { 44.0 } }
}

/// Places windows (`wins`: where they are, on a screen `screen_h` high) in `area`:
/// each in its own shape, all as large as they fit, in rows that keep who is above
/// and who is to the left. `label` is kept free under each.
pub fn arrange(wins: &[R], area: R, screen_h: f32, label: f32, q: f32) -> Vec<R> {
    let n = wins.len();
    if n == 0 {
        return Vec::new();
    }
    let gap = GAP.min(area.2 * 0.03);
    // A small window is shown a little larger than its share, or it gets lost.
    let size: Vec<(f32, f32)> = wins
        .iter()
        .map(|w| {
            let more = 1.0 + 0.5 * (1.0 - (w.3 / screen_h.max(1.0)).clamp(0.0, 1.0));
            (w.2.max(8.0) * more, w.3.max(8.0) * more)
        })
        .collect();
    let mid = |i: usize| (wins[i].0 + wins[i].2 / 2.0, wins[i].1 + wins[i].3 / 2.0);
    let mut by_height: Vec<usize> = (0..n).collect();
    by_height.sort_by(|&a, &b| mid(a).1.total_cmp(&mid(b).1).then(mid(a).0.total_cmp(&mid(b).0)));
    // Windows about as high as each other are told apart by their place across.
    let level = screen_h * 0.12;
    let mut from = 0;
    while from < n {
        let mut to = from + 1;
        while to < n && mid(by_height[to]).1 - mid(by_height[from]).1 < level {
            to += 1;
        }
        by_height[from..to].sort_by(|&a, &b| mid(a).0.total_cmp(&mid(b).0));
        from = to;
    }
    let mut best: (f32, Vec<Vec<usize>>) = (0.0, Vec::new());
    for rows in 1..=n {
        let split = rows_of(&by_height, &size, rows);
        let widest = split.iter().map(|r| (r.iter().map(|&i| size[i].0).sum::<f32>(), r.len())).map(|(w, k)| (area.2 - gap * (k - 1) as f32) / w).fold(f32::MAX, f32::min);
        let tall: f32 = split.iter().map(|r| r.iter().map(|&i| size[i].1).fold(0.0, f32::max)).sum();
        let room = area.3 - split.len() as f32 * label - (split.len() - 1) as f32 * gap * 0.4;
        let k = widest.min(room / tall);
        if k > best.0 * 1.02 {
            best = (k, split);
        }
    }
    let (k, rows) = best;
    let mut out = vec![R::default(); n];
    if rows.is_empty() {
        // Not even room for the labels: one on top of the other, small.
        return vec![snap((area.0, area.1, area.2.min(40.0), area.3.min(30.0)), q); n];
    }
    // Never larger than it is.
    let fit = |i: usize| {
        let own = k.min(wins[i].2.max(8.0) / size[i].0);
        (size[i].0 * own, size[i].1 * own)
    };
    let heights: Vec<f32> = rows.iter().map(|r| r.iter().map(|&i| fit(i).1).fold(0.0, f32::max)).collect();
    let row_gap = gap * 0.4;
    let total: f32 = heights.iter().sum::<f32>() + rows.len() as f32 * label + (rows.len() - 1) as f32 * row_gap;
    let mut y = area.1 + (area.3 - total) / 2.0;
    for (r, rh) in rows.iter().zip(&heights) {
        let mut in_row = r.clone();
        in_row.sort_by(|&a, &b| mid(a).0.total_cmp(&mid(b).0));
        let width: f32 = in_row.iter().map(|&i| fit(i).0).sum::<f32>() + gap * (in_row.len() - 1) as f32;
        let mut x = area.0 + (area.2 - width) / 2.0;
        for i in in_row {
            let (w, h) = fit(i);
            out[i] = snap((x, y + (rh - h) / 2.0, w, h), q);
            x += w + gap;
        }
        y += rh + label + row_gap;
    }
    out
}

/// `order` cut into `rows` rows about as wide as each other.
fn rows_of(order: &[usize], size: &[(f32, f32)], rows: usize) -> Vec<Vec<usize>> {
    let total: f32 = order.iter().map(|&i| size[i].0).sum();
    let ideal = total / rows as f32;
    let mut out: Vec<Vec<usize>> = Vec::with_capacity(rows);
    let (mut row, mut width) = (Vec::new(), 0.0);
    for (k, &i) in order.iter().enumerate() {
        let left = order.len() - k;
        let open = rows - out.len();
        let w = size[i].0;
        // The next row starts where that brings this one nearer its share, or where
        // the rows left need every window left.
        let full = !row.is_empty() && open > 1 && ((width + w / 2.0) > ideal || left < open);
        if full {
            out.push(std::mem::take(&mut row));
            width = 0.0;
        }
        row.push(i);
        width += w;
    }
    out.push(row);
    out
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

/// Between which two miniatures (`x`, `y`) is: the place of the second.
pub fn between(minis: &[R], x: f32, y: f32) -> Option<usize> {
    (1..minis.len()).find(|&i| {
        let (a, b) = (minis[i - 1], minis[i]);
        x > a.0 + a.2 && x < b.0 && y > a.1 - 6.0 && y < a.1 + a.3 + 6.0
    })
}

pub fn lerp(a: R, b: R, t: f32) -> R {
    let f = |a: f32, b: f32| a + (b - a) * t;
    (f(a.0, b.0), f(a.1, b.1), f(a.2, b.2), f(a.3, b.3))
}

/// `r` scaled by `k` around its middle.
pub fn grown(r: R, k: f32) -> R {
    let (w, h) = (r.2 * k, r.3 * k);
    (r.0 + (r.2 - w) / 2.0, r.1 + (r.3 - h) / 2.0, w, h)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_ui::overlaps;

    /// Windows spread over a screen, some over others.
    fn windows(n: usize, w: f32, h: f32) -> Vec<R> {
        (0..n).map(|i| ((i * 137 % 500) as f32 / 500.0 * w * 0.5, (i * 211 % 300) as f32 / 300.0 * h * 0.4, w * (0.25 + (i % 3) as f32 * 0.2), h * (0.3 + (i % 4) as f32 * 0.15))).collect()
    }

    #[test]
    fn everything_fits_and_nothing_overlaps() {
        for (w, h, q) in [(1024.0, 570.0, 1.0), (1536.0, 930.0, 1.0), (2048.0, 1250.0, 2.0), (640.0, 450.0, 1.0), (1080.0, 1890.0, 4.0)] {
            for desks in [1, 2, 5, 9] {
                let s = stage(w, h, desks, desks < 9, w / (h + 30.0), q);
                assert_eq!(s.minis.len(), desks);
                let all: Vec<R> = s.minis.iter().copied().chain(s.plus).chain([s.search, s.area]).collect();
                for (i, a) in all.iter().enumerate() {
                    assert!(a.0 >= 0.0 && a.1 >= 0.0 && a.0 + a.2 <= w && a.1 + a.3 <= h, "{w}x{h} {desks}: {a:?}");
                    assert!(all[i + 1..].iter().all(|b| !overlaps(*a, *b)), "{w}x{h} {desks}: {a:?}");
                }
                assert!(s.minis.iter().all(|m| m.1 + m.3 + NAME_H <= h));
                for n in [1, 2, 3, 4, 7, 10, 20] {
                    let real = windows(n, w, h);
                    let t = arrange(&real, s.area, h, s.label(), q);
                    for (i, a) in t.iter().enumerate() {
                        let under = (a.0, a.1, a.2, a.3 + s.label() - 2.0 * q);
                        assert!(a.0 >= s.area.0 - q && a.1 >= s.area.1 - q && a.0 + a.2 <= s.area.0 + s.area.2 + q && under.1 + under.3 <= s.area.1 + s.area.3 + 2.0 * q, "{n} at {w}x{h}: {a:?} in {:?}", s.area);
                        assert!(t[i + 1..].iter().all(|b| !overlaps(under, *b)), "{n} at {w}x{h}");
                        assert!(a.2 >= if n > 10 { 12.0 } else { 40.0 }, "{n} at {w}x{h}: {a:?}");
                        let (shape, own) = (a.2 / a.3, real[i].2 / real[i].3);
                        assert!((shape / own - 1.0).abs() < 0.06 * q, "{n}: {shape} for {own}");
                    }
                }
            }
        }
    }

    #[test]
    fn windows_keep_their_places() {
        // Four in the corners stay in the corners.
        let real = [(800.0, 500.0, 700.0, 400.0), (0.0, 0.0, 700.0, 400.0), (800.0, 0.0, 700.0, 400.0), (0.0, 500.0, 700.0, 400.0)];
        let t = arrange(&real, (0.0, 0.0, 1500.0, 900.0), 930.0, 40.0, 1.0);
        assert!(t[1].0 < t[2].0 && t[3].0 < t[0].0 && t[1].1 < t[3].1 && t[2].1 < t[0].1, "{t:?}");
        // Alone it takes the room there is, and no more than its size.
        let one = arrange(&[(0.0, 0.0, 1500.0, 900.0)], (0.0, 0.0, 1400.0, 700.0), 930.0, 40.0, 1.0)[0];
        assert!(one.3 > 640.0, "{one:?}");
        let small = arrange(&[(0.0, 0.0, 300.0, 200.0)], (0.0, 0.0, 1400.0, 700.0), 930.0, 40.0, 1.0)[0];
        assert!(small.2 <= 300.0, "{small:?}");
    }

    #[test]
    fn whole_pixels_at_every_scale() {
        assert_eq!([1.0, 2.0, 1.5, 1.25, 1.75].map(snap_of), [1.0, 1.0, 2.0, 4.0, 4.0]);
        for r in arrange(&windows(7, 2048.0, 1250.0), (28.0, 90.0, 1990.0, 900.0), 1250.0, 40.0, 2.0) {
            assert!([r.0, r.1, r.2, r.3].iter().all(|v| (v * 1.5).fract() == 0.0), "{r:?}");
        }
    }

    #[test]
    fn arrows_go_to_the_neighbour() {
        let t: Vec<R> = (0..6).map(|i| ((i % 3) as f32 * 200.0, (i / 3) as f32 * 200.0, 180.0, 120.0)).collect();
        assert_eq!(step(&t, 0, 1, 0), Some(1));
        assert_eq!(step(&t, 0, -1, 0), None);
        assert_eq!(step(&t, 0, 0, 1), Some(3));
        assert_eq!(step(&t, 3, 0, -1), Some(0));
    }

    #[test]
    fn a_gap_is_between_two() {
        let m = [(0.0, 10.0, 100.0, 60.0), (120.0, 10.0, 100.0, 60.0), (240.0, 10.0, 100.0, 60.0)];
        assert_eq!(between(&m, 110.0, 30.0), Some(1));
        assert_eq!(between(&m, 230.0, 30.0), Some(2));
        assert_eq!(between(&m, 50.0, 30.0), None);
        assert_eq!(between(&m, 110.0, 200.0), None);
    }
}
