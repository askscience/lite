//! The Studio engine: the JSON contract (patterns, arrangements), note
//! scheduling, and the per-voice instrument channels.
//!
//! A [`TrackConfig`] (one pattern) becomes a set of channels — one per voice,
//! each a full instrument plus its insert chain — rendered block by block with
//! sample-accurate notes. Device automation and Grid modulation are applied to
//! live processors at control rate. Patterns repeat to fill their clip.
//!
//! Mixing (tracks, sends, returns, master, loudness) lives in
//! [`crate::mix`]; audio clips in [`crate::audio`].
//!
//! The JSON contract stays backward compatible; new fields are additive.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::mods::{self, LaneMod, Modulator, Source, Span};
use crate::dsp::drums::Drum;
use crate::dsp::fx::{Effect, EffectKind};
use crate::dsp::loudness;
use crate::dsp::sample::SamplePlayer;
use crate::dsp::sampler::Sampler;
use crate::dsp::synth::{NoteKind, NoteMsg, Synth};
use crate::dsp::util::Smoother;
use crate::dsp::{BLOCK, SR};
use crate::grid::{self, GridPatch, GridSynth};
use crate::notefx;
use crate::voices;
use crate::wav::encode_wav_bits;

/// Rendered sample rate (CD rate — the WAV contract every existing row uses).
pub const SAMPLE_RATE: f64 = SR;

/// Output sample rate from a config's `fx.sample_rate`.
///
/// The whole DSP layer is sample-rate-aware (oscillators take the rate per
/// tick; envelopes, filters, drums, effects and the master chain derive their
/// coefficients from the rate they are built with), so any rate in a sane
/// range renders correctly. Default is 44.1 kHz.
fn output_sr(fx: &HashMap<String, f64>) -> f64 {
    match fx.get("sample_rate").copied() {
        Some(v) if (8_000.0..=192_000.0).contains(&v) => v.round(),
        _ => SAMPLE_RATE,
    }
}

/// Output bit depth from a config's `fx.wav_bits` (16 default, 24 opt-in).
fn output_bits(fx: &HashMap<String, f64>) -> u16 {
    match fx.get("wav_bits").copied().map(|v| v.round() as i64) {
        Some(24) => 24,
        _ => 16,
    }
}

/* ═══════════════════════════════════════════════════════════════
   Config — the JSON contract shared by tools, routes and the UI
   ═══════════════════════════════════════════════════════════════ */

/// A single melodic note override placed at a specific step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoteOverride {
    pub step: u32,
    /// Note length in steps (piano-roll bars); 1 = a single 16th-note step.
    #[serde(default = "default_note_length")]
    pub length: u32,
    pub degree: i32,
    pub octave: i32,
    /// Per-note strike velocity in 0.05–1.0; `None` uses the pattern default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub velocity: Option<f64>,
    /// Played notes are not on the grid: how far from `step` this one starts,
    /// in steps (-0.5 to 1).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub nudge: f64,
    /// The exact length in steps, when it is not `length`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exact: Option<f64>,
}

impl NoteOverride {
    /// A note as it was played: `start` and `length` in steps.
    pub fn played(start: f64, length: f64, degree: i32, octave: i32, velocity: f64) -> NoteOverride {
        let step = start.max(0.0).round();
        let nudge = start.max(0.0) - step;
        let whole = length.round().max(1.0);
        NoteOverride {
            step: step as u32,
            length: whole as u32,
            degree,
            octave,
            velocity: Some(velocity.clamp(0.05, 1.0)),
            nudge: if nudge.abs() < 0.004 { 0.0 } else { nudge },
            exact: ((length - whole).abs() > 0.004).then_some(length.max(0.05)),
        }
    }
}

impl NoteOverride {
    /// How long it is, in steps.
    pub fn steps(&self) -> f64 {
        self.exact.filter(|l| *l > 0.0).unwrap_or(self.length.max(1) as f64)
    }

    /// Where it starts, in steps.
    pub fn at(&self) -> f64 {
        self.step as f64 + off_grid(self)
    }

    /// The same note from `start` on, `length` long, both in steps and on any
    /// grid. Its step is the one it starts in, so that the last part of a
    /// pattern is still inside.
    pub fn placed(&self, start: f64, length: f64) -> NoteOverride {
        let (step, after) = whole(start.max(0.0));
        let long = length.round().max(1.0);
        NoteOverride { step: step as u32, nudge: after, length: long as u32, exact: ((length - long).abs() > 0.004).then_some(length.max(0.05)), ..self.clone() }
    }
}

fn default_note_length() -> u32 {
    1
}

impl Default for NoteOverride {
    fn default() -> Self {
        Self { step: 0, length: 1, degree: 0, octave: 0, velocity: None, nudge: 0.0, exact: None }
    }
}

/// One insert effect in a voice's device chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectConfig {
    #[serde(default = "default_fx_kind")]
    pub kind: String,
    pub params: HashMap<String, f64>,
    /// When true the effect is skipped during rendering.
    pub bypass: bool,
    /// The track it listens to in place of its own input (an effect of a
    /// track that [`crate::fx::listens`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    /// The response of a `convolution` whose space is "File", relative to the
    /// Files home.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// What a plug-in keeps, as it wrote it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

fn default_fx_kind() -> String {
    "distortion".into()
}

impl Default for EffectConfig {
    fn default() -> Self {
        Self { kind: "distortion".into(), params: HashMap::new(), bypass: false, side: None, file: None, state: None }
    }
}

/// One MIDI (note-processing) effect applied before synthesis.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MidiFxConfig {
    #[serde(default = "default_midi_fx_kind")]
    pub kind: String,
    pub params: HashMap<String, f64>,
}

fn default_midi_fx_kind() -> String {
    "transpose".into()
}

impl Default for MidiFxConfig {
    fn default() -> Self {
        Self { kind: "transpose".into(), params: HashMap::new() }
    }
}

/// One pad in a `drumkit` voice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PadConfig {
    #[serde(default = "default_pad_name")]
    pub name: String,
    #[serde(default = "default_kind")]
    pub kind: String,
    /// Optional per-pad parameter overrides.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub params: HashMap<String, f64>,
    /// Its level (1: as the drum comes) and place, before the kit's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pan: Option<f32>,
    /// Effects on this pad alone, before the kit's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fx: Vec<EffectConfig>,
}

fn default_pad_name() -> String {
    "Pad".into()
}

impl Default for PadConfig {
    fn default() -> Self {
        Self { name: "Pad".into(), kind: "kick".into(), params: HashMap::new(), level: None, pan: None, fx: Vec::new() }
    }
}

/// One destination mapped onto a macro knob.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MacroAssignment {
    /// Parameter path, e.g. `cutoff`, `level`, `pan`, `fx0.drive`.
    pub path: String,
    /// Bipolar depth in [-1, 1]: how much the macro sweeps the target.
    #[serde(default = "default_amount")]
    pub amount: f64,
    /// The target's value at macro centre (knob = 0.5). Absent: the
    /// target's own value (a base of 0 is a real 0).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<f64>,
}

fn default_amount() -> f64 {
    1.0
}

impl Default for MacroAssignment {
    fn default() -> Self {
        Self { path: String::new(), amount: 1.0, base: None }
    }
}

/// A macro knob: one value plus the list of parameters it drives.
///
/// Macros are applied **by the engine** — each entry writes
/// `base + (value - 0.5) * 2 * amount * range` into its target. The UI still
/// shows them, but a macro now affects the render even when the frontend is
/// not involved (AI-authored configs, automation, exports).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MacroConfig {
    #[serde(default = "default_macro_value")]
    pub value: f64,
    #[serde(default)]
    pub entries: Vec<MacroAssignment>,
}

fn default_macro_value() -> f64 {
    0.5
}

impl Default for MacroConfig {
    fn default() -> Self {
        Self { value: 0.5, entries: Vec::new() }
    }
}

/// The default 16-pad (4×4) drum machine layout.
pub fn default_pads() -> Vec<PadConfig> {
    const K: &[&str] = &[
        "kick", "snare", "clap", "hat", "tom", "perc", "kick", "snare", "hat", "clap", "tom", "perc", "kick",
        "hat", "perc", "tom",
    ];
    const N: &[&str] = &[
        "Kick 1", "Snare", "Clap", "Hat", "Tom 1", "Perc", "Kick 2", "Snare 2", "Hat 2", "Clap 2", "Tom 2",
        "Perc 2", "Kick 3", "Hat 3", "Perc 3", "Tom 3",
    ];
    K.iter().zip(N).map(|(k, n)| PadConfig { name: n.to_string(), kind: k.to_string(), ..PadConfig::default() }).collect()
}

/// One voice (track) in a pattern.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceConfig {
    /// Instrument kind — see [`voices::KINDS`].
    #[serde(default = "default_kind")]
    pub kind: String,
    /// `"e<hits>,<rot>"` (Euclidean fill) or an explicit `"x..x"` string.
    #[serde(default = "default_rhythm")]
    pub rhythm: String,
    /// Default scale degree for this voice's notes.
    pub degree: i32,
    /// Default octave offset.
    pub octave: i32,
    /// Waveform for `bass`/`sub` (sine/saw/square/triangle/pulse).
    pub wave: Option<String>,
    /// Per-step note overrides (degree + octave + length + velocity).
    pub notes: Vec<NoteOverride>,
    /// Mix level; `None` uses the per-kind default.
    pub level: Option<f32>,
    /// Stereo pan; `None` uses the per-kind default.
    pub pan: Option<f32>,
    /// Velocity accent (0–0.6): quarter-note hits get `+accent`, off-beat
    /// hits get a little softer — 0 keeps every hit at the base velocity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accent: Option<f64>,
    /// Synth parameter overrides, keyed by the kind's param names.
    pub synth: HashMap<String, f64>,
    /// Insert effect chain.
    pub fx: Vec<EffectConfig>,
    /// Pad layout for a `drumkit` voice (16 pads; empty = default kit).
    pub pads: Vec<PadConfig>,
    /// Macro rack (8 knobs) — applied by the engine when `entries` are set.
    pub macros: Vec<MacroConfig>,
    /// MIDI effects (transpose/velocity/gate/ratchet) applied to note events.
    pub midi: Vec<MidiFxConfig>,
    /// Grid patch (modular) for `kind = "grid"` voices.
    pub grid: Option<GridPatch>,
    /// SoundFont bank filename (in the plugin's `soundfonts/` dir) for the
    /// `sampler` / `sfkit` kinds; `None` picks the first bank found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soundfont: Option<String>,
    /// The sound file of a `sample` voice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<crate::dsp::sample::SampleConfig>,
}

impl Default for VoiceConfig {
    fn default() -> Self {
        Self {
            kind: "kick".into(),
            rhythm: "x...".into(),
            degree: 0,
            octave: 0,
            wave: None,
            notes: Vec::new(),
            level: None,
            pan: None,
            accent: None,
            synth: HashMap::new(),
            fx: Vec::new(),
            pads: Vec::new(),
            macros: Vec::new(),
            midi: Vec::new(),
            grid: None,
            soundfont: None,
            sample: None,
        }
    }
}

/// Full pattern config — the single JSON contract shared by tools, routes and UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackConfig {
    #[serde(default = "default_title")]
    pub title: String,
    #[serde(default = "default_bpm")]
    pub bpm: f64,
    /// Number of 16th-note steps (rows) in the pattern.
    #[serde(default = "default_steps")]
    pub steps: u32,
    /// Groove swing in 0–1: delays every other 16th-note step, where 1 is a
    /// full triplet swing (0 = straight/quantized).
    #[serde(default = "default_swing")]
    pub swing: f64,
    /// Tuning system: `edo12`, `edo19`, `edo24`, `edo31`, `ji7`, `pyth`, `harm`.
    #[serde(default = "default_tuning")]
    pub tuning: String,
    /// Reference frequency for pitch resolution (A4).
    #[serde(default = "default_ref")]
    pub ref_hz: f64,
    pub voices: Vec<VoiceConfig>,
    /// Master FX / loudness parameters, keyed by name.
    pub fx: HashMap<String, f64>,
    /// The clip does not follow the sound of its track (`share.rs`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub own_sound: bool,
}

