//! The melodic voice engine: a polyphonic subtractive/FM synth.
//!
//! One [`Synth`] instance backs every pitched instrument kind (`bass`, `lead`,
//! `pad`, `strings`, `brass`, `organ`, `ep`, `bell`, `sub`, `pluck`,
//! `synthme`, `fm`). The *kind* only chooses default parameter values; the
//! DSP path is shared, so any instrument can grow into any other.
//!
//! Voice architecture (per note):
//!
//! ```text
//!  FM mod (sine) ┐
//!  Osc A (unison stack) ─┐
//!  Osc B (unison, ring)  ─┼─► stereo Filter (env + LFO + keytrack) ─► Amp (ADSR) ─► pan ─► L/R
//!  Sub sine               ─┤
//!  Noise                  ─┘
//! ```
//!
//! Professional details that matter for the sound:
//! * the filter has independent left/right state (stereo unison stays clean);
//! * stolen voices fade out over ~3 ms before the new note starts (no clicks);
//! * mono instruments (`poly = 1`) play legato with glide when notes overlap;
//! * the base cutoff and oscillator levels are smoothed, so automation and
//!   macros sweep continuously instead of stepping at control rate;
//! * analog drift is a slow, per-voice random walk of a few cents, not a fixed
//!   offset, and unison stacks get a real default detune.

use std::collections::HashMap;

use super::env::Adsr;
use super::filter::{Filter, FilterKind};
use super::lfo::{Lfo, LfoShape};
use super::osc::{Unison, Wave, RUN};
use super::simd::{exp2, sin4, sin_phase, warp4, F4};
use super::util::{cents_ratio, pan_gains, soft_clip, Rng, Smoother};
use super::BLOCK;

/// A note message delivered to an instrument, sample-accurate within a block.
#[derive(Debug, Clone, Copy)]
pub enum NoteKind {
    On { freq: f64, velocity: f64 },
    Off,
}

#[derive(Debug, Clone, Copy)]
pub struct NoteMsg {
    /// Sample offset relative to the start of the current block.
    pub at: usize,
    /// The pattern's note id (so On/Off pair up).
    pub id: u64,
    /// The percussion pad index for one-shot instruments (samplers, kits).
    pub pad: usize,
    pub kind: NoteKind,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum VoiceState {
    Idle,
    Active,
    Release,
}

/// Everything the synth needs, parsed once per parameter change.
#[derive(Clone)]
pub struct SynthParams {
    pub a_wave: Wave,
    pub a_level: f64,
    pub a_octave: f64,
    pub a_semi: f64,
    /// Total unison detune spread in cents.
    pub a_detune: f64,
    pub a_pw: f64,
    pub a_unison: usize,
    pub a_spread: f64,

    pub b_wave: Wave,
    pub b_level: f64,
    pub b_octave: f64,
    pub b_semi: f64,
    pub b_detune: f64,
    pub b_pw: f64,
    pub b_unison: usize,
    pub b_spread: f64,

    pub ring: f64,
    pub sub_level: f64,
    pub sub_octave: f64,
    pub noise_level: f64,

    pub fm_ratio: f64,
    pub fm_index: f64,
    pub fm_decay: f64,
    pub fm_self: bool,

    pub f_type: FilterKind,
    pub f_cutoff: f64,
    pub f_res: f64,
    pub f_drive: f64,
    pub f_poles: u8,
    pub f_env: f64,
    pub f_keytrack: f64,
    pub f_lfo: f64,

    pub attack: f64,
    pub decay: f64,
    pub sustain: f64,
    pub release: f64,
    pub env_shape: f64,

    pub f_attack: f64,
    pub f_decay: f64,
    pub f_sustain: f64,
    pub f_release: f64,

    pub lfo_rate: f64,
    pub lfo_wave: LfoShape,
    pub lfo_pitch: f64,
    pub lfo_cutoff: f64,
    pub lfo_amp: f64,
    pub lfo_pan: f64,

