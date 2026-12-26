//! A sound made longer or shorter without changing its pitch, or its pitch
//! without its length.
//!
//! A phase vocoder: windows of the sound are laid down closer or further apart
//! than they were taken, each group of partials turned so that it goes on from
//! the window before. Near an attack ([`crate::onset`]) the sound is not
//! stretched at all, and what begins there keeps its own phases: a drum stays
//! a drum. What the attacks do not take is made up between them, so each falls
//! exactly where the tempo puts it.
//!
//! The result depends on the sound and the numbers alone, not on the machine
//! or how many threads took part.

use rustfft::num_complex::Complex32 as C;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

use crate::onset::Onset;

/// Slower than this, or faster, a clip is not made.
pub const LIMITS: (f64, f64) = (0.125, 8.0);
/// Pieces that threads take, in seconds: they meet at an attack.
const PIECE: f64 = 8.0;

/// Windows of 85 ms, the next a quarter further.
fn size(sr: f64) -> usize {
    if sr > 64_000.0 { 8192 } else if sr > 30_000.0 { 4096 } else { 2048 }
}

/// Where each frame of the result comes from: straight lines between places
/// (result, source).
struct Map {
    at: Vec<(f64, f64)>,
}

/// An attack kept as it is: from where in the result, and the frame of the
/// source it begins at.
struct Kept {
    from: f64,
    source: usize,
    strength: f32,
}

impl Map {
    fn new(len: usize, slow: f64, onsets: &[Onset], half: f64) -> (Map, Vec<Kept>) {
        let (mut at, mut kept) = (vec![(0.0, 0.0)], Vec::new());
        for (i, o) in onsets.iter().enumerate() {
            let t = o.at as f64;
            let before = i.checked_sub(1).map_or(t * 2.0, |i| t - onsets[i].at as f64);
            let after = onsets.get(i + 1).map_or(len as f64, |n| n.at as f64) - t;
            let h = (before.min(after) * slow.min(1.0) * 0.42).min(half);
            if h < 32.0 && t > 0.0 {
                continue;
            }
            if t - h > at.last().map_or(0.0, |l| l.1) {
                at.push((t * slow - h, t - h));
            }
            kept.push(Kept { from: t * slow - h, source: o.at, strength: o.strength });
            at.push((t * slow + h, t + h));
        }
        at.push((len as f64 * slow, len as f64));
        (Map { at }, kept)
    }

    fn source(&self, x: f64) -> f64 {
        let i = self.at.partition_point(|p| p.0 <= x);
        match (i.checked_sub(1).map(|i| self.at[i]), self.at.get(i)) {
            (Some(a), Some(b)) => a.1 + (x - a.0) * (b.1 - a.1) / (b.0 - a.0),
            // Before the start and after the end, as it is.
            (Some(a), None) => a.1 + x - a.0,
            (None, b) => b.map_or(x, |b| b.1 + x - b.0),
        }
    }
}

struct Job<'a> {
    x: &'a [Vec<f32>],
    map: &'a Map,
    kept: &'a [Kept],
    n: usize,
    window: &'a [f32],
    forward: Arc<dyn Fft<f32>>,
    back: Arc<dyn Fft<f32>>,
}

/// The spectra of the two channels of a window.
#[derive(Clone)]
struct Pair {
    l: Vec<C>,
    r: Vec<C>,
}

impl Pair {
    fn new(bins: usize) -> Pair {
        Pair { l: vec![C::default(); bins], r: vec![C::default(); bins] }
    }

    fn power(&self, k: usize) -> f32 {
        self.l[k].norm_sqr() + self.r[k].norm_sqr()
    }
}

