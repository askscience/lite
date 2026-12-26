//! A place's sound: convolution with its impulse response, with no delay.
//!
//! The first 64 frames of the response are applied sample by sample, the next
//! ones up to 1024 in blocks of 64, then up to 4096 in blocks of 512 and the
//! rest in blocks of 2048. The work of a large block is spread over the small
//! ones it lasts: no block costs much more than another. Left and right go through one transform, as the two halves of a
//! complex number.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

use super::delay::{clamp_sr, param, sanitize, Smooth};
use super::fx::Biquad;

/// The places made here; after them, a file of the user's.
pub const SPACES: &[&str] = &["Room", "Hall", "Cathedral", "Plate", "File"];
pub const FILE: f64 = 4.0;
/// The longest response (seconds).
const LONGEST: f64 = 10.0;

const HEAD: usize = 64;
/// The sizes of the blocks after the first. Each begins at twice its size: one
/// block to fill, one to be worked on.
const SIZES: [usize; 2] = [512, 2048];

/// A complex signal as two rows, so that the products are done four at once.
#[derive(Clone, Default)]
struct Rows {
    re: Vec<f32>,
    im: Vec<f32>,
}

impl Rows {
    fn new(n: usize) -> Rows {
        Rows { re: vec![0.0; n], im: vec![0.0; n] }
    }

    fn clear(&mut self) {
        self.re.fill(0.0);
        self.im.fill(0.0);
    }

    /// Adds `a * b`.
    fn add(&mut self, a: (&[f32], &[f32]), b: &Rows) {
        let n = self.re.len();
        let (re, im) = (&mut self.re[..n], &mut self.im[..n]);
        let (ar, ai, br, bi) = (&a.0[..n], &a.1[..n], &b.re[..n], &b.im[..n]);
        for k in 0..n {
            re[k] += ar[k] * br[k] - ai[k] * bi[k];
            im[k] += ar[k] * bi[k] + ai[k] * br[k];
        }
    }
}

/// A response, ready to be applied.
pub struct Response {
    /// The first frames, backwards.
    head: [Vec<f32>; 2],
    small: Vec<[Rows; 2]>,
    /// One row of parts for each of [`SIZES`].
    large: [Vec<[Rows; 2]>; 2],
    pub frames: usize,
}

fn part(plan: &Arc<dyn Fft<f32>>, h: &[Vec<f32>; 2], from: usize, size: usize) -> [Rows; 2] {
    let n = size * 2;
    let side = |c: &[f32]| {
        let mut b = vec![Complex32::default(); n];
        for (x, v) in b.iter_mut().zip(c.iter().skip(from).take(size)) {
            x.re = *v / n as f32;
        }
        plan.process(&mut b);
        b
    };
    let (l, r) = (side(&h[0]), side(&h[1]));
    // What each half of the pair gives: the sound itself and its mirror.
    let rows = |f: &dyn Fn(usize) -> Complex32| {
        let v: Vec<Complex32> = (0..n).map(f).collect();
        Rows { re: v.iter().map(|c| c.re).collect(), im: v.iter().map(|c| c.im).collect() }
    };
    [rows(&|k| (l[k] + r[k]) * 0.5), rows(&|k| (l[k] - r[k]) * 0.5)]
}

impl Response {
    pub fn new(mut h: [Vec<f32>; 2]) -> Response {
        let frames = h[0].len().max(h[1].len()).max(1);
        // As loud as what goes in.
        let power: f64 = h.iter().flatten().map(|v| (*v as f64).powi(2)).sum::<f64>() / 2.0;
        let gain = if power > 0.0 { (1.0 / power.sqrt()) as f32 } else { 0.0 };
        for c in &mut h {
            c.resize(frames, 0.0);
            c.iter_mut().for_each(|v| *v *= gain);
        }
        let mut planner = FftPlanner::new();
        let mut parts = |from: usize, to: usize, size: usize| {
            let plan = planner.plan_fft_forward(size * 2);
            (from..to.min(frames)).step_by(size).map(|at| part(&plan, &h, at, size)).collect()
        };
        let (small, large) = (parts(HEAD, SIZES[0] * 2, HEAD), [parts(SIZES[0] * 2, SIZES[1] * 2, SIZES[0]), parts(SIZES[1] * 2, usize::MAX, SIZES[1])]);
        let head = [0, 1].map(|c| (0..HEAD).rev().map(|i| h[c].get(i).copied().unwrap_or(0.0)).collect());
        Response { head, small, large, frames }
    }
}