    pub glide: f64,
    pub vel_amp: f64,
    pub vel_filter: f64,
    pub poly: usize,
    pub pan_spread: f64,
    pub analog: f64,
    pub level: f64,
}

impl Default for SynthParams {
    fn default() -> Self {
        Self {
            a_wave: Wave::Saw,
            a_level: 0.7,
            a_octave: 0.0,
            a_semi: 0.0,
            a_detune: 0.0,
            a_pw: 0.5,
            a_unison: 1,
            a_spread: 0.5,
            b_wave: Wave::Square,
            b_level: 0.0,
            b_octave: 0.0,
            b_semi: 0.0,
            b_detune: 0.0,
            b_pw: 0.5,
            b_unison: 1,
            b_spread: 0.5,
            ring: 0.0,
            sub_level: 0.0,
            sub_octave: -1.0,
            noise_level: 0.0,
            fm_ratio: 2.0,
            fm_index: 0.0,
            fm_decay: 0.3,
            fm_self: false,
            f_type: FilterKind::LowPass,
            f_cutoff: 3000.0,
            f_res: 0.9,
            f_drive: 1.0,
            f_poles: 1,
            f_env: 0.0,
            f_keytrack: 0.35,
            f_lfo: 0.0,
            attack: 0.005,
            decay: 0.2,
            sustain: 0.7,
            release: 0.2,
            env_shape: 0.0,
            f_attack: 0.005,
            f_decay: 0.3,
            f_sustain: 0.4,
            f_release: 0.3,
            lfo_rate: 3.0,
            lfo_wave: LfoShape::Sine,
            lfo_pitch: 0.0,
            lfo_cutoff: 0.0,
            lfo_amp: 0.0,
            lfo_pan: 0.0,
            glide: 0.0,
            vel_amp: 0.7,
            vel_filter: 0.4,
            poly: 10,
            pan_spread: 0.0,
            analog: 0.15,
            level: 1.0,
        }
    }
}

fn g(map: &HashMap<String, f64>, keys: &[&str], default: f64) -> f64 {
    for k in keys {
        if let Some(v) = map.get(*k) {
            if v.is_finite() {
                return *v;
            }
        }
    }
    default
}

impl SynthParams {
    /// Parse the UI/JSON parameter map. `wave` is the legacy bass `wave` field.
    pub fn from_map(map: &HashMap<String, f64>, wave: Option<&str>, kind: &str) -> Self {
        let mut p = SynthParams::default();
        if let Some(w) = wave {
            p.a_wave = match w {
                "sine" => Wave::Sine,
                "triangle" | "tri" => Wave::Triangle,
                "square" => Wave::Square,
                "pulse" => Wave::Pulse,
                _ => Wave::Saw,
            };
            if matches!(kind, "bass" | "sub") && p.a_wave == Wave::Sine {
                p.a_level = 0.9;
            }
        }
        p.a_wave = Wave::from_index(g(map, &["o1w"], p.a_wave.index()));
        p.b_wave = Wave::from_index(g(map, &["o2w"], 3.0));
        p.a_level = g(map, &["a_level", "osc1_level"], p.a_level).clamp(0.0, 2.0);
        p.b_level = g(map, &["b_level", "osc2_level"], if map.contains_key("o2w") { 0.4 } else { p.b_level })
            .clamp(0.0, 2.0);
        p.a_octave = g(map, &["a_octave"], p.a_octave).clamp(-4.0, 4.0);
        p.b_octave = g(map, &["b_octave"], p.b_octave).clamp(-4.0, 4.0);
        p.a_semi = g(map, &["a_semi"], 0.0).clamp(-48.0, 48.0);
        p.b_semi = g(map, &["b_semi", "detune"], p.b_semi).clamp(-48.0, 48.0);
        p.a_pw = g(map, &["pw", "a_pw"], 0.5);
        p.b_pw = g(map, &["b_pw"], p.a_pw);
        p.a_unison = g(map, &["unison", "a_unison"], 1.0).round().clamp(1.0, 12.0) as usize;
        p.b_unison = g(map, &["b_unison"], 1.0).round().clamp(1.0, 12.0) as usize;
        p.a_spread = g(map, &["spread", "a_spread"], 0.5).clamp(0.0, 1.0);
        p.b_spread = g(map, &["b_spread"], p.a_spread).clamp(0.0, 1.0);
        // A unison stack without detune is just a static comb filter: give it
        // a musical default spread (~22 cents) unless the user set one.
        let uni_default = if p.a_unison > 1 { 22.0 } else { 0.0 };
        p.a_detune = g(map, &["uni_detune", "a_detune"], uni_default).clamp(0.0, 100.0);
        p.b_detune = g(map, &["b_detune"], if p.b_unison > 1 { p.a_detune.max(18.0) } else { 0.0 }).clamp(0.0, 100.0);
        p.ring = g(map, &["ring"], 0.0).clamp(0.0, 1.0);
        p.sub_level = g(map, &["sub", "sub_level"], 0.0).clamp(0.0, 1.5);
        p.sub_octave = g(map, &["sub_octave"], -1.0).clamp(-3.0, 0.0);
        p.noise_level = g(map, &["noise", "noise_level"], 0.0).clamp(0.0, 1.0);
        p.fm_ratio = g(map, &["fm_ratio"], 2.0).clamp(0.05, 32.0);
        p.fm_index = g(map, &["fm_index"], 0.0).clamp(0.0, 20.0);
        p.fm_decay = g(map, &["fm_decay"], 0.3).clamp(0.005, 10.0);
        p.fm_self = g(map, &["fm_self"], 0.0) > 0.5;
        p.f_type = FilterKind::from_index(g(map, &["ftype", "type"], 0.0));
        p.f_cutoff = g(map, &["cutoff"], 3000.0).clamp(20.0, 20000.0);
        p.f_res = g(map, &["res", "resonance"], 0.9).clamp(0.4, 24.0);
        p.f_drive = g(map, &["drive"], 1.0).clamp(0.05, 24.0);
        p.f_poles = g(map, &["poles"], 1.0).round().clamp(1.0, 2.0) as u8;
        p.f_env = g(map, &["fenv", "filter_env"], 0.0).clamp(-8.0, 8.0);
        p.f_keytrack = g(map, &["keytrack"], 0.35).clamp(-1.0, 2.0);
        p.f_lfo = g(map, &["lfo_depth", "lfo_cutoff"], 0.0).clamp(-8.0, 8.0);
        p.lfo_cutoff = p.f_lfo;
        p.attack = g(map, &["attack"], 0.005).clamp(0.0005, 20.0);
        p.decay = g(map, &["decay"], 0.2).clamp(0.001, 20.0);
        p.sustain = g(map, &["sustain"], 0.7).clamp(0.0, 1.0);
        p.release = g(map, &["release"], 0.2).clamp(0.002, 20.0);
        p.env_shape = g(map, &["env_shape", "curve"], 0.0).clamp(0.0, 1.0);
        p.f_attack = g(map, &["fattack"], p.attack).clamp(0.0005, 20.0);
        p.f_decay = g(map, &["fdecay"], p.decay).clamp(0.001, 20.0);
        p.f_sustain = g(map, &["fsustain"], p.sustain).clamp(0.0, 1.0);
        p.f_release = g(map, &["frelease"], p.release).clamp(0.002, 20.0);
        p.lfo_rate = g(map, &["lfo_rate"], 3.0).clamp(0.01, 60.0);
        p.lfo_wave = LfoShape::from_index(g(map, &["lfo_wave"], 0.0));
        p.lfo_pitch = g(map, &["lfo_pitch"], 0.0).clamp(-24.0, 24.0);
        p.lfo_amp = g(map, &["lfo_amp"], 0.0).clamp(0.0, 1.0);
        p.lfo_pan = g(map, &["lfo_pan"], 0.0).clamp(0.0, 1.0);
        p.glide = g(map, &["glide", "portamento"], 0.0).clamp(0.0, 2.0);
        p.vel_amp = g(map, &["vel_amp"], 0.7).clamp(0.0, 1.0);
        p.vel_filter = g(map, &["vel_filter"], 0.4).clamp(0.0, 1.0);
        p.poly = g(map, &["poly"], 10.0).round().clamp(1.0, MAX_POLY as f64) as usize;
        p.pan_spread = g(map, &["pan_spread"], 0.0).clamp(0.0, 1.0);
        p.analog = g(map, &["analog", "drift"], 0.15).clamp(0.0, 1.0);
        p.level = g(map, &["level"], 1.0).clamp(0.0, 2.0);
        p
    }
}

/// Notes at once, at the most.
const MAX_POLY: usize = 24;

/// Stolen voices fade out over this long before the new note starts.
const STEAL_FADE_S: f64 = 0.003;

/// One polyphonic voice.
struct SynthVoice {
    a: Unison,
    b: Unison,
    /// The sub and FM sines, as 32-bit phases.
    sub: u32,
    noise: Rng,
    fm: u32,
    fm_last: f64,
    /// The four-pole ladder; the other kinds run in `svf`, four lanes wide.
    filter: Filter,
    svf: [F4; 4],
    amp: Adsr,
    fenv: Adsr,
    fm_env: Adsr,
    freq: f64,
    target: f64,
    note: f64,
    velocity: f64,
    state: VoiceState,
    id: u64,
    order: u64,
    /// Random per-voice pan position in [-1, 1] (scaled by `pan_spread`).
    pan: f64,
    /// Slow random pitch drift (cents) and its target.
    drift: f64,
    drift_target: f64,
    drift_rng: Rng,
    drift_count: u32,
    /// Per-voice cutoff offset in octaves (analog component tolerance).
    cut_offset: f64,
    /// Steal fade: when `fade_step > 0` the voice is ramping down to start
    /// `pending`.
    fade: f64,
    fade_step: f64,
    pending: Option<(u64, f64, f64)>,
    /// Control-rate cache: pitch with drift/vibrato applied.
    cur_freq: f64,
}

impl SynthVoice {
    fn new(seed: u64, params: &SynthParams, sr: f64) -> Self {
        let mut rng = Rng::new(seed);
        let pan = rng.bipolar() as f64;
        let cut_offset = rng.bipolar() as f64 * 0.08;
        let mut v = Self {
            a: Unison::new(params.a_unison, params.a_wave, params.a_detune, params.a_spread, seed ^ 0xA1),
            b: Unison::new(params.b_unison, params.b_wave, params.b_detune, params.b_spread, seed ^ 0xB2),
            sub: 0,
            noise: Rng::new(seed ^ 0x0F),
            fm: 0,
            fm_last: 0.0,
            filter: Filter::new(params.f_type, params.f_cutoff, params.f_res),
            svf: [F4::splat(0.0); 4],
            amp: Adsr::new(params.attack, params.decay, params.sustain, params.release),
            fenv: Adsr::new(params.f_attack, params.f_decay, params.f_sustain, params.f_release),
            fm_env: Adsr::new(0.001, params.fm_decay, 0.0, 0.1),
            freq: 440.0,
            target: 440.0,
            note: 69.0,
            velocity: 1.0,
            state: VoiceState::Idle,
            id: 0,
            order: 0,
            pan,
            drift: 0.0,
            drift_target: 0.0,
            drift_rng: Rng::new(seed ^ 0xD71F),
            drift_count: 0,
            cut_offset,
            fade: 1.0,
            fade_step: 0.0,
            pending: None,
            cur_freq: 440.0,
        };
        v.set_sample_rate(sr);
        v.configure(params);
        v
    }

