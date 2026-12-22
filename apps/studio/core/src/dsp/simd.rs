//! Four `f32` at a time, and quick versions of the functions the engine calls
//! for every sample (the C library's are exact and, on a small processor,
//! most of the time a sample takes).
//!
//! [`F4`] is SSE2 on x86-64 (which every such processor has) and plain arrays
//! elsewhere, with the same results: only operations that round the same way
//! everywhere, no fused multiply-add. A loop that works four by four with a
//! rest done one by one gives the same samples wherever it is cut.

#[cfg(target_arch = "x86_64")]
use std::arch::x86_64::*;

#[cfg(target_arch = "x86_64")]
#[derive(Clone, Copy)]
pub struct F4(__m128);

#[cfg(not(target_arch = "x86_64"))]
#[derive(Clone, Copy)]
pub struct F4([f32; 4]);

#[cfg(target_arch = "x86_64")]
#[allow(clippy::should_implement_trait)]
impl F4 {
    #[inline(always)]
    pub fn splat(x: f32) -> F4 {
        // SAFETY: SSE2 is part of x86-64, here and in the whole block.
        unsafe { F4(_mm_set1_ps(x)) }
    }
    #[inline(always)]
    pub fn new(x: [f32; 4]) -> F4 {
        unsafe { F4(_mm_loadu_ps(x.as_ptr())) }
    }
    /// The first four of `s`.
    #[inline(always)]
    pub fn load(s: &[f32]) -> F4 {
        assert!(s.len() >= 4);
        unsafe { F4(_mm_loadu_ps(s.as_ptr())) }
    }
    #[inline(always)]
    pub fn store(self, s: &mut [f32]) {
        assert!(s.len() >= 4);
        unsafe { _mm_storeu_ps(s.as_mut_ptr(), self.0) }
    }
    #[inline(always)]
    pub fn min(self, o: F4) -> F4 {
        unsafe { F4(_mm_min_ps(self.0, o.0)) }
    }
    #[inline(always)]
    pub fn max(self, o: F4) -> F4 {
        unsafe { F4(_mm_max_ps(self.0, o.0)) }
    }
    #[inline(always)]
    pub fn abs(self) -> F4 {
        unsafe { F4(_mm_andnot_ps(_mm_set1_ps(-0.0), self.0)) }
    }
    /// Lanes 0, 0, 2, 2 and 1, 1, 3, 3.
    #[inline(always)]
    pub fn pairs(self) -> (F4, F4) {
        unsafe { (F4(_mm_shuffle_ps::<0b10_10_00_00>(self.0, self.0)), F4(_mm_shuffle_ps::<0b11_11_01_01>(self.0, self.0))) }
    }
    /// Lanes 0, 1, 0, 1 and 2, 3, 2, 3.
    #[inline(always)]
    pub fn halves(self) -> (F4, F4) {
        unsafe { (F4(_mm_movelh_ps(self.0, self.0)), F4(_mm_movehl_ps(self.0, self.0))) }
    }
    #[inline(always)]
    pub fn transpose(r: &mut [F4; 4]) {
        unsafe {
            let [a, b, c, d] = *r;
            let (t0, t1) = (_mm_unpacklo_ps(a.0, b.0), _mm_unpackhi_ps(a.0, b.0));
            let (t2, t3) = (_mm_unpacklo_ps(c.0, d.0), _mm_unpackhi_ps(c.0, d.0));
            *r = [F4(_mm_movelh_ps(t0, t2)), F4(_mm_movehl_ps(t2, t0)), F4(_mm_movelh_ps(t1, t3)), F4(_mm_movehl_ps(t3, t1))];
        }
    }
    /// Four pairs of neighbours, `s[i[k]]` and `s[i[k] + 1]`.
    #[inline(always)]
    pub fn neighbours(s: &[f32], i: [usize; 4]) -> (F4, F4) {
        for k in i {
            assert!(k + 1 < s.len());
        }
        unsafe {
            let p = s.as_ptr();
            let two = |k: usize| _mm_castsi128_ps(_mm_loadl_epi64(p.add(k).cast()));
            let (a, b) = (_mm_unpacklo_ps(two(i[0]), two(i[1])), _mm_unpacklo_ps(two(i[2]), two(i[3])));
            (F4(_mm_movelh_ps(a, b)), F4(_mm_movehl_ps(b, a)))
        }
    }
}

