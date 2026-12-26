//! The mixing desk's parts, block by block: insert chains, faders with their
//! sends, the reverb and delay returns, the master section.
//!
//! The offline render ([`crate::mix`]) and live playback ([`crate::live`])
//! run the same structs, so an export is what was heard. Building one
//! allocates; processing and moving its parameters never do. All of them
//! work on blocks of at most [`BLOCK`] frames that start at multiples of
//! [`BLOCK`] on the timeline (automation is read there), except the fader,
//! which reads its lanes per sample.

use lite_studio_host::{Place, MOST_LATE};
use std::collections::HashMap;

use crate::dsp::delay::StereoDelay;
use crate::dsp::fx::Effect;
use crate::dsp::limiter::{Compressor, Limiter, MasterBus};
use crate::dsp::reverb::Reverb;
use crate::dsp::simd::sin_cycle;
use crate::dsp::util::Smoother;
use crate::dsp::BLOCK;
use crate::engine::{envelope_at, Arrangement, ArrangementTrack, AutomationLane, AutomationPoint, EffectConfig, TrackSends, BUS};
use crate::mods::{self, Ears, LaneMod, Span, MAX_MODS};
use crate::route::Routes;

/// A parameter of the desk or a voice, by its catalog name.
pub type Key = &'static str;

pub(crate) fn fx_val(fx: &HashMap<String, f64>, key: &str, default: f64) -> f64 {
    fx.get(key).copied().filter(|v| v.is_finite()).unwrap_or(default)
}

pub(crate) fn lane<'a>(t: &'a ArrangementTrack, names: &[&str]) -> Option<&'a AutomationLane> {
    t.automation.lanes.iter().find(|l| names.contains(&l.param.as_str()) && l.moves())
}

/// An envelope read in time order: the breakpoint is found again only after
/// a jump back ([`Env::rewind`]).
#[derive(Clone, Default)]
pub struct Env {
    points: Vec<AutomationPoint>,
    idx: usize,
    mods: Vec<LaneMod>,
    /// How far its modulators push it in this block, in its own unit.
    push: f64,
}

impl Env {
    fn of(l: Option<&AutomationLane>) -> Env {
        Env { points: l.map(|l| l.points.clone()).unwrap_or_default(), idx: 0, mods: l.map(|l| l.mods.clone()).unwrap_or_default(), push: 0.0 }
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty() && self.mods.is_empty()
    }

    /// Its modulators at `beat`; `travel`: the knob's.
    fn pushed(&mut self, beat: f64, travel: f64, heard: &[f64; MAX_MODS]) {
        if !self.mods.is_empty() {
            self.push = travel * mods::push(&self.mods, beat, heard);
        }
    }

    pub fn rewind(&mut self) {
        self.idx = 0;
    }

    #[inline]
    fn at(&mut self, beat: f64, fallback: f64) -> f64 {
        self.line(beat, fallback) + self.push
    }

    #[inline]
    fn line(&mut self, beat: f64, fallback: f64) -> f64 {
        let p = &self.points;
        if p.is_empty() {
            return fallback;
        }
        if beat <= p[0].beat {
            return p[0].value;
        }
        let last = &p[p.len() - 1];
        if beat >= last.beat {
            return last.value;
        }
        while self.idx + 1 < p.len() && p[self.idx + 1].beat < beat {
            self.idx += 1;
        }
        let (a, b) = (&p[self.idx], &p[(self.idx + 1).min(p.len() - 1)]);
        let span = b.beat - a.beat;
        if span <= 0.0 {
            return b.value;
        }
        a.value + (b.value - a.value) * ((beat - a.beat) / span)
    }
}

/* ── inserts ────────────────────────────────────────────────── */

struct FxLane {
    slot: usize,
    key: String,
    points: Vec<AutomationPoint>,
    mods: Vec<LaneMod>,
    /// Where the knob stands, for modulators with no line under them.
    base: f64,
    span: Span,
}

/// An insert chain (a track's or the master's) with its `fx.<j>.<key>` lanes.
#[derive(Default)]
pub struct Chain {
    /// The effects that are not bypassed, with their place in the list.
    fx: Vec<(usize, Effect)>,
    lanes: Vec<FxLane>,
    ears: Ears,
    /// Beats per minute, for the plug-ins.
    tempo: f64,
}

impl Chain {
    /// A track's.
    pub fn of(t: &ArrangementTrack, sr: f64) -> Result<Chain, String> {
        Ok(Chain { ears: Ears::of(t, sr), ..Chain::new(&t.fx, &t.automation.lanes, sr)? })
    }

    pub fn new(list: &[EffectConfig], lanes: &[AutomationLane], sr: f64) -> Result<Chain, String> {
        let mut fx = Vec::new();
        for (j, e) in list.iter().enumerate() {
            if e.bypass {
                continue;
            }
            fx.push((j, Effect::build(e, sr)?));
        }
        let lanes = lanes
            .iter()
            .filter(|ln| ln.moves())
            .filter_map(|ln| {
                let (j, key) = ln.param.strip_prefix("fx.")?.split_once('.')?;
                let slot: usize = j.parse().ok()?;
                let e = list.get(slot)?;
                let d = crate::fx::param_defs(&e.kind).iter().find(|d| d.key == key);
                let base = fx_val(&e.params, key, d.map_or(0.0, |d| d.default));
                Some(FxLane { slot, key: key.to_string(), points: ln.points.clone(), mods: ln.mods.clone(), base, span: Span::of(d) })
            })
            .collect();
        Ok(Chain { fx, lanes, ears: Ears::default(), tempo: 120.0 })
    }

