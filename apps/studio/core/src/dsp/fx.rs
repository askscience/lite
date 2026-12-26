//! Insert effects.
//!
//! Every effect is stereo-in / stereo-out so a voice's chain is a straight
//! line, and every parameter is a plain `f64` set by catalog key — which is
//! what lets both the automation lanes and the UI drive them uniformly. All
//! parameters that would click when changed abruptly are smoothed inside
//! `tick`, so callers may also write the public fields directly.
//!
//! This file also hosts the f64 biquad and the polyphase half-band
//! oversampler shared with the master bus.

use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use super::convolve::{self, Convolution};
use super::delay::{
    clamp_sr, flush, param, sanitize, Chorus, DcBlock, Phaser, SilenceGate, Smooth, StereoDelay, DEFAULT_SR,
};
use super::filter::{Filter, FilterKind};
use super::gate::{DeEsser, Gate};
use super::limiter::Compressor;
use super::reverb::Reverb;
use super::simd::{exp, sin_cycle, tanh4, F4};

/// The effect kinds the engine understands (mirrors `crate::fx::EFFECT_KINDS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EffectKind {
    Distortion,
    Filter,
    Eq,
    Compressor,
    Delay,
    Reverb,
    Chorus,
    Phaser,
    Bitcrush,
    Gate,
    DeEsser,
    Convolution,
}

impl EffectKind {
    pub fn from_name(kind: &str) -> Option<EffectKind> {
        Some(match kind {
            "distortion" | "drive" | "saturator" => EffectKind::Distortion,
            "filter" => EffectKind::Filter,
            "eq" => EffectKind::Eq,
            "compressor" | "comp" => EffectKind::Compressor,
            "delay" => EffectKind::Delay,
            "reverb" => EffectKind::Reverb,
            "chorus" | "ensemble" => EffectKind::Chorus,
            "phaser" => EffectKind::Phaser,
            "bitcrush" | "crush" => EffectKind::Bitcrush,
            "gate" => EffectKind::Gate,
            "deesser" => EffectKind::DeEsser,
            "convolution" => EffectKind::Convolution,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            EffectKind::Distortion => "distortion",
            EffectKind::Filter => "filter",
            EffectKind::Eq => "eq",
            EffectKind::Compressor => "compressor",
            EffectKind::Delay => "delay",
            EffectKind::Reverb => "reverb",
            EffectKind::Chorus => "chorus",
            EffectKind::Phaser => "phaser",
            EffectKind::Bitcrush => "bitcrush",
            EffectKind::Gate => "gate",
            EffectKind::DeEsser => "deesser",
            EffectKind::Convolution => "convolution",
        }
    }
}

fn v(params: &HashMap<String, f64>, keys: &[&str], default: f64) -> f64 {
    for k in keys {
        if let Some(x) = params.get(*k) {
            if x.is_finite() {
                return *x;
            }
        }
    }
    default
}

// ─────────────────────────── Biquad (f64) ───────────────────────────

/// Transposed direct-form-II biquad with RBJ cookbook designs, all in f64.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Biquad {
    b0: f64,
    b1: f64,
    b2: f64,
    a1: f64,
    a2: f64,
    s1: f64,
    s2: f64,
}

impl Default for Biquad {
    fn default() -> Self {
        Self { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, s1: 0.0, s2: 0.0 }
    }
}

impl Biquad {
    #[inline]
    fn w0(f: f64, sr: f64) -> (f64, f64) {
        let w = TAU * f.clamp(1.0, 0.45 * sr) / sr;
        (w.cos(), w.sin())
    }

    fn set(&mut self, b0: f64, b1: f64, b2: f64, a0: f64, a1: f64, a2: f64) {
        self.b0 = b0 / a0;
        self.b1 = b1 / a0;
        self.b2 = b2 / a0;
        self.a1 = a1 / a0;
        self.a2 = a2 / a0;
    }

    pub(crate) fn set_lowpass(&mut self, f: f64, q: f64, sr: f64) {
        let (c, s) = Self::w0(f, sr);
        let al = s / (2.0 * q);
        self.set((1.0 - c) * 0.5, 1.0 - c, (1.0 - c) * 0.5, 1.0 + al, -2.0 * c, 1.0 - al);
    }

    pub(crate) fn set_highpass(&mut self, f: f64, q: f64, sr: f64) {
        let (c, s) = Self::w0(f, sr);
        let al = s / (2.0 * q);
        self.set((1.0 + c) * 0.5, -1.0 - c, (1.0 + c) * 0.5, 1.0 + al, -2.0 * c, 1.0 - al);
    }

    /// What it does to a tone of `f` Hz, in decibels.
    fn response_db(&self, f: f64, sr: f64) -> f64 {
        let w = TAU * f / sr;
        let at = |a: f64, b: f64, c: f64| (a + b * w.cos() + c * (2.0 * w).cos()).powi(2) + (b * w.sin() + c * (2.0 * w).sin()).powi(2);
        10.0 * (at(self.b0, self.b1, self.b2) / at(1.0, self.a1, self.a2)).max(1e-20).log10()
    }

    pub(crate) fn set_peak(&mut self, f: f64, gain_db: f64, q: f64, sr: f64) {
        let a = 10f64.powf(gain_db / 40.0);
        let (c, s) = Self::w0(f, sr);
        let al = s / (2.0 * q);
        self.set(1.0 + al * a, -2.0 * c, 1.0 - al * a, 1.0 + al / a, -2.0 * c, 1.0 - al / a);
    }

    pub(crate) fn set_low_shelf(&mut self, f: f64, gain_db: f64, sr: f64) {
        let a = 10f64.powf(gain_db / 40.0);
        let (c, s) = Self::w0(f, sr);
        let k = 2.0 * a.sqrt() * (s / std::f64::consts::SQRT_2); // S = 1
        self.set(
            a * ((a + 1.0) - (a - 1.0) * c + k),
            2.0 * a * ((a - 1.0) - (a + 1.0) * c),
            a * ((a + 1.0) - (a - 1.0) * c - k),
            (a + 1.0) + (a - 1.0) * c + k,
            -2.0 * ((a - 1.0) + (a + 1.0) * c),
            (a + 1.0) + (a - 1.0) * c - k,
        );
    }

    pub(crate) fn set_high_shelf(&mut self, f: f64, gain_db: f64, sr: f64) {
        let a = 10f64.powf(gain_db / 40.0);
        let (c, s) = Self::w0(f, sr);
        let k = 2.0 * a.sqrt() * (s / std::f64::consts::SQRT_2);
        self.set(
            a * ((a + 1.0) + (a - 1.0) * c + k),
            -2.0 * a * ((a - 1.0) + (a + 1.0) * c),
            a * ((a + 1.0) + (a - 1.0) * c - k),
            (a + 1.0) - (a - 1.0) * c + k,
            2.0 * ((a - 1.0) - (a + 1.0) * c),
            (a + 1.0) - (a - 1.0) * c - k,
        );
    }

    pub(crate) fn reset(&mut self) {
        self.s1 = 0.0;
        self.s2 = 0.0;
    }

    #[inline]
    pub(crate) fn tick(&mut self, x: f64) -> f64 {
        let y = self.b0 * x + self.s1;
        self.s1 = flush(self.b1 * x - self.a1 * y + self.s2);
        self.s2 = flush(self.b2 * x - self.a2 * y);
        y
    }
}

// ─────────────────────────── Oversampling ───────────────────────────