fn is_false(b: &bool) -> bool {
    !b
}

impl Default for TrackConfig {
    fn default() -> Self {
        Self {
            title: "Untitled".into(),
            bpm: 120.0,
            steps: 16,
            swing: 0.0,
            tuning: "edo12".into(),
            ref_hz: 440.0,
            voices: default_kit(),
            fx: HashMap::new(),
            own_sound: false,
        }
    }
}

fn default_title() -> String {
    "Untitled".into()
}
fn default_bpm() -> f64 {
    120.0
}
fn default_steps() -> u32 {
    16
}
fn default_swing() -> f64 {
    0.0
}
fn default_tuning() -> String {
    "edo12".into()
}
fn default_ref() -> f64 {
    440.0
}
fn default_kind() -> String {
    "kick".into()
}
fn default_rhythm() -> String {
    "x...".into()
}

/// A starter four-on-the-floor kit (kick + hats + backbeat snare).
pub fn default_kit() -> Vec<VoiceConfig> {
    vec![
        VoiceConfig { kind: "kick".into(), rhythm: "e4,0".into(), ..VoiceConfig::default() },
        VoiceConfig { kind: "hat".into(), rhythm: "e8,2".into(), ..VoiceConfig::default() },
        VoiceConfig { kind: "snare".into(), rhythm: "e4,8".into(), ..VoiceConfig::default() },
    ]
}

/// Offline-render result: planar samples are discarded; the WAV is kept.
#[derive(Debug, Clone)]
pub struct Rendered {
    pub sample_rate: u32,
    pub channels: u32,
    pub duration_ms: u32,
    /// WAV bit depth (16 default, 24 opt-in).
    pub bits: u16,
    pub wav: Vec<u8>,
    /// Integrated loudness of the finished render (LUFS).
    pub lufs: f64,
    /// Sample peak of the finished render (linear).
    pub peak: f32,
}

/// Planar render: channel-major sample buffers (before WAV encoding).
#[derive(Debug, Clone)]
pub struct PlanarRender {
    pub sample_rate: u32,
    pub duration_ms: u32,
    pub frames: usize,
    pub channels: Vec<Vec<f32>>,
}

impl PlanarRender {
    pub fn lufs(&self) -> f64 {
        loudness::measure(&self.channels, self.sample_rate as f64).integrated_lufs
    }
}

/// Parse a raw JSON value into a validated [`TrackConfig`].
pub fn parse_config(value: &serde_json::Value) -> Result<TrackConfig, String> {
    let mut cfg: TrackConfig =
        serde_json::from_value(value.clone()).map_err(|e| format!("invalid config: {e}"))?;
    cfg.steps = cfg.steps.clamp(4, 64);
    cfg.bpm = cfg.bpm.clamp(40.0, 240.0);
    cfg.swing = cfg.swing.clamp(0.0, 1.0);
    cfg.ref_hz = cfg.ref_hz.clamp(220.0, 880.0);
    Ok(cfg)
}

/// Tuning systems the engine knows.
pub const TUNINGS: &[&str] = &["edo12", "edo19", "edo24", "edo31", "ji7", "pyth", "harm"];

/// Resolve a scale degree (plus octave) to a frequency in a tuning.
pub fn resolve_frequency(degree: i32, octave: i32, tuning: &str, ref_hz: f64) -> f64 {
    match tuning {
        "edo19" => ref_hz * 2f64.powf((degree + 19 * octave) as f64 / 19.0),
        "edo24" => ref_hz * 2f64.powf((degree + 24 * octave) as f64 / 24.0),
        "edo31" => ref_hz * 2f64.powf((degree + 31 * octave) as f64 / 31.0),
        "ji7" => {
            const R: [f64; 7] = [1.0, 9.0 / 8.0, 5.0 / 4.0, 4.0 / 3.0, 3.0 / 2.0, 5.0 / 3.0, 15.0 / 8.0];
            let oct = degree.div_euclid(7) + octave;
            let idx = degree.rem_euclid(7) as usize;
            ref_hz * R[idx] * 2f64.powi(oct)
        }
        "pyth" => {
            // Pythagorean: stacked perfect fifths, folded to one octave.
            let oct = degree.div_euclid(12) + octave;
            let idx = degree.rem_euclid(12) as usize;
            let mut ratio = 2f64.powf(idx as f64 * 7.0 / 12.0);
            while ratio >= 2.0 {
                ratio /= 2.0;
            }
            ref_hz * ratio * 2f64.powi(oct)
        }
        "harm" => {
            // Harmonic series: degree n is the (n+1)-th harmonic of the root.
            let n = (degree + 12 * octave).max(0) as f64;
            ref_hz * (n + 1.0)
        }
        // edo12 is the default and the fallback for unknown names.
        _ => ref_hz * 2f64.powf((degree + 12 * octave) as f64 / 12.0),
    }
}

/// True when `name` is a known tuning.
/// Degrees in an octave of a tuning.
pub fn octave_steps(tuning: &str) -> i32 {
    match tuning {
        "edo19" => 19,
        "edo24" => 24,
        "edo31" => 31,
        "ji7" => 7,
        _ => 12,
    }
}

pub fn is_tuning(name: &str) -> bool {
    TUNINGS.contains(&name)
}

/* ═══════════════════════════════════════════════════════════════
   Step helpers — rhythm, swing, velocity, MIDI FX
   ═══════════════════════════════════════════════════════════════ */

/// Step indices that are "on" for a rhythm string (Euclidean or explicit).
pub fn rhythm_hits(rhythm: &str, steps: u32) -> Vec<u32> {
    let r = rhythm.trim();
    let mut hits = Vec::new();
    if let Some(rest) = r.strip_prefix('e') {
        let mut parts = rest.split(',');
        let h: u32 = parts.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0).min(steps);
        let rot: u32 = parts.next().map(|s| s.trim().parse().unwrap_or(0)).unwrap_or(0);
        // Evenly spread onsets, the first on the beat (see `euclidean`).
        let pattern = euclidean(h, steps);
        let rot = if steps == 0 { 0 } else { rot % steps };
        for (i, b) in pattern.iter().enumerate() {
            if *b {
                let shifted = (i + rot as usize) % steps.max(1) as usize;
                hits.push(shifted as u32);
            }
        }
        hits.sort_unstable();
    } else {
        for (i, c) in r.chars().filter(|c| *c == 'x' || *c == '.').take(steps as usize).enumerate() {
            if c == 'x' {
                hits.push(i as u32);
            }
        }
    }
    hits
}

/// Euclidean rhythm: `hits` onsets spread as evenly as possible over
/// `steps`, the first on step 0 — `e4` over 16 steps is four on the floor
/// (0, 4, 8, 12), `e3` over 8 is the tresillo (0, 2, 5). Onset `i` sits on
/// step `floor(i * steps / hits)`. The window's grid draws the same cells
/// (`web/rhythm.js`, pinned to these cases by its test).
pub fn euclidean(hits: u32, steps: u32) -> Vec<bool> {
    let steps = steps.max(1);
    let hits = hits.min(steps);
    let mut out = vec![false; steps as usize];
    for i in 0..hits {
        out[(i as u64 * steps as u64 / hits as u64) as usize] = true;
    }
    out
}

/// Swing onset offset in beats for a step index: odd 16th-note steps are
/// delayed by up to 1/12 beat (a full triplet shuffle) as `swing` goes 0→1.
#[inline]
pub fn swing_offset_beats(step: u32, swing: f64) -> f64 {
    if step % 2 == 1 {
        swing / 12.0
    } else {
        0.0
    }
}

/// Strike velocity for one hit. A per-note `velocity` override wins outright;
/// otherwise the kind's base is accented on quarter notes and slightly
/// softened on off-beats by the voice's `accent` (0–0.6).
#[inline]
pub fn hit_velocity(note_vel: Option<f64>, step: u32, accent: f64, base: f64) -> f64 {
    if let Some(v) = note_vel {
        return v.clamp(0.05, 1.0);
    }
    let v = if step % 4 == 0 { base + accent } else { base - accent * 0.4 };
    v.clamp(0.05, 1.0)
}

/// One scheduled note before it becomes a frame offset.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PlannedNote {
    /// The step it belongs to, whose swing it follows.
    pub step: u32,
    pub start: f64,
    pub end: f64,
    pub degree: i32,
    pub octave: i32,
    pub velocity: f64,
    /// Drum pad index (drumkit only).
    pub pad: usize,
    /// Swing moves it by where it starts, not by its step: see
    /// [`crate::notefx::warp`].
    pub warp: bool,
}

/// What the effects that look at one note ask for.
pub(crate) struct Folded {
    pub degree: i32,
    pub velocity: f64,
    pub gate: f64,
    pub ratchet: u32,
    /// Beats later (or earlier).
    pub shift: f64,
}

/// The effects that look at one note, all of them together; `None` when it is
/// dropped.
pub(crate) fn fold(midi: &[MidiFxConfig], start_step: i64, degree: i32, velocity: f64) -> Option<Folded> {
    let mut deg = degree;
    let mut vel = velocity;
    let mut gate = 1.0;
    let mut ratchet = 0u32;
    let mut probability = 1.0;
    // Timing offset in beats from `humanize`; applied after the whole chain so
    // every MIDI effect (before and after it) still takes part.
    let mut shift = 0.0;
    for fx in midi {
        match fx.kind.as_str() {
            "transpose" => deg += fx.params.get("steps").copied().unwrap_or(0.0) as i32,
            "velocity" => vel *= fx.params.get("amount").copied().unwrap_or(1.0).clamp(0.0, 2.0),
            "gate" => gate = fx.params.get("amount").copied().unwrap_or(1.0).clamp(0.1, 4.0),
            "ratchet" => ratchet = fx.params.get("count").copied().unwrap_or(2.0).clamp(2.0, 8.0) as u32,
            "probability" | "chance" => probability = fx.params.get("amount").copied().unwrap_or(1.0).clamp(0.0, 1.0),
            "humanize" => {
                // Deterministic pseudo-humanize: a fixed fraction of a step,
                // alternating direction by note, so renders stay reproducible.
                let amt = fx.params.get("amount").copied().unwrap_or(0.0).clamp(0.0, 1.0);
                let even = (start_step + deg as i64).rem_euclid(2) == 0;
                shift = if even { amt } else { -amt } * 0.02;
            }
            _ => {}
        }
    }
    if probability < 1.0 {
        // Deterministic "probability": drop when a hash of the note lands
        // above the threshold.
        let h = (start_step as f64 * 2654435761.0 + deg as f64 * 40503.0) as u64;
        let r = (h % 1000) as f64 / 1000.0;
        if r > probability {
            return None;
        }
    }
    Some(Folded { degree: deg, velocity: vel, gate, ratchet, shift })
}

/// Apply a voice's MIDI effects to one note, returning zero or more notes
/// (ratchet splits). Times are in beats.
fn apply_midi(
    midi: &[MidiFxConfig],
    start_step: u32,
    // Off the grid by this much, and the exact length; both in steps.
    nudge: f64,
    len_steps: f64,
    degree: i32,
    octave: i32,
    velocity: f64,
    steps: u32,
    pad: usize,
) -> Vec<PlannedNote> {
    let Some(Folded { degree: deg, velocity: vel, gate, ratchet, shift }) = fold(midi, start_step as i64, degree, velocity) else { return Vec::new() };
    let oct = octave;
    let start_beat = ((start_step as f64 + nudge) / 4.0 + shift).max(0.0);
    let dur = (len_steps / 4.0 * gate).clamp(0.02, steps as f64 / 4.0);
    let end_beat = (start_beat + dur).min(steps as f64 / 4.0);
    let mut out = Vec::new();
    if ratchet > 1 {
        let seg = dur / ratchet as f64;
        for k in 0..ratchet {
            let s = start_beat + k as f64 * seg;
            let e = (s + seg * 0.85).min(end_beat.max(s + 0.01));
            out.push(PlannedNote { step: start_step, start: s, end: e, degree: deg, octave: oct, velocity: vel.clamp(0.05, 1.2), pad, warp: false });
        }
    } else {
        out.push(PlannedNote { step: start_step, start: start_beat, end: end_beat.max(start_beat + 0.02), degree: deg, octave: oct, velocity: vel.clamp(0.05, 1.2), pad, warp: false });
    }
    out
}

