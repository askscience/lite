//! Effects that act on a sound for how loud it is: a gate, and a de-esser.

use std::collections::HashMap;

use super::delay::{clamp_sr, flush, param, sanitize};
use super::fx::Biquad;

fn db(x: f64) -> f64 {
    if x > 1e-10 { 20.0 * x.log10() } else { -200.0 }
}

fn gain(db: f64) -> f64 {
    if db == 0.0 { 1.0 } else { 10f64.powf(db / 20.0) }
}

/// How much is left of a distance after a frame, to be there in `ms`.
fn coef(ms: f64, sr: f64) -> f64 {
    (-3.0 / (ms.max(0.01) * 0.001 * sr)).exp()
}

fn get(p: &HashMap<String, f64>, k: &str, d: f64) -> f64 {
    p.get(k).copied().filter(|v| v.is_finite()).unwrap_or(d)
}

/// Closes on what is quieter than the threshold.
pub struct Gate {
    pub threshold: f64,
    pub range: f64,
    pub attack: f64,
    pub hold: f64,
    pub release: f64,
    /// Decibels it is taking away now (0 or less).
    now: f64,
    open: bool,
    held: f64,
    sr: f64,
}

/// Once open it closes this much below the threshold: a sound near it does not
/// make it flutter.
const BELOW: f64 = 4.0;

impl Gate {
    pub fn new(p: &HashMap<String, f64>, sr: f64) -> Gate {
        let range = get(p, "range", 60.0);
        Gate { threshold: get(p, "threshold", -40.0), range, attack: get(p, "attack", 1.0), hold: get(p, "hold", 50.0), release: get(p, "release", 120.0), now: -range, open: false, held: 0.0, sr: clamp_sr(sr) }
    }

    pub fn set_sample_rate(&mut self, sr: f64) {
        self.sr = clamp_sr(sr);
    }

    pub fn reset(&mut self) {
        (self.now, self.open, self.held) = (-self.range, false, 0.0);
    }

    #[inline]
    pub fn tick_keyed(&mut self, l: f32, r: f32, kl: f32, kr: f32) -> (f32, f32) {
        let level = db(sanitize(kl).abs().max(sanitize(kr).abs()));
        let at = param(self.threshold, -100.0, 0.0, -40.0);
        if level > at - if self.open { BELOW } else { 0.0 } {
            (self.open, self.held) = (true, param(self.hold, 0.0, 2000.0, 50.0) * 0.001 * self.sr);
        } else if self.held > 0.0 {
            self.held -= 1.0;
        } else {
            self.open = false;
        }
        let (to, ms) = if self.open { (0.0, param(self.attack, 0.05, 200.0, 1.0)) } else { (-param(self.range, 0.0, 100.0, 60.0), param(self.release, 1.0, 5000.0, 120.0)) };
        self.now = to + (self.now - to) * coef(ms, self.sr);
        if (self.now - to).abs() < 0.001 {
            self.now = to;
        }
        let g = gain(self.now);
        ((sanitize(l) * g) as f32, (sanitize(r) * g) as f32)
    }
}

/// Turns down the top of a voice where its S are too loud, and only there.
pub struct DeEsser {
    pub freq: f64,
    pub threshold: f64,
    pub range: f64,
    /// What hears the top, and what turns it down.
    top: [Biquad; 2],
    shelf: [Biquad; 2],
    applied: f64,
    /// Frames until the shelf is moved again.
    wait: u32,
    /// How loud the top is, from peak to peak.
    loud: f64,
    now: f64,
    sr: f64,
}

impl DeEsser {
    pub fn new(p: &HashMap<String, f64>, sr: f64) -> DeEsser {
        DeEsser { freq: get(p, "freq", 5500.0), threshold: get(p, "threshold", -30.0), range: get(p, "range", 9.0), top: Default::default(), shelf: Default::default(), applied: f64::NAN, wait: 0, loud: 0.0, now: 0.0, sr: clamp_sr(sr) }
    }

    pub fn set_sample_rate(&mut self, sr: f64) {
        self.sr = clamp_sr(sr);
        self.applied = f64::NAN;
        self.reset();
    }

