//! Every knob and list of the window: its range, its value in the project,
//! what turning or choosing it changes. One table instead of one handler per
//! control.

use std::collections::HashMap;

use lite_studio_core::dsp::convolve::SPACES;
use lite_studio_core::dsp::fx::{EQ_BANDS, EQ_KEYS};
use lite_studio_core::sound::Format;
use lite_studio_core::edit::{self, kind_label};
use lite_studio_core::engine::{BusSend, EffectConfig, MidiFxConfig, TUNINGS};
use lite_studio_core::voices::{self, ParamDef};
use lite_studio_core::{fx, grid, mods, plug, route};
use lite_ui::i18n;

use lite_studio_core::dj::Key as Dj;
use crate::ui::{Owner, Slot, P, S};
use crate::{Sel, Studio};

pub struct Spec {
    pub label: String,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub rest: f64,
    /// Turned on a logarithmic scale (frequencies).
    pub log: bool,
    pub choices: &'static [&'static str],
}

fn t(key: &str) -> String {
    i18n::t(key).to_string()
}

fn plain(label: &str, min: f64, max: f64, step: f64, rest: f64) -> Spec {
    Spec { label: t(label), min, max, step, rest, log: false, choices: &[] }
}

/// A parameter's name in the user's language when there is one.
pub fn param_label(d: &ParamDef) -> String {
    match i18n::tn("plugin.studio.param", d.key) {
        "" => d.label.to_string(),
        s => s.to_string(),
    }
}

fn of(d: &ParamDef) -> Spec {
    Spec { label: param_label(d), min: d.min, max: d.max, step: d.step, rest: d.default, log: d.log && d.min > 0.0, choices: d.choices }
}