/// The step a place is in, and how far in it.
fn whole(at: f64) -> (f64, f64) {
    let step = (at + 0.004).floor();
    (step, if at - step < 0.004 { 0.0 } else { at - step })
}

fn off_grid(n: &NoteOverride) -> f64 {
    if n.nudge.is_finite() { n.nudge.clamp(-0.5, 1.0) } else { 0.0 }
}

/// Rhythm/notes → planned notes in beats for one voice.
pub(crate) fn plan_voice(v: &VoiceConfig, steps: u32, tuning: &str) -> Vec<PlannedNote> {
    // Those that see all the notes, and what comes after them, run at the end.
    let (each, all) = v.midi.split_at(v.midi.iter().position(|m| notefx::is_new(&m.kind)).unwrap_or(v.midi.len()));
    let accent = v.accent.unwrap_or(0.0).clamp(0.0, 0.6);
    let mut notes: Vec<(u32, f64, f64, i32, i32, Option<f64>, usize)> = Vec::new();

    if v.kind == "drumkit" {
        if v.notes.is_empty() {
            // A drumkit with only a rhythm string triggers pad 0 — friendlier
            // for quick AI patterns than rendering silence.
            for step in rhythm_hits(&v.rhythm, steps) {
                notes.push((step, 0.0, 1.0, 0, 0, None, 0));
            }
        } else {
            for n in &v.notes {
                let pad = ((n.degree % 16) + 16) % 16;
                let start = n.step.min(steps.saturating_sub(1));
                // A pad rings by itself; an arpeggio over it wants its length.
                let len = if all.is_empty() { 1.0 } else { n.steps() };
                notes.push((start, off_grid(n), len, 0, 0, n.velocity, pad as usize));
            }
        }
    } else {
        // A modular patch has its notes on the piano roll like any synth.
        let melodic = voices::is_melodic(&v.kind) || v.kind == "grid";
        if !melodic && v.rhythm.trim().is_empty() {
            // One drum written as notes: finer than its steps, or by hand.
            for n in &v.notes {
                let len = if all.is_empty() { 1.0 } else { n.steps() };
                notes.push((n.step.min(steps.saturating_sub(1)), off_grid(n), len, v.degree, v.octave, n.velocity, 0));
            }
        } else if melodic && !v.notes.is_empty() {
            for n in &v.notes {
                notes.push((n.step.min(steps.saturating_sub(1)), off_grid(n), n.steps(), n.degree, n.octave, n.velocity, 0));
            }
        } else {
            for step in rhythm_hits(&v.rhythm, steps) {
                notes.push((step, 0.0, 1.0, v.degree, v.octave, None, 0));
            }
        }
    }

    let mut out = Vec::new();
    for (start, nudge, len, degree, octave, note_vel, pad) in notes {
        let base = if v.kind == "drumkit" { 0.85 } else if voices::is_drum(&v.kind) { 0.85 } else { 0.75 };
        // Between two steps nothing falls on the beat.
        let vel = hit_velocity(note_vel, if nudge.abs() < 0.1 { start } else { 1 }, accent, base);
        out.extend(apply_midi(each, start, nudge, len, degree, octave, vel, steps, pad));
    }
    if !all.is_empty() {
        out = notefx::run(all, &v.kind, tuning, steps as f64 / 4.0, &out);
    }
    // Swing shifts every odd 16th later (all voices share the groove).
    out
}

/// Sample an automation envelope at a beat position (linear interpolation;
/// holds the end values outside the breakpoint span). `fallback` is returned
/// when the envelope is empty.
pub fn envelope_at(points: &[AutomationPoint], beat: f64, fallback: f64) -> f64 {
    if points.is_empty() {
        return fallback;
    }
    if beat <= points[0].beat {
        return points[0].value;
    }
    if let Some(last) = points.last() {
        if beat >= last.beat {
            return last.value;
        }
    }
    for w in points.windows(2) {
        let (a, b) = (&w[0], &w[1]);
        if beat >= a.beat && beat <= b.beat {
            let span = b.beat - a.beat;
            if span <= 0.0 {
                return b.value;
            }
            let t = (beat - a.beat) / span;
            return a.value + (b.value - a.value) * t;
        }
    }
    fallback
}


/* ═══════════════════════════════════════════════════════════════
   Channels — a built instrument plus its insert chain
   ═══════════════════════════════════════════════════════════════ */

/// A note scheduled at an absolute frame (relative to the clip start).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ev {
    pub at: usize,
    pub id: u64,
    pub on: bool,
    pub freq: f64,
    pub vel: f64,
    pub pad: usize,
    /// When its note starts.
    pub start: usize,
    /// Left over from the pass before: not heard in the first one of an
    /// endless loop.
    pub tail: bool,
}

impl Ev {
    pub fn off(at: usize, id: u64) -> Ev {
        Ev { at, id, on: false, freq: 0.0, vel: 0.0, pad: 0, start: 0, tail: false }
    }
}

enum Instrument {
    Synth(Box<Synth>),
    Drum(Box<Drum>),
    Drumkit(Vec<Pad>),
    Grid(Box<GridSynth>),
    Sampler(Box<Sampler>),
    Sample(Box<SamplePlayer>),
    Plugin(Box<crate::plug::Inst>),
}

/// One sound of a drum kit, with a level, a place and effects of its own.
struct Pad {
    drum: Drum,
    level: f32,
    pan: f64,
    fx: Vec<Effect>,
    /// What it plays in a block, when it has effects to go through.
    own: Option<Box<[[f32; BLOCK]; 2]>>,
}

impl Pad {
    fn build(p: &PadConfig, seed: u64, sr: f64) -> Result<Pad, String> {
        let mut drum = Drum::from_kind(&p.kind, seed);
        drum.set_sample_rate(sr);
        for (k, val) in &p.params {
            drum.set_param(k, *val);
        }
        let fx = p.fx.iter().filter(|e| !e.bypass).map(|e| Effect::build(e, sr)).collect::<Result<Vec<_>, _>>()?;
        let own = (!fx.is_empty()).then(|| Box::new([[0.0; BLOCK]; 2]));
        Ok(Pad { drum, level: p.level.unwrap_or(1.0), pan: p.pan.unwrap_or(0.0) as f64, fx, own })
    }
}

/// The Web Audio `StereoPannerNode` law for a stereo input, implemented
/// exactly so the browser's live mixer and the offline render agree: centre
/// is unity on both sides, panning folds the far side into the near one.
#[inline]
pub fn stereo_pan(l: f32, r: f32, pan: f64) -> (f32, f32) {
    let p = pan.clamp(-1.0, 1.0);
    if p == 0.0 {
        return (l, r);
    }
    let x = if p <= 0.0 { p + 1.0 } else { p };
    let a = x * std::f64::consts::FRAC_PI_2;
    let (gl, gr) = (a.cos() as f32, a.sin() as f32);
    if p <= 0.0 {
        (l + r * gl, r * gr)
    } else {
        (l * gl, r + l * gr)
    }
}

/// A voice's parameters as it plays them: its kind's defaults, its own
/// values, then its macros.
pub fn voice_params(v: &VoiceConfig) -> HashMap<String, f64> {
    let mut params = voices::kind_params(&v.kind);
    for (k, val) in &v.synth {
        if val.is_finite() {
            params.insert(k.clone(), *val);
        }
    }
    apply_macros(&v.kind, &mut params, &v.macros);
    params
}

/// One voice's live processing chain.
struct Channel {
    instrument: Instrument,
    params: HashMap<String, f64>,
    wave: Option<String>,
    kind: String,
    effects: Vec<Effect>,
    level: f64,
    pan: f64,
    level_sm: Smoother,
    pan_sm: Smoother,
    events: Vec<Ev>,
    cursor: usize,
    msgs: Vec<NoteMsg>,
    pending: Vec<(usize, Ev)>,
    /// Notes to start again at the next block (held ones, after a seek).
    chase: Vec<Ev>,
    /// Let go of every held note at the next block.
    release: bool,
    /// The pattern starts over at the next block (an endless loop).
    wrap: bool,
    /// Its first pass: nothing is left over from one before.
    first: bool,
    /// The note effects of an instrument played by hand, and what they give
    /// for the next block.
    hand: Option<Box<notefx::Hand>>,
    struck: Vec<Ev>,
    scratch_l: [f32; BLOCK],
    scratch_r: [f32; BLOCK],
    sr: f64,
    /// Whether a synth parameter changed since the last block.
    params_dirty: bool,
    /// Frames rendered since the instrument went quiet (insert tails).
    quiet_frames: usize,
    tail_frames: usize,
}

impl Channel {
    fn new(v: &VoiceConfig, vi: usize, seed: u64, sr: f64) -> Result<Channel, String> {
        let params = voice_params(v);

        let mut instrument = if v.kind == "drumkit" {
            let pads = if v.pads.is_empty() { default_pads() } else { v.pads.clone() };
            let mut drums = Vec::with_capacity(pads.len().min(16));
            for (pi, pad) in pads.iter().take(16).enumerate() {
                drums.push(Pad::build(pad, seed ^ ((vi * 31 + pi) as u64), sr)?);
            }
            Instrument::Drumkit(drums)
        } else if v.kind == "grid" {
            let patch = v.grid.as_ref().ok_or_else(|| "grid voice missing its patch".to_string())?;
            Instrument::Grid(Box::new(GridSynth::compile(patch, seed ^ vi as u64, sr)?))
        } else if v.kind == "sampler" || v.kind == "sfkit" {
            let drum = v.kind == "sfkit";
            let sf = crate::dsp::sampler::load(v.soundfont.as_deref())?;
            let program = params.get("program").copied().unwrap_or(0.0).round() as i32;
            let bank = params.get("bank").copied().unwrap_or(if drum { 128.0 } else { 0.0 }).round() as i32;
            Instrument::Sampler(Box::new(Sampler::new(sf, drum, program, bank, sr)?))
        } else if v.kind == "sample" {
            let get = |k: &str| params.get(k).copied().unwrap_or(0.0);
            Instrument::Sample(Box::new(SamplePlayer::new(v.sample.as_ref(), get, sr)?))
        } else if crate::plug::is(&v.kind) {
            Instrument::Plugin(Box::new(crate::plug::Inst::build(&v.kind, &params, seed ^ (vi as u64) << 32, sr)))
        } else if voices::is_drum(&v.kind) {
            let mut d = Drum::from_kind(&v.kind, seed ^ vi as u64);
            d.set_sample_rate(sr);
            for (k, val) in &params {
                d.set_param(k, *val);
            }
            Instrument::Drum(Box::new(d))
        } else {
            Instrument::Synth(Box::new(Synth::new(&v.kind, v.wave.as_deref(), &params, seed ^ vi as u64, sr)))
        };
        if let Instrument::Synth(s) = &mut instrument {
            s.set_sample_rate(sr);
        }

        let mut effects = Vec::new();
        for e in &v.fx {
            if e.bypass {
                continue;
            }
            effects.push(Effect::build(e, sr)?);
        }
        let before = match &instrument {
            Instrument::Drumkit(pads) => pads.iter().flat_map(|p| &p.fx).map(|e| e.tail_seconds()).fold(0.0, f64::max),
            _ => 0.0,
        };
        let tail_frames = ((before + effects.iter().map(|e| e.tail_seconds()).fold(0.0, f64::max)).min(20.0) * sr) as usize;

        let level = v.level.unwrap_or_else(|| voices::default_level(&v.kind)) as f64;
        let pan = v.pan.unwrap_or_else(|| voices::default_pan(&v.kind)) as f64;
        Ok(Channel {
            instrument,
            params,
            wave: v.wave.clone(),
            kind: v.kind.clone(),
            effects,
            level,
            pan,
            level_sm: Smoother::with_sr(level, 0.01, sr),
            pan_sm: Smoother::with_sr(pan, 0.01, sr),
            events: Vec::new(),
            cursor: 0,
            msgs: Vec::new(),
            pending: Vec::new(),
            chase: Vec::new(),
            release: false,
            wrap: false,
            first: false,
            hand: None,
            struck: Vec::new(),
            scratch_l: [0.0; BLOCK],
            scratch_r: [0.0; BLOCK],
            sr,
            params_dirty: false,
            quiet_frames: 0,
            tail_frames,
        })
    }