/// Coefficients of a polyphase half-band IIR (two parallel all-pass chains),
/// designed from an elliptic prototype (after L. de Soras' HIIR).
/// `transition` is the normalised transition bandwidth (0 < tbw < 0.5).
fn halfband_coefs(n: usize, transition: f64) -> Vec<f64> {
    let mut k = ((1.0 - transition * 2.0) * PI / 4.0).tan();
    k *= k;
    let kksqrt = (1.0 - k * k).powf(0.25);
    let e = 0.5 * (1.0 - kksqrt) / (1.0 + kksqrt);
    let e2 = e * e;
    let e4 = e2 * e2;
    let q = e * (1.0 + e4 * (2.0 + e4 * (15.0 + 150.0 * e4)));
    let order = (n * 2 + 1) as f64;
    (0..n)
        .map(|index| {
            let c = (index + 1) as f64;
            let mut num = 0.0;
            let mut i = 0i32;
            let mut sign = 1.0;
            loop {
                let term = q.powi(i * (i + 1)) * (((i * 2 + 1) as f64) * c * PI / order).sin() * sign;
                num += term;
                sign = -sign;
                i += 1;
                if term.abs() <= 1e-100 || i > 64 {
                    break;
                }
            }
            num *= q.powf(0.25);
            let mut den = 0.0;
            let mut i = 1i32;
            let mut sign = -1.0;
            loop {
                let term = q.powi(i * i) * ((i * 2) as f64 * c * PI / order).cos() * sign;
                den += term;
                sign = -sign;
                i += 1;
                if term.abs() <= 1e-100 || i > 64 {
                    break;
                }
            }
            den = den + 0.5;
            let ww = num / den;
            let wwsq = ww * ww;
            let x = ((1.0 - wwsq * k) * (1.0 - wwsq / k)).sqrt() / (1.0 + wwsq);
            (1.0 - x) / (1.0 + x)
        })
        .collect()
}

/// One 2× half-band stage (up and down share the design, not the state).
#[derive(Clone)]
struct Halfband {
    c: Vec<f64>,
    x: Vec<f64>,
    y: Vec<f64>,
}

impl Halfband {
    fn new(c: Vec<f64>) -> Self {
        let n = c.len();
        Self { c, x: vec![0.0; n], y: vec![0.0; n] }
    }

    fn reset(&mut self) {
        self.x.iter_mut().for_each(|s| *s = 0.0);
        self.y.iter_mut().for_each(|s| *s = 0.0);
    }

    /// Run the two all-pass chains: even coefficients on `a`, odd on `b`.
    #[inline]
    fn chains(&mut self, mut a: f64, mut b: f64) -> (f64, f64) {
        let n = self.c.len();
        let mut i = 0;
        while i < n {
            let t = (a - self.y[i]) * self.c[i] + self.x[i];
            self.x[i] = a;
            self.y[i] = flush(t);
            a = t;
            if i + 1 < n {
                let t = (b - self.y[i + 1]) * self.c[i + 1] + self.x[i + 1];
                self.x[i + 1] = b;
                self.y[i + 1] = flush(t);
                b = t;
            }
            i += 2;
        }
        (a, b)
    }

    /// One input sample → two output samples (in time order).
    #[inline]
    fn up(&mut self, x: f64) -> (f64, f64) {
        self.chains(x, x)
    }

    /// Two input samples (older, newer) → one output sample.
    #[inline]
    fn down(&mut self, older: f64, newer: f64) -> f64 {
        let (a, b) = self.chains(newer, older);
        0.5 * (a + b)
    }
}

/// 1×/2×/4×/8× oversampler built from cascaded polyphase half-band IIRs:
/// a steep first stage (≈ 0.02 transition, > 100 dB rejection) and relaxed
/// later stages, all in f64. Latency is a few samples of (non-linear) phase.
#[derive(Clone)]
pub(crate) struct Oversampler {
    factor: usize,
    up: Vec<Halfband>,
    down: Vec<Halfband>,
}

impl Oversampler {
    /// `factor` is rounded to 1, 2, 4 or 8.
    pub(crate) fn new(factor: usize) -> Self {
        let stages = match factor {
            0 | 1 => 0,
            2 | 3 => 1,
            4..=7 => 2,
            _ => 3,
        };
        let design = |s: usize| match s {
            0 => halfband_coefs(12, 0.02),
            1 => halfband_coefs(6, 0.1),
            _ => halfband_coefs(4, 0.2),
        };
        Self {
            factor: 1 << stages,
            up: (0..stages).map(|s| Halfband::new(design(s))).collect(),
            down: (0..stages).map(|s| Halfband::new(design(s))).collect(),
        }
    }

    pub(crate) fn reset(&mut self) {
        self.up.iter_mut().chain(self.down.iter_mut()).for_each(|h| h.reset());
    }

    /// Fill `out[..factor]` with the oversampled version of `x`.
    #[inline]
    pub(crate) fn up(&mut self, x: f64, out: &mut [f64; 8]) {
        out[0] = x;
        let mut len = 1;
        for st in self.up.iter_mut() {
            let mut tmp = [0.0; 8];
            for j in 0..len {
                let (a, b) = st.up(out[j]);
                tmp[2 * j] = a;
                tmp[2 * j + 1] = b;
            }
            len *= 2;
            out[..len].copy_from_slice(&tmp[..len]);
        }
    }

    /// Decimate `buf[..factor]` back to one sample.
    #[inline]
    pub(crate) fn down(&mut self, buf: &[f64; 8]) -> f64 {
        let mut b = *buf;
        let mut len = self.factor;
        for st in self.down.iter_mut().rev() {
            for j in 0..len / 2 {
                b[j] = st.down(b[2 * j], b[2 * j + 1]);
            }
            len /= 2;
        }
        b[0]
    }
}

/// The 4× oversampler on four lanes at once, in `f32`: the sections are
/// all-passes, which single precision suits.
#[derive(Clone)]
struct Oversampler4 {
    /// Coefficient, input and output kept, per section: the steep stage's
    /// then the relaxed one's.
    up: [Vec<(f32, F4, F4)>; 2],
    down: [Vec<(f32, F4, F4)>; 2],
}

impl Oversampler4 {
    fn new() -> Self {
        let z = F4::splat(0.0);
        let stage = |n: usize, t: f64| halfband_coefs(n, t).into_iter().map(|c| (c as f32, z, z)).collect::<Vec<_>>();
        let both = || [stage(12, 0.02), stage(6, 0.1)];
        Self { up: both(), down: both() }
    }

    fn reset(&mut self) {
        let z = F4::splat(0.0);
        for (_, x, y) in self.up.iter_mut().chain(self.down.iter_mut()).flatten() {
            (*x, *y) = (z, z);
        }
    }

    /// Two all-pass chains, run side by side.
    #[inline(always)]
    fn chains(st: &mut [(f32, F4, F4)], mut a: F4, mut b: F4) -> (F4, F4) {
        for two in st.as_chunks_mut::<2>().0 {
            let [p, q] = two;
            let t = (a - p.2) * F4::splat(p.0) + p.1;
            let u = (b - q.2) * F4::splat(q.0) + q.1;
            (p.1, p.2, q.1, q.2) = (a, t, b, u);
            (a, b) = (t, u);
        }
        (a, b)
    }

    #[inline(always)]
    fn up(&mut self, x: F4) -> [F4; 4] {
        let [first, second] = &mut self.up;
        let (a, b) = Self::chains(first, x, x);
        let (p, q) = Self::chains(second, a, a);
        let (r, s) = Self::chains(second, b, b);
        [p, q, r, s]
    }

    #[inline(always)]
    fn down(&mut self, x: [F4; 4]) -> F4 {
        let [first, second] = &mut self.down;
        let half = F4::splat(0.5);
        let (a, b) = Self::chains(second, x[1], x[0]);
        let p = (a + b) * half;
        let (a, b) = Self::chains(second, x[3], x[2]);
        let q = (a + b) * half;
        let (a, b) = Self::chains(first, q, p);
        (a + b) * half
    }
}

/// [`shape`] on four samples.
#[inline(always)]
fn shape4(mode: usize, x: F4, d: F4) -> F4 {
    let u = x * d;
    let one = F4::splat(1.0);
    match mode {
        0 => tanh4(u),
        1 => u.min(one).max(F4::splat(-1.0)),
        3 => {
            const B: f32 = 0.3;
            tanh4(u + F4::splat(B)) - F4::splat(0.291_312_62)
        }
        _ => F4::new(x.array().map(|x| shape(mode, x as f64, d.array()[0] as f64) as f32)),
    }
}

// ─────────────────────────── Distortion ───────────────────────────

/// Reference level for the automatic level compensation (≈ −9 dBFS peak).
const DIST_REF: f64 = 0.35;
const DIST_MODES: usize = 5;