    /// At this tempo.
    pub fn at(mut self, bpm: f64) -> Chain {
        self.tempo = bpm;
        self
    }

    /// For a sound that goes to a file: no plug-in is left behind.
    pub fn written(mut self) -> Chain {
        for (_, e) in &mut self.fx {
            if let Effect::Plugin(p) = e {
                p.written();
            }
        }
        self
    }

    /// Frames its sound comes late.
    pub fn latency(&self) -> u32 {
        self.fx.iter().map(|(_, e)| if let Effect::Plugin(p) = e { p.latency() } else { 0 }).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.fx.is_empty()
    }

    /// What its track's followers hear.
    pub fn heard(&self) -> &[f64; MAX_MODS] {
        &self.ears.heard
    }

    /// One block at `beat`, listening to no other track.
    pub fn process(&mut self, beat: f64, l: &mut [f32], r: &mut [f32]) {
        self.moved(beat);
        for (_, e) in self.fx.iter_mut() {
            e.process(l, r);
        }
    }

    /// One block at `beat` of strip `i`, whose effects may listen to others.
    pub fn process_in(&mut self, bay: &Bay, i: usize, beat: f64, l: &mut [f32], r: &mut [f32]) {
        self.ears.listen(l, r, |slot| bay.key(i, slot));
        if bay.routes.ways[i].hears.is_empty() {
            return self.process(beat, l, r);
        }
        self.moved(beat);
        for (j, e) in self.fx.iter_mut() {
            match bay.key(i, *j) {
                Some(k) => e.process_keyed(l, r, &k[0][..l.len()], &k[1][..l.len()]),
                None => e.process(l, r),
            }
        }
    }

    /// The lanes' values at `beat`.
    fn moved(&mut self, beat: f64) {
        for (_, e) in &mut self.fx {
            if let Effect::Plugin(p) = e {
                p.place = Place { playing: true, tempo: self.tempo, beat };
            }
        }
        for ln in &self.lanes {
            let mut v = envelope_at(&ln.points, beat, ln.base);
            if !ln.mods.is_empty() {
                v = ln.span.moved(v, mods::push(&ln.mods, beat, &self.ears.heard));
            }
            if v.is_finite() {
                if let Some((_, e)) = self.fx.iter_mut().find(|(j, _)| *j == ln.slot) {
                    e.set_param(&ln.key, v);
                }
            }
        }
    }

    /// Moves a parameter of the effect at place `slot` of the list.
    pub fn set_param(&mut self, slot: usize, key: &str, v: f64) {
        if let Some(ln) = self.lanes.iter_mut().find(|ln| ln.slot == slot && ln.key == key && !ln.mods.is_empty()) {
            // The next block goes from there.
            ln.base = v;
            return;
        }
        if let Some((_, e)) = self.fx.iter_mut().find(|(j, _)| *j == slot) {
            e.set_param(key, v);
        }
    }
}

/* ── fader ──────────────────────────────────────────────────── */

/// A track's automation read at the fader.
#[derive(Clone, Default)]
pub struct FaderLanes {
    level: Env,
    pan: Env,
    reverb: Env,
    delay: Env,
    /// The sends to buses that move, by their place.
    to: Vec<(usize, Env)>,
}

impl FaderLanes {
    pub fn of(t: &ArrangementTrack) -> FaderLanes {
        FaderLanes {
            level: Env::of(lane(t, &["track.level"])),
            pan: Env::of(lane(t, &["track.pan"])),
            reverb: Env::of(lane(t, &["send.reverb", "master.reverb_mix"])),
            delay: Env::of(lane(t, &["send.delay", "master.delay_mix"])),
            to: t.to.iter().enumerate().filter_map(|(i, s)| Some((i, Env::of(Some(lane(t, &[&format!("to.{}", s.bus)])?))))).collect(),
        }
    }

    fn rewind(&mut self) {
        for e in [&mut self.level, &mut self.pan, &mut self.reverb, &mut self.delay].into_iter().chain(self.to.iter_mut().map(|t| &mut t.1)) {
            e.rewind();
        }
    }

    /// Whether the track can feed the reverb, the delay through a lane.
    pub fn feeds(&self) -> (bool, bool) {
        (!self.reverb.is_empty(), !self.delay.is_empty())
    }
}

/// The stereo buses a fader feeds: the mix, the reverb, the delay.
pub struct Buses {
    pub sum: [[f32; BLOCK]; 2],
    pub reverb: [[f32; BLOCK]; 2],
    pub delay: [[f32; BLOCK]; 2],
}

impl Default for Buses {
    fn default() -> Self {
        Buses { sum: [[0.0; BLOCK]; 2], reverb: [[0.0; BLOCK]; 2], delay: [[0.0; BLOCK]; 2] }
    }
}