    /// Apply a device-automation path relative to this channel.
    fn set_param(&mut self, path: &str, value: f64) {
        if let Some(rest) = path.strip_prefix("fx.") {
            let mut parts = rest.splitn(2, '.');
            let idx = parts.next().and_then(|s| s.parse::<usize>().ok());
            if let (Some(i), Some(k)) = (idx, parts.next()) {
                if let Some(e) = self.effects.get_mut(i) {
                    e.set_param(k, value);
                }
            }
            return;
        }
        match path {
            "level" => self.level = value.clamp(0.0, 2.0),
            "pan" => self.pan = value.clamp(-1.0, 1.0),
            "accent" => {}
            _ => match &mut self.instrument {
                Instrument::Synth(_) => {
                    // A key the voice has already is changed in place: the
                    // audio thread moves parameters without allocating.
                    match self.params.get_mut(path) {
                        Some(v) => *v = value,
                        None => {
                            self.params.insert(path.to_string(), value);
                        }
                    }
                    self.params_dirty = true;
                }
                Instrument::Drum(d) => d.set_param(path, value),
                Instrument::Sample(s) => s.set_param(path, value),
                Instrument::Plugin(p) => p.set_param(path, value),
                Instrument::Drumkit(pads) => {
                    for p in pads.iter_mut() {
                        p.drum.set_param(path, value);
                    }
                }
                Instrument::Grid(g) => {
                    if let Some((id, key)) = grid::of_path(path) {
                        g.set_param(id, key, value);
                    }
                }
                Instrument::Sampler(_) => {}
            },
        }
    }

    fn instrument_active(&self) -> bool {
        match &self.instrument {
            Instrument::Synth(s) => s.active_voices() > 0,
            Instrument::Drum(d) => d.is_active(),
            Instrument::Drumkit(pads) => pads.iter().any(|p| p.drum.is_active()),
            Instrument::Grid(g) => g.is_active(),
            Instrument::Sampler(s) => s.is_active(),
            Instrument::Sample(s) => s.is_active(),
            Instrument::Plugin(p) => p.is_active(),
        }
    }

    /// Whether this channel still produces (or may produce) sound.
    fn is_active(&self) -> bool {
        self.cursor < self.events.len() || self.rings()
    }

    /// Whether it makes sound with no further note.
    fn rings(&self) -> bool {
        self.instrument_active() || self.quiet_frames < self.tail_frames || self.wrap || !self.chase.is_empty() || !self.struck.is_empty()
    }

    /// Gives the channel its notes and reserves what a block may need, so
    /// rendering never allocates.
    fn set_events(&mut self, events: Vec<Ev>) {
        let (mut most, mut lo, mut held, mut most_held) = (0usize, 0usize, 0usize, 0usize);
        for (hi, e) in events.iter().enumerate() {
            while events[lo].at + BLOCK <= e.at {
                lo += 1;
            }
            most = most.max(hi + 1 - lo);
            held = if e.on { held + 1 } else { held.saturating_sub(1) };
            most_held = most_held.max(held);
        }
        self.chase.reserve(most_held);
        self.msgs.reserve(most + 2 * most_held);
        self.pending.reserve(most + 2 * most_held);
        self.events = events;
        self.cursor = 0;
    }

    /// Moves to clip frame `at`; notes that sound there start again.
    fn seek(&mut self, at: usize) {
        self.cursor = self.events.partition_point(|e| e.at < at);
        self.wrap = false;
        self.chase.clear();
        if matches!(self.instrument, Instrument::Drum(_) | Instrument::Drumkit(_)) {
            return;
        }
        // The notes still waiting for their end were started before `at`.
        for off in self.events[self.cursor..].iter().filter(|e| !e.on && e.start < at && !(self.first && e.tail)) {
            if self.chase.len() == self.chase.capacity() {
                break;
            }
            if let Some(on) = self.events[..self.cursor].iter().rev().find(|e| e.on && e.id == off.id) {
                self.chase.push(*on);
            }
        }
    }

    fn queue(&mut self, at: usize, ev: Ev, one_shot: bool) {
        if one_shot {
            self.pending.push((at, ev));
        } else {
            self.msgs.push(NoteMsg {
                at,
                id: ev.id,
                pad: ev.pad,
                kind: if ev.on { NoteKind::On { freq: ev.freq, velocity: ev.vel } } else { NoteKind::Off },
            });
        }
    }

    /// Render one block starting at clip frame `block_start`, adding into
    /// `l`/`r`. `None`: outside the clip, only what still rings.
    fn render_block(&mut self, block_start: Option<usize>, frames: usize, l: &mut [f32], r: &mut [f32]) {
        if self.params_dirty {
            if let Instrument::Synth(s) = &mut self.instrument {
                s.apply_map(&self.params, self.wave.as_deref(), &self.kind);
            }
            self.params_dirty = false;
        }
        self.msgs.clear();
        let one_shot = !matches!(self.instrument, Instrument::Synth(_) | Instrument::Sampler(_) | Instrument::Sample(_) | Instrument::Plugin(_));
        if self.release {
            self.release = false;
            match &mut self.instrument {
                Instrument::Synth(s) => s.all_off(),
                Instrument::Sampler(s) => s.all_off(),
                Instrument::Sample(s) => s.all_off(),
                Instrument::Plugin(p) => p.all_off(),
                Instrument::Grid(g) => g.all_off(),
                Instrument::Drum(_) | Instrument::Drumkit(_) => {}
            }
        }
        if self.wrap {
            // The ends of the last notes fall on the loop's last frame.
            self.wrap = false;
            while self.cursor < self.events.len() {
                let ev = self.events[self.cursor];
                self.cursor += 1;
                if !ev.on && !(self.first && ev.tail) {
                    self.queue(0, ev, one_shot);
                }
            }
            self.cursor = 0;
            self.first = false;
        }
        for i in 0..self.chase.len() {
            let ev = self.chase[i];
            self.queue(0, ev, one_shot);
        }
        self.chase.clear();
        for i in 0..self.struck.len() {
            let ev = self.struck[i];
            self.queue(ev.at, ev, one_shot);
        }
        self.struck.clear();
        if let Some(block_start) = block_start {
            while self.cursor < self.events.len() && self.events[self.cursor].at < block_start + frames {
                let ev = self.events[self.cursor];
                self.cursor += 1;
                if self.first && ev.tail {
                    continue;
                }
                let at = ev.at.saturating_sub(block_start).min(frames.saturating_sub(1));
                self.queue(at, ev, one_shot);
            }
        }
        let was_active = self.instrument_active() || !self.pending.is_empty() || !self.msgs.is_empty();

        self.scratch_l[..frames].fill(0.0);
        self.scratch_r[..frames].fill(0.0);
        let sr = self.sr;
        match &mut self.instrument {
            Instrument::Synth(s) => {
                s.render(&mut self.scratch_l[..frames], &mut self.scratch_r[..frames], &self.msgs, frames, sr);
            }
            Instrument::Drum(d) => {
                let mut pi = 0usize;
                for k in 0..frames {
                    while pi < self.pending.len() && self.pending[pi].0 <= k {
                        if self.pending[pi].1.on {
                            d.trigger(self.pending[pi].1.vel);
                        }
                        pi += 1;
                    }
                    let v = d.tick(sr);
                    self.scratch_l[k] = v;
                    self.scratch_r[k] = v;
                }
            }
            Instrument::Drumkit(pads) => {
                let mut pi = 0usize;
                for k in 0..frames {
                    while pi < self.pending.len() && self.pending[pi].0 <= k {
                        let ev = self.pending[pi].1;
                        if ev.on {
                            if let Some(pad) = pads.get_mut(ev.pad) {
                                pad.drum.trigger(ev.vel);
                            }
                        }
                        pi += 1;
                    }
                    let (mut l, mut r) = (0.0, 0.0);
                    for pad in pads.iter_mut() {
                        let v = if pad.drum.is_active() { pad.drum.tick(sr) } else { 0.0 };
                        if let Some(own) = &mut pad.own {
                            own[0][k] = v;
                            own[1][k] = v;
                        } else if v != 0.0 {
                            let (pl, pr) = stereo_pan(v * pad.level, v * pad.level, pad.pan);
                            l += pl;
                            r += pr;
                        }
                    }
                    self.scratch_l[k] = l;
                    self.scratch_r[k] = r;
                }
                for pad in pads.iter_mut() {
                    let Some(own) = &mut pad.own else { continue };
                    let [pl, pr] = &mut **own;
                    for e in pad.fx.iter_mut() {
                        e.process(&mut pl[..frames], &mut pr[..frames]);
                    }
                    for k in 0..frames {
                        let (l, r) = stereo_pan(pl[k] * pad.level, pr[k] * pad.level, pad.pan);
                        self.scratch_l[k] += l;
                        self.scratch_r[k] += r;
                    }
                }
            }
            Instrument::Grid(g) => {
                // Grid processes whole blocks; split the block at each event
                // so notes still land on their sample.
                let mut pos = 0usize;
                let mut pi = 0usize;
                while pos < frames {
                    while pi < self.pending.len() && self.pending[pi].0 <= pos {
                        let ev = self.pending[pi].1;
                        if ev.on {
                            g.note_on(ev.id, ev.freq, ev.vel);
                        } else {
                            g.note_off(ev.id);
                        }
                        pi += 1;
                    }
                    let next = self.pending.get(pi).map(|p| p.0).unwrap_or(frames).clamp(pos + 1, frames);
                    g.render(&mut self.scratch_l[pos..next], &mut self.scratch_r[pos..next], next - pos);
                    pos = next;
                }
            }
            Instrument::Sampler(s) => {
                s.render(&mut self.scratch_l[..frames], &mut self.scratch_r[..frames], &self.msgs, frames);
            }
            Instrument::Sample(s) => {
                s.render(&mut self.scratch_l[..frames], &mut self.scratch_r[..frames], &self.msgs, frames);
            }
            Instrument::Plugin(p) => p.render(&mut self.scratch_l[..frames], &mut self.scratch_r[..frames], &self.msgs),
        }
        self.pending.clear();
        if was_active {
            self.quiet_frames = 0;
        } else {
            self.quiet_frames += frames;
        }

        for e in self.effects.iter_mut() {
            e.process(&mut self.scratch_l[..frames], &mut self.scratch_r[..frames]);
        }

        self.level_sm.aim(self.level);
        self.pan_sm.aim(self.pan);
        for k in 0..frames {
            let g = self.level_sm.next() as f32;
            let p = self.pan_sm.next();
            let (pl, pr) = stereo_pan(self.scratch_l[k] * g, self.scratch_r[k] * g, p);
            l[k] += pl;
            r[k] += pr;
        }
    }
}

/// One macro target's value: `base + (knob - 0.5) * 2 * amount * range`,
/// clamped to `[min, max]`. The window's knob (web/macro.js) uses the same
/// formula, pinned by the same cases.
pub fn macro_target(base: f64, knob: f64, amount: f64, min: f64, max: f64) -> f64 {
    let norm = (knob.clamp(0.0, 1.0) - 0.5) * 2.0;
    (base + norm * amount * (max - min)).clamp(min.min(max), max.max(min))
}

/// Expand a macro rack into parameter values. Each entry starts from its
/// stored base — the value at the knob's centre — so a target the window
/// already moved is not moved twice.
fn apply_macros(kind: &str, params: &mut HashMap<String, f64>, macros: &[MacroConfig]) {
    for mac in macros.iter().take(8) {
        for entry in &mac.entries {
            // A patch holds what its macros did to it.
            if entry.path.is_empty() || entry.path.starts_with("grid.") {
                continue;
            }
            let base = entry.base.unwrap_or_else(|| params.get(&entry.path).copied().unwrap_or(0.0));
            let v = match voices::param_defs_for(kind).iter().find(|d| d.key == entry.path).or_else(|| voices::param_def(&entry.path)) {
                Some(d) => macro_target(base, mac.value, entry.amount, d.min, d.max),
                None => base + (mac.value.clamp(0.0, 1.0) - 0.5) * 2.0 * entry.amount,
            };
            params.insert(entry.path.clone(), v);
        }
    }
}

