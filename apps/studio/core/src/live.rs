//! Live playback: the arrangement, the launcher and the previews as graphs of
//! the same parts the offline render uses ([`crate::clip`], [`crate::strip`]),
//! run block by block on the audio thread.
//!
//! ```text
//!  arrangement ─► Mixer ─┐
//!  launcher    ─► Mixer ─┼─► Master (inserts, bus, glue, trim, limiter) ─► sound
//!  previews    ─► Mixer + their own Master ─┤
//!  metronome ───────────────────────────────┘
//! ```
//!
//! Rules of the audio thread: [`LiveEngine::render`] never allocates, frees,
//! locks or waits. Everything it plays is built elsewhere and handed over in
//! boxes ([`Cmd`]); what it lets go of leaves through [`LiveEngine::trash`].
//! Parameters arrive as small copies ([`Param`]) and glide where they need to.

use crate::scope::Spot;
use crate::clip::{ClipPlayer, ClipSource};
use crate::dsp::util::db_to_gain;
use crate::dsp::BLOCK;
use crate::engine::{Arrangement, ArrangementTrack, Strike, TrackConfig, MAX_CLIPS, MAX_TRACKS};
use crate::mix::effective_sends;
use crate::ring::{Consumer, Producer};
use crate::route::Routes;
use crate::strip::{Bay, Buses, Chain, Fader, FaderLanes, Key, Master, MasterLanes, Returns};

/// Frames of a crossfade between two versions of the same thing (10 ms).
const FADE: u32 = 441;
/// Seconds an armed track may rest before the device is let go.
const HAND_REST: f64 = 60.0;
/// Seconds rung out after the arrangement's end.
const END_TAIL: f64 = 4.0;

/// Where a clip lives in the mixer.
pub type SlotId = u16;

/// A parameter moved while playing: applied at the next block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Param {
    Level { track: u8, v: f32 },
    Pan { track: u8, v: f32 },
    SendReverb { track: u8, v: f32 },
    SendDelay { track: u8, v: f32 },
    /// A track's send to a bus, by its place among those that hold.
    To { track: u8, nth: u8, v: f64 },
    /// Heard (not muted, not silenced by a solo).
    Open { track: u8, on: bool },
    TrackFx { track: u8, slot: u8, key: Key, v: f64 },
    ClipGain { slot: SlotId, db: f64 },
    Voice { slot: SlotId, voice: u8, key: Key, v: f64 },
    VoiceFx { slot: SlotId, voice: u8, fx: u8, key: Key, v: f64 },
    /// Of a module of a patch.
    Module { slot: SlotId, voice: u8, module: u8, key: Key, v: f64 },
    Reverb { key: Key, v: f64 },
    Delay { key: Key, v: f64 },
    Master { key: Key, v: f64 },
    MasterFx { slot: u8, key: Key, v: f64 },
}

/// Which mixer a message is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Deck {
    Arranger,
    Launcher,
    /// The armed track, played by hand.
    Hand,
}

/// What the rest of the program tells the audio thread.
pub enum Cmd {
    /// Play from the mixer's position, after `count` beats of the metronome.
    /// `gen`: ignored when a stop came after.
    Play { mixer: Box<Mixer>, gen: u32, count: u32 },
    /// The armed track, played by hand through its own inserts and sends; its
    /// place among the arrangement's tracks.
    Hand(Option<(Box<Mixer>, u8)>),
    Strike(Strike),
    /// Lets go of every key.
    LetGo,
    /// The arrangement again, built to go on at clock `at` (another tempo,
    /// other tracks): crossfaded.
    Swap { mixer: Box<Mixer>, at: u64, gen: u32 },
    /// Stop; a `Play` of an earlier `gen` is dropped from now on.
    Stop { gen: u32 },
    /// Loop back at this frame.
    Loop(Option<u64>),
    /// The arrangement's end moved.
    End(u64),
    /// A clip's new version (or none) from clock `at`, crossfaded.
    Clip { deck: Deck, slot: SlotId, track: u8, player: Option<Box<ClipPlayer>>, at: u64, tag: u32 },
    Chain { track: u8, chain: Box<Chain> },
    /// A whole track goes over to a recording of it or, with none, back to
    /// its clips and `chain`, from clock `at`.
    Track { track: u8, player: Option<Box<ClipPlayer>>, chain: Option<Box<Chain>>, at: u64, tag: u32 },
    Lanes { track: u8, lanes: Box<FaderLanes> },
    MasterChain(Box<Chain>),
    MasterLanes(Box<MasterLanes>),
    /// A whole new master section (the arrangement's oversampling changed).
    Master(Box<Master>),
    /// The launcher's mixer; its clock starts with the first launch.
    Launcher(Box<Mixer>),
    /// Start a loop on a launcher track at the next bar.
    Launch { track: u8, scene: u16, player: Box<ClipPlayer> },
    LaunchStop { track: u8, now: bool },
    LaunchStopAll,
    /// The editor's preview or a looping audition (`which` 0), a single note
    /// (`which` 1): replaces what plays there.
    /// With `at`, once the one playing reaches that frame.
    Preview { which: u8, preview: Box<Preview>, at: Option<u64> },
    PreviewStop { which: u8 },
    Metronome(bool),
    /// A live knob or pad of the launcher.
    Dj { track: u8, key: crate::dj::Key, v: f32 },
    /// Every live effect back to rest on the next bar.
    DjDrop,
    /// What a launched loop waits for, in beats.
    Quant(f32),
    /// Loudness trim into the limiter, dB.
    Trim(f64),
    Param(Deck, Param),
}

/// What the audio thread is done with: freed by whoever empties the ring.
pub enum Trash {
    Mixer(Box<Mixer>),
    Clip(Box<ClipPlayer>),
    Chain(Box<Chain>),
    Lanes(Box<FaderLanes>),
    MasterLanes(Box<MasterLanes>),
    Master(Box<Master>),
    Preview(Box<Preview>),
    /// A clip or mixer that came after its time: build it again further on.
    LateClip { deck: Deck, slot: SlotId, tag: u32, player: Option<Box<ClipPlayer>> },
    LateMixer(Box<Mixer>),
    LateTrack { track: u8, tag: u32, player: Option<Box<ClipPlayer>>, chain: Option<Box<Chain>> },
}

/* ── mixer ──────────────────────────────────────────────────── */

struct Strip {
    chain: Box<Chain>,
    /// The next inserts, fading in.
    next: Option<(Box<Chain>, u32)>,
    fader: Fader,
    /// The whole track up to here from its recording, in place of its clips
    /// and inserts.
    rec: Option<Box<ClipPlayer>>,
    /// What takes over at `rec_at`: another recording, or the track live.
    rec_next: Option<Option<Box<ClipPlayer>>>,
    rec_at: u64,
    rec_fade: u32,
    rec_fading: bool,
    l: [f32; BLOCK],
    r: [f32; BLOCK],
    peak: f32,
    /// An effect elsewhere listens to it: it runs even when muted.
    heard: bool,
}

impl Strip {
    fn new(chain: Chain, fader: Fader) -> Strip {
        Strip { chain: Box::new(chain), next: None, fader, rec: None, rec_next: None, rec_at: 0, rec_fade: 0, rec_fading: false, l: [0.0; BLOCK], r: [0.0; BLOCK], peak: 0.0, heard: false }
    }

    /// Nothing of it is needed.
    fn is_idle(&self) -> bool {
        !self.heard && self.fader.is_shut()
    }

    /// Its clips and inserts are heard, now or in the crossfade running.
    fn is_live(&self) -> bool {
        self.rec.is_none() || self.rec_fading && matches!(self.rec_next, Some(None))
    }
}

#[derive(Default)]
struct Slot {
    track: u8,
    cur: Option<Box<ClipPlayer>>,
    /// What takes over at `at`; `None` inside: silence.
    next: Option<Option<Box<ClipPlayer>>>,
    at: u64,
    /// Frames of the crossfade done.
    fade: u32,
    fading: bool,
    /// Launcher: the old loop rings out instead of fading, the new one
    /// starts on its bar.
    launch: bool,
    /// The loop launched before, letting go.
    tail: Option<Box<ClipPlayer>>,
    /// Launcher: the scene playing and the one queued (plus one; 0: none).
    scene: u16,
    next_scene: u16,
}

