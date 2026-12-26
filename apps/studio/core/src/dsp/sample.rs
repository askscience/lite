//! A sound file as an instrument: higher and lower over the keys, or cut in
//! slices with one on each key.
//!
//! Files are named as audio clips name theirs, relative to the Files home, and
//! come from the same cache ([`crate::audio`]). Everything is read when the
//! player is built; while it plays it allocates nothing.

use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

use super::synth::{NoteKind, NoteMsg};
use crate::wav::Decoded;

/// Slices one file may have: as many as the piano roll has room for.
pub const MAX_SLICES: usize = 64;
/// Slices closer than this are one (seconds).
const CLOSEST: f64 = 0.03;
/// A slice begins this much before its attack, to have all of it (seconds).
const AHEAD: f64 = 0.002;
/// Notes that sound together at most, and room for the ones being cut short.
const POLY: usize = 16;
const SLOTS: usize = POLY + 8;

/// The file of a voice, and where its owner cut it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SampleConfig {
    /// Relative to the Files home, e.g. `Music/loop.wav`.
    pub src: String,
    /// Where it is cut by hand, in seconds of the file.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cuts: Vec<f64>,
}

/// What the keys play: the `slice` parameter.
pub const KEYS: f64 = 0.0;
pub const ATTACKS: f64 = 1.0;
pub const EQUAL: f64 = 2.0;
pub const BY_HAND: f64 = 3.0;
pub const SLICE: &[&str] = &["Keys", "Attacks", "Equal parts", "By hand"];

static HOME: OnceLock<PathBuf> = OnceLock::new();

/// Where the files are, when it is not the user's home.
pub fn set_home(dir: PathBuf) {
    let _ = HOME.set(dir);
}

pub(super) fn path_of(src: &str) -> Result<PathBuf, String> {
    let home = HOME.get_or_init(|| std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default());
    crate::audio::safe_join(home, src)
}

/// What the file is now: another of the same name is another sound.
pub fn identity(s: Option<&SampleConfig>) -> String {
    s.map(|s| file_identity(&s.src)).unwrap_or_default()
}

pub fn file_identity(src: &str) -> String {
    let file = path_of(src).ok();
    let meta = file.as_ref().and_then(|p| std::fs::metadata(p).ok());
    format!("{file:?} {:?}", meta.map(|m| (m.len(), m.modified().ok())))
}

/// Where the slices of a file of `duration` seconds begin, in seconds. The
/// last ends where the played part does. `None`: the keys play all of it.
/// `onsets`: its attacks and how strong each is.
pub fn cuts(get: impl Fn(&str) -> f64, by_hand: &[f64], onsets: &[(f64, f32)], duration: f64) -> Option<Vec<f64>> {
    let how = get("slice").round();
    if how == KEYS {
        return None;
    }
    let (from, to) = part(&get, duration);
    let mut at: Vec<f64> = if how == EQUAL {
        let n = (get("parts").round() as usize).clamp(1, MAX_SLICES);
        return Some((0..n).map(|i| from + (to - from) * i as f64 / n as f64).collect());
    } else if how == BY_HAND {
        by_hand.iter().copied().filter(|x| x.is_finite()).collect()
    } else {
        // All of them at full, only the ones that stand out at none.
        let least = 32f64.powf(1.0 - get("sense").clamp(0.0, 1.0));
        let mut found: Vec<_> = onsets.iter().map(|o| ((o.0 - AHEAD).max(0.0), o.1)).filter(|o| o.1 as f64 >= least && o.0 > from && o.0 < to).collect();
        // Too many: the strongest.
        found.sort_by(|a, b| b.1.total_cmp(&a.1));
        found.truncate(MAX_SLICES - 1);
        found.into_iter().map(|o| o.0).collect()
    };
    at.retain(|x| *x > from + CLOSEST && *x < to - CLOSEST);
    at.push(from);
    at.sort_by(f64::total_cmp);
    at.dedup_by(|b, a| *b - *a < CLOSEST);
    at.truncate(MAX_SLICES);
    Some(at)
}