#[cfg(target_arch = "x86_64")]
macro_rules! op {
    ($t:ident, $f:ident, $i:ident, $o:tt) => {
        impl std::ops::$t for F4 {
            type Output = F4;
            #[inline(always)]
            fn $f(self, o: F4) -> F4 {
                // SAFETY: SSE2 is part of x86-64.
                unsafe { F4($i(self.0, o.0)) }
            }
        }
    };
}
#[cfg(target_arch = "x86_64")]
op!(Add, add, _mm_add_ps, +);
#[cfg(target_arch = "x86_64")]
op!(Sub, sub, _mm_sub_ps, -);
#[cfg(target_arch = "x86_64")]
op!(Mul, mul, _mm_mul_ps, *);
#[cfg(target_arch = "x86_64")]
op!(Div, div, _mm_div_ps, /);

#[cfg(not(target_arch = "x86_64"))]
#[allow(clippy::should_implement_trait)]
impl F4 {
    pub fn splat(x: f32) -> F4 {
        F4([x; 4])
    }
    pub fn new(x: [f32; 4]) -> F4 {
        F4(x)
    }
    pub fn load(s: &[f32]) -> F4 {
        F4([s[0], s[1], s[2], s[3]])
    }
    pub fn store(self, s: &mut [f32]) {
        s[..4].copy_from_slice(&self.0);
    }
    fn zip(self, o: F4, f: impl Fn(f32, f32) -> f32) -> F4 {
        F4(std::array::from_fn(|i| f(self.0[i], o.0[i])))
    }
    pub fn min(self, o: F4) -> F4 {
        self.zip(o, |a, b| if a < b { a } else { b })
    }
    pub fn max(self, o: F4) -> F4 {
        self.zip(o, |a, b| if a > b { a } else { b })
    }
    pub fn abs(self) -> F4 {
        F4(self.0.map(f32::abs))
    }
    pub fn pairs(self) -> (F4, F4) {
        let [a, b, c, d] = self.0;
        (F4([a, a, c, c]), F4([b, b, d, d]))
    }
    pub fn halves(self) -> (F4, F4) {
        let [a, b, c, d] = self.0;
        (F4([a, b, a, b]), F4([c, d, c, d]))
    }
    pub fn transpose(r: &mut [F4; 4]) {
        let m = r.map(|x| x.0);
        *r = std::array::from_fn(|i| F4(std::array::from_fn(|j| m[j][i])));
    }
    pub fn neighbours(s: &[f32], i: [usize; 4]) -> (F4, F4) {
        (F4(i.map(|k| s[k])), F4(i.map(|k| s[k + 1])))
    }
}
#[cfg(not(target_arch = "x86_64"))]
macro_rules! op {
    ($t:ident, $f:ident, $o:tt) => {
        impl std::ops::$t for F4 {
            type Output = F4;
            fn $f(self, o: F4) -> F4 {
                self.zip(o, |a, b| a $o b)
            }
        }
    };
}
#[cfg(not(target_arch = "x86_64"))]
op!(Add, add, +);
#[cfg(not(target_arch = "x86_64"))]
op!(Sub, sub, -);
#[cfg(not(target_arch = "x86_64"))]
op!(Mul, mul, *);
#[cfg(not(target_arch = "x86_64"))]
op!(Div, div, /);

impl F4 {
    pub const ZERO: [f32; 4] = [0.0; 4];

    #[inline(always)]
    pub fn array(self) -> [f32; 4] {
        let mut a = [0.0; 4];
        self.store(&mut a);
        a
    }
}

impl F4 {
    /// Four whole numbers.
    #[inline(always)]
    pub fn from_ints(x: [i32; 4]) -> F4 {
        #[cfg(target_arch = "x86_64")]
        // SAFETY: SSE2 is part of x86-64; the load is of four `i32`.
        unsafe {
            F4(_mm_cvtepi32_ps(_mm_loadu_si128(x.as_ptr().cast())))
        }
        #[cfg(not(target_arch = "x86_64"))]
        F4(x.map(|x| x as f32))
    }
}

/// `sin(2πp)` for four phases of 32 bits a turn (see [`sin_phase`]).
#[inline(always)]
pub fn sin4(p: [u32; 4]) -> F4 {
    let r = p.map(|p| {
        let p = p as i32;
        if p.unsigned_abs() > 1 << 30 {
            i32::MIN.wrapping_sub(p)
        } else {
            p
        }
    });
    let t = F4::from_ints(r) * F4::splat(std::f32::consts::TAU / 4_294_967_296.0);
    let (u, c) = (t * t, F4::splat);
    t * (c(1.0) + u * (c(-1.666_666_5e-1) + u * (c(8.333_304e-3) + u * (c(-1.984_015e-4) + u * c(2.725_54e-6)))))
}

