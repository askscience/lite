//! What a musician does to a project: new patterns and tracks, splitting,
//! trimming and copying clips, notes and steps, macros, automation, the
//! launcher. LiteAura's window did this in JavaScript; here it works on the
//! engine's own types, without a display.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::engine::{
    default_pads, macro_target, pattern_beats, rhythm_hits, Arrangement, ArrangementClip, ArrangementTrack, AudioClipConfig, AutomationLane, EffectConfig, MacroConfig, NoteOverride, TrackConfig, TrackSends, VoiceConfig, BUS,
};
use crate::dsp::sample::{self, SampleConfig};
use crate::fx;
use crate::grid::{self, GridModule, GridPatch};
use crate::rt::LaunchSet;
use crate::voices::{self, ParamDef};

/// Instruments the window offers, in its order.
pub const KINDS: [&str; 28] = [
    "kick", "snare", "hat", "clap", "tom", "perc", "bass", "pluck", "lead", "pad", "sub", "organ", "ep", "bell", "strings", "brass", "synthme", "grid", "drumkit", "rim", "cowbell", "shaker", "crash", "ride", "fm", "sample", "sampler", "sfkit",
];

/// Tracks colors to choose from.
pub const COLORS: u32 = 8;
/// Voices the editor puts in one pattern, effects in one chain.
pub const MAX_EDIT_VOICES: usize = 12;
pub const MAX_FX: usize = 8;
/// The piano roll's range, in degrees around A4.
pub const DEG_LO: i32 = -36;
pub const DEG_HI: i32 = 48;

/// An instrument's name.
pub fn kind_label(kind: &str) -> &'static str {
    match kind {
        k if crate::plug::is(k) => crate::plug::label(k),
        "kick" => "Kick",
        "snare" => "Snare",
        "hat" => "Hat",
        "clap" => "Clap",
        "tom" => "Tom",
        "perc" => "Perc",
        "rim" => "Rim",
        "cowbell" => "Cowbell",
        "shaker" => "Shaker",
        "crash" => "Crash",
        "ride" => "Ride",
        "bass" => "Bass",
        "pluck" => "Pluck",
        "lead" => "Lead",
        "pad" => "Pad",
        "sub" => "Sub",
        "organ" => "Organ",
        "ep" => "E-Piano",
        "bell" => "Bell",
        "strings" => "Strings",
        "brass" => "Brass",
        "synthme" => "SynthMe",
        "fm" => "FM",
        "grid" => "WaveMe",
        "drumkit" => "Drum Machine",
        "sample" => "Sampler",
        "sampler" => "SoundFont",
        "sfkit" => "SoundFont Kit",
        _ => "?",
    }
}

/// Notes on a piano roll, rather than hits on a step grid.
pub fn is_melodic(kind: &str) -> bool {
    voices::is_melodic(kind) || kind == "grid"
}

/* ── patterns ───────────────────────────────────────────────── */

pub fn voice(kind: &str, rhythm: &str) -> VoiceConfig {
    VoiceConfig { kind: kind.into(), rhythm: rhythm.into(), accent: Some(0.0), pads: if kind == "drumkit" { default_pads() } else { Vec::new() }, ..VoiceConfig::default() }
}

fn pattern(title: &str, voices: Vec<VoiceConfig>) -> TrackConfig {
    // A touch of plate, so that new clips do not sound bone-dry.
    let fx = [("reverb_mix", 0.1), ("reverb_size", 0.55), ("reverb_damp", 0.6)].map(|(k, v)| (k.to_string(), v)).into();
    TrackConfig { title: title.into(), voices, fx, ..TrackConfig::default() }
}

pub fn kit_pattern() -> TrackConfig {
    pattern("Kit", vec![voice("kick", "e4,0"), voice("hat", "e8,2"), voice("snare", "e4,8")])
}

pub fn bass_pattern() -> TrackConfig {
    pattern("Bass", vec![VoiceConfig { octave: -2, ..voice("bass", "x...x...x...x...") }])
}

pub fn lead_pattern() -> TrackConfig {
    pattern("Lead", vec![VoiceConfig { degree: 4, ..voice("lead", "x.x.x.x.x.x.x.x.") }])
}

pub fn pad_pattern() -> TrackConfig {
    pattern("Pad", vec![VoiceConfig { octave: -1, ..voice("pad", "x...x...x...x...") }])
}

/// One instrument with a plain rhythm.
pub fn simple_pattern(kind: &str) -> TrackConfig {
    let v = if kind == "drumkit" {
        VoiceConfig { notes: [0, 4, 8, 12].map(|step| NoteOverride { step, ..NoteOverride::default() }).into(), ..voice(kind, "") }
    } else {
        // Octave 0 is the A4 octave: basses sit two below, pads and keys one
        // below, leads and bells at it.
        let octave = match kind {
            "bass" | "sub" => -2,
            "lead" | "bell" | "pluck" | "synthme" | "fm" => 0,
            _ => -1,
        };
        VoiceConfig { octave, ..voice(kind, "x.x.x.x.x.x.x.x.") }
    };
    pattern(kind_label(kind), vec![v])
}

/// The pattern a new clip gets on the track at place `i`.
pub fn default_pattern(i: usize, with_pad: bool) -> TrackConfig {
    match i % if with_pad { 4 } else { 3 } {
        0 => kit_pattern(),
        1 => bass_pattern(),
        2 => lead_pattern(),
        _ => pad_pattern(),
    }
}

/// One beat of a voice as it sounds, to hear a note.
pub fn audition(p: &TrackConfig, v: &VoiceConfig, degree: i32, octave: i32, pad: usize) -> TrackConfig {
    let mut one = VoiceConfig { midi: Vec::new(), accent: Some(0.0), level: Some(0.8), pan: Some(0.0), rhythm: String::new(), notes: Vec::new(), ..v.clone() };
    if v.kind == "drumkit" {
        one.notes = vec![NoteOverride { step: 0, length: 1, degree: pad as i32, octave: 0, velocity: Some(0.9), ..NoteOverride::default() }];
    } else if is_melodic(&v.kind) {
        one.notes = vec![NoteOverride { step: 0, length: 4, degree, octave, velocity: Some(0.85), ..NoteOverride::default() }];
        one.rhythm = "x...".into();
        (one.degree, one.octave) = (degree, octave);
    } else {
        one.rhythm = "x...".into();
    }
    TrackConfig { title: "audition".into(), bpm: p.bpm, steps: 4, swing: 0.0, tuning: p.tuning.clone(), ref_hz: p.ref_hz, voices: vec![one], fx: Default::default(), own_sound: false }
}

const NOTE_NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];

/// "A4" for degree 0 in twelve tones, the degree's number in other tunings.
pub fn degree_label(degree: i32, tuning: &str) -> String {
    if tuning == "edo12" {
        let midi = degree + 69;
        format!("{}{}", NOTE_NAMES[midi.rem_euclid(12) as usize], midi.div_euclid(12) - 1)
    } else {
        degree.to_string()
    }
}

/// A black key.
pub fn is_black(degree: i32, tuning: &str) -> bool {
    tuning == "edo12" && matches!((degree + 69).rem_euclid(12), 1 | 3 | 6 | 8 | 10)
}

/* ── steps and notes ────────────────────────────────────────── */

pub fn cells(rhythm: &str, steps: u32) -> Vec<bool> {
    let mut out = vec![false; steps as usize];
    for h in rhythm_hits(rhythm, steps) {
        out[h as usize] = true;
    }
    out
}

pub fn cells_to_rhythm(cells: &[bool]) -> String {
    cells.iter().map(|on| if *on { 'x' } else { '.' }).collect()
}

/// The note sounding at a step.
pub fn note_at(v: &VoiceConfig, step: u32) -> Option<usize> {
    v.notes.iter().position(|n| n.step <= step && step < n.step + n.length.max(1))
}

