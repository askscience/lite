//! How much is rendered ahead, decided by what playback really costs.
//!
//! Every clip has an estimated cost, a share of one core: from a table
//! ([`clip_units`]) until it was rendered once, then as measured. The audio
//! thread says how busy it is; the ratio between that and what was expected
//! corrects every estimate, so a processor slowed by heat or a battery is
//! seen like a slow one. Where the song, all played live, would ask for more
//! than [`BUSY`], the clips that cost most are rendered ahead ([`crate::stem`])
//! until the rest fits in [`GOAL`]. Below [`CALM`] nothing more is. The
//! machine's class only gives the guess before the first measure.
//!
//! What was rendered is played even when it is no longer needed: it costs
//! nothing, and playback does not change its mind back and forth.

use crate::engine::{plan_voice, Arrangement, EffectConfig, TrackConfig};
use crate::voices;

/// Above this share of a core live playback starts to be rendered ahead.
pub const BUSY: f64 = 0.55;
/// And until it would cost less than this.
pub const CALM: f64 = 0.38;
/// What is left to play live while rendering ahead.
pub const GOAL: f64 = 0.45;
/// Live synthesis may go up to here for a clip being edited.
pub const FULL: f64 = 0.8;

/* ── the table ──────────────────────────────────────────────── */

/// Shares of a core of the reference machine (an Atom N2600), measured with
/// examples/studio-bench.
fn effect_units(kind: &str) -> f64 {
    match kind {
        "distortion" => 0.30,
        k if crate::plug::is(k) => 0.30,
        "reverb" => 0.25,
        "convolution" => 0.35,
        "chorus" => 0.09,
        "delay" | "phaser" => 0.06,
        _ => 0.03,
    }
}

pub fn chain_units(fx: &[EffectConfig]) -> f64 {
    fx.iter().filter(|e| !e.bypass).map(|e| effect_units(&e.kind)).sum()
}

/// A pattern's voices and their effects.
pub fn clip_units(p: &TrackConfig, bpm: f64) -> f64 {
    let steps = p.steps.clamp(4, 64);
    let secs = steps as f64 / 4.0 * 60.0 / bpm.max(1.0);
    let voice = |v: &crate::engine::VoiceConfig| {
        let own = if crate::plug::is(&v.kind) {
            0.35
        } else if v.kind == "sample" {
            0.10
        } else if voices::is_melodic(&v.kind) && !voices::needs_soundfont(&v.kind) {
            let s = crate::engine::voice_params(v);
            let get = |k: &str, d: f64| s.get(k).copied().unwrap_or(d);
            let notes = plan_voice(v, steps, &p.tuning);
            let sounding: f64 = notes.iter().map(|n| (n.end - n.start) * 60.0 / bpm.max(1.0) + get("release", 0.2)).sum();
            let poly = (sounding / secs * 1.2).clamp(1.0, get("poly", 10.0).max(1.0));
            let oscs = get("unison", 1.0) + if get("b_level", 0.0) > 0.0 { get("b_unison", 1.0) } else { 0.0 };
            0.02 + poly * (0.045 + 0.012 * oscs)
        } else {
            match v.kind.as_str() {
                "grid" => 0.15,
                "sampler" | "sfkit" => 0.10,
                _ => 0.07,
            }
        };
        own + chain_units(&v.fx) + v.pads.iter().map(|p| chain_units(&p.fx)).sum::<f64>()
    };
    p.voices.iter().map(voice).sum()
}

/// The desk: strips with their inserts, returns, master.
pub fn desk_units(a: &Arrangement) -> f64 {
    let sends = a.tracks.iter().map(|t| crate::mix::effective_sends(a, t)).fold((0.0f64, 0.0f64), |m, s| (m.0.max(s.reverb), m.1.max(s.delay)));
    let lane = |k: &str| a.tracks.iter().any(|t| t.automation.lanes.iter().any(|l| l.param == k && l.moves()));
    0.03 + 0.015 * a.tracks.len() as f64
        + a.tracks.iter().map(|t| chain_units(&t.fx)).sum::<f64>()
        + chain_units(&a.master_fx)
        + if sends.0 > 0.0 || lane("send.reverb") { 0.25 } else { 0.0 }
        + if sends.1 > 0.0 || lane("send.delay") { 0.06 } else { 0.0 }
}

/// The part of a processor a new thread may expect now: with more threads
/// ready to run than processors, they share.
pub fn free_share() -> f64 {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    // "0.20 0.18 0.12 3/80 11206": three are ready to run, this one too.
    let ready = std::fs::read_to_string("/proc/loadavg").ok().and_then(|s| s.split_whitespace().nth(3)?.split('/').next()?.parse::<f64>().ok()).unwrap_or(1.0);
    (cores / ready.max(1.0)).clamp(0.1, 1.0)
}