/* ── functions ──────────────────────────────────────────────── */

/// `sin(2πx)` for `x` in cycles, any size: error below 2e-9.
#[inline]
pub fn sin_cycle(x: f64) -> f64 {
    // To the nearest half cycle, where the sine is ± a short odd polynomial.
    let n = (2.0 * x + if x >= 0.0 { 0.5 } else { -0.5 }) as i64;
    let y = x - n as f64 * 0.5;
    let t = y * std::f64::consts::TAU;
    let u = t * t;
    let s = t * (1.0 + u * (-1.0 / 6.0 + u * (1.0 / 120.0 + u * (-1.0 / 5040.0 + u * (1.0 / 362_880.0 + u * (-1.0 / 39_916_800.0 + u * (1.0 / 6_227_020_800.0)))))));
    if n & 1 == 0 {
        s
    } else {
        -s
    }
}

/// `sin(2πp)` for a phase of 32 bits a turn: error below 3e-6.
#[inline]
pub fn sin_phase(p: u32) -> f32 {
    // −1/2 … 1/2 turn; what is beyond a quarter is reflected.
    let p = p as i32;
    let r = if p.unsigned_abs() > 1 << 30 { i32::MIN.wrapping_sub(p) } else { p };
    let t = r as f32 * (std::f32::consts::TAU / 4_294_967_296.0);
    let u = t * t;
    t * (1.0 + u * (-1.666_666_5e-1 + u * (8.333_304e-3 + u * (-1.984_015e-4 + u * 2.725_54e-6))))
}

/// `2^x` for |x| < 1000: relative error below 1e-8.
#[inline]
pub fn exp2(x: f64) -> f64 {
    let n = (x + if x >= 0.0 { 0.5 } else { -0.5 }) as i64;
    let t = (x - n as f64) * std::f64::consts::LN_2;
    let p = 1.0 + t * (1.0 + t * (0.5 + t * (1.0 / 6.0 + t * (1.0 / 24.0 + t * (1.0 / 120.0 + t * (1.0 / 720.0 + t * (1.0 / 5040.0)))))));
    p * f64::from_bits(((1023 + n) as u64) << 52)
}

/// `e^x` for |x| < 700.
#[inline]
pub fn exp(x: f64) -> f64 {
    exp2(x * std::f64::consts::LOG2_E)
}

/// `tanh`: error below 1e-8.
#[inline]
pub fn tanh(x: f64) -> f64 {
    if x.abs() > 20.0 {
        return x.signum();
    }
    1.0 - 2.0 / (exp(2.0 * x) + 1.0)
}

/// `tan(πx)` for 0 ≤ x < 0.499, the warp of a filter's cutoff over the sample
/// rate: relative error below 1e-8.
#[inline]
pub fn tan_half(x: f64) -> f64 {
    let s = sin_cycle(x * 0.5);
    let c = sin_cycle(0.25 - x * 0.5);
    s / c
}

/// `tan(π 2^x)` for x from −13 to −1.03, four at a time: the warp of a
/// filter's cutoff given in octaves below the sample rate. Relative error
/// below 1e-4 (a sixth of a cent).
#[inline(always)]
pub fn warp4(x: F4) -> F4 {
    let c = F4::splat;
    // 2^x: the whole part goes into the exponent.
    let n = x.array().map(|x| (x - 0.5) as i32);
    let t = (x - F4::from_ints(n)) * c(std::f32::consts::LN_2);
    let e = c(1.0) + t * (c(1.0) + t * (c(0.5) + t * (c(1.666_666_7e-1) + t * (c(4.166_667e-2) + t * (c(8.333_333e-3) + t * c(1.388_889e-3))))));
    let f = e * F4::new(n.map(|n| f32::from_bits(((127 + n) as u32) << 23)));
    // Sine over cosine of a half turn's fraction; the cosine as the sine of
    // what is missing to a quarter turn.
    let sine = |t: F4| {
        let u = t * t;
        t * (c(1.0) + u * (c(-1.666_666_7e-1) + u * (c(8.333_333e-3) + u * (c(-1.984_127e-4) + u * c(2.755_732e-6)))))
    };
    sine(f * c(std::f32::consts::PI)) / sine((c(0.5) - f) * c(std::f32::consts::PI))
}