/// Turns a step on or off; true when it is on now.
pub fn toggle_step(v: &mut VoiceConfig, step: u32, steps: u32) -> bool {
    if is_melodic(&v.kind) {
        own_notes(v, steps);
        let on = match note_at(v, step) {
            Some(i) => {
                v.notes.remove(i);
                false
            }
            None => {
                v.notes.push(NoteOverride { step, length: 1, degree: v.degree, octave: v.octave, velocity: None, ..NoteOverride::default() });
                true
            }
        };
        rhythm_from_notes(v, steps);
        return on;
    }
    let mut c = cells(&v.rhythm, steps);
    let Some(cell) = c.get_mut(step as usize) else { return false };
    *cell = !*cell;
    let on = *cell;
    v.rhythm = cells_to_rhythm(&c);
    on
}

/// One drum: hits without a pitch. Its rhythm is a string of steps, or, once
/// that is empty, notes.
pub fn is_one_drum(v: &VoiceConfig) -> bool {
    v.kind != "drumkit" && !is_melodic(&v.kind)
}

/// Writes out as notes what only has a rhythm, so that editing one keeps the
/// others and any grid can take them.
pub fn own_notes(v: &mut VoiceConfig, steps: u32) {
    let (drum, kit) = (is_one_drum(v), v.kind == "drumkit");
    let written = if drum { v.rhythm.trim().is_empty() } else { !v.notes.is_empty() };
    if written {
        return;
    }
    let (degree, octave) = if kit { (0, 0) } else { (v.degree, v.octave) };
    v.notes = rhythm_hits(&v.rhythm, steps).into_iter().map(|step| NoteOverride { step, degree, octave, ..NoteOverride::default() }).collect();
    if drum || kit {
        v.rhythm.clear();
    }
}

/// Where the hits of a voice are, in steps.
pub fn starts(v: &VoiceConfig, steps: u32) -> Vec<f64> {
    if v.notes.is_empty() || is_one_drum(v) && !v.rhythm.trim().is_empty() {
        return rhythm_hits(&v.rhythm, steps).into_iter().map(f64::from).collect();
    }
    v.notes.iter().map(NoteOverride::at).collect()
}

/// Turns a cell `unit` steps wide on or off (`None`: the other way round);
/// true when it is on now. On the plain grid a drum keeps its rhythm.
pub fn set_cell(v: &mut VoiceConfig, at: f64, unit: f64, steps: u32, want: Option<bool>) -> bool {
    let plain = is_melodic(&v.kind) || is_one_drum(v) && (v.notes.is_empty() || !v.rhythm.trim().is_empty());
    if unit == 1.0 && plain {
        let now = cells(&v.rhythm, steps).get(at as usize).copied().unwrap_or(false);
        return if want == Some(now) { now } else { toggle_step(v, at as u32, steps) };
    }
    own_notes(v, steps);
    let here = |n: &NoteOverride| n.at() > at - 0.01 && n.at() < at + unit - 0.01;
    let now = v.notes.iter().any(here);
    if want == Some(now) {
        return now;
    }
    if now {
        v.notes.retain(|n| !here(n));
    } else {
        let new = NoteOverride { degree: v.degree, octave: v.octave, ..NoteOverride::default() };
        v.notes.push(new.placed(at, unit));
    }
    rhythm_from_notes(v, steps);
    !now
}

/// The rhythm its notes make. Drums have theirs in the notes alone.
pub fn rhythm_from_notes(v: &mut VoiceConfig, steps: u32) {
    if !is_melodic(&v.kind) {
        v.rhythm.clear();
        return;
    }
    let mut c = vec![false; steps as usize];
    for n in &v.notes {
        for s in n.step..(n.step + n.length.max(1)).min(steps) {
            c[s as usize] = true;
        }
    }
    v.rhythm = cells_to_rhythm(&c);
}

/// A Euclidean rhythm on the voice, as notes too when it is melodic.
pub fn fill(v: &mut VoiceConfig, hits: u32, rotation: u32, steps: u32) {
    v.rhythm = format!("e{hits},{rotation}");
    v.notes.clear();
    if !is_one_drum(v) {
        own_notes(v, steps);
    }
}

pub fn clear(v: &mut VoiceConfig, steps: u32) {
    v.rhythm = ".".repeat(steps as usize);
    v.notes.clear();
}

pub fn set_steps(p: &mut TrackConfig, steps: u32) {
    p.steps = steps;
    for v in &mut p.voices {
        v.notes.retain(|n| n.step < steps);
    }
}

/* ── parameters ─────────────────────────────────────────────── */

/// A parameter's value: the voice's own, else its kind's.
pub fn synth_value(v: &VoiceConfig, d: &ParamDef) -> f64 {
    v.synth.get(d.key).copied().unwrap_or_else(|| voices::kind_params(&v.kind).get(d.key).copied().unwrap_or(d.default))
}

pub fn fx_value(e: &EffectConfig, d: &ParamDef) -> f64 {
    e.params.get(d.key).copied().unwrap_or(d.default)
}

pub fn voice_level(v: &VoiceConfig) -> f64 {
    v.level.unwrap_or_else(|| voices::default_level(&v.kind)) as f64
}

pub fn voice_pan(v: &VoiceConfig) -> f64 {
    v.pan.unwrap_or_else(|| voices::default_pan(&v.kind)) as f64
}

/// A knob of a voice a macro or a lane can turn.
#[derive(Clone, Debug, PartialEq)]
pub struct Knob {
    /// `cutoff`, `level`, `fx0.drive`.
    pub path: String,
    /// The effect it belongs to.
    pub fx: Option<usize>,
    /// The module it belongs to: its kind, which of them where there are several.
    pub module: Option<(String, Option<usize>)>,
    pub label: &'static str,
    pub min: f64,
    pub max: f64,
}

/// Every knob of a voice: its instrument, its output, its effects.
pub fn voice_knobs(v: &VoiceConfig) -> Vec<Knob> {
    let k = |path: &str, label, min, max| Knob { path: path.into(), fx: None, module: None, label, min, max };
    let mut out: Vec<Knob> = voices::param_defs_for(&v.kind).iter().map(|d| k(d.key, d.label, d.min, d.max)).collect();
    for (g, i, m) in v.grid.iter().filter(|_| v.kind == "grid").flat_map(|g| g.modules.iter().enumerate().map(move |(i, m)| (g, i, m))) {
        out.extend(turned(m).map(|d| Knob { path: grid::path(&m.id, d.key), fx: None, module: Some((m.kind.clone(), module_nth(g, i))), label: d.label, min: d.min, max: d.max }));
    }
    out.extend([k("level", "Level", 0.0, 2.0), k("pan", "Pan", -1.0, 1.0), k("accent", "Accent", 0.0, 0.6)]);
    for (i, e) in v.fx.iter().enumerate() {
        out.extend(fx::param_defs(&e.kind).iter().map(|d| Knob { path: format!("fx{i}.{}", d.key), fx: Some(i), module: None, label: d.label, min: d.min, max: d.max }));
    }
    out
}

/// The knobs of a module: what is chosen from a list is not turned.
fn turned(m: &GridModule) -> impl Iterator<Item = &'static ParamDef> {
    grid::module_params(&m.kind).iter().filter(|d| d.choices.is_empty())
}

/// How the modules of a patch are told apart: which of its kind it is.
pub fn module_nth(p: &GridPatch, i: usize) -> Option<usize> {
    let kind = &p.modules.get(i)?.kind;
    let alike = p.modules.iter().filter(|m| m.kind == *kind).count();
    (alike > 1).then(|| p.modules[..i].iter().filter(|m| m.kind == *kind).count() + 1)
}

fn fx_path(path: &str) -> Option<(usize, &str)> {
    let (i, key) = path.strip_prefix("fx")?.split_once('.')?;
    Some((i.parse().ok()?, key))
}

pub fn knob_value(v: &VoiceConfig, path: &str) -> f64 {
    if let Some((i, key)) = fx_path(path) {
        let Some(e) = v.fx.get(i) else { return 0.0 };
        return fx::param_defs(&e.kind).iter().find(|d| d.key == key).map_or(0.0, |d| fx_value(e, d));
    }
    if let Some((id, key)) = grid::of_path(path) {
        let m = v.grid.as_ref().and_then(|g| g.module(id));
        return m.and_then(|m| Some(grid::value(m, grid::module_params(&m.kind).iter().find(|d| d.key == key)?))).unwrap_or(0.0);
    }
    match path {
        "level" => voice_level(v),
        "pan" => voice_pan(v),
        "accent" => v.accent.unwrap_or(0.0),
        _ => voices::param_defs_for(&v.kind).iter().find(|d| d.key == path).map_or(0.0, |d| synth_value(v, d)),
    }
}

