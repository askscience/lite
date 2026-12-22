//! An eight-line feedback-delay-network (FDN) reverb.
//!
//! * Input: smoothed, interpolated pre-delay, then two four-stage all-pass
//!   diffusers (one per input channel) whose lengths scale with both the
//!   sample rate and `size`.
//! * Network: eight mutually-prime delay lines (lengths scale with `size`)
//!   mixed by an orthonormal 8×8 Hadamard matrix (lossless, maximally dense).
//! * Decay: each line has a gain derived from the target RT60 (set by `size`)
//!   and a first-order high-shelf whose Nyquist gain gives a shorter RT60 at
//!   high frequencies (`damping`), so the tail darkens naturally as it decays.
//! * Modulation: each line's read point is swept by its own slow LFO through a
//!   cubic-interpolated read (no truncation crackle), which breaks up modes and
//!   metallic ringing.
//! * Output: two orthogonal tap vectors (decorrelated L/R), DC blocker, M/S
//!   width and an equal-power `mix`.
//!
//! Silent input produces an exactly-zero output once the tail has decayed
//! below −180 dBFS: the network is cleared.
//!
//! It runs in chunks of 32 samples counted from the first sound after
//! silence: every line is longer than that, so a chunk is read, filtered,
//! mixed and written four lines (or four samples) at a time. What glides or
//! sweeps moves in a straight line across a chunk. The chunks do not depend on
//! how the caller cuts its blocks, and neither does the sound.

use std::f64::consts::PI;

use super::delay::{clamp_sr, equal_power, param, DcBlock, Smooth, DEFAULT_SR};
use super::simd::{sin_cycle, F4};

const N: usize = 8;
/// Samples of a chunk.
const CHUNK: usize = 32;
/// Line lengths in ms at `size = 1` (scaled by `0.35 + 0.65·size`).
const LINE_MS: [f64; N] = [31.7, 37.3, 41.9, 47.3, 53.1, 59.3, 66.7, 73.9];
/// Diffuser lengths in ms at `size = 1`, left and right chains.
const AP_MS: [[f64; 4]; 2] = [[4.77, 3.59, 12.73, 9.31], [5.03, 3.83, 11.87, 8.89]];
const AP_G: [f64; 4] = [0.75, 0.75, 0.625, 0.625];
/// LFO rates for the line modulation (Hz).
const MOD_HZ: [f64; N] = [0.31, 0.37, 0.43, 0.53, 0.61, 0.71, 0.83, 0.97];
/// Peak modulation excursion at `mod_amount = 1`, in ms.
const MOD_MS: f64 = 0.3;
const SIZE_MIN: f64 = 0.05;
const SIZE_MAX: f64 = 1.6;
const PREDELAY_MAX_MS: f64 = 500.0;
/// Injection gain per line and output tap gain.
const IN_GAIN: f32 = 0.5;
const OUT_GAIN: f32 = 0.354; // 1/√8
/// Injection signs: left feeds the even lines, right the odd lines.
const INJ: [f32; N] = [1.0, 1.0, -1.0, -1.0, 1.0, -1.0, -1.0, 1.0];
/// Below this the network counts as empty.
const QUIET: f32 = 1e-9;

/// Target RT60 (seconds) for a `size`: 0.05 → 0.3 s, 0.5 → 1.8 s, 1.6 → 8 s,
/// log-linear in between.
fn rt60_for(size: f64) -> f64 {
    let s = param(size, SIZE_MIN, SIZE_MAX, 0.5);
    let (s0, t0, s1, t1) = if s <= 0.5 { (SIZE_MIN, 0.3f64, 0.5, 1.8f64) } else { (0.5, 1.8, SIZE_MAX, 8.0) };
    let f = (s - s0) / (s1 - s0);
    (t0.ln() + (t1.ln() - t0.ln()) * f).exp()
}

fn is_prime(n: usize) -> bool {
    if n < 2 {
        return false;
    }
    if n % 2 == 0 {
        return n == 2;
    }
    let mut d = 3;
    while d * d <= n {
        if n % d == 0 {
            return false;
        }
        d += 2;
    }
    true
}

fn next_prime(mut n: usize) -> usize {
    while !is_prime(n) {
        n += 1;
    }
    n
}

/// A circular buffer whose first samples are repeated after its end, so any
/// short run of it is contiguous.
#[derive(Clone)]
struct Tape {
    buf: Vec<f32>,
    mask: usize,
    /// Written to since it was last cleared (a clean one takes no memory).
    used: bool,
}

