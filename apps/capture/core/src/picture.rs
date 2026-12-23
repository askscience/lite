//! Small RGBA pictures for the screen: the source before anything records
//! (straight from the compositor's BGRX pixels) and the engine's own NV12
//! frames while it does.

use crate::nv12::Nv12;
use crate::Rect;

/// The largest size inside `max` with the source's shape (never larger than the
/// source).
pub fn fit_size(src: (u32, u32), max: (u32, u32)) -> (u32, u32) {
    let s = (max.0 as f64 / src.0.max(1) as f64).min(max.1 as f64 / src.1.max(1) as f64).min(1.0);
    (((src.0 as f64 * s).round() as u32).max(1), ((src.1 as f64 * s).round() as u32).max(1))
}

/// Differences up to this much in a channel are not a change: a preview that
/// shows itself settles instead of chasing its own rounding.
const SAME: u8 = 2;

/// A shrunk copy of part of the screen, updated only where it changed.
pub struct Shrink {
    pub w: u32,
    pub h: u32,
    /// RGBA, opaque.
    pub px: Vec<u8>,
    /// Rows and columns of the source read in each block: 1 reads them all, 2
    /// every second one (a quarter of the pixels) where reading is slow.
    pub step: usize,
}

impl Shrink {
    pub fn new(w: u32, h: u32) -> Shrink {
        Shrink { w, h, px: vec![0; w as usize * h as usize * 4], step: 1 }
    }

    /// The pixels of this picture that `dirty` (in source pixels) touches.
    pub fn touched(&self, dirty: Rect, src: (u32, u32)) -> Rect {
        let d = dirty.intersect(&Rect::new(0, 0, src.0, src.1));
        if d.is_empty() {
            return Rect::default();
        }
        let lo = |v: i32, n: u32, of: u32| (v as i64 * n as i64 / of as i64) as i32;
        let hi = |v: i32, n: u32, of: u32| (v as i64 * n as i64).div_euclid(of as i64) as i32 + 1;
        let (x0, y0) = ((lo(d.x, self.w, src.0) - 1).max(0), (lo(d.y, self.h, src.1) - 1).max(0));
        let (x1, y1) = (hi(d.right(), self.w, src.0).min(self.w as i32), hi(d.bottom(), self.h, src.1).min(self.h as i32));
        Rect::new(x0, y0, (x1 - x0).max(0) as u32, (y1 - y0).max(0) as u32)
    }

    /// Averages `area` (of this picture) from packed BGRX `src` of `size`, whose
    /// rows are `stride` bytes; whether anything visible changed.
    pub fn update(&mut self, src: &[u8], stride: usize, size: (u32, u32), area: Rect) -> bool {
        let (sw, sh) = (size.0 as usize, size.1 as usize);
        let (dw, dh) = (self.w as usize, self.h as usize);
        let step = self.step.max(1);
        let mut changed = false;
        for dy in area.y.max(0) as usize..(area.bottom().max(0) as usize).min(dh) {
            let y0 = dy * sh / dh;
            let y1 = ((dy + 1) * sh / dh).max(y0 + 1).min(sh);
            for dx in area.x.max(0) as usize..(area.right().max(0) as usize).min(dw) {
                let x0 = dx * sw / dw;
                let x1 = ((dx + 1) * sw / dw).max(x0 + 1).min(sw);
                let (mut b, mut g, mut r, mut n) = (0u32, 0u32, 0u32, 0u32);
                for y in (y0..y1).step_by(step) {
                    for p in src[y * stride + x0 * 4..y * stride + x1 * 4].as_chunks::<4>().0.iter().step_by(step) {
                        b += p[0] as u32;
                        g += p[1] as u32;
                        r += p[2] as u32;
                        n += 1;
                    }
                }
                let n = n.max(1);
                let new = [(r / n) as u8, (g / n) as u8, (b / n) as u8, 255];
                let o = &mut self.px[(dy * dw + dx) * 4..][..4];
                if o.iter().zip(&new).any(|(a, b)| a.abs_diff(*b) > SAME) {
                    o.copy_from_slice(&new);
                    changed = true;
                }
            }
        }
        changed
    }
}

