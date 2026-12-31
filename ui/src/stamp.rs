//! Round dots straight on the pixels, for drawings made of thousands of them in a frame.
//! A dot of a size, at a part of a pixel, is worked out once and then only laid down.

use crate::tiny_skia;
use std::cell::RefCell;

/// Parts of a pixel for the radius and for the place.
const SIZES: f32 = 16.0;
const PLACES: f32 = 4.0;
/// Larger dots are few: they are worked out each time.
const MOST: f32 = 9.0;

/// How much of each pixel is covered, 0 to 255, `side` by `side`, the middle in the pixel at
/// `side / 2`.
struct Stamp {
    side: i32,
    cover: Box<[u8]>,
}

thread_local! {
    static STAMPS: RefCell<Vec<Option<Stamp>>> = const { RefCell::new(Vec::new()) };
}

fn covered(r: f32, dx: f32, dy: f32) -> f32 {
    (r + 0.5 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
}

fn stamp(r: f32, fx: f32, fy: f32) -> Stamp {
    let half = (r + 0.5).ceil() as i32;
    let side = half * 2 + 1;
    let at = |i: i32, f: f32| (i - half) as f32 + 0.5 - f;
    Stamp { side, cover: (0..side * side).map(|i| (covered(r, at(i % side, fx), at(i / side, fy)) * 255.0 + 0.5) as u8).collect() }
}

/// Pixels of four bytes, `w` by `h`: the alpha stays what it is.
pub struct Dots<'a> {
    pub data: &'a mut [u8],
    pub w: i32,
    pub h: i32,
    rgb: [u32; 3],
}

impl<'a> Dots<'a> {
    pub fn new(data: &'a mut [u8], w: i32, h: i32, color: tiny_skia::Color) -> Dots<'a> {
        let c = color.to_color_u8();
        Dots { data, w, h, rgb: [c.red().into(), c.green().into(), c.blue().into()] }
    }

    /// The next dots have this color.
    pub fn ink(&mut self, color: tiny_skia::Color) {
        let c = color.to_color_u8();
        self.rgb = [c.red().into(), c.green().into(), c.blue().into()];
    }

    /// `a` out of 256 of the color on one pixel.
    #[inline]
    fn mix(px: &mut [u8], rgb: [u32; 3], a: u32) {
        let back = 256 - a;
        for (d, c) in px[..3].iter_mut().zip(rgb) {
            *d = ((u32::from(*d) * back + c * a) >> 8) as u8;
        }
    }

    /// A dot around a place, in pixels.
    pub fn dot(&mut self, cx: f32, cy: f32, r: f32, alpha: f32) {
        if r > MOST {
            return self.dot_in(cx, cy, r, alpha, |_, _| 1.0);
        }
        let (px, py) = ((cx * PLACES).round() as i32, (cy * PLACES).round() as i32);
        let n = PLACES as i32;
        let (ix, iy) = (px.div_euclid(n), py.div_euclid(n));
        let (fx, fy) = (px.rem_euclid(n), py.rem_euclid(n));
        let size = (r * SIZES).round().max(0.0) as i32;
        let al = (alpha.clamp(0.0, 1.0) * 257.0) as u32;
        let key = ((size * n + fy) * n + fx) as usize;
        STAMPS.with_borrow_mut(|all| {
            if all.len() <= key {
                all.resize_with(key + 1, || None);
            }
            let s = all[key].get_or_insert_with(|| stamp(size as f32 / SIZES, fx as f32 / PLACES, fy as f32 / PLACES));
            let (x0, y0) = (ix - s.side / 2, iy - s.side / 2);
            let (from, to) = ((-x0).max(0), (self.w - x0).min(s.side));
            if from >= to {
                return;
            }
            for j in (-y0).max(0)..(self.h - y0).min(s.side) {
                let cover = &s.cover[(j * s.side + from) as usize..(j * s.side + to) as usize];
                let p = ((y0 + j) * self.w + x0 + from) as usize * 4;
                for (px, c) in self.data[p..p + cover.len() * 4].chunks_exact_mut(4).zip(cover) {
                    if *c > 0 {
                        Self::mix(px, self.rgb, (u32::from(*c) * al + 128) >> 8);
                    }
                }
            }
        });
    }

    /// The same, `seen` saying how much of each pixel there is.
    pub fn dot_in(&mut self, cx: f32, cy: f32, r: f32, alpha: f32, seen: impl Fn(f32, f32) -> f32) {
        let (x0, x1) = (((cx - r - 1.0) as i32).max(0), ((cx + r + 2.0) as i32).min(self.w));
        let (y0, y1) = (((cy - r - 1.0) as i32).max(0), ((cy + r + 2.0) as i32).min(self.h));
        for j in y0..y1 {
            for i in x0..x1 {
                let (x, y) = (i as f32 + 0.5, j as f32 + 0.5);
                let a = covered(r, x - cx, y - cy) * alpha;
                if a > 0.0 {
                    let p = (j * self.w + i) as usize * 4;
                    Self::mix(&mut self.data[p..p + 4], self.rgb, (a * seen(x, y) * 256.0) as u32);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stamp_is_the_dot() {
        for (x, y, r, a) in [(20.0, 20.0, 3.3, 1.0), (10.3, 14.6, 0.6, 0.7), (1.2, 38.9, 5.0, 0.5), (-1.0, 45.0, 2.0, 1.0)] {
            let (mut one, mut two) = (vec![10u8; 40 * 40 * 4], vec![10u8; 40 * 40 * 4]);
            let c = tiny_skia::Color::from_rgba8(250, 120, 30, 255);
            Dots::new(&mut one, 40, 40, c).dot(x, y, r, a);
            Dots::new(&mut two, 40, 40, c).dot_in(x, y, r, a, |_, _| 1.0);
            let far = one.iter().zip(&two).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(far <= 45, "{x} {y} {r}: {far}");
            let sum = |v: &[u8]| v.iter().map(|b| i64::from(*b) - 10).sum::<i64>();
            assert!((sum(&one) - sum(&two)).abs() * 12 <= sum(&two).max(12), "{} {}", sum(&one), sum(&two));
            assert!(one.chunks(4).all(|p| p[3] == 10));
        }
    }
}
