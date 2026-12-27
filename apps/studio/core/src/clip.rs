//! One clip playing on the timeline: a pattern or an audio file, pulled a few
//! frames at a time.
//!
//! A clip renders in blocks of [`BLOCK`] frames counted from its own start,
//! whatever the size and phase of the caller's blocks, so its sound does not
//! depend on who asks: the offline render and live playback get the same
//! samples.

use std::sync::Arc;

use crate::dsp::util::db_to_gain;
use crate::dsp::BLOCK;
use crate::engine::{pattern_arrangement, pattern_beats, ArrangementClip, AudioClipConfig, AutomationLane, PatternPlayer, Strike, TrackConfig};
use crate::ring::Consumer;
use crate::stem::Stem;
use crate::strip::Master;
use crate::wav::Decoded;

/// The seed of a track's clips (their noise and oscillator phases): the same
/// for all of them, so a clip and its copies sound alike and share what was
/// rendered of them, and adding or removing a clip changes no other one.
pub fn clip_seed(track: &str) -> u64 {
    track.bytes().fold(0x51D_1000u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3))
}

/// An audio clip's file, trimmed and faded.
pub struct AudioPlayer {
    d: Arc<Decoded>,
    start: usize,
    len: usize,
    fade_in: usize,
    fade_out: usize,
}

impl AudioPlayer {
    /// `d`: the file, at the clip's tempo and pitch ([`crate::audio::clip`]).
    /// `max`: frames left in the render (a clip may be cut by its end).
    pub fn new(d: Arc<Decoded>, a: &AudioClipConfig, length_beats: Option<f64>, spb: f64, sr: f64, max: usize) -> AudioPlayer {
        let start = (a.offset.max(0.0) * a.slow(60.0 * sr / spb) * sr).round() as usize;
        let avail = d.channels[0].len().saturating_sub(start);
        let len = match length_beats {
            Some(b) => ((b * spb).round() as usize).min(avail),
            None => avail,
        }
        .min(max);
        // A minimum 2 ms fade-out avoids a click when the clip is trimmed
        // mid-waveform.
        AudioPlayer { start, len, fade_in: ((a.fade_in.max(0.0) * sr) as usize).min(len), fade_out: ((a.fade_out.max(0.002) * sr) as usize).min(len), d }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Adds clip frames `at..` with `gain`. False past the end.
    pub fn render(&self, at: usize, gain: f32, l: &mut [f32], r: &mut [f32]) -> bool {
        if at >= self.len {
            return false;
        }
        let (src_l, src_r) = (&self.d.channels[0], self.d.channels.get(1).unwrap_or(&self.d.channels[0]));
        let n = l.len().min(self.len - at);
        for k in 0..n {
            let i = at + k;
            let mut g = gain;
            if i < self.fade_in {
                g *= (std::f32::consts::FRAC_PI_2 * i as f32 / self.fade_in as f32).sin();
            }
            if i + self.fade_out > self.len {
                let k = (self.len - i) as f32 / self.fade_out as f32;
                g *= (std::f32::consts::FRAC_PI_2 * k).sin();
            }
            l[k] += src_l[self.start + i] * g;
            r[k] += src_r[self.start + i] * g;
        }
        true
    }
}

/// The settings of a pattern's own master section (a launcher's loop has
/// one of its own; in an arrangement the song's counts).
pub fn own_master(p: &TrackConfig) -> Vec<(&'static str, f64)> {
    [("master_gain", 1.0), ("master_drive", 0.0), ("master_width", 1.0), ("glue", 0.0), ("ceiling", -1.0), ("loudness", 0.0), ("master_oversample", 2.0)]
        .into_iter()
        .filter_map(|(k, rest)| p.fx.get(k).copied().filter(|v| v.is_finite() && *v != rest).map(|v| (k, v)))
        .collect()
}

/// A pattern playing, through its own master section when it has one.
pub struct LoopPlayer {
    p: PatternPlayer,
    own: Option<Own>,
}

struct Own {
    master: Box<Master>,
    /// The limiter looks this far ahead: the pattern runs as much earlier.
    late: usize,
    /// The next pattern frame, once it runs.
    next: Option<usize>,
}

impl LoopPlayer {
    /// The pattern over and over.
    pub fn endless(cfg: &TrackConfig, bpm: f64, seed: u64, sr: f64) -> Result<LoopPlayer, String> {
        let p = PatternPlayer::endless(cfg, bpm, seed, sr)?;
        let mut own = None;
        if !own_master(cfg).is_empty() {
            let mut master = Master::new(&pattern_arrangement(cfg), sr)?;
            master.set_trim(db_to_gain(crate::mix::pattern_trim(cfg)) as f64, true);
            own = Some(Own { late: master.latency(), master: Box::new(master), next: None });
        }
        Ok(LoopPlayer { p, own })
    }

