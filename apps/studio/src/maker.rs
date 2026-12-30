//! SynthMe and WaveMe: the sound of the selected track, whole on one page. What is
//! turned here is the instrument itself: it is heard at once, on the keys, in the song
//! and in every clip of the track, and can be undone, automated and saved like the rest.

use std::time::Duration;

use lite_studio_core::engine::{ArrangementClip, MidiFxConfig, TrackConfig, VoiceConfig};
use lite_studio_core::grid::{self, GridCable, GridModule, GridPatch};
use lite_studio_core::strip::Key;
use lite_studio_core::voices::{self, ParamDef};
use lite_studio_core::{edit, fx, mods, plug, share, store};
use lite_ui::app::Cx;
use lite_ui::button::ButtonKind;
use lite_ui::i18n::{self, t};
use lite_ui::{Weight, R};

use crate::notes_fx;
use crate::paint::device;
use crate::ui::{At, Build, Hit, Kind, Tone, Zone, F, M, P, S, SMALL_H, SMALL_W};
use crate::views::module_label;
use crate::{Body, Drag, Sel, Studio, V};

pub const HEAD: f32 = 50.0;
const HEAD_NARROW: f32 = 88.0;
const LIST_W: f32 = 196.0;
const GAP: f32 = 8.0;
/// Under this the cards stand one over the other.
const COLUMNS: f32 = 760.0;
/// The least the three rows of cards need.
const ROWS: [f32; 3] = [172.0, 150.0, 150.0];
pub const MODULE_W: f32 = 196.0;
const TITLE: f32 = 28.0;
const CURVE: f32 = 50.0;
const FOOT: f32 = 78.0;
/// How large a patch is shown; under [`KNOBS`] its modules have no knobs.
pub const ZOOMS: [f32; 4] = [0.4, 0.55, 0.75, 1.0];
const KNOBS: f32 = 0.9;
/// Notes a patch plays together.
pub const NOTES: [u8; 4] = [1, 2, 4, 8];
/// What the native LFO, the filter's envelope and the strength of a key move: the source,
/// the parameter that says how much, what it moves.
pub const ROUTES: [(Source, Key, Goal); 7] = [
    (Source::Lfo, "lfo_pitch", Goal::Pitch),
    (Source::Lfo, "lfo_depth", Goal::Cutoff),
    (Source::Lfo, "lfo_amp", Goal::Volume),
    (Source::Lfo, "lfo_pan", Goal::Pan),
    (Source::Envelope, "fenv", Goal::Cutoff),
    (Source::Velocity, "vel_amp", Goal::Volume),
    (Source::Velocity, "vel_filter", Goal::Cutoff),
];

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Source {
    Lfo,
    Envelope,
    Velocity,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Goal {
    Pitch,
    Cutoff,
    Volume,
    Pan,
}

/// A curve that is drawn, and dragged where it has dots.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum G {
    /// An oscillator of SynthMe: 0 or 1.
    Wave(u8),
    Filter,
    /// The volume's envelope, or the filter's.
    Env(bool),
    Lfo,
    /// An LFO of the track: track, which.
    Turn(u8, u8),
    /// What a module of WaveMe does.
    Module(u8),
}

/// What a curve is of, once its knobs are known.
#[derive(Clone, Copy)]
pub enum Shape {
    Wave { wave: P, width: Option<P>, turns: f32 },
    Filter { kind: P, cutoff: P, res: P, poles: P, sweep: Option<P> },
    Env { attack: P, decay: P, sustain: P, release: P, bend: Option<P> },
}

pub struct Maker {
    /// Which of the list's kinds are shown, one of [`SHELVES`].
    pub shelf: u8,
    /// The filter's envelope is on show, not the volume's.
    pub of_filter: bool,
    /// The LFO on show: the instrument's, then those of the track.
    pub lfo: u8,
    /// The sound that was taken from the list, as it was.
    taken: Option<(String, Sound, VoiceConfig)>,
    /// The two versions compared, and which one plays.
    kept: [Option<VoiceConfig>; 2],
    pub second: bool,
    /// The instrument they are of.
    of: String,
    /// The levels of the oscillators that were switched off.
    was: [f64; 2],
    /// The keys were opened by the page: they close with it.
    pub keys: bool,
    pub zoom: usize,
    /// The module that is selected.
    pub module: Option<usize>,
    /// Where the next module goes, and the port it is joined to.
    pub next: ((f32, f32), Option<(usize, usize, bool)>),
    /// The last look at the sound, and how far what runs in the cables is.
    pub wave: Vec<f32>,
    pub flow: f32,
}

impl Shape {
    /// Whether it changes with a knob.
    pub fn has(&self, p: P) -> bool {
        match *self {
            Shape::Wave { wave, width, .. } => wave == p || width == Some(p),
            Shape::Filter { kind, cutoff, res, poles, sweep } => [kind, cutoff, res, poles].contains(&p) || sweep == Some(p),
            Shape::Env { attack, decay, sustain, release, bend } => [attack, decay, sustain, release].contains(&p) || bend == Some(p),
        }
    }
}

impl Default for Maker {
    fn default() -> Maker {
        Maker { shelf: 0, of_filter: false, lfo: 0, taken: None, kept: [None, None], second: false, of: String::new(), was: [0.7, 0.45], keys: false, zoom: ZOOMS.len() - 1, module: None, next: ((40.0, 40.0), None), wave: Vec::new(), flow: 0.0 }
    }
}

/// A sound of the list: ready, or saved by whoever uses it.
#[derive(Clone, Debug, PartialEq)]
pub struct Sound {
    pub name: String,
    pub kind: String,
    pub params: serde_json::Value,
    /// Its place among the saved ones.
    pub saved: Option<usize>,
    pub star: bool,
}

/// The kinds of sound, and the instruments of each.
pub const SHELVES: [(&str, &[&str]); 6] = [
    ("lite.studio.maker.all", &[]),
    ("Bass", &["bass", "sub"]),
    ("Lead", &["lead", "pluck", "brass"]),
    ("Pad", &["pad", "strings"]),
    ("lite.studio.maker.keys", &["organ", "ep", "bell"]),
    ("lite.studio.maker.mine", &[]),
];
/// Under this kind the database keeps the favourites, by name.
const STAR: &str = "favourite";

/// Whether SynthMe shows this instrument: those of the synthesizer.
pub fn is_synth(kind: &str) -> bool {
    !plug::is(kind) && voices::param_defs_for(kind).iter().any(|d| d.key == "o1w")
}

fn def(m: &GridModule, key: &str) -> Option<&'static ParamDef> {
    grid::module_params(&m.kind).iter().find(|d| d.key == key)
}

/// The parameter a control cable moves on a module.
pub fn moved(kind: &str) -> Option<Key> {
    Some(match kind {
        "filter" => "cutoff",
        "drive" => "drive",
        "gain" => "level",
        "mixer" => "balance",
        "osc" => "detune",
        _ => return None,
    })
}

/// Whether a module has a curve to show.
fn drawn(kind: &str) -> bool {
    matches!(kind, "osc" | "filter" | "env" | "lfo")
}

/// Its color: that of the same thing elsewhere.
pub fn module_color(kind: &str) -> u32 {
    device(match kind {
        "osc" | "noise" => "Oscillator",
        "env" => "Envelope",
        "lfo" => "LFO",
        "drive" => "distortion",
        "mixer" => "compressor",
        "out" => "phaser",
        k => k,
    })
}

fn split(m: &GridModule) -> (Vec<&'static ParamDef>, Vec<&'static ParamDef>) {
    grid::module_params(&m.kind).iter().partition(|d| !d.choices.is_empty())
}

/// How large a module is.
pub fn module_size(m: &GridModule, z: f32) -> (f32, f32) {
    let curve = if drawn(&m.kind) { CURVE + 6.0 } else { 0.0 };
    let (ins, outs) = Studio::ports(&m.kind);
    let ports = ins.len().max(outs.len()) as f32;
    if z < KNOBS {
        return ((MODULE_W * z).round(), (24.0 + curve * z + 6.0).max(14.0 + ports * 14.0).round());
    }
    let (lists, knobs) = split(m);
    let controls = lists.len() as f32 * 28.0 + knobs.len().div_ceil(4) as f32 * (SMALL_H + 2.0);
    (MODULE_W, (TITLE + curve + controls + 6.0).max(44.0 + ports * 20.0))
}

/// Where the modules stand: where they were put, or in order when one never was.
pub fn places(p: &GridPatch) -> Vec<(f32, f32)> {
    let put: Option<Vec<_>> = p.modules.iter().map(|m| m.at).collect();
    put.unwrap_or_else(|| in_order(p))
}

/// From left to right the way the sound goes, those of a column one under the other.
pub fn in_order(p: &GridPatch) -> Vec<(f32, f32)> {
    let columns = grid::columns(p);
    let mut low = vec![24.0f32; columns.len() + 1];
    p.modules.iter().zip(&columns).map(|(m, c)| {
        let at = (24.0 + *c as f32 * (MODULE_W + 48.0), low[*c]);
        low[*c] += module_size(m, 1.0).1 + 24.0;
        at
    }).collect()
}

struct Dice(u64);

impl Dice {
    fn new() -> Dice {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64);
        Dice(now | 1)
    }

    /// 0 to 1.
    fn roll(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn of<T: Copy>(&mut self, all: &[T]) -> T {
        all[(self.roll() * all.len() as f64) as usize % all.len()]
    }

    /// Something near `v`, within what the parameter can be.
    fn near(&mut self, d: &ParamDef, v: f64) -> f64 {
        let by = self.roll() - 0.5;
        let x = if d.log && d.min > 0.0 { v.max(d.min) * 2f64.powf(by * 2.4) } else { v + by * 0.35 * (d.max - d.min).min(4.0 * v.abs().max((d.max - d.min) * 0.1)) };
        let step = if d.step > 0.0 { (x / d.step).round() * d.step } else { x };
        step.clamp(d.min, d.max)
    }
}

