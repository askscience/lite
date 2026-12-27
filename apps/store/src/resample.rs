//! Pictures made another size with a Catmull-Rom filter, which keeps the text of a
//! screenshot sharp where the mean of the pixels blurs it. Rows are read one at a time and
//! only the few rows being made are held, so that a 2560x1600 screenshot costs a netbook
//! no more memory than the picture it ends up with.

use std::collections::VecDeque;
use std::io::Read;

use lite_ui::tiny_skia::{IntSize, Pixmap};

/// A decoded picture: 8-bit rows of 1 (grey), 2 (grey, alpha), 3 or 4 channels.
pub struct Rows<'a> {
    pub read: &'a mut dyn Read,
    pub channels: usize,
    pub size: (u32, u32),
}

/// The pixels a new one is made of: the first, and the weight of each.
struct Taps {
    first: usize,
    weights: Vec<f32>,
}

fn catmull_rom(x: f32) -> f32 {
    let x = x.abs();
    if x < 1.0 {
        (1.5 * x - 2.5) * x * x + 1.0
    } else if x < 2.0 {
        ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0
    } else {
        0.0
    }
}

fn taps(from: u32, to: u32) -> Vec<Taps> {
    let step = from as f32 / to as f32;
    // Made smaller, the filter widens until it has every pixel in it.
    let wide = step.max(1.0);
    (0..to)
        .map(|i| {
            let center = (i as f32 + 0.5) * step;
            let first = (center - 2.0 * wide).floor().max(0.0) as usize;
            let end = ((center + 2.0 * wide).ceil() as usize).min(from as usize);
            let mut weights: Vec<f32> = (first..end).map(|x| catmull_rom((x as f32 + 0.5 - center) / wide)).collect();
            let sum: f32 = weights.iter().sum();
            weights.iter_mut().for_each(|w| *w /= sum);
            Taps { first, weights }
        })
        .collect()
}

/// `rows` stretched to `to`, premultiplied. `None` when they end too soon.
pub fn fit(rows: Rows, to: (u32, u32)) -> Option<Pixmap> {
    let (w, h, n) = (rows.size.0 as usize, rows.size.1 as usize, rows.channels);
    let (tw, size) = (to.0 as usize, IntSize::from_wh(to.0, to.1)?);
    let (across, down) = (taps(rows.size.0, to.0), taps(rows.size.1, to.1));
    let mut out = Vec::with_capacity(tw * to.1 as usize * 4);
    let mut raw = vec![0u8; w * n];
    let mut row = vec![[0f32; 4]; w];
    let mut line = vec![[0f32; 4]; tw];
    // The rows in the making, the first of them the next to be finished.
    let mut making: VecDeque<Vec<[f32; 4]>> = VecDeque::new();
    let (mut done, mut spare) = (0, Vec::new());
    for y in 0..h {
        rows.read.read_exact(&mut raw).ok()?;
        for (p, s) in row.iter_mut().zip(raw.chunks_exact(n)) {
            let (c, a) = match *s {
                [l] => ([l; 3], 255),
                [l, a] => ([l; 3], a),
                [r, g, b] => ([r, g, b], 255),
                [r, g, b, a] => ([r, g, b], a),
                _ => return None,
            };
            let k = a as f32 / 255.0;
            *p = [c[0] as f32 * k, c[1] as f32 * k, c[2] as f32 * k, a as f32];
        }
        for (d, t) in line.iter_mut().zip(&across) {
            let mut sum = [0f32; 4];
            for (p, k) in row[t.first..].iter().zip(&t.weights) {
                for (s, v) in sum.iter_mut().zip(p) {
                    *s += v * k;
                }
            }
            *d = sum;
        }
        while down.get(done + making.len()).is_some_and(|t| t.first <= y) {
            let mut new: Vec<[f32; 4]> = spare.pop().unwrap_or_default();
            new.clear();
            new.resize(tw, [0.0; 4]);
            making.push_back(new);
        }
        for (acc, t) in making.iter_mut().zip(&down[done..]) {
            let Some(&k) = t.weights.get(y - t.first) else { continue };
            for (a, p) in acc.iter_mut().zip(&line) {
                for (s, v) in a.iter_mut().zip(p) {
                    *s += v * k;
                }
            }
        }
        while down.get(done).is_some_and(|t| t.first + t.weights.len() == y + 1) {
            let made = making.pop_front()?;
            for p in &made {
                // The filter overshoots at edges: back into what a pixel can hold.
                let a = (p[3] + 0.5).clamp(0.0, 255.0) as u8;
                out.extend(p[..3].iter().map(|v| ((v + 0.5).clamp(0.0, 255.0) as u8).min(a)));
                out.push(a);
            }
            spare.push(made);
            done += 1;
        }
    }
    Pixmap::from_vec(out, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(px: &[u8], channels: usize, size: (u32, u32), to: (u32, u32)) -> Pixmap {
        fit(Rows { read: &mut &px[..], channels, size }, to).unwrap()
    }

    #[test]
    fn the_same_size_changes_nothing() {
        let px: Vec<u8> = (0..7 * 5 * 3).map(|i| (i * 37 % 256) as u8).collect();
        let pm = made(&px, 3, (7, 5), (7, 5));
        for (a, b) in pm.data().chunks_exact(4).zip(px.chunks_exact(3)) {
            assert_eq!(a, [b[0], b[1], b[2], 255]);
        }
    }

    #[test]
    fn a_plain_color_stays_it_at_every_size() {
        let px = [90u8, 160, 30].repeat(64 * 40);
        for to in [(1, 1), (9, 5), (63, 39), (100, 70)] {
            let pm = made(&px, 3, (64, 40), to);
            assert_eq!((pm.width(), pm.height()), to);
            assert!(pm.data().chunks_exact(4).all(|p| p == [90, 160, 30, 255]), "{to:?}");
        }
    }

    #[test]
    fn an_edge_stays_sharp_and_every_pixel_counts() {
        // Black, then white, four times smaller: one row across the edge.
        let px: Vec<u8> = (0..64).map(|x| if x < 32 { 0 } else { 255 }).collect::<Vec<u8>>().repeat(8);
        let pm = made(&px, 1, (64, 8), (16, 2));
        let row: Vec<u8> = (0..16).map(|x| pm.pixel(x, 0).unwrap().red()).collect();
        assert!(row[..7].iter().all(|&v| v < 12) && row[9..].iter().all(|&v| v > 243), "{row:?}");
        // Stripes a pixel wide become their mean, not black or white.
        let px: Vec<u8> = (0..60).map(|x| if x % 2 == 0 { 255 } else { 0 }).collect::<Vec<u8>>().repeat(4);
        let pm = made(&px, 1, (60, 4), (12, 1));
        assert!((2..10).all(|x| pm.pixel(x, 0).unwrap().red().abs_diff(128) < 10));
    }

    #[test]
    fn what_is_see_through_is_premultiplied() {
        let pm = made(&[200, 100, 50, 128].repeat(16), 4, (4, 4), (2, 2));
        let p = pm.pixel(0, 0).unwrap();
        assert_eq!((p.red(), p.green(), p.blue(), p.alpha()), (100, 50, 25, 128));
        assert!(fit(Rows { read: &mut &[0u8; 5][..], channels: 4, size: (4, 4) }, (2, 2)).is_none(), "cut short");
    }
}