fn find(defs: &'static [ParamDef], key: &str) -> Option<&'static ParamDef> {
    defs.iter().find(|d| d.key == key)
}

/// The pattern bus: LiteAura's "Pattern bus" device.
pub const BUS: &[ParamDef] = &[
    voices::def("reverb_mix", "Reverb", "Bus", 0.0, 1.0, 0.01, 0.0),
    voices::def("reverb_size", "Size", "Bus", 0.05, 1.6, 0.01, 0.5),
    voices::def("reverb_damp", "Damping", "Bus", 0.0, 1.0, 0.01, 0.5),
    voices::def("reverb_predelay", "Pre-Delay", "Bus", 0.0, 250.0, 1.0, 12.0),
    voices::def("reverb_width", "Width", "Bus", 0.0, 2.0, 0.01, 1.0),
    voices::def("delay_mix", "Delay", "Bus", 0.0, 1.0, 0.01, 0.0),
    voices::def("delay_time", "Time", "Bus", 1.0, 4000.0, 1.0, 250.0),
    voices::def("feedback", "Feedback", "Bus", 0.0, 0.95, 0.01, 0.4),
    voices::def("delay_ping_pong", "Ping-Pong", "Bus", 0.0, 1.0, 0.01, 0.45),
    voices::def("delay_damp", "Damping", "Bus", 0.0, 1.0, 0.01, 0.4),
    voices::def("master_gain", "Gain", "Bus", 0.0, 2.0, 0.01, 1.0),
    voices::def("master_drive", "Drive", "Bus", 0.0, 1.0, 0.01, 0.0),
    voices::def("master_width", "Width", "Bus", 0.0, 2.0, 0.01, 1.0),
    voices::def("glue", "Glue", "Bus", 0.0, 1.0, 0.01, 0.0),
    voices::def("ceiling", "Ceiling", "Bus", -6.0, 0.0, 0.1, -1.0),
    voices::def("loudness", "LUFS", "Bus", -30.0, 0.0, 0.5, 0.0),
];

/// SynthMe's knobs, with the ranges its page shows.
pub const MY_SYNTH: &[ParamDef] = &[
    voices::def("detune", "Detune", "o", -24.0, 24.0, 0.1, 0.1),
    voices::def("mix", "Mix", "o", 0.0, 1.0, 0.05, 0.5),
    voices::def("noise", "Noise", "o", 0.0, 1.0, 0.05, 0.0),
    voices::logdef("cutoff", "Cutoff", "f", 20.0, 20000.0, 10.0, 2000.0),
    voices::def("res", "Res", "f", 0.1, 20.0, 0.1, 1.0),
    voices::def("drive", "Drive", "f", 0.25, 24.0, 0.05, 2.0),
    voices::def("attack", "Attack", "e", 0.001, 5.0, 0.005, 0.005),
    voices::def("decay", "Decay", "e", 0.001, 5.0, 0.01, 0.2),
    voices::def("sustain", "Sustain", "e", 0.0, 1.0, 0.05, 0.6),
    voices::def("release", "Release", "e", 0.001, 5.0, 0.01, 0.3),
];

const WAVES: [&str; 4] = ["sine", "triangle", "saw", "square"];
const SWINGS: [(f64, &str); 4] = [(0.0, "straight"), (0.34, "light"), (0.67, "medium"), (1.0, "triplet")];
const STEPS: [u32; 4] = [8, 16, 32, 64];
/// The editor's grids, a cell in steps (sixteenths); T: three in the time of two.
pub const GRIDS: [(f64, &str); 10] = [
    (4.0, "1/4"),
    (8.0 / 3.0, "1/4 T"),
    (2.0, "1/8"),
    (4.0 / 3.0, "1/8 T"),
    (1.0, "1/16"),
    (2.0 / 3.0, "1/16 T"),
    (0.5, "1/32"),
    (1.0 / 3.0, "1/32 T"),
    (0.25, "1/64"),
    (1.0 / 6.0, "1/64 T"),
];
/// The one it opens with: sixteenths.
pub const GRID: usize = 4;
const SYNCS: [(f64, &str); 7] = [(0.25, "1/16"), (0.5, "1/8"), (0.75, "1/8 \u{b7}"), (1.0, "1/4"), (1.5, "1/4 \u{b7}"), (2.0, "1/2"), (0.333, "1/8 T")];
const TARGETS: [i32; 4] = [0, -14, -11, -9];

fn tuning_label(tuning: &str) -> String {
    match tuning {
        "ji7" => "Just 7".into(),
        "pyth" => "Pythagorean".into(),
        "harm" => "Harmonic".into(),
        t => format!("{}-TET", t.trim_start_matches("edo")),
    }
}

/// "2000", "0.35".
pub fn number(v: f64) -> String {
    let r = (v * 1000.0).round() / 1000.0;
    if r == r.trunc() || r.abs() >= 1000.0 {
        format!("{}", r.round())
    } else if r.abs() >= 100.0 {
        format!("{r:.1}")
    } else {
        format!("{r}")
    }
}

/// The gate's steps, in beats.
pub const GATES: [(f32, &str); 4] = [(1.0, "1/4"), (0.5, "1/8"), (0.25, "1/16"), (0.125, "1/32")];
/// What a launched loop waits for, in beats.
pub const QUANTS: [(f32, &str); 5] = [(16.0, "4/1"), (8.0, "2/1"), (4.0, "1/1"), (1.0, "1/4"), (0.25, "1/16")];
/// How many steps a modulator can have.
const COUNTS: [usize; 4] = [4, 8, 16, 32];
pub const RISERS: [u32; 4] = [2, 4, 8, 16];

/// Whether a reverb sounds like the file it was given.
pub fn plays_file(e: &EffectConfig) -> bool {
    e.kind == "convolution" && e.params.get("space").is_some_and(|v| v.round() as usize == SPACES.len() - 1)
}

/// An effect's name: that of its file, for a recorded space.
pub fn fx_title(e: &EffectConfig) -> &str {
    match &e.file {
        Some(f) if plays_file(e) => lite_studio_core::sound::stem(f.rsplit('/').next().unwrap_or("")),
        _ => fx::label(&e.kind),
    }
}

impl Studio {
    /// An equalizer's parameter.
    pub fn eq_value(&self, s: Slot, k: &str) -> f64 {
        let Some(d) = find(fx::param_defs("eq"), k) else { return 0.0 };
        self.effect(s).and_then(|e| e.params.get(k)).copied().unwrap_or(d.default)
    }

    /// Where its bands stand on a curve drawn in `r`.
    pub fn eq_dots(&self, s: Slot, r: lite_ui::R) -> [(f32, f32); EQ_BANDS] {
        EQ_KEYS.map(|(f, g, _)| {
            let x = r.0 + r.2 * lite_studio_core::scope::place_of(self.eq_value(s, f)) as f32;
            (x.clamp(r.0 + 8.0, r.0 + r.2 - 8.0), crate::paint::curve_y(r, if g.is_empty() { 0.0 } else { self.eq_value(s, g) }))
        })
    }

    /// A knob's value as it is written under it.
    pub fn written(&self, p: P, v: f64) -> String {
        match p {
            P::Synth("root") => edit::degree_label(v.round() as i32 - 69, "edo12"),
            P::Synth(k) => self.voice().filter(|x| plug::is(&x.kind)).and_then(|x| plug::text(&x.kind, k, v)).unwrap_or_else(|| number(v)),
            _ => self.plugin_text(p, v).unwrap_or_else(|| number(v)),
        }
    }

    /// A plug-in writes its own values, with their units.
    fn plugin_text(&self, p: P, v: f64) -> Option<String> {
        let (slot, k) = Slot::of(p)?;
        let e = self.effect(slot).filter(|e| plug::is(&e.kind))?;
        plug::text(&e.kind, k, v)
    }

    pub fn spec(&self, p: P) -> Spec {
        let none = || plain("", 0.0, 1.0, 0.01, 0.0);
        let kind = self.voice().map_or("kick", |v| v.kind.as_str());
        let fx_spec = |e: Option<&EffectConfig>, k: &str| e.and_then(|e| find(fx::param_defs(&e.kind), k)).map_or_else(none, of);
        match p {
            P::Synth(k) => find(voices::param_defs_for(kind), k).map_or_else(none, |d| Spec { rest: voices::kind_params(kind).get(k).copied().unwrap_or(d.default), ..of(d) }),
            P::Pad(k) => {
                let kind = self.voice().and_then(|v| v.pads.get(self.pad)).map_or("kick", |p| p.kind.as_str());
                find(voices::param_defs_for(kind), k).map_or_else(none, |d| Spec { rest: voices::kind_params(kind).get(k).copied().unwrap_or(d.default), ..of(d) })
            }
            P::PadLevel => plain("plugin.studio.param.level", 0.0, 2.0, 0.01, 1.0),
            P::PadPan => plain("plugin.studio.param.pan", -1.0, 1.0, 0.01, 0.0),
            P::PadFx(i, k) => fx_spec(self.voice().and_then(|v| v.pads.get(self.pad)?.fx.get(i as usize)), k),
            P::VLevel => Spec { rest: voices::default_level(kind) as f64, ..plain("plugin.studio.param.level", 0.0, 2.0, 0.01, 0.5) },
            P::VPan => Spec { rest: voices::default_pan(kind) as f64, ..plain("plugin.studio.param.pan", -1.0, 1.0, 0.01, 0.0) },
            P::VAccent => plain("plugin.studio.param.accent", 0.0, 0.6, 0.01, 0.0),
            P::VOctave => plain("plugin.studio.device.octave", -4.0, 4.0, 1.0, 0.0),
            P::VDegree => plain("plugin.studio.device.degree", -24.0, 24.0, 1.0, 0.0),
            P::VFx(i, k) => fx_spec(self.voice().and_then(|v| v.fx.get(i as usize)), k),
            P::VMidi(i, k) => self.voice().and_then(|v| v.midi.get(i as usize)).and_then(|m| find(voices::midi_fx_defs(&m.kind), k)).map_or_else(none, of),
            P::TrackFx(t, i, k) => fx_spec(self.arr.tracks.get(t as usize).and_then(|t| t.fx.get(i as usize)), k),
            P::MasterFx(i, k) => fx_spec(self.arr.master_fx.get(i as usize), k),
            P::MyFx(i, k) => fx_spec(self.my.fx.get(i as usize), k),
            P::Bus(k) => find(BUS, k).map_or_else(none, of),
            P::Macro(i) => Spec { label: format!("M{}", i + 1), ..plain("", 0.0, 1.0, 0.01, 0.5) },
            P::MacroAmount(..) => plain("plugin.studio.device.amount", -1.0, 1.0, 0.01, 1.0),
            P::ClipGain => plain("plugin.studio.clip.gain", -24.0, 12.0, 0.1, 0.0),
            P::ClipOffset => plain("plugin.studio.clip.offset", 0.0, self.clip_audio_len().max(0.01), 0.01, 0.0),
            P::ClipTempo => plain("lite.studio.clip.tempo", 40.0, 240.0, 0.01, self.file_bpm().unwrap_or(120.0)),
            P::ClipPitch => plain("lite.studio.clip.pitch", -24.0, 24.0, 1.0, 0.0),
            P::FadeIn => plain("plugin.studio.clip.fadeIn", 0.0, 10.0, 0.01, 0.005),
            P::FadeOut => plain("plugin.studio.clip.fadeOut", 0.0, 10.0, 0.01, 0.05),
            P::Level(_) | P::LaunchLevel(_) => plain("plugin.studio.param.level", 0.0, 2.0, 0.0, 1.0),
            P::Master => plain("plugin.studio.mixer.mainGain", 0.0, 2.0, 0.0, 1.0),
            P::ReverbLevel => plain("plugin.studio.mixer.reverbReturn", 0.0, 2.0, 0.0, 1.0),
            P::DelayLevel => plain("plugin.studio.mixer.delayReturn", 0.0, 2.0, 0.0, 1.0),
            P::Pan(_) | P::LaunchPan(_) => plain("plugin.studio.param.pan", -1.0, 1.0, 0.01, 0.0),
            P::SendReverb(_) => plain("plugin.studio.mixer.sendReverb", 0.0, 1.0, 0.01, 0.0),
            P::SendDelay(_) => plain("plugin.studio.mixer.sendDelay", 0.0, 1.0, 0.01, 0.0),
            P::To(t, n) => Spec { label: self.arr.tracks.get(t as usize).and_then(|t| t.to.get(n as usize)).and_then(|s| self.arr.tracks.iter().find(|t| t.id == s.bus)).map_or(String::new(), |t| t.name.clone()), ..plain("", 0.0, 1.0, 0.01, 0.0) },
            P::Mod(t, m, k) => self.modulator(t, m).and_then(|m| find(mods::param_defs(&m.kind), k)).map_or_else(none, of),
            P::ModTo(t, m, k) => {
                let path = self.modulator(t, m).and_then(|m| m.to.get(k as usize)).map_or("", |x| &x.param);
                let to = edit::automatable(&self.arr, t as usize).into_iter().find(|a| a.path == path);
                Spec { label: to.map_or(String::new(), |a| short_name(&a.target)), ..plain("", -1.0, 1.0, 0.01, 0.0) }
            }
            P::Reverb(k) => match k {
                "size" => plain("plugin.studio.mixer.size", 0.05, 1.6, 0.01, 0.55),
                "damping" => plain("plugin.studio.mixer.damping", 0.0, 1.0, 0.01, 0.45),
                "predelay" => plain("plugin.studio.mixer.predelay", 0.0, 250.0, 1.0, 18.0),
                _ => plain("plugin.studio.mixer.width", 0.0, 2.0, 0.01, 1.0),
            },
            P::Delay(k) => match k {
                "feedback" => plain("plugin.studio.mixer.feedback", 0.0, 0.95, 0.01, 0.35),
                "damp" => plain("plugin.studio.mixer.damping", 0.0, 1.0, 0.01, 0.4),
                _ => plain("plugin.studio.mixer.pingPong", 0.0, 1.0, 0.01, 0.5),
            },
            P::Main(k) => match k {
                "glue" => plain("plugin.studio.mixer.glue", 0.0, 1.0, 0.01, 0.0),
                "ceiling" => plain("plugin.studio.mixer.ceiling", -6.0, 0.0, 0.1, -1.0),
                "master_width" => plain("plugin.studio.mixer.width", 0.0, 2.0, 0.01, 1.0),
                _ => plain("plugin.studio.mixer.drive", 0.0, 1.0, 0.01, 0.0),
            },
            P::MySynth(k) => find(MY_SYNTH, k).map_or_else(none, of),
            P::MyMidi(i, k) => self.my.midi.get(i as usize).and_then(|m| find(voices::midi_fx_defs(&m.kind), k)).map_or_else(none, of),
            P::Patch(m, k) => self.patch.modules.get(m as usize).and_then(|m| find(grid::module_params(&m.kind), k)).map_or_else(none, of),
            P::KeysForce => plain("lite.studio.keys.force", 0.05, 1.0, 0.01, 0.8),
            P::Dj(_, k) => match k {
                Dj::Filter => plain("lite.studio.dj.filter", -1.0, 1.0, 0.01, 0.0),
                Dj::MasterFilter => plain("lite.studio.dj.filter", -1.0, 1.0, 0.01, 0.0),
                Dj::Echo => plain("lite.studio.dj.echo", 0.0, 1.0, 0.01, 0.0),
                Dj::Reverb => plain("lite.studio.dj.reverb", 0.0, 1.0, 0.01, 0.0),
                Dj::Gate => plain("lite.studio.dj.gate", 0.0, 1.0, 0.01, 0.0),
                Dj::Crossfade => plain("lite.studio.dj.crossfader", -1.0, 1.0, 0.01, 0.0),
                _ => plain("", 0.0, 1.0, 0.01, 0.0),
            },
        }
    }

    /// Where a live knob or pad stands.
    pub fn dj_value(&self, track: u8, key: Dj) -> f32 {
        let t = self.dj.tracks.get(track as usize).copied().unwrap_or_default();
        let m = self.dj.master;
        match key {
            Dj::Filter => t.filter,
            Dj::Echo => t.echo,
            Dj::Reverb => t.reverb,
            Dj::Gate => t.gate,
            Dj::GateRate => t.gate_rate,
            Dj::LowCut => t.low_cut as u8 as f32,
            Dj::Side => t.side as f32,
            Dj::Repeat => t.repeat,
            Dj::Reverse => t.reverse as u8 as f32,
            Dj::Freeze => t.freeze as u8 as f32,
            Dj::MasterFilter => m.filter,
            Dj::TapeStop => m.tape as u8 as f32,
            Dj::Riser => m.riser,
            Dj::Crossfade => m.cross,
        }
    }

    /// Moves it, here and in what is heard.
    pub fn set_dj(&mut self, track: u8, key: Dj, v: f32) {
        self.dj.set(track, key, v);
        self.player.dj(track, key, v);
    }

    pub fn value(&self, p: P) -> f64 {
        let rest = || self.spec(p).rest;
        let own = |m: &HashMap<String, f64>, k: &str| m.get(k).copied().unwrap_or_else(rest);
        let v = self.voice();
        let a = &self.arr;
        let track = |t: u8| a.tracks.get(t as usize);
        let sends = |t: u8| track(t).map(|t| lite_studio_core::mix::effective_sends(a, t)).unwrap_or_default();
        match p {
            P::Synth(k) => v.map_or(0.0, |v| edit::knob_value(v, k)),
            P::Pad(k) => v.and_then(|v| v.pads.get(self.pad)).map_or(0.0, |p| own(&p.params, k)),
            P::PadLevel => v.and_then(|v| v.pads.get(self.pad)?.level).unwrap_or(1.0) as f64,
            P::PadPan => v.and_then(|v| v.pads.get(self.pad)?.pan).unwrap_or(0.0) as f64,
            P::PadFx(i, k) => v.and_then(|v| v.pads.get(self.pad)?.fx.get(i as usize)).map_or(0.0, |e| own(&e.params, k)),
            P::VLevel => v.map_or(0.0, edit::voice_level),
            P::VPan => v.map_or(0.0, edit::voice_pan),
            P::VAccent => v.and_then(|v| v.accent).unwrap_or(0.0),
            P::VOctave => v.map_or(0.0, |v| v.octave as f64),
            P::VDegree => v.map_or(0.0, |v| v.degree as f64),
            P::VFx(i, k) => v.and_then(|v| v.fx.get(i as usize)).map_or(0.0, |e| own(&e.params, k)),
            P::VMidi(i, k) => v.and_then(|v| v.midi.get(i as usize)).map_or(0.0, |m| own(&m.params, k)),
            P::TrackFx(t, i, k) => track(t).and_then(|t| t.fx.get(i as usize)).map_or(0.0, |e| own(&e.params, k)),
            P::MasterFx(i, k) => a.master_fx.get(i as usize).map_or(0.0, |e| own(&e.params, k)),
            P::MyFx(i, k) => self.my.fx.get(i as usize).map_or(0.0, |e| own(&e.params, k)),
            P::Bus(k) => self.pattern().map_or(0.0, |p| own(&p.fx, k)),
            P::Macro(i) => v.and_then(|v| v.macros.get(i as usize)).map_or(0.5, |m| m.value),
            P::MacroAmount(i, e) => v.and_then(|v| v.macros.get(i as usize)).and_then(|m| m.entries.get(e as usize)).map_or(1.0, |e| e.amount),
            P::ClipGain => self.audio_clip().map_or(0.0, |c| c.gain_db),
            P::ClipOffset => self.audio_clip().and_then(|c| c.audio.as_ref()).map_or(0.0, |a| a.offset),
            P::ClipTempo => self.audio_clip().and_then(|c| c.audio.as_ref()?.bpm).or(self.file_bpm()).unwrap_or(120.0),
            P::ClipPitch => self.audio_clip().and_then(|c| c.audio.as_ref()).map_or(0.0, |a| a.semitones),
            P::FadeIn => self.audio_clip().and_then(|c| c.audio.as_ref()).map_or(0.0, |a| a.fade_in),
            P::FadeOut => self.audio_clip().and_then(|c| c.audio.as_ref()).map_or(0.0, |a| a.fade_out),
            P::Level(t) => track(t).map_or(0.0, |t| t.level as f64),
            P::Pan(t) => track(t).map_or(0.0, |t| t.pan as f64),
            P::SendReverb(t) => sends(t).reverb,
            P::SendDelay(t) => sends(t).delay,
            P::To(t, n) => track(t).and_then(|t| t.to.get(n as usize)).map_or(0.0, |s| s.level),
            P::Mod(t, m, k) => self.modulator(t, m).map_or(0.0, |m| m.get(k)),
            P::ModTo(t, m, k) => self.modulator(t, m).and_then(|m| m.to.get(k as usize)).map_or(0.0, |x| x.amount),
            P::ReverbLevel => a.returns.reverb_level.unwrap_or(1.0),
            P::DelayLevel => a.returns.delay_level.unwrap_or(1.0),
            P::Reverb(k) => lite_studio_core::strip::return_params(a).0.get(k).copied().unwrap_or_else(rest),
            P::Delay(k) => lite_studio_core::strip::return_params(a).1.get(k).copied().unwrap_or_else(rest),
            P::Master => a.master as f64,
            P::Main(k) => own(&a.fx, k),
            P::LaunchLevel(t) => self.lch.tracks.get(t as usize).map_or(0.0, |t| t.level as f64),
            P::LaunchPan(t) => self.lch.tracks.get(t as usize).map_or(0.0, |t| t.pan as f64),
            P::MySynth(k) => own(&self.my.synth, k),
            P::MyMidi(i, k) => self.my.midi.get(i as usize).map_or(0.0, |m| own(&m.params, k)),
            P::Patch(m, k) => self.patch.modules.get(m as usize).map_or(0.0, |m| own(&m.params, k)),
            P::Dj(t, k) => self.dj_value(t, k) as f64,
            P::KeysForce => self.piano.force,
        }
    }

    /// The color of a knob: that of the effect, or of the part of the
    /// instrument, it belongs to. Levels, pans and such have none.
    pub fn knob_color(&self, p: P) -> Option<u32> {
        use crate::paint::device;
        use lite_studio_core::dj::Key as Dj;
        let group = |kind: &str, k: &str| voices::param_defs_for(kind).iter().find(|d| d.key == k).map(|d| device(d.group));
        let of = |v: &[EffectConfig], i: u8| v.get(i as usize).map(|e| device(&e.kind));
        match p {
            P::Synth(k) => group(&self.voice()?.kind, k),
            P::VFx(i, _) => of(&self.voice()?.fx, i),
            P::Pad(k) => group(&self.voice()?.pads.get(self.pad)?.kind, k),
            P::PadFx(i, _) => of(&self.voice()?.pads.get(self.pad)?.fx, i),
            P::VMidi(..) | P::MyMidi(..) => Some(device("MIDI")),
            P::TrackFx(t, i, _) => of(&self.arr.tracks.get(t as usize)?.fx, i),
            P::MasterFx(i, _) => of(&self.arr.master_fx, i),
            P::MyFx(i, _) => of(&self.my.fx, i),
            P::SendReverb(_) | P::Reverb(_) | P::ReverbLevel | P::Dj(_, Dj::Reverb) => Some(device("reverb")),
            P::SendDelay(_) | P::Delay(_) | P::DelayLevel | P::Dj(_, Dj::Echo) => Some(device("delay")),
            P::To(t, n) => {
                let s = self.arr.tracks.get(t as usize)?.to.get(n as usize)?;
                self.arr.tracks.iter().find(|t| t.id == s.bus).map(|t| t.color)
            }
            P::Mod(..) => Some(device("LFO")),
            // The colour of what it moves.
            P::ModTo(t, m, k) => {
                let path = &self.modulator(t, m)?.to.get(k as usize)?.param;
                let tr = &self.arr.tracks[t as usize];
                let mut parts = path.split('.');
                let (list, i) = (parts.next()?, parts.next()?.parse::<u8>());
                match (list, i.ok(), parts.next()?) {
                    ("fx", Some(i), _) => of(&tr.fx, i),
                    ("voice", Some(v), k) => {
                        let c = self.arr.clips.iter().find(|c| c.track == tr.id && c.audio.is_none() && !c.pattern.voices.is_empty())?;
                        let v = c.pattern.voices.get(v as usize)?;
                        if k == "fx" { of(&v.fx, parts.next()?.parse().ok()?) } else { group(&v.kind, k) }
                    }
                    _ => None,
                }
            }
            P::Dj(_, Dj::Filter | Dj::MasterFilter) => Some(device("filter")),
            P::Macro(_) | P::MacroAmount(..) => Some(device("macro")),
            _ => None,
        }
    }

    /// Turns a knob; the caller follows up ([`Studio::edited`]).
    pub fn set_value(&mut self, p: P, x: f64) {
        let track = |a: &mut lite_studio_core::engine::Arrangement, t: u8, f: &mut dyn FnMut(&mut lite_studio_core::engine::ArrangementTrack)| {
            if let Some(t) = a.tracks.get_mut(t as usize) {
                f(t);
            }
        };
        match p {
            P::Synth(k) => self.with_voice(|v| edit::set_knob(v, k, x)),
            P::Pad(k) => self.with_pad(|p| {
                p.params.insert(k.into(), x);
            }),
            P::PadLevel => self.with_pad(|p| p.level = Some(x as f32)),
            P::PadPan => self.with_pad(|p| p.pan = Some(x as f32)),
            P::PadFx(i, k) => self.with_pad(|p| {
                if let Some(e) = p.fx.get_mut(i as usize) {
                    e.params.insert(k.into(), x);
                }
            }),
            P::VLevel => self.with_voice(|v| v.level = Some(x as f32)),
            P::VPan => self.with_voice(|v| v.pan = Some(x as f32)),
            P::VAccent => self.with_voice(|v| v.accent = Some(x)),
            P::VOctave => self.with_voice(|v| v.octave = x.round() as i32),
            P::VDegree => self.with_voice(|v| v.degree = x.round() as i32),
            P::VFx(i, k) => self.with_voice(|v| {
                if let Some(e) = v.fx.get_mut(i as usize) {
                    e.params.insert(k.into(), x);
                }
            }),
            P::VMidi(i, k) => self.with_voice(|v| {
                if let Some(m) = v.midi.get_mut(i as usize) {
                    m.params.insert(k.into(), x);
                }
            }),
            P::Macro(i) => self.with_voice(|v| edit::turn_macro(v, i as usize, x)),
            P::MacroAmount(i, e) => self.with_voice(|v| {
                if let Some(e) = v.macros.get_mut(i as usize).and_then(|m| m.entries.get_mut(e as usize)) {
                    e.amount = x;
                }
            }),
            P::Bus(k) => {
                self.with_pattern(|p| {
                    p.fx.insert(k.into(), x);
                });
            }
            P::ClipGain | P::ClipOffset | P::ClipTempo | P::ClipPitch | P::FadeIn | P::FadeOut => {
                let Sel::Arr(i) = self.sel else { return };
                let Some(c) = self.arr.clips.get_mut(i) else { return };
                match (p, &mut c.audio) {
                    (P::ClipGain, _) => c.gain_db = x,
                    (P::ClipOffset, Some(a)) => a.offset = x,
                    (P::ClipTempo, Some(a)) => a.bpm = Some(x),
                    (P::ClipPitch, Some(a)) => a.semitones = x.round(),
                    (P::FadeIn, Some(a)) => a.fade_in = x,
                    (P::FadeOut, Some(a)) => a.fade_out = x,
                    _ => {}
                }
            }
            P::Level(t) => track(&mut self.arr, t, &mut |t| t.level = x as f32),
            P::Pan(t) => track(&mut self.arr, t, &mut |t| t.pan = x as f32),
            P::To(t, n) => track(&mut self.arr, t, &mut |t| {
                if let Some(s) = t.to.get_mut(n as usize) {
                    s.level = x;
                }
            }),
            P::Mod(t, m, k) => track(&mut self.arr, t, &mut |t| {
                if let Some(m) = t.mods.get_mut(m as usize) {
                    m.params.insert(k.into(), x);
                }
            }),
            P::ModTo(t, m, k) => track(&mut self.arr, t, &mut |t| {
                if let Some(to) = t.mods.get_mut(m as usize).and_then(|m| m.to.get_mut(k as usize)) {
                    to.amount = x;
                }
            }),
            P::SendReverb(t) | P::SendDelay(t) => {
                let Some(now) = self.arr.tracks.get(t as usize).map(|t| lite_studio_core::mix::effective_sends(&self.arr, t)) else { return };
                track(&mut self.arr, t, &mut |t| {
                    let s = t.sends.get_or_insert(now);
                    if matches!(p, P::SendReverb(_)) {
                        s.reverb = x;
                    } else {
                        s.delay = x;
                    }
                });
            }
            P::TrackFx(t, i, k) => track(&mut self.arr, t, &mut |t| {
                if let Some(e) = t.fx.get_mut(i as usize) {
                    e.params.insert(k.into(), x);
                }
            }),
            P::MasterFx(i, k) => {
                if let Some(e) = self.arr.master_fx.get_mut(i as usize) {
                    e.params.insert(k.into(), x);
                }
            }
            P::ReverbLevel => self.arr.returns.reverb_level = Some(x),
            P::DelayLevel => self.arr.returns.delay_level = Some(x),
            P::Reverb(k) => {
                // From the first turn on, the project has its own returns.
                if self.arr.returns.reverb.is_empty() {
                    self.arr.returns.reverb = lite_studio_core::strip::return_params(&self.arr).0;
                }
                self.arr.returns.reverb.insert(k.into(), x);
            }
            P::Delay(k) => {
                self.own_delay();
                self.arr.returns.delay.insert(k.into(), x);
            }
            P::Master => self.arr.master = x as f32,
            P::Main(k) => {
                self.arr.fx.insert(k.into(), x);
            }
            P::LaunchLevel(t) => {
                if let Some(t) = self.lch.tracks.get_mut(t as usize) {
                    t.level = x as f32;
                }
            }
            P::LaunchPan(t) => {
                if let Some(t) = self.lch.tracks.get_mut(t as usize) {
                    t.pan = x as f32;
                }
            }
            P::MySynth(k) => {
                self.my.synth.insert(k.into(), x);
            }
            P::MyMidi(i, k) => {
                if let Some(m) = self.my.midi.get_mut(i as usize) {
                    m.params.insert(k.into(), x);
                }
            }
            P::MyFx(i, k) => {
                if let Some(e) = self.my.fx.get_mut(i as usize) {
                    e.params.insert(k.into(), x);
                }
            }
            P::Dj(t, k) => self.set_dj(t, k, x as f32),
            P::KeysForce => self.piano.force = x,
            P::Patch(m, k) => {
                if let Some(m) = self.patch.modules.get_mut(m as usize) {
                    m.params.insert(k.into(), x);
                }
            }
        }
    }

    fn own_delay(&mut self) {
        if self.arr.returns.delay.is_empty() {
            self.arr.returns.delay = lite_studio_core::strip::return_params(&self.arr).1;
        }
    }

    /// A knob of the project (saved, played), rather than of an instrument
    /// being built.
    pub fn is_project(p: P) -> bool {
        !matches!(p, P::MySynth(_) | P::MyMidi(..) | P::MyFx(..) | P::Patch(..) | P::Dj(..) | P::KeysForce)
    }

    /* ── lists ── */

    /// The buses track `t` may go into, or be sent to where it is not yet.
    fn ways(&self, t: usize, send: bool) -> Vec<usize> {
        let sent = |id: &str| send && self.arr.tracks[t].to.iter().any(|s| s.bus == id);
        (0..self.arr.tracks.len()).filter(|b| route::may(&self.arr, t, *b) && !sent(&self.arr.tracks[*b].id)).collect()
    }

    /// The tracks an effect of track `t` may listen to.
    fn sides(&self, t: usize) -> Vec<usize> {
        (0..self.arr.tracks.len()).filter(|from| route::may_hear(&self.arr, t, *from)).collect()
    }

    /// The tempo found in the selected clip's file.
    pub fn file_bpm(&self) -> Option<f64> {
        self.infos.get(&self.audio_clip()?.audio.as_ref()?.src)?.as_ref().ok()?.bpm
    }

    pub fn modulator(&self, t: u8, m: u8) -> Option<&mods::Modulator> {
        self.arr.tracks.get(t as usize)?.mods.get(m as usize)
    }

    /// The knobs that what waits for one can take.
    pub fn takers(&self, t: usize) -> Vec<edit::Automatable> {
        let mut all = edit::automatable(&self.arr, t);
        if let Some(m) = self.link.and_then(|m| self.modulator(t as u8, m)) {
            all.retain(|a| m.may(&a.path));
        }
        all
    }

    /// A bus with a name of its own. Its place.
    pub fn new_bus(&mut self) -> Option<usize> {
        let word = t("lite.studio.bus.name");
        let name = (1..).map(|n: u32| format!("{word} {n}")).find(|x| self.arr.tracks.iter().all(|t| t.name != *x))?;
        edit::add_bus(&mut self.arr, &name)
    }

    pub fn options(&self, s: S) -> Vec<String> {
        let named = |l: Vec<usize>| l.into_iter().map(|i| self.arr.tracks[i].name.clone()).collect::<Vec<_>>();
        let new = || (self.arr.tracks.len() < lite_studio_core::engine::MAX_TRACKS).then(|| t("lite.studio.bus.new").to_string());
        let effects = || fx::EFFECT_KINDS.iter().map(|k| fx::label(k).to_string()).collect::<Vec<_>>();
        let midi = || voices::MIDI_FX_KINDS.iter().map(|k| crate::notes_fx::label(k)).collect::<Vec<_>>();
        match s {
            S::Grid => GRIDS.iter().map(|g| g.1.to_string()).collect(),
            S::Steps => STEPS.iter().map(|n| i18n::tp("plugin.studio.editor.steps", *n as i64, &[("count", &n.to_string())])).collect(),
            S::Tuning => TUNINGS.iter().map(|t| tuning_label(t)).collect(),
            S::Swing => SWINGS.iter().map(|(_, k)| i18n::tn("plugin.studio.swing", k).to_string()).collect(),
            S::Hits => (0..=self.pattern().map_or(16, |p| p.steps)).map(|n| n.to_string()).collect(),
            S::Rotation => (0..self.pattern().map_or(16, |p| p.steps)).map(|n| n.to_string()).collect(),
            // A plug-in is chosen in the browser; the one there is has its name.
            S::Kind => edit::KINDS.iter().copied().chain(self.voice().map(|v| v.kind.as_str()).filter(|k| plug::is(k))).map(|k| kind_label(k).to_string()).collect(),
            S::PadKind => self.pad_kinds().iter().map(|k| kind_label(k).to_string()).collect(),
            S::MyWave(_) => WAVES.iter().map(|w| i18n::tn("plugin.studio.wave", w).to_string()).collect(),
            S::Named(p) => self.spec(p).choices.iter().map(|c| c.to_string()).collect(),
            S::AddFx | S::AddMyFx | S::AddPadFx => effects(),
            // The last one opens the browser on them.
            S::AddTrackFx(_) | S::AddMasterFx => effects().into_iter().chain((!plug::effects().is_empty()).then(|| t("lite.studio.plugin.all").to_string())).collect(),
            S::MacroPath(..) => self.voice().map(|v| edit::voice_knobs(v).iter().map(knob_name).collect()).unwrap_or_default(),
            S::Lane(t, _) => edit::automatable(&self.arr, t as usize).iter().map(|a| target_name(&a.target)).collect(),
            S::Out(n) => std::iter::once(t("plugin.studio.mixer.mainName").to_string()).chain(named(self.ways(n as usize, false))).chain(new()).collect(),
            S::AddSend(n) => named(self.ways(n as usize, true)).into_iter().chain(new()).collect(),
            S::Side(n, _) => std::iter::once(t("lite.studio.bus.own").to_string()).chain(named(self.sides(n as usize))).collect(),
            S::ModSide(n, _) => std::iter::once(t("lite.studio.bus.own").to_string()).chain(named(self.sides(n as usize))).collect(),
            S::ModCount(..) => COUNTS.iter().map(|n| i18n::tp("plugin.studio.editor.steps", *n as i64, &[("count", &n.to_string())])).collect(),
            S::AddMod(_) => mods::KINDS.iter().map(|k| mod_label(k)).collect(),
            S::SongLength => self.songs.lengths().into_iter().map(crate::song::length_label).collect(),
            S::Connect(t) => self.takers(t as usize).iter().map(|a| target_name(&a.target)).collect(),
            S::GateRate(_) => GATES.iter().map(|g| g.1.to_string()).collect(),
            S::Quant => QUANTS.iter().map(|q| q.1.to_string()).collect(),
            S::RiserBars => RISERS.iter().map(|n| i18n::tf("lite.studio.dj.bars", &[("count", &n.to_string())])).collect(),
            S::DelaySync => SYNCS.iter().map(|(_, l)| l.to_string()).collect(),
            S::Loudness => TARGETS.iter().map(|n| if *n == 0 { t("plugin.studio.mixer.loudnessOff") } else { format!("\u{2212}{} LUFS", -n) }).collect(),
            S::MyFilter => ["lowpass", "highpass", "bandpass"].iter().map(|k| i18n::tn("plugin.studio.filter", k).to_string()).collect(),
            S::MyMidiKind(_) | S::AddMyMidi | S::AddMidi => midi(),
            S::Export => Format::here().iter().map(|f| f.label().to_string()).collect(),
            S::Arm(n) => std::iter::once(t("lite.studio.rec.off")).chain(self.inputs(n as usize).iter().map(|i| Studio::input_name(*i).to_string())).collect(),
        }
    }

    fn pad_kinds(&self) -> &'static [&'static str] {
        voices::DRUM_KINDS
    }

    pub fn chosen(&self, s: S) -> Option<usize> {
        let p = self.pattern();
        let near = |v: f64, of: &[(f64, &str)]| of.iter().position(|x| (x.0 - v).abs() < 0.01);
        match s {
            S::Grid => Some(self.grid_at),
            S::Steps => p.and_then(|p| STEPS.iter().position(|n| *n == p.steps)),
            S::Tuning => p.and_then(|p| TUNINGS.iter().position(|t| *t == p.tuning)),
            S::Swing => p.and_then(|p| near(p.swing, &SWINGS)),
            S::Hits => Some(self.fill.0 as usize),
            S::Rotation => Some(self.fill.1 as usize),
            S::Kind => self.voice().and_then(|v| edit::KINDS.iter().position(|k| *k == v.kind).or(plug::is(&v.kind).then_some(edit::KINDS.len()))),
            S::PadKind => self.voice().and_then(|v| v.pads.get(self.pad)).and_then(|p| self.pad_kinds().iter().position(|k| *k == p.kind)),
            S::Named(p) => Some(self.value(p).round().max(0.0) as usize),
            S::MacroPath(i, e) => {
                let v = self.voice()?;
                let path = &v.macros.get(i as usize)?.entries.get(e as usize)?.path;
                edit::voice_knobs(v).iter().position(|k| k.path == *path)
            }
            S::Lane(t, l) => {
                let path = self.arr.tracks.get(t as usize)?.automation.lanes.get(l as usize).map_or("track.level", |l| l.param.as_str());
                edit::automatable(&self.arr, t as usize).iter().position(|a| a.path == path)
            }
            S::Connect(_) | S::AddSend(_) | S::AddMod(_) => None,
            S::ModCount(n, m) => self.modulator(n, m).and_then(|m| COUNTS.iter().position(|c| *c == m.steps.len())),
            S::ModSide(n, m) => {
                let side = self.modulator(n, m)?.side.as_deref();
                Some(self.sides(n as usize).iter().position(|t| Some(self.arr.tracks[*t].id.as_str()) == side).map_or(0, |i| i + 1))
            }
            S::Out(n) => {
                let out = self.arr.tracks.get(n as usize)?.out.as_deref();
                Some(self.ways(n as usize, false).iter().position(|b| Some(self.arr.tracks[*b].id.as_str()) == out).map_or(0, |i| i + 1))
            }
            S::Side(n, i) => {
                let side = self.arr.tracks.get(n as usize)?.fx.get(i as usize)?.side.as_deref();
                Some(self.sides(n as usize).iter().position(|t| Some(self.arr.tracks[*t].id.as_str()) == side).map_or(0, |i| i + 1))
            }
            S::Export => Format::here().iter().position(|f| *f == self.format),
            S::Arm(n) => Some(self.armed().filter(|a| a.0 == n as usize).and_then(|a| self.inputs(a.0).iter().position(|i| *i == a.1)).map_or(0, |i| i + 1)),
            S::GateRate(t) => GATES.iter().position(|g| g.0 == self.dj_value(t, Dj::GateRate)),
            S::Quant => Some(self.quant),
            S::RiserBars => Some(self.riser_bars),
            S::DelaySync => {
                let d = lite_studio_core::strip::return_params(&self.arr).1;
                match (d.get("sync"), d.get("time")) {
                    (Some(s), _) => near(*s, &SYNCS),
                    (None, None) => Some(2),
                    _ => None,
                }
            }
            S::Loudness => {
                let v = self.arr.fx.get("loudness").copied().unwrap_or(0.0).round() as i32;
                TARGETS.iter().position(|t| *t == v)
            }
            S::MyWave(i) => self.my.synth.get(if i == 0 { "o1w" } else { "o2w" }).map(|v| *v as usize),
            S::SongLength => self.songs.lengths().iter().position(|s| *s == self.songs.seconds),
            S::MyFilter => self.my.synth.get("ftype").map(|v| *v as usize),
            S::MyMidiKind(i) => self.my.midi.get(i as usize).and_then(|m| voices::MIDI_FX_KINDS.iter().position(|k| *k == m.kind)),
            S::AddFx | S::AddTrackFx(_) | S::AddMasterFx | S::AddMyFx | S::AddMyMidi | S::AddMidi | S::AddPadFx => None,
        }
    }

    /// What a list button shows.
    pub fn select_label(&self, s: S) -> String {
        match s {
            S::AddFx | S::AddPadFx => return t("plugin.studio.device.addEffect"),
            S::AddTrackFx(_) | S::AddMasterFx => return t("plugin.studio.mixer.addInsert"),
            S::AddMyFx => return t("plugin.studio.synthme.addFx"),
            S::AddMyMidi | S::AddMidi => return t("plugin.studio.synthme.addMidiFx"),
            S::AddMod(_) => return t("lite.studio.mod.add"),
            S::AddSend(_) => return t("lite.studio.bus.send"),
            S::Out(_) => return format!("\u{2192} {}", self.chosen(s).and_then(|i| self.options(s).into_iter().nth(i)).unwrap_or_default()),
            S::Connect(_) => return t("lite.studio.parameter"),
            // Of these the value alone ("Off", "Note") would not say what it is of.
            S::Named(p @ (P::VMidi(_, k) | P::MyMidi(_, k))) if matches!(k, "restart" | "latch" | "snap" | "quantize") => {
                return format!("{}: {}", self.spec(p).label, self.chosen(s).and_then(|i| self.options(s).into_iter().nth(i)).unwrap_or_default());
            }
            _ => {}
        }
        let shown = self.chosen(s).and_then(|i| self.options(s).into_iter().nth(i));
        shown.unwrap_or_else(|| match s {
            S::DelaySync => format!("{} ms", number(lite_studio_core::strip::delay_ms(&lite_studio_core::strip::return_params(&self.arr).1, self.arr.bpm).round())),
            S::Steps => self.pattern().map_or(String::new(), |p| i18n::tp("plugin.studio.editor.steps", p.steps as i64, &[("count", &p.steps.to_string())])),
            S::Swing => self.pattern().map_or(String::new(), |p| number(p.swing)),
            S::Loudness => format!("{} LUFS", number(self.arr.fx.get("loudness").copied().unwrap_or(0.0))),
            S::Lane(..) | S::MacroPath(..) => "\u{2014}".into(),
            _ => String::new(),
        })
    }

    /// Chooses option `i`. False when the choice had no effect.
    pub fn choose(&mut self, s: S, i: usize) -> bool {
        let effect = |i: usize| fx::EFFECT_KINDS.get(i).map(|k| EffectConfig { kind: k.to_string(), params: fx::defaults(k), bypass: false, side: None, file: None, state: None });
        match s {
            S::Arm(n) => {
                let input = i.checked_sub(1).and_then(|i| self.inputs(n as usize).get(i)).copied();
                self.arm(n as usize, input);
                return false;
            }
            S::Export => {
                let Some(f) = Format::here().get(i).copied() else { return false };
                self.format = f;
                return false;
            }
            S::Grid => {
                self.grid_at = i.min(GRIDS.len() - 1);
                self.hover_cell = None;
                return false;
            }
            S::Steps => {
                let Some(n) = STEPS.get(i).copied() else { return false };
                self.with_pattern(|p| edit::set_steps(p, n));
            }
            S::Tuning => {
                let Some(t) = TUNINGS.get(i) else { return false };
                self.with_pattern(|p| p.tuning = t.to_string());
            }
            S::Swing => {
                let Some(v) = SWINGS.get(i) else { return false };
                self.with_pattern(|p| p.swing = v.0);
            }
            S::Hits => {
                self.fill.0 = i as u32;
                return false;
            }
            S::Rotation => {
                self.fill.1 = i as u32;
                return false;
            }
            S::Kind => {
                let Some(k) = edit::KINDS.get(i) else { return false };
                self.with_voice(|v| {
                    v.kind = k.to_string();
                    v.synth.clear();
                    if v.kind == "drumkit" && v.pads.is_empty() {
                        v.pads = lite_studio_core::engine::default_pads();
                    }
                });
                if *k == "grid" && self.voice().is_some_and(|v| v.grid.is_none()) {
                    let patch = self.patch.patch();
                    self.with_voice(|v| v.grid = Some(patch));
                }
            }
            S::PadKind => {
                let (pad, Some(k)) = (self.pad, self.pad_kinds().get(i)) else { return false };
                self.with_voice(|v| {
                    if let Some(p) = v.pads.get_mut(pad) {
                        p.kind = k.to_string();
                    }
                });
            }
            S::SongLength => {
                if let Some(s) = self.songs.lengths().get(i) {
                    self.songs.seconds = *s;
                }
                // Neither the project nor a builder changed.
                return false;
            }
            S::Named(p) => self.set_value(p, i as f64),
            S::AddFx => {
                let Some(e) = effect(i) else { return false };
                self.with_voice(|v| v.fx.push(e));
            }
            S::AddPadFx => {
                let Some(e) = effect(i) else { return false };
                self.with_pad(|p| p.fx.push(e));
            }
            S::AddMidi => {
                let Some(k) = voices::MIDI_FX_KINDS.get(i) else { return false };
                self.with_voice(|v| v.midi.push(MidiFxConfig { kind: k.to_string(), params: HashMap::new() }));
            }
            S::AddTrackFx(t) => {
                let (Some(e), Some(tr)) = (effect(i), self.arr.tracks.get_mut(t as usize)) else { return false };
                tr.fx.push(e);
                self.insert = Some((Owner::Track(t), tr.fx.len() as u8 - 1));
            }
            S::Out(n) => {
                let to = match i.checked_sub(1) {
                    None => None,
                    Some(i) => {
                        let Some(b) = self.ways(n as usize, false).get(i).copied().or_else(|| self.new_bus()) else { return false };
                        Some(self.arr.tracks[b].id.clone())
                    }
                };
                self.arr.tracks[n as usize].out = to;
            }
            S::AddSend(n) => {
                let Some(b) = self.ways(n as usize, true).get(i).copied().or_else(|| self.new_bus()) else { return false };
                let bus = self.arr.tracks[b].id.clone();
                self.arr.tracks[n as usize].to.push(BusSend { bus, level: 0.5, pre: false });
            }
            S::Side(n, slot) => {
                let from = i.checked_sub(1).and_then(|i| self.sides(n as usize).get(i).copied()).map(|t| self.arr.tracks[t].id.clone());
                let Some(e) = self.arr.tracks.get_mut(n as usize).and_then(|t| t.fx.get_mut(slot as usize)) else { return false };
                e.side = from;
            }
            S::ModSide(n, m) => {
                let from = i.checked_sub(1).and_then(|i| self.sides(n as usize).get(i).copied()).map(|t| self.arr.tracks[t].id.clone());
                let Some(m) = self.arr.tracks.get_mut(n as usize).and_then(|t| t.mods.get_mut(m as usize)) else { return false };
                m.side = from;
            }
            S::ModCount(n, m) => {
                let (Some(c), Some(m)) = (COUNTS.get(i), self.arr.tracks.get_mut(n as usize).and_then(|t| t.mods.get_mut(m as usize))) else { return false };
                // More steps go on with the ones there are.
                let had = m.steps.clone();
                m.steps = (0..*c).map(|i| if had.is_empty() { 0.0 } else { had[i % had.len()] }).collect();
            }
            S::AddMod(n) => {
                let (Some(k), Some(tr)) = (mods::KINDS.get(i), self.arr.tracks.get_mut(n as usize)) else { return false };
                tr.mods.push(mods::new(k));
                // It moves nothing yet: it waits for its knobs.
                (self.connect, self.link) = (Some(n as usize), Some(tr.mods.len() as u8 - 1));
            }
            S::AddMasterFx => {
                let Some(e) = effect(i) else { return false };
                self.arr.master_fx.push(e);
                self.insert = Some((Owner::Master, self.arr.master_fx.len() as u8 - 1));
            }
            S::AddMyFx => self.my.fx.extend(effect(i)),
            S::MacroPath(m, e) => {
                let Some(k) = self.voice().and_then(|v| edit::voice_knobs(v).into_iter().nth(i)) else { return false };
                self.with_voice(|v| {
                    let base = edit::knob_value(v, &k.path);
                    if let Some(e) = v.macros.get_mut(m as usize).and_then(|m| m.entries.get_mut(e as usize)) {
                        *e = lite_studio_core::engine::MacroAssignment { path: k.path.clone(), amount: 1.0, base: Some(base) };
                    }
                });
            }
            S::Lane(t, l) => {
                let Some(a) = edit::automatable(&self.arr, t as usize).into_iter().nth(i) else { return false };
                let lanes = &mut self.arr.tracks[t as usize].automation.lanes;
                match lanes.get_mut(l as usize) {
                    // Another parameter has another range: its points go too.
                    Some(lane) if lane.param != a.path => {
                        lane.param = a.path;
                        lane.points.clear();
                    }
                    Some(_) => return false,
                    None => lanes.push(lite_studio_core::engine::AutomationLane { param: a.path, ..Default::default() }),
                }
            }
            S::Connect(t) => {
                let Some(a) = self.takers(t as usize).into_iter().nth(i) else { return false };
                self.connect_to(t as usize, &a.path);
            }
            S::GateRate(t) => {
                if let Some(g) = GATES.get(i) {
                    self.set_dj(t, Dj::GateRate, g.0);
                }
                return false;
            }
            S::Quant => {
                if let Some(q) = QUANTS.get(i) {
                    self.quant = i;
                    self.player.set_quant(q.0);
                }
                return false;
            }
            S::RiserBars => {
                self.riser_bars = i.min(RISERS.len() - 1);
                return false;
            }
            S::DelaySync => {
                let Some(v) = SYNCS.get(i) else { return false };
                self.own_delay();
                self.arr.returns.delay.remove("time");
                self.arr.returns.delay.insert("sync".into(), v.0);
            }
            S::Loudness => match TARGETS.get(i) {
                Some(0) | None => {
                    self.arr.fx.remove("loudness");
                }
                Some(n) => {
                    self.arr.fx.insert("loudness".into(), *n as f64);
                }
            },
            S::MyWave(w) => {
                self.my.synth.insert(if w == 0 { "o1w" } else { "o2w" }.into(), i as f64);
            }
            S::MyFilter => {
                self.my.synth.insert("ftype".into(), i as f64);
            }
            S::MyMidiKind(m) => {
                if let (Some(m), Some(k)) = (self.my.midi.get_mut(m as usize), voices::MIDI_FX_KINDS.get(i)) {
                    *m = MidiFxConfig { kind: k.to_string(), params: HashMap::new() };
                }
            }
            S::AddMyMidi => {
                if let Some(k) = voices::MIDI_FX_KINDS.get(i) {
                    self.my.midi.push(MidiFxConfig { kind: k.to_string(), params: HashMap::new() });
                }
            }
        }
        true
    }

    /// A choice that changes the project, not a tool's setting.
    pub fn is_project_choice(s: S) -> bool {
        !matches!(s, S::Grid | S::Hits | S::Rotation | S::GateRate(_) | S::Quant | S::RiserBars | S::MyWave(_) | S::MyFilter | S::MyMidiKind(_) | S::AddMyMidi | S::AddMyFx) && !matches!(s, S::Named(p) if !Studio::is_project(p))
    }
}