pub fn set_knob(v: &mut VoiceConfig, path: &str, value: f64) {
    if let Some((i, key)) = fx_path(path) {
        if let Some(e) = v.fx.get_mut(i) {
            e.params.insert(key.into(), value);
        }
        return;
    }
    if let Some((id, key)) = grid::of_path(path) {
        if let Some(m) = v.grid.as_mut().and_then(|g| g.modules.iter_mut().find(|m| m.id == id)) {
            m.params.insert(key.into(), value);
        }
        return;
    }
    match path {
        "level" => v.level = Some(value as f32),
        "pan" => v.pan = Some(value as f32),
        "accent" => v.accent = Some(value.clamp(0.0, 0.6)),
        _ => {
            v.synth.insert(path.into(), value);
        }
    }
}

/// Turns macro `i`: every knob it drives moves with it.
pub fn turn_macro(v: &mut VoiceConfig, i: usize, value: f64) {
    while v.macros.len() <= i {
        v.macros.push(MacroConfig::default());
    }
    v.macros[i].value = value;
    let knobs = voice_knobs(v);
    for e in 0..v.macros[i].entries.len() {
        let Some(k) = knobs.iter().find(|k| k.path == v.macros[i].entries[e].path) else { continue };
        // No stored base: the target's value now is the knob's centre.
        let now = knob_value(v, &k.path);
        let entry = &mut v.macros[i].entries[e];
        let base = *entry.base.get_or_insert(now);
        let amount = entry.amount;
        set_knob(v, &k.path, macro_target(base, value, amount, k.min, k.max));
    }
}

/// A preset's `params` on a voice: `wave`, `synth`, `fx`, `midi`, `level`,
/// `pan`, `accent`, `grid`, whichever it has.
pub fn apply_preset(v: &mut VoiceConfig, params: &serde_json::Value) {
    let get = |k: &str| params.get(k).cloned().filter(|x| !x.is_null());
    if let Some(w) = get("wave").and_then(|x| x.as_str().map(str::to_string)) {
        v.wave = Some(w);
    }
    if let Some(m) = get("synth").and_then(|x| serde_json::from_value::<std::collections::HashMap<String, f64>>(x).ok()) {
        v.synth.extend(m);
    }
    if let Some(f) = get("fx").and_then(|x| serde_json::from_value(x).ok()) {
        v.fx = f;
    }
    if let Some(m) = get("midi").and_then(|x| serde_json::from_value(x).ok()) {
        v.midi = m;
    }
    if let Some(g) = get("grid").and_then(|x| serde_json::from_value(x).ok()) {
        v.grid = Some(g);
    }
    if let Some(l) = get("level").and_then(|x| x.as_f64()) {
        v.level = Some(l as f32);
    }
    if let Some(p) = get("pan").and_then(|x| x.as_f64()) {
        v.pan = Some(p as f32);
    }
    if let Some(a) = get("accent").and_then(|x| x.as_f64()) {
        v.accent = Some(a.clamp(0.0, 0.6));
    }
}

/// What a voice saves as a preset.
pub fn preset_params(v: &VoiceConfig) -> serde_json::Value {
    let mut p = serde_json::json!({ "synth": v.synth, "fx": v.fx, "accent": v.accent.unwrap_or(0.0) });
    for (k, x) in [("wave", serde_json::json!(v.wave)), ("level", serde_json::json!(v.level)), ("pan", serde_json::json!(v.pan)), ("grid", serde_json::json!(v.grid))] {
        if !x.is_null() {
            p[k] = x;
        }
    }
    if !v.midi.is_empty() {
        p["midi"] = serde_json::json!(v.midi);
    }
    p
}

/* ── the arrangement ────────────────────────────────────────── */

/// Lengths of the audio files a project uses, by path, in seconds.
pub type Durations = std::collections::HashMap<String, f64>;

/// An empty project.
pub fn blank(title: &str) -> Arrangement {
    Arrangement { title: title.into(), length_beats: 32.0, fx: [("ceiling".to_string(), -1.0)].into(), ..Arrangement::default() }
}

/// A drum kit written without pads (the assistant's, an old project's) plays the usual
/// ones: they are written in it, so the window has them to show and to edit.
pub fn fill_pads(p: &mut TrackConfig) {
    for v in p.voices.iter_mut().filter(|v| v.kind == "drumkit" && v.pads.is_empty()) {
        v.pads = default_pads();
    }
}

/// Names the clips that have none yet, and gives kits their pads.
pub fn name_clips(a: &mut Arrangement, next: &mut u32) {
    a.clips.iter_mut().for_each(|c| fill_pads(&mut c.pattern));
    let mut seen = std::collections::HashSet::new();
    for c in &mut a.clips {
        if c.uid == 0 || !seen.insert(c.uid) {
            *next += 1;
            c.uid = *next;
            seen.insert(c.uid);
        }
    }
}

/// A clip's length in beats: set, else one pass of its pattern or the rest
/// of its file.
pub fn clip_beats(c: &ArrangementClip, bpm: f64, files: &Durations) -> f64 {
    if let Some(b) = c.length_beats.filter(|b| *b > 0.0) {
        return b;
    }
    match &c.audio {
        Some(a) => files.get(&a.src).map_or(4.0, |d| ((d - a.offset) * a.tempo(bpm) / 60.0).max(0.25)),
        None => (pattern_beats(&c.pattern) - if c.looped { 0.0 } else { c.offset_beats }).max(0.25),
    }
}

/// The last beat anything plays at.
pub fn content_end(a: &Arrangement, files: &Durations) -> f64 {
    a.clips.iter().fold(a.length_beats, |e, c| e.max(c.start + clip_beats(c, a.bpm, files)))
}

/// Grows the arrangement, in whole bars, so that every clip fits.
pub fn fit_length(a: &mut Arrangement, files: &Durations) {
    let end = a.clips.iter().fold(4.0f64, |e, c| e.max(c.start + clip_beats(c, a.bpm, files)));
    a.length_beats = a.length_beats.max((end / 4.0).ceil() * 4.0).min(crate::engine::MAX_BEATS);
}

pub fn track_of(a: &Arrangement, c: &ArrangementClip) -> Option<usize> {
    a.tracks.iter().position(|t| t.id == c.track)
}

pub(crate) fn new_track(a: &Arrangement, name: &str, kind: &str) -> ArrangementTrack {
    ArrangementTrack { id: format!("t-{}", crate::store::short_id()), name: name.into(), kind: kind.into(), color: a.tracks.len() as u32 % COLORS, ..ArrangementTrack::default() }
}

/// A new track playing `p` from the start. The place of its clip.
pub fn add_track(a: &mut Arrangement, name: &str, p: TrackConfig) -> usize {
    let t = new_track(a, name, "instrument");
    a.clips.push(ArrangementClip { track: t.id.clone(), pattern: p, ..ArrangementClip::default() });
    a.tracks.push(t);
    a.clips.len() - 1
}

/// Whether a track has an instrument: neither files nor a bus.
pub fn is_played(t: &ArrangementTrack) -> bool {
    t.kind != "audio" && t.kind != BUS
}

/// A new bus that changes nothing of what goes into it. Its place.
pub fn add_bus(a: &mut Arrangement, name: &str) -> Option<usize> {
    if a.tracks.len() >= crate::engine::MAX_TRACKS {
        return None;
    }
    let t = ArrangementTrack { level: 1.0, sends: Some(TrackSends::default()), ..new_track(a, name, BUS) };
    a.tracks.push(t);
    Some(a.tracks.len() - 1)
}

/// The same instruments with nothing written: what a new clip or track has.
pub fn emptied(mut p: TrackConfig) -> TrackConfig {
    for v in &mut p.voices {
        v.notes.clear();
        v.rhythm.clear();
    }
    p
}