impl Buses {
    pub fn clear(&mut self, n: usize) {
        for b in [&mut self.sum, &mut self.reverb, &mut self.delay] {
            b[0][..n].fill(0.0);
            b[1][..n].fill(0.0);
        }
    }
}

/// A channel strip after its inserts: level and pan (the Web Audio laws),
/// the post-fader sends, and the mute/solo gate.
pub struct Fader {
    pub lanes: FaderLanes,
    level: f64,
    pan: f64,
    pub sends: TrackSends,
    /// Added to the sends by the launcher's live knobs.
    pub boost: TrackSends,
    level_sm: Smoother,
    pan_sm: Smoother,
    open: bool,
    gate_sm: Smoother,
    spb: f64,
    /// It goes into the mix; otherwise into a bus ([`Bay`]).
    pub mixed: bool,
    /// The pan the matrix below was made for.
    panned: (f64, [f32; 4]),
}

impl Fader {
    /// `at`: the beat playback starts from (its automation starts settled).
    pub fn new(t: &ArrangementTrack, sends: TrackSends, open: bool, at: f64, spb: f64, sr: f64) -> Fader {
        let mut lanes = FaderLanes::of(t);
        let level = t.level.clamp(0.0, 4.0) as f64;
        let pan = t.pan.clamp(-1.0, 1.0) as f64;
        // Light smoothing so automation breakpoints never zipper.
        let (l0, p0) = (lanes.level.at(at, level), lanes.pan.at(at, pan));
        Fader {
            lanes,
            level,
            pan,
            sends,
            boost: TrackSends::default(),
            level_sm: Smoother::with_sr(l0, 0.005, sr),
            pan_sm: Smoother::with_sr(p0, 0.005, sr),
            open,
            gate_sm: Smoother::with_sr(if open { 1.0 } else { 0.0 }, 0.006, sr),
            spb,
            mixed: true,
            panned: (0.0, pan_matrix(0.0)),
        }
    }

    pub fn set_level(&mut self, v: f64) {
        self.level = v.clamp(0.0, 4.0);
    }

    pub fn set_pan(&mut self, v: f64) {
        self.pan = v.clamp(-1.0, 1.0);
    }

    pub fn set_open(&mut self, open: bool) {
        self.open = open;
    }

    /// Muted and faded out: nothing gets through.
    pub fn is_shut(&self) -> bool {
        !self.open && self.gate_sm.value() < 1e-5
    }

    /// The transport went back.
    pub fn rewind(&mut self) {
        self.lanes.rewind();
    }

    /// Before each block of strip `i`: its modulators at `beat`, and its sends
    /// to buses that have a line.
    pub fn ready(&mut self, beat: f64, heard: &[f64; MAX_MODS], bay: &mut Bay, i: usize) {
        let ln = &mut self.lanes;
        ln.level.pushed(beat, 2.0, heard);
        ln.pan.pushed(beat, 2.0, heard);
        ln.reverb.pushed(beat, 1.0, heard);
        ln.delay.pushed(beat, 1.0, heard);
        for (nth, e) in &mut ln.to {
            e.pushed(beat, 1.0, heard);
            bay.aim(i, *nth, |base| e.at(beat, base));
        }
    }

    /// Runs `l`/`r` (timeline frame `start` on) through the strip into the
    /// buses; they hold the post-fader signal after. Returns its peak.
    pub fn process(&mut self, start: u64, l: &mut [f32], r: &mut [f32], out: &mut Buses) -> f32 {
        self.gate_sm.aim(if self.open { 1.0 } else { 0.0 });
        let gated = !self.open || self.gate_sm.value() != 1.0;
        let ln = &self.lanes;
        if !gated && ln.level.is_empty() && ln.pan.is_empty() && ln.reverb.is_empty() && ln.delay.is_empty() && self.level_sm.value() == self.level && self.pan_sm.value() == self.pan {
            return self.still(l, r, out);
        }
        let mut peak = 0.0f32;
        for i in 0..l.len() {
            let beat = (start + i as u64) as f64 / self.spb;
            let level = self.lanes.level.at(beat, self.level).clamp(0.0, 4.0);
            let pan = self.lanes.pan.at(beat, self.pan).clamp(-1.0, 1.0);
            self.level_sm.aim(level);
            self.pan_sm.aim(pan);
            let mut g = self.level_sm.next() as f32;
            if gated {
                g *= self.gate_sm.next() as f32;
            }
            let p = self.pan_sm.next();
            if p != self.panned.0 {
                self.panned = (p, pan_matrix(p));
            }
            let [ll, lr, rl, rr] = self.panned.1.map(|m| m * g);
            let (x, y) = (l[i] * ll + r[i] * lr, l[i] * rl + r[i] * rr);
            (l[i], r[i]) = (x, y);
            peak = peak.max(x.abs()).max(y.abs());
            if self.mixed {
                out.sum[0][i] += x;
                out.sum[1][i] += y;
            }
            let sv = (self.lanes.reverb.at(beat, self.sends.reverb).clamp(0.0, 1.0) + self.boost.reverb) as f32;
            if sv > 0.0 {
                out.reverb[0][i] += x * sv;
                out.reverb[1][i] += y * sv;
            }
            let dv = (self.lanes.delay.at(beat, self.sends.delay).clamp(0.0, 1.0) + self.boost.delay) as f32;
            if dv > 0.0 {
                out.delay[0][i] += x * dv;
                out.delay[1][i] += y * dv;
            }
        }
        peak
    }