    pub fn reset(&mut self) {
        self.top.iter_mut().chain(&mut self.shelf).for_each(Biquad::reset);
        (self.loud, self.now) = (0.0, 0.0);
    }

    #[inline]
    pub fn tick(&mut self, l: f32, r: f32) -> (f32, f32) {
        let (l, r) = (sanitize(l), sanitize(r));
        let freq = param(self.freq, 1000.0, 16_000.0, 5500.0);
        if freq != self.applied {
            self.top.iter_mut().for_each(|b| b.set_highpass(freq, 0.707, self.sr));
            self.applied = freq;
        }
        let (tl, tr) = (flush(self.top[0].tick(l)), flush(self.top[1].tick(r)));
        self.loud = flush(tl.abs().max(tr.abs()).max(self.loud * coef(8.0, self.sr)));
        let over = db(self.loud) - param(self.threshold, -80.0, 0.0, -30.0);
        let to = -(over.max(0.0) * 0.8).min(param(self.range, 0.0, 36.0, 9.0));
        self.now = flush(to + (self.now - to) * coef(if to < self.now { 0.8 } else { 50.0 }, self.sr));
        if self.wait == 0 {
            self.wait = 8;
            self.shelf.iter_mut().for_each(|b| b.set_high_shelf(freq * 0.8, self.now, self.sr));
        }
        self.wait -= 1;
        (flush(self.shelf[0].tick(l)) as f32, flush(self.shelf[1].tick(r)) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SR: f64 = 48_000.0;

    fn tone(hz: f64, amp: f64, i: usize) -> f32 {
        ((i as f64 / SR * hz * std::f64::consts::TAU).sin() * amp) as f32
    }

    fn peak(x: &[f32]) -> f64 {
        db(x.iter().fold(0.0f32, |m, v| m.max(v.abs())) as f64)
    }

    #[test]
    fn a_gate_lets_only_the_loud_through() {
        let mut g = Gate::new(&HashMap::new(), SR);
        let x: Vec<f32> = (0..48_000).map(|i| tone(100.0, if i < 24_000 { 0.5 } else { 0.004 }, i)).collect();
        let y: Vec<f32> = x.iter().map(|v| g.tick_keyed(*v, *v, *v, *v).0).collect();
        // Open it changes nothing, also between the waves of a low note.
        assert!(x[2_400..24_000].iter().zip(&y[2_400..]).all(|(a, b)| (a - b).abs() < 1e-3));
        // Held 50 ms, then down by its range.
        assert!((peak(&y[24_100..26_000]) - peak(&x[24_100..26_000])).abs() < 0.5);
        assert!((peak(&y[46_000..]) - peak(&x[46_000..]) + 60.0).abs() < 1.0);
        // Opened by another sound.
        let mut g = Gate::new(&HashMap::new(), SR);
        let y: Vec<f32> = (0..4_800).map(|i| g.tick_keyed(tone(300.0, 0.5, i), 0.0, tone(50.0, 0.9, i), 0.0).0).collect();
        assert!(peak(&y[2_400..]) > -6.5);
        let shut: Vec<f32> = (0..4_800).map(|i| Gate::tick_keyed(&mut Gate::new(&HashMap::new(), SR), tone(300.0, 0.5, i), 0.0, 0.0, 0.0).0).collect();
        assert!(peak(&shut) < -60.0);
    }

    #[test]
    fn a_de_esser_leaves_the_voice_alone() {
        let run = |hz: f64, amp: f64| {
            let mut d = DeEsser::new(&HashMap::new(), SR);
            let y: Vec<f32> = (0..24_000).map(|i| d.tick(tone(hz, amp, i), 0.0).0).collect();
            peak(&y[12_000..]) - db(amp)
        };
        assert!(run(300.0, 0.7).abs() < 0.2, "{}", run(300.0, 0.7));
        assert!((-10.5..-7.0).contains(&run(9000.0, 0.5)), "{}", run(9000.0, 0.5));
        // A soft S stays.
        assert!(run(9000.0, 0.01).abs() < 0.2);
    }
}