    fn set_sample_rate(&mut self, sr: f64) {
        self.filter.set_sample_rate(sr);
        self.amp.set_sample_rate(sr);
        self.fenv.set_sample_rate(sr);
        self.fm_env.set_sample_rate(sr);
    }

    fn configure(&mut self, p: &SynthParams) {
        self.filter.kind = p.f_type;
        self.filter.set_q(p.f_res);
        self.filter.set_drive(p.f_drive);
        self.filter.set_poles(p.f_poles);
        self.amp.set_times(p.attack, p.decay, p.sustain, p.release);
        self.amp.set_shape(p.env_shape);
        self.fenv.set_times(p.f_attack, p.f_decay, p.f_sustain, p.f_release);
        self.fenv.set_shape(p.env_shape);
        self.fm_env.set_times(0.001, p.fm_decay, 0.0, p.fm_decay.min(0.5));
        if self.a.count() != p.a_unison {
            self.a.rebuild(p.a_unison, p.a_wave, p.a_detune, p.a_spread);
        }
        if self.b.count() != p.b_unison {
            self.b.rebuild(p.b_unison, p.b_wave, p.b_detune, p.b_spread);
        }
        self.a.configure(p.a_detune, p.a_spread);
        self.b.configure(p.b_detune, p.b_spread);
        self.a.set_wave(p.a_wave);
        self.b.set_wave(p.b_wave);
        self.a.set_pulse_width(p.a_pw);
        self.b.set_pulse_width(p.b_pw);
    }