impl Slot {
    fn empty(&self) -> bool {
        self.cur.is_none() && self.next.is_none() && self.tail.is_none()
    }
}

/// Tracks, clips and returns: one deck playing.
pub struct Mixer {
    pub sr: f64,
    pub spb: f64,
    /// The track whose sound is kept for the window, and its last block.
    listen: Option<usize>,
    heard: [f32; BLOCK],
    /// The next timeline frame.
    pos: u64,
    /// Frames rendered since it plays, whatever the timeline does.
    clock: u64,
    strips: Vec<Strip>,
    slots: Vec<Slot>,
    returns: Returns,
    buses: Buses,
    bay: Bay,
    loop_end: Option<u64>,
    /// The arrangement's end; the timeline stops after its tail.
    end: u64,
    bar: u64,
    /// Peaks since read: returns (reverb, delay).
    ret_peak: (f32, f32),
    scratch: [[f32; BLOCK]; 4],
    /// Frames of recordings wanted before they were rendered.
    missed: u64,
    quiet: u32,
    /// The launcher's live effects, and where their knobs stand.
    dj: Option<Box<crate::dj::Dj>>,
    dj_vals: crate::dj::Vals,
    /// Frames a launched loop waits for: a bar unless chosen.
    quant: u64,
}

/// How a mixer is built.
pub struct MixerSpec<'a> {
    pub arr: &'a Arrangement,
    pub sr: f64,
    /// Start at this beat.
    pub beat: f64,
    /// Seconds rendered before it, so notes and echoes that sound there do.
    pub preroll: f64,
    /// Loop at the arrangement's end.
    pub looped: bool,
    /// For the audio thread: lanes that would allocate there are left out.
    pub live: bool,
    /// The slot of each clip (its place in the arrangement otherwise).
    pub slots: Option<&'a [SlotId]>,
    /// The recording to play clip `i` from, for those rendered ahead.
    pub stems: Option<&'a dyn Fn(usize) -> Option<std::sync::Arc<crate::stem::Stem>>>,
    /// The same for whole tracks.
    pub tracks: Option<&'a dyn Fn(usize) -> Option<std::sync::Arc<crate::stem::Stem>>>,
    pub resolver: &'a dyn crate::audio::AudioResolver,
}

/// Is a track heard, with the arrangement's mutes and solos?
pub fn is_open(a: &Arrangement, t: &ArrangementTrack) -> bool {
    if !a.tracks.iter().any(|t| t.solo) {
        return !t.mute;
    }
    let open = Routes::of(a).open(a);
    a.tracks.iter().position(|x| x.id == t.id).is_some_and(|i| open[i])
}

/// The last frame of music: the arrangement's length or a clip further on.
pub fn end_beats(a: &Arrangement) -> f64 {
    a.clips.iter().fold(a.length_beats, |end, c| {
        let len = c.length_beats.unwrap_or_else(|| if c.audio.is_some() { 0.0 } else { crate::engine::pattern_beats(&c.pattern) });
        end.max(c.start + len)
    })
}

/// Loads an audio clip's file at the engine's rate.
pub fn clip_audio(c: &crate::engine::ArrangementClip, bpm: f64, resolver: &dyn crate::audio::AudioResolver, sr: f64) -> Result<Option<std::sync::Arc<crate::wav::Decoded>>, String> {
    match &c.audio {
        Some(a) => Ok(Some(crate::audio::clip(&resolver.resolve(&a.src)?, a, bpm, sr as u32)?)),
        None => Ok(None),
    }
}

/// The arrangement with one track and no clips; the returns stay as the whole
/// project has them.
pub fn hand_arrangement(a: &Arrangement, track: usize) -> Arrangement {
    let mut one = Arrangement { bpm: a.bpm, tracks: a.tracks.get(track).cloned().into_iter().collect(), returns: a.returns.clone(), fx: a.fx.clone(), ..Arrangement::default() };
    let sends = a.tracks.get(track).map(|t| effective_sends(a, t));
    if let (Some(t), Some(s)) = (one.tracks.first_mut(), sends) {
        t.sends = Some(s);
    }
    (one.returns.reverb, one.returns.delay) = crate::strip::return_params(a);
    one
}

impl Mixer {
    pub fn new(s: &MixerSpec) -> Result<Mixer, String> {
        let a = s.arr;
        if a.tracks.len() > MAX_TRACKS || a.clips.len() > MAX_CLIPS {
            return Err(format!("too many tracks or clips (max {MAX_TRACKS} and {MAX_CLIPS})"));
        }
        let a = &*crate::mods::resolved(a);
        let sr = s.sr;
        let bpm = a.bpm.clamp(40.0, 240.0);
        let spb = sr * 60.0 / bpm;
        let pos = (s.beat.max(0.0) * spb).round() as u64;
        let from = pos.saturating_sub((s.preroll * sr) as u64) / BLOCK as u64 * BLOCK as u64;
        let mut m = Mixer {
            sr,
            spb,
            listen: None,
            heard: [0.0; BLOCK],
            pos: from,
            clock: 0,
            strips: Vec::with_capacity(a.tracks.len()),
            slots: Vec::new(),
            returns: Returns::new(a, sr),
            buses: Buses::default(),
            bay: Bay::new(a),
            loop_end: None,
            end: (end_beats(a) * spb).ceil() as u64,
            bar: (spb * 4.0).round().max(1.0) as u64,
            ret_peak: (0.0, 0.0),
            scratch: [[0.0; BLOCK]; 4],
            missed: 0,
            quiet: 0,
            dj: None,
            dj_vals: crate::dj::Vals::default(),
            quant: (spb * 4.0).round().max(1.0) as u64,
        };
        m.slots.resize_with(MAX_CLIPS, Slot::default);
        for t in &a.tracks {
            let sends = effective_sends(a, t);
            let mut fader = Fader::new(t, sends, is_open(a, t), from as f64 / spb, spb, sr);
            fader.mixed = m.bay.is_mixed(m.strips.len());
            let (rl, dl) = fader.lanes.feeds();
            m.returns.reverb_on |= sends.reverb > 0.0 || rl;
            m.returns.delay_on |= sends.delay > 0.0 || dl;
            let mut strip = Strip::new(Chain::of(t, sr)?.at(a.bpm), fader);
            strip.heard = m.bay.is_heard(m.strips.len());
            if let Some(stem) = s.tracks.and_then(|f| f(m.strips.len())) {
                let mut p = ClipPlayer::recorded(stem, &crate::engine::ArrangementClip::default(), bpm, sr);
                p.prepare(from as i64, 0);
                strip.rec = Some(Box::new(p));
            }
            m.strips.push(strip);
        }
        for (i, c) in a.clips.iter().enumerate() {
            let track = a.tracks.iter().position(|t| t.id == c.track).ok_or_else(|| format!("clip references unknown track `{}`", c.track))?;
            if let Some(stem) = s.stems.and_then(|f| f(i)) {
                let mut p = ClipPlayer::recorded(stem, c, bpm, sr);
                p.prepare(from as i64, 0);
                let slot = s.slots.map_or(i, |v| v[i] as usize);
                m.slots[slot].track = track as u8;
                m.slots[slot].cur = Some(Box::new(p));
                continue;
            }
            let src = ClipSource { clip: c, lanes: &a.tracks[track].automation.lanes, audio: clip_audio(c, a.bpm, s.resolver, sr)? };
            let mut p = ClipPlayer::new(&src, bpm, sr).map_err(|e| format!("track `{}`: {e}", a.tracks[track].name))?;
            // The preroll below runs the last blocks; what sounded before it
            // is rendered by the clip alone.
            if s.live {
                p.prepare(from as i64, (s.preroll * sr) as usize);
            }
            let slot = s.slots.map_or(i, |v| v[i] as usize);
            m.slots[slot].track = track as u8;
            m.slots[slot].cur = Some(Box::new(p));
        }
        // Inserts, sends and returns up to the first frame heard.
        let mut left = pos - from;
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        while left > 0 {
            let n = (BLOCK as u64).min(left) as usize;
            m.block(n, &mut l, &mut r);
            left -= n as u64;
        }
        for t in &mut m.strips {
            t.peak = 0.0;
        }
        (m.clock, m.ret_peak, m.missed) = (0, (0.0, 0.0), 0);
        if s.looped {
            m.loop_end = Some(((a.length_beats * spb).round() as u64).max(BLOCK as u64)).filter(|e| *e > m.pos);
        }
        Ok(m)
    }