/// Samples repeated: a chunk and the interpolation's neighbours.
const GUARD: usize = CHUNK + 8;

impl Tape {
    fn new(max_frames: usize) -> Tape {
        let n = (max_frames + GUARD).next_power_of_two().max(4 * GUARD);
        Tape { buf: vec![0.0; n + GUARD], mask: n - 1, used: false }
    }

    fn clear(&mut self) {
        if std::mem::take(&mut self.used) {
            self.buf.fill(0.0);
        }
    }

    fn max_offset(&self) -> f64 {
        (self.mask + 1 - GUARD) as f64
    }

    /// Writes `x` from place `at` on.
    fn write(&mut self, at: usize, x: &[f32]) {
        self.used = true;
        let n = self.mask + 1;
        let at = at & self.mask;
        let first = x.len().min(n - at);
        self.buf[at..at + first].copy_from_slice(&x[..first]);
        self.buf[..x.len() - first].copy_from_slice(&x[first..]);
        if at < GUARD {
            let k = first.min(GUARD - at);
            self.buf[n + at..n + at + k].copy_from_slice(&x[..k]);
        }
        let k = (x.len() - first).min(GUARD);
        self.buf[n..n + k].copy_from_slice(&x[first..first + k]);
    }

    /// Reads with 4-point cubic Hermite interpolation: sample `k` of `out` is
    /// the one `offset(k)` before place `at + k`, with `offset` going from
    /// `whole + frac` by `step` a sample (`from` samples in).
    #[inline]
    fn read(&self, at: usize, whole: usize, frac: f32, step: f32, from: usize, out: &mut [f32]) {
        let n = out.len();
        let mut k = 0;
        let place = |k: usize| {
            let f = frac + step * (from + k) as f32;
            let i = f as i32 - (f < 0.0) as i32;
            (at.wrapping_add(k).wrapping_sub(whole + 2).wrapping_sub(i as isize as usize) & self.mask, f - i as f32)
        };
        while k + 4 <= n {
            let (p, f0) = place(k);
            let (q, f3) = place(k + 3);
            if q.wrapping_sub(p) & self.mask == 3 {
                let (_, f1) = place(k + 1);
                let (_, f2) = place(k + 2);
                let b = &self.buf[p..p + 7];
                let (x2, x1, x0, xm1) = (F4::load(b), F4::load(&b[1..]), F4::load(&b[2..]), F4::load(&b[3..]));
                hermite(xm1, x0, x1, x2, F4::new([f0, f1, f2, f3])).store(&mut out[k..]);
            } else {
                for j in k..k + 4 {
                    out[j] = self.one(place(j));
                }
            }
            k += 4;
        }
        for j in k..n {
            out[j] = self.one(place(j));
        }
    }

    #[inline]
    fn one(&self, (p, f): (usize, f32)) -> f32 {
        let b = &self.buf[p..p + 4];
        hermite(F4::splat(b[3]), F4::splat(b[2]), F4::splat(b[1]), F4::splat(b[0]), F4::splat(f)).array()[0]
    }
}

#[inline(always)]
fn hermite(xm1: F4, x0: F4, x1: F4, x2: F4, f: F4) -> F4 {
    let half = F4::splat(0.5);
    let c1 = half * (x1 - xm1);
    let c2 = xm1 - F4::splat(2.5) * x0 + F4::splat(2.0) * x1 - half * x2;
    let c3 = half * (x2 - xm1) + F4::splat(1.5) * (x0 - x1);
    ((c3 * f + c2) * f + c1) * f + x0
}

/// A delay in samples across a chunk.
#[derive(Clone, Copy, Default)]
struct Sweep {
    whole: usize,
    frac: f32,
    step: f32,
}

impl Sweep {
    /// From `a` to `b`, clamped to what a tape holds.
    fn new(a: f64, b: f64, least: f64, most: f64) -> Sweep {
        let (a, b) = (a.clamp(least, most), b.clamp(least, most));
        let whole = a as usize;
        Sweep { whole, frac: (a - whole as f64) as f32, step: ((b - a) / CHUNK as f64) as f32 }
    }
}

/// The lines' absorption, four by four: a gain times a first-order shelf (1
/// at DC, less at Nyquist), bilinear-designed at a corner frequency.
#[derive(Clone, Copy, Default)]
struct Absorb {
    g0: [f32; 4],
    b0: [f32; 4],
    b1: [f32; 4],
    a1: [f32; 4],
    x1: [f32; 4],
    y1: [f32; 4],
}