    /// Begin a note from silence (fresh oscillator phases and filter state).
    fn start(&mut self, id: u64, freq: f64, velocity: f64, order: u64) {
        self.id = id;
        self.order = order;
        self.freq = freq;
        self.target = freq;
        self.cur_freq = 0.0;
        self.note = 69.0 + 12.0 * (freq.max(1e-6) / 440.0).log2();
        self.velocity = velocity.clamp(0.05, 1.6);
        self.a.reset();
        self.b.reset();
        self.sub = 0;
        self.fm = 0;
        self.fm_last = 0.0;
        self.filter.reset();
        self.svf = [F4::splat(0.0); 4];
        self.amp.reset();
        self.fenv.reset();
        self.fm_env.reset();
        self.amp.gate_on();
        self.fenv.gate_on();
        self.fm_env.gate_on();
        self.state = VoiceState::Active;
        self.fade = 1.0;
        self.fade_step = 0.0;
    }
}

/// The instrument: a voice pool plus a global LFO and smoothed controls.
pub struct Synth {
    params: SynthParams,
    voices: Vec<SynthVoice>,
    lfo: Lfo,
    sr: f64,
    order: u64,
    base_seed: u64,
    /// Smoothed base cutoff in log2(Hz), so sweeps are exponential.
    cut_sm: Smoother,
    a_level_sm: Smoother,
    b_level_sm: Smoother,
    level_sm: Smoother,
    pub last_lfo: f32,
}

impl Synth {
    pub fn new(kind: &str, wave: Option<&str>, map: &HashMap<String, f64>, seed: u64, sr: f64) -> Self {
        let mut params = SynthParams::from_map(map, wave, kind);
        let default_poly = match kind {
            "bass" | "sub" => 1,
            "pad" | "strings" | "brass" => 12,
            _ => 10,
        };
        if !map.contains_key("poly") {
            params.poly = default_poly;
        }
        // Room for all there can be: `poly` may grow while playing, and the
        // audio thread never allocates (a voice has no memory of its own).
        let mut voices = Vec::with_capacity(MAX_POLY);
        voices.extend((0..params.poly).map(|i| SynthVoice::new(seed.wrapping_add(i as u64 * 2_654_435_761), &params, sr)));
        let mut synth = Self {
            lfo: Lfo::new(params.lfo_wave, seed ^ 0x10F0),
            cut_sm: Smoother::with_sr(params.f_cutoff.log2(), 0.004, sr),
            a_level_sm: Smoother::with_sr(params.a_level, 0.004, sr),
            b_level_sm: Smoother::with_sr(params.b_level, 0.004, sr),
            level_sm: Smoother::with_sr(params.level, 0.004, sr),
            params,
            voices,
            sr,
            order: 0,
            base_seed: seed,
            last_lfo: 0.0,
        };
        let mut m = map.clone();
        if !m.contains_key("poly") {
            m.insert("poly".into(), default_poly as f64);
        }
        synth.apply_map(&m, wave, kind);
        synth
    }