/// Waveshaper with five characters, run at 4× through half-band filters.
///
/// Signal flow: DC block → (dry: same up/down filters, so dry and wet stay
/// phase-aligned) / (wet: 4× up → shaper × level compensation → 4× down →
/// `tone` low-pass → DC block) → linear `mix` → `out` gain.
///
/// Level compensation: for each mode/drive the RMS gain of the shaper on a
/// −9 dBFS sine is measured and inverted, so `drive` changes the character
/// (harmonics, compression) rather than the loudness.
#[derive(Clone)]
pub struct Distortion {
    /// 0 Soft (tanh), 1 Hard (clip), 2 Fold (sine folder), 3 Tube
    /// (asymmetric, even harmonics), 4 Fuzz (hard asymmetric).
    pub mode: f64,
    pub drive: f64,
    pub mix: f64,
    pub out: f64,
    /// Post low-pass cutoff in Hz.
    pub tone: f64,
    sr: f64,
    os: Oversampler4,
    pre_dc: [DcBlock; 2],
    post_dc: [DcBlock; 2],
    tone_lp: [Biquad; 2],
    tone_s: Smooth,
    tone_applied: f64,
    drive_s: Smooth,
    mix_s: Smooth,
    out_s: Smooth,
    comp_s: Smooth,
    /// Mode crossfade: `from` → `to`, `fade` 0..1.
    mode_from: usize,
    mode_to: usize,
    fade: f64,
    fade_step: f64,
    comp_from: f64,
    comp_to: f64,
    cached_drive: f64,
    gate: SilenceGate,
    idle: bool,
}

#[inline]
fn shape(mode: usize, x: f64, d: f64) -> f64 {
    let u = x * d;
    match mode {
        1 => u.clamp(-1.0, 1.0),
        2 => sin_cycle(u * 0.25),
        3 => {
            // Biased tanh: asymmetric → even harmonics (DC removed later).
            const B: f64 = 0.3;
            (u + B).tanh() - B.tanh()
        }
        4 => {
            // Fuzz: hard exponential knee, softer and lower on the negative side.
            let u = u * 2.0;
            if u >= 0.0 {
                1.0 - exp((-u).max(-700.0))
            } else {
                const K: f64 = 1.6;
                -(1.0 - exp((u * K).max(-700.0))) / K
            }
        }
        _ => u.tanh(),
    }
}

/// RMS gain correction for a mode/drive (measured on a DC-free sine).
fn level_comp(mode: usize, d: f64) -> f64 {
    const M: usize = 96;
    let mut ys = [0.0; M];
    let mut mean = 0.0;
    for (i, y) in ys.iter_mut().enumerate() {
        *y = shape(mode, DIST_REF * (TAU * i as f64 / M as f64).sin(), d);
        mean += *y;
    }
    mean /= M as f64;
    let rms = (ys.iter().map(|y| (y - mean) * (y - mean)).sum::<f64>() / M as f64).sqrt();
    let rms_in = DIST_REF / std::f64::consts::SQRT_2;
    if rms > 1e-9 {
        (rms_in / rms).clamp(0.05, 8.0)
    } else {
        1.0
    }
}

impl Distortion {
    pub fn new(params: &HashMap<String, f64>, sr: f64) -> Self {
        let sr = clamp_sr(sr);
        let mode = v(params, &["mode"], 0.0);
        let m = (mode.round().max(0.0) as usize).min(DIST_MODES - 1);
        let drive = v(params, &["drive"], 2.0);
        let mut d = Self {
            mode,
            drive,
            mix: v(params, &["mix"], 0.6),
            out: v(params, &["out"], 1.0),
            tone: v(params, &["tone"], 12000.0),
            sr,
            os: Oversampler4::new(),
            pre_dc: [DcBlock::new(5.0, sr); 2],
            post_dc: [DcBlock::new(5.0, sr); 2],
            tone_lp: [Biquad::default(); 2],
            tone_s: Smooth::new(20.0, sr),
            tone_applied: f64::NAN,
            drive_s: Smooth::new(20.0, sr),
            mix_s: Smooth::new(20.0, sr),
            out_s: Smooth::new(20.0, sr),
            comp_s: Smooth::new(20.0, sr),
            mode_from: m,
            mode_to: m,
            fade: 1.0,
            fade_step: 0.0,
            comp_from: 1.0,
            comp_to: 1.0,
            cached_drive: f64::NAN,
            gate: SilenceGate::new(sr),
            idle: true,
        };
        d.set_sample_rate(sr);
        d
    }

    pub fn set_sample_rate(&mut self, sr: f64) {
        let sr = clamp_sr(sr);
        self.sr = sr;
        self.pre_dc = [DcBlock::new(5.0, sr); 2];
        self.post_dc = [DcBlock::new(5.0, sr); 2];
        for s in [&mut self.tone_s, &mut self.drive_s, &mut self.mix_s, &mut self.out_s, &mut self.comp_s] {
            s.set_sample_rate(sr);
        }
        self.fade_step = 1.0 / (0.015 * sr);
        self.tone_applied = f64::NAN;
        self.gate = SilenceGate::new(sr);
        self.reset();
    }

    /// Kept for callers that set `tone` directly; `tick` follows it anyway.
    pub fn retune(&mut self) {
        self.tone_applied = f64::NAN;
    }

    pub fn reset(&mut self) {
        self.os.reset();
        for i in 0..2 {
            self.pre_dc[i].reset();
            self.post_dc[i].reset();
            self.tone_lp[i].reset();
        }
        self.gate.reset();
        self.idle = true;
    }

    fn mode_index(&self) -> usize {
        if self.mode.is_finite() {
            (self.mode.round().max(0.0) as usize).min(DIST_MODES - 1)
        } else {
            0
        }
    }

    /// Track mode/drive changes: start a mode crossfade, refresh compensation.
    #[inline]
    fn follow_params(&mut self, drive: f64) {
        let m = self.mode_index();
        if m != self.mode_to {
            // Restart the fade from wherever we are.
            self.mode_from = self.mode_to;
            self.comp_from = self.comp_to;
            self.mode_to = m;
            self.fade = 0.0;
            self.cached_drive = f64::NAN;
        }
        if drive != self.cached_drive {
            self.cached_drive = drive;
            self.comp_to = level_comp(self.mode_to, drive);
            if self.fade >= 1.0 {
                self.comp_from = self.comp_to;
            }
        }
    }

    #[inline]
    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (xl, xr) = (sanitize(l), sanitize(r));
        let silent_in = xl == 0.0 && xr == 0.0;
        if self.idle && silent_in {
            return (0.0, 0.0);
        }
        self.idle = false;
        let drive_t = param(self.drive, 0.1, 64.0, 2.0);
        self.follow_params(drive_t);
        let d = self.drive_s.tick(drive_t);
        let comp = self.comp_s.tick(self.comp_to);
        let mix = self.mix_s.tick(param(self.mix, 0.0, 1.0, 0.6));
        let out = self.out_s.tick(param(self.out, 0.0, 8.0, 1.0));
        let tone = self.tone_s.tick(param(self.tone, 20.0, 24000.0, 12000.0).ln());
        if tone != self.tone_applied {
            self.tone_applied = tone;
            let f = tone.exp();
            for b in self.tone_lp.iter_mut() {
                b.set_lowpass(f, std::f64::consts::FRAC_1_SQRT_2, self.sr);
            }
        }
        let fading = self.fade < 1.0;
        let fade = self.fade;
        if fading {
            self.fade = (self.fade + self.fade_step).min(1.0);
        }

        // Left and right, dry and wet: the dry goes through the same filters,
        // so both stay in phase.
        let (xl, xr) = (self.pre_dc[0].tick(xl), self.pre_dc[1].tick(xr));
        let up = self.os.up(F4::new([xl as f32, xr as f32, 0.0, 0.0]));
        let (drive, level) = (F4::splat(d as f32), F4::splat(comp as f32));
        let mut both = up;
        for k in [0, 2] {
            // Two moments of both sides at once.
            let ([l0, r0, ..], [l1, r1, ..]) = (up[k].array(), up[k + 1].array());
            let x = F4::new([l0, r0, l1, r1]);
            let mut y = shape4(self.mode_to, x, drive) * level;
            if fading {
                let from = shape4(self.mode_from, x, drive) * F4::splat(self.comp_from as f32);
                y = from + (y - from) * F4::splat(fade as f32);
            }
            let [a, b, c, e] = y.array();
            both[k] = F4::new([l0, r0, a, b]);
            both[k + 1] = F4::new([l1, r1, c, e]);
        }
        let [dl, dr, wl, wr] = self.os.down(both).array();
        let mut res = [0.0f64; 2];
        for (ch, (dry, wet)) in [(dl, wl), (dr, wr)].into_iter().enumerate() {
            let wet = self.post_dc[ch].tick(self.tone_lp[ch].tick(wet as f64));
            res[ch] = (dry as f64 * (1.0 - mix) + wet * mix) * out;
        }
        if self.gate.quiet(silent_in, res[0].abs().max(res[1].abs())) {
            self.reset();
            return (0.0, 0.0);
        }
        (res[0] as f32, res[1] as f32)
    }
}