/// Everything that moves, for the chunk being rendered.
#[derive(Clone, Copy, Default)]
struct Chunk {
    pre: Sweep,
    ap: [[Sweep; 4]; 2],
    lines: [Sweep; N],
}

#[derive(Clone)]
pub struct Reverb {
    pub size: f64,
    pub damping: f64,
    pub mix: f64,
    pub predelay_ms: f64,
    pub width: f64,
    pub mod_amount: f64,
    sr: f64,
    lines: [Tape; N],
    len_s: [Smooth; N],
    len_target: [f64; N],
    absorb: [Absorb; 2],
    ap: [[Tape; 4]; 2],
    ap_s: [[Smooth; 4]; 2],
    ap_target: [[f64; 4]; 2],
    pre: [Tape; 2],
    pre_s: Smooth,
    /// The lines' LFOs: their phase, and the sine there.
    mods: [(f64, f64); N],
    chunk: Chunk,
    /// Samples of the chunk done, and samples since the network was empty.
    done: usize,
    at: usize,
    /// The loudest thing written in this chunk; whether its input was silent.
    loudest: f32,
    silent: bool,
    mod_s: Smooth,
    width_s: Smooth,
    mix_s: Smooth,
    dc_l: DcBlock,
    dc_r: DcBlock,
    size_cached: f64,
    damping_cached: f64,
    /// Shelf corner and HF/DC RT60 ratio derived from `damping`.
    damp_fc: f64,
    damp_ratio: f64,
    rt: f64,
    quiet: usize,
    idle: bool,
}

impl Reverb {
    pub fn new(size: f64, damping: f64, mix: f64) -> Self {
        let sr = DEFAULT_SR;
        let mut r = Self {
            size,
            damping,
            mix,
            predelay_ms: 12.0,
            width: 1.0,
            mod_amount: 0.6,
            sr,
            lines: std::array::from_fn(|_| Tape::new(8)),
            len_s: [Smooth::new(60.0, sr); N],
            len_target: [0.0; N],
            absorb: [Absorb::default(); 2],
            ap: std::array::from_fn(|_| std::array::from_fn(|_| Tape::new(8))),
            ap_s: [[Smooth::new(60.0, sr); 4]; 2],
            ap_target: [[0.0; 4]; 2],
            pre: std::array::from_fn(|_| Tape::new(8)),
            pre_s: Smooth::new(60.0, sr),
            mods: [(0.0, 0.0); N],
            chunk: Chunk::default(),
            done: 0,
            at: 0,
            loudest: 0.0,
            silent: true,
            mod_s: Smooth::new(50.0, sr),
            width_s: Smooth::new(20.0, sr),
            mix_s: Smooth::new(20.0, sr),
            dc_l: DcBlock::new(5.0, sr),
            dc_r: DcBlock::new(5.0, sr),
            size_cached: f64::NAN,
            damping_cached: f64::NAN,
            damp_fc: 8000.0,
            damp_ratio: 0.5,
            rt: 1.8,
            quiet: 0,
            idle: true,
        };
        r.set_sample_rate(sr);
        r
    }

    /// Resize every buffer for `sr` and re-derive all coefficients.
    pub fn set_sample_rate(&mut self, sr: f64) {
        let sr = clamp_sr(sr);
        self.sr = sr;
        let ms = 0.001 * sr;
        let max_scale = 0.35 + 0.65 * SIZE_MAX;
        let line_frames = ((LINE_MS[N - 1] * max_scale + MOD_MS * 2.0) * ms) as usize + 64;
        self.lines = std::array::from_fn(|_| Tape::new(line_frames));
        let ap_frames = (14.0 * 1.3 * ms) as usize + 16;
        self.ap = std::array::from_fn(|_| std::array::from_fn(|_| Tape::new(ap_frames)));
        let pre_frames = (PREDELAY_MAX_MS * ms) as usize + 8;
        self.pre = std::array::from_fn(|_| Tape::new(pre_frames));
        // Length smoothers hold samples: rebuild them so they snap.
        self.len_s = [Smooth::new(60.0, sr); N];
        self.ap_s = [[Smooth::new(60.0, sr); 4]; 2];
        self.pre_s = Smooth::new(60.0, sr);
        for s in [&mut self.mod_s, &mut self.width_s, &mut self.mix_s] {
            s.set_sample_rate(sr);
        }
        self.dc_l = DcBlock::new(5.0, sr);
        self.dc_r = DcBlock::new(5.0, sr);
        self.size_cached = f64::NAN;
        self.retarget();
        self.reset();
    }