    /// Re-apply the parameter map (called whenever automation or the UI
    /// changes a synth parameter). Held notes keep sounding. Never allocates.
    pub fn apply_map(&mut self, map: &HashMap<String, f64>, wave: Option<&str>, kind: &str) {
        let params = SynthParams::from_map(map, wave, kind);
        let poly = params.poly;
        if poly > self.voices.len() {
            for i in self.voices.len()..poly {
                self.voices
                    .push(SynthVoice::new(self.base_seed.wrapping_add(i as u64 * 2_654_435_761), &params, self.sr));
            }
        } else if poly < self.voices.len() {
            // Drop idle voices first, then the oldest releasing ones.
            while self.voices.len() > poly {
                let idx = self
                    .voices
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, v)| match v.state {
                        VoiceState::Idle => (0, 0),
                        VoiceState::Release => (1, v.order),
                        VoiceState::Active => (2, v.order),
                    })
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                self.voices.remove(idx);
            }
        }
        for v in self.voices.iter_mut() {
            v.configure(&params);
        }
        if params.lfo_wave != self.params.lfo_wave {
            self.lfo.shape = params.lfo_wave;
        }
        self.cut_sm.aim(params.f_cutoff.log2());
        self.a_level_sm.aim(params.a_level);
        self.b_level_sm.aim(params.b_level);
        self.level_sm.aim(params.level);
        self.params = params;
    }

    pub fn params(&self) -> &SynthParams {
        &self.params
    }

    /// Number of voices currently producing sound.
    pub fn active_voices(&self) -> usize {
        self.voices.iter().filter(|v| v.state != VoiceState::Idle || v.pending.is_some()).count()
    }

    pub fn note_on(&mut self, id: u64, freq: f64, velocity: f64) {
        self.order += 1;
        let order = self.order;
        let glide = self.params.glide > 0.0;

        // Mono: legato glide into the held/releasing voice.
        if self.voices.len() == 1 {
            let v = &mut self.voices[0];
            if v.state == VoiceState::Idle && v.pending.is_none() {
                v.start(id, freq, velocity, order);
            } else if glide || v.state == VoiceState::Active {
                // Legato: keep phase and filter state, retarget the pitch and
                // re-open the envelopes from where they are (no click).
                v.id = id;
                v.order = order;
                v.target = freq;
                if !glide {
                    v.freq = freq;
                }
                v.note = 69.0 + 12.0 * (freq.max(1e-6) / 440.0).log2();
                v.velocity = velocity.clamp(0.05, 1.6);
                if v.state == VoiceState::Release || !glide {
                    v.amp.gate_on();
                    v.fenv.gate_on();
                    v.fm_env.gate_on();
                }
                v.state = VoiceState::Active;
            } else {
                v.pending = Some((id, freq, velocity));
                v.fade_step = 1.0 / (STEAL_FADE_S * self.sr).max(1.0);
            }
            return;
        }

        // Poly: an idle voice, else steal (releasing before active, oldest
        // first) with a short fade.
        let mut best: Option<(usize, (u8, u64))> = None;
        for (i, v) in self.voices.iter().enumerate() {
            let rank = if v.pending.is_some() {
                (3, v.order)
            } else {
                match v.state {
                    VoiceState::Idle => (0, 0),
                    VoiceState::Release => (1, v.order),
                    VoiceState::Active => (2, v.order),
                }
            };
            if best.map(|(_, b)| rank < b).unwrap_or(true) {
                best = Some((i, rank));
            }
        }
        let Some((i, _)) = best else { return };
        let v = &mut self.voices[i];
        if v.state == VoiceState::Idle && v.pending.is_none() {
            v.start(id, freq, velocity, order);
        } else {
            v.pending = Some((id, freq, velocity));
            v.order = order;
            v.fade_step = 1.0 / (STEAL_FADE_S * self.sr).max(1.0);
        }
    }

    pub fn note_off(&mut self, id: u64) {
        for v in self.voices.iter_mut() {
            if let Some((pid, _, _)) = v.pending {
                if pid == id {
                    // The note ended before the steal fade finished.
                    v.pending = None;
                    v.state = VoiceState::Release;
                    v.amp.gate_off();
                    continue;
                }
            }
            if v.id == id && v.state == VoiceState::Active {
                v.amp.gate_off();
                v.fenv.gate_off();
                v.fm_env.gate_off();
                v.state = VoiceState::Release;
            }
        }
    }

    pub fn all_off(&mut self) {
        for v in self.voices.iter_mut() {
            v.pending = None;
            v.amp.gate_off();
            v.fenv.gate_off();
            v.fm_env.gate_off();
            if v.state == VoiceState::Active {
                v.state = VoiceState::Release;
            }
        }
    }

    pub fn reset(&mut self) {
        for v in self.voices.iter_mut() {
            v.amp.reset();
            v.fenv.reset();
            v.fm_env.reset();
            v.filter.reset();
            v.svf = [F4::splat(0.0); 4];
            v.pending = None;
            v.state = VoiceState::Idle;
        }
        self.lfo.reset();
    }

    /// Re-derive every sample-rate-dependent coefficient.
    pub fn set_sample_rate(&mut self, sr: f64) {
        if (sr - self.sr).abs() < 1e-9 {
            return;
        }
        self.sr = sr;
        for v in self.voices.iter_mut() {
            v.set_sample_rate(sr);
        }
        self.cut_sm = Smoother::with_sr(self.params.f_cutoff.log2(), 0.004, sr);
        self.a_level_sm = Smoother::with_sr(self.params.a_level, 0.004, sr);
        self.b_level_sm = Smoother::with_sr(self.params.b_level, 0.004, sr);
        self.level_sm = Smoother::with_sr(self.params.level, 0.004, sr);
    }

    /// Render `frames` samples (at most [`BLOCK`], added into the stereo
    /// buses), applying the messages whose offsets fall inside this block.
    pub fn render(&mut self, out_l: &mut [f32], out_r: &mut [f32], msgs: &[NoteMsg], frames: usize, sr: f64) {
        self.set_sample_rate(sr);
        let mut mi = 0usize;
        let mut from = 0;
        while from < frames {
            while mi < msgs.len() && msgs[mi].at <= from {
                match msgs[mi].kind {
                    NoteKind::On { freq, velocity } => self.note_on(msgs[mi].id, freq, velocity),
                    NoteKind::Off => self.note_off(msgs[mi].id),
                }
                mi += 1;
            }
            // Up to the next message, voice by voice.
            let to = msgs.get(mi).map_or(frames, |m| m.at.min(frames)).min(from + BLOCK);
            self.stretch(from, to, out_l, out_r);
            from = to;
        }
    }

    /// Samples `from..to` of a block, with no note starting or ending.
    fn stretch(&mut self, from: usize, to: usize, out_l: &mut [f32], out_r: &mut [f32]) {
        let (p, sr) = (&self.params, self.sr);
        let mut c = Common { lfo: [0.0; BLOCK], cut: [0.0; BLOCK], a: [0.0; BLOCK], b: [0.0; BLOCK], level: [0.0; BLOCK] };
        for i in 0..to - from {
            c.lfo[i] = self.lfo.tick(p.lfo_rate, sr);
            c.cut[i] = self.cut_sm.next();
            c.a[i] = self.a_level_sm.next() as f32;
            c.b[i] = self.b_level_sm.next() as f32;
            c.level[i] = self.level_sm.next() as f32;
        }
        self.last_lfo = c.lfo[to - from - 1];
        let k = Rates::new(p, sr);
        for v in self.voices.iter_mut() {
            let mut i = from;
            while i < to {
                if v.state == VoiceState::Idle && v.pending.is_none() {
                    break;
                }
                // Control rate: every 8 samples of the block (0.18 ms), far
                // finer than any envelope or LFO.
                let mut n = (RUN - i % RUN).min(to - i);
                if v.fade_step > 0.0 {
                    // Steal fade → start the pending note at silence.
                    if v.fade - v.fade_step <= 0.0 {
                        if let Some((id, f, vel)) = v.pending.take() {
                            v.start(id, f, vel, v.order);
                        } else {
                            (v.fade, v.fade_step) = (1.0, 0.0);
                            v.state = VoiceState::Idle;
                            break;
                        }
                    } else {
                        n = n.min(((v.fade / v.fade_step).ceil() as usize).saturating_sub(1).max(1));
                    }
                }
                v.run(p, &k, &c, i - from, n, &mut out_l[i..i + n], &mut out_r[i..i + n]);
                i += n;
            }
        }
    }
}