/// The part of the file that is played, in seconds.
pub fn part(get: &impl Fn(&str) -> f64, duration: f64) -> (f64, f64) {
    let from = get("start").clamp(0.0, 1.0);
    (from * duration, get("end").clamp(from, 1.0) * duration)
}

/// Eight points of the file around a place between two of its frames.
const TAPS: usize = 8;
const PHASES: usize = 256;

fn table() -> &'static [[f32; TAPS]] {
    static T: OnceLock<Vec<[f32; TAPS]>> = OnceLock::new();
    T.get_or_init(|| {
        (0..=PHASES)
            .map(|p| {
                let frac = p as f64 / PHASES as f64;
                let row: [f64; TAPS] = std::array::from_fn(|k| {
                    let x = k as f64 - 3.0 - frac;
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x) };
                    let w = (std::f64::consts::FRAC_PI_2 * x / 4.0).cos().max(0.0);
                    sinc * w * w
                });
                let sum: f64 = row.iter().sum();
                row.map(|v| (v / sum) as f32)
            })
            .collect()
    })
}

#[inline]
fn read(x: &[f32], at: f64, table: &[[f32; TAPS]]) -> f32 {
    let base = at.floor();
    let row = &table[((at - base) * PHASES as f64).round() as usize];
    let first = base as isize - 3;
    if first >= 0 && first as usize + TAPS <= x.len() {
        let near = &x[first as usize..first as usize + TAPS];
        return near.iter().zip(row).map(|(a, b)| a * b).sum();
    }
    row.iter().enumerate().map(|(k, c)| usize::try_from(first + k as isize).ok().and_then(|i| x.get(i)).map_or(0.0, |v| v * c)).sum()
}

#[derive(Clone, Copy, PartialEq)]
enum Stage {
    Off,
    Attack,
    Decay,
    Release,
}

#[derive(Clone, Copy)]
struct Voice {
    id: u64,
    stage: Stage,
    /// Which came first.
    age: u64,
    env: f64,
    gain: f32,
    /// Frames of the file played, and the part it plays of it.
    pos: f64,
    from: f64,
    len: f64,
    /// How fast without `tune`.
    ratio: f64,
    level: usize,
    /// Going out at once, for one that needs its place: from 1 down.
    cut: Option<f32>,
}

const SILENT: Voice = Voice { id: 0, stage: Stage::Off, age: 0, env: 0.0, gain: 0.0, pos: 0.0, from: 0.0, len: 0.0, ratio: 1.0, level: 0, cut: None };

struct Knobs {
    root: f64,
    tune: f64,
    start: f64,
    end: f64,
    looped: bool,
    reverse: bool,
    whole: bool,
    attack: f64,
    decay: f64,
    sustain: f64,
    release: f64,
    cutoff: f64,
    res: f64,
    vel_amp: f64,
}

pub struct SamplePlayer {
    /// The file at the engine's rate, then at half of it and a quarter: what
    /// is played much higher has nothing above what can be heard.
    files: [Option<Arc<Decoded>>; 3],
    /// The slices in frames: first and length.
    slices: Option<Vec<(f64, f64)>>,
    voices: [Voice; SLOTS],
    knobs: Knobs,
    poly: usize,
    age: u64,
    sr: f64,
    /// The lowpass, one for all: its state for the two sides.
    low: [[f64; 2]; 2],
    /// The coefficient it is at, which goes to its knob's without steps.
    g: f64,
}