    /// Re-derive the damping (also done automatically when `tick` sees
    /// `damping` or `size` change).
    pub fn update_damping(&mut self) {
        self.retarget();
    }

    /// The decay time (seconds to −60 dB at low/mid frequencies) for the
    /// current `size`. High frequencies decay faster as `damping` rises.
    pub fn rt60(&self) -> f64 {
        rt60_for(self.size)
    }

    pub fn reset(&mut self) {
        for t in self.lines.iter_mut().chain(self.ap.iter_mut().flatten()).chain(self.pre.iter_mut()) {
            t.clear();
        }
        for a in self.absorb.iter_mut() {
            (a.x1, a.y1) = ([0.0; 4], [0.0; 4]);
        }
        self.mods = std::array::from_fn(|i| (i as f64 / N as f64, sin_cycle(i as f64 / N as f64)));
        self.dc_l.reset();
        self.dc_r.reset();
        self.quiet = 0;
        self.done = 0;
        self.at = 0;
        (self.loudest, self.silent) = (0.0, true);
        self.idle = true;
    }

    fn retarget(&mut self) {
        let size = param(self.size, SIZE_MIN, SIZE_MAX, 0.5);
        let ms = 0.001 * self.sr;
        let scale = 0.35 + 0.65 * size;
        for i in 0..N {
            self.len_target[i] = next_prime((LINE_MS[i] * scale * ms).round() as usize) as f64;
        }
        let ds = (0.3 + 0.7 * size).min(1.3);
        for c in 0..2 {
            for k in 0..4 {
                self.ap_target[c][k] = (AP_MS[c][k] * ds * ms).max(2.0);
            }
        }
        let d = param(self.damping, 0.0, 1.0, 0.5);
        self.damp_fc = (10000.0 * (1200.0f64 / 10000.0).powf(d)).min(0.45 * self.sr);
        self.damp_ratio = 0.9 * (0.12f64 / 0.9).powf(d);
        self.rt = rt60_for(size);
        self.size_cached = self.size;
        self.damping_cached = self.damping;
        self.update_decay();
    }

    /// Per-line gains/shelves from the *current* (possibly gliding) lengths.
    fn update_decay(&mut self) {
        let k = (PI * self.damp_fc / self.sr).tan();
        for i in 0..N {
            let len = if self.len_s[i].value() > 0.0 { self.len_s[i].value() } else { self.len_target[i] };
            let secs = len / self.sr;
            let g0 = 10f64.powf(-3.0 * secs / self.rt);
            let r = 10f64.powf(-3.0 * secs / self.rt * (1.0 / self.damp_ratio - 1.0));
            let (a, j) = (&mut self.absorb[i / 4], i % 4);
            a.g0[j] = g0 as f32;
            a.b0[j] = ((k + r) / (k + 1.0)) as f32;
            a.b1[j] = ((k - r) / (k + 1.0)) as f32;
            a.a1[j] = ((k - 1.0) / (k + 1.0)) as f32;
        }
    }

    /// Where everything goes in the next 32 samples.
    fn plan(&mut self) {
        if (self.size != self.size_cached || self.damping != self.damping_cached) && !(self.size.is_nan() || self.damping.is_nan()) {
            self.retarget();
        }
        let ms = 0.001 * self.sr;
        let glide = |s: &mut Smooth, target: f64| {
            let from = if s.is_fresh() { target } else { s.value() };
            (from, s.jump(target, CHUNK as i32))
        };
        let (a, b) = glide(&mut self.pre_s, param(self.predelay_ms, 0.0, PREDELAY_MAX_MS, 12.0) * ms);
        let most = self.pre[0].max_offset();
        self.chunk.pre = Sweep::new(a, b, 0.0, most);
        for c in 0..2 {
            for k in 0..4 {
                let (a, b) = glide(&mut self.ap_s[c][k], self.ap_target[c][k]);
                // A chunk is read before it is written: no shorter than that.
                self.chunk.ap[c][k] = Sweep::new(a, b, CHUNK as f64 + 4.0, self.ap[c][k].max_offset());
            }
        }
        let (d0, d1) = glide(&mut self.mod_s, param(self.mod_amount, 0.0, 1.0, 0.6));
        let mut moving = false;
        for i in 0..N {
            let (a, b) = glide(&mut self.len_s[i], self.len_target[i]);
            moving |= a != b;
            let (phase, s0) = self.mods[i];
            let phase = phase + MOD_HZ[i] * CHUNK as f64 / self.sr;
            let phase = if phase >= 1.0 { phase - 1.0 } else { phase };
            let s1 = sin_cycle(phase);
            self.mods[i] = (phase, s1);
            let k = MOD_MS * ms;
            self.chunk.lines[i] = Sweep::new(a + s0 * d0 * k, b + s1 * d1 * k, CHUNK as f64 + 4.0, self.lines[i].max_offset());
        }
        if moving {
            self.update_decay();
        }
    }