    /// The armed track alone, to be played by hand: its instrument, or the
    /// microphone (`mic`), through its inserts, fader and sends.
    pub fn hand(a: &Arrangement, track: usize, play: Option<&TrackConfig>, mic: Option<Consumer<f32>>, sr: f64, resolver: &dyn crate::audio::AudioResolver) -> Result<Mixer, String> {
        let mut one = hand_arrangement(a, track);
        // Heard even while the others are soloed.
        for t in &mut one.tracks {
            (t.mute, t.solo) = (false, false);
            t.automation.lanes.clear();
            t.mods.clear();
        }
        let mut m = Mixer::new(&MixerSpec { arr: &one, sr, beat: 0.0, preroll: 0.0, looped: false, live: true, slots: None, stems: None, tracks: None, resolver })?;
        if let Some(p) = play {
            m.slots[0].cur = Some(Box::new(ClipPlayer::hand(p, one.bpm, sr)?));
        }
        m.slots[1].cur = mic.map(|rx| Box::new(ClipPlayer::mic(rx)));
        Ok(m)
    }

    pub fn pos(&self) -> u64 {
        self.pos
    }

    /// Frames the mix comes late, by the plug-ins in it.
    pub fn late(&mut self) -> usize {
        let strips = &self.strips;
        self.bay.plan(|i| strips[i].chain.latency());
        self.bay.late()
    }

    /// One block of at most [`BLOCK`] frames that does not cross a multiple
    /// of [`BLOCK`] or the loop's end; the mix goes into `l`/`r`.
    fn block(&mut self, n: usize, l: &mut [f32; BLOCK], r: &mut [f32; BLOCK]) {
        // Automation is read on the grid of blocks, however they are cut.
        let beat = (self.pos - self.pos % BLOCK as u64) as f64 / self.spb;
        let stop = self.loop_end.map_or(i64::MAX, |e| e as i64);
        if self.listen.is_some() {
            self.heard = [0.0; BLOCK];
        }
        for s in &mut self.strips {
            s.l[..n].fill(0.0);
            s.r[..n].fill(0.0);
        }
        for slot in self.slots.iter_mut().filter(|s| !s.empty()) {
            let Some(strip) = self.strips.get_mut(slot.track as usize) else { continue };
            if strip.is_idle() || !strip.is_live() {
                for p in [&mut slot.cur, &mut slot.tail].into_iter().flatten() {
                    p.park(n);
                }
                if let Some(Some(p)) = slot.next.as_mut().filter(|_| slot.fading) {
                    p.park(n);
                }
                if slot.fading {
                    slot.fade = FADE;
                }
                continue;
            }
            let (sl, sr) = (&mut strip.l[..n], &mut strip.r[..n]);
            if let Some(p) = &mut slot.tail {
                p.pull(stop, sl, sr);
            }
            if !slot.fading {
                if let Some(p) = &mut slot.cur {
                    p.pull(stop, sl, sr);
                }
                continue;
            }
            let [a, b, c, d] = &mut self.scratch;
            for x in [&mut *a, &mut *b, &mut *c, &mut *d] {
                x[..n].fill(0.0);
            }
            if let Some(p) = &mut slot.cur {
                p.pull(stop, &mut a[..n], &mut b[..n]);
            }
            if let Some(Some(p)) = &mut slot.next {
                p.pull(stop, &mut c[..n], &mut d[..n]);
            }
            // Written so that two versions that sound the same (a clip and
            // its recording) cross over without changing a bit.
            for i in 0..n {
                let t = ((slot.fade + i as u32) as f32 / FADE as f32).min(1.0);
                sl[i] += a[i] + (c[i] - a[i]) * t;
                sr[i] += b[i] + (d[i] - b[i]) * t;
            }
            slot.fade += n as u32;
        }
        self.missed += self.slots.iter_mut().filter_map(|s| s.cur.as_mut()).map(|p| p.take_missed() as u64).sum::<u64>();
        self.buses.clear(n);
        self.bay.clear(n);
        let strips = &self.strips;
        self.bay.plan(|i| strips[i].chain.latency());
        for k in 0..self.strips.len() {
            let at = self.bay.order()[k];
            let s = &mut self.strips[at];
            let (live, idle) = (s.is_live(), s.is_idle());
            let (sl, sr) = (&mut s.l[..n], &mut s.r[..n]);
            self.bay.take(at, sl, sr);
            if let Some(dj) = &mut self.dj {
                if let Some(t) = dj.tracks.get_mut(at) {
                    t.process(&self.dj_vals.tracks[at], self.dj_vals.master.cross, self.clock, self.spb, self.sr as f32, sl, sr);
                }
            }
            if idle {
                for p in [s.rec.as_mut(), s.rec_next.as_mut().filter(|_| s.rec_fading).and_then(|p| p.as_mut())].into_iter().flatten() {
                    p.park(n);
                }
                if s.rec_fading {
                    s.rec_fade = FADE;
                }
                continue;
            }
            if !live {
            } else if let Some((next, done)) = &mut s.next {
                let [a, b, ..] = &mut self.scratch;
                a[..n].copy_from_slice(sl);
                b[..n].copy_from_slice(sr);
                next.process_in(&self.bay, at, beat, &mut a[..n], &mut b[..n]);
                s.chain.process_in(&self.bay, at, beat, sl, sr);
                for i in 0..n {
                    let t = ((*done + i as u32) as f32 / FADE as f32).min(1.0);
                    sl[i] += (a[i] - sl[i]) * t;
                    sr[i] += (b[i] - sr[i]) * t;
                }
                *done += n as u32;
            } else {
                s.chain.process_in(&self.bay, at, beat, sl, sr);
            }
            if s.rec.is_some() || s.rec_fading {
                let [a, b, c, d] = &mut self.scratch;
                for x in [&mut *a, &mut *b, &mut *c, &mut *d] {
                    x[..n].fill(0.0);
                }
                match &mut s.rec {
                    Some(p) => {
                        p.pull(stop, &mut a[..n], &mut b[..n]);
                        self.missed += p.take_missed() as u64;
                    }
                    None => {
                        a[..n].copy_from_slice(sl);
                        b[..n].copy_from_slice(sr);
                    }
                }
                if s.rec_fading {
                    match &mut s.rec_next {
                        Some(Some(p)) => {
                            p.pull(stop, &mut c[..n], &mut d[..n]);
                        }
                        _ => {
                            c[..n].copy_from_slice(sl);
                            d[..n].copy_from_slice(sr);
                        }
                    }
                    for i in 0..n {
                        let t = ((s.rec_fade + i as u32) as f32 / FADE as f32).min(1.0);
                        a[i] += (c[i] - a[i]) * t;
                        b[i] += (d[i] - b[i]) * t;
                    }
                    s.rec_fade += n as u32;
                }
                sl.copy_from_slice(&a[..n]);
                sr.copy_from_slice(&b[..n]);
            }
            self.bay.tap(at, sl, sr);
            if self.listen == Some(at) {
                for (h, (a, b)) in self.heard.iter_mut().zip(sl.iter().zip(&*sr)) {
                    *h = (a + b) * 0.5;
                }
            }
            if s.fader.is_shut() {
                continue;
            }
            s.fader.ready(beat, s.chain.heard(), &mut self.bay, at);
            self.bay.give(at, true, sl, sr);
            let p = self.bay.mix(at, &mut s.fader, self.pos, sl, sr, &mut self.buses);
            self.bay.give(at, false, sl, sr);
            s.peak = s.peak.max(p);
        }
        let p = self.returns.process(n, &mut self.buses, None);
        self.ret_peak = (self.ret_peak.0.max(p.0), self.ret_peak.1.max(p.1));
        l[..n].copy_from_slice(&self.buses.sum[0][..n]);
        r[..n].copy_from_slice(&self.buses.sum[1][..n]);
        if let Some(dj) = &mut self.dj {
            dj.master.process(&self.dj_vals.master, self.spb, self.sr as f32, &mut l[..n], &mut r[..n]);
        }
        self.pos += n as u64;
        self.clock += n as u64;
    }