    /// [`Fader::process`] with nothing moving: whole blocks at once.
    fn still(&mut self, l: &mut [f32], r: &mut [f32], out: &mut Buses) -> f32 {
        if self.pan != self.panned.0 {
            self.panned = (self.pan, pan_matrix(self.pan));
        }
        let g = self.level as f32;
        let [ll, lr, rl, rr] = self.panned.1.map(|m| m * g);
        let mut peak = 0.0f32;
        for (l, r) in l.iter_mut().zip(r.iter_mut()) {
            let (x, y) = (*l * ll + *r * lr, *l * rl + *r * rr);
            (*l, *r) = (x, y);
            let most = x.abs().max(y.abs());
            peak = if most > peak { most } else { peak };
        }
        if self.mixed {
            add(&mut out.sum[0], l, 1.0);
            add(&mut out.sum[1], r, 1.0);
        }
        for (bus, send) in [(&mut out.reverb, (self.sends.reverb + self.boost.reverb) as f32), (&mut out.delay, (self.sends.delay + self.boost.delay) as f32)] {
            if send > 0.0 {
                add(&mut bus[0], l, send);
                add(&mut bus[1], r, send);
            }
        }
        peak
    }
}

/// A stereo signal's pan as a matrix, left from (left, right) then right:
/// the Web Audio law ([`crate::engine::stereo_pan`]).
fn pan_matrix(pan: f64) -> [f32; 4] {
    let p = pan.clamp(-1.0, 1.0);
    if p == 0.0 {
        return [1.0, 0.0, 0.0, 1.0];
    }
    // A quarter of a turn from one side to the other.
    let a = if p <= 0.0 { p + 1.0 } else { p } * 0.25;
    let (gl, gr) = (sin_cycle(a + 0.25) as f32, sin_cycle(a) as f32);
    if p <= 0.0 {
        [1.0, gl, 0.0, gr]
    } else {
        [gl, 0.0, gr, 1.0]
    }
}

/// What flows between the strips in one block: the tracks that go into buses
/// and the sends to them ([`crate::route`]).
pub struct Bay {
    routes: Routes,
    /// Where each send stands: a level that moved gets there in one block.
    now: Vec<Vec<f64>>,
    /// And where its knob does, when a line moves it.
    base: Vec<Vec<f64>>,
    /// What each bus has been given so far.
    ins: Vec<Option<Box<[[f32; BLOCK]; 2]>>>,
    /// What a strip others listen to sounds like before its fader.
    taps: Vec<Option<Box<[[f32; BLOCK]; 2]>>>,
    /// With plug-ins that come late: what keeps the strips together.
    waits: Option<Box<Waits>>,
}

impl Bay {
    pub fn new(a: &Arrangement) -> Bay {
        let routes = Routes::of(a);
        let now: Vec<Vec<f64>> = routes.ways.iter().map(|w| w.to.iter().map(|t| t.level).collect()).collect();
        let ins = a.tracks.iter().map(|t| (t.kind == BUS).then(|| Box::new([[0.0; BLOCK]; 2]))).collect();
        let taps = routes.ways.iter().map(|w| (!w.heard.is_empty()).then(|| Box::new([[0.0; BLOCK]; 2]))).collect();
        let waits = crate::plug::any(a).then(|| Box::new(Waits::new(&routes)));
        Bay { routes, base: now.clone(), now, ins, taps, waits }
    }

    /// The strips, in the order they run.
    pub fn order(&self) -> &[usize] {
        &self.routes.order
    }

    /// Whether a strip goes into the mix.
    pub fn is_mixed(&self, i: usize) -> bool {
        self.routes.ways[i].out.is_none()
    }

    /// Whether an effect elsewhere listens to a strip: it runs even when it is
    /// muted.
    pub fn is_heard(&self, i: usize) -> bool {
        self.taps[i].is_some()
    }

    /// Whether effects of a strip listen to other ones.
    pub fn hears(&self, i: usize) -> bool {
        !self.routes.ways[i].hears.is_empty()
    }

    /// What the effect at place `slot` of strip `i` listens to.
    fn key(&self, i: usize, slot: usize) -> Option<&[[f32; BLOCK]; 2]> {
        let (_, from) = self.routes.ways[i].hears.iter().find(|(s, _)| *s == slot)?;
        self.taps[*from].as_deref()
    }

    /// Strip `i` after its effects, for those that listen to it.
    pub fn tap(&mut self, i: usize, l: &[f32], r: &[f32]) {
        if let Some(t) = &mut self.taps[i] {
            t[0][..l.len()].copy_from_slice(l);
            t[1][..r.len()].copy_from_slice(r);
        }
    }

    pub fn clear(&mut self, n: usize) {
        for b in self.ins.iter_mut().flatten() {
            b[0][..n].fill(0.0);
            b[1][..n].fill(0.0);
        }
    }

    /// Adds to strip `i`, when it is a bus, what it was given.
    pub fn take(&self, i: usize, l: &mut [f32], r: &mut [f32]) {
        if let Some(b) = &self.ins[i] {
            add(l, &b[0], 1.0);
            add(r, &b[1], 1.0);
        }
    }

