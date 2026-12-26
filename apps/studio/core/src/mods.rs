//! Modulators: an LFO, a row of steps, an envelope or a follower that moves
//! knobs of its track, round the value they stand at or their line gives.
//!
//! They are part of the track ([`ArrangementTrack::mods`]) and name knobs the
//! way lines do. [`resolved`] writes them into the track's lines once, before
//! anything plays or is recorded; from there on every reader of a line has
//! them, live and in the export. LFO, steps and envelope are functions of the
//! beat alone, so clips stay recordable. A follower needs the sound of its
//! strip: it moves the track's own effects and fader, not its instruments.

use std::borrow::Cow;
use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::dsp::BLOCK;
use crate::engine::{Arrangement, ArrangementTrack, AutomationLane};
use crate::voices::{choice, def, logdef, ParamDef};

/// Modulators a track can have.
pub const MAX_MODS: usize = 8;
/// Knobs one can move.
pub const MAX_TO: usize = 8;
pub const KINDS: &[&str] = &["lfo", "steps", "envelope", "follower"];
/// The lengths an LFO's turn or a step can have, in beats.
pub const LENGTHS: [f64; 11] = [0.125, 0.25, 0.5, 0.75, 1.0, 1.5, 2.0, 4.0, 8.0, 16.0, 32.0];
const LENGTH_NAMES: &[&str] = &["1/32", "1/16", "1/8", "1/8 \u{b7}", "1/4", "1/4 \u{b7}", "1/2", "1/1", "2/1", "4/1", "8/1"];
pub const WAVES: &[&str] = &["Sine", "Triangle", "Saw", "Square", "Random"];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Modulator {
    pub kind: String,
    pub params: HashMap<String, f64>,
    /// What the steps are, 0 to 1.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<f64>,
    /// The track a follower listens to in place of its own.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    pub to: Vec<ModTo>,
    pub bypass: bool,
}

/// A knob it moves, by the name a line would have, and how far: 1 is the
/// knob's whole travel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ModTo {
    pub param: String,
    pub amount: f64,
}

static LFO: &[ParamDef] = &[
    choice("wave", "Wave", "LFO", 0.0, WAVES),
    choice("length", "Length", "LFO", 7.0, LENGTH_NAMES),
    def("phase", "Phase", "LFO", 0.0, 1.0, 0.01, 0.0),
];
static STEPS: &[ParamDef] = &[choice("length", "Length", "Steps", 1.0, LENGTH_NAMES), def("glide", "Glide", "Steps", 0.0, 1.0, 0.01, 0.0)];
static ENVELOPE: &[ParamDef] = &[
    logdef("attack", "Attack", "Envelope", 0.001, 5.0, 0.001, 0.005),
    logdef("decay", "Decay", "Envelope", 0.005, 10.0, 0.001, 0.3),
    def("sustain", "Sustain", "Envelope", 0.0, 1.0, 0.01, 0.0),
    logdef("release", "Release", "Envelope", 0.005, 10.0, 0.001, 0.3),
];
static FOLLOWER: &[ParamDef] = &[
    def("gain", "Gain", "Follower", 0.0, 24.0, 0.5, 6.0),
    logdef("attack", "Attack", "Follower", 0.001, 1.0, 0.001, 0.005),
    logdef("release", "Release", "Follower", 0.01, 4.0, 0.001, 0.15),
];

pub fn param_defs(kind: &str) -> &'static [ParamDef] {
    match kind {
        "lfo" => LFO,
        "steps" => STEPS,
        "envelope" => ENVELOPE,
        "follower" => FOLLOWER,
        _ => &[],
    }
}

pub fn label(kind: &str) -> &'static str {
    match kind {
        "steps" => "Steps",
        "envelope" => "Envelope",
        "follower" => "Follower",
        _ => "LFO",
    }
}

/// A new one, moving nothing yet.
pub fn new(kind: &str) -> Modulator {
    let steps = if kind == "steps" { (0..8).map(|i| if i % 2 == 0 { 1.0 } else { 0.25 }).collect() } else { Vec::new() };
    Modulator { kind: kind.into(), params: param_defs(kind).iter().map(|d| (d.key.to_string(), d.default)).collect(), steps, ..Modulator::default() }
}