impl SamplePlayer {
    /// `sample`: none yet is silence. A file that cannot be read is an error.
    pub fn new(sample: Option<&SampleConfig>, get: impl Fn(&str) -> f64, sr: f64) -> Result<SamplePlayer, String> {
        let mut files = [None, None, None];
        let mut slices = None;
        if let Some(s) = sample.filter(|s| !s.src.is_empty()) {
            let path = path_of(&s.src)?;
            let rate = sr.round() as u32;
            let file = crate::audio::load_at(&path, rate)?;
            let duration = file.frames() as f64 / sr;
            let attacks = if get("slice").round() == ATTACKS { crate::audio::attacks(&path)? } else { Vec::new() };
            slices = cuts(&get, &s.cuts, &attacks, duration).map(|at| {
                let end = part(&get, duration).1;
                at.iter().enumerate().map(|(i, x)| (x * sr, (at.get(i + 1).copied().unwrap_or(end) - x) * sr)).collect()
            });
            if slices.is_none() {
                files[1] = crate::audio::load_at(&path, rate / 2).ok();
                files[2] = crate::audio::load_at(&path, rate / 4).ok();
            }
            files[0] = Some(file);
        }
        table();
        let mut p = SamplePlayer {
            files,
            slices,
            voices: [SILENT; SLOTS],
            knobs: Knobs { root: 57.0, tune: 0.0, start: 0.0, end: 1.0, looped: false, reverse: false, whole: false, attack: 0.001, decay: 0.2, sustain: 1.0, release: 0.05, cutoff: 20_000.0, res: 0.7, vel_amp: 0.7 },
            poly: (get("poly").round() as usize).clamp(1, POLY),
            age: 0,
            sr,
            low: [[0.0; 2]; 2],
            g: 0.0,
        };
        for k in ["root", "tune", "start", "end", "loop", "reverse", "hold", "attack", "decay", "sustain", "release", "cutoff", "res", "vel_amp"] {
            p.set_param(k, get(k));
        }
        p.g = p.coefficient();
        Ok(p)
    }

    /// What is not here is read when the player is built.
    pub fn set_param(&mut self, key: &str, v: f64) {
        if !v.is_finite() {
            return;
        }
        let k = &mut self.knobs;
        match key {
            "root" => k.root = v.round(),
            "tune" => k.tune = v.clamp(-24.0, 24.0),
            "start" => k.start = v.clamp(0.0, 1.0),
            "end" => k.end = v.clamp(0.0, 1.0),
            "loop" => k.looped = v >= 0.5,
            "reverse" => k.reverse = v >= 0.5,
            "hold" => k.whole = v >= 0.5,
            "attack" => k.attack = v.max(0.0),
            "decay" => k.decay = v.max(0.001),
            "sustain" => k.sustain = v.clamp(0.0, 1.0),
            "release" => k.release = v.max(0.001),
            "cutoff" => k.cutoff = v.clamp(20.0, 20_000.0),
            "res" => k.res = v.clamp(0.4, 20.0),
            "vel_amp" => k.vel_amp = v.clamp(0.0, 1.0),
            _ => {}
        }
    }

    pub fn is_active(&self) -> bool {
        self.voices.iter().any(|v| v.stage != Stage::Off)
    }

    pub fn all_off(&mut self) {
        for v in self.voices.iter_mut().filter(|v| v.stage != Stage::Off) {
            v.stage = Stage::Release;
            // One that plays to its end was not waiting for this.
            if self.knobs.whole {
                v.cut = v.cut.or(Some(1.0));
            }
        }
    }

    fn on(&mut self, id: u64, freq: f64, velocity: f64) {
        let Some(file) = &self.files[0] else { return };
        let k = &self.knobs;
        let above = 69.0 + 12.0 * (freq.max(1e-3) / 440.0).log2() - k.root;
        let (from, len, ratio) = match &self.slices {
            Some(s) => {
                let Some((from, len)) = usize::try_from(above.round() as i64).ok().and_then(|i| s.get(i)) else { return };
                (*from, *len, 1.0)
            }
            None => {
                let n = file.frames() as f64;
                (k.start * n, (k.end - k.start) * n, (above / 12.0).exp2())
            }
        };
        if len < 2.0 {
            return;
        }
        let fast = ratio * (k.tune / 12.0).exp2();
        let want = if fast >= 3.0 { 2 } else { usize::from(fast >= 1.5) };
        let level = if self.files[want].is_some() { want } else { 0 };
        let gain = (1.0 - k.vel_amp + k.vel_amp * velocity.clamp(0.0, 1.0)) as f32;
        // One more than may sound: the oldest gives up its place.
        let sounding = self.voices.iter().filter(|v| v.stage != Stage::Off && v.cut.is_none()).count();
        if sounding >= self.poly {
            if let Some(v) = self.voices.iter_mut().filter(|v| v.stage != Stage::Off && v.cut.is_none()).min_by_key(|v| v.age) {
                v.cut = Some(1.0);
            }
        }
        let free = self.voices.iter().position(|v| v.stage == Stage::Off).unwrap_or_else(|| (0..SLOTS).min_by_key(|i| self.voices[*i].age).unwrap_or(0));
        self.age += 1;
        self.voices[free] = Voice { id, stage: Stage::Attack, age: self.age, env: 0.0, gain, pos: 0.0, from, len, ratio, level, cut: None };
    }