/// Limited-range BT.709 NV12 as opaque RGBA.
pub fn to_rgba(f: &Nv12, out: &mut Vec<u8>) {
    let (w, h) = (f.w, f.h);
    let (yp, uvp) = f.planes();
    out.clear();
    out.resize(w * h * 4, 255);
    let clamp = |v: i32| (v >> 16).clamp(0, 255) as u8;
    for y in 0..h {
        let (yr, cr) = (&yp[y * w..][..w], &uvp[y / 2 * w..][..w]);
        for ((ys, c), o) in yr.as_chunks::<2>().0.iter().zip(cr.as_chunks::<2>().0).zip(out[y * w * 4..][..w * 4].as_chunks_mut::<8>().0) {
            let (u, v) = (c[0] as i32 - 128, c[1] as i32 - 128);
            // 1.7927, 0.2132, 0.5329, 2.1124 and 1.1644 in 16.16.
            let (r, g, b) = (117_489 * v, -13_975 * u - 34_925 * v, 138_438 * u);
            for (k, &l) in ys.iter().enumerate() {
                let l = 76_309 * (l as i32 - 16) + 32_768;
                (o[k * 4], o[k * 4 + 1], o[k * 4 + 2]) = (clamp(l + r), clamp(l + g), clamp(l + b));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nv12::{bgrx_into, Convert};

    #[test]
    fn fits_inside_the_box_keeping_the_shape() {
        assert_eq!(fit_size((1920, 1080), (640, 640)), (640, 360));
        assert_eq!(fit_size((1080, 1920), (640, 640)), (360, 640));
        assert_eq!(fit_size((300, 200), (640, 640)), (300, 200));
    }

    #[test]
    fn shrinking_averages_and_swaps_to_rgb() {
        let src = [255, 0, 0, 0, 0, 0, 255, 0];
        let mut s = Shrink::new(1, 1);
        assert!(s.update(&src, 8, (2, 1), Rect::new(0, 0, 1, 1)));
        assert_eq!(s.px, vec![127, 0, 127, 255]);
        assert!(!s.update(&src, 8, (2, 1), Rect::new(0, 0, 1, 1)), "the same picture is no change");
        let near = [254, 0, 1, 0, 1, 0, 254, 0];
        assert!(!s.update(&near, 8, (2, 1), Rect::new(0, 0, 1, 1)), "nor is rounding");
    }

    #[test]
    fn only_the_touched_part_is_done_again() {
        let mut s = Shrink::new(10, 10);
        let t = s.touched(Rect::new(50, 50, 10, 10), (100, 100));
        assert!(t.x >= 4 && t.right() <= 8 && t.contains(5, 5), "{t:?}");
        let src = vec![200u8; 100 * 100 * 4];
        assert!(s.update(&src, 400, (100, 100), t));
        assert_eq!((s.px[0], s.px[(5 * 10 + 5) * 4]), (0, 200));
        assert!(s.touched(Rect::new(200, 0, 5, 5), (100, 100)).is_empty());
        // The whole source touches the whole picture.
        assert_eq!(s.touched(Rect::new(0, 0, 100, 100), (100, 100)), Rect::new(0, 0, 10, 10));
    }

    #[test]
    fn colours_survive_the_round_trip() {
        for bgr in [[0u8, 0, 0], [255, 255, 255], [0, 0, 255], [0, 255, 0], [255, 0, 0], [90, 140, 60]] {
            let src: Vec<u8> = (0..4).flat_map(|_| [bgr[0], bgr[1], bgr[2], 0]).collect();
            let mut f = Nv12::new(2, 2);
            bgrx_into(&mut f, &src, 8, Convert { dx: 0, dy: 0, w: 2, h: 2, half: false, threads: 1, simd: false });
            let mut out = Vec::new();
            to_rgba(&f, &mut out);
            for (got, want) in out[..3].iter().zip([bgr[2], bgr[1], bgr[0]]) {
                assert!(got.abs_diff(want) <= 5, "{bgr:?} gave {out:?}");
            }
        }
    }
}