/// What all voices share, sample by sample.
struct Common {
    lfo: [f32; BLOCK],
    cut: [f64; BLOCK],
    a: [f32; BLOCK],
    b: [f32; BLOCK],
    level: [f32; BLOCK],
}

/// Numbers worked out once a block.
struct Rates {
    sr: f64,
    nyquist: f64,
    glide: f64,
    a: f64,
    b: f64,
    sub: f64,
    drift_period: u32,
    drift: f64,
    drift_cents: f64,
    /// The state-variable filter's damping, and how its outputs mix: input,
    /// band, low.
    damp: F4,
    mix: [F4; 3],
    makeup: f32,
    /// Octaves: the sample rate, and the cutoff's range below it.
    octaves: f64,
    range: (f64, f64),
}

impl Rates {
    fn new(p: &SynthParams, sr: f64) -> Rates {
        // Two cascaded sections share the resonance (see `Filter`).
        let q = p.f_res.clamp(0.5, 24.0);
        let k = (1.0 / if p.f_poles >= 2 { 0.5 + (q - 0.5) * 0.6 } else { q }) as f32;
        let mix = match p.f_type {
            FilterKind::LowPass | FilterKind::Ladder => [0.0, 0.0, 1.0],
            FilterKind::HighPass => [1.0, -k, -1.0],
            FilterKind::BandPass => [0.0, k, 0.0],
            FilterKind::Notch => [1.0, -k, 0.0],
            FilterKind::Peak => [-1.0, k, 2.0],
        };
        let d = p.f_drive;
        Rates {
            sr,
            nyquist: sr * 0.49,
            glide: if p.glide > 0.0 { 1.0 - (-1.0 / (p.glide * 0.25 * sr)).exp() } else { 1.0 },
            a: exp2(p.a_semi / 12.0 + p.a_octave),
            b: exp2(p.b_semi / 12.0 + p.b_octave),
            sub: exp2(p.sub_octave),
            // Drift: a new random target every ~80 ms, glided toward.
            drift_period: (0.08 * sr) as u32,
            drift: 1.0 - (-1.0 / (0.12 * sr)).exp(),
            drift_cents: 6.0 * p.analog,
            damp: F4::splat(k),
            mix: mix.map(F4::splat),
            octaves: sr.log2(),
            range: (4.0 - sr.log2(), 0.49f64.log2()),
            makeup: if d > 1.0 { (1.0 / (1.0 + (d - 1.0) * 0.35).sqrt()) as f32 } else { 1.0 },
        }
    }
}

/// `f` on each group of four, up to `n`.
#[inline(always)]
fn fours(n: usize, mut f: impl FnMut(usize)) {
    for k in (0..n).step_by(4) {
        f(k);
    }
}