    fn coefficient(&self) -> f64 {
        (std::f64::consts::PI * (self.knobs.cutoff / self.sr).min(0.49)).tan()
    }

    pub fn render(&mut self, l: &mut [f32], r: &mut [f32], msgs: &[NoteMsg], frames: usize) {
        let (mut done, mut next) = (0, 0);
        while done < frames {
            while let Some(m) = msgs.get(next).filter(|m| m.at <= done) {
                match m.kind {
                    NoteKind::On { freq, velocity } => self.on(m.id, freq, velocity),
                    NoteKind::Off if !self.knobs.whole => {
                        for v in self.voices.iter_mut().filter(|v| v.id == m.id && v.stage != Stage::Off) {
                            v.stage = Stage::Release;
                        }
                    }
                    NoteKind::Off => {}
                }
                next += 1;
            }
            let to = msgs.get(next).map_or(frames, |m| m.at.clamp(done + 1, frames));
            for i in 0..SLOTS {
                if self.voices[i].stage != Stage::Off {
                    self.voice(i, &mut l[done..to], &mut r[done..to]);
                }
            }
            done = to;
        }
        self.filter(&mut l[..frames], &mut r[..frames]);
    }

    fn voice(&mut self, i: usize, l: &mut [f32], r: &mut [f32]) {
        let (k, sr) = (&self.knobs, self.sr);
        let mut v = self.voices[i];
        let Some(file) = &self.files[v.level] else { return };
        let (left, right) = (&file.channels[0], file.channels.get(1));
        // The file at this level has a half or a quarter of the frames.
        let scale = 1.0 / (1 << v.level) as f64;
        let step = v.ratio * (k.tune / 12.0).exp2();
        let rise = if k.attack > 0.0 { 1.0 / (k.attack * sr) } else { 1.0 };
        let to_sustain = (-5.0 / (k.decay * sr)).exp();
        let away = (-6.9 / (k.release * sr)).exp();
        let looped = k.looped && !k.whole;
        // Ends and seams are never a click.
        let edge = (0.003 * sr * step).min(v.len / 4.0);
        let seam = (0.010 * sr).min(v.len / 4.0);
        let gone = (1.0 / (0.004 * sr)) as f32;
        let plain = step == 1.0 && v.level == 0;
        let table = table();
        let place = |pos: f64| (if k.reverse { v.from + v.len - 1.0 - pos } else { v.from + pos }) * scale;
        let get = |x: &[f32], at: f64| if plain && at.fract() == 0.0 { usize::try_from(at as i64).ok().and_then(|i| x.get(i)).copied().unwrap_or(0.0) } else { read(x, at, table) };
        for (l, r) in l.iter_mut().zip(r.iter_mut()) {
            match v.stage {
                Stage::Attack => {
                    v.env += rise;
                    if v.env >= 1.0 {
                        (v.env, v.stage) = (1.0, Stage::Decay);
                    }
                }
                Stage::Decay => v.env = k.sustain + (v.env - k.sustain) * to_sustain,
                Stage::Release => {
                    v.env *= away;
                    if v.env < 1e-4 {
                        v.stage = Stage::Off;
                    }
                }
                Stage::Off => {}
            }
            let mut g = v.env as f32 * v.gain;
            if let Some(c) = &mut v.cut {
                *c -= gone;
                if *c <= 0.0 {
                    v.stage = Stage::Off;
                }
                g *= c.max(0.0);
            }
            if v.stage == Stage::Off {
                break;
            }
            let at = place(v.pos);
            let (mut a, mut b) = (get(left, at), 0.0);
            if let Some(x) = right {
                b = get(x, at);
            }
            let rest = v.len - v.pos;
            if looped {
                if rest < seam {
                    // The way back to the start is half this, half that.
                    let (again, t) = (place(seam - rest), (1.0 - rest / seam) as f32);
                    a += (get(left, again) - a) * t;
                    if let Some(x) = right {
                        b += (get(x, again) - b) * t;
                    }
                }
            } else if rest < edge {
                g *= (rest / edge) as f32;
            }
            *l += a * g;
            *r += if right.is_some() { b } else { a } * g;
            v.pos += step;
            if v.pos >= v.len {
                if looped {
                    v.pos = seam + (v.pos - v.len) % (v.len - seam);
                } else {
                    v.stage = Stage::Off;
                    break;
                }
            }
        }
        self.voices[i] = v;
    }

