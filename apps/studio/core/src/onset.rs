//! Where sounds begin in a file: its attacks. Stretching keeps them whole
//! ([`crate::stretch`]).

use rustfft::num_complex::Complex32;
use rustfft::FftPlanner;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Onset {
    /// The frame it begins at.
    pub at: usize,
    /// How much louder the sound gets there, against what surrounds it: from
    /// 1, barely, up.
    pub strength: f32,
}

/// The onsets of a sound, in order.
pub fn find(channels: &[Vec<f32>], sr: f64) -> Vec<Onset> {
    let len = channels.first().map_or(0, Vec::len);
    // Some 21 ms of sound every 5.
    let n = if sr > 64_000.0 { 2048 } else { 1024 };
    let hop = n / 4;
    if len < n {
        return Vec::new();
    }
    let window: Vec<f32> = (0..n).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos()).collect();
    let fft = FftPlanner::new().plan_fft_forward(n);
    let (mut buf, mut scratch) = (vec![Complex32::default(); n], vec![Complex32::default(); fft.get_inplace_scratch_len()]);
    let bins = n / 2;
    let (mut now, mut was) = (vec![0.0f32; bins], vec![0.0f32; bins]);
    let mut flux = Vec::with_capacity(len / hop + 1);
    let mono = |i: usize| channels.iter().map(|c| c[i]).sum::<f32>();
    // Frame `j` ends `j` hops into the sound, so that one at the very start
    // is seen too.
    for j in 0..len / hop {
        let end = (j + 1) * hop;
        for (k, x) in buf.iter_mut().enumerate() {
            *x = Complex32::new(if end + k >= n { mono(end + k - n) * window[k] } else { 0.0 }, 0.0);
        }
        fft.process_with_scratch(&mut buf, &mut scratch);
        let mut up = 0.0;
        for (k, v) in now.iter_mut().enumerate() {
            // A root brings quiet and loud sounds nearer.
            *v = buf[k].norm().sqrt();
            up += (*v - was[k]).max(0.0);
        }
        flux.push(up / bins as f32);
        std::mem::swap(&mut now, &mut was);
    }
    let top = flux.iter().copied().fold(0.0f32, f32::max);
    if top <= 1e-4 {
        return Vec::new();
    }
    // Louder than half a second round it, and than its neighbours.
    let around = (0.25 * sr / hop as f64) as usize;
    let near = (0.03 * sr / hop as f64).ceil() as usize;
    let mut out: Vec<Onset> = Vec::new();
    let mut sorted = Vec::new();
    for j in 0..flux.len() {
        let v = flux[j];
        if v < 0.04 * top || flux[j.saturating_sub(near)..(j + near + 1).min(flux.len())].iter().any(|x| *x > v) {
            continue;
        }
        sorted.clear();
        sorted.extend_from_slice(&flux[j.saturating_sub(around)..(j + around + 1).min(flux.len())]);
        let mid = sorted.len() / 2;
        let usual = *sorted.select_nth_unstable_by(mid, f32::total_cmp).1 * 1.8 + 0.03 * top;
        if v <= usual {
            continue;
        }
        let at = begin(channels, (j + 1) * hop, n, sr);
        if out.last().is_none_or(|o| at > o.at + (0.03 * sr) as usize) {
            out.push(Onset { at, strength: v / usual });
        }
    }
    out
}

/// The first frame of the attack heard in the window that ends at `end`: where
/// the sound leaves its level of before for its peak.
fn begin(channels: &[Vec<f32>], end: usize, n: usize, sr: f64) -> usize {
    let len = channels[0].len();
    let (from, to) = (end.saturating_sub(n), end.min(len));
    let step = ((sr * 0.0005) as usize).max(1);
    // What changes from sample to sample: attacks are bright.
    let loud = |a: usize| (a..(a + step).min(to)).map(|i| channels.iter().map(|c| (c[i] - if i > 0 { c[i - 1] } else { 0.0 }).abs()).fold(0.0f32, f32::max)).fold(0.0f32, f32::max);
    let env: Vec<f32> = (from..to).step_by(step).map(loud).collect();
    let Some((peak, top)) = env.iter().copied().enumerate().max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0))) else { return from };
    let low = env[..=peak].iter().copied().fold(f32::MAX, f32::min);
    let edge = low + (top - low) * 0.15;
    let i = env[..=peak].iter().rposition(|v| *v < edge).map_or(0, |i| i + 1);
    from + i * step
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_are_found_where_they_begin() {
        let sr = 48_000.0;
        let mut x = vec![0.0f32; 48_000 * 4];
        let at = [0usize, 24_000, 30_000, 72_123, 120_000, 121_000 + 24_000];
        for (n, s) in at.into_iter().enumerate() {
            for k in 0..9000 {
                let t = k as f32 / sr as f32;
                x[s + k] += (-t * 30.0).exp() * (t * std::f32::consts::TAU * [60.0, 180.0, 900.0][n % 3]).cos() * 0.6;
            }
        }
        let found = find(&[x], sr);
        assert_eq!(found.len(), at.len(), "{found:?}");
        for (o, s) in found.iter().zip(at) {
            assert!(o.at.abs_diff(s) <= 96, "{} for {s}", o.at);
        }
        assert!(find(&[vec![0.0; 48_000]], sr).is_empty());
    }

    #[test]
    fn a_held_tone_has_only_its_start() {
        let x: Vec<f32> = (0..96_000).map(|i| if i < 20_000 { 0.0 } else { (i as f32 * 0.05).sin() * 0.5 }).collect();
        let found = find(&[x], 48_000.0);
        assert!(found.len() == 1 && found[0].at.abs_diff(20_000) < 96, "{found:?}");
    }
}