    pub fn cycle(&self) -> Option<usize> {
        self.p.cycle()
    }

    pub fn render(&mut self, at: usize, l: &mut [f32], r: &mut [f32]) -> bool {
        let Some(own) = &mut self.own else { return self.p.render(at, l, r) };
        let want = at + own.late;
        if own.next != Some(want) {
            // The first time, or after a jump: fill the look-ahead.
            self.p.seek(at);
            own.next = Some(at);
            let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
            while let Some(n) = own.next.map(|x| (want - x).min(BLOCK)).filter(|n| *n > 0) {
                a.fill(0.0);
                b.fill(0.0);
                own.run(&mut self.p, &mut a[..n], &mut b[..n]);
            }
        }
        let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
        let n = l.len();
        own.run(&mut self.p, &mut a[..n], &mut b[..n]);
        for i in 0..n {
            l[i] += a[i];
            r[i] += b[i];
        }
        true
    }

    fn ring(&mut self, l: &mut [f32], r: &mut [f32]) -> bool {
        let Some(own) = &mut self.own else { return self.p.ring(l, r) };
        let n = l.len();
        let (mut a, mut b) = ([0.0; BLOCK], [0.0; BLOCK]);
        let any = self.p.ring(&mut a[..n], &mut b[..n]);
        own.through(0, &mut a[..n], &mut b[..n]);
        for i in 0..n {
            l[i] += a[i];
            r[i] += b[i];
        }
        any
    }

    fn seek(&mut self, at: usize) {
        self.p.seek(at);
        if let Some(o) = &mut self.own {
            o.next = None;
        }
    }
}

impl Own {
    /// The pattern's next frames through the master section.
    fn run(&mut self, p: &mut PatternPlayer, l: &mut [f32], r: &mut [f32]) {
        let from = self.next.unwrap_or(0);
        let cycle = p.cycle().unwrap_or(usize::MAX);
        let mut i = 0;
        while i < l.len() {
            // A pass ends where it ends, not on a block.
            let n = (l.len() - i).min(cycle - (from + i) % cycle);
            p.render(from + i, &mut l[i..i + n], &mut r[i..i + n]);
            i += n;
        }
        self.through(from as u64, l, r);
        self.next = Some(from + l.len());
    }