impl SynthVoice {
    /// `n` samples (at most [`RUN`]) at one pitch, added to `out`. `at`:
    /// their place in `c`.
    #[allow(clippy::too_many_arguments)]
    fn run(&mut self, p: &SynthParams, k: &Rates, c: &Common, at: usize, n: usize, out_l: &mut [f32], out_r: &mut [f32]) {
        // Envelopes, up to where the note ends.
        let (mut amp, mut fenv, mut fme) = ([0.0f64; RUN], [0.0f64; RUN], [0.0f32; RUN]);
        let mut len = n;
        for (i, a) in amp[..n].iter_mut().enumerate() {
            *a = self.amp.tick();
            if !self.amp.is_active() {
                len = i;
                break;
            }
        }
        let fm = p.fm_index > 0.0;
        for i in 0..len {
            fenv[i] = self.fenv.tick();
            if fm {
                fme[i] = self.fm_env.tick() as f32;
            }
        }
        let lfo = c.lfo[at] as f64;
        // Glide, analog drift (a slow random walk of a few cents), vibrato.
        self.freq += (self.target - self.freq) * k.glide;
        let freq = self.freq;
        for _ in 1..len {
            if self.freq == self.target {
                break;
            }
            self.freq += (self.target - self.freq) * k.glide;
        }
        if k.drift_cents > 0.0 {
            self.drift_count += n as u32;
            if self.drift_count >= k.drift_period {
                self.drift_count = 0;
                self.drift_target = self.drift_rng.bipolar() as f64 * k.drift_cents;
            }
            self.drift += (self.drift_target - self.drift) * k.drift * n as f64;
        }
        let f = freq * cents_ratio(self.drift + lfo * p.lfo_pitch * 100.0);

        // Oscillators.
        let (mut l, mut r) = ([0.0f32; RUN], [0.0f32; RUN]);
        let mut pm = [0u32; RUN];
        if fm {
            let step = ((f * p.fm_ratio / k.sr).min(0.5) * 4_294_967_296.0) as u32;
            // Index is the peak phase deviation in radians.
            let deep = (p.fm_index / std::f64::consts::TAU) as f32;
            for i in 0..len {
                let back = if p.fm_self { turns(self.fm_last as f32 * 0.35) } else { 0 };
                let m = sin_phase(self.fm.wrapping_add(back));
                self.fm = self.fm.wrapping_add(step);
                self.fm_last = m as f64;
                pm[i] = turns(m * deep * fme[i]);
            }
        }
        self.a.run(f * k.a, k.sr, fm.then_some(&pm), len, &mut l, &mut r);
        let (mut la, mut lb) = ([0.0f32; RUN], [0.0f32; RUN]);
        la[..len].copy_from_slice(&c.a[at..at + len]);
        lb[..len].copy_from_slice(&c.b[at..at + len]);
        let two = lb[..len].iter().any(|b| *b > 0.0) || p.ring > 0.0;
        let (mut bl, mut br) = ([0.0f32; RUN], [0.0f32; RUN]);
        if two {
            self.b.run(f * k.b, k.sr, None, len, &mut bl, &mut br);
        }
        let (dry, ring) = (F4::splat(1.0 - p.ring as f32), F4::splat(p.ring as f32 * 1.5));
        fours(len, |i| {
            let (a, b) = (F4::load(&la[i..]), F4::load(&lb[i..]));
            for (x, y) in [(&mut l, &bl), (&mut r, &br)] {
                let mut s = F4::load(&x[i..]) * a;
                if two {
                    let y = F4::load(&y[i..]);
                    if p.ring > 0.0 {
                        s = s * dry + s * y * ring;
                    }
                    s = s + y * b;
                }
                s.store(&mut x[i..]);
            }
        });
        if p.sub_level > 0.0 {
            let step = ((f * k.sub / k.sr).min(0.5) * 4_294_967_296.0) as u32;
            let g = F4::splat(p.sub_level as f32);
            fours(len, |i| {
                let s = sin4(std::array::from_fn(|j| self.sub.wrapping_add(step.wrapping_mul((i + j) as u32)))) * g;
                (F4::load(&l[i..]) + s).store(&mut l[i..]);
                (F4::load(&r[i..]) + s).store(&mut r[i..]);
            });
            self.sub = self.sub.wrapping_add(step.wrapping_mul(len as u32));
        }
        if p.noise_level > 0.0 {
            for i in 0..len {
                let x = self.noise.bipolar() * p.noise_level as f32 * 0.5;
                l[i] += x;
                r[i] += x;
            }
        }

        // Filter: base (smoothed, log2) + env + LFO + key tracking.
        let still = (self.note - 60.0) / 12.0 * p.f_keytrack + self.cut_offset * p.analog;
        let deep = p.f_env * (1.0 - p.vel_filter + p.vel_filter * self.velocity.min(1.0));
        let oct = |i: usize| c.cut[at + i] + fenv[i] * deep + still + c.lfo[at + i] as f64 * p.lfo_cutoff;
        // A quick attack is followed sample by sample, the rest at control rate.
        let fine = p.f_attack < 0.01;
        if p.f_type == FilterKind::Ladder {
            for i in 0..len {
                if fine || i == 0 {
                    self.filter.set_cutoff(exp2(oct(i)).clamp(16.0, k.nyquist));
                }
                (l[i], r[i]) = self.filter.tick_stereo(l[i], r[i]);
            }
        } else {
            self.filtered(p, k, fine, len, oct, &mut l, &mut r);
        }

        // Velocity → amp (square law, as in commercial instruments).
        let vel = self.velocity.min(1.25);
        let vel_gain = (1.0 - p.vel_amp + p.vel_amp * vel * vel) * 0.5;
        let mut g = [0.0f32; RUN];
        for i in 0..len {
            if self.fade_step > 0.0 {
                self.fade -= self.fade_step;
            }
            let trem = if p.lfo_amp > 0.0 { (1.0 - p.lfo_amp * 0.5 + c.lfo[at + i] as f64 * p.lfo_amp * 0.5).max(0.0) } else { 1.0 };
            g[i] = (amp[i] * vel_gain * trem * self.fade) as f32 * c.level[at + i];
        }
        let pan = self.pan * p.pan_spread;
        let (gl, gr) = if pan == 0.0 { (1.0, 1.0) } else { pan_gains(pan) };
        for i in 0..len {
            let (gl, gr) = if p.lfo_pan > 0.0 { pan_gains(pan + c.lfo[at + i] as f64 * p.lfo_pan) } else { (gl, gr) };
            out_l[i] += l[i] * g[i] * gl;
            out_r[i] += r[i] * g[i] * gr;
        }
        if len < n {
            self.state = VoiceState::Idle;
        }
    }