/// Blocks of one size: what came in lately, transformed, and what comes of it.
struct Stage {
    size: usize,
    forward: Arc<dyn Fft<f32>>,
    back: Arc<dyn Fft<f32>>,
    /// The last blocks in, with their mirrors; `at`: the newest.
    past: Vec<[Rows; 2]>,
    at: usize,
    sum: Rows,
    buf: Vec<Complex32>,
    scratch: Vec<Complex32>,
}

impl Stage {
    fn new(size: usize, parts: usize) -> Stage {
        let mut planner = FftPlanner::new();
        let (forward, back) = (planner.plan_fft_forward(size * 2), planner.plan_fft_inverse(size * 2));
        let scratch = vec![Complex32::default(); forward.get_inplace_scratch_len().max(back.get_inplace_scratch_len())];
        let two = || [Rows::new(size * 2), Rows::new(size * 2)];
        Stage { size, forward, back, past: (0..parts).map(|_| two()).collect(), at: 0, sum: Rows::new(size * 2), buf: vec![Complex32::default(); size * 2], scratch }
    }

    fn clear(&mut self) {
        self.past.iter_mut().flatten().for_each(Rows::clear);
        self.sum.clear();
    }

    /// The last two blocks that came in.
    fn take(&mut self, input: impl Iterator<Item = (f32, f32)>) {
        for (b, (l, r)) in self.buf.iter_mut().zip(input) {
            *b = Complex32::new(l, r);
        }
        self.forward.process_with_scratch(&mut self.buf, &mut self.scratch);
        self.at = (self.at + self.past.len() - 1) % self.past.len();
        let [a, m] = &mut self.past[self.at];
        let n = self.size * 2;
        for k in 0..n {
            let (x, y) = (self.buf[k], self.buf[(n - k) % n]);
            (a.re[k], a.im[k], m.re[k], m.im[k]) = (x.re, x.im, y.re, -y.im);
        }
        self.sum.clear();
    }

    fn work(&mut self, parts: &[[Rows; 2]], which: std::ops::Range<usize>) {
        for i in which {
            let [a, m] = &self.past[(self.at + i) % self.past.len()];
            self.sum.add((&a.re, &a.im), &parts[i][0]);
            self.sum.add((&m.re, &m.im), &parts[i][1]);
        }
    }

    fn give(&mut self, out: &mut [(f32, f32)]) {
        for (b, (re, im)) in self.buf.iter_mut().zip(self.sum.re.iter().zip(&self.sum.im)) {
            *b = Complex32::new(*re, *im);
        }
        self.back.process_with_scratch(&mut self.buf, &mut self.scratch);
        for (o, b) in out.iter_mut().zip(&self.buf[self.size..]) {
            *o = (b.re, b.im);
        }
    }
}

/// Large blocks: the one that filled is worked on while the next one fills.
struct Large {
    stage: Stage,
    /// What they give now, and are making.
    now: Vec<(f32, f32)>,
    next: Vec<(f32, f32)>,
    /// Which small block of the large one this is.
    turn: usize,
}

struct Engine {
    of: Arc<Response>,
    /// What came in, twice over: any stretch of it is in one piece.
    past: [Vec<f32>; 2],
    at: usize,
    small: Stage,
    near: [(f32, f32); HEAD],
    large: [Large; 2],
}

const PAST: usize = 2 * SIZES[1];

impl Engine {
    fn new(of: Arc<Response>) -> Engine {
        let large = [0, 1].map(|i| {
            // Nothing for it to do: nothing kept for it.
            let (n, parts) = (SIZES[i], of.large[i].len());
            let size = if parts > 0 { n } else { 1 };
            Large { stage: Stage::new(size, parts.max(1)), now: vec![(0.0, 0.0); n], next: vec![(0.0, 0.0); n], turn: 0 }
        });
        Engine { small: Stage::new(HEAD, of.small.len().max(1)), of, past: [vec![0.0; PAST * 2], vec![0.0; PAST * 2]], at: 0, near: [(0.0, 0.0); HEAD], large }
    }

    fn clear(&mut self) {
        self.past.iter_mut().for_each(|p| p.fill(0.0));
        self.small.clear();
        self.near.fill((0.0, 0.0));
        for l in &mut self.large {
            l.stage.clear();
            l.now.fill((0.0, 0.0));
            l.next.fill((0.0, 0.0));
            l.turn = 0;
        }
        self.at = 0;
    }