/// The sound with other numbers: enough to be another one, not enough to lose it.
fn varied(v: &mut VoiceConfig, dice: &mut Dice) {
    if let Some(g) = v.grid.as_mut().filter(|_| v.kind == "grid") {
        for m in &mut g.modules {
            for d in grid::module_params(&m.kind) {
                let now = grid::value(m, d);
                let to = match (m.kind.as_str(), d.key) {
                    ("out" | "gain", _) | ("osc", "octave" | "semi" | "level") => continue,
                    ("osc", "wave") if dice.roll() < 0.35 => dice.of(&[0.0, 1.0, 2.0, 3.0, 8.0, 9.0]),
                    ("osc", "detune") => dice.of(&[0.0, 0.06, -0.08, 0.12]),
                    _ if !d.choices.is_empty() => continue,
                    _ => dice.near(d, now),
                };
                m.params.insert(d.key.into(), to);
            }
        }
        return;
    }
    let mut set = |k: &str, x: f64| v.synth.insert(k.into(), x);
    let waves = [1.0, 2.0, 2.0, 3.0, 4.0, 6.0, 8.0, 9.0];
    set("o1w", dice.of(&waves));
    set("o2w", dice.of(&waves));
    set("b_level", (dice.roll() * 0.7 * 100.0).round() / 100.0);
    set("b_semi", dice.of(&[0.0, 0.07, -0.12, 0.1, 7.0, 12.0, -12.0]));
    set("unison", dice.of(&[1.0, 1.0, 2.0, 3.0, 5.0]));
    let defs = voices::param_defs_for(&v.kind);
    for k in ["uni_detune", "spread", "sub", "pw", "cutoff", "res", "fenv", "fdecay", "fsustain", "attack", "decay", "sustain", "release", "lfo_rate", "lfo_depth", "pan_spread"] {
        if let Some(d) = defs.iter().find(|d| d.key == k) {
            let near = dice.near(d, edit::synth_value(v, d));
            v.synth.insert(k.into(), near);
        }
    }
}

impl Studio {
    pub fn is_maker(&self) -> bool {
        matches!(self.body, Body::SynthMe | Body::WaveMe)
    }

    fn suits(&self, v: &VoiceConfig) -> bool {
        if self.body == Body::WaveMe { v.kind == "grid" } else { is_synth(&v.kind) }
    }

    /// The instrument on the page, when the selection has one for it.
    pub fn made(&self) -> Option<&VoiceConfig> {
        self.voice().filter(|v| self.suits(v))
    }

    pub fn patch(&self) -> Option<&GridPatch> {
        self.voice().filter(|v| v.kind == "grid")?.grid.as_ref()
    }

    fn with_patch(&mut self, f: impl FnOnce(&mut GridPatch)) {
        self.with_voice(|v| f(v.grid.get_or_insert_with(GridPatch::first)));
    }

    /// The page opens on the selected instrument, else on the first one it is for.
    pub fn enter_maker(&mut self, cx: &mut Cx<Self>) {
        self.aim_maker();
        if !self.piano.open && self.h >= if self.on_board { 700.0 } else { 560.0 } {
            self.toggle_piano(cx);
            self.maker.keys = true;
        }
    }

    pub fn aim_maker(&mut self) {
        if self.made().is_some() {
            return;
        }
        if let Some(i) = self.pattern().and_then(|p| p.voices.iter().position(|v| self.suits(v))) {
            self.voice = i;
            return;
        }
        let first = |c: &ArrangementClip| c.pattern.voices.iter().position(|v| self.suits(v)).filter(|_| c.audio.is_none());
        if let Some((c, v)) = self.arr.clips.iter().enumerate().find_map(|(i, c)| Some((i, first(c)?))) {
            self.picks.clips.clear();
            (self.sel, self.voice, self.note) = (Sel::Arr(c), v, None);
        }
    }

    pub fn leave_maker(&mut self, cx: &mut Cx<Self>) {
        self.maker.module = None;
        if std::mem::take(&mut self.maker.keys) && self.piano.open {
            self.toggle_piano(cx);
        }
    }

    /// The instruments of the page: the clip, the voice, the track.
    pub fn makers(&self) -> Vec<(usize, usize, usize)> {
        let mut out: Vec<(usize, usize, usize)> = Vec::new();
        for (t, tr) in self.arr.tracks.iter().enumerate() {
            // The selected clip stands for its track.
            let here = self.arr_clip().filter(|c| c.track == tr.id).and(if let Sel::Arr(i) = self.sel { Some(i) } else { None });
            let Some(c) = here.or(self.arr.clips.iter().position(|c| c.track == tr.id && c.audio.is_none() && !c.pattern.own_sound)) else { continue };
            for (v, x) in self.arr.clips[c].pattern.voices.iter().enumerate() {
                if self.arr.clips[c].audio.is_none() && self.suits(x) {
                    out.push((c, v, t));
                }
            }
        }
        out
    }

    pub fn maker_names(&self) -> Vec<String> {
        let all = self.makers();
        all.iter().map(|(c, v, t)| {
            let name = &self.arr.tracks[*t].name;
            let several = all.iter().filter(|m| m.2 == *t).count() > 1;
            if several { format!("{name} \u{b7} {}", edit::kind_label(&self.arr.clips[*c].pattern.voices[*v].kind)) } else { name.clone() }
        }).chain(std::iter::once(self.new_label())).collect()
    }

    pub fn maker_at(&self) -> Option<usize> {
        let Sel::Arr(i) = self.sel else { return None };
        self.makers().iter().position(|m| m.0 == i && m.1 == self.voice)
    }

    fn new_label(&self) -> String {
        i18n::tf("lite.studio.maker.new", &[("name", if self.body == Body::WaveMe { "WaveMe" } else { "SynthMe" })])
    }

    /// Goes to the `i`-th instrument of the list; the one after the last is a new track.
    pub fn choose_maker(&mut self, cx: &mut Cx<Self>, i: usize) {
        self.release_all();
        match self.makers().get(i).copied() {
            Some((c, v, _)) => {
                self.select_clip(cx, Sel::Arr(c));
                self.voice = v;
            }
            None => self.new_maker(cx),
        }
        self.maker.module = None;
        self.relayout(cx);
    }

    /// A track for a sound made here, with an empty clip.
    pub fn new_maker(&mut self, cx: &mut Cx<Self>) {
        if self.arr.tracks.len() >= lite_studio_core::engine::MAX_TRACKS {
            return;
        }
        let wave = self.body == Body::WaveMe;
        let mut p: TrackConfig = edit::emptied(edit::simple_pattern(if wave { "grid" } else { "synthme" }));
        if wave {
            p.voices[0].grid = Some(GridPatch::first());
        }
        let i = edit::add_track(&mut self.arr, if wave { "WaveMe" } else { "SynthMe" }, p);
        edit::fit_length(&mut self.arr, &self.lens);
        self.picks.clips.clear();
        (self.sel, self.voice, self.note) = (Sel::Arr(i), 0, None);
        self.changed(cx);
    }

    /* ── the sounds ── */

    pub fn sounds(&self) -> Vec<Sound> {
        let star = |kind: &str, name: &str| self.presets.iter().any(|p| p.1 == STAR && p.2 == format!("{kind}/{name}"));
        let mut out = Vec::new();
        let wave = self.body == Body::WaveMe;
        if wave {
            out.extend(grid::ready().into_iter().map(|(name, g)| Sound { name: name.into(), kind: "grid".into(), params: serde_json::json!({ "grid": g }), saved: None, star: star("grid", name) }));
        } else {
            for kind in edit::KINDS.iter().filter(|k| is_synth(k)) {
                for p in self.factory[*kind].as_array().into_iter().flatten() {
                    let name = p["name"].as_str().unwrap_or("").to_string();
                    out.push(Sound { star: star(kind, &name), name, kind: kind.to_string(), params: p["params"].clone(), saved: None });
                }
            }
        }
        for (i, p) in self.presets.iter().enumerate().filter(|(_, p)| if wave { p.1 == "grid" } else { is_synth(&p.1) }) {
            out.push(Sound { name: p.2.clone(), kind: p.1.clone(), params: serde_json::from_str(&p.3).unwrap_or_default(), saved: Some(i), star: star(&p.1, &p.2) });
        }
        // The favourites first, the rest as they are.
        out.sort_by_key(|s| !s.star);
        out
    }

    /// Those the list shows.
    fn shelved(&self) -> Vec<(usize, Sound)> {
        let q = self.search.text().trim().to_lowercase();
        let kinds = SHELVES[self.maker.shelf as usize % SHELVES.len()].1;
        let mine = self.maker.shelf as usize == SHELVES.len() - 1;
        let on = |s: &Sound| (kinds.is_empty() || kinds.contains(&s.kind.as_str())) && (!mine || s.saved.is_some()) && (q.is_empty() || s.name.to_lowercase().contains(&q) || s.kind.contains(&q));
        self.sounds().into_iter().enumerate().filter(|(_, s)| on(s)).collect()
    }

    fn maker_key(&self) -> String {
        let track = self.arr_clip().map(|c| c.track.clone());
        format!("{:?} {:?} {} {:?}", self.body, track, self.voice, matches!(self.sel, Sel::Lch(..)).then_some(self.sel))
    }

    /// What is remembered is of one instrument.
    fn know_maker(&mut self) {
        let of = self.maker_key();
        if self.maker.of != of {
            (self.maker.of, self.maker.taken, self.maker.kept, self.maker.second) = (of, None, [None, None], false);
        }
    }

    fn wear(v: &mut VoiceConfig, s: &Sound) {
        v.kind = s.kind.clone();
        v.synth.clear();
        v.fx.clear();
        edit::apply_preset(v, &s.params);
    }

    pub fn take_maker_sound(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(s) = self.sounds().into_iter().nth(i) else { return };
        if self.made().is_none() {
            self.new_maker(cx);
        }
        self.know_maker();
        self.with_voice(|v| Studio::wear(v, &s));
        self.maker.module = None;
        if let Some(v) = self.voice().map(share::sound_of) {
            self.maker.taken = Some((self.maker.of.clone(), s, v));
        }
        self.changed(cx);
        if !self.is_sounding() {
            self.hear(None, self.pad);
        }
    }

    /// Heard, not taken.
    pub fn try_maker_sound(&mut self, i: usize) {
        let Some(s) = self.sounds().into_iter().nth(i) else { return };
        let empty = edit::simple_pattern(&s.kind);
        let p = self.pattern().unwrap_or(&empty);
        let mut v = self.made().cloned().unwrap_or_else(|| empty.voices[0].clone());
        Studio::wear(&mut v, &s);
        let one = edit::audition(p, &v, v.degree, v.octave, 0);
        self.player.preview(1, &one, false);
    }