/// What a new clip on a track has: the instrument of its last clip, or with
/// none left the one its name says, with nothing written.
pub fn track_pattern(a: &Arrangement, track: usize) -> Option<TrackConfig> {
    let t = a.tracks.get(track).filter(|t| is_played(t))?;
    // One with a sound of its own only when there is no other.
    let last = a.clips.iter().filter(|c| c.track == t.id && c.audio.is_none()).max_by(|x, y| y.pattern.own_sound.cmp(&x.pattern.own_sound).then(x.start.total_cmp(&y.start)));
    if let Some(c) = last {
        return Some(TrackConfig { own_sound: false, ..emptied(c.pattern.clone()) });
    }
    let named = t.name.to_lowercase();
    Some(emptied(match KINDS.iter().find(|k| named.starts_with(**k)) {
        Some(k) => simple_pattern(k),
        None => lead_pattern(),
    }))
}

/// A clip with the track's own instrument on the bar at `beat`, or right
/// after the clip that is in the way. Its place.
pub fn add_clip_at(a: &mut Arrangement, track: usize, beat: f64, files: &Durations) -> Option<usize> {
    let p = track_pattern(a, track)?;
    let id = a.tracks[track].id.clone();
    let mut start = (beat.max(0.0) / 4.0).floor() * 4.0;
    let mut spans: Vec<(f64, f64)> = a.clips.iter().filter(|c| c.track == id).map(|c| (c.start, c.start + clip_beats(c, a.bpm, files))).collect();
    spans.sort_by(|x, y| x.0.total_cmp(&y.0));
    for (from, to) in &spans {
        if start >= *from && start < *to {
            start = *to;
        }
    }
    // Not over the one that follows.
    let room = spans.iter().map(|s| s.0 - start).filter(|r| *r > 0.01).fold(f64::INFINITY, f64::min);
    let length = (room < crate::engine::pattern_beats(&p)).then_some(room);
    a.clips.push(ArrangementClip { track: id, start, length_beats: length, pattern: p, ..ArrangementClip::default() });
    fit_length(a, files);
    Some(a.clips.len() - 1)
}

/// A WAV file on a new track of its own, at `start`. The place of its clip.
pub fn add_audio(a: &mut Arrangement, path: &str, name: &str, start: f64, bpm: Option<f64>) -> usize {
    let t = ArrangementTrack { sends: Some(TrackSends::default()), ..new_track(a, name, "audio") };
    a.clips.push(ArrangementClip {
        track: t.id.clone(),
        start,
        looped: false,
        audio: Some(AudioClipConfig { src: path.into(), name: name.into(), offset: 0.0, fade_in: 0.005, fade_out: 0.05, bpm, ..AudioClipConfig::default() }),
        pattern: TrackConfig { voices: Vec::new(), ..TrackConfig::default() },
        ..ArrangementClip::default()
    });
    a.tracks.push(t);
    a.clips.len() - 1
}

/// A new clip after the others of a track. Its place.
pub fn add_clip(a: &mut Arrangement, track: usize, p: TrackConfig, files: &Durations) -> Option<usize> {
    let id = a.tracks.get(track)?.id.clone();
    let start = a.clips.iter().filter(|c| c.track == id).fold(0.0f64, |e, c| e.max(c.start + clip_beats(c, a.bpm, files)));
    a.clips.push(ArrangementClip { track: id, start: (start / 4.0).ceil() * 4.0, pattern: p, ..ArrangementClip::default() });
    fit_length(a, files);
    Some(a.clips.len() - 1)
}

pub fn remove_track(a: &mut Arrangement, i: usize) {
    if i < a.tracks.len() {
        let id = a.tracks.remove(i).id;
        a.clips.retain(|c| c.track != id);
        crate::route::forget(&mut a.tracks, &id);
    }
}

/// Cuts a clip in two at an arrangement beat: the second half goes on with
/// the pattern or the file from there. False outside the clip.
pub fn split(a: &mut Arrangement, i: usize, beat: f64, files: &Durations) -> bool {
    let bpm = a.bpm;
    let Some(c) = a.clips.get_mut(i) else { return false };
    let dur = clip_beats(c, bpm, files);
    // The caller snaps: the cut falls where it was shown.
    let at = beat;
    if at <= c.start + 0.1 || at >= c.start + dur - 0.1 {
        return false;
    }
    let cut = at - c.start;
    let mut second = c.clone();
    second.uid = 0;
    c.length_beats = Some(cut);
    second.start = at;
    second.length_beats = Some(dur - cut);
    if let (Some(x), Some(y)) = (&mut c.audio, &mut second.audio) {
        y.offset = x.offset + cut * 60.0 / x.tempo(bpm);
        y.fade_in = 0.005;
        x.fade_out = 0.005;
    } else {
        second.offset_beats = c.offset_beats + cut;
        second.looped = true;
        c.looped = true;
    }
    a.clips.insert(i + 1, second);
    true
}

/// An audio clip becomes notes, on its track when that has no other clip, else
/// on a new one: its file in slices on a
/// sampler, one a key, played where they were. `duration` and `attacks` are the
/// file's, in seconds. The place of the first clip.
pub fn slice(a: &mut Arrangement, i: usize, duration: f64, attacks: &[(f64, f32)], files: &Durations) -> Option<usize> {
    /// Beats of the longest pattern.
    const MOST: f64 = 16.0;
    let c = a.clips.get(i)?.clone();
    let x = c.audio.as_ref()?;
    let of = track_of(a, &c)?;
    let alone = a.clips.iter().filter(|o| o.track == c.track).count() == 1;
    if !alone && a.tracks.len() >= crate::engine::MAX_TRACKS || duration <= 0.0 {
        return None;
    }
    let beats = clip_beats(&c, a.bpm, files);
    let per = x.tempo(a.bpm) / 60.0;
    let (from, to) = (x.offset.clamp(0.0, duration), (x.offset + beats / per).clamp(0.0, duration));
    let mut v = voice("sample", "");
    v.octave = -2;
    v.sample = Some(SampleConfig { src: x.src.clone(), cuts: Vec::new() });
    v.synth = [("slice", sample::ATTACKS), ("hold", 1.0), ("poly", 1.0), ("root", 45.0), ("start", from / duration), ("end", to / duration), ("tune", x.semitones)].map(|(k, x)| (k.to_string(), x)).into();
    let get = |k: &str| voices::param_defs_for("sample").iter().find(|d| d.key == k).map_or(0.0, |d| synth_value(&v, d));
    let cuts = sample::cuts(get, &[], attacks, duration)?;
    // Beats from the start of the clip.
    let at: Vec<f64> = cuts.iter().map(|s| (s - from) * per).collect();
    let name = if x.name.is_empty() { a.tracks[of].name.clone() } else { x.name.clone() };
    let track = if alone {
        a.tracks[of].kind = "instrument".into();
        a.tracks[of].id.clone()
    } else {
        let new = new_track(a, &name, "instrument");
        let old = &a.tracks[of];
        let t = ArrangementTrack { level: old.level, pan: old.pan, sends: old.sends.clone(), fx: old.fx.clone(), out: old.out.clone(), ..new };
        let id = t.id.clone();
        a.tracks.insert(of + 1, t);
        id
    };
    let first = a.clips.len() - 1;
    a.clips.remove(i);
    for bar in 0..(beats / MOST).ceil().max(1.0) as usize {
        let start = bar as f64 * MOST;
        let length = (beats - start).min(MOST);
        let mut p = pattern(&name, vec![v.clone()]);
        p.fx.clear();
        p.steps = [4u32, 8, 16, 32, 64].into_iter().find(|n| *n as f64 / 4.0 >= length - 1e-6).unwrap_or(64);
        for (n, b) in at.iter().enumerate().filter(|(_, b)| **b >= start - 1e-9 && **b < start + length) {
            let end = at.get(n + 1).copied().unwrap_or(beats).min(start + length);
            let mut note = NoteOverride::played((b - start) * 4.0, (end - b) * 4.0, n as i32, -2, 1.0);
            // Rounded up to the step after the last.
            if note.step >= p.steps {
                (note.step, note.nudge) = (p.steps - 1, note.nudge + 1.0);
            }
            p.voices[0].notes.push(note);
        }
        rhythm_from_notes(&mut p.voices[0], p.steps);
        a.clips.push(ArrangementClip { track: track.clone(), start: c.start + start, length_beats: Some(length), gain_db: c.gain_db, pattern: p, ..ArrangementClip::default() });
    }
    Some(first)
}