    /// Before a block: how late each strip comes (`own`: by its effects
    /// alone), and so how long the others wait. Nothing to do without plug-ins.
    pub fn plan(&mut self, own: impl Fn(usize) -> u32) {
        if let Some(w) = &mut self.waits {
            w.plan(&self.routes, own);
        }
    }

    /// Frames the mix comes late.
    pub fn late(&self) -> usize {
        self.waits.as_ref().map_or(0, |w| w.mix as usize)
    }

    /// Frames strip `i` comes late, after its effects.
    pub fn late_of(&self, i: usize) -> usize {
        self.waits.as_ref().map_or(0, |w| w.out[i] as usize)
    }

    /// Runs strip `i`'s fader into the mix, where it waits for the latest.
    pub fn mix(&mut self, i: usize, f: &mut Fader, start: u64, l: &mut [f32], r: &mut [f32], out: &mut Buses) -> f32 {
        let Some(w) = self.waits.as_mut().filter(|w| w.mix > w.out[i]) else { return f.process(start, l, r, out) };
        let (n, by) = (l.len(), w.mix - w.out[i]);
        w.apart.clear(n);
        let p = f.process(start, l, r, &mut w.apart);
        let Buses { sum, reverb, delay } = &mut w.apart;
        for (k, (a, b)) in [(sum, &mut out.sum), (reverb, &mut out.reverb), (delay, &mut out.delay)].into_iter().enumerate() {
            let [x, y] = a;
            w.main[i][k].run(by, &mut x[..n], &mut y[..n]);
            add(&mut b[0], &x[..n], 1.0);
            add(&mut b[1], &y[..n], 1.0);
        }
        p
    }

    /// Sends strip `i` on: before its fader (`pre`), or after it.
    pub fn give(&mut self, i: usize, pre: bool, l: &[f32], r: &[f32]) {
        let w = &self.routes.ways[i];
        let n = l.len();
        if let Some((at, b)) = w.out.filter(|_| !pre).and_then(|b| Some((b, self.ins[b].as_mut()?))) {
            let held = self.waits.as_mut().and_then(|w| w.hold(i, 0, at, l, r));
            let (l, r) = held.map_or((l, r), |h| (&h[0][..n], &h[1][..n]));
            add(&mut b[0], l, 1.0);
            add(&mut b[1], r, 1.0);
        }
        for (nth, (t, now)) in w.to.iter().zip(&mut self.now[i]).enumerate().filter(|(_, (t, _))| t.pre == pre) {
            let Some(b) = self.ins[t.bus].as_mut() else { continue };
            let held = self.waits.as_mut().and_then(|w| w.hold(i, nth + 1, t.bus, l, r));
            let (l, r) = held.map_or((l, r), |h| (&h[0][..n], &h[1][..n]));
            if *now == t.level {
                if t.level > 0.0 {
                    add(&mut b[0], l, t.level as f32);
                    add(&mut b[1], r, t.level as f32);
                }
                continue;
            }
            let step = (t.level - *now) / l.len() as f64;
            for k in 0..l.len() {
                *now += step;
                b[0][k] += l[k] * *now as f32;
                b[1][k] += r[k] * *now as f32;
            }
            *now = t.level;
        }
    }

    /// Moves the level of a track's send number `nth`.
    pub fn set(&mut self, track: usize, nth: usize, v: f64) {
        if let Some(t) = self.routes.ways.get_mut(track).and_then(|w| w.to.get_mut(nth)) {
            t.level = v.clamp(0.0, 1.0);
            self.base[track][nth] = t.level;
        }
    }

    /// Where a line takes a send in this block, from where its knob stands.
    fn aim(&mut self, track: usize, nth: usize, at: impl FnOnce(f64) -> f64) {
        if let Some(t) = self.routes.ways[track].to.get_mut(nth) {
            t.level = at(self.base[track][nth]).clamp(0.0, 1.0);
        }
    }
}

/// Adds `x` times `g` to `out`.
fn add(out: &mut [f32], x: &[f32], g: f32) {
    for (o, x) in out.iter_mut().zip(x) {
        *o += x * g;
    }
}

/// A sound held back by some frames.
struct Line {
    kept: Vec<[f32; 2]>,
    at: usize,
    by: u32,
}

impl Line {
    fn new() -> Line {
        Line { kept: vec![[0.0; 2]; MOST_LATE as usize + BLOCK], at: 0, by: 0 }
    }

    fn run(&mut self, by: u32, l: &mut [f32], r: &mut [f32]) {
        let size = self.kept.len();
        if self.by != by {
            // What it held was for another wait.
            self.kept.fill([0.0; 2]);
            self.by = by;
        }
        let mut from = (self.at + size - by as usize) % size;
        for (l, r) in l.iter_mut().zip(r) {
            self.kept[self.at] = [*l, *r];
            [*l, *r] = self.kept[from];
            self.at = if self.at + 1 == size { 0 } else { self.at + 1 };
            from = if from + 1 == size { 0 } else { from + 1 };
        }
    }
}