// ─────────────────────────── Filter ───────────────────────────

/// Which filter type an index selects (as `FilterKind::from_index` rounds it).
fn kind_slot(i: f64) -> i64 {
    if i.is_finite() {
        i.round().clamp(0.0, 5.0) as i64
    } else {
        0
    }
}

/// Stereo wrapper around the mono [`Filter`]: cutoff, resonance and drive are
/// smoothed; type/slope changes crossfade from the old filter pair.
pub struct FilterFx {
    cur: [Filter; 2],
    old: Option<[Filter; 2]>,
    fade: f64,
    fade_step: f64,
    kind: f64,
    poles: u8,
    cutoff: f64,
    q: f64,
    drive: f64,
    cut_s: Smooth,
    q_s: Smooth,
    drive_s: Smooth,
    applied: (f64, f64, f64),
    sr: f64,
    gate: SilenceGate,
    idle: bool,
}

impl FilterFx {
    pub fn new(params: &HashMap<String, f64>, sr: f64) -> Self {
        let sr = clamp_sr(sr);
        let kind = v(params, &["type", "ftype"], 0.0);
        let cutoff = v(params, &["cutoff"], 2000.0);
        let q = v(params, &["resonance", "res", "q"], 1.0);
        let drive = v(params, &["drive"], 1.0);
        let poles = v(params, &["poles"], 1.0).round().clamp(1.0, 2.0) as u8;
        let mut f = Self {
            cur: Self::make_pair(kind, cutoff, q, drive, poles, sr),
            old: None,
            fade: 1.0,
            fade_step: 1.0 / (0.02 * sr),
            kind,
            poles,
            cutoff,
            q,
            drive,
            cut_s: Smooth::new(15.0, sr),
            q_s: Smooth::new(15.0, sr),
            drive_s: Smooth::new(15.0, sr),
            applied: (f64::NAN, f64::NAN, f64::NAN),
            sr,
            gate: SilenceGate::new(sr),
            idle: false,
        };
        f.applied = (f.cut_target().ln(), f.q, f.drive);
        f
    }

    fn make_pair(kind: f64, cutoff: f64, q: f64, drive: f64, poles: u8, sr: f64) -> [Filter; 2] {
        let mk = || {
            let mut f = Filter::new(FilterKind::from_index(kind), cutoff.clamp(20.0, 0.45 * sr), q);
            f.set_sample_rate(sr);
            f.set_drive(drive);
            f.set_poles(poles);
            f
        };
        [mk(), mk()]
    }

    fn cut_target(&self) -> f64 {
        param(self.cutoff, 20.0, 20000.0, 2000.0).min(0.45 * self.sr)
    }

    pub fn set_sample_rate(&mut self, sr: f64) {
        let sr = clamp_sr(sr);
        self.sr = sr;
        for f in self.cur.iter_mut() {
            f.set_sample_rate(sr);
        }
        self.old = None;
        self.fade = 1.0;
        self.fade_step = 1.0 / (0.02 * sr);
        for s in [&mut self.cut_s, &mut self.q_s, &mut self.drive_s] {
            s.set_sample_rate(sr);
        }
        self.applied = (f64::NAN, f64::NAN, f64::NAN);
        self.gate = SilenceGate::new(sr);
    }

    fn switch_filters(&mut self) {
        let cut = if self.cut_s.value() > 0.0 { self.cut_s.value().exp() } else { self.cut_target() };
        let q = if self.q_s.value() > 0.0 { self.q_s.value() } else { self.q };
        let new = Self::make_pair(self.kind, cut, q, self.drive_s.value().max(0.0), self.poles, self.sr);
        self.old = Some(std::mem::replace(&mut self.cur, new));
        self.fade = 0.0;
    }

    pub fn set_param(&mut self, key: &str, val: f64) {
        if !val.is_finite() {
            return;
        }
        match key {
            "type" | "ftype" => {
                let changed = kind_slot(val) != kind_slot(self.kind);
                self.kind = val;
                if changed {
                    self.switch_filters();
                }
            }
            "cutoff" => self.cutoff = val,
            "resonance" | "res" | "q" => self.q = val,
            "drive" => self.drive = val,
            "poles" => {
                let p = val.round().clamp(1.0, 2.0) as u8;
                if p != self.poles {
                    self.poles = p;
                    self.switch_filters();
                }
            }
            _ => {}
        }
    }

    /// Ring-out time of the resonance (≈ T60 of the pole pair).
    pub fn tail_seconds(&self) -> f64 {
        let q = param(self.q, 0.1, 100.0, 1.0);
        (2.2 * q / self.cut_target() + 0.05).min(5.0)
    }

    pub fn reset(&mut self) {
        for f in self.cur.iter_mut() {
            f.reset();
        }
        self.old = None;
        self.fade = 1.0;
        self.gate.reset();
    }

    #[inline]
    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let l = if l.is_finite() { l } else { 0.0 };
        let r = if r.is_finite() { r } else { 0.0 };
        let silent_in = l == 0.0 && r == 0.0;
        if self.idle && silent_in {
            return (0.0, 0.0);
        }
        self.idle = false;
        let (yl, yr) = self.process(l, r);
        if self.gate.quiet(silent_in, yl.abs().max(yr.abs())) {
            self.reset();
            self.idle = true;
            return (0.0, 0.0);
        }
        (yl as f32, yr as f32)
    }

    #[inline]
    fn process(&mut self, l: f32, r: f32) -> (f64, f64) {
        let c = self.cut_s.tick(self.cut_target().ln());
        let q = self.q_s.tick(param(self.q, 0.1, 40.0, 1.0));
        let d = self.drive_s.tick(param(self.drive, 0.0, 64.0, 1.0));
        if (c, q, d) != self.applied {
            let (pc, pq, pd) = self.applied;
            let hz = c.exp();
            let filters = self.cur.iter_mut().chain(self.old.iter_mut().flatten());
            for f in filters {
                if c != pc {
                    f.set_cutoff(hz);
                }
                if q != pq {
                    f.set_q(q);
                }
                if d != pd {
                    f.set_drive(d);
                }
            }
            self.applied = (c, q, d);
        }
        let yl = self.cur[0].tick(l) as f64;
        let yr = self.cur[1].tick(r) as f64;
        if let Some(old) = self.old.as_mut() {
            let ol = old[0].tick(l) as f64;
            let or = old[1].tick(r) as f64;
            let f = self.fade;
            self.fade += self.fade_step;
            if self.fade >= 1.0 {
                self.old = None;
                self.fade = 1.0;
            }
            return (ol + (yl - ol) * f, or + (yr - or) * f);
        }
        (yl, yr)
    }
}

// ─────────────────────────── EQ ───────────────────────────

/// Equalizer: low cut, low shelf, two peaks, high shelf, high cut. RBJ biquads
/// in f64; gains and frequencies glide. A band at exactly 0 dB, or a cut at
/// the end of its range, is not there (bit-transparent).
#[derive(Clone)]
pub struct Equalizer {
    bands: [[Biquad; 2]; EQ_BANDS],
    p: [Band; EQ_BANDS],
    gain_s: [Smooth; EQ_BANDS],
    freq_s: [Smooth; EQ_BANDS],
    applied: [Band; EQ_BANDS],
    sr: f64,
    /// Frames until a gliding frequency is looked at again.
    wait: u32,
    gate: SilenceGate,
}