/* ═══════════════════════════════════════════════════════════════
   Pattern scheduling and rendering
   ═══════════════════════════════════════════════════════════════ */

fn validate(cfg: &TrackConfig) -> Result<(), String> {
    if cfg.voices.len() > voices::MAX_VOICES {
        return Err(format!("too many voices (max {})", voices::MAX_VOICES));
    }
    for v in &cfg.voices {
        if !voices::is_kind(&v.kind) {
            return Err(format!("unknown voice kind `{}` (one of {})", v.kind, voices::KINDS.join(", ")));
        }
        if v.fx.len() > 8 {
            return Err("too many effects on one voice (max 8)".into());
        }
        for e in &v.fx {
            if EffectKind::from_name(&e.kind).is_none() {
                return Err(format!("unknown effect `{}` (one of {})", e.kind, crate::fx::EFFECT_KINDS.join(", ")));
            }
        }
        for e in v.pads.iter().flat_map(|p| &p.fx) {
            if EffectKind::from_name(&e.kind).is_none() && !crate::plug::is(&e.kind) {
                return Err(format!("unknown effect `{}` (one of {})", e.kind, crate::fx::EFFECT_KINDS.join(", ")));
            }
        }
        if v.pads.iter().any(|p| p.fx.len() > 8) {
            return Err("too many effects on one pad (max 8)".into());
        }
        if v.midi.len() > 8 {
            return Err("too many MIDI effects on one voice (max 8)".into());
        }
        for m in &v.midi {
            if !voices::is_midi_fx(&m.kind) {
                return Err(format!("unknown MIDI effect `{}` (one of {})", m.kind, voices::MIDI_FX_KINDS.join(", ")));
            }
        }
    }
    if !is_tuning(&cfg.tuning) {
        return Err(format!("unknown tuning `{}` (use {})", cfg.tuning, TUNINGS.join(", ")));
    }
    Ok(())
}

/// Length of one pass of a pattern, in beats.
pub fn pattern_beats(cfg: &TrackConfig) -> f64 {
    cfg.steps.clamp(4, 64) as f64 / 4.0
}

/// Per-voice event lists (frames relative to the clip start) for a pattern
/// played for `clip_beats`: the pattern repeats when `looped`, events at or
/// past the clip end are dropped and notes still held are released at it.
///
/// What note effects put past the pattern's end sounds over what follows it;
/// with `round`, one pass that goes on for ever, it is put at the beginning.
fn build_events(cfg: &TrackConfig, sr: f64, bpm: f64, clip_beats: f64, looped: bool, offset_beats: f64, round: bool) -> Vec<Vec<Ev>> {
    let steps = cfg.steps.clamp(4, 64);
    let loop_beats = steps as f64 / 4.0;
    let spb = sr * 60.0 / bpm;
    let clip_end = (clip_beats * spb).round().max(1.0) as usize;
    // `offset_beats` starts playback inside the pattern (a clip split in two
    // keeps the second half where it was in the loop).
    let start_at = if looped { offset_beats.max(0.0) % loop_beats } else { offset_beats.max(0.0) };
    let passes = if looped { ((start_at + clip_beats) / loop_beats).ceil().max(1.0) as usize } else { 1 };
    let mut out = Vec::with_capacity(cfg.voices.len());
    for v in &cfg.voices {
        let melodic = voices::is_melodic(&v.kind) || v.kind == "grid";
        let planned = plan_voice(v, steps, &cfg.tuning);
        let mut evs: Vec<Ev> = Vec::new();
        for pass in 0..passes {
            let offset = pass as f64 * loop_beats - start_at;
            for (ni, note) in planned.iter().enumerate() {
                let swing = if note.warp { notefx::warp(note.start, cfg.swing) - note.start } else { swing_offset_beats(note.step, cfg.swing) };
                let tail = round && note.warp && note.start >= loop_beats - 1e-6;
                let offset = if tail { offset - loop_beats } else { offset };
                let on_beat = offset + note.start + swing;
                if on_beat < -1e-9 {
                    continue; // starts before the clip's window into the pattern
                }
                let on = (on_beat * spb).round().max(0.0) as usize;
                if on >= clip_end {
                    continue;
                }
                let off = (((offset + note.end + swing) * spb).round().max(0.0) as usize).min(clip_end).max(on + 1);
                let id = (pass as u64) << 20 | (ni as u64 + 1);
                let freq = if melodic { resolve_frequency(note.degree, note.octave, &cfg.tuning, cfg.ref_hz) } else { 0.0 };
                evs.push(Ev { at: on, id, on: true, freq, vel: note.velocity, pad: note.pad, start: on, tail });
                if melodic {
                    evs.push(Ev { at: off, id, on: false, freq, vel: 0.0, pad: note.pad, start: on, tail });
                }
            }
        }
        // Offs before ons at the same frame, so a repeated note retriggers.
        evs.sort_by_key(|e| (e.at, e.on));
        out.push(evs);
    }
    out
}

/// The notes of a pattern as its clip plays them, for who writes them down.
pub(crate) fn note_events(cfg: &TrackConfig, sr: f64, bpm: f64, clip_beats: f64, looped: bool, offset_beats: f64) -> Vec<Vec<Ev>> {
    build_events(cfg, sr, bpm, clip_beats, looped, offset_beats, false)
}

/// Longest tail rendered past a clip's end (releases, insert reverbs).
const MAX_TAIL_SECS: f64 = 12.0;

/// Keys that may change in one block of 64 frames.
const HAND_NOTES: usize = 64;

/// A key played by hand, ready for the instrument.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Strike {
    pub key: u8,
    pub on: bool,
    pub freq: f64,
    pub vel: f64,
    pub pad: u8,
    /// The same before any note effect, for an instrument that runs them
    /// itself.
    pub raw: Raw,
}

/// A key before the note effects.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Raw {
    pub degree: i32,
    pub octave: i32,
    pub vel: f64,
    pub pad: u8,
}

/// The lowest key of a row of pads.
pub const PAD_KEY: u8 = 36;

/// A MIDI key as the degree and octave of a tuning: 69 is the A everything is
/// tuned from. Tunings with other than twelve steps go on step by step.
pub fn key_pitch(key: u8, tuning: &str) -> (i32, i32) {
    let n = octave_steps(tuning);
    let d = key as i32 - 69;
    (d.rem_euclid(n), d.div_euclid(n))
}

/// What key `key` struck at `vel` (0 to 1) is on voice `v`: its transposition
/// and velocity effects included, as when the note is written.
pub fn strike(v: &VoiceConfig, tuning: &str, ref_hz: f64, key: u8, vel: f64) -> Strike {
    let kit = v.kind == "drumkit";
    let (degree, octave) = if kit { (key.saturating_sub(PAD_KEY) as i32, 0) } else { key_pitch(key, tuning) };
    let raw = Raw { degree, octave, vel, pad: if kit { degree.rem_euclid(16) as u8 } else { 0 } };
    if notefx::is_needed(&v.midi) {
        // The instrument applies the whole chain, in time: `notefx::Hand`.
        return Strike { key, on: true, freq: resolve_frequency(degree, octave, tuning, ref_hz), vel, pad: raw.pad, raw };
    }
    let one = VoiceConfig { notes: vec![NoteOverride::played(0.0, 1.0, degree, octave, vel)], rhythm: String::new(), ..v.clone() };
    let first = plan_voice(&one, 4, tuning).into_iter().next();
    let (degree, octave, vel, pad) = first.map_or((degree, octave, vel, degree.max(0) as usize), |n| (n.degree, n.octave, n.velocity, n.pad));
    Strike { key, on: true, freq: resolve_frequency(degree, octave, tuning, ref_hz), vel, pad: pad.min(255) as u8, raw }
}

/// One device automation lane (`voice.<i>.…`) resolved for a channel.
struct VoiceLane {
    voice: usize,
    /// With an effect's place among those that are not bypassed.
    path: String,
    points: Vec<AutomationPoint>,
    mods: Vec<LaneMod>,
    /// Where the knob stands, for modulators with no line under them.
    base: f64,
    span: Span,
    cached: f64,
}

/// One pattern clip playing: its voices with their notes, block by block.
///
/// The offline render ([`render_pattern_clip`]) and live playback
/// ([`crate::live`]) both run this, so what is heard is what is exported.
/// Building it allocates; rendering, seeking and moving parameters do not.
pub struct PatternPlayer {
    channels: Vec<Channel>,
    lanes: Vec<VoiceLane>,
    /// Frames per beat.
    spb: f64,
    /// The clip's place in the arrangement, for its automation.
    base_beat: f64,
    /// Frames of music (the clip's length), then frames until the end of the
    /// longest tail.
    music: usize,
    max_total: usize,
    /// One pass of an endless loop, in frames.
    cycle: Option<usize>,
    /// The song's beat of the next block, for note effects played by hand.
    song: Option<f64>,
}

/// A line's path on a voice, `fx.<j>.<key>` with `j` in the voice's list: the
/// same for its channel, the knob's travel and where it stands. `None` for a
/// bypassed or lost effect.
fn voice_target(v: &VoiceConfig, path: &str) -> Option<(String, Span, f64)> {
    if let Some((j, key)) = path.strip_prefix("fx.").and_then(|r| r.split_once('.')) {
        let j = j.parse::<usize>().ok()?;
        let e = v.fx.get(j).filter(|e| !e.bypass)?;
        let d = crate::fx::param_defs(&e.kind).iter().find(|d| d.key == key);
        let base = e.params.get(key).copied().unwrap_or(d.map_or(0.0, |d| d.default));
        let at = v.fx[..j].iter().filter(|e| !e.bypass).count();
        return Some((format!("fx.{at}.{key}"), Span::of(d), base));
    }
    let span = match path {
        "level" => Span::plain(0.0, 2.0),
        "pan" => Span::plain(-1.0, 1.0),
        _ => match grid::of_path(path) {
            Some((id, key)) => Span::of(v.grid.as_ref().and_then(|g| g.module(id)).and_then(|m| grid::module_params(&m.kind).iter().find(|d| d.key == key))),
            None => Span::of(voices::param_defs_for(&v.kind).iter().find(|d| d.key == path)),
        },
    };
    let base = match path {
        "level" | "pan" => crate::edit::knob_value(v, path),
        _ => voice_params(v).get(path).copied().unwrap_or_else(|| crate::edit::knob_value(v, path)),
    };
    Some((path.to_string(), span, base))
}