/// Keeps the strips together when some come late: each waits, on each of its
/// ways, for the latest that goes to the same place.
struct Waits {
    /// How late: what goes into each strip, and what comes out of it.
    into: Vec<u32>,
    out: Vec<u32>,
    mix: u32,
    /// To the mix, the reverb and the delay.
    main: Vec<[Line; 3]>,
    /// To the bus it goes into, then its sends.
    ways: Vec<Vec<Line>>,
    apart: Buses,
    held: [[f32; BLOCK]; 2],
}

impl Waits {
    fn new(routes: &Routes) -> Waits {
        let n = routes.ways.len();
        let ways = routes.ways.iter().map(|w| if w.out.is_none() && w.to.is_empty() { Vec::new() } else { (0..=w.to.len()).map(|_| Line::new()).collect() }).collect();
        Waits { into: vec![0; n], out: vec![0; n], mix: 0, main: (0..n).map(|_| std::array::from_fn(|_| Line::new())).collect(), ways, apart: Buses::default(), held: [[0.0; BLOCK]; 2] }
    }

    fn plan(&mut self, routes: &Routes, own: impl Fn(usize) -> u32) {
        self.into.fill(0);
        self.mix = 0;
        for &i in &routes.order {
            let out = (self.into[i] + own(i)).min(MOST_LATE);
            self.out[i] = out;
            let w = &routes.ways[i];
            for b in w.out.iter().copied().chain(w.to.iter().map(|t| t.bus)) {
                self.into[b] = self.into[b].max(out);
            }
            // Its sends to the reverb go there even from a bus.
            self.mix = self.mix.max(out);
        }
    }

    /// `l`/`r` as strip `i` gives them to bus `b` by its way number `nth`;
    /// `None`: at once.
    fn hold(&mut self, i: usize, nth: usize, b: usize, l: &[f32], r: &[f32]) -> Option<&[[f32; BLOCK]; 2]> {
        let by = self.into[b] - self.out[i];
        if by == 0 {
            return None;
        }
        let [x, y] = &mut self.held;
        x[..l.len()].copy_from_slice(l);
        y[..r.len()].copy_from_slice(r);
        self.ways[i][nth].run(by, &mut x[..l.len()], &mut y[..r.len()]);
        Some(&self.held)
    }
}

/* ── returns ────────────────────────────────────────────────── */

/// Return parameters: explicit `returns`, else the first pattern (or the
/// arrangement fx) that configured its reverb/delay, else musical defaults.
pub fn return_params(a: &Arrangement) -> (HashMap<String, f64>, HashMap<String, f64>) {
    let mut rev = a.returns.reverb.clone();
    let mut del = a.returns.delay.clone();
    let legacy = std::iter::once(&a.fx).chain(a.clips.iter().map(|c| &c.pattern.fx));
    for fx in legacy {
        let pairs_r = [("reverb_size", "size"), ("reverb_damp", "damping"), ("reverb_predelay", "predelay"), ("reverb_width", "width")];
        let pairs_d = [("delay_time", "time"), ("feedback", "feedback"), ("delay_damp", "damp"), ("delay_ping_pong", "ping_pong")];
        if a.returns.reverb.is_empty() && fx.get("reverb_mix").copied().unwrap_or(0.0) > 0.0 {
            for (from, to) in pairs_r {
                if let Some(v) = fx.get(from) {
                    rev.entry(to.to_string()).or_insert(*v);
                }
            }
        }
        if a.returns.delay.is_empty() && fx.get("delay_mix").copied().unwrap_or(0.0) > 0.0 {
            for (from, to) in pairs_d {
                if let Some(v) = fx.get(from) {
                    del.entry(to.to_string()).or_insert(*v);
                }
            }
        }
    }
    (rev, del)
}

/// The delay time in milliseconds of return parameters at a tempo.
pub fn delay_ms(p: &HashMap<String, f64>, bpm: f64) -> f64 {
    match p.get("sync").copied().filter(|v| v.is_finite()) {
        Some(beats) if beats > 0.0 => beats * 60_000.0 / bpm,
        _ => fx_val(p, "time", 0.75 * 60_000.0 / bpm),
    }
    .clamp(1.0, 4000.0)
}

fn build_delay(p: &HashMap<String, f64>, bpm: f64, sr: f64) -> StereoDelay {
    let mut d = StereoDelay::new(delay_ms(p, bpm), fx_val(p, "feedback", 0.35).clamp(0.0, 0.95), 1.0);
    d.set_sample_rate(sr);
    d.ping_pong = fx_val(p, "ping_pong", 0.5).clamp(0.0, 1.0);
    d.damp = fx_val(p, "damp", 0.4).clamp(0.0, 1.0);
    d.update_damping();
    d
}

fn build_reverb(p: &HashMap<String, f64>, sr: f64) -> Reverb {
    let mut rv = Reverb::new(fx_val(p, "size", 0.55).clamp(0.05, 1.6), fx_val(p, "damping", 0.45).clamp(0.0, 1.0), 1.0);
    rv.set_sample_rate(sr);
    rv.predelay_ms = fx_val(p, "predelay", 18.0).clamp(0.0, 250.0);
    rv.width = fx_val(p, "width", 1.0).clamp(0.0, 2.0);
    rv.mod_amount = fx_val(p, "mod", 0.5).clamp(0.0, 1.0);
    rv.update_damping();
    rv
}