pub const EQ_BANDS: usize = 6;
/// The parameters of each band: frequency, gain, width.
pub const EQ_KEYS: [(&str, &str, &str); EQ_BANDS] =
    [("low_cut", "", ""), ("low_freq", "low_gain", ""), ("mid_freq", "mid_gain", "mid_q"), ("mid2_freq", "mid2_gain", "mid2_q"), ("hi_freq", "hi_gain", ""), ("hi_cut", "", "")];
const EQ_REST: [Band; EQ_BANDS] = [
    Band { freq: 20.0, gain: 0.0, q: 0.707 },
    Band { freq: 200.0, gain: 0.0, q: 0.7 },
    Band { freq: 1000.0, gain: 0.0, q: 0.7 },
    Band { freq: 3500.0, gain: 0.0, q: 0.7 },
    Band { freq: 6000.0, gain: 0.0, q: 0.7 },
    Band { freq: 20_000.0, gain: 0.0, q: 0.707 },
];

#[derive(Clone, Copy, PartialEq, Debug)]
struct Band {
    freq: f64,
    gain: f64,
    q: f64,
}

impl Band {
    /// Whether band `i` does anything.
    fn on(&self, i: usize) -> bool {
        match i {
            0 => self.freq > 20.0,
            5 => self.freq < 20_000.0,
            _ => self.gain != 0.0,
        }
    }

    fn set(&self, i: usize, b: &mut Biquad, sr: f64) {
        let f = self.freq.clamp(10.0, 0.45 * sr);
        match i {
            0 => b.set_highpass(f, self.q, sr),
            1 => b.set_low_shelf(f, self.gain, sr),
            4 => b.set_high_shelf(f, self.gain, sr),
            5 => b.set_lowpass(f, self.q, sr),
            _ => b.set_peak(f, self.gain, self.q.clamp(0.1, 20.0), sr),
        }
    }
}

/// What an equalizer with these parameters does to a tone of `hz`, in decibels.
pub fn eq_response_db(get: impl Fn(&str) -> f64, hz: f64, sr: f64) -> f64 {
    let mut sum = 0.0;
    for (i, (f, g, q)) in EQ_KEYS.iter().enumerate() {
        let or = |k: &str, d: f64| if k.is_empty() { d } else { get(k) };
        let band = Band { freq: get(f), gain: or(g, 0.0), q: or(q, EQ_REST[i].q) };
        if band.on(i) {
            let mut b = Biquad::default();
            band.set(i, &mut b, sr);
            sum += b.response_db(hz, sr);
        }
    }
    sum
}

impl Equalizer {
    pub fn new(params: &HashMap<String, f64>, sr: f64) -> Self {
        let sr = clamp_sr(sr);
        let mut e = Self {
            bands: Default::default(),
            p: EQ_REST,
            gain_s: [Smooth::new(20.0, sr); EQ_BANDS],
            freq_s: [Smooth::new(20.0, sr); EQ_BANDS],
            applied: [Band { freq: f64::NAN, gain: 0.0, q: 0.0 }; EQ_BANDS],
            sr,
            wait: 0,
            gate: SilenceGate::new(sr),
        };
        for (k, x) in params {
            e.set_param(k, *x);
        }
        e
    }

    pub fn set_sample_rate(&mut self, sr: f64) {
        self.sr = clamp_sr(sr);
        for s in self.gain_s.iter_mut().chain(&mut self.freq_s) {
            s.set_sample_rate(self.sr);
        }
        self.applied.iter_mut().for_each(|b| b.freq = f64::NAN);
        self.gate = SilenceGate::new(self.sr);
        self.reset();
    }

    pub fn set_param(&mut self, key: &str, val: f64) {
        if !val.is_finite() {
            return;
        }
        let key = if key == "high_gain" { "hi_gain" } else { key };
        for (b, (f, g, q)) in self.p.iter_mut().zip(EQ_KEYS) {
            match key {
                k if k == f => b.freq = val,
                k if k == g => b.gain = val.clamp(-30.0, 30.0),
                k if k == q => b.q = val,
                _ => {}
            }
        }
    }

    pub fn reset(&mut self) {
        for b in self.bands.iter_mut().flatten() {
            b.reset();
        }
        self.gate.reset();
    }

    #[inline]
    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let mut x = [sanitize(l), sanitize(r)];
        let silent_in = x[0] == 0.0 && x[1] == 0.0;
        let look = self.wait == 0;
        self.wait = if look { 15 } else { self.wait - 1 };
        for b in 0..EQ_BANDS {
            // Frequencies glide in octaves.
            let freq = self.freq_s[b].tick(self.p[b].freq.max(10.0).ln());
            let gain = self.gain_s[b].tick(self.p[b].gain);
            let was = self.applied[b];
            if gain != was.gain || was.freq.is_nan() || look && (freq.exp() / was.freq - 1.0).abs() > 1e-5 || self.p[b].q != was.q {
                let to = self.p[b].freq;
                let hz = freq.exp();
                let now = Band { freq: if (hz / to - 1.0).abs() < 1e-5 { to } else { hz }, gain, q: self.p[b].q };
                if !now.on(b) {
                    self.bands[b].iter_mut().for_each(Biquad::reset);
                }
                for q in self.bands[b].iter_mut() {
                    now.set(b, q, self.sr);
                }
                self.applied[b] = now;
            }
            if self.applied[b].on(b) {
                x[0] = self.bands[b][0].tick(x[0]);
                x[1] = self.bands[b][1].tick(x[1]);
            }
        }
        if self.gate.quiet(silent_in, x[0].abs().max(x[1].abs())) {
            for q in self.bands.iter_mut().flatten() {
                q.reset();
            }
            return (0.0, 0.0);
        }
        (x[0] as f32, x[1] as f32)
    }
}

// ─────────────────────────── Compressor wrapper ───────────────────────────

#[derive(Clone)]
pub struct Comp {
    c: Compressor,
}

impl Comp {
    pub fn new(params: &HashMap<String, f64>, sr: f64) -> Self {
        let mut c = Compressor::new(
            v(params, &["threshold"], -18.0),
            v(params, &["ratio"], 4.0),
            v(params, &["attack"], 10.0),
            v(params, &["release"], 150.0),
        );
        c.set_sample_rate(sr);
        c.knee_db = v(params, &["knee"], 6.0);
        c.makeup_db = v(params, &["makeup"], 0.0);
        c.mix = v(params, &["mix"], 1.0);
        Self { c }
    }

    pub fn set_sample_rate(&mut self, sr: f64) {
        self.c.set_sample_rate(sr);
    }

    pub fn set_param(&mut self, key: &str, val: f64) {
        if !val.is_finite() {
            return;
        }
        match key {
            "threshold" => self.c.threshold_db = val,
            "ratio" => self.c.ratio = val,
            "attack" => self.c.attack_ms = val,
            "release" => self.c.release_ms = val,
            "makeup" => self.c.makeup_db = val,
            "knee" => self.c.knee_db = val,
            "mix" => self.c.mix = val,
            _ => {}
        }
    }

    /// Current gain reduction in dB (≤ 0).
    pub fn reduction_db(&self) -> f64 {
        self.c.reduction_db
    }

    pub fn reset(&mut self) {
        self.c.reset();
    }

    #[inline]
    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        self.c.tick(l, r)
    }
}

// ─────────────────────────── Bitcrush ───────────────────────────

/// Intentionally lo-fi: quantise to `bits` (fractional values glide between
/// depths) and sample-and-hold every `downsample` samples (no anti-aliasing,
/// that is the point). `mix` is linear and smoothed.
#[derive(Clone)]
pub struct Bitcrush {
    pub bits: f64,
    pub downsample: f64,
    pub mix: f64,
    phase: f64,
    hold_l: f64,
    hold_r: f64,
    mix_s: Smooth,
}

impl Bitcrush {
    pub fn new(params: &HashMap<String, f64>) -> Self {
        Self {
            bits: v(params, &["bits"], 8.0),
            downsample: v(params, &["downsample", "rate"], 1.0),
            mix: v(params, &["mix"], 1.0),
            phase: f64::MAX,
            hold_l: 0.0,
            hold_r: 0.0,
            mix_s: Smooth::new(20.0, DEFAULT_SR),
        }
    }

    pub fn set_sample_rate(&mut self, sr: f64) {
        self.mix_s.set_sample_rate(sr);
    }