/* ── the measure ────────────────────────────────────────────── */

/// What this machine has shown so far.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gauge {
    /// This machine's time for one unit of the table.
    pub speed: f64,
    /// Measured load over expected load.
    pub fix: f64,
    /// Rendering ahead.
    pub on: bool,
    /// Recordings the speed was measured on.
    seen: u32,
}

impl Gauge {
    /// `speed`: the guess before anything was measured (1: as slow as the
    /// reference netbook).
    pub fn new(speed: f64) -> Gauge {
        Gauge { speed, fix: 1.0, on: false, seen: 0 }
    }

    /// A stem took `cost` of a core and the table said `units`.
    pub fn rendered(&mut self, units: f64, cost: f64) {
        if units > 0.0 && cost > 0.0 {
            let was = self.speed;
            // The first ones replace the guess, then it drifts.
            self.seen += 1;
            self.speed += (cost / units - was) * (1.0 / self.seen as f64).max(0.2);
            // What playback showed of the old estimate still holds.
            self.fix *= was / self.speed;
        }
    }

    /// Playback was measured at `load` for `secs` seconds; `expected` is what
    /// the estimates said for it.
    pub fn played(&mut self, expected: f64, load: f64, secs: f64) {
        if expected > 1e-6 && load > 0.0 {
            let a = 1.0 - (-secs / 1.5).exp();
            self.fix = (self.fix + (load / expected - self.fix) * a).clamp(1e-3, 1e4);
        }
    }

    /// The sound stopped for a moment while `expected` was thought to fit:
    /// whatever was measured was too little.
    pub fn underrun(&mut self, expected: f64) {
        if expected * self.fix < 1.0 {
            self.fix *= 1.3;
        }
    }

    /// Whether to render ahead a song that costs `peak` (by the estimates)
    /// where it is thickest.
    pub fn decide(&mut self, peak: f64) -> bool {
        let load = peak * self.fix;
        if load > BUSY {
            self.on = true;
        } else if load < CALM {
            self.on = false;
        }
        self.on
    }
}

/* ── the choice ─────────────────────────────────────────────── */

/// A clip on the timeline, in seconds, and what it costs played live.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub from: f64,
    pub to: f64,
    pub cost: f64,
    /// Already a recording.
    pub kept: bool,
}

/// The cost of what sounds at once, at its most, without the clips in `out`.
pub fn thickest(spans: &[Span], out: impl Fn(usize) -> bool) -> f64 {
    spans.iter().map(|at| spans.iter().enumerate().filter(|(i, s)| !out(*i) && s.from <= at.from && at.from < s.to).map(|(_, s)| s.cost).sum::<f64>()).fold(0.0, f64::max)
}

/// The clips to render ahead so that the others, and the desk, fit in
/// `goal`: at every place the dearest first.
pub fn choose(spans: &[Span], desk: f64, goal: f64) -> Vec<bool> {
    let mut out: Vec<bool> = spans.iter().map(|s| s.kept).collect();
    for at in spans {
        let mut here: Vec<usize> = (0..spans.len()).filter(|&i| !out[i] && spans[i].from <= at.from && at.from < spans[i].to).collect();
        let mut sum = desk + here.iter().map(|&i| spans[i].cost).sum::<f64>();
        here.sort_by(|a, b| spans[*a].cost.total_cmp(&spans[*b].cost));
        while sum > goal {
            let Some(i) = here.pop() else { break };
            sum -= spans[i].cost;
            out[i] = true;
        }
    }
    out
}

/// Work left for a recording: seconds of sound to render, what a second
/// costs, and when playback reaches the first of them.
#[derive(Clone, Copy, Debug)]
pub struct Due {
    pub left: f64,
    pub cost: f64,
    pub at: f64,
}