/// An audio clip follows the tempo, `own` being its file's, or goes back to its
/// own time. It plays the same part of the file.
pub fn follow_tempo(a: &mut Arrangement, i: usize, own: Option<f64>) {
    let bpm = a.bpm;
    let Some(c) = a.clips.get_mut(i) else { return };
    let Some(x) = &mut c.audio else { return };
    let was = x.tempo(bpm);
    (x.follow, x.bpm) = (own.is_some(), own.or(x.bpm));
    let now = x.tempo(bpm);
    c.length_beats = c.length_beats.map(|b| b * now / was);
}

/// Where the other clips of clip `i`'s track are: start and end.
fn others(a: &Arrangement, i: usize, files: &Durations) -> Vec<(f64, f64)> {
    let track = a.clips.get(i).map_or("", |c| c.track.as_str());
    a.clips.iter().enumerate().filter(|(j, c)| *j != i && c.track == track).map(|(_, c)| (c.start, c.start + clip_beats(c, a.bpm, files))).collect()
}

/// The beats between the start of clip `i` and the next one of its track.
pub fn room_after(a: &Arrangement, i: usize, files: &Durations) -> Option<f64> {
    let start = a.clips.get(i)?.start;
    others(a, i, files).iter().map(|s| s.0 - start).filter(|r| *r > 1e-6).min_by(f64::total_cmp)
}

/// Clip `i` was put or stretched over others of its track: what it covers
/// gives way (trimmed, cut in two or removed). Its new place.
pub fn make_room(a: &mut Arrangement, mut i: usize, files: &Durations) -> usize {
    const EPS: f64 = 1e-6;
    let bpm = a.bpm;
    let Some(c) = a.clips.get(i) else { return i };
    let (track, from, to) = (c.track.clone(), c.start, c.start + clip_beats(c, bpm, files));
    let mut j = 0;
    while j < a.clips.len() {
        let c = &a.clips[j];
        let (start, end) = (c.start, c.start + clip_beats(c, bpm, files));
        if j == i || c.track != track || end <= from + EPS || start >= to - EPS {
            j += 1;
            continue;
        }
        let (head, tail) = (from - start > EPS, end - to > EPS);
        let rest = tail.then(|| {
            let mut r = c.clone();
            r.uid = 0;
            r.start = to;
            r.length_beats = Some(end - to);
            match &mut r.audio {
                Some(x) => {
                    x.offset += (to - start) * 60.0 / x.tempo(bpm);
                    x.fade_in = 0.005;
                }
                None => r.offset_beats += to - start,
            }
            r
        });
        if head {
            let c = &mut a.clips[j];
            c.length_beats = Some(from - start);
            if let Some(x) = &mut c.audio {
                x.fade_out = 0.005;
            }
            if let Some(r) = rest {
                a.clips.insert(j + 1, r);
                i += usize::from(i > j);
                j += 1;
            }
            j += 1;
        } else if let Some(r) = rest {
            a.clips[j] = r;
            j += 1;
        } else {
            a.clips.remove(j);
            i -= usize::from(i > j);
        }
    }
    i
}

/// A copy of a clip in the first free room after it. Its place.
pub fn duplicate(a: &mut Arrangement, i: usize, files: &Durations) -> Option<usize> {
    let mut c = a.clips.get(i)?.clone();
    let len = clip_beats(&c, a.bpm, files);
    let mut spans = others(a, i, files);
    spans.sort_by(|x, y| x.0.total_cmp(&y.0));
    c.start += len;
    for (from, to) in spans {
        if from < c.start + len - 1e-6 && to > c.start + 1e-6 {
            c.start = to;
        }
    }
    c.uid = 0;
    a.clips.push(c);
    fit_length(a, files);
    Some(a.clips.len() - 1)
}

/// The longest a clip can be: what is left of its file or, when it does not
/// loop, of its pattern.
pub fn longest(c: &ArrangementClip, bpm: f64, files: &Durations) -> f64 {
    match &c.audio {
        Some(a) => files.get(&a.src).map_or(f64::MAX, |d| ((d - a.offset) * a.tempo(bpm) / 60.0).max(0.25)),
        None if !c.looped => (pattern_beats(&c.pattern) - c.offset_beats).max(0.25),
        None => f64::MAX,
    }
}

/// Moves a clip's start by `delta` beats, its music staying where it is on
/// the timeline. `before`: the clip as it was when the drag began.
pub fn trim_start(c: &mut ArrangementClip, before: &ArrangementClip, delta: f64, bpm: f64, files: &Durations) {
    let spb = 60.0 / before.audio.as_ref().map_or(bpm, |a| a.tempo(bpm));
    let dur = clip_beats(before, bpm, files);
    let off = before.audio.as_ref().map_or(before.offset_beats, |a| a.offset / spb);
    // One shorter than a quarter of a beat only grows.
    let least = (-before.start).max(-off);
    let delta = delta.clamp(least, (dur - 0.25).max(least));
    c.start = before.start + delta;
    c.length_beats = Some(dur - delta);
    match &mut c.audio {
        Some(a) => a.offset = ((off + delta) * spb).max(0.0),
        None => c.offset_beats = (off + delta).max(0.0),
    }
}

/* ── automation ─────────────────────────────────────────────── */