    #[inline]
    fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        for (p, v) in self.past.iter_mut().zip([l, r]) {
            p[self.at] = v;
            p[self.at + PAST] = v;
        }
        let end = self.at + PAST + 1;
        let near = |c: usize| {
            let (x, h) = (&self.past[c][end - HEAD..end], &self.of.head[c][..HEAD]);
            let mut sum = [0.0f32; 4];
            for (x, h) in x.chunks_exact(4).zip(h.chunks_exact(4)) {
                for i in 0..4 {
                    sum[i] += x[i] * h[i];
                }
            }
            sum.iter().sum::<f32>()
        };
        let i = self.at % HEAD;
        let mut out = self.near[i];
        for l in &self.large {
            let v = l.now[l.turn * HEAD + i];
            out = (out.0 + v.0, out.1 + v.1);
        }
        let out = (out.0 + near(0), out.1 + near(1));
        self.at = (self.at + 1) % PAST;
        if i == HEAD - 1 {
            self.block();
        }
        out
    }

    /// The last `n` frames in, oldest first.
    fn last(past: &[Vec<f32>; 2], at: usize, n: usize) -> impl Iterator<Item = (f32, f32)> + '_ {
        let from = at + PAST - n;
        past[0][from..from + n].iter().copied().zip(past[1][from..from + n].iter().copied())
    }

    /// Another 64 frames came in.
    fn block(&mut self) {
        if !self.of.small.is_empty() {
            self.small.take(Engine::last(&self.past, self.at, HEAD * 2));
            self.small.work(&self.of.small, 0..self.of.small.len());
            self.small.give(&mut self.near);
        }
        for ((l, parts), size) in self.large.iter_mut().zip(&self.of.large).zip(SIZES) {
            let (n, turns) = (parts.len(), size / HEAD);
            if n == 0 {
                continue;
            }
            l.turn = (l.turn + 1) % turns;
            if l.turn == 0 {
                std::mem::swap(&mut l.now, &mut l.next);
                l.stage.take(Engine::last(&self.past, self.at, size * 2));
            } else if l.turn == turns - 1 {
                l.stage.give(&mut l.next);
            }
            // The transforms have the first and the last turn to themselves.
            let share = |t: usize| n * t.min(turns - 2) / (turns - 2);
            if (1..turns - 1).contains(&l.turn) {
                l.stage.work(parts, share(l.turn - 1)..share(l.turn));
            }
        }
    }
}

/* ── the responses ──────────────────────────────────────────── */

/// A place that does not exist: seconds until it is gone, how bright it starts
/// and ends (Hz), its first reflections (ms), how long it takes to fill (ms).
struct Place {
    seconds: f64,
    bright: (f64, f64),
    walls: &'static [f64],
    fill: f64,
}

const PLACES: [Place; 4] = [
    Place { seconds: 0.55, bright: (9000.0, 2500.0), walls: &[3.1, 5.3, 7.9, 11.4, 14.2, 19.7], fill: 4.0 },
    Place { seconds: 2.4, bright: (7500.0, 1400.0), walls: &[13.7, 21.1, 29.3, 38.9, 47.3, 61.0], fill: 45.0 },
    Place { seconds: 5.8, bright: (5200.0, 700.0), walls: &[31.0, 46.7, 63.1, 88.3], fill: 130.0 },
    Place { seconds: 1.7, bright: (14_000.0, 5000.0), walls: &[], fill: 0.5 },
];

fn place(p: &Place, sr: f64) -> [Vec<f32>; 2] {
    let n = (p.seconds * sr) as usize;
    [1u64, 2].map(|side| {
        let mut seed = 0x9E37_79B9_7F4A_7C15u64.wrapping_mul(side);
        let mut noise = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 40) as f64 / (1u64 << 23) as f64 - 1.0
        };
        let mut low = [0.0f64; 2];
        let mut out: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f64 / n as f64;
                // The air takes the top away first.
                let hz = p.bright.0 * (p.bright.1 / p.bright.0).powf((t * 1.6).min(1.0));
                let a = 1.0 - (-std::f64::consts::TAU * hz / sr).exp();
                low[0] += a * (noise() - low[0]);
                low[1] += a * (low[0] - low[1]);
                let fill = 1.0 - (-(i as f64) / (p.fill * 0.001 * sr)).exp();
                // As loud at every brightness.
                (low[1] / a.sqrt() * fill * (-6.9 * t).exp() * (1.0 - t)) as f32
            })
            .collect();
        for (k, ms) in p.walls.iter().enumerate() {
            // Not at the same time from the two sides.
            let ms = ms * if side == 1 { 1.0 } else { 1.0 + 0.07 * (k as f64 + 1.0).sin() };
            if let Some(x) = out.get_mut((ms * 0.001 * sr) as usize) {
                *x += (3.0 * 0.82f64.powi(k as i32)) as f32 * if k % 2 == 0 { 1.0 } else { -1.0 };
            }
        }
        out
    })
}