impl Job<'_> {
    /// The window whose middle is at `at`.
    fn take(&self, at: i64, z: &mut [C], scratch: &mut [C], out: &mut Pair) {
        let (n, len) = (self.n, self.x[0].len() as i64);
        let (l, r) = (&self.x[0], self.x.get(1).unwrap_or(&self.x[0]));
        let from = at - n as i64 / 2;
        for (k, z) in z.iter_mut().enumerate() {
            let i = from + k as i64;
            let w = self.window[k];
            *z = if i >= 0 && i < len { C::new(l[i as usize] * w, r[i as usize] * w) } else { C::default() };
        }
        self.forward.process_with_scratch(z, scratch);
        // Two real signals in one transform.
        for k in 0..=n / 2 {
            let (a, b) = (z[k], z[(n - k) % n].conj());
            out.l[k] = (a + b) * 0.5;
            let d = (a - b) * 0.5;
            out.r[k] = C::new(d.im, -d.re);
        }
    }

    /// Windows `from..to`, the first laid down as it is. `out` begins half a
    /// window before the middle of the first.
    fn run(&self, from: i64, to: i64) -> [Vec<f32>; 2] {
        let (n, hop) = (self.n, self.n as i64 / 4);
        let bins = n / 2 + 1;
        let mut out = [vec![0.0f32; (to - from) as usize * hop as usize + n], vec![0.0f32; (to - from) as usize * hop as usize + n]];
        let mut z = vec![C::default(); n];
        let mut scratch = vec![C::default(); self.forward.get_inplace_scratch_len().max(self.back.get_inplace_scratch_len())];
        let (mut now, mut before, mut attack, mut laid) = (Pair::new(bins), Pair::new(bins), Pair::new(bins), Pair::new(bins));
        let (mut power, mut turn, mut peaks) = (vec![0.0f32; bins], vec![C::new(1.0, 0.0); bins], Vec::with_capacity(bins / 3));
        let mut last = i64::MIN;
        let mut next = self.kept.partition_point(|k| k.from < ((from - 1) * hop) as f64);
        // Twice the overlap of squared windows, and the transform's own size.
        let gain = 1.0 / (1.5 * n as f32);
        for j in from..to {
            let middle = j * hop;
            let at = self.map.source(middle as f64).round() as i64;
            if j > from {
                // Where the sound stands still between windows, the one before
                // is the one there was.
                if at - hop == last {
                    std::mem::swap(&mut before, &mut now);
                } else {
                    self.take(at - hop, &mut z, &mut scratch, &mut before);
                }
            }
            self.take(at, &mut z, &mut scratch, &mut now);
            last = at;
            power.iter_mut().enumerate().for_each(|(k, p)| *p = now.power(k));
            if j == from {
                turn.fill(C::new(1.0, 0.0));
            } else {
                self.turns(&power, &before, &laid, &mut peaks, &mut turn);
            }
            // An attack begins: what it brings starts with its own phases.
            while let Some(k) = self.kept.get(next).filter(|k| k.from <= middle as f64) {
                self.take(k.source as i64 + hop, &mut z, &mut scratch, &mut attack);
                for (b, t) in turn.iter_mut().enumerate() {
                    if attack.power(b) > 2.0 * power[b] {
                        *t = C::new(1.0, 0.0);
                    }
                }
                next += 1;
            }
            for k in 0..bins {
                laid.l[k] = now.l[k] * turn[k];
                laid.r[k] = now.r[k] * turn[k];
            }
            // Back, both channels at once.
            for k in 0..bins {
                let (l, r) = (laid.l[k], laid.r[k]);
                z[k] = C::new(l.re - r.im, l.im + r.re);
                if k > 0 && k < n / 2 {
                    z[n - k] = C::new(l.re + r.im, r.re - l.im);
                }
            }
            self.back.process_with_scratch(&mut z, &mut scratch);
            let start = ((j - from) * hop) as usize;
            let [l, r] = &mut out;
            for (k, z) in z.iter().enumerate() {
                let w = self.window[k] * gain;
                l[start + k] += z.re * w;
                r[start + k] += z.im * w;
            }
        }
        out
    }

    /// How much each bin is turned: a peak goes on from the window before,
    /// and the bins round it go with it.
    fn turns(&self, power: &[f32], before: &Pair, laid: &Pair, peaks: &mut Vec<usize>, turn: &mut [C]) {
        let bins = power.len();
        peaks.clear();
        peaks.extend((2..bins - 2).filter(|k| {
            let v = power[*k];
            v > power[k - 1] && v > power[k - 2] && v >= power[k + 1] && v >= power[k + 2]
        }));
        if peaks.is_empty() {
            return turn.fill(C::new(1.0, 0.0));
        }
        let mut from = 0;
        for (i, p) in peaks.iter().copied().enumerate() {
            let to = peaks.get(i + 1).map_or(bins, |q| (p..*q).min_by(|a, b| power[*a].total_cmp(&power[*b])).unwrap_or(p) + 1);
            let s: C = (p - 1..=p + 1).map(|k| laid.l[k] * before.l[k].conj() + laid.r[k] * before.r[k].conj()).sum();
            let m = s.norm();
            turn[from..to].fill(if m > 1e-20 { s / m } else { C::new(1.0, 0.0) });
            from = to;
        }
    }
}