/// When the notes of a voice are held, in beats of its clip: from, to.
fn held(events: &[Ev], spb: f64) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (i, on) in events.iter().enumerate().filter(|(_, e)| e.on) {
        let off = events[i..].iter().find(|e| !e.on && e.id == on.id).map_or(on.at + (spb / 4.0) as usize, |e| e.at);
        out.push((on.at as f64 / spb, off as f64 / spb));
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

/// When the notes of a track are held, in beats of the arrangement.
pub fn track_notes(a: &Arrangement, id: &str) -> Vec<(f64, f64)> {
    const SR: f64 = 48_000.0;
    let mut out: Vec<(f64, f64)> = Vec::new();
    for c in a.clips.iter().filter(|c| c.track == id && c.audio.is_none()) {
        let beats = c.length_beats.unwrap_or_else(|| pattern_beats(&c.pattern));
        for evs in build_events(&c.pattern, SR, a.bpm, beats, c.looped, c.offset_beats, false) {
            out.extend(held(&evs, SR * 60.0 / a.bpm).into_iter().map(|(x, y)| (c.start + x, c.start + y)));
        }
    }
    out.sort_by(|a, b| a.0.total_cmp(&b.0));
    out
}

impl PatternPlayer {
    /// `clip_beats` of music (looping the pattern when `looped`). Device
    /// automation lanes are read at the absolute beat `base_beat + local`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cfg: &TrackConfig,
        bpm: f64,
        base_beat: f64,
        clip_beats: f64,
        looped: bool,
        offset_beats: f64,
        lanes: &[AutomationLane],
        seed: u64,
        sr: f64,
    ) -> Result<PatternPlayer, String> {
        validate(cfg)?;
        let bpm = bpm.clamp(40.0, 240.0);
        let spb = sr * 60.0 / bpm;
        let music = (clip_beats * spb).ceil() as usize;
        let mut channels = Vec::with_capacity(cfg.voices.len());
        for (vi, v) in cfg.voices.iter().enumerate() {
            channels.push(Channel::new(v, vi, seed, sr)?);
        }
        let events = build_events(cfg, sr, bpm, clip_beats, looped, offset_beats, false);
        let mut targets: Vec<VoiceLane> = Vec::new();
        for lane in lanes {
            if let Some(rest) = lane.param.strip_prefix("voice.") {
                let mut parts = rest.splitn(2, '.');
                if let (Some(vi), Some(path)) = (parts.next().and_then(|s| s.parse::<usize>().ok()), parts.next()) {
                    let Some(v) = cfg.voices.get(vi).filter(|_| lane.moves()) else { continue };
                    let Some((path, span, base)) = voice_target(v, path) else { continue };
                    let mut mods = lane.mods.clone();
                    for m in &mut mods {
                        if let Source::Envelope { notes, .. } = &mut m.by {
                            *notes = held(&events[vi], spb).into_iter().map(|(a, b)| (base_beat + a, base_beat + b)).collect();
                        }
                    }
                    targets.push(VoiceLane { voice: vi, path, points: lane.points.clone(), mods, base, span, cached: f64::NAN });
                }
            }
        }
        for (c, evs) in channels.iter_mut().zip(events) {
            c.set_events(evs);
        }
        Ok(PatternPlayer { channels, lanes: targets, spb, base_beat, music, max_total: music + (MAX_TAIL_SECS * sr) as usize, cycle: None, song: None })
    }

    /// The pattern over and over, for the launcher and the previews.
    pub fn endless(cfg: &TrackConfig, bpm: f64, seed: u64, sr: f64) -> Result<PatternPlayer, String> {
        let mut p = PatternPlayer::new(cfg, bpm, 0.0, pattern_beats(cfg), false, 0.0, &[], seed, sr)?;
        if cfg.voices.iter().any(|v| notefx::is_needed(&v.midi)) {
            let events = build_events(cfg, sr, sr * 60.0 / p.spb, pattern_beats(cfg), false, 0.0, true);
            for (c, evs) in p.channels.iter_mut().zip(events) {
                c.set_events(evs);
                c.first = true;
            }
        }
        p.cycle = Some(p.music.max(1));
        Ok(p)
    }

    /// The pattern's instruments with nothing written, to be played by hand
    /// with [`PatternPlayer::strike`].
    pub fn hand(cfg: &TrackConfig, bpm: f64, seed: u64, sr: f64) -> Result<PatternPlayer, String> {
        let bare = crate::edit::emptied(cfg.clone());
        let mut p = PatternPlayer::new(&bare, bpm, 0.0, pattern_beats(&bare), false, 0.0, &[], seed, sr)?;
        let spb = p.spb;
        for (c, v) in p.channels.iter_mut().zip(&cfg.voices) {
            c.events.clear();
            c.hand = notefx::Hand::new(&v.midi, &v.kind, &cfg.tuning, cfg.ref_hz, cfg.swing, spb).map(Box::new);
            let most = HAND_NOTES + if c.hand.is_some() { notefx::BLOCK_EVENTS } else { 0 };
            c.chase.reserve(HAND_NOTES);
            c.struck.reserve(most - HAND_NOTES);
            c.pending.reserve(most);
            c.msgs.reserve(most);
        }
        Ok(p)
    }

    /// A key goes down or up: heard from the next block. More than
    /// [`HAND_NOTES`] in one block are dropped: this never allocates.
    pub fn strike(&mut self, s: Strike) {
        for c in &mut self.channels {
            if let Some(h) = &mut c.hand {
                h.strike(s.key, s.on, s.raw);
            } else if c.chase.len() < c.chase.capacity().min(HAND_NOTES) {
                c.chase.push(Ev { at: 0, id: s.key as u64 + 1, on: s.on, freq: s.freq, vel: s.vel, pad: s.pad as usize, start: 0, tail: false });
            }
        }
    }

    /// Where the song is at the next block of what is played by hand; `None`
    /// while nothing plays.
    pub fn follow(&mut self, beat: Option<f64>) {
        self.song = beat;
    }

    /// The keys held on `old` go on here: the same instrument, with a note
    /// effect set differently.
    pub fn take_over(&mut self, old: &PatternPlayer) {
        for (c, o) in self.channels.iter_mut().zip(&old.channels) {
            if let (Some(h), Some(o)) = (&mut c.hand, &o.hand) {
                h.take_over(o);
            }
        }
    }

    /// Note effects have something to play with no key being struck.
    pub fn is_busy(&self) -> bool {
        self.channels.iter().any(|c| c.hand.as_ref().is_some_and(|h| h.is_busy()))
    }

    /// Frames of music, without the tail.
    pub fn music_frames(&self) -> usize {
        self.music
    }

    /// Frames until the longest tail there can be is out.
    pub fn max_frames(&self) -> usize {
        self.max_total
    }

    /// One pass of an endless loop.
    pub fn cycle(&self) -> Option<usize> {
        self.cycle
    }

    /// The lanes get their first value now, on the building thread: a
    /// parameter the voice did not have yet takes memory once.
    pub fn prepare_live(&mut self, at: usize) {
        self.apply_lanes(at);
    }

    fn apply_lanes(&mut self, start: usize) {
        if self.lanes.is_empty() {
            return;
        }
        let beat = self.base_beat + start as f64 / self.spb;
        for t in self.lanes.iter_mut() {
            let mut value = envelope_at(&t.points, beat, t.base);
            if !t.mods.is_empty() {
                value = t.span.moved(value, mods::push(&t.mods, beat, &[0.0; mods::MAX_MODS]));
            }
            if value.is_finite() && (t.cached.is_nan() || (t.cached - value).abs() > 1e-9) {
                if let Some(ch) = self.channels.get_mut(t.voice) {
                    ch.set_param(&t.path, value);
                }
                t.cached = value;
            }
        }
    }

    /// Tells the plug-ins where the song is.
    fn place(&mut self, at: usize, playing: bool) {
        for c in &mut self.channels {
            if let Instrument::Plugin(p) = &mut c.instrument {
                p.place = lite_studio_host::Place { playing, tempo: c.sr * 60.0 / self.spb, beat: self.base_beat + at as f64 / self.spb };
            }
        }
    }

    /// Renders the block at clip frame `start` (at most [`BLOCK`] frames),
    /// adding into `l`/`r`. False when nothing sounds nor will.
    pub fn render(&mut self, start: usize, l: &mut [f32], r: &mut [f32]) -> bool {
        let frames = l.len();
        let mut at = start;
        if let Some(cycle) = self.cycle {
            at %= cycle;
            if at == 0 && start > 0 {
                for c in &mut self.channels {
                    c.wrap = true;
                }
            }
        } else if start >= self.max_total {
            return false;
        }
        self.apply_lanes(at);
        self.place(at, true);
        let mut any = self.cycle.is_some();
        for ch in self.channels.iter_mut() {
            if !ch.is_active() {
                continue;
            }
            any = true;
            ch.render_block(Some(at), frames, l, r);
        }
        any
    }

    /// Renders what still rings, starting no note. False when silent.
    pub fn ring(&mut self, l: &mut [f32], r: &mut [f32]) -> bool {
        let frames = l.len();
        self.place(0, false);
        for c in &mut self.channels {
            if let Some(h) = &mut c.hand {
                h.block(self.song, frames, &mut c.struck);
            }
        }
        let mut any = false;
        for ch in self.channels.iter_mut().filter(|c| c.rings() || c.release) {
            any = true;
            ch.render_block(None, frames, l, r);
        }
        any
    }

    /// Lets go of every held note.
    pub fn release(&mut self) {
        for c in &mut self.channels {
            c.release = true;
            if let Some(h) = &mut c.hand {
                h.clear();
            }
        }
    }

    /// Plays on from clip frame `at`: notes that sound there start again.
    pub fn seek(&mut self, at: usize) {
        let first = self.cycle.is_some_and(|c| at < c);
        let at = self.cycle.map_or(at, |c| at % c);
        for c in &mut self.channels {
            c.first = first;
            c.seek(at);
        }
        for l in &mut self.lanes {
            l.cached = f64::NAN;
        }
    }

    /// Moves a parameter: `level`, `pan`, a synth or drum parameter, or
    /// `fx.<i>.<key>` through [`PatternPlayer::set_fx`].
    pub fn set_param(&mut self, voice: usize, path: &str, value: f64) {
        if self.pushed(voice, value, |p| p == path) {
            return;
        }
        if let Some(c) = self.channels.get_mut(voice) {
            c.set_param(path, value);
        }
    }

    /// Moves a parameter of the `module`-th module of a patch.
    pub fn set_module(&mut self, voice: usize, module: usize, key: &str, value: f64) {
        let Some(Instrument::Grid(g)) = self.channels.get_mut(voice).map(|c| &mut c.instrument) else { return };
        let is = |p: &str| grid::of_path(p).is_some_and(|(id, k)| k == key && g.place(id) == Some(module));
        if let Some(l) = self.lanes.iter_mut().find(|l| l.voice == voice && !l.mods.is_empty() && is(&l.path)) {
            (l.base, l.cached) = (value, f64::NAN);
            return;
        }
        g.set_nth(module, key, value);
    }

    /// The knob of a line that modulators push stands at `value` now: the next
    /// block goes from there.
    fn pushed(&mut self, voice: usize, value: f64, is: impl Fn(&str) -> bool) -> bool {
        let Some(l) = self.lanes.iter_mut().find(|l| l.voice == voice && !l.mods.is_empty() && is(&l.path)) else { return false };
        (l.base, l.cached) = (value, f64::NAN);
        true
    }

    /// Moves a parameter of the `fx`-th effect that is not bypassed.
    pub fn set_fx(&mut self, voice: usize, fx: usize, key: &str, value: f64) {
        let is = |p: &str| p.strip_prefix("fx.").and_then(|r| r.split_once('.')).is_some_and(|(i, k)| k == key && i.parse() == Ok(fx));
        if self.pushed(voice, value, is) {
            return;
        }
        if let Some(e) = self.channels.get_mut(voice).and_then(|c| c.effects.get_mut(fx)) {
            e.set_param(key, value);
        }
    }
}

/// Render a pattern clip into fresh stereo buffers: `clip_beats` of music
/// (looping the pattern when `looped`) plus the natural tail.
#[allow(clippy::too_many_arguments)]
pub fn render_pattern_clip(
    cfg: &TrackConfig,
    bpm: f64,
    base_beat: f64,
    clip_beats: f64,
    looped: bool,
    offset_beats: f64,
    lanes: &[AutomationLane],
    seed: u64,
    sr: f64,
) -> Result<(Vec<f32>, Vec<f32>), String> {
    let _writes = crate::plug::writing();
    let mut p = PatternPlayer::new(cfg, bpm, base_beat, clip_beats, looped, offset_beats, lanes, seed, sr)?;
    let (music, max_total) = (p.music, p.max_total);
    let mut l = vec![0.0f32; max_total];
    let mut r = vec![0.0f32; max_total];
    let mut start = 0usize;
    let mut end = music;
    while start < max_total {
        let frames = BLOCK.min(max_total - start);
        let any = p.render(start, &mut l[start..start + frames], &mut r[start..start + frames]);
        start += frames;
        if start >= music {
            end = start;
            if !any {
                break;
            }
        }
    }
    let end = end.max(music).min(max_total);
    l.truncate(end);
    r.truncate(end);
    Ok((l, r))
}

/// Compute a min/max peak envelope of a pattern's render (for previews).
pub fn waveform_peaks(cfg: &TrackConfig, buckets: usize) -> Result<Vec<(f32, f32)>, String> {
    let p = render_planar_track(cfg)?;
    Ok(peaks_of(&p.channels, buckets))
}