    /// The state-variable filter with its drive, both sides at once.
    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn filtered(&mut self, p: &SynthParams, k: &Rates, fine: bool, n: usize, oct: impl Fn(usize) -> f64, l: &mut [f32; RUN], r: &mut [f32; RUN]) {
        // The warped cutoff (tan πf/sr) of every sample.
        let mut g = [0.0f32; RUN];
        let at = |i: usize| (oct(i) - k.octaves).clamp(k.range.0, k.range.1) as f32;
        if fine {
            fours(n, |i| {
                let x = F4::new(std::array::from_fn(|j| if i + j < n { at(i + j) } else { 0.0 - 4.0 }));
                warp4(x).store(&mut g[i..]);
            });
        } else {
            g = [warp4(F4::splat(at(0))).array()[0]; RUN];
        }
        // Drive, without changing the loudness.
        if p.f_drive > 1.0001 {
            let d = p.f_drive as f32;
            for x in l[..n].iter_mut().chain(r[..n].iter_mut()) {
                *x = soft_clip(*x * d) * k.makeup;
            }
        } else if p.f_drive < 0.9999 {
            let d = p.f_drive as f32;
            l[..n].iter_mut().chain(r[..n].iter_mut()).for_each(|x| *x *= d);
        }
        let one = F4::splat(1.0);
        let two = F4::splat(2.0);
        let [mut s1, mut s2, mut t1, mut t2] = self.svf;
        let mut a = (one, one, one);
        for i in 0..n {
            if fine || i == 0 {
                let w = F4::splat(g[i]);
                let a1 = one / (one + w * (w + k.damp));
                a = (a1, w * a1, w * w * a1);
            }
            let tick = |x: F4, s1: &mut F4, s2: &mut F4| {
                let v3 = x - *s2;
                let v1 = a.0 * *s1 + a.1 * v3;
                let v2 = *s2 + a.1 * *s1 + a.2 * v3;
                *s1 = two * v1 - *s1;
                *s2 = two * v2 - *s2;
                k.mix[0] * x + k.mix[1] * v1 + k.mix[2] * v2
            };
            let x = F4::new([l[i], r[i], 0.0, 0.0]);
            let mut y = tick(x, &mut s1, &mut s2);
            if p.f_poles >= 2 {
                y = tick(y, &mut t1, &mut t2);
            }
            let y = y.array();
            (l[i], r[i]) = (y[0], y[1]);
        }
        self.svf = [s1, s2, t1, t2];
    }
}

/// A phase offset in cycles as part of a 32-bit turn.
#[inline(always)]
fn turns(x: f32) -> u32 {
    (x as f64 * 4_294_967_296.0) as i64 as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(kind: &str, map: HashMap<String, f64>, notes: &[(usize, usize, f64)], frames: usize) -> (Vec<f32>, Vec<f32>) {
        let sr = 44_100.0;
        let mut s = Synth::new(kind, None, &map, 7, sr);
        let mut l = vec![0.0f32; frames];
        let mut r = vec![0.0f32; frames];
        let block = 64;
        let mut start = 0;
        let mut id = 0u64;
        let mut evs: Vec<(usize, NoteMsg)> = Vec::new();
        for (on, off, f) in notes {
            id += 1;
            evs.push((*on, NoteMsg { at: 0, id, pad: 0, kind: NoteKind::On { freq: *f, velocity: 0.9 } }));
            evs.push((*off, NoteMsg { at: 0, id, pad: 0, kind: NoteKind::Off }));
        }
        evs.sort_by_key(|e| e.0);
        while start < frames {
            let n = block.min(frames - start);
            let msgs: Vec<NoteMsg> = evs
                .iter()
                .filter(|(at, _)| *at >= start && *at < start + n)
                .map(|(at, m)| NoteMsg { at: at - start, ..*m })
                .collect();
            s.render(&mut l[start..start + n], &mut r[start..start + n], &msgs, n, sr);
            start += n;
        }
        (l, r)
    }

    #[test]
    fn silence_without_notes_is_exact_zero() {
        let (l, r) = render("pad", HashMap::new(), &[], 44_100);
        assert!(l.iter().chain(r.iter()).all(|x| *x == 0.0));
    }

    #[test]
    fn voices_finish_and_return_to_exact_silence() {
        let (l, _) = render("lead", HashMap::new(), &[(0, 4410, 440.0)], 44_100 * 2);
        assert!(l[..4410].iter().any(|x| x.abs() > 0.05));
        assert!(l[44_100..].iter().all(|x| *x == 0.0), "tail never reached silence");
    }

    #[test]
    fn chord_stays_in_range_and_stereo_is_clean() {
        let mut m = HashMap::new();
        m.insert("unison".into(), 5.0);
        m.insert("spread".into(), 1.0);
        let notes = [(0, 30_000, 220.0), (0, 30_000, 277.18), (0, 30_000, 329.63)];
        let (l, r) = render("pad", m, &notes, 44_100);
        let peak = l.iter().chain(r.iter()).fold(0.0f32, |a, x| a.max(x.abs()));
        assert!(peak > 0.05 && peak < 1.5, "peak {peak}");
        // Sample-to-sample differences of a 1.2 kHz-filtered pad are small;
        // the old shared-state filter produced Nyquist-rate jumps.
        let max_jump = l.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
        assert!(max_jump < 0.2, "jumpy output: {max_jump}");
    }

    #[test]
    fn stealing_does_not_click() {
        let mut m = HashMap::new();
        m.insert("poly".into(), 1.0);
        m.insert("sustain".into(), 1.0);
        m.insert("o1w".into(), 0.0);
        m.insert("cutoff".into(), 20000.0);
        let notes = [(0, 20_000, 220.0), (10_000, 30_000, 330.0)];
        let (l, _) = render("lead", m, &notes, 32_000);
        let max_jump = l.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
        assert!(max_jump < 0.1, "click on retrigger: {max_jump}");
    }
}