    /// Runs a block in place.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        let mut i = 0;
        while i < l.len() {
            if self.idle {
                if l[i] == 0.0 && r[i] == 0.0 {
                    i += 1;
                    continue;
                }
                self.idle = false;
            }
            if self.done == 0 {
                self.plan();
            }
            let n = (CHUNK - self.done).min(l.len() - i);
            self.part(&mut l[i..i + n], &mut r[i..i + n]);
            i += n;
            self.done += n;
            if self.done == CHUNK {
                self.done = 0;
                // Clear the network once it has been empty for a full cycle.
                if self.silent && self.loudest < QUIET {
                    self.quiet += CHUNK;
                    let span = self.len_target.iter().fold(0.0f64, |a, &b| a.max(b)) + self.pre_s.value() + self.ap_target.iter().flatten().sum::<f64>() + 64.0;
                    if self.quiet as f64 > span {
                        self.reset();
                    }
                } else {
                    self.quiet = 0;
                }
                (self.loudest, self.silent) = (0.0, true);
            }
        }
    }

    /// Samples of one chunk.
    fn part(&mut self, l: &mut [f32], r: &mut [f32]) {
        let (n, from, at) = (l.len(), self.done, self.at);
        self.at = at.wrapping_add(n);
        // Pre-delay (written first, so 0 ms is a straight wire).
        let mut dry = [[0.0f32; CHUNK]; 2];
        let mut d = [[0.0f32; CHUNK]; 2];
        for (c, x) in [&*l, &*r].into_iter().enumerate() {
            for (o, x) in dry[c][..n].iter_mut().zip(x) {
                *o = if x.is_finite() { *x } else { 0.0 };
                self.silent &= *o == 0.0;
            }
            self.pre[c].write(at, &dry[c][..n]);
            let p = self.chunk.pre;
            if p.whole == 0 && p.step == 0.0 && p.frac == 0.0 {
                d[c] = dry[c];
            } else {
                // Linear below a sample, where there is no newer neighbour.
                let near = p.whole == 0;
                if near {
                    let t = &self.pre[c];
                    for (k, o) in d[c][..n].iter_mut().enumerate() {
                        let f = p.frac + p.step * (from + k) as f32;
                        let (a, b) = (t.buf[at.wrapping_add(k) & t.mask], t.buf[at.wrapping_add(k).wrapping_sub(1) & t.mask]);
                        *o = a + (b - a) * f;
                    }
                } else {
                    self.pre[c].read(at, p.whole, p.frac, p.step, from, &mut d[c][..n]);
                }
            }
            // Input diffusion: four all-passes.
            for k in 0..4 {
                let s = self.chunk.ap[c][k];
                let g = F4::splat((AP_G[k] * if c == 0 { 1.0 } else { 0.98 }) as f32);
                let mut y = [0.0f32; CHUNK];
                self.ap[c][k].read(at, s.whole, s.frac, s.step, from, &mut y[..n]);
                let mut v = [0.0f32; CHUNK];
                for ((v, y), x) in v.as_chunks_mut::<4>().0.iter_mut().zip(y.as_chunks_mut::<4>().0).zip(d[c].as_chunks_mut::<4>().0).take(n.div_ceil(4)) {
                    let (a, b) = (F4::new(*x), F4::new(*y));
                    let w = a + g * b;
                    *v = w.array();
                    *x = (b - g * w).array();
                }
                self.ap[c][k].write(at, &v[..n]);
            }
        }
        // The network, read (modulated, interpolated).
        let mut f = [[0.0f32; CHUNK]; N];
        for ((t, s), f) in self.lines.iter().zip(&self.chunk.lines).zip(f.iter_mut()) {
            t.read(at, s.whole, s.frac, s.step, from, &mut f[..n]);
        }
        let mut wet = [[0.0f32; CHUNK]; 2];
        let mut loudest = F4::splat(self.loudest);
        let inj = [0, 1].map(|h| F4::load(&INJ[h * 4..]) * F4::splat(IN_GAIN));
        let [a, b] = &mut self.absorb;
        let coefs = |a: &Absorb| (F4::new(a.g0), F4::new(a.b0), F4::new(a.b1), F4::new(a.a1));
        let (ca, cb) = (coefs(a), coefs(b));
        let mut state = [F4::new(a.x1), F4::new(a.y1), F4::new(b.x1), F4::new(b.y1)];
        let k8 = F4::splat(1.0 / (N as f32).sqrt());
        let signs = [F4::new([1.0, -1.0, 1.0, -1.0]), F4::new([1.0, 1.0, -1.0, -1.0])];
        let tap = OUT_GAIN * (N as f32).sqrt();
        for g in (0..n).step_by(4) {
            // Four samples of the eight lines, as lines by sample.
            let mut lo: [F4; 4] = std::array::from_fn(|i| F4::load(&f[i][g..]));
            let mut hi: [F4; 4] = std::array::from_fn(|i| F4::load(&f[i + 4][g..]));
            F4::transpose(&mut lo);
            F4::transpose(&mut hi);
            for j in 0..(n - g).min(4) {
                // Absorb.
                let ya = ca.1 * lo[j] + ca.2 * state[0] - ca.3 * state[1];
                let yb = cb.1 * hi[j] + cb.2 * state[2] - cb.3 * state[3];
                state = [lo[j], ya, hi[j], yb];
                let (a, b) = (ya * ca.0, yb * cb.0);
                // An orthonormal 8 x 8 Hadamard matrix, in three steps.
                let step = |x: F4| {
                    let (p, q) = x.pairs();
                    let x = p + q * signs[0];
                    let (p, q) = x.halves();
                    p + q * signs[1]
                };
                let (a, b) = (step(a), step(b));
                let (a, b) = ((a + b) * k8, (a - b) * k8);
                // Its second and third rows are the two output taps.
                let [_, wl, wr, _] = a.array();
                (wet[0][g + j], wet[1][g + j]) = (wl * tap, wr * tap);
                let (dl, dr) = (d[0][g + j], d[1][g + j]);
                let x = F4::new([dl, dr, dl, dr]);
                let (a, b) = (a + inj[0] * x, b + inj[1] * x);
                loudest = loudest.max(a.abs()).max(b.abs()).max(x.abs());
                (lo[j], hi[j]) = (a, b);
            }
            F4::transpose(&mut lo);
            F4::transpose(&mut hi);
            for i in 0..4 {
                lo[i].store(&mut f[i][g..]);
                hi[i].store(&mut f[i + 4][g..]);
            }
        }
        (a.x1, a.y1, b.x1, b.y1) = (state[0].array(), state[1].array(), state[2].array(), state[3].array());
        self.loudest = loudest.array().iter().fold(0.0, |m, x| m.max(*x));
        for (t, f) in self.lines.iter_mut().zip(&f) {
            t.write(at, &f[..n]);
        }
        // Out: DC blocker, width, mix.
        let (width, mix) = (param(self.width, 0.0, 2.0, 1.0), param(self.mix, 0.0, 1.0, 0.2));
        let (mut dg, mut wg) = equal_power(mix);
        for i in 0..n {
            let (wl, wr) = (self.dc_l.tick(wet[0][i] as f64), self.dc_r.tick(wet[1][i] as f64));
            let w = self.width_s.tick(width);
            let m = self.mix_s.tick(mix);
            if m != mix {
                (dg, wg) = equal_power(m);
            }
            let mid = 0.5 * (wl + wr);
            let side = 0.5 * (wl - wr) * w;
            l[i] = (dry[0][i] as f64 * dg + (mid + side) * wg) as f32;
            r[i] = (dry[1][i] as f64 * dg + (mid - side) * wg) as f32;
        }
    }

    /// One sample: [`Reverb::process`] with a block of one.
    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (mut a, mut b) = ([l], [r]);
        self.process(&mut a, &mut b);
        (a[0], b[0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Wet impulse response (mono energy per sample).
    fn ir(size: f64, damping: f64, sr: f64, secs: f64) -> Vec<f64> {
        let mut r = Reverb::new(size, damping, 1.0);
        r.set_sample_rate(sr);
        r.predelay_ms = 0.0;
        r.mod_amount = 0.0;
        let n = (secs * sr) as usize;
        (0..n)
            .map(|i| {
                let x = if i == 0 { 1.0 } else { 0.0 };
                let (l, rr) = r.tick(x, x);
                assert!(l.is_finite() && rr.is_finite());
                (l as f64).powi(2) + (rr as f64).powi(2)
            })
            .collect()
    }

    /// T30 from the Schroeder backward integral (−5 → −35 dB, ×2).
    fn measure_rt60(e: &[f64], sr: f64) -> f64 {
        let mut acc = 0.0;
        let mut sch = vec![0.0; e.len()];
        for i in (0..e.len()).rev() {
            acc += e[i];
            sch[i] = acc;
        }
        let total = sch[0];
        let db = |i: usize| 10.0 * (sch[i] / total).log10();
        let t5 = (0..e.len()).find(|&i| db(i) < -5.0).unwrap();
        let t35 = (0..e.len()).find(|&i| db(i) < -35.0).expect("decay did not reach -35 dB");
        (t35 - t5) as f64 / sr * 2.0
    }

    #[test]
    fn rt60_mapping_matches_size() {
        assert!((rt60_for(0.05) - 0.3).abs() < 1e-9);
        assert!((rt60_for(0.5) - 1.8).abs() < 1e-9);
        assert!((rt60_for(1.6) - 8.0).abs() < 1e-9);
        for (size, secs) in [(0.05, 1.0), (0.5, 3.0), (1.6, 9.0)] {
            let sr = 44100.0;
            // Measure on the low/mid decay (damping 0 keeps HF close to it).
            let m = measure_rt60(&ir(size, 0.0, sr, secs), sr);
            let target = rt60_for(size);
            assert!((m / target - 1.0).abs() < 0.25, "size {size}: measured {m:.3} s, target {target:.3} s");
        }
    }

    #[test]
    fn rt60_is_sample_rate_independent() {
        let a = measure_rt60(&ir(0.3, 0.3, 32000.0, 2.5), 32000.0);
        let b = measure_rt60(&ir(0.3, 0.3, 96000.0, 2.5), 96000.0);
        assert!((a / b - 1.0).abs() < 0.12, "{a} vs {b}");
    }

    #[test]
    fn damping_shortens_the_tail() {
        let sr = 44100.0;
        let bright = measure_rt60(&ir(0.5, 0.0, sr, 3.0), sr);
        let dark = measure_rt60(&ir(0.5, 1.0, sr, 3.0), sr);
        assert!(dark < bright, "{dark} vs {bright}");
    }

    #[test]
    fn silence_in_gives_exact_silence_out() {
        let mut r = Reverb::new(0.3, 0.5, 0.5);
        for _ in 0..1000 {
            assert_eq!(r.tick(0.0, 0.0), (0.0, 0.0));
        }
        for i in 0..4410 {
            let x = ((i as f64) * 0.07).sin() as f32;
            r.tick(x, -x);
        }
        let n = (r.rt60() * 4.0 * 44100.0) as usize;
        for _ in 0..n {
            r.tick(0.0, 0.0);
        }
        for _ in 0..100 {
            assert_eq!(r.tick(0.0, 0.0), (0.0, 0.0));
        }
    }

    #[test]
    fn wet_level_is_sane_and_size_automation_is_stable() {
        let mut r = Reverb::new(0.5, 0.5, 1.0);
        let mut seed = 7u32;
        let (mut ein, mut eout) = (0.0, 0.0);
        for i in 0..88200 {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let x = ((seed >> 8) as f32 / 8_388_608.0 - 1.0) * 0.3;
            if i % 4410 == 0 {
                r.size = if (i / 4410) % 2 == 0 { 1.4 } else { 0.1 };
            }
            let (l, rr) = r.tick(x, x);
            assert!(l.is_finite() && rr.is_finite() && l.abs() < 4.0);
            if i > 44100 {
                ein += (x as f64).powi(2) * 2.0;
                eout += (l as f64).powi(2) + (rr as f64).powi(2);
            }
        }
        let db = 10.0 * (eout / ein).log10();
        assert!(db > -12.0 && db < 9.0, "wet level {db:.1} dB");
    }
}