    fn through(&mut self, at: u64, l: &mut [f32], r: &mut [f32]) {
        self.master.pre(at, l, r);
        self.master.limit(l, r);
    }
}

enum Source {
    Pattern(Box<LoopPlayer>),
    /// Rendered ahead.
    Stem(Recorded),
    Audio(AudioPlayer),
    /// Instruments played by hand: sounds when struck, never ends.
    Hand(Box<PatternPlayer>),
    /// The microphone, as it comes.
    Mic(Mic),
}

/// Sound from another thread, a frame at a time.
struct Mic {
    rx: Consumer<f32>,
    /// Waiting until enough is there to go on without gaps.
    filling: bool,
}

/// Frames of the microphone kept before they are heard, and the most that may
/// wait: more means the two clocks drifted apart.
const MIC_AHEAD: usize = 256;
const MIC_MOST: usize = 1024;

impl Mic {
    fn read(&mut self, l: &mut [f32], r: &mut [f32]) -> bool {
        let there = self.rx.len();
        if there > MIC_MOST {
            for _ in 0..there - MIC_AHEAD {
                self.rx.pop();
            }
        }
        if self.filling && there < MIC_AHEAD {
            return true;
        }
        self.filling = false;
        for (x, y) in l.iter_mut().zip(r) {
            let Some(v) = self.rx.pop() else {
                self.filling = true;
                break;
            };
            *x += v;
            *y += v;
        }
        true
    }
}

/// A stem being played, and what still sounds of it after a jump.
struct Recorded {
    stem: Arc<Stem>,
    /// The next frame of the place left behind, and its fade: `None` for a
    /// tail, which rings to its end.
    ghost: Option<(usize, Option<usize>)>,
    /// Frames wanted before they were rendered.
    missed: usize,
}

/// A note cut by a jump fades over this many frames (30 ms).
const CUT: usize = 1323;

impl Recorded {
    /// The rest of what was playing before the jump.
    fn ring(&mut self, l: &mut [f32], r: &mut [f32]) -> bool {
        let Some((at, fade)) = &mut self.ghost else { return false };
        let n = l.len();
        let (g, step) = match fade {
            Some(done) => (1.0 - *done as f32 / CUT as f32, -1.0 / CUT as f32),
            None => (1.0, 0.0),
        };
        let any = self.stem.read(*at, g, step, l, r, &mut self.missed);
        *at += n;
        let over = fade.as_mut().is_some_and(|done| {
            *done += n;
            *done >= CUT
        });
        if !any || over {
            self.ghost = None;
        }
        true
    }

    fn leave(&mut self, at: i64) {
        if at > 0 && !self.stem.len().is_some_and(|n| at as usize >= n) {
            let held = self.stem.cycle.is_some() || (at as usize) < self.stem.music;
            self.ghost = Some((at as usize, held.then_some(0)));
        }
    }
}

/// A clip in playback, at its place on the timeline.
pub struct ClipPlayer {
    src: Source,
    /// Timeline frame the clip starts at.
    start: i64,
    /// The next clip frame to render (negative before the start).
    local: i64,
    gain: f32,
    /// The gain on its way there.
    gain_now: f32,
    gain_step: f32,
    buf: [[f32; BLOCK]; 2],
    pos: usize,
    len: usize,
    /// The clip is over and its tail too.
    quiet: bool,
    /// Before its start, with nothing left ringing.
    waiting: bool,
    /// Skipped while its track was muted: picks its notes up again.
    parked: bool,
}

/// Everything a clip needs to be built away from the audio thread.
pub struct ClipSource<'a> {
    pub clip: &'a ArrangementClip,
    pub lanes: &'a [AutomationLane],
    /// The decoded file of an audio clip.
    pub audio: Option<Arc<Decoded>>,
}

impl ClipPlayer {
    fn over(src: Source, start: i64, gain: f32) -> ClipPlayer {
        ClipPlayer { src, start, local: -start, gain, gain_now: gain, gain_step: 0.0, buf: [[0.0; BLOCK]; 2], pos: 0, len: 0, quiet: false, waiting: start > 0, parked: false }
    }

    pub fn new(s: &ClipSource, bpm: f64, sr: f64) -> Result<ClipPlayer, String> {
        let spb = sr * 60.0 / bpm;
        let c = s.clip;
        let start = (c.start * spb).round() as i64;
        let gain = db_to_gain(c.gain_db);
        let src = if let Some(a) = &c.audio {
            let d = s.audio.clone().ok_or_else(|| format!("audio clip `{}` is not loaded", a.src))?;
            Source::Audio(AudioPlayer::new(d, a, c.length_beats, spb, sr, usize::MAX))
        } else {
            let beats = c.length_beats.unwrap_or_else(|| pattern_beats(&c.pattern));
            let p = PatternPlayer::new(&c.pattern, bpm, c.start, beats, c.looped, c.offset_beats, s.lanes, clip_seed(&c.track), sr)?;
            Source::Pattern(Box::new(LoopPlayer { p, own: None }))
        };
        Ok(ClipPlayer::over(src, start, gain))
    }