    /// The name of the sound, and whether it is no longer the one that was taken.
    pub fn maker_name(&self) -> (String, bool) {
        let Some(v) = self.made() else { return (String::new(), false) };
        match self.maker.taken.as_ref().filter(|x| x.0 == self.maker_key()) {
            Some((_, s, was)) => (s.name.clone(), share::sound_of(v) != *was),
            None => (edit::kind_label(&v.kind).to_string(), false),
        }
    }

    /// The next sound of the list, or the one before.
    pub fn step_sound(&mut self, cx: &mut Cx<Self>, by: i32) {
        let all = self.sounds();
        if all.is_empty() {
            return;
        }
        let at = self.maker.taken.as_ref().filter(|x| x.0 == self.maker_key()).and_then(|x| all.iter().position(|s| (&s.name, &s.kind) == (&x.1.name, &x.1.kind)));
        let n = all.len() as i32;
        let to = at.map_or(if by > 0 { 0 } else { n - 1 }, |i| (i as i32 + by).rem_euclid(n));
        self.take_maker_sound(cx, to as usize);
    }

    pub fn star_sound(&mut self, cx: &mut Cx<Self>, i: usize) {
        let Some(s) = self.sounds().into_iter().nth(i) else { return };
        let name = format!("{}/{}", s.kind, s.name);
        let did = match self.presets.iter().find(|p| p.1 == STAR && p.2 == name) {
            Some(p) => store::delete_preset(&self.db, &p.0, crate::USER).map(|_| ()),
            None => store::insert_preset(&self.db, &store::new_id(), crate::USER, STAR, &name, "{}"),
        };
        if let Err(e) = did {
            self.say(cx, e.to_string(), true);
        }
        self.read_lists();
        self.relayout(cx);
    }

    /// Saved under a name of the user's.
    pub fn save_maker(&mut self, cx: &mut Cx<Self>, name: &str) {
        let Some(v) = self.made().cloned() else { return };
        if name.trim().is_empty() {
            return self.relayout(cx);
        }
        let params = edit::preset_params(&v);
        match store::insert_preset(&self.db, &store::new_id(), crate::USER, &v.kind, name.trim(), &params.to_string()) {
            Ok(()) => {
                self.read_lists();
                self.know_maker();
                let s = Sound { name: name.trim().into(), kind: v.kind.clone(), params, saved: None, star: false };
                self.maker.taken = Some((self.maker.of.clone(), s, share::sound_of(&v)));
                self.say(cx, i18n::tf("plugin.studio.toast.presetSaved", &[("name", name.trim())]), false);
            }
            Err(e) => self.say(cx, e.to_string(), true),
        }
        self.relayout(cx);
    }

    /// The other of the two versions; the first time it is the same one, to change.
    pub fn compare(&mut self, cx: &mut Cx<Self>, second: bool) {
        self.know_maker();
        if self.maker.second == second {
            return;
        }
        let Some(now) = self.made().map(share::sound_of) else { return };
        self.maker.kept[!second as usize] = Some(now);
        self.maker.second = second;
        self.maker.module = None;
        if let Some(v) = self.maker.kept[second as usize].clone() {
            self.with_voice(|to| share::give(&v, to));
        }
        self.changed(cx);
    }

    pub fn vary(&mut self, cx: &mut Cx<Self>) {
        self.know_maker();
        self.with_voice(|v| varied(v, &mut Dice::new()));
        self.changed(cx);
        if !self.is_sounding() {
            self.hear(None, self.pad);
        }
    }

    /// Switches an oscillator of SynthMe off, or on at the level it had.
    pub fn osc_power(&mut self, cx: &mut Cx<Self>, i: usize) {
        let k = ["a_level", "b_level"][i % 2];
        let now = self.value(P::Synth(k));
        if now > 0.0 {
            self.maker.was[i % 2] = now;
        }
        self.set_value(P::Synth(k), if now > 0.0 { 0.0 } else { self.maker.was[i % 2] });
        self.changed(cx);
    }

    /* ── what moves what ── */

    pub fn goal(g: Goal) -> String {
        match g {
            Goal::Pitch => t("lite.studio.maker.pitch"),
            Goal::Cutoff => t("plugin.studio.param.cutoff"),
            Goal::Volume => t("plugin.studio.param.level"),
            Goal::Pan => t("plugin.studio.param.pan"),
        }
        .to_string()
    }

    pub fn source(s: Source) -> (String, u32) {
        match s {
            Source::Lfo => ("LFO 1".into(), device("LFO")),
            Source::Envelope => (format!("{} \u{b7} {}", t("plugin.studio.synthme.envelope"), t("plugin.studio.grid.module.filter")), device("Envelope")),
            Source::Velocity => (t("lite.studio.maker.velocity").to_string(), device("")),
        }
    }

    /// The ways still free: the first ones of the instrument, by their place in [`ROUTES`].
    pub fn free_routes(&self) -> Vec<usize> {
        (0..ROUTES.len()).filter(|i| self.value(P::Synth(ROUTES[*i].1)) == 0.0).collect()
    }

    /// The track the instrument plays on, when it is one of the arranger's.
    pub fn maker_track(&self) -> Option<usize> {
        self.arr_clip().and_then(|c| edit::track_of(&self.arr, c))
    }

    /// The LFOs of the track.
    fn track_lfos(&self) -> Vec<u8> {
        let mods = self.maker_track().map_or(&[][..], |t| &self.arr.tracks[t].mods);
        mods.iter().enumerate().filter(|(_, m)| m.kind == "lfo").map(|(i, _)| i as u8).collect()
    }

    pub fn add_lfo(&mut self, cx: &mut Cx<Self>) {
        let Some(t) = self.maker_track().filter(|t| self.arr.tracks[*t].mods.len() < mods::MAX_MODS) else { return };
        self.arr.tracks[t].mods.push(mods::new("lfo"));
        self.maker.lfo = self.track_lfos().len() as u8;
        self.changed(cx);
    }

    /// A source let go on a knob: it moves it. By the instrument's own way when it has one,
    /// else by a modulator of the track.
    pub fn route(&mut self, cx: &mut Cx<Self>, from: Source, p: P) {
        let goal = match p {
            P::Synth("cutoff") => Some(Goal::Cutoff),
            P::VLevel => Some(Goal::Volume),
            P::VPan => Some(Goal::Pan),
            _ => None,
        };
        let turning = from == Source::Lfo && self.maker.lfo > 0;
        if let Some(r) = ROUTES.iter().find(|r| r.0 == from && Some(r.2) == goal).filter(|_| !turning) {
            if self.value(P::Synth(r.1)) == 0.0 {
                self.start_route(r.1);
            }
            return self.changed(cx);
        }
        let not = |s: &mut Self, cx: &mut Cx<Self>| s.say(cx, t("lite.studio.mod.not"), true);
        let (Some((track, path)), true) = (self.lane_path(p), from != Source::Velocity) else { return not(self, cx) };
        let kind = if from == Source::Lfo { "lfo" } else { "envelope" };
        let lfos = self.track_lfos();
        let there = &self.arr.tracks[track].mods;
        let at = match from {
            Source::Lfo => (self.maker.lfo as usize).checked_sub(1).and_then(|i| lfos.get(i)).or(lfos.first()).map(|i| *i as usize),
            _ => there.iter().position(|m| m.kind == kind),
        };
        let full = there.len() >= mods::MAX_MODS;
        let i = match at.filter(|i| there[*i].to.len() < mods::MAX_TO || there[*i].to.iter().any(|x| x.param == path)) {
            Some(i) => i,
            None if full => return not(self, cx),
            None => {
                self.arr.tracks[track].mods.push(mods::new(kind));
                self.arr.tracks[track].mods.len() - 1
            }
        };
        let m = &mut self.arr.tracks[track].mods[i];
        if !m.may(&path) || !edit::automatable(&self.arr, track).iter().any(|a| a.path == path) {
            return not(self, cx);
        }
        let m = &mut self.arr.tracks[track].mods[i];
        if !m.to.iter().any(|x| x.param == path) {
            m.to.push(mods::ModTo { param: path, amount: 0.2 });
        }
        self.changed(cx);
    }

    /// A way of the instrument opens with an amount that is heard.
    pub fn start_route(&mut self, key: Key) {
        let v = match key {
            "lfo_pitch" => 0.2,
            "lfo_depth" => 1.0,
            "fenv" => 2.0,
            _ => 0.5,
        };
        self.set_value(P::Synth(key), v);
    }

    /// The colors of what moves a knob, and how far of its travel each does.
    pub fn movers(&self, p: P) -> Vec<(u32, f32)> {
        let mut out = Vec::new();
        if !self.is_maker() {
            return out;
        }
        if let P::Patch(m, k) = p {
            let Some(g) = self.patch() else { return out };
            let Some(to) = g.modules.get(m as usize).filter(|x| moved(&x.kind) == Some(k)) else { return out };
            for c in g.cables.iter().filter(|c| c.to.0 == to.id && c.to.1 == "mod") {
                if let Some(from) = g.module(&c.from.0) {
                    let depth = def(from, "depth").map_or(0.5, |d| grid::value(from, d)) as f32;
                    out.push((module_color(&from.kind), (depth * 0.2).clamp(0.05, 0.5)));
                }
            }
            return out;
        }
        let goal = match p {
            P::Synth("cutoff") => Goal::Cutoff,
            P::VLevel => Goal::Volume,
            P::VPan => Goal::Pan,
            _ => Goal::Pitch,
        };
        if goal != Goal::Pitch {
            for r in ROUTES.iter().filter(|r| r.2 == goal) {
                let (v, spec) = (self.value(P::Synth(r.1)), self.spec(P::Synth(r.1)));
                if v != 0.0 {
                    out.push((Studio::source(r.0).1, (v / spec.max) as f32 * 0.5));
                }
            }
        }
        if let Some((t, path)) = self.lane_path(p) {
            for m in self.arr.tracks[t].mods.iter().filter(|m| !m.bypass) {
                out.extend(m.to.iter().filter(|x| x.param == path).map(|x| (device(if m.kind == "envelope" { "Envelope" } else { "LFO" }), x.amount as f32)));
            }
        }
        out
    }