/// What a lane can move, and how to name it.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    TrackLevel,
    TrackPan,
    /// A voice's knob: its kind and the knob's name.
    Voice(String, &'static str),
    VoiceLevel(String),
    VoicePan(String),
    VoiceFx(String, usize, &'static str),
    /// A module's knob: the kind, which of them where there are several, the knob's name.
    Module(String, Option<usize>, &'static str),
    SendReverb,
    SendDelay,
    /// A free send, by the name of its bus.
    To(String),
    TrackFx(usize, String, &'static str),
    Master(&'static str),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Automatable {
    pub path: String,
    pub target: Target,
    pub min: f64,
    pub max: f64,
}

/// Everything a track's lanes can move: its fader, the voices of its first
/// pattern, its sends and inserts, the master's gain and width.
pub fn automatable(a: &Arrangement, track: usize) -> Vec<Automatable> {
    let Some(t) = a.tracks.get(track) else { return Vec::new() };
    let x = |path: String, target, min, max| Automatable { path, target, min, max };
    let mut out = vec![x("track.level".into(), Target::TrackLevel, 0.0, 2.0), x("track.pan".into(), Target::TrackPan, -1.0, 1.0)];
    if let Some(c) = a.clips.iter().find(|c| c.track == t.id && c.audio.is_none() && !c.pattern.voices.is_empty()) {
        for (i, v) in c.pattern.voices.iter().enumerate() {
            let kind = kind_label(&v.kind).to_string();
            for d in voices::param_defs_for(&v.kind) {
                out.push(x(format!("voice.{i}.{}", d.key), Target::Voice(kind.clone(), d.label), d.min, d.max));
            }
            if let Some(g) = v.grid.as_ref().filter(|_| v.kind == "grid") {
                for (j, m) in g.modules.iter().enumerate() {
                    let target = |label| Target::Module(m.kind.clone(), module_nth(g, j), label);
                    out.extend(turned(m).map(|d| x(format!("voice.{i}.{}", grid::path(&m.id, d.key)), target(d.label), d.min, d.max)));
                }
            }
            out.push(x(format!("voice.{i}.level"), Target::VoiceLevel(kind.clone()), 0.0, 2.0));
            out.push(x(format!("voice.{i}.pan"), Target::VoicePan(kind.clone()), -1.0, 1.0));
            for (j, e) in v.fx.iter().enumerate() {
                for d in fx::param_defs(&e.kind).iter().filter(|d| !fx::is_built(&e.kind, d.key)) {
                    out.push(x(format!("voice.{i}.fx.{j}.{}", d.key), Target::VoiceFx(kind.clone(), j, d.label), d.min, d.max));
                }
            }
        }
    }
    out.push(x("send.reverb".into(), Target::SendReverb, 0.0, 1.0));
    out.push(x("send.delay".into(), Target::SendDelay, 0.0, 1.0));
    for s in &t.to {
        if let Some(b) = a.tracks.iter().find(|b| b.id == s.bus) {
            out.push(x(format!("to.{}", s.bus), Target::To(b.name.clone()), 0.0, 1.0));
        }
    }
    for (j, e) in t.fx.iter().enumerate() {
        for d in fx::param_defs(&e.kind).iter().filter(|d| !fx::is_built(&e.kind, d.key)) {
            out.push(x(format!("fx.{j}.{}", d.key), Target::TrackFx(j, fx::label(&e.kind).into(), d.label), d.min, d.max));
        }
    }
    out.push(x("master.master_gain".into(), Target::Master("Gain"), 0.0, 2.0));
    out.push(x("master.master_width".into(), Target::Master("Width"), 0.0, 2.0));
    out
}

/// The value a path has with no automation.
pub fn base_value(a: &Arrangement, track: usize, path: &str) -> f64 {
    let Some(t) = a.tracks.get(track) else { return 0.0 };
    let sends = || crate::mix::effective_sends(a, t);
    match path {
        "track.level" => return t.level as f64,
        "track.pan" => return t.pan as f64,
        "send.reverb" => return sends().reverb,
        "send.delay" => return sends().delay,
        "master.master_gain" | "master.master_width" => return a.fx.get(&path[7..]).copied().unwrap_or(1.0),
        _ => {}
    }
    if let Some(bus) = path.strip_prefix("to.") {
        return t.to.iter().find(|s| s.bus == bus).map_or(0.0, |s| s.level);
    }
    if let Some((j, key)) = path.strip_prefix("fx.").and_then(|r| r.split_once('.')) {
        let e = j.parse::<usize>().ok().and_then(|j| t.fx.get(j));
        return e.and_then(|e| fx::param_defs(&e.kind).iter().find(|d| d.key == key).map(|d| fx_value(e, d))).unwrap_or(0.0);
    }
    let Some((i, rest)) = path.strip_prefix("voice.").and_then(|r| r.split_once('.')) else { return 0.5 };
    let v = a.clips.iter().find(|c| c.track == t.id && c.audio.is_none() && !c.pattern.voices.is_empty()).and_then(|c| c.pattern.voices.get(i.parse::<usize>().ok()?));
    // `fx.<j>.<key>` in a lane is `fx<j>.<key>` on a knob.
    v.map_or(0.5, |v| knob_value(v, &rest.strip_prefix("fx.").map_or(rest.to_string(), |r| format!("fx{r}"))))
}

/// The lines and modulators of a track after item `i` of one of its lists went
/// (`list`: `fx.`, `voice.`, `voice.<n>.fx.`): those of the item go, those of
/// the ones after it follow them.
pub fn unhook(t: &mut ArrangementTrack, list: &str, i: usize) {
    let moved = |p: &str| -> Option<String> {
        let Some((n, rest)) = p.strip_prefix(list).and_then(|r| r.split_once('.')) else { return Some(p.into()) };
        match n.parse::<usize>() {
            Ok(n) if n == i => None,
            Ok(n) if n > i => Some(format!("{list}{}.{rest}", n - 1)),
            _ => Some(p.into()),
        }
    };
    let follow = |p: &mut String| moved(p).map(|n| *p = n).is_some();
    t.automation.lanes.retain_mut(|l| follow(&mut l.param));
    t.mods.iter_mut().for_each(|m| m.to.retain_mut(|x| follow(&mut x.param)));
}

/// The lane of `path` on a track, made when it has none.
pub fn lane_for<'a>(t: &'a mut ArrangementTrack, path: &str) -> &'a mut AutomationLane {
    let lanes = &mut t.automation.lanes;
    let i = lanes.iter().position(|l| l.param == path).unwrap_or_else(|| {
        lanes.push(AutomationLane { param: path.into(), ..AutomationLane::default() });
        lanes.len() - 1
    });
    &mut lanes[i]
}

/* ── what a clip looks like ─────────────────────────────────── */

/// A pattern's content for a small picture, in beats.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sketch {
    /// Start, length, pitch, velocity.
    pub notes: Vec<(f32, f32, i32, f32)>,
    /// One list of (start, velocity) per drum.
    pub drums: Vec<Vec<(f32, f32)>>,
    /// Length of a pass.
    pub beats: f32,
}

pub fn sketch(p: &TrackConfig) -> Sketch {
    let mut s = Sketch { beats: pattern_beats(p) as f32, ..Sketch::default() };
    let hits = |r: &str| rhythm_hits(r, p.steps).into_iter().map(|h| (h as f32 / 4.0, 0.85)).collect::<Vec<_>>();
    let hit = |n: &NoteOverride| ((n.at() / 4.0) as f32, n.velocity.unwrap_or(0.85) as f32);
    for v in &p.voices {
        if is_melodic(&v.kind) {
            if v.notes.is_empty() {
                s.notes.extend(hits(&v.rhythm).into_iter().map(|(b, vel)| (b, 0.25, v.degree + 12 * v.octave, vel)));
            } else {
                s.notes.extend(v.notes.iter().map(|n| ((n.at() / 4.0) as f32, (n.steps() / 4.0) as f32, n.degree + 12 * n.octave, n.velocity.unwrap_or(0.8) as f32)));
            }
        } else if v.kind == "drumkit" && !v.notes.is_empty() {
            let mut pads: BTreeMap<i32, Vec<(f32, f32)>> = BTreeMap::new();
            for n in &v.notes {
                pads.entry(n.degree.rem_euclid(16)).or_default().push(hit(n));
            }
            s.drums.extend(pads.into_values());
        } else if v.kind != "drumkit" && v.rhythm.trim().is_empty() {
            s.drums.push(v.notes.iter().map(hit).collect());
        } else {
            s.drums.push(hits(&v.rhythm));
        }
    }
    s
}

/* ── the launcher ───────────────────────────────────────────── */

/// The clip launcher: tracks by scenes, each cell a looping pattern.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Launcher {
    pub bpm: f64,
    pub tracks: Vec<ArrangementTrack>,
    pub scenes: usize,
    /// By track id, then scene.
    pub clips: BTreeMap<String, BTreeMap<usize, TrackConfig>>,
}

impl Default for Launcher {
    /// Four empty tracks.
    fn default() -> Launcher {
        let mut l = Launcher { bpm: 120.0, tracks: Vec::new(), scenes: 8, clips: BTreeMap::new() };
        for (i, (name, color, level, pan)) in [("Drums", 0, 0.85, 0.0), ("Bass", 3, 0.7, -0.1), ("Lead", 4, 0.55, 0.2), ("Pad", 5, 0.5, 0.3)].into_iter().enumerate() {
            let id = format!("lt{i}");
            l.tracks.push(ArrangementTrack { id, name: name.into(), color, level, pan, ..ArrangementTrack::default() });
        }
        l
    }
}

impl Launcher {
    pub fn clip(&self, track: usize, scene: usize) -> Option<&TrackConfig> {
        self.clips.get(&self.tracks.get(track)?.id)?.get(&scene)
    }

    pub fn clip_mut(&mut self, track: usize, scene: usize) -> Option<&mut TrackConfig> {
        self.clips.get_mut(&self.tracks.get(track)?.id)?.get_mut(&scene)
    }

    /// The track's other clips.
    pub fn others(&mut self, track: usize, scene: usize) -> impl Iterator<Item = &mut TrackConfig> {
        let row = self.tracks.get(track).and_then(|t| self.clips.get_mut(&t.id));
        row.into_iter().flatten().filter(move |(s, _)| **s != scene).map(|(_, p)| p)
    }

    pub fn set(&mut self, track: usize, scene: usize, p: Option<TrackConfig>) {
        let Some(t) = self.tracks.get(track) else { return };
        let row = self.clips.entry(t.id.clone()).or_default();
        match p {
            Some(p) => {
                row.insert(scene, p);
                self.scenes = self.scenes.max(scene + 1);
            }
            None => {
                row.remove(&scene);
            }
        }
    }

    pub fn free_scene(&self, track: usize) -> usize {
        (0..).find(|s| self.clip(track, *s).is_none()).unwrap_or(0)
    }