    /// Frames until something must happen between two blocks.
    fn until_event(&self) -> u64 {
        let mut n = BLOCK as u64 - self.pos % BLOCK as u64;
        if let Some(e) = self.loop_end.filter(|e| *e > self.pos) {
            n = n.min(e - self.pos);
        }
        for s in self.slots.iter().filter(|s| s.next.is_some() && !s.fading && s.at > self.clock) {
            n = n.min(s.at - self.clock);
        }
        for s in self.strips.iter().filter(|s| s.rec_next.is_some() && !s.rec_fading && s.rec_at > self.clock) {
            n = n.min(s.rec_at - self.clock);
        }
        n
    }

    /// Crossfades over, loops back, starts what is due.
    fn events(&mut self, trash: &mut Producer<Trash>) {
        for i in 0..self.slots.len() {
            let clock = self.clock;
            let s = &mut self.slots[i];
            if s.empty() {
                continue;
            }
            if s.tail.as_ref().is_some_and(|t| t.is_silent()) {
                throw(trash, s.tail.take().map(Trash::Clip));
            }
            if s.fading && s.fade >= FADE {
                throw(trash, s.cur.take().map(Trash::Clip));
                s.cur = s.next.take().flatten();
                s.fading = false;
            } else if s.next.is_some() && !s.fading && s.at <= clock {
                if s.launch {
                    s.launch = false;
                    if let Some(mut old) = s.cur.take() {
                        // Past the last frame of an endless loop nothing
                        // starts again: it rings out.
                        old.release();
                        old.place(i64::MAX / 4, 0);
                        throw(trash, s.tail.replace(old).map(Trash::Clip));
                    }
                    s.cur = s.next.take().flatten();
                    s.scene = s.next_scene;
                    s.next_scene = 0;
                } else {
                    s.fading = true;
                    s.fade = 0;
                }
            }
        }
        for s in &mut self.strips {
            if s.rec_fading && s.rec_fade >= FADE {
                throw(trash, s.rec.take().map(Trash::Clip));
                s.rec = s.rec_next.take().flatten();
                s.rec_fading = false;
            } else if s.rec_next.is_some() && !s.rec_fading && s.rec_at <= self.clock {
                (s.rec_fading, s.rec_fade) = (true, 0);
            }
            if s.next.as_ref().is_some_and(|(_, done)| *done >= FADE) {
                if let Some((next, _)) = s.next.take() {
                    throw(trash, Some(Trash::Chain(std::mem::replace(&mut s.chain, next))));
                }
            }
        }
        if self.loop_end.is_some_and(|e| self.pos >= e) {
            self.jump(0);
        }
    }

    fn jump(&mut self, to: u64) {
        self.pos = to;
        for s in &mut self.slots {
            for p in [&mut s.cur, &mut s.tail].into_iter().flatten() {
                p.jump(to as i64);
            }
            if let Some(Some(p)) = s.next.as_mut().filter(|_| s.fading) {
                p.jump(to as i64);
            }
        }
        for s in &mut self.strips {
            s.fader.rewind();
            for p in [s.rec.as_mut(), s.rec_next.as_mut().filter(|_| s.rec_fading).and_then(|p| p.as_mut())].into_iter().flatten() {
                p.jump(to as i64);
            }
        }
    }

    /// Adds the next `l.len()` frames.
    fn render(&mut self, l: &mut [f32], r: &mut [f32], trash: &mut Producer<Trash>) {
        let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
        let mut i = 0;
        while i < l.len() {
            self.events(trash);
            let n = self.until_event().min((l.len() - i) as u64) as usize;
            self.block(n, &mut a, &mut b);
            let mut peak = 0.0f32;
            for k in 0..n {
                l[i + k] += a[k];
                r[i + k] += b[k];
                peak = peak.max(a[k].abs()).max(b[k].abs());
            }
            self.quiet = if peak < 1e-5 { self.quiet.saturating_add(n as u32) } else { 0 };
            i += n;
        }
    }

    /// Being recorded: no end.
    pub fn go_on(&mut self) {
        self.end = u64::MAX / 2;
    }

    /// Past its end, and silent or 4 seconds on.
    fn is_over(&self) -> bool {
        self.loop_end.is_none_or(|e| self.pos > e) && self.pos >= self.end && (self.quiet as f64 > 0.3 * self.sr || self.pos as f64 >= self.end as f64 + END_TAIL * self.sr)
    }

    /// The offline render of the whole timeline: the mix before the master.
    pub fn render_offline(&mut self, frames: usize) -> (Vec<f32>, Vec<f32>) {
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
        let mut i = 0;
        while i < frames {
            let n = BLOCK.min(frames - i);
            self.block(n, &mut a, &mut b);
            l[i..i + n].copy_from_slice(&a[..n]);
            r[i..i + n].copy_from_slice(&b[..n]);
            i += n;
        }
        (l, r)
    }

    fn param(&mut self, p: Param) {
        let strip = |s: &mut Vec<Strip>, t: u8, f: &mut dyn FnMut(&mut Strip)| {
            if let Some(s) = s.get_mut(t as usize) {
                f(s);
            }
        };
        match p {
            Param::Level { track, v } => strip(&mut self.strips, track, &mut |s| s.fader.set_level(v as f64)),
            Param::Pan { track, v } => strip(&mut self.strips, track, &mut |s| s.fader.set_pan(v as f64)),
            Param::SendReverb { track, v } => {
                self.returns.reverb_on |= v > 0.0;
                strip(&mut self.strips, track, &mut |s| s.fader.sends.reverb = v as f64);
            }
            Param::SendDelay { track, v } => {
                self.returns.delay_on |= v > 0.0;
                strip(&mut self.strips, track, &mut |s| s.fader.sends.delay = v as f64);
            }
            Param::To { track, nth, v } => self.bay.set(track as usize, nth as usize, v),
            Param::Open { track, on } => strip(&mut self.strips, track, &mut |s| s.fader.set_open(on)),
            Param::TrackFx { track, slot, key, v } => strip(&mut self.strips, track, &mut |s| {
                s.chain.set_param(slot as usize, key, v);
                if let Some((n, _)) = &mut s.next {
                    n.set_param(slot as usize, key, v);
                }
            }),
            Param::ClipGain { slot, db } => self.each(slot, |c| c.set_gain_db(db)),
            Param::Voice { slot, voice, key, v } => self.each(slot, |c| c.set_param(voice as usize, key, v)),
            Param::VoiceFx { slot, voice, fx, key, v } => self.each(slot, |c| c.set_fx(voice as usize, fx as usize, key, v)),
            Param::Module { slot, voice, module, key, v } => self.each(slot, |c| c.set_module(voice as usize, module as usize, key, v)),
            Param::Reverb { key, v } => self.returns.set_reverb(key, v),
            Param::Delay { key, v } => self.returns.set_delay(key, v),
            Param::Master { .. } | Param::MasterFx { .. } => {}
        }
    }

    fn each(&mut self, slot: SlotId, f: impl Fn(&mut ClipPlayer)) {
        if let Some(s) = self.slots.get_mut(slot as usize) {
            for p in [s.cur.as_mut(), s.next.as_mut().and_then(|n| n.as_mut())].into_iter().flatten() {
                f(p);
            }
        }
    }

    /// Puts a clip's new version in line; it comes back when it is late.
    fn set_clip(&mut self, slot: SlotId, track: u8, player: Option<Box<ClipPlayer>>, at: u64, trash: &mut Producer<Trash>) -> Option<Option<Box<ClipPlayer>>> {
        let Some(s) = self.slots.get_mut(slot as usize) else { return Some(player) };
        let due = at.saturating_sub(self.clock);
        let mut frame = self.pos + due;
        if let Some(e) = self.loop_end.filter(|e| frame >= *e) {
            frame -= e;
        }
        if player.as_ref().is_some_and(|p| at < self.clock || p.frame() != frame as i64) {
            return Some(player);
        }
        if s.launch {
            // A launch is waiting for its bar: it stays, with the new sound.
            throw(trash, player.map(Trash::Clip));
            return None;
        }
        if s.fading {
            // One crossfade at a time: the one running ends here.
            throw(trash, s.cur.take().map(Trash::Clip));
            s.cur = s.next.take().flatten();
            s.fading = false;
        }
        throw(trash, s.next.take().flatten().map(Trash::Clip));
        if s.cur.is_none() {
            s.track = track;
        } else if s.track != track {
            // Another track: no crossfade across strips.
            throw(trash, s.cur.take().map(Trash::Clip));
            s.track = track;
        }
        (s.next, s.at) = (Some(player), at);
        None
    }