/// `x` (one channel or two) `slow` times as long.
pub fn stretch(x: &[Vec<f32>], sr: f64, slow: f64, onsets: &[Onset]) -> Vec<Vec<f32>> {
    let len = x.first().map_or(0, Vec::len);
    let slow = slow.clamp(LIMITS.0, LIMITS.1);
    let total = (len as f64 * slow).round() as usize;
    if len == 0 || total == 0 {
        return vec![Vec::new(); x.len()];
    }
    let n = size(sr);
    let hop = n / 4;
    let (map, kept) = Map::new(len, slow, onsets, n as f64 / 2.0);
    let window: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()).collect();
    let mut plan = FftPlanner::new();
    let job = Job { x, map: &map, kept: &kept, n, window: &window, forward: plan.plan_fft_forward(n), back: plan.plan_fft_inverse(n) };
    let last = (total + n / 2).div_ceil(hop) as i64;
    // Pieces begin at the strongest attack of the second half of their time.
    let mut cuts = vec![-1i64];
    let (mut i, piece) = (0, PIECE * sr);
    loop {
        let from = *cuts.last().unwrap_or(&0) as f64 * hop as f64;
        i += kept[i..].partition_point(|k| k.from < from + piece / 2.0);
        let upto = i + kept[i..].partition_point(|k| k.from < (from + piece).max(kept.get(i).map_or(0.0, |k| k.from + 1.0)));
        let Some(k) = kept[i..upto].iter().max_by(|a, b| a.strength.total_cmp(&b.strength)) else { break };
        let j = (k.from / hop as f64).ceil() as i64;
        if j >= last {
            break;
        }
        cuts.push(j);
    }
    cuts.push(last);
    let pieces: Vec<(i64, i64)> = cuts.windows(2).map(|w| (w[0], w[1])).collect();
    let hands = std::thread::available_parallelism().map_or(1, |n| n.get()).min(pieces.len());
    let (turn, job) = (std::sync::atomic::AtomicUsize::new(0), &job);
    let mut done: Vec<(usize, [Vec<f32>; 2])> = std::thread::scope(|s| {
        let work = || {
            let mut mine = Vec::new();
            loop {
                let i = turn.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(p) = pieces.get(i) else { break };
                mine.push((i, job.run(p.0, p.1)));
            }
            mine
        };
        let others: Vec<_> = (1..hands).map(|_| s.spawn(work)).collect();
        let mut all = work();
        for o in others {
            all.extend(o.join().unwrap_or_default());
        }
        all
    });
    done.sort_by_key(|d| d.0);
    let mut out = vec![vec![0.0f32; total]; x.len()];
    for (i, piece) in done {
        let start = pieces[i].0 * hop as i64 - n as i64 / 2;
        for (o, p) in out.iter_mut().zip(piece) {
            let skip = (-start).max(0) as usize;
            let at = (start.max(0)) as usize;
            for (o, p) in o[at.min(total)..].iter_mut().zip(p.iter().skip(skip)) {
                *o += p;
            }
        }
    }
    out
}