    pub fn add_track(&mut self, name: &str, p: TrackConfig) {
        let t = ArrangementTrack { id: format!("lt-{}", crate::store::short_id()), name: name.into(), color: self.tracks.len() as u32 % COLORS, ..ArrangementTrack::default() };
        self.clips.entry(t.id.clone()).or_default().insert(0, p);
        self.tracks.push(t);
    }

    /// A clip sent from the arranger: in the first free scene of the track of
    /// the same name, else of one with the same instrument, else on a new
    /// track. The place it took.
    pub fn send(&mut self, name: &str, p: TrackConfig) -> (usize, usize) {
        let kind = |p: &TrackConfig| p.voices.first().map(|v| v.kind.clone());
        let found = self.tracks.iter().position(|t| t.name.eq_ignore_ascii_case(name)).or_else(|| {
            let want = kind(&p)?;
            self.tracks.iter().position(|t| self.clips.get(&t.id).is_some_and(|row| row.values().any(|c| kind(c).as_ref() == Some(&want))))
        });
        match found {
            Some(t) => {
                let s = self.free_scene(t);
                self.set(t, s, Some(p));
                (t, s)
            }
            None => {
                self.add_track(name, p);
                (self.tracks.len() - 1, 0)
            }
        }
    }

    pub fn remove_track(&mut self, i: usize) {
        if i < self.tracks.len() {
            let id = self.tracks.remove(i).id;
            self.clips.remove(&id);
        }
    }