fn knob_name(k: &edit::Knob) -> String {
    match k.fx {
        Some(i) => format!("FX{} {}", i + 1, k.label),
        None => k.label.to_string(),
    }
}

/// A modulator's name in the user's language.
pub fn mod_label(kind: &str) -> String {
    match kind {
        "steps" => t("lite.studio.mod.steps"),
        "envelope" => t("plugin.studio.synthme.envelope"),
        "follower" => t("lite.studio.mod.follower"),
        _ => mods::label(kind).into(),
    }
}

/// The parameter alone, without what it belongs to.
fn short_name(x: &edit::Target) -> String {
    use edit::Target as T;
    match x {
        T::Voice(_, p) | T::VoiceFx(_, _, p) | T::TrackFx(_, _, p) => p.to_string(),
        T::TrackLevel | T::VoiceLevel(_) => t("plugin.studio.param.level"),
        T::TrackPan | T::VoicePan(_) => t("plugin.studio.param.pan"),
        T::To(name) => name.clone(),
        _ => target_name(x),
    }
}

/// An automation target in the user's language.
pub fn target_name(x: &edit::Target) -> String {
    use edit::Target as T;
    match x {
        T::TrackLevel => t("plugin.studio.automation.trackLevel"),
        T::TrackPan => t("plugin.studio.automation.trackPan"),
        T::Voice(v, p) => format!("{v} {p}"),
        T::VoiceLevel(v) => i18n::tf("plugin.studio.automation.voiceLevel", &[("voice", v)]),
        T::VoicePan(v) => i18n::tf("plugin.studio.automation.voicePan", &[("voice", v)]),
        T::VoiceFx(v, n, p) => i18n::tf("plugin.studio.automation.voiceFxParam", &[("voice", v), ("n", &(n + 1).to_string()), ("param", p)]),
        T::SendReverb => t("plugin.studio.automation.sendReverb"),
        T::To(name) => format!("{} {name}", t("lite.studio.bus.send")),
        T::SendDelay => t("plugin.studio.automation.sendDelay"),
        T::TrackFx(n, f, p) => i18n::tf("plugin.studio.automation.trackFxParam", &[("n", &(n + 1).to_string()), ("fx", f), ("param", p)]),
        T::Master(p) => i18n::tf("plugin.studio.automation.masterParam", &[("param", p)]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_are_short() {
        assert_eq!([0.35, 2000.0, 1.0, -14.0, 362.46, 0.12345].map(number), ["0.35", "2000", "1", "-14", "362.5", "0.123"]);
    }

    #[test]
    fn tables_hold_their_rest_values() {
        for d in BUS.iter().chain(MY_SYNTH) {
            assert!((d.min..=d.max).contains(&d.default), "{}", d.key);
        }
    }
}