    /// The same for a whole track: its recording, or its inserts (run up to
    /// `at`) to go on live. Gives back what came too late.
    #[allow(clippy::type_complexity)]
    fn set_track(&mut self, track: u8, player: Option<Box<ClipPlayer>>, chain: Option<Box<Chain>>, at: u64, trash: &mut Producer<Trash>) -> Option<(Option<Box<ClipPlayer>>, Option<Box<Chain>>)> {
        let Some(s) = self.strips.get_mut(track as usize) else { return Some((player, chain)) };
        let mut frame = self.pos + at.saturating_sub(self.clock);
        if let Some(e) = self.loop_end.filter(|e| frame >= *e) {
            frame -= e;
        }
        if at < self.clock || player.as_ref().is_some_and(|p| p.frame() != frame as i64) {
            return Some((player, chain));
        }
        if s.rec_fading {
            throw(trash, s.rec.take().map(Trash::Clip));
            s.rec = s.rec_next.take().flatten();
            s.rec_fading = false;
        }
        throw(trash, s.rec_next.take().flatten().map(Trash::Clip));
        if player.is_none() && s.rec.is_none() {
            // Live already.
            throw(trash, chain.map(Trash::Chain));
            return None;
        }
        if let Some(c) = chain {
            // Not heard until the crossfade: it can take its place at once.
            throw(trash, Some(Trash::Chain(std::mem::replace(&mut s.chain, c))));
            throw(trash, s.next.take().map(|(c, _)| Trash::Chain(c)));
        }
        (s.rec_next, s.rec_at) = (Some(player), at);
        None
    }

    /// The next bar line of the launcher's clock.
    fn next_bar(&self) -> u64 {
        self.clock.div_ceil(self.bar) * self.bar
    }

    /// Where the next launched loop starts.
    fn next_launch(&self) -> u64 {
        self.clock.div_ceil(self.quant) * self.quant
    }

    /// Gives a launcher's mixer its live effects.
    pub fn enable_dj(&mut self) {
        self.dj = Some(Box::new(crate::dj::Dj::new(self.strips.len(), self.spb, self.sr)));
    }

    /// The live knobs moved: echo and reverb are the sends, turned up.
    fn set_dj(&mut self, vals: &crate::dj::Vals) {
        self.dj_vals = *vals;
        for (s, v) in self.strips.iter_mut().zip(&vals.tracks) {
            s.fader.boost.reverb = v.reverb as f64;
            s.fader.boost.delay = v.echo as f64;
            self.returns.reverb_on |= v.reverb > 0.0;
            self.returns.delay_on |= v.echo > 0.0;
        }
    }

    fn launch(&mut self, track: u8, scene: u16, player: Option<Box<ClipPlayer>>, now: bool, trash: &mut Producer<Trash>) {
        let at = if now { self.clock } else { self.next_launch() };
        let (pos, clock) = (self.pos, self.clock);
        let Some(s) = self.slots.get_mut(track as usize) else {
            throw(trash, player.map(Trash::Clip));
            return;
        };
        if s.fading {
            throw(trash, s.cur.take().map(Trash::Clip));
            s.cur = s.next.take().flatten();
            s.fading = false;
        }
        throw(trash, s.next.take().flatten().map(Trash::Clip));
        let player = player.map(|mut p| {
            // Placed so that it is on its first frame when its bar comes.
            let start = (pos + (at - clock)) as i64;
            p.place(start, start);
            p
        });
        s.track = track;
        s.next = Some(player);
        s.next_scene = scene;
        s.at = at;
        s.launch = true;
    }

    fn sounds(&self) -> bool {
        self.slots.iter().any(|s| !s.empty())
    }

    fn take_peak(&mut self, track: usize) -> f32 {
        self.strips.get_mut(track).map_or(0.0, |s| std::mem::take(&mut s.peak))
    }
}

/* ── previews ───────────────────────────────────────────────── */

/// A pattern or a file heard on its own, through its own master section.
pub struct Preview {
    mixer: Mixer,
    master: Master,
}

impl Preview {
    pub fn new(a: &Arrangement, looped: bool, at: f64, sr: f64, resolver: &dyn crate::audio::AudioResolver) -> Result<Preview, String> {
        let mixer = Mixer::new(&MixerSpec { arr: a, sr, beat: at, preroll: 2.0, looped, live: true, slots: None, stems: None, tracks: None, resolver })?;
        // A file plays to its end, whatever the arrangement's length.
        let mut mixer = mixer;
        for p in mixer.slots.iter().filter_map(|s| s.cur.as_ref()) {
            mixer.end = mixer.end.max(p.end().max(0) as u64);
        }
        Ok(Preview { mixer, master: Master::new(a, sr)? })
    }
}

struct Deckful {
    cur: Option<Box<Preview>>,
    /// Takes over when `cur` reaches a frame.
    next: Option<(Box<Preview>, u64)>,
    /// The one before, fading out.
    old: Option<Box<Preview>>,
    fade: u32,
}

impl Deckful {
    /// The one playing fades out, `p` starts.
    fn replace(&mut self, p: Option<Box<Preview>>, trash: &mut Producer<Trash>) {
        if let Some(old) = std::mem::replace(&mut self.cur, p) {
            throw(trash, self.old.replace(old).map(Trash::Preview));
        }
        self.fade = 0;
    }
}

/* ── the engine ─────────────────────────────────────────────── */

/// What the audio thread says of itself after each render, to be published.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Telemetry {
    pub playing: bool,
    pub pos: u64,
    pub clock: u64,
    pub loop_end: u64,
    /// Frames of the count-in left.
    pub count: u64,
    /// Frames per beat of the arrangement playing.
    pub spb: f64,
    pub launcher: bool,
    pub launcher_pos: u64,
    pub launcher_clock: u64,
    /// The editor's preview: its position, or none.
    pub preview: Option<u64>,
    pub note: bool,
    /// Frames of recordings that were not rendered in time.
    pub missed: u64,
}

/// Everything heard, run by the audio thread.
pub struct LiveEngine {
    sr: f64,
    arr: Option<Box<Mixer>>,
    /// The arrangement before a stop or a swap, fading out.
    arr_old: Option<(Box<Mixer>, u32)>,
    /// A rebuilt arrangement waiting for its clock.
    arr_next: Option<(Box<Mixer>, u64)>,
    arr_fade: u32,
    launcher: Option<Box<Mixer>>,
    launcher_old: Option<(Box<Mixer>, u32)>,
    launching: bool,
    /// Where the launcher's live knobs stand: they outlast its mixers.
    dj: crate::dj::Vals,
    /// The launcher's clock at which they all go back to rest.
    drop_at: Option<u64>,
    quant: f32,
    previews: [Deckful; 2],
    /// The armed track and its place; the one before, fading out.
    hand: Option<(Box<Mixer>, u8)>,
    hand_old: Option<(Box<Mixer>, u32)>,
    /// Frames of the count-in left, of how many.
    count: (u64, u64),
    master: Box<Master>,
    master_old: Option<(Box<Master>, u32)>,
    chain_next: Option<(Box<Chain>, u32)>,
    metronome: bool,
    click: Click,
    /// The last stop: a `Play` asked before it is not played.
    pub gen: u32,
    out_peak: (f32, f32),
    /// What the window draws a spectrum from.
    pub scope: std::sync::Arc<crate::scope::Scope>,
    trash: Producer<Trash>,
    /// Frames of silence since the last sound.
    idle: u64,
}

/// Leaves a box to be freed elsewhere. A full ring (nobody empties it) means
/// a leak rather than a `free` on the audio thread.
fn throw(trash: &mut Producer<Trash>, t: Option<Trash>) {
    if let Some(t) = t {
        if let Err(t) = trash.push(t) {
            std::mem::forget(t);
        }
    }
}

/// The metronome's click: a sine burst, 1760 Hz on the bar and 880 Hz on
/// the other beats.
#[derive(Default)]
struct Click {
    phase: f64,
    step: f64,
    age: u32,
    on: bool,
}