/// Whether threads worth `power` cores finish everything before playback
/// gets to it, with a second to spare.
pub fn in_time(work: &[Due], power: f64) -> bool {
    let mut w: Vec<&Due> = work.iter().filter(|w| w.left > 0.0).collect();
    w.sort_by(|a, b| a.at.total_cmp(&b.at));
    // One thread renders one recording: it must also keep ahead by itself.
    if w.iter().any(|d| d.at < 1.5 || d.left * d.cost * 1.15 > d.at + d.left - 0.3) {
        return false;
    }
    // At any moment what was due by then is done.
    let ends: Vec<f64> = w.iter().flat_map(|d| [d.at, d.at + d.left]).collect();
    ends.iter().all(|t| {
        let need: f64 = w.iter().map(|d| (t - d.at).clamp(0.0, d.left) * d.cost).sum();
        need <= (t - 1.0).max(0.0) * power || need == 0.0
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span(from: f64, to: f64, cost: f64) -> Span {
        Span { from, to, cost, kept: false }
    }

    #[test]
    fn a_machine_with_headroom_renders_nothing_ahead() {
        // A wrong first guess is put right by the first seconds played.
        let mut g = Gauge::new(1.0);
        assert!(g.decide(1.5), "the guess for a slow machine");
        for _ in 0..80 {
            g.played(1.5, 0.12, 0.1);
        }
        assert!(!g.decide(1.5), "{g:?}");
        // And a fast machine that is not fast enough for this song.
        let mut g = Gauge::new(0.1);
        assert!(!g.decide(0.3));
        for _ in 0..30 {
            g.played(0.3, 0.7, 0.1);
        }
        assert!(g.decide(0.3), "{g:?}");
    }

    #[test]
    fn it_does_not_flap() {
        let mut g = Gauge::new(0.1);
        // The load swings around each threshold, as music does.
        let mut changes = 0;
        for i in 0..2000 {
            let load = 0.50 + 0.09 * (i as f64 * 0.7).sin();
            let was = g.on;
            g.played(0.5, load, 0.1);
            g.decide(0.5);
            changes += (g.on != was) as u32;
        }
        assert!(changes <= 1, "{changes} changes");
        g.on = true;
        for i in 0..2000 {
            g.played(0.5, 0.45 + 0.09 * (i as f64 * 0.7).sin(), 0.1);
            assert!(g.decide(0.5), "between the thresholds it stays as it was");
        }
    }

    #[test]
    fn a_processor_that_slows_down_is_noticed() {
        let mut g = Gauge::new(0.1);
        for _ in 0..50 {
            g.played(0.2, 0.2, 0.1);
        }
        assert!(!g.decide(0.2));
        // Heat: everything takes four times as long.
        let mut secs = 0.0;
        while !g.decide(0.2) {
            g.played(0.2, 0.8, 0.1);
            secs += 0.1;
            assert!(secs < 3.0);
        }
        // Underruns count even when the load looks fine.
        let mut g = Gauge::new(0.1);
        for _ in 0..4 {
            g.underrun(0.3);
        }
        assert!(g.decide(0.3));
        for _ in 0..100 {
            g.underrun(0.3);
        }
        assert!(g.fix < 5.0, "what is known to be too much is not made more");
    }

    #[test]
    fn the_dearest_go_first_and_only_as_many_as_needed() {
        let s = [span(0.0, 8.0, 0.1), span(0.0, 8.0, 0.6), span(0.0, 8.0, 0.15), span(8.0, 16.0, 0.2)];
        assert_eq!(choose(&s, 0.1, 0.45), [false, true, false, false]);
        assert_eq!(choose(&s, 0.1, 0.31), [false, true, true, false]);
        assert_eq!(choose(&s, 0.0, 2.0), [false; 4]);
        assert!((thickest(&s, |_| false) - 0.85).abs() < 1e-9);
        // One that is a recording already is free.
        let mut k = s;
        k[1].kept = true;
        assert_eq!(choose(&k, 0.1, 0.45), [false, true, false, false]);
    }

    #[test]
    fn playback_waits_until_rendering_can_keep_ahead() {
        let d = |left, cost, at| Due { left, cost, at };
        assert!(in_time(&[], 1.0));
        // Faster than the music, with a head start.
        assert!(in_time(&[d(20.0, 0.5, 2.0)], 1.0));
        assert!(!in_time(&[d(20.0, 0.5, 0.0)], 1.0), "nothing to play yet");
        // Slower than the music: only once enough is there.
        assert!(!in_time(&[d(20.0, 1.5, 2.0)], 2.0));
        assert!(in_time(&[d(10.0, 1.5, 12.0)], 2.0));
        // Two that would do alone, on one core together.
        assert!(!in_time(&[d(20.0, 0.8, 2.0), d(20.0, 0.8, 2.0)], 1.0));
    }

    #[test]
    fn the_table_knows_a_pad_from_a_hat() {
        let p = |v: serde_json::Value| clip_units(&crate::engine::parse_config(&serde_json::json!({ "bpm": 120, "voices": [v] })).unwrap(), 120.0);
        let chord: Vec<_> = (0..4).flat_map(|b| [0, 4, 7].map(|d| serde_json::json!({ "step": b * 4, "length": 4, "degree": d }))).collect();
        let (hat, pad) = (p(serde_json::json!({ "kind": "hat", "rhythm": "e4,0" })), p(serde_json::json!({ "kind": "pad", "notes": chord })));
        assert!(pad > hat * 4.0, "{hat} {pad}");
    }
}