impl Modulator {
    pub fn get(&self, key: &str) -> f64 {
        let d = param_defs(&self.kind).iter().find(|d| d.key == key);
        let v = self.params.get(key).copied().filter(|v| v.is_finite());
        d.map_or(0.0, |d| v.unwrap_or(d.default).clamp(d.min, d.max))
    }

    fn is_on(&self) -> bool {
        !self.bypass && self.to.iter().any(|t| t.amount != 0.0)
    }

    pub fn follows(&self) -> bool {
        self.kind == "follower" && self.is_on()
    }

    /// Whether it can move the knob a line would call `path`.
    pub fn may(&self, path: &str) -> bool {
        !path.starts_with("master.") && (self.kind != "follower" || !path.starts_with("voice."))
    }

    /// What it is at a beat; `nth`: its place in the track.
    fn source(&self, nth: usize, bpm: f64) -> Source {
        let beats = LENGTHS[(self.get("length").round() as usize).min(LENGTHS.len() - 1)];
        let long = |k: &str| self.get(k) * bpm / 60.0;
        match self.kind.as_str() {
            "steps" => Source::Steps { beats, glide: self.get("glide"), values: self.steps.iter().take(64).map(|v| v.clamp(0.0, 1.0)).collect() },
            "envelope" => Source::Envelope { attack: long("attack"), decay: long("decay"), sustain: self.get("sustain"), release: long("release"), notes: Vec::new() },
            "follower" => Source::Follower { nth: nth as u8 },
            _ => Source::Lfo { wave: self.get("wave").round() as u8, beats, phase: self.get("phase") },
        }
    }
}

/// Whether the sound of a track's strip depends on more than its clips: such
/// a track is not recorded whole.
pub fn listens(t: &ArrangementTrack) -> bool {
    t.mods.iter().take(MAX_MODS).any(|m| m.follows())
}

/* ── in a line ──────────────────────────────────────────────── */

/// A modulator as it moves one line. Times are in beats.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub enum Source {
    Lfo { wave: u8, beats: f64, phase: f64 },
    Steps { beats: f64, glide: f64, values: Vec<f64> },
    /// Started by each note: from, to.
    Envelope { attack: f64, decay: f64, sustain: f64, release: f64, notes: Vec<(f64, f64)> },
    Follower { nth: u8 },
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LaneMod {
    pub amount: f64,
    pub by: Source,
}

fn random(n: i64) -> f64 {
    let x = (n as u64).wrapping_add(0x9E37_79B9_7F4A_7C15).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    let x = (x ^ x >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((x ^ x >> 31) >> 11) as f64 / (1u64 << 53) as f64 * 2.0 - 1.0
}

impl Source {
    /// -1 to 1 for an LFO, 0 to 1 for the others.
    pub fn at(&self, beat: f64, heard: &[f64; MAX_MODS]) -> f64 {
        match self {
            Source::Lfo { wave, beats, phase } => {
                let turn = beat / beats + phase;
                let x = turn - turn.floor();
                match wave {
                    0 => (x * std::f64::consts::TAU).sin(),
                    1 => 1.0 - 4.0 * ((x + 0.25).fract() - 0.5).abs(),
                    2 => 2.0 * x - 1.0,
                    3 => if x < 0.5 { 1.0 } else { -1.0 },
                    _ => random(turn.floor() as i64),
                }
            }
            Source::Steps { beats, glide, values } => {
                let Some(n) = Some(values.len() as i64).filter(|n| *n > 0) else { return 0.0 };
                let turn = beat / beats;
                let (i, x) = (turn.floor() as i64, turn - turn.floor());
                let now = values[i.rem_euclid(n) as usize];
                // It glides into a step from the one before.
                if x >= *glide {
                    return now;
                }
                let was = values[(i - 1).rem_euclid(n) as usize];
                was + (now - was) * x / glide
            }
            Source::Envelope { attack, decay, sustain, release, notes } => {
                let i = notes.partition_point(|n| n.0 <= beat);
                let Some((from, to)) = i.checked_sub(1).map(|i| notes[i]) else { return 0.0 };
                let held = |t: f64| if t < *attack { t / attack } else { sustain + (1.0 - sustain) * (1.0 - (t - attack) / decay).max(0.0) };
                if beat < to {
                    return held(beat - from);
                }
                held(to - from) * (1.0 - (beat - to) / release).max(0.0)
            }
            Source::Follower { nth } => heard[*nth as usize % MAX_MODS],
        }
    }
}

/// A knob's travel.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub min: f64,
    pub max: f64,
    pub log: bool,
}