impl Click {
    fn start(&mut self, accent: bool, sr: f64) {
        *self = Click { phase: 0.0, step: if accent { 1760.0 } else { 880.0 } / sr, age: 0, on: true };
    }

    fn tick(&mut self, sr: f64) -> f32 {
        if !self.on {
            return 0.0;
        }
        let t = self.age as f64 / sr;
        self.age += 1;
        // 2 ms up to 0.25, then exponentially down to nothing at 60 ms.
        let env = if t < 0.002 {
            0.0001 * (2500.0f64).powf(t / 0.002)
        } else {
            0.25 * (0.0004f64).powf((t - 0.002) / 0.058)
        };
        if t > 0.08 {
            self.on = false;
        }
        self.phase = (self.phase + self.step).fract();
        ((self.phase * std::f64::consts::TAU).sin() * env) as f32
    }
}

impl LiveEngine {
    pub fn new(sr: f64, trash: Producer<Trash>) -> LiveEngine {
        let a = Arrangement::default();
        LiveEngine {
            sr,
            arr: None,
            arr_old: None,
            arr_next: None,
            arr_fade: FADE,
            launcher: None,
            launcher_old: None,
            launching: false,
            dj: crate::dj::Vals::default(),
            drop_at: None,
            quant: 4.0,
            previews: [0, 1].map(|_| Deckful { cur: None, next: None, old: None, fade: 0 }),
            hand: None,
            hand_old: None,
            count: (0, 0),
            master: Box::new(Master::new(&a, sr).expect("the plain master has no effects")),
            master_old: None,
            chain_next: None,
            metronome: false,
            click: Click::default(),
            gen: 0,
            out_peak: (0.0, 0.0),
            scope: Default::default(),
            trash,
            idle: u64::MAX / 2,
        }
    }

    /// Nothing plays and the last tail is out: the device can go.
    pub fn is_idle(&self) -> bool {
        self.arr.is_none() && self.arr_old.is_none() && !self.launching && self.launcher_old.is_none() && self.previews.iter().all(|p| p.cur.is_none() && p.old.is_none() && p.next.is_none())
            && self.hand_old.is_none()
            // An armed track keeps the device open while it is being played,
            // so that the next key is heard at once.
            && self.idle as f64 > self.sr * if self.hand.is_some() { HAND_REST } else { 0.05 }
    }

    /// A track is armed: what is played by hand must be heard soon.
    pub fn is_by_hand(&self) -> bool {
        self.hand.is_some()
    }

    fn set_hand(&mut self, hand: Option<(Box<Mixer>, u8)>) {
        let mut hand = hand;
        if let Some((new, track)) = &mut hand {
            self.idle = 0;
            // The same track, set differently: the keys that are down stay so.
            if let Some((old, _)) = self.hand.as_ref().filter(|(_, t)| t == track) {
                if let (Some(n), Some(o)) = (&mut new.slots[0].cur, &old.slots[0].cur) {
                    n.take_over(o);
                }
            }
        }
        if let Some((old, _)) = std::mem::replace(&mut self.hand, hand) {
            throw(&mut self.trash, self.hand_old.replace((old, 0)).map(|(m, _)| Trash::Mixer(m)));
        }
    }

    fn stop_arrangement(&mut self) {
        if let Some((m, _)) = self.arr_next.take() {
            throw(&mut self.trash, Some(Trash::Mixer(m)));
        }
        if let Some(m) = self.arr.take() {
            if let Some((o, _)) = self.arr_old.replace((m, 0)) {
                throw(&mut self.trash, Some(Trash::Mixer(o)));
            }
        }
    }