    /// What a knob is called on a page where the card around it says the rest.
    pub fn short_label(&self, p: P) -> Option<String> {
        if self.body != Body::SynthMe {
            return None;
        }
        let P::Synth(k) = p else { return None };
        Some(match k {
            "a_level" | "b_level" => t("plugin.studio.param.level").into(),
            "b_octave" => t("plugin.studio.param.octave").into(),
            "b_semi" => t("plugin.studio.param.semi").into(),
            "pw" => t("plugin.studio.param.width").into(),
            "uni_detune" => t("plugin.studio.param.detune").into(),
            "res" => t("plugin.studio.param.res").into(),
            "fattack" => t("plugin.studio.param.attack").into(),
            "fdecay" => t("plugin.studio.param.decay").into(),
            "fsustain" => t("plugin.studio.param.sustain").into(),
            "frelease" => t("plugin.studio.param.release").into(),
            "fenv" => t("plugin.studio.synthme.envelope").into(),
            "vel_amp" | "vel_filter" => t("lite.studio.maker.velocity").into(),
            "keytrack" => t("lite.studio.maker.keys").into(),
            "pan_spread" => t("plugin.studio.param.spread").into(),
            "lfo_rate" => t("plugin.studio.param.rate").into(),
            "analog" => "Drift".into(),
            "ring" => "Ring".into(),
            "fm_index" => "FM".into(),
            "poly" => "Poly".into(),
            _ => return None,
        })
    }

    /// The knobs a curve is drawn from.
    pub fn shape(&self, g: G) -> Option<Shape> {
        let s = P::Synth;
        Some(match g {
            G::Wave(i) => Shape::Wave { wave: s(if i == 0 { "o1w" } else { "o2w" }), width: Some(s("pw")), turns: 3.0 },
            G::Filter => Shape::Filter { kind: s("ftype"), cutoff: s("cutoff"), res: s("res"), poles: s("poles"), sweep: Some(s("fenv")) },
            G::Env(false) => Shape::Env { attack: s("attack"), decay: s("decay"), sustain: s("sustain"), release: s("release"), bend: Some(s("env_shape")) },
            G::Env(true) => Shape::Env { attack: s("fattack"), decay: s("fdecay"), sustain: s("fsustain"), release: s("frelease"), bend: None },
            G::Lfo => Shape::Wave { wave: s("lfo_wave"), width: None, turns: 2.0 },
            G::Turn(t, m) => Shape::Wave { wave: P::Mod(t, m, "wave"), width: None, turns: 2.0 },
            G::Module(i) => {
                let p = |k| P::Patch(i, k);
                match self.patch()?.modules.get(i as usize)?.kind.as_str() {
                    "osc" => Shape::Wave { wave: p("wave"), width: Some(p("pw")), turns: 3.0 },
                    "lfo" => Shape::Wave { wave: p("wave"), width: None, turns: 2.0 },
                    "filter" => Shape::Filter { kind: p("type"), cutoff: p("cutoff"), res: p("res"), poles: p("poles"), sweep: None },
                    "env" => Shape::Env { attack: p("attack"), decay: p("decay"), sustain: p("sustain"), release: p("release"), bend: None },
                    _ => return None,
                }
            }
        })
    }

    /// The curve's dot nearest to a place, turned by a drag to (`x`, `y`) of `at`.
    pub fn drag_curve(&mut self, cx: &mut Cx<Self>, g: G, dot: u8, at: R, x: f32, y: f32) {
        let Some(shape) = self.shape(g) else { return };
        let (fx, fy) = (((x - at.0) / at.2).clamp(0.0, 1.0), (1.0 - (y - at.1) / at.3).clamp(0.0, 1.0));
        match shape {
            Shape::Filter { cutoff, res, .. } => {
                self.turned(cx, cutoff, lite_studio_core::scope::hz_at(fx as f64).clamp(20.0, 20_000.0).round());
                // From the middle up: the peak stands where the pointer is.
                let q = 10f64.powf(((fy as f64 - 0.5) * 48.0) / 20.0);
                self.turned(cx, res, (q * 10.0).round() / 10.0);
            }
            Shape::Env { attack, decay, sustain, release, .. } => {
                let part = at.2 * crate::curves::PART;
                let dots = self.env_dots(g, at);
                match dot {
                    0 => self.turned(cx, attack, crate::curves::seconds((x - at.0 - 6.0) / part)),
                    1 => {
                        self.turned(cx, decay, crate::curves::seconds((x - dots[0].0) / part));
                        self.turned(cx, sustain, (((at.1 + at.3 - 6.0 - y) / (at.3 - 14.0)).clamp(0.0, 1.0) as f64 * 100.0).round() / 100.0);
                    }
                    _ => self.turned(cx, release, crate::curves::seconds((x - dots[2].0) / part)),
                }
            }
            Shape::Wave { .. } => {}
        }
        self.mark_hit(cx, Hit::Graph(g));
    }

    /// The knob a drag of a curve ended on.
    pub fn curve_knob(&self, g: G, dot: u8) -> Option<P> {
        Some(match self.shape(g)? {
            Shape::Filter { cutoff, .. } => cutoff,
            Shape::Env { attack, decay, release, .. } => [attack, decay, release][dot.min(2) as usize],
            Shape::Wave { wave, .. } => wave,
        })
    }

    /* ── the pages ── */

    pub fn build_maker(&mut self, area: R) {
        let narrow = area.2 < COLUMNS;
        let head = if narrow { HEAD_NARROW } else { HEAD };
        self.know_maker();
        self.build_maker_head((area.0, area.1, area.2, head), narrow);
        let page = (area.0, area.1 + head, area.2, (area.3 - head).max(0.0));
        if self.body == Body::WaveMe {
            return self.build_wave(page);
        }
        let list = if area.2 >= 1000.0 { LIST_W + 2.0 * GAP } else { 0.0 };
        if list > 0.0 {
            self.build_sounds((page.0, page.1, list, page.3));
        }
        self.build_synth((page.0 + list, page.1, page.2 - list, page.3), narrow, list > 0.0);
    }

    fn build_maker_head(&mut self, area: R, narrow: bool) {
        let mut b = Build::default();
        let (top, h) = (8.0, 34.0);
        let made = self.made().is_some();
        let names = self.maker_names();
        let label = self.maker_at().and_then(|i| names.get(i).cloned()).or_else(|| made.then(|| self.pattern().map(|p| p.title.clone())).flatten()).filter(|s| !s.is_empty()).unwrap_or_else(|| "\u{2014}".into());
        let mut x = 8.0;
        let w = if narrow { area.2 - 16.0 } else { (area.2 * 0.16).clamp(130.0, 212.0) };
        b.select((x, top, w, h), S::Maker, label);
        let y = if narrow { top + h + 6.0 } else { top };
        x = if narrow { 8.0 } else { x + w + GAP };
        if !made {
            self.views[V::Head as usize].set(area, (0.0, 0.0), (area.2, area.3), b.items);
            return;
        }
        // The sound: its name, the ones beside it, whether it was changed.
        let w = if narrow { (area.2 - 16.0 - 150.0).max(120.0) } else { (area.2 * 0.24).clamp(170.0, 300.0) };
        b.add((x, y, w, h), None, Kind::Card { dot: None, faded: false });
        b.icon((x + 3.0, y + 3.0, 28.0, 28.0), Hit::StepSound(false), "ui/chevron-left", false);
        b.icon((x + w - 31.0, y + 3.0, 28.0, 28.0), Hit::StepSound(true), "ui/chevron-right", false);
        let (name, edited) = self.maker_name();
        let said = t("lite.studio.maker.edited");
        let e = if edited { self.text.borrow().width(said, 11.5, Weight::Regular) + 8.0 } else { 0.0 };
        b.add((x + 34.0, y + 3.0, w - 68.0 - e, 28.0), Some(Hit::MakerSounds), Kind::Line);
        b.text((x + 36.0, y, w - 72.0 - e, h), name, 13.0, Tone::Fg, At::Left);
        if edited {
            b.text((x + w - 34.0 - e, y, e, h), said, 11.5, Tone::Muted, At::Right);
        }
        x += w + GAP;
        for (second, l) in [(false, "A"), (true, "B")] {
            b.add((x, y + 4.0, 28.0, 26.0), Some(Hit::Compare(second)), Kind::Chip { label: l.into(), on: self.maker.second == second, dot: None });
            x += 30.0;
        }
        x += 4.0;
        for (hit, icon) in [(Hit::SaveSound, "ui/save"), (Hit::Vary, "ui/shuffle")] {
            b.icon((x, y + 2.0, 30.0, 30.0), hit, icon, false);
            x += 32.0;
        }
        let right = area.2 - 8.0;
        if !narrow && right - x > 150.0 {
            x += GAP - 2.0;
            let m = self.maker_track().map(|t| M::Track(t as u8));
            b.add((x, y, right - x - 22.0, h), None, Kind::Scope);
            if let Some(m) = m {
                b.add((right - 14.0, y + 2.0, 12.0, h - 4.0), None, Kind::Meter(m));
            }
        }
        self.views[V::Head as usize].set(area, (0.0, 0.0), (area.2, area.3), b.items);
    }