    pub fn reset(&mut self) {
        // Start "due", so the first sample is captured immediately.
        self.phase = f64::MAX;
        self.hold_l = 0.0;
        self.hold_r = 0.0;
    }

    #[inline]
    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let xl = sanitize(l);
        let xr = sanitize(r);
        let ds = param(self.downsample, 1.0, 64.0, 1.0);
        self.phase += 1.0;
        if self.phase >= ds {
            self.phase = if self.phase > 1e9 { 0.0 } else { self.phase - ds };
            let levels = 2f64.powf(param(self.bits, 1.0, 24.0, 8.0) - 1.0);
            self.hold_l = (xl * levels).round() / levels;
            self.hold_r = (xr * levels).round() / levels;
        }
        let mix = self.mix_s.tick(param(self.mix, 0.0, 1.0, 1.0));
        ((xl + (self.hold_l - xl) * mix) as f32, (xr + (self.hold_r - xr) * mix) as f32)
    }
}

// ─────────────────────────── The effect enum ───────────────────────────

pub enum Effect {
    Distortion(Distortion),
    Filter(FilterFx),
    Eq(Box<Equalizer>),
    Compressor(Comp),
    Delay(StereoDelay),
    Reverb(Reverb),
    Chorus(Chorus),
    Phaser(Phaser),
    Bitcrush(Bitcrush),
    Gate(Gate),
    DeEsser(DeEsser),
    Convolution(Box<Convolution>),
    Plugin(Box<crate::plug::Plug>),
}

impl Effect {
    /// An effect as a project has it, with the file it may need.
    pub fn build(e: &crate::engine::EffectConfig, sr: f64) -> Result<Effect, String> {
        if crate::plug::is(&e.kind) {
            return Ok(Effect::Plugin(Box::new(crate::plug::Plug::build(e, clamp_sr(sr)))));
        }
        let kind = EffectKind::from_name(&e.kind).ok_or_else(|| format!("unknown effect `{}` (one of {})", e.kind, crate::fx::EFFECT_KINDS.join(", ")))?;
        if kind == EffectKind::Convolution {
            let sr = clamp_sr(sr);
            let of = convolve::response(v(&e.params, &["space"], 0.0), e.file.as_deref(), v(&e.params, &["length"], 1.0), sr)?;
            return Ok(Effect::Convolution(Box::new(Convolution::new(of, &e.params, sr))));
        }
        Ok(Effect::new(kind, &e.params, sr))
    }

    pub fn new(kind: EffectKind, params: &HashMap<String, f64>, sr: f64) -> Effect {
        let mut e = match kind {
            EffectKind::Distortion => Effect::Distortion(Distortion::new(params, sr)),
            EffectKind::Filter => Effect::Filter(FilterFx::new(params, sr)),
            EffectKind::Eq => Effect::Eq(Box::new(Equalizer::new(params, sr))),
            EffectKind::Compressor => Effect::Compressor(Comp::new(params, sr)),
            EffectKind::Delay => {
                let mut d =
                    StereoDelay::new(v(params, &["time"], 250.0), v(params, &["feedback"], 0.4), v(params, &["mix"], 0.3));
                d.ping_pong = v(params, &["ping_pong"], 0.45);
                d.damp = v(params, &["damp", "damping"], 0.35);
                d.offset_ms = v(params, &["offset"], 0.0);
                d.mod_depth = v(params, &["mod"], 0.15);
                Effect::Delay(d)
            }
            EffectKind::Reverb => {
                let mut r =
                    Reverb::new(v(params, &["size"], 0.5), v(params, &["damping", "damp"], 0.5), v(params, &["mix"], 0.2));
                r.predelay_ms = v(params, &["predelay"], 12.0);
                r.width = v(params, &["width"], 1.0);
                r.mod_amount = v(params, &["mod"], 0.6);
                Effect::Reverb(r)
            }
            EffectKind::Chorus => {
                let mut c = Chorus::new(v(params, &["rate"], 0.6), v(params, &["depth"], 0.5), v(params, &["mix"], 0.4));
                c.spread = v(params, &["spread"], 0.6);
                Effect::Chorus(c)
            }
            EffectKind::Phaser => {
                let mut p = Phaser::new(v(params, &["rate"], 0.3), v(params, &["depth"], 0.7), v(params, &["mix"], 0.5));
                p.feedback = v(params, &["feedback"], 0.4);
                p.stages = v(params, &["stages"], 4.0).round().clamp(1.0, 6.0) as usize;
                Effect::Phaser(p)
            }
            EffectKind::Bitcrush => Effect::Bitcrush(Bitcrush::new(params)),
            EffectKind::Gate => Effect::Gate(Gate::new(params, sr)),
            EffectKind::DeEsser => Effect::DeEsser(DeEsser::new(params, sr)),
            EffectKind::Convolution => {
                let sr = clamp_sr(sr);
                let space = v(params, &["space"], 0.0).min(convolve::FILE - 1.0);
                let of = convolve::response(space, None, v(params, &["length"], 1.0), sr).expect("a made response needs no file");
                Effect::Convolution(Box::new(Convolution::new(of, params, sr)))
            }
        };
        e.set_sample_rate(sr);
        e
    }