type Known = Vec<(String, Arc<Response>)>;

/// The response of a place, or of a file, for `length` of its time (cached).
pub fn response(space: f64, file: Option<&str>, length: f64, sr: f64) -> Result<Arc<Response>, String> {
    static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();
    let known = || KNOWN.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let space = space.round().clamp(0.0, FILE);
    // No file yet: a room.
    let file = file.filter(|f| space == FILE && !f.is_empty());
    let key = format!("{space}|{length:.2}|{sr}|{}", file.map(super::sample::file_identity).unwrap_or_default());
    if let Some((_, r)) = known().iter().find(|k| k.0 == key) {
        return Ok(r.clone());
    }
    let mut h = match file {
        Some(f) => {
            let d = crate::audio::load_at(&super::sample::path_of(f)?, sr.round() as u32)?;
            let of = |c: usize| d.channels.get(c).unwrap_or(&d.channels[0]).iter().take((LONGEST * sr) as usize).copied().collect::<Vec<f32>>();
            [of(0), of(1)]
        }
        None => place(PLACES.get(space as usize).unwrap_or(&PLACES[0]), sr),
    };
    // Shorter: it fades sooner, it is not cut.
    let length = length.clamp(0.05, 1.0);
    let keep = (h[0].len() as f64 * length) as usize;
    if length < 1.0 {
        for c in &mut h {
            c.truncate(keep.max(1));
            let n = c.len() as f32;
            c.iter_mut().enumerate().for_each(|(i, v)| *v *= (1.0 - i as f32 / n).powi(2));
        }
    }
    let r = Arc::new(Response::new(h));
    let mut k = known();
    if k.len() >= 8 {
        k.remove(0);
    }
    k.push((key, r.clone()));
    Ok(r)
}

/* ── the effect ─────────────────────────────────────────────── */

pub struct Convolution {
    pub mix: f64,
    pub predelay_ms: f64,
    pub width: f64,
    pub low_cut: f64,
    pub hi_cut: f64,
    engine: Engine,
    wait: Vec<(f32, f32)>,
    at: usize,
    cuts: [[Biquad; 2]; 2],
    applied: (f64, f64),
    mix_s: Smooth,
    width_s: Smooth,
    quiet: usize,
    sr: f64,
}

impl Convolution {
    pub fn new(of: Arc<Response>, params: &HashMap<String, f64>, sr: f64) -> Convolution {
        let sr = clamp_sr(sr);
        let get = |k: &str, d: f64| params.get(k).copied().filter(|v| v.is_finite()).unwrap_or(d);
        Convolution {
            mix: get("mix", 0.25),
            predelay_ms: get("predelay", 0.0),
            width: get("width", 1.0),
            low_cut: get("low_cut", 20.0),
            hi_cut: get("hi_cut", 20_000.0),
            engine: Engine::new(of),
            wait: vec![(0.0, 0.0); (0.26 * sr) as usize],
            at: 0,
            cuts: Default::default(),
            applied: (f64::NAN, f64::NAN),
            mix_s: Smooth::new(20.0, sr),
            width_s: Smooth::new(20.0, sr),
            quiet: usize::MAX,
            sr,
        }
    }

    pub fn tail_seconds(&self) -> f64 {
        self.engine.of.frames as f64 / self.sr + param(self.predelay_ms, 0.0, 250.0, 0.0) * 0.001 + 0.1
    }

    pub fn reset(&mut self) {
        self.engine.clear();
        self.wait.fill((0.0, 0.0));
        self.cuts.iter_mut().flatten().for_each(Biquad::reset);
        self.quiet = usize::MAX;
    }