/// The shared reverb and delay.
pub struct Returns {
    reverb: Reverb,
    delay: StereoDelay,
    reverb_level: f32,
    delay_level: f32,
    reverb_sm: Smoother,
    delay_sm: Smoother,
    /// Off until something feeds them: an unused reverb costs nothing.
    pub reverb_on: bool,
    pub delay_on: bool,
}

impl Returns {
    pub fn new(a: &Arrangement, sr: f64) -> Returns {
        let (rev, del) = return_params(a);
        let rl = a.returns.reverb_level.unwrap_or(1.0).clamp(0.0, 4.0);
        let dl = a.returns.delay_level.unwrap_or(1.0).clamp(0.0, 4.0);
        Returns {
            reverb: build_reverb(&rev, sr),
            delay: build_delay(&del, a.bpm.clamp(40.0, 240.0), sr),
            reverb_level: rl as f32,
            delay_level: dl as f32,
            reverb_sm: Smoother::with_sr(rl, 0.008, sr),
            delay_sm: Smoother::with_sr(dl, 0.008, sr),
            reverb_on: false,
            delay_on: false,
        }
    }

    pub fn set_reverb(&mut self, key: &str, v: f64) {
        match key {
            "level" => self.reverb_level = v.clamp(0.0, 4.0) as f32,
            "size" => self.reverb.size = v.clamp(0.05, 1.6),
            "damping" => {
                self.reverb.damping = v.clamp(0.0, 1.0);
                self.reverb.update_damping();
            }
            "predelay" => self.reverb.predelay_ms = v.clamp(0.0, 250.0),
            "width" => self.reverb.width = v.clamp(0.0, 2.0),
            "mod" => self.reverb.mod_amount = v.clamp(0.0, 1.0),
            _ => {}
        }
    }

    /// `time` in milliseconds (a synced time is worked out by the caller).
    pub fn set_delay(&mut self, key: &str, v: f64) {
        match key {
            "level" => self.delay_level = v.clamp(0.0, 4.0) as f32,
            "time" => self.delay.time_ms = v.clamp(1.0, 4000.0),
            "feedback" => self.delay.feedback = v.clamp(0.0, 0.95),
            "ping_pong" => self.delay.ping_pong = v.clamp(0.0, 1.0),
            "damp" => {
                self.delay.damp = v.clamp(0.0, 1.0);
                self.delay.update_damping();
            }
            _ => {}
        }
    }

    /// Adds the returns to the mix; `out` gets each one's own signal (before
    /// its level) when asked. Returns the peaks (reverb, delay).
    pub fn process(&mut self, n: usize, b: &mut Buses, mut stems: Option<&mut [&mut [f32]; 4]>) -> (f32, f32) {
        let (mut pr, mut pd) = (0.0f32, 0.0f32);
        if self.delay_on {
            self.delay_sm.aim(self.delay_level as f64);
            for i in 0..n {
                let (x, y) = self.delay.tick(b.delay[0][i], b.delay[1][i]);
                let g = self.delay_sm.next() as f32;
                if let Some(s) = stems.as_deref_mut() {
                    (s[2][i], s[3][i]) = (x, y);
                }
                b.sum[0][i] += x * g;
                b.sum[1][i] += y * g;
                pd = pd.max((x * g).abs()).max((y * g).abs());
            }
        }
        if self.reverb_on {
            self.reverb_sm.aim(self.reverb_level as f64);
            let [l, r] = &mut b.reverb;
            self.reverb.process(&mut l[..n], &mut r[..n]);
            for i in 0..n {
                let (x, y) = (b.reverb[0][i], b.reverb[1][i]);
                let g = self.reverb_sm.next() as f32;
                if let Some(s) = stems.as_deref_mut() {
                    (s[0][i], s[1][i]) = (x, y);
                }
                b.sum[0][i] += x * g;
                b.sum[1][i] += y * g;
                pr = pr.max((x * g).abs()).max((y * g).abs());
            }
        }
        (pr, pd)
    }
}

/// The start of the block `frame` is in: where automation is read, however
/// the blocks are cut.
fn grid(frame: u64) -> u64 {
    frame - frame % BLOCK as u64
}

/* ── master ─────────────────────────────────────────────────── */

/// The master's automation (`master.master_gain`, `master.master_width`,
/// from any track).
#[derive(Clone, Default)]
pub struct MasterLanes {
    gain: Env,
    width: Env,
}

impl MasterLanes {
    pub fn of(a: &Arrangement) -> MasterLanes {
        MasterLanes {
            gain: Env::of(a.tracks.iter().find_map(|t| lane(t, &["master.master_gain"]))),
            width: Env::of(a.tracks.iter().find_map(|t| lane(t, &["master.master_width"]))),
        }
    }
}

/// Everything after the mix: inserts, bus (gain, drive, width), glue, then
/// the look-ahead limiter.
pub struct Master {
    pub chain: Box<Chain>,
    pub lanes: Box<MasterLanes>,
    bus: MasterBus,
    master: f64,
    gain: f64,
    width: f64,
    glue: Compressor,
    glue_amount: f64,
    limiter: Limiter,
    /// Loudness trim into the limiter (linear).
    trim: f64,
    trim_sm: Smoother,
    spb: f64,
}