impl Span {
    pub fn of(d: Option<&ParamDef>) -> Span {
        d.map_or(Span { min: 0.0, max: 1.0, log: false }, |d| Span { min: d.min, max: d.max, log: d.log && d.min > 0.0 })
    }

    pub fn plain(min: f64, max: f64) -> Span {
        Span { min, max, log: false }
    }

    /// `v` moved by a part of the travel.
    pub fn moved(&self, v: f64, by: f64) -> f64 {
        let v = v.clamp(self.min, self.max);
        let to = if self.log { v * (self.max / self.min).powf(by) } else { v + (self.max - self.min) * by };
        to.clamp(self.min, self.max)
    }
}

/// How far the modulators of a line push it at a beat.
pub fn push(mods: &[LaneMod], beat: f64, heard: &[f64; MAX_MODS]) -> f64 {
    mods.iter().map(|m| m.amount * m.by.at(beat, heard)).sum()
}

/// The arrangement with every track's modulators written in its lines; as it
/// is when there are none.
pub fn resolved(a: &Arrangement) -> Cow<'_, Arrangement> {
    if a.tracks.iter().all(|t| t.mods.is_empty()) {
        return Cow::Borrowed(a);
    }
    let mut out = a.clone();
    for (t, own) in out.tracks.iter_mut().zip(&a.tracks) {
        t.automation.lanes.iter_mut().for_each(|l| l.mods.clear());
        let mut notes: Option<Vec<(f64, f64)>> = None;
        for (nth, m) in own.mods.iter().enumerate().take(MAX_MODS).filter(|(_, m)| m.is_on()) {
            for to in m.to.iter().take(MAX_TO).filter(|to| to.amount != 0.0 && m.may(&to.param)) {
                let mut by = m.source(nth, a.bpm);
                // An instrument's own notes are found by its clip.
                if let (Source::Envelope { notes: n, .. }, false) = (&mut by, to.param.starts_with("voice.")) {
                    n.clone_from(notes.get_or_insert_with(|| crate::engine::track_notes(a, &own.id)));
                }
                crate::edit::lane_for(t, &to.param).mods.push(LaneMod { amount: to.amount.clamp(-1.0, 1.0), by });
            }
        }
        // Left by modulators that went.
        t.automation.lanes.retain(|l| !l.points.is_empty() || !l.mods.is_empty());
    }
    Cow::Owned(out)
}

/// What moves each knob, for a window that shows it: track, path, by what.
pub fn moving(a: &Arrangement) -> Vec<(usize, String, Vec<LaneMod>)> {
    let Cow::Owned(a) = resolved(a) else { return Vec::new() };
    let lanes = a.tracks.into_iter().enumerate().flat_map(|(t, tr)| tr.automation.lanes.into_iter().map(move |l| (t, l)));
    lanes.filter(|(_, l)| !l.mods.is_empty()).map(|(t, l)| (t, l.param, l.mods)).collect()
}

impl AutomationLane {
    /// Whether it moves its knob at all.
    pub fn moves(&self) -> bool {
        !self.points.is_empty() || !self.mods.is_empty()
    }
}

/* ── followers ──────────────────────────────────────────────── */

/// The slot of a follower among what a strip listens to ([`crate::route`]):
/// after its effects'.
pub const EAR: usize = 128;

struct Ear {
    nth: usize,
    gain: f64,
    attack: f64,
    release: f64,
}

/// The followers of a strip and how loud each hears it, 0 to 1.
#[derive(Default)]
pub struct Ears {
    list: Vec<Ear>,
    pub heard: [f64; MAX_MODS],
}