    fn filter(&mut self, l: &mut [f32], r: &mut [f32]) {
        let to = self.coefficient();
        // All the way up it is not there.
        let open = |g: f64| g >= (std::f64::consts::PI * (19_990.0 / self.sr).min(0.49)).tan();
        if open(to) && open(self.g) {
            self.low = [[0.0; 2]; 2];
            self.g = to;
            return;
        }
        let by = (to - self.g) / l.len().max(1) as f64;
        let damp = 1.0 / self.knobs.res;
        let mut g = self.g;
        for (l, r) in l.iter_mut().zip(r.iter_mut()) {
            g += by;
            let a1 = 1.0 / (1.0 + g * (g + damp));
            for (x, s) in [l, r].into_iter().zip(self.low.iter_mut()) {
                let v3 = *x as f64 - s[1];
                let v1 = a1 * (s[0] + g * v3);
                let v2 = s[1] + g * v1;
                *s = [2.0 * v1 - s[0], 2.0 * v2 - s[1]];
                *x = v2 as f32;
            }
        }
        self.g = to;
        for v in self.low.iter_mut().flatten().filter(|v| v.abs() < 1e-15) {
            *v = 0.0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(p: &'static [(&'static str, f64)]) -> impl Fn(&str) -> f64 {
        let d = crate::voices::kind_params("sample");
        move |k| p.iter().find(|x| x.0 == k).map_or(d[k], |x| x.1)
    }