/// Every setting of the master bus and its value in `a`.
pub fn master_params(a: &Arrangement) -> [(Key, f64); 6] {
    let fx = &a.fx;
    [
        ("master", a.master as f64),
        ("master_gain", fx_val(fx, "master_gain", 1.0)),
        ("master_drive", fx_val(fx, "master_drive", 0.0)),
        ("master_width", fx_val(fx, "master_width", 1.0)),
        ("glue", fx_val(fx, "glue", 0.0)),
        ("ceiling", fx_val(fx, "ceiling", -1.0)),
    ]
}

impl Master {
    pub fn new(a: &Arrangement, sr: f64) -> Result<Master, String> {
        let oversample = fx_val(&a.fx, "master_oversample", 2.0).round().clamp(1.0, 8.0) as usize;
        let mut glue = Compressor::new(-18.0, 2.0, 30.0, 200.0);
        glue.set_sample_rate(sr);
        glue.knee_db = 8.0;
        let mut m = Master {
            chain: Box::new(Chain::new(&a.master_fx, &[], sr)?.at(a.bpm)),
            lanes: Box::new(MasterLanes::of(a)),
            bus: MasterBus::new(sr, oversample),
            master: 1.0,
            gain: 1.0,
            width: 1.0,
            glue,
            glue_amount: 0.0,
            limiter: Limiter::new(fx_val(&a.fx, "ceiling", -1.0).clamp(-24.0, 0.0), 80.0, sr),
            trim: 1.0,
            trim_sm: Smoother::with_sr(1.0, 0.01, sr),
            spb: sr * 60.0 / a.bpm,
        };
        for (k, v) in master_params(a) {
            m.set(k, v);
        }
        Ok(m)
    }

    pub fn set(&mut self, key: &str, v: f64) {
        match key {
            "master" => self.master = v,
            "master_gain" => self.gain = v,
            "master_drive" => self.bus.drive = v.clamp(0.0, 1.0),
            "master_width" => {
                self.width = v.clamp(0.0, 2.0);
                self.bus.width = self.width;
            }
            "glue" => {
                self.glue_amount = v.clamp(0.0, 1.0);
                self.glue.makeup_db = 2.0 * self.glue_amount;
                self.glue.mix = self.glue_amount;
            }
            "ceiling" => self.limiter.set_ceiling(v.clamp(-24.0, 0.0)),
            _ => return,
        }
        self.bus.gain = (self.master * self.gain).clamp(0.0, 4.0);
    }

    /// The gain into the limiter (the loudness target), now or gliding.
    pub fn set_trim(&mut self, gain: f64, at_once: bool) {
        self.trim = gain;
        if at_once {
            self.trim_sm.snap(gain);
        }
    }

    pub fn set_tempo(&mut self, spb: f64) {
        self.spb = spb;
    }

    /// Everything up to (not including) the limiter.
    /// The beat of a frame, on the grid of blocks.
    pub fn beat(&self, start: u64) -> f64 {
        grid(start) as f64 / self.spb
    }

    /// Frames its plug-ins make it late.
    pub fn chain_latency(&self) -> usize {
        self.chain.latency() as usize
    }

    /// For a sound that goes to a file.
    pub fn written(mut self) -> Master {
        self.chain = Box::new(std::mem::take(&mut *self.chain).written());
        self
    }

    pub fn pre(&mut self, start: u64, l: &mut [f32], r: &mut [f32]) {
        self.chain.process(grid(start) as f64 / self.spb, l, r);
        self.pre_bus(start, l, r);
    }

    /// [`Master::pre`] after the inserts.
    pub fn pre_bus(&mut self, start: u64, l: &mut [f32], r: &mut [f32]) {
        let beat = grid(start) as f64 / self.spb;
        if !self.lanes.gain.is_empty() {
            let base = (self.master * self.gain).clamp(0.0, 4.0);
            self.bus.gain = (self.master * envelope_at(&self.lanes.gain.points, beat, base)).clamp(0.0, 4.0);
        }
        if !self.lanes.width.is_empty() {
            self.bus.width = envelope_at(&self.lanes.width.points, beat, 1.0).clamp(0.0, 2.0);
        }
        let glued = self.glue_amount > 0.0;
        for (x, y) in l.iter_mut().zip(r.iter_mut()) {
            (*x, *y) = self.bus.tick(*x, *y);
            if glued {
                (*x, *y) = self.glue.tick(*x, *y);
            }
        }
    }

    /// The limiter, which delays the sound by [`Master::latency`] frames.
    pub fn limit(&mut self, l: &mut [f32], r: &mut [f32]) {
        self.trim_sm.aim(self.trim);
        for (x, y) in l.iter_mut().zip(r.iter_mut()) {
            let g = self.trim_sm.next() as f32;
            (*x, *y) = self.limiter.tick(*x * g, *y * g);
        }
    }

    pub fn latency(&self) -> usize {
        self.limiter.latency_frames()
    }
}

/// The master's lanes stopped: put the settings back.
impl Master {
    pub fn set_lanes(&mut self, lanes: Box<MasterLanes>) -> Box<MasterLanes> {
        let old = std::mem::replace(&mut self.lanes, lanes);
        self.bus.width = self.width;
        self.bus.gain = (self.master * self.gain).clamp(0.0, 4.0);
        old
    }
}