    /// A clip from its stem: `s` as for [`ClipPlayer::new`].
    pub fn recorded(stem: Arc<Stem>, c: &ArrangementClip, bpm: f64, sr: f64) -> ClipPlayer {
        let start = (c.start * sr * 60.0 / bpm).round() as i64;
        ClipPlayer::over(Source::Stem(Recorded { stem, ghost: None, missed: 0 }), start, db_to_gain(c.gain_db))
    }

    /// A launcher's loop from its stem.
    pub fn recorded_loop(stem: Arc<Stem>) -> ClipPlayer {
        ClipPlayer::over(Source::Stem(Recorded { stem, ghost: None, missed: 0 }), 0, 1.0)
    }

    /// The instruments of a pattern, played by hand.
    pub fn hand(cfg: &TrackConfig, bpm: f64, sr: f64) -> Result<ClipPlayer, String> {
        Ok(ClipPlayer::over(Source::Hand(Box::new(PatternPlayer::hand(cfg, bpm, clip_seed(""), sr)?)), 0, 1.0))
    }

    /// The microphone, from the thread that reads it.
    pub fn mic(rx: Consumer<f32>) -> ClipPlayer {
        ClipPlayer::over(Source::Mic(Mic { rx, filling: true }), 0, 1.0)
    }

    pub fn strike(&mut self, s: Strike) {
        if let Source::Hand(p) = &mut self.src {
            p.strike(s);
        }
    }

    /// Where the song is now (`None`: nothing plays), for the note effects of
    /// what is played by hand.
    pub fn follow(&mut self, beat: Option<f64>, spb: f64) {
        let ahead = (self.len - self.pos) as f64 / spb;
        if let Source::Hand(p) = &mut self.src {
            p.follow(beat.map(|b| b + ahead));
        }
    }

    /// The keys held on `old` go on here.
    pub fn take_over(&mut self, old: &ClipPlayer) {
        if let (Source::Hand(p), Source::Hand(o)) = (&mut self.src, &old.src) {
            p.take_over(o);
        }
    }

    /// Note effects go on playing with no key being struck.
    pub fn is_busy(&self) -> bool {
        matches!(&self.src, Source::Hand(p) if p.is_busy())
    }

    /// The stem it plays, if any.
    pub fn stem(&self) -> Option<&Arc<Stem>> {
        match &self.src {
            Source::Stem(s) => Some(&s.stem),
            _ => None,
        }
    }

    /// Frames of its stem wanted before they were ready, since last asked.
    pub fn take_missed(&mut self) -> usize {
        match &mut self.src {
            Source::Stem(s) => std::mem::take(&mut s.missed),
            _ => 0,
        }
    }

    /// A pattern looping for ever (the launcher, a preview).
    pub fn endless(cfg: &TrackConfig, bpm: f64, sr: f64) -> Result<ClipPlayer, String> {
        Ok(ClipPlayer::over(Source::Pattern(Box::new(LoopPlayer::endless(cfg, bpm, clip_seed(""), sr)?)), 0, 1.0))
    }

    /// One pass of an endless loop, in frames.
    pub fn cycle(&self) -> Option<usize> {
        match &self.src {
            Source::Pattern(p) => p.cycle(),
            // A recorded loop goes round by itself.
            _ => None,
        }
    }

    /// Where the timeline is for this clip: `frame` for one on schedule.
    pub fn frame(&self) -> i64 {
        self.start + self.local - (self.len - self.pos) as i64
    }