    #[test]
    fn where_a_file_is_cut() {
        let hits = [(0.0, 9.0f32), (1.0, 2.0), (1.01, 3.0), (2.0, 20.0), (3.0, 8.0)];
        assert_eq!(cuts(with(&[]), &[], &hits, 4.0), None);
        let near = |a: Option<Vec<f64>>, b: &[f64]| {
            let a = a.unwrap();
            assert!(a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-9), "{a:?} for {b:?}");
        };
        // The two close ones are one.
        near(cuts(with(&[("slice", 1.0)]), &[], &hits, 4.0), &[0.0, 0.998, 1.998, 2.998]);
        near(cuts(with(&[("slice", 1.0), ("sense", 0.2)]), &[], &hits, 4.0), &[0.0, 1.998]);
        near(cuts(with(&[("slice", 1.0), ("start", 0.4), ("end", 0.7)]), &[], &hits, 4.0), &[1.6, 1.998]);
        near(cuts(with(&[("slice", 2.0), ("parts", 4.0), ("start", 0.5)]), &[], &hits, 4.0), &[2.0, 2.5, 3.0, 3.5]);
        near(cuts(with(&[("slice", 3.0)]), &[3.5, 0.5, f64::NAN, 9.0], &hits, 4.0), &[0.0, 0.5, 3.5]);
        let many: Vec<(f64, f32)> = (0..500).map(|i| (i as f64 * 0.1, 1.0 + (i % 7) as f32)).collect();
        assert_eq!(cuts(with(&[("slice", 1.0)]), &[], &many, 50.0).unwrap().len(), MAX_SLICES);
    }

    fn player(p: &'static [(&'static str, f64)], x: Vec<f32>) -> SamplePlayer {
        let mut s = SamplePlayer::new(None, with(p), 48_000.0).unwrap();
        s.files[0] = Some(Arc::new(Decoded { sample_rate: 48_000, channels: vec![x] }));
        s
    }

    fn play(s: &mut SamplePlayer, key: f64, held: usize, frames: usize) -> Vec<f32> {
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        let freq = 440.0 * ((key - 69.0) / 12.0f64).exp2();
        for (b, (l, r)) in l.chunks_mut(64).zip(r.chunks_mut(64)).enumerate() {
            let n = l.len();
            let msg = |at: usize, kind| (at / 64 == b).then_some(NoteMsg { at: at % 64, id: 1, pad: 0, kind });
            let m: Vec<NoteMsg> = [msg(0, NoteKind::On { freq, velocity: 1.0 }), msg(held, NoteKind::Off)].into_iter().flatten().collect();
            s.render(l, r, &m, n);
        }
        assert_eq!(l, r);
        l
    }

    fn tone(hz: f64, frames: usize) -> Vec<f32> {
        (0..frames).map(|i| ((i as f64 / 48_000.0 * hz * std::f64::consts::TAU).sin() * 0.5) as f32).collect()
    }

    /// Crossings of zero upwards, a second.
    fn hz(x: &[f32]) -> f64 {
        x.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count() as f64 * 48_000.0 / x.len() as f64
    }

    #[test]
    fn the_keys_play_it_higher_and_lower() {
        let same = play(&mut player(&[], tone(500.0, 48_000)), 57.0, 40_000, 9_600);
        // At its own pitch it is the file, sample by sample.
        assert!(same[4_800..].iter().zip(&tone(500.0, 48_000)[4_800..]).all(|(a, b)| (a - b).abs() < 1e-4));
        for (key, want) in [(69.0, 1000.0), (45.0, 250.0), (64.0, 749.2)] {
            let x = play(&mut player(&[], tone(500.0, 48_000)), key, 40_000, 9_600);
            assert!((hz(&x) - want).abs() < 8.0, "{key}: {} for {want}", hz(&x));
        }
        // Gone after the note, and at the end of the file.
        let x = play(&mut player(&[], tone(500.0, 48_000)), 57.0, 4_800, 12_000);
        assert!(x[9_600..].iter().all(|v| v.abs() < 1e-3));
        let mut s = player(&[("hold", 1.0)], tone(500.0, 9_600));
        let x = play(&mut s, 57.0, 100, 12_000);
        assert!(x[9_000..9_300].iter().any(|v| v.abs() > 0.4) && x[9_600..].iter().all(|v| *v == 0.0) && !s.is_active());
    }

    #[test]
    fn a_loop_goes_on_without_a_click() {
        let x = play(&mut player(&[("loop", 1.0)], tone(500.0, 5_000)), 57.0, 40_000, 40_000);
        let most = 0.5 * 500.0 * std::f32::consts::TAU / 48_000.0;
        for (i, w) in x.windows(2).enumerate().skip(100) {
            assert!((w[1] - w[0]).abs() < most * 2.0, "a jump of {} at {i}", w[1] - w[0]);
        }
        assert!(x[30_000..].iter().any(|v| v.abs() > 0.3));
    }

    #[test]
    fn one_at_a_time_and_backwards() {
        let mut s = player(&[("poly", 1.0), ("hold", 1.0)], tone(500.0, 48_000));
        play(&mut s, 57.0, 9_000, 640);
        play(&mut s, 57.0, 9_000, 640);
        assert_eq!(s.voices.iter().filter(|v| v.stage != Stage::Off).count(), 1);
        let ramp: Vec<f32> = (0..4_800).map(|i| i as f32 / 4_800.0).collect();
        let x = play(&mut player(&[("reverse", 1.0)], ramp), 57.0, 4_800, 4_600);
        assert!(x[100] > 0.95 && x[2_400] > 0.45 && x[2_400] < 0.55 && x[4_500] < 0.1, "{} {} {}", x[100], x[2_400], x[4_500]);
    }

    #[test]
    fn the_filter_takes_the_top_away() {
        let loud = |p| play(&mut player(p, tone(6_000.0, 48_000)), 57.0, 40_000, 9_600)[4_800..].iter().fold(0.0f32, |m, v| m.max(v.abs()));
        assert!(loud(&[]) > 0.49);
        assert!(loud(&[("cutoff", 600.0)]) < 0.01);
    }
}