    fn build_sounds(&mut self, area: R) {
        let mut b = Build::default();
        let w = area.2 - 2.0 * GAP;
        b.zone(Zone::Top).add((GAP, 0.0, w, 30.0), None, Kind::Card { dot: None, faded: false });
        b.field((GAP, 0.0, w, 30.0), F::Search, self.search.text(), t("plugin.studio.browser.search"), 13.0);
        let (mut x, mut y) = (GAP, 38.0);
        for (i, (key, _)) in SHELVES.iter().enumerate() {
            let label = if key.contains('.') { t(key) } else { key };
            let cw = self.text.borrow().width(label, 12.5, Weight::Medium) + 20.0;
            if x > GAP && x + cw > GAP + w {
                (x, y) = (GAP, y + 28.0);
            }
            b.add((x, y, cw, 24.0), Some(Hit::Shelf(i as u8)), Kind::Chip { label: label.into(), on: self.maker.shelf as usize == i, dot: None });
            x += cw + 4.0;
        }
        let head = y + 32.0;
        b.zone(Zone::Main);
        let taken = self.maker.taken.as_ref().filter(|x| x.0 == self.maker_key()).map(|x| (x.1.name.clone(), x.1.kind.clone()));
        let mut y = 0.0;
        for (i, s) in self.shelved() {
            let n = i as u16;
            let on = taken.as_ref().is_some_and(|t| *t == (s.name.clone(), s.kind.clone()));
            b.add((GAP, y, w, 38.0), Some(Hit::Sounds(n, 0)), Kind::Row { label: s.name.clone(), sub: edit::kind_label(&s.kind).into(), icon: None, dot: None, on });
            b.icon((GAP + 4.0, y + 6.0, 26.0, 26.0), Hit::Sounds(n, 1), "ui/play", false);
            b.icon((GAP + w - 30.0, y + 6.0, 26.0, 26.0), Hit::Sounds(n, 2), "ui/star", s.star);
            if s.saved.is_some() {
                b.icon((GAP + w - 56.0, y + 6.0, 26.0, 26.0), Hit::Sounds(n, 3), "ui/trash", false);
            }
            y += 40.0;
        }
        if y == 0.0 {
            b.add((GAP + 6.0, 6.0, w - 12.0, 60.0), None, Kind::Note { s: t("plugin.studio.browser.noResults").into(), tone: Tone::Muted });
        }
        self.views[V::Sounds as usize].set(area, (0.0, head), (area.2, y), b.items);
    }

    /// Nothing for the page in the song yet.
    fn nobody(&mut self, area: R) {
        let mut b = Build::default();
        let label = self.new_label();
        let w = self.text.borrow().width(&label, 13.0, Weight::Medium) + 52.0;
        let y = (area.3 / 2.0 - 40.0).max(12.0);
        b.text((16.0, y - 30.0, area.2 - 32.0, 40.0), i18n::tf("lite.studio.maker.none", &[("name", if self.body == Body::WaveMe { "WaveMe" } else { "SynthMe" })]), 13.5, Tone::Muted, At::Center);
        b.button(((area.2 - w) / 2.0, y + 22.0, w, 34.0), Hit::NewMaker, label, Some("ui/plus"), ButtonKind::Secondary);
        self.views[V::Build as usize].set(area, (0.0, 0.0), (area.2, area.3), b.items);
    }

    fn build_synth(&mut self, area: R, narrow: bool, listed: bool) {
        if self.made().is_none() {
            return self.nobody(area);
        }
        let mut b = Build::default();
        let x0 = if listed { 0.0 } else { GAP };
        let w = area.2 - x0 - GAP;
        if narrow {
            let mut y = 0.0;
            let mut next = |h: f32| {
                let r = (x0, y, w, h);
                y += h + GAP;
                r
            };
            let cards = [next(ROWS[0]), next(ROWS[0]), next(ROWS[1]), next(ROWS[1]), next(ROWS[0]), next(ROWS[2]), next(ROWS[2]), next(ROWS[2])];
            self.card_osc(&mut b, cards[0], 0);
            self.card_osc(&mut b, cards[1], 1);
            self.card_filter(&mut b, cards[2]);
            self.card_env(&mut b, cards[3]);
            self.card_mix(&mut b, cards[4]);
            self.card_lfo(&mut b, cards[5]);
            self.card_ways(&mut b, cards[6]);
            self.card_effects(&mut b, cards[7]);
            self.views[V::Build as usize].set(area, (0.0, 0.0), (area.2, y), b.items);
            return;
        }
        let spare = (area.3 - ROWS.iter().sum::<f32>() - 3.0 * GAP).max(0.0);
        let hs = [ROWS[0] + (spare * 0.3).floor(), ROWS[1] + (spare * 0.4).floor(), ROWS[2] + (spare * 0.3).floor()];
        let mut y = 0.0;
        for (n, h) in hs.into_iter().enumerate() {
            let parts: &[f32] = [&[0.285, 0.285, 0.43][..], &[0.47, 0.53], &[0.28, 0.35, 0.37]][n];
            let free = w - GAP * (parts.len() - 1) as f32;
            let mut x = x0;
            for (i, part) in parts.iter().enumerate() {
                let cw = if i + 1 == parts.len() { x0 + w - x } else { (free * part).round() };
                let r = (x, y, cw, h);
                match (n, i) {
                    (0, 2) => self.card_mix(&mut b, r),
                    (0, i) => self.card_osc(&mut b, r, i),
                    (1, 0) => self.card_filter(&mut b, r),
                    (1, _) => self.card_env(&mut b, r),
                    (_, 0) => self.card_lfo(&mut b, r),
                    (_, 1) => self.card_ways(&mut b, r),
                    _ => self.card_effects(&mut b, r),
                }
                x += cw + GAP;
            }
            y += h + GAP;
        }
        self.views[V::Build as usize].set(area, (0.0, 0.0), (area.2, y), b.items);
    }

    /// A card with its name; how wide the name is.
    fn plate(&self, b: &mut Build, r: R, title: &str, dot: u32) -> f32 {
        b.add(r, None, Kind::Card { dot: Some(dot), faded: false });
        let w = self.text.borrow().width(title, 12.5, Weight::Medium).min(r.2 - 30.0);
        b.text((r.0 + 22.0, r.1 + 3.0, w + 4.0, 22.0), title, 12.5, Tone::Fg, At::Left);
        w + 26.0
    }

    /// Small knobs across a width.
    fn knob_row(b: &mut Build, r: R, knobs: &[P]) {
        let step = r.2 / knobs.len() as f32;
        for (i, p) in knobs.iter().enumerate() {
            b.knob((r.0 + i as f32 * step + (step - SMALL_W) / 2.0).round(), r.1, *p, true);
        }
    }

    fn card_osc(&self, b: &mut Build, r: R, i: usize) {
        let color = if i == 0 { device("Oscillator") } else { device("bitcrush") };
        self.plate(b, r, &format!("{} {}", module_label("osc"), i + 1), color);
        let (wave, level) = [("o1w", "a_level"), ("o2w", "b_level")][i];
        b.icon((r.0 + r.2 - 28.0, r.1 + 3.0, 22.0, 22.0), Hit::OscPower(i as u8), "ui/power", self.value(P::Synth(level)) > 0.0);
        let s = S::Named(P::Synth(wave));
        b.select((r.0 + r.2 - 30.0 - 100.0, r.1 + 3.0, 98.0, 23.0), s, self.select_label(s));
        let h = r.3 - 30.0 - SMALL_H - 12.0;
        let g = (r.0 + 8.0, r.1 + 30.0, r.2 - 16.0, h);
        b.add(g, Some(Hit::Graph(G::Wave(i as u8))), Kind::Graph(G::Wave(i as u8)));
        for (up, icon, x) in [(false, "ui/chevron-left", g.0 + 2.0), (true, "ui/chevron-right", g.0 + g.2 - 24.0)] {
            b.icon((x, g.1 + h / 2.0 - 11.0, 22.0, 22.0), Hit::Turn(P::Synth(wave), up), icon, false);
        }
        let knobs: &[Key] = if i == 0 { &["a_level", "unison", "uni_detune", "spread", "fm_index", "fm_ratio"] } else { &["b_level", "b_octave", "b_semi", "pw", "ring"] };
        Studio::knob_row(b, (r.0 + 4.0, r.1 + r.3 - SMALL_H - 6.0, r.2 - 8.0, SMALL_H), &knobs.iter().map(|k| P::Synth(k)).collect::<Vec<_>>());
    }

    fn card_mix(&self, b: &mut Build, r: R) {
        self.plate(b, r, t("plugin.studio.param.mix"), device("compressor"));
        let knobs = [[P::Synth("analog"), P::Synth("glide"), P::Synth("poly")], [P::Synth("pan_spread"), P::VPan, P::VLevel]];
        let kw = (r.2 * 0.45).clamp(3.0 * SMALL_W, 190.0);
        let (x, w) = (r.0 + 8.0, r.2 - 16.0 - kw);
        let step = w / 4.0;
        let names = [format!("{} 1", "Osc"), format!("{} 2", "Osc"), "Sub".to_string(), t("plugin.studio.param.noise").to_string()];
        for (i, (k, name)) in ["a_level", "b_level", "sub", "noise"].into_iter().zip(names).enumerate() {
            let x = x + i as f32 * step;
            b.add((x + step / 2.0 - 13.0, r.1 + 30.0, 26.0, r.3 - 56.0), Some(Hit::Slide(P::Synth(k))), Kind::Slide { p: P::Synth(k), up: true });
            b.text((x, r.1 + r.3 - 24.0, step, 18.0), name, 10.5, Tone::Muted, At::Center);
        }
        let gap = ((r.3 - 30.0 - 2.0 * SMALL_H) / 3.0).max(2.0);
        for (n, row) in knobs.iter().enumerate() {
            Studio::knob_row(b, (r.0 + r.2 - kw - 4.0, r.1 + 28.0 + gap + n as f32 * (SMALL_H + gap), kw, SMALL_H), row);
        }
    }

    /// A curve at the left, two rows of three knobs at the right.
    fn curve_card(&self, b: &mut Build, r: R, g: G, knobs: [Key; 6]) {
        let kw = 3.0 * SMALL_W + 10.0;
        b.add((r.0 + 8.0, r.1 + 32.0, r.2 - 20.0 - kw, r.3 - 40.0), Some(Hit::Graph(g)), Kind::Graph(g));
        let gap = ((r.3 - 30.0 - 2.0 * SMALL_H) / 3.0).max(2.0);
        for (n, row) in knobs.chunks(3).enumerate() {
            Studio::knob_row(b, (r.0 + r.2 - kw - 4.0, r.1 + 28.0 + gap + n as f32 * (SMALL_H + gap), kw, SMALL_H), &row.iter().map(|k| P::Synth(k)).collect::<Vec<_>>());
        }
    }