/// `tanh`, four at a time: error below 3e-6.
#[inline(always)]
pub fn tanh4(x: F4) -> F4 {
    let one = F4::splat(1.0);
    let x = x.max(F4::splat(-7.8)).min(F4::splat(7.8));
    // A rational fit (as in Eigen), odd over even.
    let u = x * x;
    let c = F4::splat;
    let p = ((((((c(-2.760_768_5e-16) * u + c(2.000_188e-13)) * u + c(-8.604_672e-11)) * u + c(5.122_297e-8)) * u + c(1.485_722_4e-5)) * u + c(6.372_619e-4)) * u + c(4.893_524_6e-3)) * x;
    let q = ((c(1.198_258_4e-6) * u + c(1.185_347e-4)) * u + c(2.268_434_6e-3)) * u + c(4.893_525e-3);
    (p / q).max(F4::splat(-1.0)).min(one)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quick_functions_are_close_enough() {
        let mut worst = [0.0f64; 6];
        for i in -200_000..200_000 {
            let x = i as f64 * 1.37e-4;
            worst[0] = worst[0].max((sin_cycle(x) - (x * std::f64::consts::TAU).sin()).abs());
            worst[1] = worst[1].max((exp2(x) / x.exp2() - 1.0).abs());
            worst[2] = worst[2].max((exp(x) / x.exp() - 1.0).abs());
            assert!((tanh(x) - x.tanh()).abs() < 1e-8);
            let c = (i + 200_000) as f64 * 0.498 / 400_000.0;
            if c > 0.0 {
                worst[3] = worst[3].max((tan_half(c) / (std::f64::consts::PI * c).tan() - 1.0).abs());
            }
            worst[4] = worst[4].max((tanh4(F4::splat(x as f32)).array()[0] as f64 - (x as f32 as f64).tanh()).abs());
            let p = (i as i64 * 10_737) as u32;
            worst[5] = worst[5].max((sin_phase(p) as f64 - (p as f64 / 4_294_967_296.0 * std::f64::consts::TAU).sin()).abs());
        }
        for (w, most) in worst.iter().zip([2e-9, 1e-8, 1e-8, 1e-6, 3e-6, 3e-6]) {
            assert!(*w < most, "{worst:?}");
        }
    }

    #[test]
    fn four_sines_are_four_times_one() {
        for i in 0..1000u32 {
            let p = [0, 1, 2, 3].map(|k| (i * 4 + k).wrapping_mul(1_073_800_001));
            assert_eq!(sin4(p).array(), p.map(sin_phase));
        }
    }

    #[test]
    fn the_cutoff_warp_is_a_tangent() {
        let mut worst = 0.0f64;
        for i in 0..=10_000 {
            let x = -13.0 + i as f64 * (13.0 - 1.03) / 10_000.0;
            let want = (std::f64::consts::PI * (x as f32 as f64).exp2()).tan();
            worst = worst.max((warp4(F4::splat(x as f32)).array()[2] as f64 / want - 1.0).abs());
        }
        assert!(worst < 1e-4, "{worst}");
    }

    #[test]
    fn four_at_a_time_is_one_at_a_time() {
        let a = [1.5f32, -2.25, 0.3, 7.0];
        let b = [0.7f32, 3.0, -0.1, 2.0];
        let (x, y) = (F4::new(a), F4::new(b));
        for i in 0..4 {
            assert_eq!((x + y).array()[i], a[i] + b[i]);
            assert_eq!((x * y).array()[i], a[i] * b[i]);
            assert_eq!((x / y).array()[i], a[i] / b[i]);
            assert_eq!(x.abs().array()[i], a[i].abs());
        }
        assert_eq!(x.pairs().1.array(), [-2.25, -2.25, 7.0, 7.0]);
        assert_eq!(x.halves().1.array(), [0.3, 7.0, 0.3, 7.0]);
        let mut m = [x, y, x + y, x * y];
        F4::transpose(&mut m);
        assert_eq!(m[1].array(), [a[1], b[1], a[1] + b[1], a[1] * b[1]]);
        let (l, r) = F4::neighbours(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0], [4, 0, 2, 1]);
        assert_eq!((l.array(), r.array()), ([4.0, 0.0, 2.0, 1.0], [5.0, 1.0, 3.0, 2.0]));
    }
}