    #[inline]
    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (xl, xr) = (sanitize(l) as f32, sanitize(r) as f32);
        let mix = self.mix_s.tick(param(self.mix, 0.0, 1.0, 0.25)) as f32;
        let width = self.width_s.tick(param(self.width, 0.0, 2.0, 1.0)) as f32;
        if xl != 0.0 || xr != 0.0 {
            self.quiet = 0;
        } else if self.quiet as f64 > self.tail_seconds() * self.sr {
            // Nothing left of it: nothing to do.
            if self.quiet != usize::MAX {
                self.reset();
            }
            return (0.0, 0.0);
        } else {
            self.quiet += 1;
        }
        let n = self.wait.len();
        self.wait[self.at] = (xl, xr);
        let back = (param(self.predelay_ms, 0.0, 250.0, 0.0) * 0.001 * self.sr) as usize;
        let (dl, dr) = self.wait[(self.at + n - back.min(n - 1)) % n];
        self.at = (self.at + 1) % n;
        let (mut a, mut b) = self.engine.tick(dl, dr);
        let cuts = (param(self.low_cut, 20.0, 2000.0, 20.0), param(self.hi_cut, 500.0, 20_000.0, 20_000.0));
        if cuts != self.applied {
            for i in 0..2 {
                self.cuts[0][i].set_highpass(cuts.0, 0.707, self.sr);
                self.cuts[1][i].set_lowpass(cuts.1, 0.707, self.sr);
            }
            self.applied = cuts;
        }
        for (i, on) in [cuts.0 > 20.0, cuts.1 < 20_000.0].into_iter().enumerate() {
            if on {
                a = self.cuts[i][0].tick(a as f64) as f32;
                b = self.cuts[i][1].tick(b as f64) as f32;
            }
        }
        let (mid, side) = ((a + b) * 0.5, (a - b) * 0.5 * width);
        (xl + (mid + side - xl) * mix, xr + (mid - side - xr) * mix)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_the_convolution() {
        let mut seed = 7u32;
        let mut noise = |n: usize| -> Vec<f32> {
            (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (seed >> 8) as f32 / (1 << 23) as f32 - 1.0
                })
                .collect()
        };
        for len in [1, 63, 64, 65, 900, 1024, 1025, 3000, 4097, 9000] {
            let h = [noise(len), noise(len)];
            let x = [noise(12_000), noise(12_000)];
            let mut e = Engine::new(Arc::new(Response::new(h.clone())));
            let power: f32 = h.iter().flatten().map(|v| v * v).sum::<f32>() / 2.0;
            let out: Vec<(f32, f32)> = (0..12_000).map(|i| e.tick(x[0][i], x[1][i])).collect();
            for i in (0..12_000).step_by(37).chain([0, 1, 63, 64, 1023, 1024, 4999, 11_999]) {
                let want = [0, 1].map(|c| (0..len.min(i + 1)).map(|k| h[c][k] * x[c][i - k]).sum::<f32>() / power.sqrt());
                assert!((out[i].0 - want[0]).abs() < 2e-3 && (out[i].1 - want[1]).abs() < 2e-3, "{len} long, at {i}: {:?} for {want:?}", out[i]);
            }
        }
    }

    #[test]
    fn places_last_as_long_as_they_say() {
        for (i, p) in PLACES.iter().enumerate() {
            let r = response(i as f64, None, 1.0, 48_000.0).unwrap();
            assert_eq!(r.frames, (p.seconds * 48_000.0) as usize);
            assert!(place(p, 48_000.0).iter().flatten().all(|v| v.is_finite()));
        }
        assert!(response(1.0, None, 0.5, 48_000.0).unwrap().frames < response(1.0, None, 1.0, 48_000.0).unwrap().frames);
        assert!(response(FILE, Some("Music/none.wav"), 1.0, 48_000.0).is_err());
    }

    /// `cargo test --release -p lite-studio-core how_much -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn how_much_it_takes() {
        // Beside the other reverb, whose share of a slow core is known.
        for (i, name) in SPACES[..4].iter().chain(&["the other reverb"]).enumerate() {
            let kind = if i < 4 { "convolution" } else { "reverb" };
            let mut c = crate::dsp::fx::Effect::build(&crate::engine::EffectConfig { kind: kind.into(), params: [("space".to_string(), i as f64)].into(), ..Default::default() }, 48_000.0).unwrap();
            let (mut worst, mut all, mut sum) = (0.0f64, 0.0, 0.0f32);
            for b in 0..7500 {
                let t = std::time::Instant::now();
                for k in 0..64 {
                    sum += c.tick(((b * 64 + k) as f32 * 0.1).sin(), 0.3).0;
                }
                let s = t.elapsed().as_secs_f64();
                (worst, all) = (worst.max(s), all + s);
            }
            println!("{name}: {:.2} % of a core, the worst block {:.0} us ({sum})", all * 10.0, worst * 1e6);
        }
    }
}
