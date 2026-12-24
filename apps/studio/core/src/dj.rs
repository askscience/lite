//! Live effects on the launcher, each one knob or held pad that does nothing
//! at rest: a filter, a gate, a low cut, beat repeat, reverse, freeze and the
//! A/B crossfader on a track; a filter, a tape stop and a riser on the master.
//! Echo and reverb are the sends the mixer already has, turned up.
//!
//! At rest a track only writes its history (two copies a block), so the pads
//! have something to take; nothing else is computed. Every buffer is made
//! when the launcher's mixer is, never on the audio thread.

use std::f32::consts::PI;

/// Launcher tracks that have live effects.
pub const TRACKS: usize = 16;
/// Frames a pad or a gate takes to come in without a click.
const EDGE: usize = 128;
/// The piece a freeze holds.
const GRAIN: usize = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Key {
    Filter,
    Echo,
    Reverb,
    Gate,
    /// The gate's step, in beats.
    GateRate,
    LowCut,
    /// 0 neither side of the crossfader, 1 A, 2 B.
    Side,
    /// A held pad: the piece repeated, in beats; 0 lets go.
    Repeat,
    Reverse,
    Freeze,
    MasterFilter,
    TapeStop,
    /// Bars the rise takes; 0 stops it.
    Riser,
    Crossfade,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TrackVals {
    pub filter: f32,
    pub echo: f32,
    pub reverb: f32,
    pub gate: f32,
    pub gate_rate: f32,
    pub low_cut: bool,
    pub side: u8,
    pub repeat: f32,
    pub reverse: bool,
    pub freeze: bool,
}

impl Default for TrackVals {
    fn default() -> TrackVals {
        TrackVals { filter: 0.0, echo: 0.0, reverb: 0.0, gate: 0.0, gate_rate: 0.5, low_cut: false, side: 0, repeat: 0.0, reverse: false, freeze: false }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct MasterVals {
    pub filter: f32,
    pub cross: f32,
    pub tape: bool,
    pub riser: f32,
}

/// Every live knob and pad as it stands.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Vals {
    pub tracks: [TrackVals; TRACKS],
    pub master: MasterVals,
}

impl Vals {
    pub fn set(&mut self, track: u8, key: Key, v: f32) {
        let v = if v.is_finite() { v } else { 0.0 };
        match key {
            Key::MasterFilter => self.master.filter = v.clamp(-1.0, 1.0),
            Key::Crossfade => self.master.cross = v.clamp(-1.0, 1.0),
            Key::TapeStop => self.master.tape = v > 0.5,
            Key::Riser => self.master.riser = v.clamp(0.0, 32.0),
            _ => {
                let Some(t) = self.tracks.get_mut(track as usize) else { return };
                match key {
                    Key::Filter => t.filter = v.clamp(-1.0, 1.0),
                    Key::Echo => t.echo = v.clamp(0.0, 1.0),
                    Key::Reverb => t.reverb = v.clamp(0.0, 1.0),
                    Key::Gate => t.gate = v.clamp(0.0, 1.0),
                    Key::GateRate => t.gate_rate = v.clamp(0.0625, 4.0),
                    Key::LowCut => t.low_cut = v > 0.5,
                    Key::Side => t.side = v.clamp(0.0, 2.0) as u8,
                    Key::Repeat => t.repeat = v.clamp(0.0, 4.0),
                    Key::Reverse => t.reverse = v > 0.5,
                    Key::Freeze => t.freeze = v > 0.5,
                    _ => {}
                }
            }
        }
    }

    /// Everything back to doing nothing. Sides and gate steps are choices,
    /// not effects: they stay.
    pub fn rest(&mut self) {
        for t in &mut self.tracks {
            *t = TrackVals { side: t.side, gate_rate: t.gate_rate, ..TrackVals::default() };
        }
        self.master = MasterVals::default();
    }
}

/// A two-pole state-variable filter, both channels.
#[derive(Clone, Copy, Default)]
struct Svf {
    s: [[f32; 2]; 2],
}

impl Svf {
    fn run(&mut self, hz: f32, high: bool, sr: f32, l: &mut [f32], r: &mut [f32]) {
        let g = (PI * (hz / sr).min(0.45)).tan();
        let k = 1.1;
        let a1 = 1.0 / (1.0 + g * (g + k));
        let (a2, a3) = (g * a1, g * g * a1);
        for (ch, buf) in [l, r].into_iter().enumerate() {
            let [mut s1, mut s2] = self.s[ch];
            for x in buf.iter_mut() {
                let v3 = *x - s2;
                let v1 = a1 * s1 + a2 * v3;
                let v2 = s2 + a2 * s1 + a3 * v3;
                s1 = 2.0 * v1 - s1;
                s2 = 2.0 * v2 - s2;
                *x = if high { *x - k * v1 - v2 } else { v2 };
            }
            // No denormals left ringing.
            self.s[ch] = [if s1.abs() < 1e-18 { 0.0 } else { s1 }, if s2.abs() < 1e-18 { 0.0 } else { s2 }];
        }
    }
}

/// The one-knob filter: left closes a low pass, right opens a high pass.
#[derive(Clone, Copy, Default)]
struct Sweep {
    at: f32,
    svf: Svf,
}

impl Sweep {
    fn run(&mut self, want: f32, sr: f32, l: &mut [f32], r: &mut [f32]) {
        if want == 0.0 && self.at == 0.0 {
            return;
        }
        let was = self.at;
        self.at += (want - self.at) * 0.25;
        if (want - self.at).abs() < 0.002 {
            self.at = want;
        }
        if was.signum() != self.at.signum() {
            self.svf = Svf::default();
        }
        let x = self.at;
        if x < 0.0 {
            self.svf.run(20000.0 * (90.0f32 / 20000.0).powf(-x), false, sr, l, r);
        } else if x > 0.0 {
            self.svf.run(20.0 * (7000.0f32 / 20.0).powf(x), true, sr, l, r);
        }
    }
}

/// The last bar of a signal, in a ring.
struct History {
    buf: [Vec<f32>; 2],
    at: usize,
}

impl History {
    fn new(frames: usize) -> History {
        History { buf: [vec![0.0; frames], vec![0.0; frames]], at: 0 }
    }

    fn len(&self) -> usize {
        self.buf[0].len()
    }

    fn write(&mut self, l: &[f32], r: &[f32]) {
        let n = l.len().min(self.len());
        let first = n.min(self.len() - self.at);
        for (b, x) in self.buf.iter_mut().zip([l, r]) {
            b[self.at..self.at + first].copy_from_slice(&x[..first]);
            b[..n - first].copy_from_slice(&x[first..n]);
        }
        self.at = (self.at + n) % self.len();
    }

    /// The frame `back` frames before the write head.
    fn back(&self, ch: usize, back: usize) -> f32 {
        let len = self.len();
        self.buf[ch][(self.at + len - back % len) % len]
    }
}

/// What a held pad reads.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
enum Pad {
    #[default]
    None,
    Repeat(usize),
    Reverse,
    Freeze,
}

pub struct Track {
    history: History,
    sweep: Sweep,
    low: Svf,
    pad: Pad,
    /// Frames since the pad was pressed.
    held: usize,
    /// How much of the pad is heard, for its way in and out.
    wet: f32,
    gate: f32,
    side: f32,
}

impl Track {
    fn new(frames: usize) -> Track {
        Track { history: History::new(frames), sweep: Sweep::default(), low: Svf::default(), pad: Pad::None, held: 0, wet: 0.0, gate: 1.0, side: 1.0 }
    }

    /// The held pad's frame `i` since it was pressed.
    fn read(&self, pad: Pad, ch: usize, i: usize) -> f32 {
        let h = &self.history;
        match pad {
            Pad::None => 0.0,
            Pad::Repeat(len) => {
                let p = i % len;
                let edge = p.min(len - p).min(EDGE) as f32 / EDGE as f32;
                h.back(ch, len - p) * edge
            }
            Pad::Reverse => h.back(ch, 1 + i % h.len()),
            Pad::Freeze => {
                // Two windows half a grain apart: together they are always one.
                let g = GRAIN.min(h.len());
                let one = |p: usize| {
                    let w = (PI * p as f32 / g as f32).sin();
                    h.back(ch, g - p) * w * w
                };
                one(i % g) + one((i + g / 2) % g)
            }
        }
    }

    /// One block. `clock`: the launcher's frames; `spb`: frames a beat.
    pub fn process(&mut self, v: &TrackVals, cross: f32, clock: u64, spb: f64, sr: f32, l: &mut [f32], r: &mut [f32]) {
        let want = if v.freeze {
            Pad::Freeze
        } else if v.reverse {
            Pad::Reverse
        } else if v.repeat > 0.0 {
            Pad::Repeat(((v.repeat as f64 * spb) as usize).clamp(EDGE * 2, self.history.len()))
        } else {
            Pad::None
        };
        if want != Pad::None && want != self.pad {
            // Another length of the same pad keeps what was taken.
            if !matches!((self.pad, want), (Pad::Repeat(_), Pad::Repeat(_))) {
                self.held = 0;
            }
            self.pad = want;
        }
        // While a pad is held the history stands still, so what it took stays.
        if want == Pad::None && self.wet == 0.0 {
            self.pad = Pad::None;
            self.history.write(l, r);
        }
        if self.pad != Pad::None {
            let step = 1.0 / EDGE as f32;
            let to = if want == Pad::None { -step } else { step };
            let mut wet = self.wet;
            for (ch, buf) in [&mut *l, &mut *r].into_iter().enumerate() {
                wet = self.wet;
                for (i, x) in buf.iter_mut().enumerate() {
                    wet = (wet + to).clamp(0.0, 1.0);
                    *x += (self.read(self.pad, ch, self.held + i) - *x) * wet;
                }
            }
            self.wet = wet;
            self.held += l.len();
        }
        self.sweep.run(v.filter, sr, l, r);
        if v.low_cut {
            self.low.run(250.0, true, sr, l, r);
        }
        if v.gate > 0.0 || self.gate != 1.0 {
            let step = (v.gate_rate as f64 * spb).max(1.0);
            let slew = 1.0 / (0.002 * sr);
            for i in 0..l.len() {
                let phase = ((clock + i as u64) as f64 % step) / step;
                let aim = if phase < 0.5 { 1.0 } else { 1.0 - v.gate };
                self.gate += (aim - self.gate).clamp(-slew, slew);
                l[i] *= self.gate;
                r[i] *= self.gate;
            }
        }
        let side = match v.side {
            1 => (1.0 - cross).min(1.0),
            2 => (1.0 + cross).min(1.0),
            _ => 1.0,
        };
        if side != 1.0 || self.side != 1.0 {
            let d = (side - self.side) / l.len() as f32;
            for i in 0..l.len() {
                self.side += d;
                l[i] *= self.side;
                r[i] *= self.side;
            }
            self.side = side;
        }
    }
}

pub struct Master {
    /// What the tape stop slows down.
    tape: History,
    sweep: Sweep,
    /// The tape's speed, and how far behind the live signal it reads.
    speed: f32,
    lag: f32,
    rise_at: u64,
    rise_gain: f32,
    phase: f32,
    noise: u32,
    hiss: Svf,
}

impl Master {
    fn new(frames: usize) -> Master {
        Master { tape: History::new(frames), sweep: Sweep::default(), speed: 1.0, lag: 0.0, rise_at: 0, rise_gain: 0.0, phase: 0.0, noise: 0x9e37_79b9, hiss: Svf::default() }
    }

    pub fn process(&mut self, v: &MasterVals, spb: f64, sr: f32, l: &mut [f32], r: &mut [f32]) {
        self.sweep.run(v.filter, sr, l, r);
        self.tape.write(l, r);
        if v.tape || self.speed != 1.0 {
            // Two beats to stand still; letting go is back at once.
            let brake = 1.0 / (2.0 * spb as f32);
            let n = l.len();
            for i in 0..n {
                if v.tape {
                    self.speed = (self.speed - brake).max(0.0);
                } else {
                    self.speed = (self.speed + 1.0 / EDGE as f32).min(1.0);
                }
                self.lag = (self.lag + 1.0 - self.speed).min((self.tape.len() - n - 2) as f32);
                let back = self.lag + (n - i) as f32;
                let (a, f) = (back as usize, back.fract());
                let level = (self.speed * 4.0).min(1.0);
                l[i] = (self.tape.back(0, a) * (1.0 - f) + self.tape.back(0, a + 1) * f) * level;
                r[i] = (self.tape.back(1, a) * (1.0 - f) + self.tape.back(1, a + 1) * f) * level;
            }
            if !v.tape && self.speed >= 1.0 {
                self.lag = 0.0;
            }
        }
        if v.riser > 0.0 || self.rise_gain > 0.0 {
            let total = (v.riser.max(1.0) as f64 * 4.0 * spb) as u64;
            let x = (self.rise_at as f64 / total as f64).min(1.0) as f32;
            let on = v.riser > 0.0 && self.rise_at < total;
            let aim = if on { 0.3 * x * x } else { 0.0 };
            let n = l.len();
            let (mut a, mut b) = ([0.0f32; 64], [0.0f32; 64]);
            let n = n.min(64);
            for i in 0..n {
                self.noise ^= self.noise << 13;
                self.noise ^= self.noise >> 17;
                self.noise ^= self.noise << 5;
                a[i] = self.noise as f32 / u32::MAX as f32 - 0.5;
                b[i] = a[i];
            }
            self.hiss.run(200.0 * 40.0f32.powf(x), true, sr, &mut a[..n], &mut b[..n]);
            let hz = 200.0 * 8.0f32.powf(x);
            for i in 0..n {
                self.rise_gain += (aim - self.rise_gain).clamp(-0.004, 0.004);
                self.phase = (self.phase + hz / sr).fract();
                let s = (a[i] + 0.4 * (2.0 * PI * self.phase).sin()) * self.rise_gain;
                l[i] += s;
                r[i] += s;
            }
            self.rise_at = if v.riser > 0.0 { self.rise_at + n as u64 } else { 0 };
        } else {
            self.rise_at = 0;
        }
    }
}

/// The live effects of one launcher mixer.
pub struct Dj {
    pub tracks: Vec<Track>,
    pub master: Master,
}

impl Dj {
    /// For `tracks` tracks at `spb` frames a beat.
    pub fn new(tracks: usize, spb: f64, sr: f64) -> Dj {
        let bar = ((spb * 4.0) as usize).max(GRAIN);
        Dj { tracks: (0..tracks.min(TRACKS)).map(|_| Track::new(bar)).collect(), master: Master::new((sr as usize * 4).max(bar)) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SPB: f64 = 2000.0;

    fn ramp(from: usize) -> [f32; 64] {
        std::array::from_fn(|i| ((from + i) % 1000) as f32 / 1000.0)
    }

    #[test]
    fn at_rest_nothing_changes() {
        let mut dj = Dj::new(1, SPB, 44100.0);
        let v = Vals::default();
        for k in 0..100 {
            let (mut l, mut r) = (ramp(k * 64), ramp(k * 64));
            dj.tracks[0].process(&v.tracks[0], 0.0, (k * 64) as u64, SPB, 44100.0, &mut l, &mut r);
            dj.master.process(&v.master, SPB, 44100.0, &mut l, &mut r);
            assert_eq!(l, ramp(k * 64));
            assert_eq!(r, ramp(k * 64));
        }
    }

    #[test]
    fn a_repeat_plays_the_last_piece_again_and_lets_go() {
        let mut dj = Dj::new(1, SPB, 44100.0);
        let mut v = Vals::default();
        let mut at = 0;
        let mut run = |dj: &mut Dj, v: &Vals| {
            let (mut l, mut r) = (ramp(at), ramp(at));
            dj.tracks[0].process(&v.tracks[0], 0.0, at as u64, SPB, 44100.0, &mut l, &mut r);
            at += 64;
            (l, ramp(at - 64))
        };
        for _ in 0..100 {
            run(&mut dj, &v);
        }
        v.set(0, Key::Repeat, 0.5);
        // The piece is 1000 frames of a ramp that repeats every 1000: past the
        // way in, it sounds as the input would, away from the joins.
        let pressed = 6400;
        let mut same = 0;
        for k in 0..60 {
            let (l, _) = run(&mut dj, &v);
            let i = k * 64;
            if k > 2 && (i % 1000 > EDGE && i % 1000 < 1000 - 64 - EDGE) {
                assert!((l[0] - ramp(pressed - 1000 + i % 1000)[0]).abs() < 1e-6, "{k}");
                same += 1;
            }
        }
        assert!(same > 20);
        v.set(0, Key::Repeat, 0.0);
        for _ in 0..4 {
            run(&mut dj, &v);
        }
        let (l, live) = run(&mut dj, &v);
        assert_eq!(l, live);
    }

    #[test]
    fn rest_keeps_the_choices() {
        let mut v = Vals::default();
        v.set(1, Key::Side, 2.0);
        v.set(1, Key::Filter, -0.5);
        v.set(0, Key::TapeStop, 1.0);
        v.rest();
        assert_eq!((v.tracks[1].side, v.tracks[1].filter, v.master.tape), (2, 0.0, false));
    }

    #[test]
    fn everything_at_once_stays_finite() {
        let mut dj = Dj::new(2, SPB, 44100.0);
        let mut v = Vals::default();
        for (k, x) in [(Key::Filter, 0.7), (Key::Gate, 1.0), (Key::LowCut, 1.0), (Key::Side, 1.0), (Key::Freeze, 1.0), (Key::MasterFilter, -0.8), (Key::Crossfade, 0.5), (Key::TapeStop, 1.0), (Key::Riser, 1.0)] {
            v.set(0, k, x);
        }
        for k in 0..2000 {
            let (mut l, mut r) = (ramp(k * 64), ramp(k * 64));
            dj.tracks[0].process(&v.tracks[0], v.master.cross, (k * 64) as u64, SPB, 44100.0, &mut l, &mut r);
            dj.master.process(&v.master, SPB, 44100.0, &mut l, &mut r);
            assert!(l.iter().chain(&r).all(|x| x.is_finite() && x.abs() < 4.0), "{k}");
            if k == 1000 {
                v.rest();
            }
        }
    }

    /// What the live effects cost: `cargo test --release -- --ignored cost`.
    #[test]
    #[ignore]
    fn cost() {
        let mut dj = Dj::new(TRACKS, 22050.0, 44100.0);
        let mut v = Vals::default();
        let blocks = 20_000;
        for held in [false, true] {
            if held {
                for t in 0..TRACKS as u8 {
                    for (k, x) in [(Key::Filter, 0.5), (Key::Gate, 1.0), (Key::LowCut, 1.0), (Key::Freeze, 1.0), (Key::Side, 1.0)] {
                        v.set(t, k, x);
                    }
                }
                for (k, x) in [(Key::MasterFilter, -0.5), (Key::Crossfade, 0.5), (Key::TapeStop, 1.0), (Key::Riser, 16.0)] {
                    v.set(0, k, x);
                }
            }
            let start = std::time::Instant::now();
            for n in 0..blocks {
                let (mut l, mut r) = (ramp(n * 64), ramp(n * 64));
                for (t, x) in dj.tracks.iter_mut().zip(&v.tracks) {
                    t.process(x, v.master.cross, (n * 64) as u64, 22050.0, 44100.0, &mut l, &mut r);
                }
                dj.master.process(&v.master, 22050.0, 44100.0, &mut l, &mut r);
                std::hint::black_box((&l, &r));
            }
            let share = start.elapsed().as_secs_f64() / (blocks as f64 * 64.0 / 44100.0);
            println!("{TRACKS} tracks, {}: {:.2} % of one core", if held { "everything on" } else { "at rest" }, share * 100.0);
        }
    }
}