    /// For the player: the pattern of the scene each track plays.
    pub fn set_for(&self, scenes: &[Option<u16>]) -> LaunchSet {
        LaunchSet {
            bpm: self.bpm,
            tracks: self.tracks.clone(),
            loops: (0..self.tracks.len())
                .map(|t| {
                    let s = scenes.get(t).copied().flatten()?;
                    Some((s, self.clip(t, s as usize)?.clone()))
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_clip_shorter_than_a_step_can_be_trimmed() {
        let files = super::Durations::new();
        let mut a = super::blank("t");
        super::add_track(&mut a, "Lead", super::lead_pattern());
        a.clips[0].length_beats = Some(0.1);
        let before = a.clips[0].clone();
        super::trim_start(&mut a.clips[0], &before, 1.0, 120.0, &files);
        assert_eq!((a.clips[0].start, a.clips[0].length_beats), (before.start, Some(0.1)));
    }

    #[test]
    fn a_new_clip_has_the_tracks_instrument() {
        let files = super::Durations::new();
        let mut a = super::blank("t");
        super::add_track(&mut a, "Lead", super::lead_pattern());
        let i = super::add_clip_at(&mut a, 0, 1.0, &files).unwrap();
        // Over the first clip: it goes right after it.
        assert_eq!((a.clips[i].pattern.title.as_str(), a.clips[i].start), ("Lead", super::clip_beats(&a.clips[0], a.bpm, &files)));
        a.clips.clear();
        let i = super::add_clip_at(&mut a, 0, 9.0, &files).unwrap();
        assert_eq!((a.clips[i].pattern.voices[0].kind.as_str(), a.clips[i].start), ("lead", 8.0));
        let v = &a.clips[i].pattern.voices[0];
        assert!(v.notes.is_empty() && v.rhythm.is_empty(), "a new clip is empty");
    }

    #[test]
    fn clips_of_a_track_never_overlap() {
        let files = files();
        let mut a = blank("t");
        add_track(&mut a, "Lead", lead_pattern());
        a.clips[0].length_beats = Some(16.0);
        // Dropped in the middle: the one under it is cut in two around it.
        let mut c = a.clips[0].clone();
        (c.start, c.length_beats) = (4.0, Some(4.0));
        a.clips.push(c);
        let i = make_room(&mut a, 1, &files);
        let spans = |a: &Arrangement| a.clips.iter().map(|c| (c.start, clip_beats(c, a.bpm, &Durations::new()), c.offset_beats)).collect::<Vec<_>>();
        assert_eq!(spans(&a), [(0.0, 4.0, 0.0), (8.0, 8.0, 8.0), (4.0, 4.0, 0.0)]);
        assert_eq!(a.clips[i].start, 4.0);
        // Stretched over its neighbours: one goes, the other starts later.
        a.clips[i].start = 0.0;
        a.clips[i].length_beats = Some(10.0);
        let i = make_room(&mut a, i, &files);
        assert_eq!(spans(&a), [(10.0, 6.0, 10.0), (0.0, 10.0, 0.0)]);
        // A copy takes the first room that fits it.
        a.clips[i].length_beats = Some(4.0);
        let n = duplicate(&mut a, i, &files).unwrap();
        assert_eq!(a.clips[n].start, 4.0);
        let m = duplicate(&mut a, i, &files).unwrap();
        assert_eq!(a.clips[m].start, 16.0);
        assert_eq!(room_after(&a, i, &files), Some(4.0));
    }

    #[test]
    fn a_clip_sent_to_the_launcher_finds_its_track() {
        let mut l = Launcher::default();
        assert_eq!(l.send("bass", bass_pattern()), (1, 0));
        assert_eq!(l.send("Low end", bass_pattern()), (1, 1));
        assert_eq!(l.send("Keys", simple_pattern("ep")), (4, 0));
    }

    use super::*;
    use crate::engine::{AutomationPoint, MacroAssignment};
    use serde_json::json;

    fn files() -> Durations {
        [("Music/a.wav".to_string(), 10.0)].into()
    }

    #[test]
    fn steps_and_pads_toggle() {
        let mut v = voice("kick", "e4,0");
        assert!(!toggle_step(&mut v, 4, 16) && toggle_step(&mut v, 5, 16));
        assert_eq!(v.rhythm, "x....x..x...x...");
        // A melodic voice with only a rhythm keeps its other notes.
        let mut v = voice("lead", "x...x...");
        assert!(!toggle_step(&mut v, 0, 8));
        assert_eq!((v.notes.len(), v.notes[0].step, v.rhythm.as_str()), (1, 4, "....x..."));
        let mut v = voice("drumkit", "");
        fill(&mut v, 4, 0, 16);
        assert_eq!(v.notes.iter().map(|n| n.step).collect::<Vec<_>>(), [0, 4, 8, 12]);
        let mut v = voice("bass", "x...");
        fill(&mut v, 3, 1, 8);
        assert_eq!(v.notes.iter().map(|n| n.step).collect::<Vec<_>>(), [1, 3, 6]);
        clear(&mut v, 8);
        assert_eq!((v.rhythm.as_str(), v.notes.len()), ("........", 0));
    }

    #[test]
    fn drums_on_a_finer_grid() {
        let heard = |v: &VoiceConfig| crate::engine::plan_voice(v, 16, "edo12").iter().map(|n| n.start * 4.0).collect::<Vec<_>>();
        let mut v = voice("hat", "x...x...");
        let was = heard(&v);
        assert!(set_cell(&mut v, 1.0, 1.0, 16, None) && v.rhythm.starts_with("xx..x") && v.notes.is_empty(), "the plain grid keeps the rhythm");
        set_cell(&mut v, 1.0, 1.0, 16, Some(false));
        own_notes(&mut v, 16);
        assert_eq!((heard(&v), v.rhythm.as_str()), (was, ""), "as notes it plays the same");
        assert!(set_cell(&mut v, 15.75, 0.25, 16, None));
        assert_eq!((heard(&v), starts(&v, 16)), (vec![0.0, 4.0, 15.75], vec![0.0, 4.0, 15.75]), "the last 64th is inside");
        assert_eq!(sketch(&TrackConfig { voices: vec![v.clone()], ..TrackConfig::default() }).drums[0].last().unwrap().0, 15.75 / 4.0);
        // Three in the time of two sixteenths; the same cell takes its hit away.
        let third = 2.0 / 3.0;
        for i in 0..3 {
            assert!(set_cell(&mut v, 8.0 + i as f64 * third, third, 16, None));
        }
        assert_eq!(v.notes.len(), 6);
        assert!(!set_cell(&mut v, 8.0 + third, third, 16, None) && v.notes.len() == 5);
        // Notes left by another instrument do not sound over a rhythm.
        let mut v = voice("kick", "x.......x.......");
        v.notes = vec![NoteOverride { step: 3, ..NoteOverride::default() }];
        assert_eq!(heard(&v), [0.0, 8.0]);
        // A kit with a rhythm plays its first pad.
        let mut v = voice("drumkit", "x...x...");
        own_notes(&mut v, 8);
        v.notes.clear();
        assert!(crate::engine::plan_voice(&v, 8, "edo12").is_empty(), "the last hit taken away leaves nothing");
    }

    #[test]
    fn names_of_notes() {
        assert_eq!([0, 3, -9, -36].map(|d| degree_label(d, "edo12")), ["A4", "C5", "C4", "A1"]);
        assert_eq!(degree_label(5, "ji7"), "5");
        assert!(is_black(1, "edo12") && !is_black(0, "edo12") && !is_black(1, "edo19"));
    }

    #[test]
    fn clips_split_trim_and_copy() {
        let mut a = blank("t");
        let i = add_track(&mut a, "Kit", kit_pattern());
        a.clips[i].length_beats = Some(8.0);
        assert!(!split(&mut a, i, 0.0, &files()) && !split(&mut a, i, 8.0, &files()));
        assert!(split(&mut a, i, 3.0, &files()));
        let (x, y) = (&a.clips[0], &a.clips[1]);
        assert_eq!((x.length_beats, y.start, y.length_beats, y.offset_beats, y.looped), (Some(3.0), 3.0, Some(5.0), 3.0, true));
        let k = duplicate(&mut a, 1, &files()).unwrap();
        assert_eq!((a.clips[k].start, a.length_beats), (8.0, 32.0));
        // An audio clip: its file goes on from the cut, and has an end.
        let s = add_audio(&mut a, "Music/a.wav", "a", 4.0, None);
        assert_eq!(clip_beats(&a.clips[s], 120.0, &files()), 20.0);
        assert!(split(&mut a, s, 8.0, &files()));
        assert_eq!(a.clips[s + 1].audio.as_ref().unwrap().offset, 2.0);
        assert_eq!(longest(&a.clips[s + 1], 120.0, &files()), 16.0);
        let before = a.clips[s + 1].clone();
        trim_start(&mut a.clips[s + 1], &before, -10.0, 120.0, &files());
        let c = &a.clips[s + 1];
        assert_eq!((c.start, c.length_beats, c.audio.as_ref().unwrap().offset), (4.0, Some(20.0), 0.0));
        // 10 s at 90 in a project at 120: 15 beats, wherever it is cut.
        let mut b = blank("t");
        let s = add_audio(&mut b, "Music/a.wav", "a", 0.0, Some(90.0));
        follow_tempo(&mut b, s, Some(90.0));
        assert_eq!(clip_beats(&b.clips[s], 120.0, &files()), 15.0);
        assert!(split(&mut b, s, 9.0, &files()));
        assert_eq!((b.clips[s + 1].audio.as_ref().unwrap().offset, longest(&b.clips[s + 1], 120.0, &files())), (6.0, 6.0));
        follow_tempo(&mut b, s + 1, None);
        assert_eq!((b.clips[s + 1].length_beats, clip_beats(&b.clips[s], 60.0, &files())), (Some(8.0), 9.0));
        let mut n = 0;
        name_clips(&mut a, &mut n);
        let ids: std::collections::HashSet<u32> = a.clips.iter().map(|c| c.uid).collect();
        assert_eq!((ids.len(), ids.contains(&0)), (a.clips.len(), false));
        remove_track(&mut a, 0);
        assert!(a.clips.iter().all(|c| c.audio.is_some()));
    }

    #[test]
    fn macros_turn_their_knobs_about_the_base() {
        let mut v = voice("lead", "x...");
        v.fx.push(EffectConfig { kind: "delay".into(), ..EffectConfig::default() });
        v.synth.insert("cutoff".into(), 2000.0);
        v.macros = vec![MacroConfig { value: 0.5, entries: vec![MacroAssignment { path: "cutoff".into(), amount: 0.1, base: None }, MacroAssignment { path: "fx0.mix".into(), amount: 1.0, base: Some(0.3) }] }];
        turn_macro(&mut v, 0, 1.0);
        let d = voices::param_def("cutoff").unwrap();
        assert_eq!(v.synth["cutoff"], macro_target(2000.0, 1.0, 0.1, d.min, d.max));
        assert_eq!(knob_value(&v, "fx0.mix"), 1.0);
        turn_macro(&mut v, 0, 0.5);
        assert_eq!((v.synth["cutoff"], knob_value(&v, "fx0.mix")), (2000.0, 0.3));
        // The engine plays the same values.
        assert_eq!(crate::engine::voice_params(&v)["cutoff"], 2000.0);
    }

    #[test]
    fn lanes_know_what_they_move() {
        let mut a = blank("t");
        let i = add_track(&mut a, "Lead", lead_pattern());
        a.clips[i].pattern.voices[0].fx.push(EffectConfig { kind: "delay".into(), params: [("mix".to_string(), 0.7)].into(), bypass: false, side: None, file: None, state: None });
        a.tracks[0].fx.push(EffectConfig { kind: "filter".into(), ..EffectConfig::default() });
        let l = automatable(&a, 0);
        let find = |p: &str| l.iter().find(|x| x.path == p).unwrap_or_else(|| panic!("{p}"));
        assert_eq!(find("voice.0.fx.0.mix").target, Target::VoiceFx("Lead".into(), 0, "Mix"));
        assert_eq!(base_value(&a, 0, "voice.0.fx.0.mix"), 0.7);
        assert_eq!(base_value(&a, 0, "fx.0.cutoff"), 2000.0);
        assert_eq!(base_value(&a, 0, "send.reverb"), 0.1);
        for x in &l {
            let b = base_value(&a, 0, &x.path);
            assert!((x.min..=x.max).contains(&b), "{}: {b}", x.path);
        }
        lane_for(&mut a.tracks[0], "track.pan").points.push(AutomationPoint { beat: 0.0, value: 1.0 });
        assert_eq!((lane_for(&mut a.tracks[0], "track.pan").points.len(), a.tracks[0].automation.lanes.len()), (1, 1));
    }

    #[test]
    fn presets_go_there_and_back() {
        let mut v = voice("pad", "x...");
        v.synth.insert("cutoff".into(), 900.0);
        v.level = Some(0.3);
        let p = preset_params(&v);
        let mut w = voice("pad", "e2,0");
        apply_preset(&mut w, &p);
        assert_eq!((w.synth["cutoff"], w.level, w.rhythm.as_str()), (900.0, Some(0.3), "e2,0"));
        apply_preset(&mut w, &json!({ "level": 0.9 }));
        assert_eq!((w.level, w.synth["cutoff"]), (Some(0.9), 900.0));
    }

    #[test]
    fn the_launcher_hands_the_player_what_plays() {
        let mut l = Launcher::default();
        l.set(0, 0, Some(lead_pattern()));
        l.set(1, 9, Some(lead_pattern()));
        assert_eq!((l.scenes, l.free_scene(0), l.free_scene(1)), (10, 1, 0));
        let s = l.set_for(&[Some(0), Some(9), Some(4), None]);
        assert_eq!(s.loops.iter().map(|x| x.as_ref().map(|x| x.0)).collect::<Vec<_>>(), [Some(0), Some(9), None, None]);
        let back: Launcher = serde_json::from_str(&serde_json::to_string(&l).unwrap()).unwrap();
        assert_eq!(back, l);
        l.remove_track(0);
        assert_eq!((l.tracks.len(), l.clips.len()), (3, 1));
    }

    #[test]
    fn every_kind_offered_has_a_name_and_plays() {
        let mut all: Vec<&str> = KINDS.to_vec();
        all.sort();
        let mut engine: Vec<&str> = voices::KINDS.to_vec();
        engine.sort();
        assert_eq!(all, engine);
        for k in KINDS {
            assert_ne!(kind_label(k), "?");
            assert!(!sketch(&simple_pattern(k)).notes.is_empty() || !sketch(&simple_pattern(k)).drums.is_empty());
        }
    }
}