    /// The first frame of the timeline this clip has nothing to play at any
    /// more, its tail not counted.
    pub fn end(&self) -> i64 {
        self.start
            + match &self.src {
                Source::Pattern(p) => p.cycle().map_or(p.p.music_frames() as i64, |_| i64::MAX / 4),
                Source::Audio(a) => a.len() as i64,
                Source::Hand(_) | Source::Mic(_) => 0,
                Source::Stem(s) => s.stem.cycle.map_or(s.stem.music as i64, |_| i64::MAX / 4),
            }
    }

    /// Puts an endless loop's first beat at timeline frame `start`, seen
    /// from timeline frame `now`.
    pub fn place(&mut self, start: i64, now: i64) {
        self.start = start;
        self.local = now - start;
        (self.pos, self.len) = (0, 0);
        self.waiting = false;
    }

    /// Ready to play from timeline frame `at`, on the building thread: `pre`
    /// frames before it are rendered and thrown away, so notes and tails
    /// that sound there do.
    pub fn prepare(&mut self, at: i64, pre: usize) {
        let local = at - self.start;
        let from = ((local - pre as i64).max(0) / BLOCK as i64 * BLOCK as i64).min(local);
        self.local = if local > 0 { from } else { local };
        if let Source::Stem(_) = &self.src {
            self.local = local;
            return;
        }
        if let Source::Pattern(p) = &mut self.src {
            p.p.prepare_live(self.local.max(0) as usize);
            if self.local > 0 {
                p.seek(self.local as usize);
            }
        }
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        let mut left = (local - self.local).max(0) as usize;
        while left > 0 {
            let n = left.min(BLOCK);
            self.pull(i64::MAX, &mut l[..n], &mut r[..n]);
            left -= n;
        }
    }

    /// The timeline jumped to `at`: held notes end, those that sound at the
    /// new place start.
    pub fn jump(&mut self, at: i64) {
        let left = self.local - (self.len - self.pos) as i64;
        self.local = at - self.start;
        (self.pos, self.len) = (0, 0);
        self.quiet = false;
        self.waiting = false;
        if let Source::Pattern(p) = &mut self.src {
            p.p.release();
            p.seek(self.local.max(0) as usize);
        }
        if let Source::Stem(s) = &mut self.src {
            s.leave(left);
        }
    }

    /// Lets go of every note; what rings goes on.
    pub fn release(&mut self) {
        match &mut self.src {
            Source::Pattern(p) => p.p.release(),
            Source::Stem(s) => {
                let left = self.local - (self.len - self.pos) as i64;
                s.leave(s.stem.unwound(left));
            }
            Source::Hand(p) => p.release(),
            Source::Audio(_) | Source::Mic(_) => {}
        }
    }

    /// Time passes with the track muted: nothing is rendered.
    pub fn park(&mut self, n: usize) {
        self.local += n as i64 - (self.len - self.pos) as i64;
        (self.pos, self.len) = (0, 0);
        self.parked = true;
    }

    /// Nothing sounds now (it may start later).
    pub fn is_silent(&self) -> bool {
        self.quiet || self.waiting
    }

    /// The timeline frame its first beat falls on.
    pub fn start(&self) -> i64 {
        self.start
    }

    pub fn set_gain_db(&mut self, db: f64) {
        self.gain = db_to_gain(db);
        self.gain_step = (self.gain - self.gain_now) / 256.0;
    }

    pub fn set_param(&mut self, voice: usize, key: &str, v: f64) {
        match &mut self.src {
            Source::Pattern(p) => p.p.set_param(voice, key, v),
            Source::Hand(p) => p.set_param(voice, key, v),
            _ => {}
        }
    }

    pub fn set_module(&mut self, voice: usize, module: usize, key: &str, v: f64) {
        match &mut self.src {
            Source::Pattern(p) => p.p.set_module(voice, module, key, v),
            Source::Hand(p) => p.set_module(voice, module, key, v),
            _ => {}
        }
    }