pub fn peaks_of(channels: &[Vec<f32>], buckets: usize) -> Vec<(f32, f32)> {
    shiny_dsp::peaks::peaks(channels, buckets)
}

/// A standalone pattern as a one-track arrangement: its `fx` become the
/// master options, `reverb_mix`/`delay_mix` become the track's sends into
/// the shared returns (parallel, the way a mixing desk does it).
pub fn pattern_arrangement(cfg: &TrackConfig) -> Arrangement {
    let beats = pattern_beats(cfg);
    let track = ArrangementTrack { id: "pattern".into(), name: cfg.title.clone(), level: 1.0, ..ArrangementTrack::default() };
    Arrangement {
        title: cfg.title.clone(),
        bpm: cfg.bpm,
        length_beats: beats,
        master: 1.0,
        fx: cfg.fx.clone(),
        tracks: vec![track],
        clips: vec![ArrangementClip {
            track: "pattern".into(),
            start: 0.0,
            length_beats: Some(beats),
            looped: false,
            pattern: cfg.clone(),
            ..ArrangementClip::default()
        }],
        ..Arrangement::default()
    }
}

/// Render a standalone pattern (no automation) through the full mix path.
pub fn render_planar_track(cfg: &TrackConfig) -> Result<PlanarRender, String> {
    let a = pattern_arrangement(cfg);
    let mix = crate::mix::render_mix(&a, &crate::audio::NoAudio, &crate::mix::MixOptions::export())?;
    Ok(mix.master)
}

/// Validate and render a single pattern to WAV (loudness target honoured).
pub fn render_track(cfg: &TrackConfig) -> Result<Rendered, String> {
    let p = render_planar_track(cfg)?;
    Ok(encode_rendered(&p, output_bits(&cfg.fx)))
}

/// Encode a finished render and measure it.
pub fn encode_rendered(p: &PlanarRender, bits: u16) -> Rendered {
    let report = loudness::measure(&p.channels, p.sample_rate as f64);
    Rendered {
        sample_rate: p.sample_rate,
        channels: 2,
        duration_ms: p.duration_ms,
        bits,
        wav: encode_wav_bits(&p.channels, p.sample_rate, bits),
        lufs: report.integrated_lufs,
        peak: report.peak,
    }
}

pub fn pattern_bits(p: &TrackConfig) -> u16 {
    output_bits(&p.fx)
}

pub fn arrangement_bits(a: &Arrangement) -> u16 {
    output_bits(&a.fx)
}

pub fn arrangement_sr(a: &Arrangement) -> f64 {
    output_sr(&a.fx)
}

/* ═══════════════════════════════════════════════════════════════
   Arrangement
   ═══════════════════════════════════════════════════════════════ */

/// Post-fader send levels into the shared reverb and delay returns (0–1).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct TrackSends {
    pub reverb: f64,
    pub delay: f64,
}

/// One arrangement lane (a horizontal row in the DAW).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArrangementTrack {
    pub id: String,
    #[serde(default = "default_track_name")]
    pub name: String,
    /// `instrument` (pattern clips) or `audio` (WAV clips). A hint for the
    /// UI — the renderer plays whatever clips a track holds.
    #[serde(default = "default_track_kind")]
    pub kind: String,
    pub color: u32,
    pub mute: bool,
    /// Solo is honoured by the renderer as well as the UI.
    pub solo: bool,
    /// Fader gain, linear (1.0 = 0 dB, 2.0 = +6 dB).
    #[serde(default = "default_track_level")]
    pub level: f32,
    pub pan: f32,
    /// Track insert chain (after the clips, before the fader).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fx: Vec<EffectConfig>,
    /// Post-fader sends. `None` derives them from the clips' pattern
    /// `reverb_mix`/`delay_mix` (projects made before sends existed).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sends: Option<TrackSends>,
    /// The bus this track goes into instead of the mix (`route.rs`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub out: Option<String>,
    /// Sends to buses, beside the reverb and the delay.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<BusSend>,
    /// What moves its knobs by itself (`mods.rs`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mods: Vec<Modulator>,
    /// Per-track automation envelopes.
    #[serde(default)]
    pub automation: TrackAutomation,
}

/// What a track of kind `bus` is fed besides the tracks that go into it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct BusSend {
    /// The bus's track id.
    pub bus: String,
    /// Linear, 0 to 1.
    pub level: f64,
    /// Before the fader: the bus hears it even with the track turned down.
    #[serde(skip_serializing_if = "is_false")]
    pub pre: bool,
}

/// The kind of a track that only gathers others.
pub const BUS: &str = "bus";

impl Default for ArrangementTrack {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: "Track".into(),
            kind: default_track_kind(),
            color: 0,
            mute: false,
            solo: false,
            level: 0.8,
            pan: 0.0,
            fx: Vec::new(),
            sends: None,
            out: None,
            to: Vec::new(),
            mods: Vec::new(),
            automation: TrackAutomation::default(),
        }
    }
}

/// One automation breakpoint: a value at a beat position.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AutomationPoint {
    pub beat: f64,
    pub value: f64,
}

/// One automation lane: a parameter path plus its breakpoint envelope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AutomationLane {
    /// Target path: `track.level` | `track.pan` | `send.reverb` |
    /// `send.delay` (per-sample, at the fader) or a device path —
    /// `voice.<i>.<param>` | `voice.<i>.level` | `voice.<i>.pan` |
    /// `voice.<i>.fx.<j>.<key>` | `fx.<j>.<key>` (track insert) |
    /// `master.<key>`.
    #[serde(default)]
    pub param: String,
    #[serde(default)]
    pub points: Vec<AutomationPoint>,
    /// Out of sight in the arranger; it plays all the same.
    #[serde(default, skip_serializing_if = "is_false")]
    pub hidden: bool,
    /// The modulators that push it, written by [`crate::mods::resolved`]
    /// for what plays; never part of a project.
    #[serde(skip_deserializing, skip_serializing_if = "Vec::is_empty")]
    pub mods: Vec<LaneMod>,
}

/// Automation lanes for a track.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TrackAutomation {
    #[serde(default)]
    pub lanes: Vec<AutomationLane>,
}

fn default_track_name() -> String {
    "Track".into()
}
fn default_track_kind() -> String {
    "instrument".into()
}
fn default_track_level() -> f32 {
    0.8
}
fn default_true() -> bool {
    true
}
fn is_zero(v: &f64) -> bool {
    *v == 0.0
}

/// An audio region: a WAV file (relative to the user's Files home) placed on
/// the timeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct AudioClipConfig {
    /// Path relative to the Files home, e.g. `Music/Generated/song.wav`.
    pub src: String,
    /// Display name (defaults to the file name in the UI).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Seconds into the file where playback starts (trim).
    pub offset: f64,
    /// Fade-in / fade-out lengths in seconds (equal-power curves).
    pub fade_in: f64,
    pub fade_out: f64,
    /// Tempo of the source when known (shown in the UI, used by "match tempo").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bpm: Option<f64>,
    /// It goes at the project's tempo: made as much longer or shorter as `bpm`
    /// is from it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub follow: bool,
    /// Higher or lower, at the same speed.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub semitones: f64,
    /// What an AI song was asked with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made: Option<Made>,
}

impl AudioClipConfig {
    /// The tempo its file goes at while the project goes at `project`: that
    /// many beats of the clip are a minute of the file.
    pub fn tempo(&self, project: f64) -> f64 {
        let own = self.bpm.filter(|b| self.follow && b.is_finite() && *b > 0.0);
        own.map_or(project, |b| b.clamp(project * crate::stretch::LIMITS.0, project * crate::stretch::LIMITS.1))
    }

    /// How many times as long as in its file it lasts.
    pub fn slow(&self, project: f64) -> f64 {
        self.tempo(project) / project
    }
}

/// How an AI song came to be: kept with its clip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Made {
    /// Who wrote it, and with which model.
    pub by: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    pub style: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub lyrics: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seed: Option<u32>,
}

/// A clip on a track: a pattern (looped to `length_beats`) or an audio file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ArrangementClip {
    /// Which track (by id) this clip lives on.
    pub track: String,
    /// Start position in beats.
    pub start: f64,
    /// Clip length in beats; `None` uses the pattern's own length (or the
    /// rest of the audio file).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_beats: Option<f64>,
    /// Clip gain in dB.
    #[serde(default)]
    pub gain_db: f64,
    /// Where playback starts inside the pattern, in beats (set when a clip is
    /// split or its start is trimmed).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub offset_beats: f64,
    /// Repeat the pattern to fill `length_beats` (default true).
    #[serde(default = "default_true", rename = "loop")]
    pub looped: bool,
    /// When set, the clip plays this audio file instead of `pattern`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<AudioClipConfig>,
    pub pattern: TrackConfig,
    /// Names the clip while a program has it open (not saved): how playback
    /// knows an edited clip from another one.
    #[serde(skip)]
    pub uid: u32,
}

impl Default for ArrangementClip {
    fn default() -> Self {
        Self {
            track: String::new(),
            start: 0.0,
            length_beats: None,
            gain_db: 0.0,
            offset_beats: 0.0,
            looped: true,
            audio: None,
            pattern: TrackConfig::default(),
            uid: 0,
        }
    }
}

/// The shared reverb and delay returns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ReturnsConfig {
    /// Reverb parameters (`size`, `damping`, `predelay`, `width`, `mod`).
    pub reverb: HashMap<String, f64>,
    /// Delay parameters (`time` ms or `sync` beats, `feedback`, `damp`,
    /// `ping_pong`). The return delay has no modulation; `mod` is only read by
    /// the delay insert effect.
    pub delay: HashMap<String, f64>,
    /// Return fader gains (linear, default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reverb_level: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay_level: Option<f64>,
}

/// A full arrangement to render.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Arrangement {
    pub title: String,
    pub bpm: f64,
    /// Total length in beats (4 beats = 1 bar).
    pub length_beats: f64,
    /// Master output gain applied to the final mix.
    #[serde(default = "default_master")]
    pub master: f32,
    /// Master bus options (loudness target, glue, ceiling, width, …).
    #[serde(default)]
    pub fx: HashMap<String, f64>,
    /// Master insert chain (before the bus glue and the limiter).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub master_fx: Vec<EffectConfig>,
    #[serde(default)]
    pub returns: ReturnsConfig,
    pub tracks: Vec<ArrangementTrack>,
    pub clips: Vec<ArrangementClip>,
}

fn default_master() -> f32 {
    0.9
}

impl Default for Arrangement {
    fn default() -> Self {
        Self {
            title: "Untitled".into(),
            bpm: 120.0,
            length_beats: 16.0,
            master: 0.9,
            fx: HashMap::new(),
            master_fx: Vec::new(),
            returns: ReturnsConfig::default(),
            tracks: Vec::new(),
            clips: Vec::new(),
        }
    }
}

/// Engine limits for arrangements.
pub const MAX_TRACKS: usize = 32;
pub const MAX_CLIPS: usize = 1024;
pub const MAX_BEATS: f64 = 4096.0;

