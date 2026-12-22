//! The clickable areas of a window as its own hit test sees them, for the
//! click tests (`scripts/click-test.py`): `hit_at` is sampled on a grid and
//! each distinct target becomes the box around the points that hit it. Apps
//! answer `debug hits` with [`print`]; never used while painting.

use crate::R;
use std::fmt::Debug;

/// Each target (its `Debug` text) and the box around the points that hit it,
/// sampled every `step` px over a `w` x `h` area.
pub fn scan<H: Debug>(w: f32, h: f32, step: f32, hit_at: impl Fn(f32, f32) -> Option<H>) -> Vec<(String, R)> {
    let mut out: Vec<(String, (f32, f32, f32, f32))> = Vec::new();
    let step = step.max(1.0);
    let mut y = step / 2.0;
    while y < h {
        let mut x = step / 2.0;
        while x < w {
            if let Some(hit) = hit_at(x, y) {
                let k = format!("{hit:?}");
                match out.iter_mut().find(|(n, _)| *n == k) {
                    Some((_, b)) => *b = (b.0.min(x), b.1.min(y), b.2.max(x), b.3.max(y)),
                    None => out.push((k, (x, y, x, y))),
                }
            }
            x += step;
        }
        y += step;
    }
    out.into_iter().map(|(k, b)| (k, (b.0, b.1, b.2 - b.0, b.3 - b.1))).collect()
}

/// Prints [`scan`] to stderr as `<app> hit <target> <x> <y> <w> <h>` lines.
pub fn print<H: Debug>(app: &str, w: f32, h: f32, hit_at: impl Fn(f32, f32) -> Option<H>) {
    for (k, r) in scan(w, h, 4.0, hit_at) {
        eprintln!("{app} hit {k} {:.0} {:.0} {:.0} {:.0}", r.0, r.1, r.2, r.3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boxes_each_target() {
        let hits = scan(100.0, 50.0, 2.0, |x, y| (x < 40.0 && y < 20.0).then_some(1).or((x > 60.0).then_some(2)));
        assert_eq!(hits.len(), 2);
        let one = hits.iter().find(|(k, _)| k == "1").unwrap().1;
        assert!(one.0 <= 1.0 && one.0 + one.2 >= 38.0 && one.1 + one.3 >= 18.0 && one.1 + one.3 < 20.0, "{one:?}");
        let two = hits.iter().find(|(k, _)| k == "2").unwrap().1;
        assert!(two.0 > 60.0 && two.0 < 62.0, "{two:?}");
    }
}