    fn card_filter(&self, b: &mut Build, r: R) {
        let x = self.plate(b, r, &module_label("filter"), device("filter")) + r.0 + 8.0;
        let p = P::Synth("ftype");
        let (names, on) = (self.spec(p).choices, self.value(p).round() as usize);
        let widths: Vec<f32> = names.iter().map(|n| self.text.borrow().width(n, 12.5, Weight::Medium) + 18.0).collect();
        if x + widths.iter().map(|w| w + 2.0).sum::<f32>() < r.0 + r.2 - 6.0 {
            let mut x = x;
            for (i, (n, w)) in names.iter().zip(&widths).enumerate() {
                b.add((x, r.1 + 3.0, *w, 23.0), Some(Hit::Pick(p, i as u8)), Kind::Chip { label: n.to_string(), on: i == on, dot: None });
                x += w + 2.0;
            }
        } else {
            b.select((r.0 + r.2 - 106.0, r.1 + 3.0, 98.0, 23.0), S::Named(p), self.select_label(S::Named(p)));
        }
        self.curve_card(b, r, G::Filter, ["cutoff", "res", "drive", "fenv", "keytrack", "poles"]);
    }

    fn card_env(&self, b: &mut Build, r: R) {
        let mut x = self.plate(b, r, t("plugin.studio.synthme.envelope"), device("Envelope")) + r.0 + 8.0;
        let of = self.maker.of_filter;
        for (filter, label) in [(false, t("plugin.studio.param.level").to_string()), (true, module_label("filter"))] {
            let w = self.text.borrow().width(&label, 12.5, Weight::Medium) + 20.0;
            b.add((x, r.1 + 3.0, w, 23.0), Some(Hit::EnvOf(filter)), Kind::Chip { label, on: of == filter, dot: None });
            x += w + 4.0;
        }
        self.handle(b, r, Source::Envelope);
        let knobs = if of { ["fattack", "fdecay", "fsustain", "frelease", "fenv", "vel_filter"] } else { ["attack", "decay", "sustain", "release", "env_shape", "vel_amp"] };
        self.curve_card(b, r, G::Env(of), knobs);
    }

    /// What is dragged onto a knob to move it.
    fn handle(&self, b: &mut Build, r: R, s: Source) {
        b.icon((r.0 + r.2 - 30.0, r.1 + 3.0, 23.0, 23.0), Hit::Source(s), "ui/grip", matches!(self.drag, Some(Drag::Source(x, _)) if x == s));
    }

    fn card_lfo(&self, b: &mut Build, r: R) {
        let mut x = self.plate(b, r, "LFO", device("LFO")) + r.0 + 6.0;
        let lfos = self.track_lfos();
        let on = (self.maker.lfo as usize).min(lfos.len());
        for i in 0..=lfos.len() {
            if x + 26.0 > r.0 + r.2 - 60.0 {
                break;
            }
            b.add((x, r.1 + 3.0, 24.0, 23.0), Some(Hit::LfoOf(i as u8)), Kind::Chip { label: (i + 1).to_string(), on: on == i, dot: None });
            x += 26.0;
        }
        if self.maker_track().is_some_and(|t| self.arr.tracks[t].mods.len() < mods::MAX_MODS) && x + 24.0 < r.0 + r.2 - 34.0 {
            b.icon((x, r.1 + 3.0, 23.0, 23.0), Hit::AddLfo, "ui/plus", false);
        }
        self.handle(b, r, Source::Lfo);
        let kw = 104.0;
        let g = (r.0 + 8.0, r.1 + 32.0, r.2 - 22.0 - kw, r.3 - 40.0);
        let (x, y) = (r.0 + r.2 - kw - 6.0, r.1 + 34.0);
        let (curve, wave, knobs): (G, P, Vec<P>) = match on.checked_sub(1).map(|i| lfos[i]) {
            None => (G::Lfo, P::Synth("lfo_wave"), vec![P::Synth("lfo_rate")]),
            Some(m) => {
                let t = self.maker_track().unwrap_or(0) as u8;
                let s = S::Named(P::Mod(t, m, "length"));
                b.select((x, y + 28.0, kw - 2.0, 24.0), s, self.select_label(s));
                (G::Turn(t, m), P::Mod(t, m, "wave"), vec![P::Mod(t, m, "phase")])
            }
        };
        b.add(g, Some(Hit::Graph(curve)), Kind::Graph(curve));
        b.select((x, y, kw - 2.0, 24.0), S::Named(wave), self.select_label(S::Named(wave)));
        Studio::knob_row(b, (x, r.1 + r.3 - SMALL_H - 8.0, kw - 2.0, SMALL_H), &knobs);
    }

    fn card_ways(&self, b: &mut Build, r: R) {
        self.plate(b, r, t("lite.studio.maker.moves"), device("phaser"));
        if !self.free_routes().is_empty() {
            b.icon((r.0 + r.2 - 30.0, r.1 + 3.0, 23.0, 23.0), Hit::Select(S::AddRoute), "ui/plus", false);
        }
        // From, to, how much, and what takes it away.
        let mut rows: Vec<(u32, String, String, P, Hit)> = ROUTES.iter().filter(|x| self.value(P::Synth(x.1)) != 0.0).map(|x| {
            let (from, color) = Studio::source(x.0);
            (color, from, Studio::goal(x.2), P::Synth(x.1), Hit::RouteOff(x.1))
        }).collect();
        if let Some(t) = self.maker_track() {
            let all = edit::automatable(&self.arr, t);
            let lfos = self.track_lfos();
            for (m, md) in self.arr.tracks[t].mods.iter().enumerate() {
                let from = match lfos.iter().position(|i| *i as usize == m) {
                    Some(n) => format!("LFO {}", n + 2),
                    None => crate::params::mod_label(&md.kind),
                };
                for (k, to) in md.to.iter().enumerate() {
                    let name = all.iter().find(|a| a.path == to.param).map_or(String::new(), |a| crate::params::short_name(&a.target));
                    let color = device(if md.kind == "envelope" { "Envelope" } else { "LFO" });
                    rows.push((color, from.clone(), name, P::ModTo(t as u8, m as u8, k as u8), Hit::ModOff(t as u8, m as u8, k as u8)));
                }
            }
        }
        let (h, y0) = (27.0, r.1 + 32.0);
        let fit = ((r.3 - 36.0) / h).floor().max(1.0) as usize;
        let cut = rows.len() > fit;
        for (i, (color, from, to, p, off)) in rows.iter().take(if cut { fit - 1 } else { fit }).enumerate() {
            let y = y0 + i as f32 * h;
            let (x, w) = (r.0 + 8.0, r.2 - 16.0);
            b.add((x, y, w, h - 4.0), None, Kind::Card { dot: None, faded: true });
            b.add((x + 8.0, y + (h - 4.0) / 2.0 - 3.5, 7.0, 7.0), None, Kind::Dot(*color));
            let words = w - 22.0 - 90.0 - 24.0;
            b.text((x + 22.0, y, words * 0.5 - 14.0, h - 4.0), from.clone(), 12.0, Tone::Fg, At::Left);
            b.text((x + 22.0 + words * 0.5 - 12.0, y, 14.0, h - 4.0), "\u{2192}", 12.0, Tone::Muted, At::Left);
            b.text((x + 22.0 + words * 0.5 + 6.0, y, words * 0.5 - 10.0, h - 4.0), to.clone(), 12.0, Tone::Fg, At::Left);
            b.add((x + w - 112.0, y, 84.0, h - 4.0), Some(Hit::Slide(*p)), Kind::Slide { p: *p, up: false });
            b.icon((x + w - 24.0, y + 2.0, 19.0, 19.0), *off, "ui/close", false);
        }
        if cut {
            b.button((r.0 + 8.0, y0 + (fit - 1) as f32 * h, 60.0, h - 4.0), Hit::MakerDevices, format!("+{}", rows.len() + 1 - fit), None, ButtonKind::Ghost);
        }
        if rows.is_empty() {
            b.add((r.0 + 12.0, y0 + 4.0, r.2 - 24.0, 40.0), None, Kind::Note { s: t("lite.studio.maker.hint").into(), tone: Tone::Muted });
        }
    }

    fn card_effects(&self, b: &mut Build, r: R) {
        let Some(v) = self.made() else { return };
        self.plate(b, r, t("plugin.studio.synthme.effects"), device("delay"));
        if v.fx.len() < edit::MAX_FX || v.midi.len() < notes_fx::MAX {
            b.icon((r.0 + r.2 - 30.0, r.1 + 3.0, 23.0, 23.0), Hit::Select(S::AddAny), "ui/plus", false);
        }
        // The two knobs that say most: how it sounds, and how much of it.
        let two = |all: Vec<Key>| -> Vec<Key> {
            let how = all.iter().copied().find(|k| *k != "mix");
            let much = all.iter().copied().find(|k| *k == "mix").or(all.iter().copied().filter(|k| Some(*k) != how).next());
            how.into_iter().chain(much).collect()
        };
        type Mini = (String, u32, Vec<P>, Option<(Hit, bool)>, Hit);
        let notes = v.midi.iter().enumerate().map(|(i, m)| {
            let n = i as u8;
            let knobs = two(notes_fx::controls(m).1).into_iter().map(|k| P::VMidi(n, k)).collect();
            (notes_fx::label(&m.kind), device("MIDI"), knobs, None, Hit::MidiRemove(n))
        });
        let sounds = v.fx.iter().enumerate().map(|(i, e)| {
            let n = i as u8;
            let knobs = two(fx::param_defs(&e.kind).iter().filter(|d| d.choices.is_empty()).map(|d| d.key).collect()).into_iter().map(|k| P::VFx(n, k)).collect();
            (fx::label(&e.kind).to_string(), device(&e.kind), knobs, Some((Hit::FxPower(n), !e.bypass)), Hit::FxRemove(n))
        });
        let all: Vec<Mini> = notes.chain(sounds).collect();
        let (cw, ch) = (2.0 * SMALL_W + 10.0, r.3 - 40.0);
        let fit = ((r.2 - 12.0) / (cw + 6.0)).floor().max(1.0) as usize;
        let cut = all.len() > fit;
        let mut x = r.0 + 8.0;
        for (name, color, knobs, power, off) in all.iter().take(if cut { fit - 1 } else { fit }) {
            let c = (x, r.1 + 32.0, cw, ch);
            b.add(c, None, Kind::Card { dot: power.is_none().then_some(*color), faded: true });
            if let Some((h, on)) = power {
                b.icon((c.0 + 3.0, c.1 + 3.0, 20.0, 20.0), *h, "ui/power", *on);
            }
            b.add((c.0 + 23.0, c.1 + 3.0, cw - 44.0, 20.0), Some(Hit::MakerDevices), Kind::Line);
            b.text((c.0 + 24.0, c.1 + 2.0, cw - 44.0, 22.0), name.clone(), 11.5, Tone::Fg, At::Left);
            b.icon((c.0 + cw - 21.0, c.1 + 4.0, 18.0, 18.0), *off, "ui/close", false);
            if !knobs.is_empty() {
                Studio::knob_row(b, (c.0 + 2.0, c.1 + 24.0 + ((ch - 24.0 - SMALL_H) / 2.0).max(0.0), cw - 4.0, SMALL_H), knobs);
            }
            x += cw + 6.0;
        }
        if cut {
            b.button((x, r.1 + 32.0 + ch / 2.0 - 15.0, 46.0, 30.0), Hit::MakerDevices, format!("+{}", all.len() + 1 - fit), None, ButtonKind::Ghost);
        }
    }

