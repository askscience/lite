//! What the window draws a spectrum from: the last samples of one track, or
//! of the whole mix, left by the audio thread only while somebody looks, and
//! the levels of their frequencies.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

use crate::live::Deck;

/// Frames kept: twice those looked at, so that the oldest of them are not
/// written over while they are read.
const KEPT: usize = 2 * LOOK;
/// Frames of one look, about a tenth of a second.
const LOOK: usize = 4096;
/// Levels across the hearing range, even in octaves.
pub const BANDS: usize = 120;
/// Everything below reads as silence, decibels.
pub const FLOOR: f32 = -90.0;
pub const LOW: f64 = 20.0;
pub const HIGH: f64 = 20_000.0;

/// What is looked at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spot {
    Track(Deck, u8),
    Main,
}

pub struct Scope {
    /// 0: nothing.
    want: AtomicU32,
    pos: AtomicU32,
    ring: Box<[AtomicU32]>,
}

impl Default for Scope {
    fn default() -> Scope {
        Scope { want: AtomicU32::new(0), pos: AtomicU32::new(0), ring: (0..KEPT).map(|_| AtomicU32::new(0)).collect() }
    }
}

impl Scope {
    /// Looks at `s` from now on; the audio thread does nothing for `None`.
    pub fn look(&self, s: Option<Spot>) {
        let n = match s {
            None => 0,
            Some(Spot::Main) => 1,
            Some(Spot::Track(d, t)) => 2 + t as u32 * 2 + (d == Deck::Launcher) as u32,
        };
        if self.want.swap(n, Ordering::Relaxed) != n {
            self.ring.iter().for_each(|x| x.store(0, Ordering::Relaxed));
        }
    }

    pub fn wanted(&self) -> Option<Spot> {
        match self.want.load(Ordering::Relaxed) {
            0 => None,
            1 => Some(Spot::Main),
            n => Some(Spot::Track(if n % 2 == 1 { Deck::Launcher } else { Deck::Arranger }, ((n - 2) / 2) as u8)),
        }
    }

    /// The last `n` samples, from where the sound rises through its middle, so that a
    /// steady note stands still.
    pub fn last(&self, n: usize) -> Vec<f32> {
        let end = self.pos.load(Ordering::Acquire) as usize;
        let all: Vec<f32> = (0..LOOK).map(|i| f32::from_bits(self.ring[end.wrapping_add(KEPT - LOOK + i) % KEPT].load(Ordering::Relaxed))).collect();
        let n = n.min(LOOK / 2);
        let from = (1..LOOK - n).find(|i| all[i - 1] <= 0.0 && all[*i] > 0.0).unwrap_or(0);
        all[from..from + n].to_vec()
    }

    pub fn push(&self, x: &[f32]) {
        let at = self.pos.load(Ordering::Relaxed);
        for (i, v) in x.iter().enumerate() {
            self.ring[(at as usize + i) % KEPT].store(v.to_bits(), Ordering::Relaxed);
        }
        self.pos.store(at.wrapping_add(x.len() as u32), Ordering::Release);
    }
}

/// Turns what a scope holds into levels that rise at once and fall slowly.
pub struct Spectrum {
    fft: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    buf: Vec<Complex32>,
    scratch: Vec<Complex32>,
    /// Decibels, a full-scale sine being 0.
    pub levels: Vec<f32>,
}

impl Default for Spectrum {
    fn default() -> Spectrum {
        let fft = FftPlanner::new().plan_fft_forward(LOOK);
        let window = (0..LOOK).map(|i| 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / LOOK as f32).cos()).collect();
        let zero = Complex32::default();
        Spectrum { scratch: vec![zero; fft.get_inplace_scratch_len()], fft, window, buf: vec![zero; LOOK], levels: vec![FLOOR; BANDS] }
    }
}

/// The frequency at `t` (0 to 1) across the range.
pub fn hz_at(t: f64) -> f64 {
    LOW * (HIGH / LOW).powf(t)
}

/// Its inverse.
pub fn place_of(hz: f64) -> f64 {
    (hz / LOW).ln() / (HIGH / LOW).ln()
}

impl Spectrum {
    /// Looks again; `fall`: decibels the levels may fall by. `quiet`: nothing
    /// is playing, whatever the scope still holds. Whether anything moved.
    pub fn update(&mut self, scope: &Scope, rate: f64, fall: f32, quiet: bool) -> bool {
        if quiet {
            let mut moved = false;
            for l in self.levels.iter_mut().filter(|l| **l > FLOOR) {
                *l = (*l - fall).max(FLOOR);
                moved = true;
            }
            return moved;
        }
        let end = scope.pos.load(Ordering::Acquire) as usize;
        for (i, (b, w)) in self.buf.iter_mut().zip(&self.window).enumerate() {
            let x = f32::from_bits(scope.ring[(end.wrapping_add(KEPT - LOOK + i)) % KEPT].load(Ordering::Relaxed));
            *b = Complex32::new(x * w, 0.0);
        }
        self.fft.process_with_scratch(&mut self.buf, &mut self.scratch);
        let bins = &self.buf[..LOOK / 2];
        let mag = |i: usize| bins[i.min(LOOK / 2 - 1)].norm() * 4.0 / LOOK as f32;
        let mut moved = false;
        for (i, l) in self.levels.iter_mut().enumerate() {
            let edge = |x: f64| hz_at(x / BANDS as f64) / rate * LOOK as f64;
            let (a, b) = (edge(i as f64), edge(i as f64 + 1.0));
            let m = if a >= (LOOK / 2) as f64 {
                0.0
            } else if b - a < 1.0 {
                // Between two bins, at the low end.
                let c = (a + b) / 2.0;
                let (k, t) = (c as usize, c.fract() as f32);
                mag(k) * (1.0 - t) + mag(k + 1) * t
            } else {
                (a.round() as usize..(b.round() as usize).max(a.round() as usize + 1)).map(mag).fold(0.0, f32::max)
            };
            let db = (20.0 * m.max(1e-9).log10()).max(FLOOR).max(*l - fall);
            moved |= (db - *l).abs() > 0.1;
            *l = db;
        }
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tone_stands_where_it_is() {
        let (scope, mut sp) = (Scope::default(), Spectrum::default());
        for hz in [60.0, 440.0, 5000.0] {
            scope.look(None);
            scope.look(Some(Spot::Main));
            let x: Vec<f32> = (0..KEPT * 2).map(|i| (std::f64::consts::TAU * hz * i as f64 / 48_000.0).sin() as f32 * 0.5).collect();
            x.chunks(64).for_each(|c| scope.push(c));
            assert!(sp.update(&scope, 48_000.0, 200.0, false));
            let top = (0..BANDS).max_by(|a, b| sp.levels[*a].total_cmp(&sp.levels[*b])).unwrap();
            let at = hz_at((top as f64 + 0.5) / BANDS as f64);
            assert!((at / hz).log2().abs() < 0.15, "{hz}: {at}");
            assert!((sp.levels[top] + 6.0).abs() < 1.6, "{hz}: {} dB", sp.levels[top]);
        }
        while sp.update(&scope, 48_000.0, 20.0, true) {}
        assert!(sp.levels.iter().all(|l| *l == FLOOR));
    }

    #[test]
    fn what_is_wanted_comes_back() {
        let s = Scope::default();
        for w in [None, Some(Spot::Main), Some(Spot::Track(Deck::Arranger, 0)), Some(Spot::Track(Deck::Launcher, 31))] {
            s.look(w);
            assert_eq!(s.wanted(), w);
        }
        assert!((place_of(hz_at(0.3)) - 0.3).abs() < 1e-9);
    }
}