/// `slow` times as long and `semitones` higher.
pub fn shape(x: &[Vec<f32>], sr: f64, slow: f64, semitones: f64, onsets: &[Onset]) -> Vec<Vec<f32>> {
    let up = 2f64.powf(semitones / 12.0);
    let long = if (slow * up - 1.0).abs() < 1e-9 { x.to_vec() } else { stretch(x, sr, slow * up, onsets) };
    if (up - 1.0).abs() < 1e-9 {
        return long;
    }
    long.iter().map(|c| crate::audio::resample(c, up, 1.0)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::onset;

    const SR: f64 = 48_000.0;

    fn tone(hz: f64, secs: f64) -> Vec<f32> {
        (0..(secs * SR) as usize).map(|i| (i as f64 * hz / SR * std::f64::consts::TAU).sin() as f32 * 0.5).collect()
    }

    /// The strength of `hz` in a part of a sound.
    fn at(x: &[f32], hz: f64) -> f64 {
        let (mut a, mut b) = (0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let p = i as f64 * hz / SR * std::f64::consts::TAU;
            a += *v as f64 * p.cos();
            b += *v as f64 * p.sin();
        }
        a.hypot(b) * 2.0 / x.len() as f64
    }

    #[test]
    fn a_tone_keeps_its_pitch_and_level() {
        let x = vec![tone(440.0, 3.0), tone(1000.0, 3.0)];
        for slow in [0.6, 0.93, 1.07, 1.5, 2.0] {
            let y = stretch(&x, SR, slow, &[]);
            assert_eq!(y[0].len(), (3.0 * SR * slow).round() as usize);
            let mid = y[0].len() / 2 - 9600..y[0].len() / 2 + 9600;
            let (l, r) = (at(&y[0][mid.clone()], 440.0), at(&y[1][mid.clone()], 1000.0));
            assert!((l - 0.5).abs() < 0.03 && (r - 0.5).abs() < 0.03, "{slow}: {l} {r}");
            assert!(at(&y[0][mid], 1000.0) < 0.01, "the channels mix");
        }
    }

    #[test]
    fn attacks_fall_in_time_and_stay_sharp() {
        let hit = |x: &mut [f32], s: usize| {
            for k in 0..8000.min(x.len() - s) {
                let t = k as f32 / SR as f32;
                x[s + k] += (-t * 40.0).exp() * (t * 2.0 * 3.14159 * 200.0).cos() * 0.7;
            }
        };
        // Sixteenths at 120, and a loop of eighths.
        for gap in [6000usize, 12_000] {
            let mut x = vec![0.0f32; 48_000 * 4];
            (0..x.len() / gap).for_each(|i| hit(&mut x, i * gap));
            let on = onset::find(std::slice::from_ref(&x), SR);
            assert_eq!(on.len(), x.len() / gap);
            for slow in [0.75, 1.25, 1.6] {
                let y = stretch(std::slice::from_ref(&x), SR, slow, &on);
                let found = onset::find(&y, SR);
                assert_eq!(found.len(), on.len(), "{gap} {slow}");
                for (i, o) in found.iter().enumerate() {
                    let want = (i * gap) as f64 * slow;
                    assert!((o.at as f64 - want).abs() < 0.002 * SR, "{gap} {slow}: {} for {want}", o.at);
                    let peak = y[0][o.at..(o.at + 200).min(y[0].len())].iter().fold(0.0f32, |m, v| m.max(v.abs()));
                    assert!(peak > 0.5 && peak < 0.9, "{gap} {slow} {i}: {peak}");
                }
            }
        }
    }

    #[test]
    fn a_pitch_moves_alone() {
        let x = vec![tone(440.0, 2.0)];
        let y = shape(&x, SR, 1.0, 12.0, &[]);
        assert!(y[0].len().abs_diff(96_000) <= 1);
        assert!((at(&y[0][38_400..57_600], 880.0) - 0.5).abs() < 0.03);
        let y = shape(&x, SR, 1.25, -12.0, &[]);
        assert!(y[0].len().abs_diff(120_000) <= 1 && (at(&y[0][48_000..67_200], 220.0) - 0.5).abs() < 0.03);
    }

    /// `cargo test --release -p lite-studio-core how_fast -- --ignored --nocapture`,
    /// FILE=a sound, OUT=where to write it at 80 and 125 %.
    #[test]
    #[ignore]
    fn how_fast() {
        let Ok(f) = std::env::var("FILE") else { return };
        let d = crate::audio::load_at(std::path::Path::new(&f), 48_000).unwrap();
        let t = std::time::Instant::now();
        let on = onset::find(&d.channels, SR);
        println!("{:.0} s of sound, {} onsets in {:?}", d.frames() as f64 / SR, on.len(), t.elapsed());
        for slow in [0.8, 1.25] {
            let t = std::time::Instant::now();
            let y = stretch(&d.channels, SR, slow, &on);
            println!("{slow}: {:?}", t.elapsed());
            if let Ok(out) = std::env::var("OUT") {
                std::fs::write(format!("{out}-{slow}.wav"), crate::wav::encode_wav_bits(&y, 48_000, 16)).unwrap();
            }
        }
    }
}