/// Parse an arrangement from JSON (clamped and validated).
pub fn parse_arrangement(value: &serde_json::Value) -> Result<Arrangement, String> {
    let mut a: Arrangement =
        serde_json::from_value(value.clone()).map_err(|e| format!("invalid arrangement: {e}"))?;
    a.bpm = a.bpm.clamp(40.0, 240.0);
    a.length_beats = a.length_beats.clamp(4.0, MAX_BEATS);
    for track in &mut a.tracks {
        // `envelope_at` assumes breakpoints are ordered by beat.
        for lane in &mut track.automation.lanes {
            lane.points.retain(|p| p.beat.is_finite() && p.value.is_finite());
            lane.points.sort_by(|x, y| x.beat.partial_cmp(&y.beat).unwrap_or(std::cmp::Ordering::Equal));
        }
        if track.fx.len() > 8 {
            return Err(format!("track `{}` has too many effects (max 8)", track.name));
        }
        if track.mods.len() > mods::MAX_MODS {
            return Err(format!("track `{}` has too many modulators (max {})", track.name, mods::MAX_MODS));
        }
        if let Some(m) = track.mods.iter().find(|m| !mods::KINDS.contains(&m.kind.as_str())) {
            return Err(format!("unknown modulator `{}` (one of {})", m.kind, mods::KINDS.join(", ")));
        }
        for e in &track.fx {
            if EffectKind::from_name(&e.kind).is_none() && !crate::plug::is(&e.kind) {
                return Err(format!("unknown effect `{}` (one of {})", e.kind, crate::fx::EFFECT_KINDS.join(", ")));
            }
        }
        track.level = track.level.clamp(0.0, 4.0);
        track.pan = track.pan.clamp(-1.0, 1.0);
        track.to.iter_mut().for_each(|s| s.level = if s.level.is_finite() { s.level.clamp(0.0, 1.0) } else { 0.0 });
    }
    if a.master_fx.len() > 8 {
        return Err("too many master effects (max 8)".into());
    }
    for e in &a.master_fx {
        if EffectKind::from_name(&e.kind).is_none() && !crate::plug::is(&e.kind) {
            return Err(format!("unknown effect `{}` (one of {})", e.kind, crate::fx::EFFECT_KINDS.join(", ")));
        }
    }
    for c in &mut a.clips {
        c.start = c.start.max(0.0);
        if let Some(l) = c.length_beats {
            c.length_beats = Some(l.clamp(0.25, MAX_BEATS));
        }
        c.gain_db = c.gain_db.clamp(-60.0, 24.0);
        c.offset_beats = if c.offset_beats.is_finite() { c.offset_beats.clamp(0.0, MAX_BEATS) } else { 0.0 };
        c.pattern.bpm = a.bpm;
        c.pattern.steps = c.pattern.steps.clamp(4, 64);
    }
    Ok(a)
}

/// Render an arrangement to WAV with the pattern-only resolver (audio clips
/// fail). Routes and tools use [`crate::mix`] with a user resolver.
pub fn render_arrangement(a: &Arrangement) -> Result<Rendered, String> {
    let mix = crate::mix::render_mix(a, &crate::audio::NoAudio, &crate::mix::MixOptions::export())?;
    Ok(encode_rendered(&mix.master, output_bits(&a.fx)))
}

/// Analysis of a finished render — returned by the AI-facing analysis tool so
/// the model can *hear* (statistically) what it built and iterate.
#[derive(Debug, Clone, Serialize)]
pub struct Analysis {
    pub duration_ms: u32,
    pub lufs: f64,
    pub peak: f32,
    pub rms_db: f64,
    pub crest_db: f64,
    pub clipped: f64,
    pub range_lu: f64,
    /// Energy in five bands: sub, low, mid, high-mid, air (fractions of total).
    pub bands: [f64; 5],
    pub channels: u32,
}

/// Measure a pattern: loudness, peak, crest and a coarse spectral balance.
pub fn analyze(cfg: &TrackConfig) -> Result<Analysis, String> {
    let p = render_planar_track(cfg)?;
    Ok(analyze_planar(&p))
}

pub fn analyze_planar(p: &PlanarRender) -> Analysis {
    analyze_channels(&p.channels, p.sample_rate as f64)
}

pub fn analyze_channels(channels: &[Vec<f32>], sr: f64) -> Analysis {
    let report = loudness::measure(channels, sr);
    let frames = channels.first().map(|c| c.len()).unwrap_or(0);
    Analysis {
        duration_ms: (frames as f64 / sr * 1000.0).round() as u32,
        lufs: report.integrated_lufs,
        peak: report.peak,
        rms_db: report.rms_db,
        crest_db: report.crest_db,
        clipped: report.clipped,
        range_lu: report.range_lu,
        bands: band_energy(channels, sr),
        channels: channels.len() as u32,
    }
}

/// Coarse 5-band energy split (Linkwitz-ish complementary one-pole taps) —
/// enough for an LLM to reason about "too much sub" or "too bright".
fn band_energy(channels: &[Vec<f32>], sr: f64) -> [f64; 5] {
    const SPLITS: [f64; 4] = [120.0, 500.0, 2000.0, 6000.0];
    let mut energy = [0.0f64; 5];
    let coefs: Vec<f64> = SPLITS.iter().map(|f| 1.0 - (-2.0 * std::f64::consts::PI * f / sr).exp()).collect();
    for ch in channels {
        let mut lp = [0.0f64; 4];
        for &sample in ch {
            let x = sample as f64;
            for i in 0..4 {
                lp[i] += (x - lp[i]) * coefs[i];
            }
            energy[0] += lp[0] * lp[0];
            energy[1] += (lp[1] - lp[0]) * (lp[1] - lp[0]);
            energy[2] += (lp[2] - lp[1]) * (lp[2] - lp[1]);
            energy[3] += (lp[3] - lp[2]) * (lp[3] - lp[2]);
            energy[4] += (x - lp[3]) * (x - lp[3]);
        }
    }
    let total: f64 = energy.iter().sum();
    if total > 0.0 {
        for e in energy.iter_mut() {
            *e /= total;
        }
    }
    energy
}

#[cfg(test)]
mod rhythm_tests {
    use super::*;

    /// The same cases as `web/macro.test.mjs`: the knob and the sound agree.
    #[test]
    fn macro_targets_follow_the_documented_formula() {
        assert_eq!(macro_target(1000.0, 0.5, 1.0, 20.0, 20000.0), 1000.0);
        assert_eq!(macro_target(0.5, 1.0, 0.25, 0.0, 1.0), 0.75);
        assert_eq!(macro_target(0.5, 0.0, 0.25, 0.0, 1.0), 0.25);
        assert_eq!(macro_target(0.5, 1.0, -0.5, 0.0, 1.0), 0.0);
        assert_eq!(macro_target(0.0, 0.75, 0.5, -1.0, 1.0), 0.5);
        assert_eq!(macro_target(0.9, 1.0, 1.0, 0.0, 1.0), 1.0);
    }

    #[test]
    fn a_base_of_zero_is_not_moved_twice() {
        let mut params = HashMap::new();
        // The window already wrote the macro's result into the parameter.
        params.insert("b_semi".to_string(), 12.0);
        let mac = MacroConfig {
            value: 0.75,
            entries: vec![MacroAssignment { path: "b_semi".into(), amount: 0.25, base: Some(0.0) }],
        };
        apply_macros("synthme", &mut params, &[mac]);
        // 0 + 0.5 * 0.25 * 48 = 6, not 12 + 6.
        assert_eq!(params["b_semi"], 6.0);
    }

    /// The same cases as `web/rhythm.test.mjs`: the grid and the sound agree.
    #[test]
    fn euclidean_rhythms_start_on_the_beat() {
        assert_eq!(rhythm_hits("e4,0", 16), vec![0, 4, 8, 12]);
        assert_eq!(rhythm_hits("e4", 16), vec![0, 4, 8, 12]);
        assert_eq!(rhythm_hits("e3", 8), vec![0, 2, 5]);
        assert_eq!(rhythm_hits("e5,0", 8), vec![0, 1, 3, 4, 6]);
        assert_eq!(rhythm_hits("e4,2", 16), vec![2, 6, 10, 14]);
        assert_eq!(rhythm_hits("e3,1", 8), vec![1, 3, 6]);
        assert_eq!(rhythm_hits("e0", 16), Vec::<u32>::new());
        assert_eq!(rhythm_hits("e16", 16).len(), 16);
        assert_eq!(rhythm_hits("e20", 16).len(), 16);
        assert_eq!(rhythm_hits(" e 2 , 1 ", 8), vec![1, 5]);
    }

    #[test]
    fn explicit_rhythms_read_only_hits_and_rests() {
        assert_eq!(rhythm_hits("x...x...", 8), vec![0, 4]);
        assert_eq!(rhythm_hits("x.x.|x.x.", 8), vec![0, 2, 4, 6]);
        assert_eq!(rhythm_hits("x x . x", 4), vec![0, 1, 3]);
        assert_eq!(rhythm_hits("xxxxxxxxxx", 4), vec![0, 1, 2, 3]);
        assert_eq!(rhythm_hits("", 8), Vec::<u32>::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fx(kind: &str, key: &str, v: f64) -> MidiFxConfig {
        MidiFxConfig { kind: kind.into(), params: HashMap::from([(key.to_string(), v)]) }
    }

    #[test]
    fn humanize_does_not_stop_the_midi_chain() {
        // Effects before and after `humanize` must all apply.
        let chain = vec![
            fx("gate", "amount", 0.5),
            fx("ratchet", "count", 2.0),
            fx("humanize", "amount", 0.5),
            fx("transpose", "steps", 3.0),
            fx("velocity", "amount", 0.5),
        ];
        let notes = apply_midi(&chain, 4, 0.0, 4.0, 0, 0, 0.8, 16, 0);
        assert_eq!(notes.len(), 2, "ratchet set before humanize must still split the note");
        for n in &notes {
            assert_eq!(n.degree, 3, "transpose after humanize must apply");
            assert!((n.velocity - 0.4).abs() < 1e-9, "velocity after humanize must apply");
        }
        // gate 0.5 on a 1-beat note → 0.5 beat total, starting near beat 1.
        assert!((notes[0].start - 1.0).abs() <= 0.02 + 1e-9);
        assert!(notes[1].end <= notes[0].start + 0.5 + 1e-9);

        // Probability 0 before humanize still drops the note.
        let drop = vec![fx("probability", "amount", 0.0), fx("humanize", "amount", 1.0)];
        assert!(apply_midi(&drop, 4, 0.0, 1.0, 0, 0, 0.8, 16, 0).is_empty());
    }
}

#[cfg(test)]
mod pad_tests {
    use super::*;

    fn kit(edit: impl Fn(&mut Vec<PadConfig>)) -> Channel {
        let mut v = crate::edit::voice("drumkit", "");
        edit(&mut v.pads);
        Channel::new(&v, 0, 7, 48000.0).unwrap()
    }

    /// Half a second of the pads `hit` together, unless something is still going.
    fn play(mut c: Channel, hit: &[usize]) -> (Vec<f32>, Vec<f32>) {
        c.events = hit.iter().map(|p| Ev { at: 0, id: 1 + *p as u64, on: true, freq: 0.0, vel: 0.9, pad: *p, start: 0, tail: false }).collect();
        let (mut l, mut r) = (vec![0.0; 24000 / BLOCK * BLOCK], vec![0.0; 24000 / BLOCK * BLOCK]);
        for (i, (l, r)) in l.chunks_mut(BLOCK).zip(r.chunks_mut(BLOCK)).enumerate() {
            c.render_block(Some(i * BLOCK), BLOCK, l, r);
        }
        (l, r)
    }

    fn power(x: &[f32]) -> f32 {
        x.iter().map(|v| v * v).sum()
    }

    #[test]
    fn a_pad_has_its_own_level_place_and_effects() {
        let plain = play(kit(|_| {}), &[0]);
        assert!(power(&plain.0) > 0.0);
        let soft = play(kit(|p| p[0].level = Some(0.5)), &[0]);
        assert!((power(&soft.0) / power(&plain.0) - 0.25).abs() < 0.001);
        let left = play(kit(|p| p[0].pan = Some(-1.0)), &[0]);
        assert!(power(&left.0) > 0.0 && power(&left.1) < 1e-6 * power(&left.0));
        let driven = |p: &mut Vec<PadConfig>| p[0].fx = vec![EffectConfig { kind: "distortion".into(), ..Default::default() }];
        assert_ne!(play(kit(driven), &[0]).0, plain.0);
        // The others stay as they were.
        assert_eq!(play(kit(driven), &[1]).0, play(kit(|_| {}), &[1]).0);
    }

    #[test]
    fn a_pads_knobs_show_what_it_plays() {
        for (i, kind) in voices::DRUM_KINDS.iter().enumerate() {
            let as_is = play(kit(|p| p[0].kind = kind.to_string()), &[0]);
            let said = play(
                kit(|p| {
                    p[0].kind = kind.to_string();
                    p[0].params = voices::param_defs_for(kind).iter().map(|d| (d.key.to_string(), voices::kind_params(kind).get(d.key).copied().unwrap_or(d.default))).collect();
                }),
                &[0],
            );
            assert!(as_is.0 == said.0, "{i} {kind}: its knobs at rest change its sound");
        }
    }
}