    /* ── WaveMe ── */

    pub fn patch_zoom(&self) -> f32 {
        ZOOMS[self.maker.zoom.min(ZOOMS.len() - 1)]
    }

    /// A module's place on the canvas as it is shown.
    pub fn module_rect(&self, p: &GridPatch, i: usize, places: &[(f32, f32)]) -> R {
        let z = self.patch_zoom();
        let (w, h) = module_size(&p.modules[i], z);
        ((places[i].0 * z).round(), (places[i].1 * z).round(), w, h)
    }

    /// A port's center on the canvas.
    pub fn port_at(&self, module: usize, port: usize, input: bool) -> Option<(f32, f32)> {
        let p = self.patch()?;
        p.modules.get(module)?;
        let r = self.module_rect(p, module, &places(p));
        let (from, step) = if self.patch_zoom() < KNOBS { (16.0, 14.0) } else { (44.0, 20.0) };
        Some((r.0 + if input { 0.0 } else { r.2 }, r.1 + from + port as f32 * step))
    }

    fn build_wave(&mut self, area: R) {
        if self.made().is_none() {
            return self.nobody(area);
        }
        let foot = FOOT.min(area.3);
        let area_map = (area.0, area.1, area.2, area.3 - foot);
        let Some(p) = self.patch().cloned() else {
            return self.nobody(area);
        };
        let mut b = Build::default();
        let at = places(&p);
        let (mut w, mut h) = (area_map.2, area_map.3);
        for i in 0..p.modules.len() {
            let r = self.module_rect(&p, i, &at);
            w = w.max(r.0 + r.2 + 40.0);
            h = h.max(r.1 + r.3 + 40.0);
        }
        b.add((0.0, 0.0, w, h), Some(Hit::Canvas), Kind::Cables);
        let full = self.patch_zoom() >= KNOBS;
        for (i, m) in p.modules.iter().enumerate() {
            let (k, r) = (i as u8, self.module_rect(&p, i, &at));
            b.add(r, Some(Hit::Module(k)), Kind::Module(k));
            // Without its way out a patch is silent: that one stays.
            if full && m.kind != "out" {
                b.icon((r.0 + r.2 - 27.0, r.1 + 4.0, 21.0, 21.0), Hit::ModulePower(k), "ui/power", !m.off);
                b.icon((r.0 + r.2 - 48.0, r.1 + 4.0, 21.0, 21.0), Hit::ModuleRemove(k), "ui/close", false);
            }
            let mut y = r.1 + if full { TITLE } else { 24.0 };
            if drawn(&m.kind) {
                let ch = if full { CURVE } else { CURVE * self.patch_zoom() };
                b.add((r.0 + 12.0, y, r.2 - 24.0, ch), Some(if full { Hit::Graph(G::Module(k)) } else { Hit::Module(k) }), Kind::Graph(G::Module(k)));
                y += ch + 6.0;
            }
            if full {
                let (lists, knobs) = split(m);
                for d in lists {
                    let s = S::Named(P::Patch(k, d.key));
                    b.select((r.0 + 12.0, y, r.2 - 24.0, 24.0), s, self.select_label(s));
                    y += 28.0;
                }
                for (n, d) in knobs.iter().enumerate() {
                    b.knob(r.0 + 6.0 + (n % 4) as f32 * SMALL_W, y + (n / 4) as f32 * (SMALL_H + 2.0), P::Patch(k, d.key), true);
                }
            }
            let (ins, outs) = Studio::ports(&m.kind);
            for (list, input) in [(ins, true), (outs, false)] {
                for port in 0..list.len() {
                    if let Some((x, y)) = self.port_at(i, port, input) {
                        b.add((x - 11.0, y - 10.0, 22.0, 20.0), Some(Hit::Port(k, port as u8, input)), Kind::Line);
                    }
                }
            }
        }
        self.views[V::Build as usize].set(area_map, (0.0, 0.0), (w, h), b.items);
        self.build_wave_foot((area.0, area.1 + area.3 - foot, area.2, foot), (w, h));
    }

    /// Under the patch: how it is seen, its macros, the whole of it.
    fn build_wave_foot(&mut self, area: R, canvas: (f32, f32)) {
        let mut b = Build::default();
        let mut x = 8.0;
        let tools = [
            (Hit::AddModule, "ui/plus"),
            (Hit::PatchZoom(-1), "ui/zoom-out"),
            (Hit::PatchZoom(1), "ui/zoom-in"),
            (Hit::PatchZoom(0), "ui/expand"),
            (Hit::Tidy, "ui/magic-wand"),
        ];
        b.add((x, 6.0, 5.0 * 30.0 + 8.0, area.3 - 12.0), None, Kind::Card { dot: None, faded: false });
        for (i, (h, icon)) in tools.into_iter().enumerate() {
            b.icon((x + 4.0 + i as f32 * 30.0, 8.0, 30.0, 30.0), h, icon, false);
        }
        b.select((x + 6.0, 40.0, 5.0 * 30.0 - 4.0, 25.0), S::PatchNotes, self.select_label(S::PatchNotes));
        x += 5.0 * 30.0 + 8.0 + GAP;
        // The whole patch, small, when it does not fit.
        let whole = canvas.0 > area.2 + 1.0 || canvas.1 > self.view(V::Build).area.3 + 1.0;
        let map = if whole && area.2 >= COLUMNS { 124.0 } else { 0.0 };
        let right = area.2 - GAP - if map > 0.0 { map + GAP } else { 0.0 };
        if map > 0.0 {
            b.add((right + GAP, 6.0, map, area.3 - 12.0), Some(Hit::Map), Kind::Map);
        }
        // The macros, the same as under Devices.
        let macros = self.made().map(|v| v.macros.clone()).unwrap_or_default();
        let title = t("plugin.studio.device.macros");
        let named = if area.2 >= COLUMNS { self.text.borrow().width(&title, 12.5, Weight::Medium) + 28.0 } else { 0.0 };
        let step = ((right - x - named) / 8.0).max(64.0);
        b.add((x, 6.0, (right - x).max(named + step * 8.0), area.3 - 12.0), None, Kind::Card { dot: Some(device("macro")), faded: false });
        if named > 0.0 {
            b.text((x + 22.0, 10.0, named - 22.0, 18.0), title, 12.5, Tone::Fg, At::Left);
        }
        for m in 0..8u8 {
            let mx = x + named + m as f32 * step + (step - SMALL_W) / 2.0;
            if macros.get(m as usize).is_some_and(|m| !m.entries.is_empty()) {
                b.knob(mx, 12.0, P::Macro(m), true);
                b.icon((mx + SMALL_W - 4.0, 8.0, 18.0, 18.0), Hit::MacroMenu(m), "ui/more", false);
            } else {
                b.add((mx + 5.0, 14.0, 36.0, 36.0), Some(Hit::MacroMenu(m)), Kind::Hollow);
            }
        }
        let w = if map > 0.0 { area.2 } else { x + named + step * 8.0 + GAP };
        self.views[V::Foot as usize].set(area, (0.0, 0.0), (w.max(area.2), area.3), b.items);
    }

    /// What a macro of WaveMe moves is named after it.
    pub fn macro_label(&self, m: u8) -> Option<String> {
        if self.body != Body::WaveMe {
            return None;
        }
        let v = self.made()?;
        let e = v.macros.get(m as usize)?.entries.first()?;
        edit::voice_knobs(v).iter().find(|k| k.path == e.path).map(|k| k.label.to_string())
    }

    /* ── working on a patch ── */

    /// Every module stands where it is seen, before one of them moves.
    pub fn pin(p: &mut GridPatch) {
        let at = places(p);
        p.modules.iter_mut().zip(at).for_each(|(m, at)| m.at = Some(at));
    }

    pub fn move_module(&mut self, i: usize, to: (f32, f32)) {
        self.with_patch(|p| {
            Studio::pin(p);
            if let Some(m) = p.modules.get_mut(i) {
                m.at = Some((to.0.max(12.0).round(), to.1.max(8.0).round()));
            }
        });
    }

    pub fn tidy(&mut self, cx: &mut Cx<Self>) {
        self.with_patch(|p| {
            let at = in_order(p);
            p.modules.iter_mut().zip(at).for_each(|(m, at)| m.at = Some(at));
        });
        let v = &mut self.views[V::Build as usize];
        v.sx.jump(0.0);
        v.sy.jump(0.0);
        self.changed(cx);
    }

    /// Closer, farther, or as large as shows it whole.
    pub fn zoom_patch(&mut self, cx: &mut Cx<Self>, by: i8) {
        let area = self.view(V::Build).area;
        self.maker.zoom = if by != 0 {
            (self.maker.zoom as i32 + by as i32).clamp(0, ZOOMS.len() as i32 - 1) as usize
        } else {
            let Some(p) = self.patch() else { return };
            let at = places(p);
            let fits = |z: &f32| (0..p.modules.len()).all(|i| {
                let (w, h) = module_size(&p.modules[i], *z);
                at[i].0 * z + w + 8.0 <= area.2 && at[i].1 * z + h + 8.0 <= area.3
            });
            ZOOMS.iter().rposition(fits).unwrap_or(0)
        };
        self.relayout(cx);
    }