    pub fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Play { mixer, gen, count } => {
                if gen != self.gen {
                    throw(&mut self.trash, Some(Trash::Mixer(mixer)));
                    return;
                }
                self.stop_arrangement();
                let wait = (count as f64 * mixer.spb).round() as u64;
                self.count = (wait, wait);
                self.arr = Some(mixer);
                self.arr_fade = 0;
            }
            Cmd::Hand(h) => self.set_hand(h),
            Cmd::Strike(s) => {
                self.idle = 0;
                if let Some((m, _)) = &mut self.hand {
                    m.each(0, |c| c.strike(s));
                }
            }
            Cmd::LetGo => {
                if let Some((m, _)) = &mut self.hand {
                    m.each(0, |c| c.release());
                }
            }
            Cmd::Swap { mixer, at, gen } => match &self.arr {
                Some(cur) if gen == self.gen => {
                    if at < cur.clock {
                        throw(&mut self.trash, Some(Trash::LateMixer(mixer)));
                    } else if let Some((m, _)) = self.arr_next.replace((mixer, at)) {
                        throw(&mut self.trash, Some(Trash::Mixer(m)));
                    }
                }
                _ => throw(&mut self.trash, Some(Trash::Mixer(mixer))),
            },
            Cmd::Stop { gen } => {
                self.gen = gen;
                self.stop_arrangement();
                self.click.on = false;
            }
            Cmd::Loop(end) => {
                for m in [self.arr.as_mut(), self.arr_next.as_mut().map(|(m, _)| m)].into_iter().flatten() {
                    m.loop_end = end.filter(|e| *e > m.pos);
                }
            }
            Cmd::End(end) => {
                for m in [self.arr.as_mut(), self.arr_next.as_mut().map(|(m, _)| m)].into_iter().flatten() {
                    m.end = end;
                }
            }
            Cmd::Clip { deck, slot, track, player, at, tag } => {
                let deck_mixer = match deck {
                    Deck::Arranger => self.arr.as_mut(),
                    Deck::Launcher => self.launcher.as_mut(),
                    Deck::Hand => None,
                };
                let back = match deck_mixer {
                    Some(m) => m.set_clip(slot, track, player, at, &mut self.trash),
                    None => Some(player),
                };
                if let Some(player) = back {
                    throw(&mut self.trash, Some(Trash::LateClip { deck, slot, tag, player }));
                }
            }
            Cmd::Chain { track, chain } => {
                if let Some(s) = self.arr.as_mut().and_then(|m| m.strips.get_mut(track as usize)) {
                    // One still fading in is as good as in.
                    if let Some((n, _)) = s.next.replace((chain, 0)) {
                        throw(&mut self.trash, Some(Trash::Chain(std::mem::replace(&mut s.chain, n))));
                    }
                } else {
                    throw(&mut self.trash, Some(Trash::Chain(chain)));
                }
            }
            Cmd::Track { track, player, chain, at, tag } => {
                let back = match self.arr.as_mut() {
                    Some(m) => m.set_track(track, player, chain, at, &mut self.trash),
                    None => Some((player, chain)),
                };
                if let Some((player, chain)) = back {
                    throw(&mut self.trash, Some(Trash::LateTrack { track, tag, player, chain }));
                }
            }
            Cmd::Lanes { track, lanes } => {
                let mut lanes = lanes;
                if let Some(m) = self.arr.as_mut() {
                    let (r, d) = lanes.feeds();
                    m.returns.reverb_on |= r;
                    m.returns.delay_on |= d;
                    if let Some(s) = m.strips.get_mut(track as usize) {
                        std::mem::swap(&mut s.fader.lanes, &mut *lanes);
                    }
                }
                throw(&mut self.trash, Some(Trash::Lanes(lanes)));
            }
            Cmd::MasterChain(c) => {
                if let Some((n, _)) = self.chain_next.replace((c, 0)) {
                    let old = std::mem::replace(&mut self.master.chain, n);
                    throw(&mut self.trash, Some(Trash::Chain(old)));
                }
            }
            Cmd::MasterLanes(l) => {
                let old = self.master.set_lanes(l);
                throw(&mut self.trash, Some(Trash::MasterLanes(old)));
            }
            Cmd::Master(m) => {
                let old = std::mem::replace(&mut self.master, m);
                if let Some((o, _)) = self.master_old.replace((old, 0)) {
                    throw(&mut self.trash, Some(Trash::Master(o)));
                }
                if let Some((n, _)) = self.chain_next.take() {
                    throw(&mut self.trash, Some(Trash::Chain(n)));
                }
            }
            Cmd::Launcher(mut m) => {
                self.launching = false;
                self.drop_at = None;
                m.set_dj(&self.dj);
                m.quant = (self.quant as f64 * m.spb).round().max(1.0) as u64;
                if let Some(old) = self.launcher.replace(m) {
                    if let Some((o, _)) = self.launcher_old.replace((old, 0)) {
                        throw(&mut self.trash, Some(Trash::Mixer(o)));
                    }
                }
            }
            Cmd::Launch { track, scene, player } => match self.launcher.as_mut() {
                Some(m) => {
                    if !self.launching {
                        self.launching = true;
                        m.pos = 0;
                        m.clock = 0;
                    }
                    m.launch(track, scene + 1, Some(player), false, &mut self.trash);
                }
                None => throw(&mut self.trash, Some(Trash::Clip(player))),
            },
            Cmd::LaunchStop { track, now } => {
                if let Some(m) = self.launcher.as_mut().filter(|_| self.launching) {
                    // One not started yet is dropped at once.
                    let waiting = m.slots.get(track as usize).is_some_and(|s| s.cur.is_none());
                    m.launch(track, 0, None, now || waiting, &mut self.trash);
                }
            }
            Cmd::LaunchStopAll => {
                if let Some(m) = self.launcher.as_mut().filter(|_| self.launching) {
                    for t in 0..m.strips.len() {
                        m.launch(t as u8, 0, None, true, &mut self.trash);
                    }
                    self.click.on = false;
                }
            }
            Cmd::Preview { which, preview, at } => {
                let d = &mut self.previews[which as usize & 1];
                throw(&mut self.trash, d.next.take().map(|(p, _)| Trash::Preview(p)));
                match at {
                    Some(at) if d.cur.is_some() => d.next = Some((preview, at)),
                    // The one it was to follow has ended.
                    Some(_) => throw(&mut self.trash, Some(Trash::Preview(preview))),
                    None => d.replace(Some(preview), &mut self.trash),
                }
            }
            Cmd::PreviewStop { which } => {
                let d = &mut self.previews[which as usize & 1];
                throw(&mut self.trash, d.next.take().map(|(p, _)| Trash::Preview(p)));
                d.replace(None, &mut self.trash);
            }
            Cmd::Metronome(on) => self.metronome = on,
            Cmd::Dj { track, key, v } => {
                self.dj.set(track, key, v);
                if let Some(m) = &mut self.launcher {
                    m.set_dj(&self.dj);
                }
            }
            Cmd::DjDrop => match self.launcher.as_ref().filter(|_| self.launching) {
                Some(m) => self.drop_at = Some(m.next_bar()),
                None => self.dj.rest(),
            },
            Cmd::Quant(beats) => {
                self.quant = beats.clamp(0.25, 16.0);
                if let Some(m) = &mut self.launcher {
                    m.quant = (self.quant as f64 * m.spb).round().max(1.0) as u64;
                }
            }
            Cmd::Trim(db) => {
                let at_once = self.is_idle();
                self.master.set_trim(db_to_gain(db) as f64, at_once);
            }
            Cmd::Param(deck, p) => match (deck, p) {
                (Deck::Arranger, Param::Master { key, v }) => self.master.set(key, v),
                (Deck::Arranger, Param::MasterFx { slot, key, v }) => {
                    self.master.chain.set_param(slot as usize, key, v);
                    if let Some((c, _)) = &mut self.chain_next {
                        c.set_param(slot as usize, key, v);
                    }
                }
                (Deck::Arranger, p) => {
                    for m in [self.arr.as_mut(), self.arr_next.as_mut().map(|(m, _)| m)].into_iter().flatten() {
                        m.param(p);
                    }
                }
                (Deck::Hand, p) => {
                    if let Some((m, _)) = &mut self.hand {
                        m.param(p);
                    }
                }
                (Deck::Launcher, p) => {
                    if let Some(m) = &mut self.launcher {
                        m.param(p);
                    }
                }
            },
        }
    }

    /// Clicks for the beats that start in `pos..pos + n` of a deck; the
    /// frames before the first are returned to be rendered first.
    fn beat_in(pos: u64, n: usize, spb: f64) -> Option<(usize, bool)> {
        let beat = (pos as f64 / spb - 1e-9).ceil().max(0.0);
        let at = (beat * spb).round() as u64;
        (at >= pos && at < pos + n as u64).then(|| ((at - pos) as usize, beat as u64 % 4 == 0))
    }

    /// The next `l.len()` frames, at most [`BLOCK`].
    fn block(&mut self, l: &mut [f32], r: &mut [f32]) {
        let n = l.len();
        l.fill(0.0);
        r.fill(0.0);
        let mut beat = None;
        let mut master_pos = 0;
        let spot = self.scope.wanted();
        if let Some((h, _)) = &mut self.hand {
            let song = match (&self.arr, &self.launcher) {
                (Some(m), _) => Some((m.pos as f64 - self.count.0 as f64) / m.spb),
                (_, Some(m)) if self.launching => Some(m.pos as f64 / m.spb),
                _ => None,
            };
            let spb = h.spb;
            if let Some(p) = &mut h.slots[0].cur {
                p.follow(song, spb);
            }
        }
        // The arrangement.
        if self.arr_next.as_ref().zip(self.arr.as_ref()).is_some_and(|((_, at), cur)| *at <= cur.clock) {
            if let Some((mut next, at)) = self.arr_next.take() {
                next.clock = at;
                if let Some(old) = self.arr.replace(next) {
                    if let Some((o, _)) = self.arr_old.replace((old, 0)) {
                        throw(&mut self.trash, Some(Trash::Mixer(o)));
                    }
                }
                self.arr_fade = 0;
            }
        }
        if let Some((m, (left, of))) = self.arr.as_ref().zip(Some(self.count)).filter(|(_, (left, _))| *left > 0) {
            // The count-in: only the metronome.
            master_pos = m.pos;
            beat = Self::beat_in(of - left, n, m.spb);
            self.count.0 = left.saturating_sub(n as u64);
        } else if let Some(m) = &mut self.arr {
            master_pos = m.pos;
            m.listen = match spot {
                Some(Spot::Track(Deck::Arranger, t)) => Some(t as usize),
                _ => None,
            };
            if self.metronome {
                beat = Self::beat_in(m.pos, n, m.spb);
            }
            if self.arr_fade >= FADE || m.pos == 0 && self.arr_old.is_none() {
                self.arr_fade = FADE;
                m.render(l, r, &mut self.trash);
            } else {
                let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
                m.render(&mut a[..n], &mut b[..n], &mut self.trash);
                for i in 0..n {
                    let t = ((self.arr_fade + i as u32) as f32 / FADE as f32).min(1.0);
                    l[i] += a[i] * t;
                    r[i] += b[i] * t;
                }
                self.arr_fade += n as u32;
            }
            if m.is_over() {
                let old = self.arr.take();
                throw(&mut self.trash, old.map(Trash::Mixer));
            }
        }
        if let Some((m, t)) = &mut self.hand {
            m.listen = (spot == Some(Spot::Track(Deck::Arranger, *t))).then_some(0);
            m.render(l, r, &mut self.trash);
        }
        for old in [&mut self.arr_old, &mut self.launcher_old, &mut self.hand_old] {
            let Some((m, done)) = old else { continue };
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            m.render(&mut a[..n], &mut b[..n], &mut self.trash);
            for i in 0..n {
                let t = 1.0 - ((*done + i as u32) as f32 / FADE as f32).min(1.0);
                l[i] += a[i] * t;
                r[i] += b[i] * t;
            }
            *done += n as u32;
            if *done >= FADE {
                throw(&mut self.trash, old.take().map(|(m, _)| Trash::Mixer(m)));
            }
        }
        // The launcher.
        if self.launching {
            if let Some(m) = &mut self.launcher {
                if self.drop_at.is_some_and(|at| m.clock >= at) {
                    self.drop_at = None;
                    self.dj.rest();
                    m.set_dj(&self.dj);
                }
                m.listen = match spot {
                    Some(Spot::Track(Deck::Launcher, t)) => Some(t as usize),
                    _ => None,
                };
                if self.metronome && beat.is_none() && self.arr.is_none() {
                    beat = Self::beat_in(m.pos, n, m.spb);
                }
                m.render(l, r, &mut self.trash);
                if !m.sounds() {
                    self.launching = false;
                }
            }
        }
        // The previews, each through its own master section.
        for d in &mut self.previews {
            if d.next.as_ref().zip(d.cur.as_ref()).is_some_and(|((_, at), cur)| cur.mixer.pos >= *at) {
                if let Some((next, _)) = d.next.take() {
                    d.replace(Some(next), &mut self.trash);
                }
            } else if d.cur.is_none() {
                throw(&mut self.trash, d.next.take().map(|(p, _)| Trash::Preview(p)));
            }
            for (p, old) in [(&mut d.old, true), (&mut d.cur, false)] {
                let Some(v) = p else { continue };
                let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
                let pos = v.mixer.pos;
                v.mixer.render(&mut a[..n], &mut b[..n], &mut self.trash);
                v.master.pre(pos, &mut a[..n], &mut b[..n]);
                v.master.limit(&mut a[..n], &mut b[..n]);
                for i in 0..n {
                    let t = if old { 1.0 - ((d.fade + i as u32) as f32 / FADE as f32).min(1.0) } else { 1.0 };
                    l[i] += a[i] * t;
                    r[i] += b[i] * t;
                }
                if v.mixer.is_over() || old && d.fade + n as u32 >= FADE {
                    throw(&mut self.trash, p.take().map(Trash::Preview));
                }
            }
            d.fade = d.fade.saturating_add(n as u32);
        }
        if let Some((at, accent)) = beat {
            for i in 0..n {
                if i == at {
                    self.click.start(accent, self.sr);
                }
                let c = self.click.tick(self.sr);
                l[i] += c;
                r[i] += c;
            }
        } else if self.click.on {
            for i in 0..n {
                let c = self.click.tick(self.sr);
                l[i] += c;
                r[i] += c;
            }
        }
        // The master.
        if let Some((next, done)) = &mut self.chain_next {
            // Both chains run while one fades into the other.
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            a[..n].copy_from_slice(l);
            b[..n].copy_from_slice(r);
            let beat = self.master.beat(master_pos);
            next.process(beat, &mut a[..n], &mut b[..n]);
            self.master.chain.process(beat, l, r);
            for i in 0..n {
                let t = ((*done + i as u32) as f32 / FADE as f32).min(1.0);
                l[i] += (a[i] - l[i]) * t;
                r[i] += (b[i] - r[i]) * t;
            }
            *done += n as u32;
        }
        if let Some((old, done)) = &mut self.master_old {
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            a[..n].copy_from_slice(l);
            b[..n].copy_from_slice(r);
            old.pre(master_pos, &mut a[..n], &mut b[..n]);
            old.limit(&mut a[..n], &mut b[..n]);
            self.master.pre(master_pos, l, r);
            self.master.limit(l, r);
            for i in 0..n {
                let t = ((*done + i as u32) as f32 / FADE as f32).min(1.0);
                l[i] = a[i] + (l[i] - a[i]) * t;
                r[i] = b[i] + (r[i] - b[i]) * t;
            }
            *done += n as u32;
            if *done >= FADE {
                throw(&mut self.trash, self.master_old.take().map(|(m, _)| Trash::Master(m)));
            }
        } else if self.chain_next.is_some() {
            // The inserts were run above: only what follows them.
            self.master.pre_bus(master_pos, l, r);
            self.master.limit(l, r);
            if self.chain_next.as_ref().is_some_and(|(_, done)| *done >= FADE) {
                if let Some((next, _)) = self.chain_next.take() {
                    let old = std::mem::replace(&mut self.master.chain, next);
                    throw(&mut self.trash, Some(Trash::Chain(old)));
                }
            }
        } else {
            self.master.pre(master_pos, l, r);
            self.master.limit(l, r);
        }
        let mut peak = 0.0f32;
        for i in 0..n {
            self.out_peak.0 = self.out_peak.0.max(l[i].abs());
            self.out_peak.1 = self.out_peak.1.max(r[i].abs());
            peak = peak.max(l[i].abs()).max(r[i].abs());
        }
        if let Some(spot) = spot {
            let mut x = [0.0; BLOCK];
            if spot == Spot::Main {
                for (x, (a, b)) in x.iter_mut().zip(l.iter().zip(&*r)) {
                    *x = (a + b) * 0.5;
                }
            } else {
                for m in [self.arr.as_ref(), self.launcher.as_ref().filter(|_| self.launching), self.hand.as_ref().map(|h| &h.0)].into_iter().flatten().filter(|m| m.listen.is_some()) {
                    x.iter_mut().zip(&m.heard).for_each(|(x, h)| *x += h);
                }
            }
            self.scope.push(&x[..n]);
        }
        let busy = self.hand.as_ref().and_then(|(m, _)| m.slots[0].cur.as_ref()).is_some_and(|p| p.is_busy());
        self.idle = if peak < 1e-5 && !busy { self.idle.saturating_add(n as u64) } else { 0 };
    }

    /// The next `l.len()` frames.
    pub fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        let mut i = 0;
        while i < l.len() {
            // Blocks keep to the arrangement's grid, where its automation is
            // read, and stop where a rebuilt arrangement takes over.
            let mut n = BLOCK;
            if let Some(m) = &self.arr {
                n = BLOCK - (m.pos % BLOCK as u64) as usize;
                if self.count.0 > 0 {
                    n = n.min(self.count.0 as usize);
                }
                if let Some(e) = m.loop_end.filter(|e| *e > m.pos) {
                    n = n.min((e - m.pos) as usize);
                }
                if let Some((_, at)) = self.arr_next.as_ref().filter(|(_, at)| *at > m.clock) {
                    n = n.min((at - m.clock) as usize);
                }
            }
            let n = n.min(l.len() - i);
            self.block(&mut l[i..i + n], &mut r[i..i + n]);
            i += n;
        }
    }

    pub fn telemetry(&self) -> Telemetry {
        Telemetry {
            playing: self.arr.is_some(),
            pos: self.arr.as_ref().map_or(0, |m| m.pos),
            clock: self.arr.as_ref().map_or(0, |m| m.clock),
            loop_end: self.arr.as_ref().and_then(|m| m.loop_end).unwrap_or(0),
            count: if self.arr.is_some() { self.count.0 } else { 0 },
            spb: self.arr.as_ref().map_or(0.0, |m| m.spb),
            launcher: self.launching,
            launcher_pos: self.launcher.as_ref().map_or(0, |m| m.pos),
            launcher_clock: self.launcher.as_ref().map_or(0, |m| m.clock),
            preview: self.previews[0].cur.as_ref().map(|p| p.mixer.pos),
            note: self.previews[1].cur.is_some(),
            missed: [&self.arr, &self.launcher].into_iter().flatten().map(|m| m.missed).sum(),
        }
    }

    /// A launcher track: the scene playing and the one coming, plus one (0:
    /// none), and whether something is about to change.
    pub fn launch_state(&self, track: usize) -> (u16, u16, bool) {
        self.launcher.as_ref().filter(|_| self.launching).and_then(|m| m.slots.get(track)).map_or((0, 0, false), |s| (if s.cur.is_some() { s.scene } else { 0 }, s.next_scene, s.launch))
    }

    /// The timeline frame a launcher track's loop started at.
    pub fn launch_start(&self, track: usize) -> i64 {
        self.launcher.as_ref().and_then(|m| m.slots.get(track)).and_then(|s| s.cur.as_ref()).map_or(0, |p| p.start())
    }

    /// The peaks since the last call: a deck's track.
    pub fn take_peak(&mut self, deck: Deck, track: usize) -> f32 {
        let hand = match (&mut self.hand, deck) {
            (Some((m, t)), Deck::Arranger | Deck::Hand) if *t as usize == track => m.take_peak(0),
            _ => 0.0,
        };
        match deck {
            Deck::Arranger => self.arr.as_mut(),
            Deck::Launcher => self.launcher.as_mut(),
            Deck::Hand => None,
        }
        .map_or(0.0, |m| m.take_peak(track))
        .max(hand)
    }

    /// The peaks since the last call: the reverb and delay returns, the
    /// master's sides.
    pub fn take_peaks(&mut self) -> [f32; 4] {
        let r = self.arr.as_mut().map_or((0.0, 0.0), |m| std::mem::take(&mut m.ret_peak));
        let o = std::mem::take(&mut self.out_peak);
        [r.0, r.1, o.0, o.1]
    }
}