    pub fn set_fx(&mut self, voice: usize, fx: usize, key: &str, v: f64) {
        match &mut self.src {
            Source::Pattern(p) => p.p.set_fx(voice, fx, key, v),
            Source::Hand(p) => p.set_fx(voice, fx, key, v),
            _ => {}
        }
    }

    /// The next block of the clip, into `buf`; blocks end at `stop` (the
    /// loop's end) and at the clip's start.
    fn fill(&mut self, stop: i64) {
        let mut n = BLOCK as i64;
        let limit = stop.saturating_sub(self.start);
        if self.local < limit {
            n = n.min(limit - self.local);
        }
        if self.local < 0 {
            n = n.min(-self.local);
        }
        if let Some(c) = self.cycle().filter(|_| self.local >= 0) {
            n = n.min(c as i64 - self.local % c as i64);
        }
        let n = n as usize;
        self.buf[0][..n].fill(0.0);
        self.buf[1][..n].fill(0.0);
        let [l, r] = &mut self.buf;
        let (l, r) = (&mut l[..n], &mut r[..n]);
        let any = match &mut self.src {
            Source::Pattern(p) if self.local < 0 => !self.waiting && p.ring(l, r),
            Source::Pattern(p) => p.render(self.local as usize, l, r),
            Source::Audio(_) if self.local < 0 => false,
            Source::Hand(p) => {
                p.ring(l, r);
                true
            }
            Source::Mic(m) => m.read(l, r),
            Source::Stem(s) => {
                let ringing = s.ring(l, r);
                (self.local >= 0 && s.stem.read(self.local as usize, 1.0, 0.0, l, r, &mut s.missed)) | ringing
            }
            // Audio takes its gain inside its fades, as one product.
            Source::Audio(a) => a.render(self.local as usize, if self.gain_step == 0.0 { self.gain_now } else { 1.0 }, l, r),
        };
        self.quiet = !any && self.local >= 0;
        self.waiting = !any && self.local < 0;
        let done = matches!(self.src, Source::Audio(_)) && self.gain_step == 0.0;
        if any && !done {
            if self.gain_step == 0.0 {
                let g = self.gain_now;
                for (x, y) in l.iter_mut().zip(r.iter_mut()) {
                    *x *= g;
                    *y *= g;
                }
            } else {
                for (x, y) in l.iter_mut().zip(r.iter_mut()) {
                    if (self.gain - self.gain_now).abs() <= self.gain_step.abs() {
                        self.gain_now = self.gain;
                        self.gain_step = 0.0;
                    }
                    self.gain_now += self.gain_step;
                    *x *= self.gain_now;
                    *y *= self.gain_now;
                }
            }
        } else if self.gain_step != 0.0 {
            (self.gain_now, self.gain_step) = (self.gain, 0.0);
        }
        self.local += n as i64;
        (self.pos, self.len) = (0, n);
    }

    /// Adds the next frames to `l`/`r`. `stop`: the frame the timeline jumps
    /// at (`i64::MAX`: none). True when something was added.
    pub fn pull(&mut self, stop: i64, l: &mut [f32], r: &mut [f32]) -> bool {
        if self.parked {
            self.parked = false;
            // A recording just goes on.
            if !matches!(self.src, Source::Stem(_)) {
                let now = self.start + self.local;
                self.jump(now);
            }
        }
        let n = l.len();
        if self.pos == self.len && (self.quiet || self.waiting && self.local + n as i64 <= 0) {
            self.local += n as i64;
            return false;
        }
        let mut i = 0;
        while i < n {
            if self.pos == self.len {
                self.fill(stop);
            }
            let m = (n - i).min(self.len - self.pos);
            for k in 0..m {
                l[i + k] += self.buf[0][self.pos + k];
                r[i + k] += self.buf[1][self.pos + k];
            }
            self.pos += m;
            i += m;
        }
        true
    }
}