impl Ears {
    pub fn of(t: &ArrangementTrack, sr: f64) -> Ears {
        // One block's share of the way there.
        let part = |secs: f64| 1.0 - (-(BLOCK as f64) / (secs * sr)).exp();
        let list = t.mods.iter().enumerate().take(MAX_MODS).filter(|(_, m)| m.follows());
        Ears { list: list.map(|(nth, m)| Ear { nth, gain: 10f64.powf(m.get("gain") / 20.0), attack: part(m.get("attack")), release: part(m.get("release")) }).collect(), heard: [0.0; MAX_MODS] }
    }

    /// Hears a block: the strip's own, or what `key` gives for a follower.
    pub fn listen<'a>(&mut self, l: &[f32], r: &[f32], key: impl Fn(usize) -> Option<&'a [[f32; BLOCK]; 2]>) {
        for e in &self.list {
            let peak = |l: &[f32], r: &[f32]| l.iter().chain(r).fold(0.0f32, |m, x| m.max(x.abs())) as f64;
            let now = match key(EAR + e.nth) {
                Some(k) => peak(&k[0][..l.len()], &k[1][..l.len()]),
                None => peak(l, r),
            };
            let to = (now * e.gain).min(1.0);
            let v = &mut self.heard[e.nth];
            // A block cut short moves it by its share.
            let part = if to > *v { e.attack } else { e.release } * l.len() as f64 / BLOCK as f64;
            *v += (to - *v) * part;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEAF: [f64; MAX_MODS] = [0.0; MAX_MODS];

    #[test]
    fn sources_have_their_shapes() {
        let lfo = |wave, b: f64| Source::Lfo { wave, beats: 4.0, phase: 0.0 }.at(b, &DEAF);
        for w in 0..5 {
            assert!((0..400).all(|i| lfo(w, i as f64 * 0.037).abs() <= 1.0), "{w}");
        }
        assert!((lfo(0, 1.0) - 1.0).abs() < 1e-9 && (lfo(1, 1.0) - 1.0).abs() < 1e-9 && (lfo(1, 3.0) + 1.0).abs() < 1e-9 && lfo(1, 0.0).abs() < 1e-9);
        assert_eq!((lfo(3, 1.0), lfo(3, 3.0), lfo(2, 0.0)), (1.0, -1.0, -1.0));
        assert!(lfo(4, 1.0) == lfo(4, 3.9) && lfo(4, 1.0) != lfo(4, 4.1));

        let s = Source::Steps { beats: 1.0, glide: 0.5, values: vec![0.0, 1.0] };
        assert_eq!((s.at(0.75, &DEAF), s.at(1.25, &DEAF), s.at(1.5, &DEAF), s.at(2.0, &DEAF)), (0.0, 0.5, 1.0, 1.0));

        let e = Source::Envelope { attack: 0.5, decay: 1.0, sustain: 0.5, release: 1.0, notes: vec![(1.0, 5.0), (8.0, 9.0)] };
        let at = |b| e.at(b, &DEAF);
        assert_eq!((at(0.5), at(1.25), at(1.5), at(4.0), at(5.5), at(7.0), at(8.5)), (0.0, 0.5, 1.0, 0.5, 0.25, 0.0, 1.0));
    }

    #[test]
    fn a_window_sees_what_moves() {
        let mut a = Arrangement { tracks: vec![ArrangementTrack { id: "t".into(), ..Default::default() }], ..Default::default() };
        assert!(moving(&a).is_empty());
        let mut m = new("lfo");
        m.to = vec![ModTo { param: "track.pan".into(), amount: 0.5 }];
        a.tracks[0].mods = vec![new("steps"), m];
        let seen = moving(&a);
        assert_eq!((seen.len(), seen[0].0, seen[0].1.as_str(), seen[0].2[0].amount), (1, 0, "track.pan", 0.5));
    }

    #[test]
    fn a_knob_moves_along_its_own_travel() {
        let hz = Span { min: 20.0, max: 20_000.0, log: true };
        assert!((hz.moved(200.0, 1.0 / 3.0) - 2000.0).abs() < 1e-6);
        assert_eq!((hz.moved(200.0, 1.0), Span::plain(-1.0, 1.0).moved(0.0, 0.25), Span::plain(0.0, 2.0).moved(1.0, -1.0)), (20_000.0, 0.5, 0.0));
    }
}