    pub fn kind_name(&self) -> &'static str {
        match self {
            Effect::Distortion(_) => "distortion",
            Effect::Filter(_) => "filter",
            Effect::Eq(_) => "eq",
            Effect::Compressor(_) => "compressor",
            Effect::Delay(_) => "delay",
            Effect::Reverb(_) => "reverb",
            Effect::Chorus(_) => "chorus",
            Effect::Phaser(_) => "phaser",
            Effect::Bitcrush(_) => "bitcrush",
            Effect::Gate(_) => "gate",
            Effect::DeEsser(_) => "deesser",
            Effect::Convolution(_) => "convolution",
            Effect::Plugin(_) => "plugin",
        }
    }

    /// Re-derive all coefficients and buffers for a new rate (clears state).
    pub fn set_sample_rate(&mut self, sr: f64) {
        match self {
            Effect::Distortion(d) => d.set_sample_rate(sr),
            Effect::Filter(f) => f.set_sample_rate(sr),
            Effect::Eq(e) => e.set_sample_rate(sr),
            Effect::Compressor(c) => c.set_sample_rate(sr),
            Effect::Delay(d) => d.set_sample_rate(sr),
            Effect::Reverb(r) => r.set_sample_rate(sr),
            Effect::Chorus(c) => c.set_sample_rate(sr),
            Effect::Phaser(p) => p.set_sample_rate(sr),
            Effect::Bitcrush(b) => b.set_sample_rate(sr),
            Effect::Gate(g) => g.set_sample_rate(sr),
            Effect::DeEsser(d) => d.set_sample_rate(sr),
            // Made for one rate.
            Effect::Convolution(_) | Effect::Plugin(_) => {}
        }
    }

    pub fn set_param(&mut self, key: &str, val: f64) {
        if !val.is_finite() {
            return;
        }
        match self {
            Effect::Distortion(d) => match key {
                "mode" => d.mode = val,
                "drive" => d.drive = val,
                "mix" => d.mix = val,
                "out" => d.out = val,
                "tone" => d.tone = val,
                _ => {}
            },
            Effect::Filter(f) => f.set_param(key, val),
            Effect::Eq(e) => e.set_param(key, val),
            Effect::Plugin(p) => p.set_param(key, val),
            Effect::Compressor(c) => c.set_param(key, val),
            Effect::Delay(d) => match key {
                "time" | "delay_time" => d.time_ms = val,
                "feedback" => d.feedback = val,
                "mix" => d.mix = val,
                "ping_pong" => d.ping_pong = val,
                "damp" | "damping" => d.damp = val,
                "offset" => d.offset_ms = val,
                "mod" => d.mod_depth = val,
                _ => {}
            },
            Effect::Reverb(r) => match key {
                "size" => r.size = val,
                "damping" | "damp" => r.damping = val,
                "mix" => r.mix = val,
                "predelay" => r.predelay_ms = val,
                "width" => r.width = val,
                "mod" => r.mod_amount = val,
                _ => {}
            },
            Effect::Chorus(c) => match key {
                "rate" => c.rate = val,
                "depth" => c.depth = val,
                "mix" => c.mix = val,
                "spread" => c.spread = val,
                _ => {}
            },
            Effect::Phaser(p) => match key {
                "rate" => p.rate = val,
                "depth" => p.depth = val,
                "mix" => p.mix = val,
                "feedback" => p.feedback = val,
                "stages" => p.stages = val.round().clamp(1.0, 6.0) as usize,
                _ => {}
            },
            Effect::Bitcrush(b) => match key {
                "bits" => b.bits = val,
                "downsample" | "rate" => b.downsample = val,
                "mix" => b.mix = val,
                _ => {}
            },
            Effect::Gate(g) => match key {
                "threshold" => g.threshold = val,
                "range" => g.range = val,
                "attack" => g.attack = val,
                "hold" => g.hold = val,
                "release" => g.release = val,
                _ => {}
            },
            Effect::DeEsser(d) => match key {
                "freq" => d.freq = val,
                "threshold" => d.threshold = val,
                "range" => d.range = val,
                _ => {}
            },
            Effect::Convolution(c) => match key {
                "mix" => c.mix = val,
                "predelay" => c.predelay_ms = val,
                "width" => c.width = val,
                "low_cut" => c.low_cut = val,
                "hi_cut" => c.hi_cut = val,
                _ => {}
            },
        }
    }

    /// How long the effect keeps producing output after its input stops.
    pub fn tail_seconds(&self) -> f64 {
        match self {
            Effect::Delay(d) => d.tail_seconds(),
            Effect::Reverb(r) => (r.rt60() * 1.2 + param(r.predelay_ms, 0.0, 500.0, 0.0) * 0.001).min(30.0),
            Effect::Filter(f) => f.tail_seconds(),
            Effect::Phaser(_) => 0.1,
            Effect::Convolution(c) => c.tail_seconds(),
            // It may be a reverb: nobody knows from here.
            Effect::Plugin(_) => 4.0,
            _ => 0.05,
        }
    }

    /// Samples of delay the effect adds (only look-ahead processors report
    /// any; the oversampler's few samples of phase are not counted).
    pub fn latency_frames(&self) -> usize {
        0
    }

    pub fn reset(&mut self) {
        match self {
            Effect::Distortion(d) => d.reset(),
            Effect::Filter(f) => f.reset(),
            Effect::Eq(e) => e.reset(),
            Effect::Compressor(c) => c.reset(),
            Effect::Delay(d) => d.reset(),
            Effect::Reverb(r) => r.reset(),
            Effect::Chorus(c) => c.reset(),
            Effect::Phaser(p) => p.reset(),
            Effect::Bitcrush(b) => b.reset(),
            Effect::Gate(g) => g.reset(),
            Effect::DeEsser(d) => d.reset(),
            Effect::Convolution(c) => c.reset(),
            Effect::Plugin(p) => p.reset(),
        }
    }

    /// A block in place.
    pub fn process(&mut self, l: &mut [f32], r: &mut [f32]) {
        fn each(l: &mut [f32], r: &mut [f32], mut f: impl FnMut(f32, f32) -> (f32, f32)) {
            for (x, y) in l.iter_mut().zip(r.iter_mut()) {
                (*x, *y) = f(*x, *y);
            }
        }
        match self {
            Effect::Distortion(d) => each(l, r, |x, y| d.tick(x, y)),
            Effect::Filter(f) => each(l, r, |x, y| f.tick(x, y)),
            Effect::Eq(e) => each(l, r, |x, y| e.tick(x, y)),
            Effect::Plugin(p) => p.process(l, r, None),
            Effect::Compressor(c) => each(l, r, |x, y| c.tick(x, y)),
            Effect::Delay(d) => each(l, r, |x, y| d.tick(x, y)),
            Effect::Reverb(rv) => rv.process(l, r),
            Effect::Chorus(c) => each(l, r, |x, y| c.tick(x, y)),
            Effect::Phaser(p) => each(l, r, |x, y| p.tick(x, y)),
            Effect::Bitcrush(b) => each(l, r, |x, y| b.tick(x, y)),
            Effect::Gate(g) => each(l, r, |x, y| g.tick_keyed(x, y, x, y)),
            Effect::DeEsser(d) => each(l, r, |x, y| d.tick(x, y)),
            Effect::Convolution(c) => each(l, r, |x, y| c.tick(x, y)),
        }
    }

    /// [`Effect::process`] following another sound of the same length; an
    /// effect that does not listen runs as usual.
    pub fn process_keyed(&mut self, l: &mut [f32], r: &mut [f32], kl: &[f32], kr: &[f32]) {
        let all = l.iter_mut().zip(r.iter_mut()).zip(kl.iter().zip(kr));
        match self {
            Effect::Compressor(c) => all.for_each(|((x, y), (kl, kr))| (*x, *y) = c.c.tick_keyed(*x, *y, *kl, *kr)),
            Effect::Gate(g) => all.for_each(|((x, y), (kl, kr))| (*x, *y) = g.tick_keyed(*x, *y, *kl, *kr)),
            Effect::Plugin(p) => p.process(l, r, Some((kl, kr))),
            _ => self.process(l, r),
        }
    }

    #[inline]
    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        match self {
            Effect::Distortion(d) => d.tick(l, r),
            Effect::Filter(f) => f.tick(l, r),
            Effect::Eq(e) => e.tick(l, r),
            Effect::Compressor(c) => c.tick(l, r),
            Effect::Delay(d) => d.tick(l, r),
            Effect::Reverb(rv) => rv.tick(l, r),
            Effect::Chorus(c) => c.tick(l, r),
            Effect::Phaser(p) => p.tick(l, r),
            Effect::Bitcrush(b) => b.tick(l, r),
            Effect::Gate(g) => g.tick_keyed(l, r, l, r),
            Effect::DeEsser(d) => d.tick(l, r),
            Effect::Convolution(c) => c.tick(l, r),
            // Never on a voice, where sound goes frame by frame.
            Effect::Plugin(_) => (l, r),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(kv: &[(&str, f64)]) -> HashMap<String, f64> {
        kv.iter().map(|(k, v)| (k.to_string(), *v)).collect()
    }

    fn sine(i: usize, hz: f64, sr: f64, amp: f64) -> f32 {
        ((TAU * hz * i as f64 / sr).sin() * amp) as f32
    }

    fn rms(x: &[f64]) -> f64 {
        (x.iter().map(|v| v * v).sum::<f64>() / x.len() as f64).sqrt()
    }

    /// Amplitude of the `hz` component (single-bin DFT).
    fn tone_amp(x: &[f64], hz: f64, sr: f64) -> f64 {
        let (mut re, mut im) = (0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let p = TAU * hz * i as f64 / sr;
            re += v * p.cos();
            im += v * p.sin();
        }
        2.0 * (re * re + im * im).sqrt() / x.len() as f64
    }

    #[test]
    fn oversampler_passband_and_image_rejection() {
        for factor in [2, 4, 8] {
            let mut os = Oversampler::new(factor);
            let sr = 48000.0;
            // In-band tone survives up/down with unity gain.
            let mut out = Vec::new();
            for i in 0..9600 {
                let mut b = [0.0; 8];
                os.up(sine(i, 1000.0, sr, 0.5) as f64, &mut b);
                out.push(os.down(&b));
            }
            let a = tone_amp(&out[4800..], 1000.0, sr);
            assert!((a / 0.5 - 1.0).abs() < 1e-3, "factor {factor}: {a}");
            // Upsampling must not leave images: energy above the base Nyquist.
            let mut up = Vec::new();
            for i in 0..4800 {
                let mut b = [0.0; 8];
                os.up(sine(i, 5000.0, sr, 0.5) as f64, &mut b);
                up.extend_from_slice(&b[..factor]);
            }
            let osr = sr * factor as f64;
            let image = tone_amp(&up[up.len() / 2..], sr - 5000.0, osr);
            assert!(image < 0.5 * 1e-4, "factor {factor}: image {image}");
        }
        // Decimation rejects content just above the base Nyquist (stage 1 band).
        let mut os = Oversampler::new(2);
        let sr = 48000.0;
        let mut out = Vec::new();
        for i in 0..4800 {
            let b0 = sine(2 * i, 27000.0, 2.0 * sr, 0.5) as f64;
            let b1 = sine(2 * i + 1, 27000.0, 2.0 * sr, 0.5) as f64;
            let b = [b0, b1, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
            out.push(os.down(&b));
        }
        let alias = tone_amp(&out[2400..], sr - 27000.0, sr);
        assert!(alias < 0.5 * 1e-4, "alias {alias}");
    }

    #[test]
    fn distortion_is_transparent_at_mix_zero_and_low_drive() {
        let sr = 44100.0;
        for (drive, mix) in [(1.0, 0.0), (0.25, 1.0)] {
            let mut d = Distortion::new(&params(&[("drive", drive), ("mix", mix), ("tone", 20000.0)]), sr);
            let mut out = Vec::new();
            let mut inp = Vec::new();
            for i in 0..8820 {
                let x = sine(i, 440.0, sr, 0.25);
                let (l, r) = d.tick(x, x);
                assert_eq!(l, r);
                out.push(l as f64);
                inp.push(x as f64);
            }
            let g = tone_amp(&out[4410..], 440.0, sr) / 0.25;
            assert!((g - 1.0).abs() < 0.02, "drive {drive} mix {mix}: gain {g}");
            // Harmonic content stays tiny.
            let h3 = tone_amp(&out[4410..], 1320.0, sr);
            assert!(h3 < 0.25 * 0.01, "h3 {h3}");
        }
    }

    #[test]
    fn distortion_compensates_level_and_stays_finite() {
        let sr = 48000.0;
        for mode in 0..5 {
            let mut levels = Vec::new();
            for drive in [1.0, 4.0, 16.0] {
                let mut d = Distortion::new(&params(&[("mode", mode as f64), ("drive", drive), ("mix", 1.0)]), sr);
                let mut out = Vec::new();
                for i in 0..9600 {
                    let (l, _) = d.tick(sine(i, 220.0, sr, 0.25), 0.0);
                    assert!(l.is_finite());
                    out.push(l as f64);
                }
                levels.push(rms(&out[4800..]));
            }
            let spread = levels.iter().cloned().fold(0.0, f64::max) / levels.iter().cloned().fold(9.0, f64::min);
            assert!(spread < 1.5, "mode {mode}: levels {levels:?}");
            // Mode change mid-stream stays bounded.
        }
        let mut d = Distortion::new(&params(&[("drive", 8.0), ("mix", 1.0)]), sr);
        let mut prev = 0.0f32;
        let mut step = 0.0f32;
        for i in 0..9600 {
            if i == 4800 {
                d.mode = 2.0;
                d.drive = 2.0;
            }
            let (l, _) = d.tick(sine(i, 110.0, sr, 0.25), 0.0);
            if i > 100 {
                step = step.max((l - prev).abs());
            }
            prev = l;
        }
        assert!(step < 0.2, "mode switch step {step}");
        for _ in 0..96000 {
            d.tick(0.0, 0.0);
        }
        assert_eq!(d.tick(0.0, 0.0), (0.0, 0.0));
    }

    #[test]
    fn eq_is_bit_transparent_flat_and_boosts_when_asked() {
        let sr = 48000.0;
        let mut e = Equalizer::new(&HashMap::new(), sr);
        for i in 0..1000 {
            let x = sine(i, 300.0, sr, 0.5);
            assert_eq!(e.tick(x, -x), (x, -x));
        }
        e.set_param("mid_gain", 12.0);
        let mut out = Vec::new();
        for i in 0..9600 {
            out.push(e.tick(sine(i, 1000.0, sr, 0.1), 0.0).0 as f64);
        }
        let g = 20.0 * (tone_amp(&out[4800..], 1000.0, sr) / 0.1).log10();
        assert!((g - 12.0).abs() < 0.3, "peak gain {g}");
        e.set_param("mid_gain", 0.0);
        e.set_param("low_gain", -12.0);
        let mut out = Vec::new();
        for i in 0..19200 {
            out.push(e.tick(sine(i, 40.0, sr, 0.1), 0.0).0 as f64);
        }
        let g = 20.0 * (tone_amp(&out[9600..], 40.0, sr) / 0.1).log10();
        assert!((g + 12.0).abs() < 0.6, "shelf gain {g}");
    }

    #[test]
    fn the_curve_of_the_eq_is_what_it_does() {
        let sr = 48_000.0;
        let set: &[(&str, f64)] = &[("low_cut", 60.0), ("low_gain", 4.0), ("low_freq", 150.0), ("mid_gain", -9.0), ("mid_freq", 700.0), ("mid_q", 2.0), ("mid2_gain", 6.0), ("hi_gain", -3.0), ("hi_cut", 12_000.0)];
        let p = params(set);
        let rest = |k: &str| crate::fx::param_defs("eq").iter().find(|d| d.key == k).unwrap().default;
        for hz in [40.0, 150.0, 700.0, 3500.0, 9000.0] {
            let mut e = Effect::new(EffectKind::Eq, &p, sr);
            let out: Vec<f64> = (0..48_000).map(|i| e.tick(sine(i, hz, sr, 0.1), 0.0).0 as f64).collect();
            let got = 20.0 * (tone_amp(&out[24_000..], hz, sr) / 0.1).log10();
            let said = eq_response_db(|k| p.get(k).copied().unwrap_or_else(|| rest(k)), hz, sr);
            assert!((got - said).abs() < 0.1, "{hz}: {got} for {said}");
        }
    }

    #[test]
    fn every_effect_is_finite_and_silent_after_its_tail() {
        let kinds = ["distortion", "filter", "eq", "compressor", "delay", "reverb", "chorus", "phaser", "bitcrush", "gate", "deesser", "convolution"];
        for sr in [8000.0, 44100.0, 96000.0] {
            for k in kinds {
                let kind = EffectKind::from_name(k).unwrap();
                let mut p = HashMap::new();
                p.insert("feedback".to_string(), 0.9);
                p.insert("mix".to_string(), 0.5);
                p.insert("size".to_string(), 0.2);
                p.insert("low_gain".to_string(), 6.0);
                let mut e = Effect::new(kind, &p, sr);
                assert_eq!(e.kind_name(), kind.name());
                assert_eq!(e.latency_frames(), 0);
                for _ in 0..64 {
                    assert_eq!(e.tick(0.0, 0.0), (0.0, 0.0), "{k}: silence in");
                }
                let n = (sr * 0.1) as usize;
                for i in 0..n {
                    let x = if i == 0 { 1.0 } else { sine(i, 330.0, sr, 0.7) };
                    let (l, r) = e.tick(x, x * 0.5);
                    assert!(l.is_finite() && r.is_finite(), "{k}");
                }
                e.set_param("mix", 0.8);
                assert!(e.tail_seconds() > 0.0);
                let tail = ((e.tail_seconds() * 3.0 + 0.5) * sr) as usize;
                for _ in 0..tail {
                    let (l, r) = e.tick(0.0, 0.0);
                    assert!(l.is_finite() && r.is_finite(), "{k}");
                }
                for _ in 0..16 {
                    assert_eq!(e.tick(0.0, 0.0), (0.0, 0.0), "{k} at {sr}: not silent after tail");
                }
                // NaN input never poisons the state.
                e.tick(f32::NAN, f32::INFINITY);
                let (l, r) = e.tick(0.1, 0.1);
                assert!(l.is_finite() && r.is_finite(), "{k}");
            }
        }
    }

    #[test]
    fn delay_tail_and_bitcrush() {
        let p = params(&[("time", 500.0), ("feedback", 0.5)]);
        let e = Effect::new(EffectKind::Delay, &p, 44100.0);
        let t = e.tail_seconds();
        assert!((t - (0.5 + 0.5 * (1e-4f64.ln() / 0.5f64.ln()))).abs() < 1e-9);
        let mut b = Bitcrush::new(&params(&[("bits", 2.0), ("downsample", 4.0), ("mix", 1.0)]));
        b.reset();
        let outs: Vec<f32> = (0..8).map(|i| b.tick(0.3 + i as f32 * 0.01, 0.0).0).collect();
        assert!(outs[..4].iter().all(|&o| o == outs[0]));
        assert_eq!(outs[0], 0.5);
    }
}