    /// The kinds that can be added: all but a second output, or those that a cable let go
    /// can be joined to.
    pub fn addable(&self) -> Vec<&'static str> {
        let has_out = self.patch().is_some_and(|p| p.modules.iter().any(|m| m.kind == "out"));
        let from = self.maker.next.1.and_then(|(m, port, input)| {
            let kind = &self.patch()?.modules.get(m)?.kind;
            let (ins, outs) = Studio::ports(kind);
            Some((if input { ins } else { outs }.get(port)?.1, input))
        });
        let on = |k: &&&str| match from {
            None => **k != "out" || !has_out,
            // It is moved: by what gives a movement.
            Some((true, true)) => matches!(**k, "lfo" | "env"),
            Some((false, true)) => grid::module_outputs(k).contains(&"out") && **k != "lfo",
            Some((true, false)) => grid::module_has_mod(k),
            Some((false, false)) => !grid::module_inputs(k).is_empty() && (**k != "out" || !has_out),
        };
        grid::MODULE_KINDS.iter().filter(on).copied().collect()
    }

    /// With a cable in hand, what it would move is said too.
    pub fn addable_names(&self) -> Vec<String> {
        let moves = self.maker.next.1.is_some_and(|(m, port, input)| !input && self.patch().and_then(|p| p.modules.get(m)).is_some_and(|m| Studio::ports(&m.kind).1.get(port).is_some_and(|p| p.1)));
        let of = |k: &'static str| match moved(k).filter(|_| moves) {
            Some(p) => format!("{} \u{b7} {}", module_label(k), grid::module_params(k).iter().find(|d| d.key == p).map_or(String::new(), crate::params::param_label)),
            None => module_label(k),
        };
        self.addable().into_iter().map(of).collect()
    }

    pub fn add_module(&mut self, i: usize) -> bool {
        let Some(kind) = self.addable().get(i).copied() else { return false };
        let ((x, y), from) = self.maker.next;
        let mut at = 0;
        self.with_patch(|p| {
            Studio::pin(p);
            p.modules.push(GridModule { id: format!("m{}", store::short_id()), kind: kind.into(), at: Some((x.max(12.0).round(), y.max(8.0).round())), ..GridModule::default() });
            at = p.modules.len() - 1;
        });
        if let Some((m, port, input)) = from {
            self.join(m, port, input, at);
        }
        self.maker.module = Some(at);
        self.maker.next.1 = None;
        true
    }

    pub fn remove_module(&mut self, cx: &mut Cx<Self>, i: usize) {
        if self.patch().is_none_or(|p| i >= p.modules.len()) {
            return;
        }
        let track = self.maker_track();
        let mut gone = String::new();
        self.with_patch(|p| {
            Studio::pin(p);
            gone = p.modules.remove(i).id;
            p.cables.retain(|c| c.from.0 != gone && c.to.0 != gone);
        });
        // What moved its knobs goes with it.
        let of = format!("grid.{gone}.");
        self.with_voice(|v| v.macros.iter_mut().for_each(|m| m.entries.retain(|e| !e.path.starts_with(&of))));
        if let Some(t) = track.map(|t| &mut self.arr.tracks[t]) {
            let of = format!("voice.{}.{of}", self.voice);
            t.automation.lanes.retain(|l| !l.param.starts_with(&of));
            t.mods.iter_mut().for_each(|m| m.to.retain(|x| !x.param.starts_with(&of)));
        }
        self.maker.module = None;
        self.changed(cx);
    }

    /// Joins a port to the first one of module `to` that takes it.
    pub fn join(&mut self, m: usize, port: usize, input: bool, to: usize) -> bool {
        let Some(p) = self.patch() else { return false };
        let (Some(a), Some(b)) = (p.modules.get(m), p.modules.get(to)) else { return false };
        let ends = |k: &str, input: bool| if input { Studio::ports(k).0 } else { Studio::ports(k).1 };
        let Some((_, control)) = ends(&a.kind, input).get(port).copied() else { return false };
        // A free one first.
        let taken = |name: &str| !input && p.cables.iter().any(|c| c.to.0 == b.id && c.to.1 == name);
        let all = ends(&b.kind, !input);
        let to_port = all.iter().position(|x| x.1 == control && !taken(x.0)).or(all.iter().position(|x| x.1 == control));
        to_port.is_some_and(|q| self.plug(m, port, input, to, q, !input))
    }

    fn port_name(&self, module: usize, port: usize, input: bool) -> Option<(String, &'static str)> {
        let m = self.patch()?.modules.get(module)?;
        let (ins, outs) = Studio::ports(&m.kind);
        Some((m.id.clone(), if input { ins.get(port) } else { outs.get(port) }?.0))
    }

    /// Joins two ports, an output and an input of different modules.
    pub fn plug(&mut self, m: usize, p: usize, input: bool, m2: usize, p2: usize, input2: bool) -> bool {
        if m == m2 || input == input2 {
            return false;
        }
        let (a, b) = if input { ((m2, p2), (m, p)) } else { ((m, p), (m2, p2)) };
        let (Some(mut from), Some(to)) = (self.port_name(a.0, a.1, false), self.port_name(b.0, b.1, true)) else { return false };
        // Sound and movement do not mix; what gives both gives what is asked for.
        let gives = self.patch().and_then(|p| p.module(&from.0)).is_some_and(|m| matches!(m.kind.as_str(), "lfo" | "env"));
        if to.1 == "mod" {
            if !gives {
                return false;
            }
            from.1 = "ctrl";
        } else if from.1 == "ctrl" {
            from.1 = "out";
        }
        self.with_patch(|g| {
            let c = GridCable { from: (from.0, from.1.into()), to: (to.0, to.1.into()), amount: None };
            // A movement takes the place of another; sounds are added up.
            g.cables.retain(|x| x.to != c.to || c.to.1 != "mod" && x.from != c.from);
            g.cables.push(c);
        });
        true
    }

    /// Takes the cables of a port out.
    pub fn unplug(&mut self, cx: &mut Cx<Self>, m: usize, p: usize, input: bool) {
        if let Some((id, name)) = self.port_name(m, p, input) {
            let of = |x: &(String, String)| x.0 == id && x.1 == name;
            self.with_patch(|g| g.cables.retain(|c| !of(if input { &c.to } else { &c.from })));
        }
        self.changed(cx);
    }

    /// The canvas' place of a window point, as large as the modules are kept.
    pub fn on_patch(&self, x: f32, y: f32) -> (f32, f32) {
        let (lx, ly) = self.view(V::Build).local(Zone::Main, x, y);
        let z = self.patch_zoom();
        (lx / z, ly / z)
    }

    /// The small map: the canvas goes where it is pressed.
    pub fn go_on_map(&mut self, cx: &mut Cx<Self>, at: R, x: f32, y: f32) {
        let v = &mut self.views[V::Build as usize];
        let (w, h) = v.items.first().map_or((1.0, 1.0), |i| (i.r.2, i.r.3));
        let (vw, vh) = (v.area.2, v.area.3);
        v.sx.jump((x - at.0) / at.2 * w - vw / 2.0);
        v.sy.jump((y - at.1) / at.3 * h - vh / 2.0);
        cx.mark(self.win);
    }

    /* ── lists ── */

    pub fn route_names(&self) -> Vec<String> {
        self.free_routes().into_iter().map(|i| format!("{} \u{2192} {}", Studio::source(ROUTES[i].0).0, Studio::goal(ROUTES[i].2))).collect()
    }

    pub fn add_any(&mut self, i: usize) -> bool {
        let n = fx::EFFECT_KINDS.len();
        if i < n {
            return self.voice().is_some_and(|v| v.fx.len() < edit::MAX_FX) && self.choose(S::AddFx, i);
        }
        let Some(k) = voices::MIDI_FX_KINDS.get(i - n) else { return false };
        if self.voice().is_none_or(|v| v.midi.len() >= notes_fx::MAX) {
            return false;
        }
        self.with_voice(|v| v.midi.push(MidiFxConfig { kind: k.to_string(), params: Default::default() }));
        true
    }

    /// What moves on the page while it sounds. Whether anything does.
    pub fn follow_maker(&mut self, since: Duration, quiet: bool, last: Vec<f32>) -> bool {
        let before = self.maker.wave.iter().any(|x| *x != 0.0);
        self.maker.wave = if quiet { Vec::new() } else { last };
        self.maker.flow = (self.maker.flow + since.as_secs_f32().min(0.2) * 0.6).fract();
        !quiet || before
    }

    pub fn save_sound(&mut self, cx: &mut Cx<Self>) {
        let (name, _) = self.maker_name();
        self.ask_name(cx, F::Sound, &name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modules_in_order_do_not_overlap() {
        for (name, p) in grid::ready() {
            let at = in_order(&p);
            let r: Vec<R> = p.modules.iter().zip(&at).map(|(m, a)| (a.0, a.1, module_size(m, 1.0).0, module_size(m, 1.0).1)).collect();
            for i in 0..r.len() {
                for j in 0..i {
                    assert!(!lite_ui::geom::overlaps(r[i], r[j]), "{name}: {} {}", p.modules[i].kind, p.modules[j].kind);
                }
            }
        }
    }

    #[test]
    fn a_varied_sound_stays_within_its_knobs() {
        let mut dice = Dice(77);
        for kind in ["bass", "pad", "synthme"] {
            let mut v = edit::voice(kind, "x...");
            for _ in 0..50 {
                varied(&mut v, &mut dice);
            }
            for d in voices::param_defs_for(kind) {
                let x = edit::synth_value(&v, d);
                assert!((d.min..=d.max).contains(&x), "{kind} {}: {x}", d.key);
            }
        }
        let mut v = VoiceConfig { grid: Some(GridPatch::first()), ..edit::voice("grid", "x...") };
        for _ in 0..50 {
            varied(&mut v, &mut dice);
        }
        for m in &v.grid.unwrap().modules {
            assert!(grid::module_params(&m.kind).iter().all(|d| (d.min..=d.max).contains(&grid::value(m, d))), "{}", m.kind);
        }
    }

    #[test]
    fn synthme_is_for_the_synthesizer() {
        assert!(["bass", "synthme", "pad", "fm"].iter().all(|k| is_synth(k)));
        assert!(!["grid", "kick", "sample", "sampler", "drumkit"].iter().any(|k| is_synth(k)));
    }
}
