//! The player: the audio thread and the threads around it.
//!
//! ```text
//!  window ──parameters──────────────► ring ─► audio thread ─► lite-audio sink
//!     │                                ▲          │
//!     └──jobs─► builder (clips, mixers)┘          └─► trash ring ─► builder
//!  window ◄── atomics (position, peaks, load) ────┘
//! ```
//!
//! The audio thread runs [`LiveEngine`]: between two chunks it empties the
//! command ring, renders, and hands the chunk to the sink. It allocates only
//! when it opens the sound device, before a first note, and sleeps for good
//! when nothing plays (no CPU, the device let go).
//!
//! [`Player::sync`] is the one call a window needs after an edit: it compares
//! the arrangement with the one playing and sends the smallest change, a
//! parameter when one moved, a clip rebuilt on the builder thread (with the
//! notes and tails sounding at the point where it takes over) when its music
//! changed, a whole mixer when the tempo or the tracks did.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use lite_audio::sink::{self, Sink, Spec};

use crate::ahead::{self, Due, Gauge, Span};
use crate::audio::{AudioResolver, HomeResolver};
use crate::clip::{clip_seed, own_master, ClipPlayer, ClipSource};
use crate::engine::{pattern_arrangement, voice_params, Arrangement, ArrangementClip, ArrangementTrack, AutomationLane, EffectConfig, Strike, TrackConfig, VoiceConfig, BUS, MAX_CLIPS, MAX_TRACKS};
use crate::route::Routes;
use crate::fx;
use crate::live::{clip_audio, end_beats, hand_arrangement, is_open, Cmd, Deck, LiveEngine, Mixer, MixerSpec, Param, Preview, SlotId, Trash};
use crate::mix::effective_sends;
use crate::ring::{ring, Consumer, Producer};
use crate::stem::{ClipRecipe, Pool, Recipe, Stem, StemKey, Store, TrackRecipe, Want};
use crate::strip::{delay_ms, master_params, return_params, Chain, FaderLanes, Key, Master, MasterLanes};
use crate::voices;

/* ── tuning ─────────────────────────────────────────────────── */

/// Where playback starts from on this machine. Only guesses: what is rendered
/// ahead ([`crate::ahead`]) and how much is buffered then follow what is
/// measured. The sound is the same whatever they are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tuning {
    /// This machine's time for what takes an Atom N2600 one second.
    pub speed: f64,
    /// Frames rendered at a time, and milliseconds kept ahead of the device.
    pub chunk: usize,
    pub buffer_ms: u32,
}

impl Tuning {
    pub fn fast() -> Tuning {
        Tuning { speed: 0.12, chunk: 256, buffer_ms: 50 }
    }

    /// Two slow cores (lite-hw's minimal tier).
    pub fn slow() -> Tuning {
        Tuning { speed: 1.0, chunk: 256, buffer_ms: 120 }
    }
}

/// Seconds rendered before a point in the middle of the song, for the notes
/// and echoes that sound there.
const PREROLL: f64 = 3.0;
/// The most kept ahead of the device after underruns, milliseconds.
const MOST_AHEAD: u32 = 200;
/// The same while a track is played by hand: a key has to be heard at once.
const HAND_AHEAD: u32 = 12;

/* ── what the audio thread publishes ────────────────────────── */

/// Read by the window whenever it paints; written by the audio thread.
#[derive(Default)]
pub struct Shared {
    /// Even: the block below is whole.
    seq: AtomicU64,
    playing: AtomicBool,
    pos: AtomicU64,
    clock: AtomicU64,
    loop_end: AtomicU64,
    /// Frames of the count-in left.
    count: AtomicU64,
    launching: AtomicBool,
    launcher_pos: AtomicU64,
    launcher_clock: AtomicU64,
    /// Preview position plus one (0: none).
    preview: AtomicU64,
    /// Frames written and not heard yet, at `stamp` (ns since `epoch`).
    delay: AtomicU64,
    stamp: AtomicU64,
    /// The thread sleeps: nothing sounds.
    pub asleep: AtomicBool,
    gen_played: AtomicU32,
    peaks: [[AtomicU32; MAX_TRACKS]; 2],
    /// Returns (reverb, delay) and the master's sides.
    main: [AtomicU32; 4],
    /// `scene | next << 12 | pending << 24` per launcher track.
    launch: [AtomicU32; MAX_TRACKS],
    launch_start: [AtomicU64; MAX_TRACKS],
    /// Share of a chunk's time spent rendering it, in thousandths, smoothed.
    load: AtomicU32,
    late: AtomicU32,
    /// Frames per beat of the arrangement playing (bits).
    spb: AtomicU64,
    epoch: std::sync::OnceLock<Instant>,
    rate: AtomicU32,
    /// How much slower the engine should pretend to be, in percent (tests).
    slow: AtomicU32,
    /// Frames of recordings that were not rendered in time.
    missed: AtomicU64,
    /// Clips of the arrangement playing from a recording.
    kept: AtomicU32,
    /// The last samples of what the window looks at.
    pub scope: Arc<crate::scope::Scope>,
}

/// A moment of playback, as heard.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Now {
    pub playing: bool,
    /// Frames on the arrangement's timeline.
    pub pos: f64,
    /// The same, below zero from the start while the count-in runs: where a
    /// key struck now belongs.
    pub hand: f64,
    /// Frames of the count-in left.
    pub count: f64,
    pub launching: bool,
    pub launcher_pos: f64,
    pub preview: Option<f64>,
}

/// A launcher track: what it plays and what comes next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LaunchState {
    pub playing: Option<u16>,
    pub queued: Option<u16>,
    pub stopping: bool,
}

impl Shared {
    fn ns(&self) -> u64 {
        self.epoch.get_or_init(Instant::now).elapsed().as_nanos() as u64
    }

    fn publish(&self, e: &mut LiveEngine, delay: u64) {
        let t = e.telemetry();
        let s = self.seq.load(Ordering::Relaxed);
        self.seq.store(s + 1, Ordering::Release);
        std::sync::atomic::fence(Ordering::Release);
        self.playing.store(t.playing, Ordering::Relaxed);
        self.pos.store(t.pos, Ordering::Relaxed);
        self.clock.store(t.clock, Ordering::Relaxed);
        self.loop_end.store(t.loop_end, Ordering::Relaxed);
        self.count.store(t.count, Ordering::Relaxed);
        self.spb.store(t.spb.to_bits(), Ordering::Relaxed);
        self.launching.store(t.launcher, Ordering::Relaxed);
        self.launcher_pos.store(t.launcher_pos, Ordering::Relaxed);
        self.launcher_clock.store(t.launcher_clock, Ordering::Relaxed);
        self.preview.store(t.preview.map_or(0, |p| p + 1), Ordering::Relaxed);
        self.delay.store(delay, Ordering::Relaxed);
        self.stamp.store(self.ns(), Ordering::Relaxed);
        for i in 0..MAX_TRACKS {
            let (scene, next, pending) = e.launch_state(i);
            self.launch[i].store(scene as u32 & 0xfff | (next as u32 & 0xfff) << 12 | (pending as u32) << 24, Ordering::Relaxed);
            self.launch_start[i].store(e.launch_start(i) as u64, Ordering::Relaxed);
        }
        self.seq.store(s + 2, Ordering::Release);
        for i in 0..MAX_TRACKS {
            raise(&self.peaks[0][i], e.take_peak(Deck::Arranger, i));
            raise(&self.peaks[1][i], e.take_peak(Deck::Launcher, i));
        }
        for (a, v) in self.main.iter().zip(e.take_peaks()) {
            raise(a, v);
        }
        self.missed.store(t.missed, Ordering::Relaxed);
        self.gen_played.store(e.gen, Ordering::Release);
    }

    /// Reads a whole block, never half of one.
    fn read<T>(&self, f: impl Fn(&Shared) -> T) -> T {
        loop {
            let a = self.seq.load(Ordering::Acquire);
            let v = f(self);
            std::sync::atomic::fence(Ordering::Acquire);
            if a % 2 == 0 && self.seq.load(Ordering::Relaxed) == a {
                return v;
            }
            std::hint::spin_loop();
        }
    }

    /// Where playback is heard now: what was rendered, less what the device
    /// still holds.
    pub fn now(&self) -> Now {
        let rate = self.rate() as f64;
        self.read(|s| {
            let r = Ordering::Relaxed;
            let since = s.ns().saturating_sub(s.stamp.load(r)) as f64 / 1e9 * rate;
            let behind = (s.delay.load(r) as f64 - since).max(0.0);
            let end = s.loop_end.load(r) as f64;
            let count = s.count.load(r) as f64;
            let mut pos = s.pos.load(r) as f64 - behind;
            let hand = pos - count;
            if pos < 0.0 && end > 0.0 && s.clock.load(r) as f64 > s.pos.load(r) as f64 {
                pos += end;
            }
            Now {
                playing: s.playing.load(r),
                pos: pos.max(0.0),
                hand: if pos >= 0.0 && count == 0.0 { pos } else { hand },
                count: (count + behind).min(if count > 0.0 { f64::MAX } else { 0.0 }),
                launching: s.launching.load(r),
                launcher_pos: (s.launcher_pos.load(r) as f64 - behind).max(0.0),
                preview: s.preview.load(r).checked_sub(1).map(|p| (p as f64 - behind).max(0.0)),
            }
        })
    }

    fn slow(&self) -> f64 {
        (self.slow.load(Ordering::Relaxed) as f64 / 100.0).max(1.0)
    }

    /// Frames of recordings that were wanted before they were rendered.
    pub fn missed(&self) -> u64 {
        self.missed.load(Ordering::Relaxed)
    }

    /// Clips playing from what was rendered ahead.
    pub fn recorded(&self) -> u32 {
        self.kept.load(Ordering::Relaxed)
    }

    pub fn rate(&self) -> u32 {
        self.rate.load(Ordering::Relaxed).max(1)
    }

    pub fn launch_state(&self, track: usize) -> LaunchState {
        let v = self.launch[track].load(Ordering::Relaxed);
        let (scene, next, pending) = (v & 0xfff, v >> 12 & 0xfff, v >> 24 & 1 == 1);
        LaunchState { playing: scene.checked_sub(1).map(|s| s as u16), queued: next.checked_sub(1).map(|s| s as u16), stopping: pending && next == 0 }
    }

    /// The timeline frame a launcher track's loop started at.
    pub fn launch_start(&self, track: usize) -> i64 {
        self.launch_start[track].load(Ordering::Relaxed) as i64
    }

    /// The peak of a track since the last call.
    pub fn take_peak(&self, deck: Deck, track: usize) -> f32 {
        f32::from_bits(self.peaks[(deck == Deck::Launcher) as usize][track].swap(0, Ordering::Relaxed))
    }

    /// The peaks since the last call: reverb, delay, master left and right.
    pub fn take_main(&self) -> [f32; 4] {
        [0, 1, 2, 3].map(|i| f32::from_bits(self.main[i].swap(0, Ordering::Relaxed)))
    }

    /// The audio load: 0 idle, 1 all of the time there is.
    pub fn load(&self) -> f32 {
        self.load.load(Ordering::Relaxed) as f32 / 1000.0
    }

    /// Chunks that came too late since the start.
    pub fn late(&self) -> u32 {
        self.late.load(Ordering::Relaxed)
    }
}

fn raise(a: &AtomicU32, v: f32) {
    if v > f32::from_bits(a.load(Ordering::Relaxed)) {
        a.store(v.to_bits(), Ordering::Relaxed);
    }
}

/* ── the audio thread ───────────────────────────────────────── */

/// Silence played on after the last sound before the device is let go.
const LINGER: Duration = Duration::from_secs(3);

/// Real time when the system lets us, else the priority it gave us.
pub(crate) fn go_real_time(priority: i32) {
    // SAFETY: plain system calls on this thread; failing changes nothing.
    unsafe {
        let p = libc::sched_param { sched_priority: priority, ..std::mem::zeroed() };
        libc::sched_setscheduler(0, libc::SCHED_RR | libc::SCHED_RESET_ON_FORK, &p);
    }
}

/// Makes this thread give way to the audio thread.
pub fn give_way(nice: i32) {
    // SAFETY: a plain system call on this thread.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, nice);
    }
}

struct AudioThread {
    engine: LiveEngine,
    rx: Consumer<Cmd>,
    shared: Arc<Shared>,
    spec: Spec,
    tuning: Tuning,
    events: Sender<Event>,
    wake: Arc<std::os::unix::net::UnixStream>,
    quit: Arc<AtomicBool>,
}

impl AudioThread {
    fn commands(&mut self) {
        while let Some(c) = self.rx.pop() {
            self.engine.command(c);
        }
    }

    fn run(mut self) {
        go_real_time(10);
        crate::dsp::util::denormals_off();
        let n = self.tuning.chunk;
        let rate = self.shared.rate();
        let (mut l, mut r, mut pcm) = (vec![0.0f32; n], vec![0.0f32; n], vec![0i16; n * 2]);
        while !self.quit.load(Ordering::Acquire) {
            self.commands();
            if self.engine.is_idle() {
                self.shared.publish(&mut self.engine, 0);
                self.shared.load.store(0, Ordering::Relaxed);
                self.shared.asleep.store(true, Ordering::Release);
                if self.rx.is_empty() {
                    std::thread::park();
                }
                self.shared.asleep.store(false, Ordering::Release);
                continue;
            }
            match sink::open(&self.spec, rate, MOST_AHEAD) {
                Ok(s) => self.play(s, &mut l, &mut r, &mut pcm),
                Err(e) => {
                    let gen = self.engine.gen;
                    self.engine.command(Cmd::Stop { gen });
                    self.engine.command(Cmd::LaunchStopAll);
                    for which in 0..2 {
                        self.engine.command(Cmd::PreviewStop { which });
                    }
                    // Let what was playing end unheard.
                    while !self.engine.is_idle() {
                        self.engine.render(&mut l, &mut r);
                    }
                    self.tell(Event::NoSound(e));
                }
            }
        }
    }

    fn tell(&self, e: Event) {
        let _ = self.events.send(e);
        let _ = std::io::Write::write(&mut &*self.wake, &[1]);
    }

    /// Plays until nothing sounds for a while.
    fn play(&mut self, mut sink: Box<dyn Sink>, l: &mut [f32], r: &mut [f32], pcm: &mut [i16]) {
        let n = self.tuning.chunk;
        let out_rate = sink.format().rate;
        let rate = self.shared.rate();
        let mut res = (out_rate != rate).then(|| lite_audio::resample::Resampler::new(rate, out_rate));
        let mut conv: Vec<i16> = Vec::with_capacity(n * 16);
        let budget = n as f64 / rate as f64;
        let frames = |ms: u32| (ms as u64 * out_rate as u64 / 1000).max(n as u64);
        // With nobody playing by hand, and with somebody.
        let (mut aheads, most) = ([frames(self.tuning.buffer_ms), frames(HAND_AHEAD)], frames(MOST_AHEAD));
        let mut last = Instant::now();
        let mut load = 0.0f64;
        let mut started = false;
        while !self.quit.load(Ordering::Acquire) {
            self.commands();
            if !self.engine.is_idle() {
                last = Instant::now();
            } else if last.elapsed() > LINGER {
                break;
            }
            // Never more than the buffer ahead of what is heard: a pipe into
            // a sound server would take much more, and answer late.
            let waiting = sink.delay();
            let ahead = &mut aheads[self.engine.is_by_hand() as usize];
            if waiting > *ahead {
                std::thread::sleep(Duration::from_secs_f64((waiting - *ahead) as f64 / out_rate as f64));
            } else if waiting == 0 && started {
                self.shared.late.fetch_add(1, Ordering::Relaxed);
                *ahead = (*ahead * 3 / 2).min(most);
            }
            let t = Instant::now();
            self.engine.render(l, r);
            let slow = self.shared.slow();
            if slow > 1.0 {
                let end = t + t.elapsed().mul_f64(slow);
                while Instant::now() < end {
                    std::hint::spin_loop();
                }
            }
            let took = t.elapsed().as_secs_f64() / budget;
            load += (took - load) * 0.05;
            self.shared.load.store((load * 1000.0) as u32, Ordering::Relaxed);
            for (o, (a, b)) in pcm.as_chunks_mut::<2>().0.iter_mut().zip(l.iter().zip(r.iter())) {
                *o = [a, b].map(|x| (x * 32767.0).round().clamp(-32768.0, 32767.0) as i16);
            }
            let written = match &mut res {
                Some(res) => {
                    conv.clear();
                    res.process(pcm, &mut conv);
                    sink.write(&conv)
                }
                None => sink.write(pcm),
            };
            if let Err(e) = written {
                let gen = self.engine.gen;
                self.engine.command(Cmd::Stop { gen });
                self.tell(Event::NoSound(e.to_string()));
                break;
            }
            started = true;
            let delay = sink.delay() * rate as u64 / out_rate as u64;
            self.shared.publish(&mut self.engine, delay);
        }
        let _ = sink.flush();
    }
}

/* ── the builder ────────────────────────────────────────────── */

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// The sound device cannot be used: playback stopped.
    NoSound(String),
    /// Something could not be built (a missing file, a bad patch).
    Failed(String),
    /// Playback, a launch or a preview starts.
    Started,
}

/// The project as the window last gave it, and which slot each clip has.
struct Project {
    arr: Arc<Arrangement>,
    slots: HashMap<u32, SlotId>,
    looped: bool,
    /// Being recorded: the timeline goes on after the last clip.
    open: bool,
    /// Where playback starts from, beats.
    from: f64,
    /// Clips playing from a recording: a knob cannot be turned in one.
    recorded: HashSet<u32>,
}

enum Job {
    Play { beat: f64, gen: u32, start: Start },
    /// The armed track, built to be played by hand.
    Hand(Option<Box<Hand>>),
    /// The mixer again, at the same place in the music.
    Reload,
    /// A clip changed, came or went.
    Clip { uid: u32, slot: SlotId, tries: u32 },
    Chain { track: usize },
    /// A track goes over to its recording, or back to its clips.
    Track { track: usize, tries: u32 },
    MasterChain,
    Master,
    /// Start the loops of these tracks together, at the next bar.
    Launch { tracks: Vec<usize>, set: Arc<LaunchSet> },
    /// The loop playing on a launcher track has a new pattern.
    Relaunch { track: usize, set: Arc<LaunchSet>, tries: u32 },
    /// Another tempo or other tracks: every loop starts again.
    LaunchReload { set: Arc<LaunchSet> },
    Preview { which: u8, arr: Box<Arrangement>, looped: bool, follow: bool },
    Collect,
    /// The project changed: render ahead what it needs.
    Plan,
    Quit,
}

/// How a playback begins.
#[derive(Clone, Debug, Default)]
struct Start {
    /// Beats of the count-in.
    count: u32,
    /// Something that has to be running first (the microphone).
    after: Option<Arc<AtomicBool>>,
}

/// A track armed: what it is played with.
struct Hand {
    arr: Arc<Arrangement>,
    track: usize,
    play: Option<TrackConfig>,
    mic: Option<Consumer<f32>>,
}

/// The launcher: its tracks and the pattern each one plays or should.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct LaunchSet {
    pub bpm: f64,
    pub tracks: Vec<ArrangementTrack>,
    /// Per track: the scene and its pattern.
    pub loops: Vec<Option<(u16, TrackConfig)>>,
}

impl LaunchSet {
    /// The launcher as an arrangement with no clips: its strips, and the
    /// returns its patterns ask for.
    fn arrangement(&self) -> Arrangement {
        let mut a = Arrangement { bpm: self.bpm, tracks: self.tracks.clone(), ..Arrangement::default() };
        a.clips = self.loops.iter().flatten().map(|(_, p)| ArrangementClip { pattern: p.clone(), ..ArrangementClip::default() }).collect();
        let (reverb, delay) = return_params(&a);
        a.clips.clear();
        (a.returns.reverb, a.returns.delay) = (reverb, delay);
        for (t, l) in a.tracks.iter_mut().zip(&self.loops) {
            t.sends = Some(pattern_sends(l.as_ref().map(|(_, p)| p)));
        }
        a
    }
}

fn pattern_sends(p: Option<&TrackConfig>) -> crate::engine::TrackSends {
    let v = |k: &str| p.and_then(|p| p.fx.get(k)).copied().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(0.0, 1.0);
    crate::engine::TrackSends { reverb: v("reverb_mix"), delay: v("delay_mix") }
}

/// The sending side of the command ring, shared by the window and the
/// builder (the audio thread never takes this lock).
struct Tx {
    ring: Producer<Cmd>,
    /// Counts parameter moves; each build notes where it started.
    seq: u64,
    /// The moves made while something was being built, to be made again on
    /// the new thing.
    log: Vec<(u64, Deck, Param)>,
    building: u32,
    audio: std::thread::Thread,
}

impl Tx {
    fn send(&mut self, c: Cmd) {
        let mut c = c;
        // The ring holds far more than a window sends; when the audio thread
        // is held up (the device opening), wait for it.
        for _ in 0..500 {
            match self.ring.push(c) {
                Ok(()) => {
                    self.audio.unpark();
                    return;
                }
                Err(back) => {
                    c = back;
                    self.audio.unpark();
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    fn param(&mut self, deck: Deck, p: Param) {
        self.seq += 1;
        if self.building > 0 {
            self.log.push((self.seq, deck, p));
        }
        self.send(Cmd::Param(deck, p));
    }
}

struct Common {
    tx: Mutex<Tx>,
    jobs: Mutex<std::collections::VecDeque<Job>>,
    ready: Condvar,
    project: Mutex<Project>,
    shared: Arc<Shared>,
    tuning: Tuning,
    resolver: HomeResolver,
    gen: AtomicU32,
    events: Sender<Event>,
    wake: Arc<std::os::unix::net::UnixStream>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Common {
    fn tell(&self, e: Event) {
        let _ = self.events.send(e);
        let _ = std::io::Write::write(&mut &*self.wake, &[1]);
    }

    fn push(&self, j: Job) {
        let mut q = lock(&self.jobs);
        // A newer wish for the same thing replaces one still waiting.
        q.retain(|o| {
            !match (&j, o) {
                (Job::Play { .. }, Job::Play { .. } | Job::Reload | Job::Clip { .. } | Job::Chain { .. } | Job::Track { .. }) => true,
                (Job::Reload, Job::Reload | Job::Clip { .. } | Job::Chain { .. } | Job::Track { .. }) => true,
                (Job::Track { track: a, .. }, Job::Track { track: b, .. }) => a == b,
                (Job::Clip { slot: a, .. }, Job::Clip { slot: b, .. }) => a == b,
                (Job::Chain { track: a }, Job::Chain { track: b }) => a == b,
                (Job::Hand(_), Job::Hand(_)) | (Job::MasterChain, Job::MasterChain) | (Job::Master, Job::Master | Job::MasterChain) => true,
                (Job::Relaunch { track: a, .. }, Job::Relaunch { track: b, .. }) => a == b,
                (Job::Launch { tracks: a, .. }, Job::Relaunch { track: b, .. }) => a.contains(b),
                (Job::Launch { tracks: a, .. }, Job::Launch { tracks: b, .. }) => b.iter().all(|t| a.contains(t)),
                (Job::LaunchReload { .. }, Job::Relaunch { .. } | Job::LaunchReload { .. }) => true,
                (Job::Preview { which: a, .. }, Job::Preview { which: b, .. }) => a == b,
                (Job::Collect, Job::Collect) | (Job::Plan, Job::Plan) => true,
                _ => false,
            }
        });
        q.push_back(j);
        self.ready.notify_one();
    }

    /// Starts a build: the parameter moves from now on are kept for it.
    fn begin(&self) -> u64 {
        let mut tx = lock(&self.tx);
        tx.building += 1;
        tx.seq
    }

    /// Sends what was built, then the moves it missed.
    fn finish(&self, since: u64, deck: Deck, cmd: Option<Cmd>) {
        let mut tx = lock(&self.tx);
        tx.building -= 1;
        let missed = if tx.building == 0 { std::mem::take(&mut tx.log) } else { tx.log.clone() };
        if let Some(c) = cmd {
            tx.send(c);
            for (s, d, p) in missed {
                if s > since && d == deck {
                    tx.send(Cmd::Param(d, p));
                }
            }
        }
    }
}

/// A clip, a track up to its fader or a launcher's loop, as far as rendering
/// ahead goes.
struct Unit {
    /// What a clip was made from, to notice a change.
    made: Option<(ArrangementClip, Vec<AutomationLane>, f64)>,
    recipe: Arc<Recipe>,
    /// By the table: a clip's voices, a track's inserts.
    units: f64,
    track: u8,
    /// Its place, seconds.
    from: f64,
    to: f64,
    changed: Instant,
}

/// Units are numbered: clips by their id, from 1; then the arrangement's
/// tracks; then the launcher's.
const LOOPS: u32 = u32::MAX - MAX_TRACKS as u32;
const TRACKS: u32 = LOOPS - MAX_TRACKS as u32;
/// A clip being edited is rendered ahead only after a second in peace.
const SETTLE: Duration = Duration::from_millis(1000);
/// The longest playback waits for a head start.
const HEAD_START: Duration = Duration::from_secs(12);
/// The same for a song that would only stutter without it.
const LONG_START: Duration = Duration::from_secs(90);

struct Builder {
    c: Arc<Common>,
    trash: Consumer<Trash>,
    /// How long building a clip takes here, seconds.
    pace: f64,
    pool: Pool,
    files: Arc<dyn AudioResolver + Send + Sync>,
    gauge: Gauge,
    /// The projects the units were made from.
    seen: (Arc<Arrangement>, Arc<LaunchSet>),
    loops: Arc<LaunchSet>,
    units: BTreeMap<u32, Unit>,
    /// What each unit plays from: the recording made from this, `None` live.
    sources: HashMap<u32, Option<Arc<Recipe>>>,
    /// Clips whose new version is too much to play live: the old one goes on
    /// until the new one is rendered far enough.
    waiting: HashSet<u32>,
    /// Stems the table's guess was compared with.
    learned: HashSet<StemKey>,
    ticked: Instant,
    warmed: Instant,
    late: u32,
    /// The processor time the pool's threads get of what they ask for, and
    /// what it is measured from: their time so far, how many had work.
    share: f64,
    worked: (f64, usize),
    /// The clock when playback began: the first second is not measured.
    since: Instant,
}

impl Builder {
    fn run(mut self) {
        give_way(4);
        crate::dsp::util::denormals_off();
        loop {
            let job = {
                let mut q = lock(&self.c.jobs);
                loop {
                    if let Some(j) = q.pop_front() {
                        break j;
                    }
                    let asleep = self.c.shared.asleep.load(Ordering::Acquire);
                    if asleep && !self.restless() {
                        q = self.c.ready.wait(q).unwrap_or_else(|e| e.into_inner());
                        continue;
                    }
                    // While music plays: ten times a second.
                    let every = Duration::from_millis(if asleep { 300 } else { 100 });
                    let (g, t) = self.c.ready.wait_timeout(q, every).unwrap_or_else(|e| e.into_inner());
                    q = g;
                    if t.timed_out() {
                        break Job::Collect;
                    }
                }
            };
            if matches!(job, Job::Quit) {
                return;
            }
            if let Err(e) = self.job(job) {
                self.c.tell(Event::Failed(e));
            }
            self.collect();
            self.tick();
        }
    }

    /// Something to come back for with nothing playing: a clip that has not
    /// settled yet.
    fn restless(&self) -> bool {
        self.gauge.on && self.units.values().any(|u| u.changed.elapsed() < SETTLE + Duration::from_millis(300))
    }

    /* ── rendering ahead ── */

    fn sr(&self) -> f64 {
        self.c.shared.rate() as f64
    }

    /// Looks at the project again.
    fn refresh(&mut self) {
        let arr = lock(&self.c.project).arr.clone();
        if Arc::ptr_eq(&arr, &self.seen.0) && Arc::ptr_eq(&self.loops, &self.seen.1) {
            return;
        }
        self.pool.forgive();
        let sr = self.sr();
        let mut old = std::mem::take(&mut self.units);
        let mut add = |uid: u32, clip: &ArrangementClip, lanes: &[AutomationLane], bpm: f64, endless: bool| {
            if clip.audio.is_some() {
                return;
            }
            let lanes: Vec<AutomationLane> = lanes.iter().filter(|l| l.param.starts_with("voice.")).cloned().collect();
            let spb = 60.0 / bpm;
            let (from, len) = (clip.start * spb, clip.length_beats.unwrap_or_else(|| crate::engine::pattern_beats(&clip.pattern)) * spb);
            let to = if endless { f64::INFINITY } else { from + len };
            if let Some(mut u) = old.remove(&uid).filter(|u| u.made.as_ref().is_some_and(|m| m.0 == *clip && m.1 == lanes && m.2 == bpm)) {
                (u.from, u.to) = (from, to);
                self.units.insert(uid, u);
                return;
            }
            let recipe = if endless { Some(ClipRecipe::of_loop(&clip.pattern, bpm, clip_seed(""), sr)) } else { ClipRecipe::of_clip(clip, &lanes, bpm, clip_seed(&clip.track), sr) };
            if let Some(r) = recipe {
                let track = arr.tracks.iter().position(|t| t.id == clip.track).unwrap_or(0) as u8;
                let units = ahead::clip_units(&clip.pattern, bpm);
                let u = Unit { made: Some((clip.clone(), lanes, bpm)), recipe: Arc::new(Recipe::Clip(r)), units, track, from, to, changed: Instant::now() };
                self.units.insert(uid, u);
            }
        };
        for c in &arr.clips {
            let lanes = arr.tracks.iter().find(|t| t.id == c.track).map_or(&[][..], |t| &t.automation.lanes);
            add(c.uid, c, lanes, arr.bpm, false);
        }
        for (t, l) in self.loops.loops.iter().enumerate() {
            if let Some((_, p)) = l {
                add(LOOPS + t as u32, &ArrangementClip { pattern: p.clone(), ..Default::default() }, &[], self.loops.bpm, true);
            }
        }
        let routes = Routes::of(&arr);
        for (t, tr) in arr.tracks.iter().enumerate() {
            let units = ahead::chain_units(&tr.fx);
            // A bus sounds like what goes into it, a track that listens like
            // the other one too: never recorded.
            if units == 0.0 || t >= MAX_TRACKS || tr.kind == BUS || !routes.ways[t].hears.is_empty() || crate::mods::listens(tr) {
                continue;
            }
            let id = TRACKS + t as u32;
            let clips = arr.clips.iter().filter(|c| c.track == tr.id).map(|c| (c.clone(), self.units.get(&c.uid).map(|u| u.recipe.key()))).collect();
            let r = Recipe::Track(TrackRecipe::new(tr, clips, arr.bpm, sr, self.files.clone()));
            let u = match old.remove(&id).filter(|u| u.recipe.key() == r.key()) {
                Some(u) => u,
                None => Unit { made: None, from: 0.0, to: r.frames() as f64 / sr, recipe: Arc::new(r), units, track: t as u8, changed: Instant::now() },
            };
            self.units.insert(id, u);
        }
        let units = &self.units;
        self.sources.retain(|u, _| units.contains_key(u));
        self.waiting.retain(|u| units.contains_key(u));
        self.seen = (arr, self.loops.clone());
    }

    /// A unit's share of a core played live (a track's: its inserts), before
    /// the measured correction.
    fn cost(&self, u: &Unit) -> f64 {
        match &*u.recipe {
            Recipe::Clip(_) => self.pool.cost(u.recipe.key()).map_or(u.units * self.gauge.speed, |c| c as f64),
            Recipe::Track(_) => u.units * self.gauge.speed,
        }
    }

    /// Whether a track is played from its recording.
    fn track_kept(&self, track: u8) -> bool {
        self.plays(TRACKS + track as u32).is_some()
    }

    /// What tracks in `out` do not ask for: their inserts.
    fn inserts(&self, out: impl Fn(u32) -> bool) -> f64 {
        self.units.range(TRACKS..LOOPS).filter(|(id, _)| out(**id)).map(|(_, u)| self.cost(u)).sum()
    }

    fn desk(&self, playing: bool, launching: bool) -> f64 {
        let mut d = 0.0;
        if playing || !launching {
            d += ahead::desk_units(&self.seen.0);
        }
        if launching {
            d += ahead::desk_units(&self.seen.1.arrangement());
        }
        d * self.gauge.speed
    }

    /// Cores' worth of time the pool has.
    fn power(&self, playing: bool) -> f64 {
        (self.pool.workers() as f64 * 0.9 - if playing { 0.5 } else { 0.0 }).max(0.4)
    }

    /// Where playback is or will start: seconds, playing, and the loop's end.
    fn place(&self) -> (f64, bool, f64) {
        let s = &self.c.shared;
        let r = Ordering::Relaxed;
        let (playing, pos, end) = s.read(|s| (s.playing.load(r), s.pos.load(r), s.loop_end.load(r)));
        if playing {
            return (pos as f64 / self.sr(), true, end as f64 / self.sr());
        }
        let p = lock(&self.c.project);
        let spb = 60.0 / p.arr.bpm;
        (p.from * spb, false, if p.looped { p.arr.length_beats * spb } else { 0.0 })
    }

    /// When playback reaches second `local` of a unit, from `pos`.
    fn reaches(u: &Unit, local: f64, pos: f64, end: f64) -> f64 {
        if u.to == f64::INFINITY {
            return local;
        }
        let d = u.from + local - pos;
        if u.to > pos {
            d
        } else if end > 0.0 {
            // Again after the loop.
            d + end
        } else {
            1e6 + u.from
        }
    }

    fn due(&self, u: &Unit, pos: f64, end: f64) -> Due {
        let sr = self.sr();
        let ready = self.pool.store().get(u.recipe.key()).map_or(0, |s| if s.is_done() { usize::MAX } else { s.ready() });
        let whole = if u.to == f64::INFINITY { u.recipe.frames() as f64 / sr + 13.0 } else { u.recipe.frames() as f64 / sr + 1.0 };
        let got = if ready == usize::MAX { whole } else { ready as f64 / sr };
        let cost = self.pool.cost(u.recipe.key()).map_or_else(|| self.cost(u), |c| c as f64);
        Due { left: (whole - got).max(0.0), cost: cost / self.share, at: Self::reaches(u, got, pos, end) }
    }

    /// Clips and loops on the timeline with what they cost live; without
    /// `ids`, the clips that have no recording yet.
    fn spans(&self, fix: f64, ids: &[u32]) -> Vec<Span> {
        let span = |id: u32, u: &Unit| Span { from: if id >= LOOPS { f64::NEG_INFINITY } else { u.from }, to: u.to, cost: self.cost(u) * fix, kept: self.pool.store().get(u.recipe.key()).is_some_and(|s| s.is_done()) };
        if ids.is_empty() {
            return self.units.range(..TRACKS).map(|(id, u)| span(*id, u)).filter(|s| !s.kept).collect();
        }
        ids.iter().map(|id| span(*id, &self.units[id])).collect()
    }

    /// The units to render ahead now.
    fn chosen(&mut self, playing: bool, launching: bool) -> HashSet<u32> {
        let fix = self.gauge.fix;
        let ids: Vec<u32> = self.units.keys().copied().filter(|u| !(TRACKS..LOOPS).contains(u) && (playing || !launching || *u >= LOOPS)).collect();
        let spans = self.spans(fix, &ids);
        let mut desk = self.desk(playing, launching) * fix;
        let peak = desk + ahead::thickest(&spans, |_| false);
        if !self.gauge.decide(peak / fix) {
            return HashSet::new();
        }
        // Tracks whose inserts weigh too much are rendered whole, the dearest
        // first, until the desk has its half.
        let mut out = HashSet::new();
        if playing || !launching {
            let mut tracks: Vec<(f64, u32)> = self.units.range(TRACKS..LOOPS).map(|(id, u)| (self.cost(u) * fix, *id)).collect();
            tracks.sort_by(|a, b| b.0.total_cmp(&a.0));
            for (cost, id) in tracks {
                let kept = self.pool.store().get(self.units[&id].recipe.key()).is_some_and(|s| s.is_done());
                if kept || desk > ahead::GOAL * 0.5 {
                    desk -= cost;
                    out.insert(id);
                }
            }
        }
        out.extend(ahead::choose(&spans, desk, ahead::GOAL).iter().zip(ids).filter(|(out, _)| **out).map(|(_, id)| id));
        out
    }

    /// Measures, decides, asks the pool for what is needed, and moves clips
    /// to their recordings when those are far enough ahead.
    fn tick(&mut self) {
        self.refresh();
        crate::plug::tidy();
        let now = Instant::now();
        let dt = now.duration_since(self.ticked).as_secs_f64();
        self.ticked = now;
        let shared = self.c.shared.clone();
        self.pool.set_slow(shared.slow());
        let (pos, playing, end) = self.place();
        let launching = shared.launching.load(Ordering::Relaxed);
        for t in 0..MAX_TRACKS {
            // Loops that were stopped are done with.
            let id = LOOPS + t as u32;
            if self.sources.contains_key(&id) && shared.launch_state(t) == LaunchState::default() && self.since.elapsed() > Duration::from_secs(1) {
                self.sources.remove(&id);
            }
        }
        self.measure_share(dt);
        // What a stem really took corrects the table.
        for u in self.units.values().filter(|u| u.made.is_some()) {
            if let Some(c) = self.pool.cost(u.recipe.key()).filter(|_| self.learned.insert(u.recipe.key())) {
                self.gauge.rendered(u.units, c as f64);
            }
        }
        if playing || launching {
            let live = self.units.iter().filter(|(id, u)| matches!(self.sources.get(id), Some(None)) && (**id >= LOOPS && launching || **id < TRACKS && playing && u.from <= pos && pos < u.to && !self.track_kept(u.track)));
            let expected = self.desk(playing, launching) - self.inserts(|id| playing && self.plays(id).is_some()) + live.map(|(_, u)| self.cost(u)).sum::<f64>();
            if self.since.elapsed() > Duration::from_secs(1) && shared.preview.load(Ordering::Relaxed) == 0 {
                self.gauge.played(expected, shared.load() as f64, dt.min(1.0));
            }
            if shared.late() > self.late {
                self.gauge.underrun(expected);
            }
        }
        self.late = shared.late();
        let chosen = self.chosen(playing, launching);
        self.ask(&chosen, pos, end);
        if playing || launching {
            self.swap(pos, playing, end);
            if self.warmed.elapsed() > Duration::from_millis(500) {
                self.warmed = now;
                self.warm(pos, end);
            }
        }
        if std::env::var_os("STUDIO_TRACE").is_some() {
            let list: Vec<String> = self.units.iter().map(|(id, u)| format!("{id}:{}{}{:.3}", if self.plays(*id).is_some() { "rec " } else { "" }, if chosen.contains(id) { "ahead " } else { "" }, self.cost(u))).collect();
            eprintln!("[ahead] at {pos:.1} load {:.2} late {} speed {:.3} fix {:.2} on {} missed {} | {}", shared.load(), self.late, self.gauge.speed, self.gauge.fix, self.gauge.on, shared.missed(), list.join(", "));
        }
        self.pool.store().close_unused();
        shared.kept.store(self.kept(), Ordering::Relaxed);
    }

    /// Clips heard from a recording, their own or their track's.
    fn kept(&self) -> u32 {
        self.units.range(..TRACKS).filter(|(id, u)| self.plays(**id).is_some() || self.track_kept(u.track)).count() as u32
    }

    /// How much of the time they ask for the pool's threads get: little while
    /// something else keeps the processor busy.
    fn measure_share(&mut self, secs: f64) {
        let (spent, busy) = (self.pool.spent(), self.pool.at_work());
        let (was, n) = std::mem::replace(&mut self.worked, (spent, busy));
        if n > 0 && busy >= n && secs > 0.02 {
            let got = ((spent - was) / (secs * n as f64)).clamp(0.02, 1.0);
            self.share += (got - self.share) * (secs / 0.6).min(1.0);
        }
    }

    /// Asks the pool for the chosen units, soonest needed first.
    fn ask(&self, chosen: &HashSet<u32>, pos: f64, end: f64) {
        let mut list: Vec<Want> = Vec::new();
        for (id, u) in &self.units {
            let urgent = self.waiting.contains(id);
            if !urgent && (!chosen.contains(id) || u.changed.elapsed() < SETTLE && self.sources.contains_key(id)) {
                continue;
            }
            if self.pool.refused(u.recipe.key()) || self.pool.store().get(u.recipe.key()).is_some_and(|s| s.is_done()) {
                continue;
            }
            // A clip waited for is due as soon as nothing else runs dry.
            // (A track gets there faster once its clips are done.)
            let due = if urgent { 1.0 } else { self.due(u, pos, end).at + if u.made.is_none() { 2.0 } else { 0.0 } };
            match list.iter_mut().find(|w| w.recipe.key() == u.recipe.key()) {
                Some(w) => w.due = w.due.min(due),
                None => list.push(Want { recipe: u.recipe.clone(), due }),
            }
        }
        // A recording that is being played is finished even when its clip has
        // a newer version.
        for (id, r) in self.sources.iter().filter_map(|(id, r)| Some((id, r.as_ref()?))) {
            let whole = self.pool.store().get(r.key()).is_none_or(|s| s.is_done());
            if whole || list.iter().any(|w| w.recipe.key() == r.key()) {
                continue;
            }
            if let Some(u) = self.units.get(id) {
                let ready = self.pool.store().get(r.key()).map_or(0, |s| s.ready());
                list.push(Want { recipe: r.clone(), due: Self::reaches(u, ready as f64 / self.sr(), pos, end) });
            }
        }
        self.pool.want(list);
    }

    /// The recording of a unit, when playback can go over to it now and will
    /// not catch up with its rendering.
    fn covered(&self, id: u32, u: &Unit, pos: f64, playing: bool, end: f64) -> Option<Arc<Stem>> {
        let s = self.pool.store().get(u.recipe.key())?;
        if s.is_done() {
            return Some(s);
        }
        if id >= LOOPS {
            return None;
        }
        // With the others that are being played while they are rendered.
        let mut work = vec![self.due(u, pos, end)];
        if work[0].at < 2.0 {
            return None;
        }
        work.extend(self.units.iter().filter(|(o, v)| **o != id && self.plays(**o) == Some(v.recipe.key())).map(|(_, v)| self.due(v, pos, end)).filter(|d| d.left > 0.0 && d.at > 0.0));
        ahead::in_time(&work, self.power(playing)).then_some(s)
    }

    /// Clips whose recording is ready, or is of a version they no longer are.
    fn swap(&mut self, pos: f64, playing: bool, end: f64) {
        let mut go = Vec::new();
        for (id, u) in &self.units {
            let Some(src) = self.sources.get(id) else { continue };
            let current = src.as_ref().is_some_and(|r| r.key() == u.recipe.key());
            // Its rendering fell behind: live, if there is time for that.
            if current && *id < LOOPS && u.from < pos + 1.0 && pos < u.to {
                let d = self.due(u, pos, end);
                if d.left > 0.0 && d.at < 1.4 {
                    go.push(*id);
                    continue;
                }
            }
            if current && !self.waiting.contains(id) {
                continue;
            }
            let unsettled = src.is_none() && u.changed.elapsed() < SETTLE && !self.waiting.contains(id);
            if !unsettled && self.covered(*id, u, pos, playing, end).is_some() || src.is_some() && !self.waiting.contains(id) {
                go.push(*id);
            }
        }
        for id in go {
            if id >= LOOPS {
                self.c.push(Job::Relaunch { track: (id - LOOPS) as usize, set: self.loops.clone(), tries: 0 });
            } else if id >= TRACKS {
                self.c.push(Job::Track { track: (id - TRACKS) as usize, tries: 0 });
            } else if let Some(slot) = lock(&self.c.project).slots.get(&id).copied() {
                self.c.push(Job::Clip { uid: id, slot, tries: 0 });
            }
        }
    }

    /// Brings the next seconds of the recordings into memory.
    fn warm(&self, pos: f64, end: f64) {
        let sr = self.sr();
        for (id, u) in &self.units {
            let Some(s) = self.plays(*id).and_then(|k| self.pool.store().get(k)) else { continue };
            if *id >= LOOPS {
                let at = self.c.shared.launcher_pos.load(Ordering::Relaxed) as i64 - self.c.shared.launch_start((*id - LOOPS) as usize);
                s.warm(at.max(0) as usize, (3.0 * sr) as usize);
                continue;
            }
            if u.from < pos + 3.0 && pos < u.to + 12.0 {
                s.warm(((pos - u.from).max(0.0) * sr) as usize, (3.0 * sr) as usize);
            }
            if end > 0.0 && pos + 3.0 > end && u.from < pos + 3.0 - end {
                s.warm(0, (3.0 * sr) as usize);
            }
        }
    }

    /// The recording a unit plays from.
    fn plays(&self, id: u32) -> Option<StemKey> {
        self.sources.get(&id)?.as_ref().map(|r| r.key())
    }

    /// Whether a unit fits in the audio thread's time, played live.
    fn affords(&self, id: u32, pos: f64, playing: bool, launching: bool) -> bool {
        if !self.gauge.on {
            return true;
        }
        let Some(u) = self.units.get(&id) else { return true };
        // A track live again brings its live clips.
        let heard = |v: &Unit| !self.track_kept(v.track) || v.track as u32 + TRACKS == id;
        let others = self.units.iter().filter(|(o, v)| !(TRACKS..LOOPS).contains(*o) && **o != id && matches!(self.sources.get(o), Some(None)) && (**o >= LOOPS || heard(v) && v.from < u.to && u.from < v.to && v.to > pos)).map(|(_, v)| self.cost(v)).sum::<f64>();
        let own = if (TRACKS..LOOPS).contains(&id) { 0.0 } else { self.cost(u) };
        let kept = self.inserts(|o| o != id && playing && self.plays(o).is_some());
        (self.desk(playing, launching) - kept + others + own) * self.gauge.fix < ahead::FULL
    }

    /// Waits until the song can start from `beat` and never catch up with
    /// what is still being rendered; then the recording of each clip.
    fn head_start(&mut self, beat: f64, looped: bool, go_on: impl Fn() -> bool) -> HashMap<u32, Arc<Stem>> {
        let asked = Instant::now();
        self.share = self.share.min(ahead::free_share());
        let mut looked = asked;
        loop {
            self.refresh();
            self.measure_share(looked.elapsed().as_secs_f64());
            looked = Instant::now();
            let (pos, end) = {
                let spb = 60.0 / self.seen.0.bpm;
                (beat * spb, if looped { self.seen.0.length_beats * spb } else { 0.0 })
            };
            let chosen = self.chosen(true, false);
            self.ask(&chosen, pos, end);
            let store = self.pool.store();
            let failed = |u: &Unit| self.pool.refused(u.recipe.key());
            let mut keys = HashSet::new();
            let work: Vec<(u32, Due)> = self.units.iter().filter(|(id, u)| chosen.contains(id) && !failed(u) && keys.insert(u.recipe.key())).map(|(id, u)| (*id, self.due(u, pos, end))).collect();
            let dues: Vec<Due> = work.iter().map(|w| w.1).filter(|d| d.at < 1e5).collect();
            // What would be played live if it started now.
            let left = self.desk(true, false) + ahead::thickest(&self.spans(1.0, &[]), |_| false);
            let late = asked.elapsed() > if left * self.gauge.fix > 1.0 { LONG_START } else { HEAD_START };
            if late || !go_on() || ahead::in_time(&dues, self.power(true)) {
                // After waiting in vain, only as many as will do together.
                let mut taken: Vec<Due> = Vec::new();
                return self
                    .units
                    .iter()
                    .filter_map(|(id, u)| {
                        let s = store.get(u.recipe.key())?;
                        if s.is_done() || chosen.contains(id) && !late {
                            return Some((*id, s));
                        }
                        taken.push(self.due(u, pos, end));
                        if chosen.contains(id) && ahead::in_time(&taken, self.power(true)) {
                            return Some((*id, s));
                        }
                        taken.pop();
                        None
                    })
                    .collect();
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Notes what the clips of a mixer play from.
    fn playing_from(&mut self, stems: &HashMap<u32, Arc<Stem>>) {
        for (id, u) in self.units.iter().filter(|(id, _)| **id < LOOPS) {
            self.sources.insert(*id, stems.contains_key(id).then(|| u.recipe.clone()));
        }
        lock(&self.c.project).recorded = stems.keys().copied().collect();
        self.c.shared.kept.store(self.kept(), Ordering::Relaxed);
        self.waiting.clear();
        self.ticked = Instant::now();
        self.worked = (self.pool.spent(), self.pool.at_work());
    }

    /// Frees what the audio thread is done with; builds again what came late.
    fn collect(&mut self) {
        while let Some(t) = self.trash.pop() {
            match t {
                Trash::LateClip { deck: Deck::Arranger, slot, tag, .. } => {
                    let uid = lock(&self.c.project).slots.iter().find(|(_, s)| **s == slot).map(|(u, _)| *u).unwrap_or(0);
                    self.pace = (self.pace * 1.6).min(2.0);
                    if self.c.shared.playing.load(Ordering::Relaxed) && tag < 8 {
                        self.c.push(Job::Clip { uid, slot, tries: tag + 1 });
                    }
                }
                Trash::LateTrack { track, tag, .. } => {
                    self.pace = (self.pace * 1.6).min(2.0);
                    if self.c.shared.playing.load(Ordering::Relaxed) && tag < 8 {
                        self.c.push(Job::Track { track: track as usize, tries: tag + 1 });
                    }
                }
                Trash::LateMixer(_) => {
                    self.pace = (self.pace * 1.6).min(2.0);
                    self.c.push(Job::Reload);
                }
                _ => {}
            }
        }
    }

    /// The clock and timeline of a deck, and how far ahead a build that
    /// takes `secs` must aim.
    fn aim(&self, deck: Deck, secs: f64) -> (u64, u64) {
        let s = &self.c.shared;
        let r = Ordering::Relaxed;
        let (clock, pos, end) = s.read(|s| match deck {
            Deck::Arranger => (s.clock.load(r), s.pos.load(r), s.loop_end.load(r)),
            Deck::Launcher => (s.launcher_clock.load(r), s.launcher_pos.load(r), 0),
            Deck::Hand => (0, 0, 0),
        });
        let ahead = ((secs * 1.5 + 0.012) * s.rate() as f64) as u64 + 2 * self.c.tuning.chunk as u64;
        let mut at = pos + ahead;
        if end > 0 && at >= end {
            at = (at - end) % end;
        }
        (clock + ahead, at)
    }

    fn timed<T>(&mut self, f: impl FnOnce(&mut Self) -> T) -> T {
        let t = Instant::now();
        let v = f(self);
        // Slow to forget, quick to learn.
        let took = t.elapsed().as_secs_f64();
        self.pace = if took > self.pace { took } else { self.pace * 0.9 + took * 0.1 };
        v
    }

    fn spec_slots(p: &Project) -> Vec<SlotId> {
        p.arr.clips.iter().map(|c| p.slots.get(&c.uid).copied().unwrap_or(0)).collect()
    }

    fn mixer(&self, arr: &Arrangement, slots: &[SlotId], beat: f64, looped: bool, stems: &HashMap<u32, Arc<Stem>>) -> Result<Box<Mixer>, String> {
        let of = |i: usize| stems.get(&arr.clips[i].uid).cloned();
        let track = |t: usize| stems.get(&(TRACKS + t as u32)).cloned();
        Mixer::new(&MixerSpec { arr, sr: self.c.shared.rate() as f64, beat, preroll: PREROLL, looped, live: true, slots: Some(slots), stems: Some(&of), tracks: Some(&track), resolver: &self.c.resolver }).map(|mut m| {
            if lock(&self.c.project).open {
                m.go_on();
            }
            Box::new(m)
        })
    }

    fn job(&mut self, job: Job) -> Result<(), String> {
        let c = self.c.clone();
        let sr = c.shared.rate() as f64;
        match job {
            Job::Hand(None) => lock(&c.tx).send(Cmd::Hand(None)),
            Job::Hand(Some(h)) => {
                let since = c.begin();
                let m = Mixer::hand(&h.arr, h.track, h.play.as_ref(), h.mic, sr, &c.resolver);
                let e = m.as_ref().err().cloned();
                c.finish(since, Deck::Hand, m.ok().map(|m| Cmd::Hand(Some((Box::new(m), h.track as u8)))));
                return e.map_or(Ok(()), Err);
            }
            Job::Play { beat, gen, start } => {
                let looped = lock(&c.project).looped;
                let stems = self.head_start(beat, looped, || c.gen.load(Ordering::Acquire) == gen);
                if c.gen.load(Ordering::Acquire) != gen {
                    return Ok(());
                }
                let since = c.begin();
                let (arr, slots, looped) = {
                    let p = lock(&c.project);
                    (p.arr.clone(), Self::spec_slots(&p), p.looped)
                };
                // An edit on the way: its clip plays live, or waits its turn.
                let stems: HashMap<u32, Arc<Stem>> = if Arc::ptr_eq(&arr, &self.seen.0) { stems } else { HashMap::new() };
                let m = self.mixer(&arr, &slots, beat, looped, &stems);
                self.playing_from(&stems);
                self.since = Instant::now();
                let e = m.as_ref().err().cloned();
                if let Some(ready) = &start.after {
                    let end = Instant::now() + Duration::from_secs(2);
                    while !ready.load(Ordering::Acquire) && Instant::now() < end {
                        std::thread::sleep(Duration::from_millis(1));
                    }
                }
                c.finish(since, Deck::Arranger, m.ok().map(|mixer| Cmd::Play { mixer, gen, count: start.count }));
                if let Some(e) = e {
                    return Err(e);
                }
                // The next jobs aim at its clock: wait until it runs.
                for _ in 0..400 {
                    let playing = c.shared.playing.load(Ordering::Acquire) && c.shared.gen_played.load(Ordering::Acquire) == gen;
                    if playing || c.gen.load(Ordering::Acquire) != gen {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                c.tell(Event::Started);
            }
            Job::Reload => {
                if !c.shared.playing.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let gen = c.gen.load(Ordering::Acquire);
                let since = c.begin();
                let (arr, slots, looped) = {
                    let p = lock(&c.project);
                    (p.arr.clone(), Self::spec_slots(&p), p.looped)
                };
                // The place in the music stays: beats, at the old tempo.
                let spb = f64::from_bits(c.shared.spb.load(Ordering::Acquire));
                let (at, pos) = self.aim(Deck::Arranger, self.pace.max(0.05) * (1.0 + arr.clips.len() as f64 * 0.2));
                let beat = pos as f64 / if spb > 0.0 { spb } else { sr * 60.0 / arr.bpm };
                self.refresh();
                let (now, playing, end) = self.place();
                // Seconds change with the tempo, beats do not.
                let now = now / spb.max(1.0) * sr * 60.0 / arr.bpm;
                let stems: HashMap<u32, Arc<Stem>> = self.units.iter().filter(|(id, _)| **id < LOOPS).filter_map(|(id, u)| self.covered(*id, u, now, playing, end).map(|s| (*id, s))).collect();
                let m = self.timed(|b| b.mixer(&arr, &slots, beat, looped, &stems));
                self.playing_from(&stems);
                let e = m.as_ref().err().cloned();
                c.finish(since, Deck::Arranger, m.ok().map(|mixer| Cmd::Swap { mixer, at, gen }));
                return e.map_or(Ok(()), Err);
            }
            Job::Clip { uid, slot, tries } => {
                if !c.shared.playing.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let since = c.begin();
                let (arr, live) = {
                    let p = lock(&c.project);
                    (p.arr.clone(), p.slots.get(&uid) == Some(&slot))
                };
                let found = arr.clips.iter().position(|k| live && k.uid == uid);
                self.refresh();
                let (now, playing, end) = self.place();
                let stem = self.units.get(&uid).filter(|_| found.is_some()).and_then(|u| self.covered(uid, u, now, playing, end));
                // A recording that ran dry is worse than anything.
                let dry = self.units.get(&uid).zip(self.plays(uid)).is_some_and(|(u, k)| k == u.recipe.key());
                if found.is_some() && stem.is_none() && !dry && !self.pool.refused(self.units.get(&uid).map_or(0, |u| u.recipe.key())) && !self.affords(uid, now, playing, c.shared.launching.load(Ordering::Relaxed)) {
                    // Too much to play live: the version before goes on until
                    // the new one is rendered far enough.
                    c.finish(since, Deck::Arranger, None);
                    self.waiting.insert(uid);
                    return Ok(());
                }
                let secs = if stem.is_some() { 0.0 } else { self.pace * (1 + tries) as f64 };
                let (at, pos) = self.aim(Deck::Arranger, secs);
                let key = self.units.get(&uid).filter(|_| stem.is_some()).map(|u| u.recipe.clone());
                let built = match (found, stem) {
                    (Some(i), Some(s)) => {
                        let mut p = ClipPlayer::recorded(s, &arr.clips[i], arr.bpm, sr);
                        p.prepare(pos as i64, 0);
                        let track = arr.tracks.iter().position(|t| t.id == arr.clips[i].track).unwrap_or(0);
                        Ok((track as u8, Some(Box::new(p))))
                    }
                    (Some(i), None) => self.timed(|b| b.clip(&arr, i, pos)).map(|(t, p)| (t, Some(p))),
                    _ => Ok((0, None)),
                };
                self.waiting.remove(&uid);
                if self.units.contains_key(&uid) {
                    self.sources.insert(uid, key.clone());
                }
                {
                    let mut p = lock(&c.project);
                    if key.is_some() {
                        p.recorded.insert(uid);
                    } else {
                        p.recorded.remove(&uid);
                    }
                }
                let e = built.as_ref().err().cloned();
                c.finish(since, Deck::Arranger, built.ok().map(|(track, player)| Cmd::Clip { deck: Deck::Arranger, slot, track, player, at, tag: tries }));
                return e.map_or(Ok(()), Err);
            }
            Job::Track { track, tries } => {
                if !c.shared.playing.load(Ordering::Relaxed) {
                    return Ok(());
                }
                let id = TRACKS + track as u32;
                let since = c.begin();
                self.refresh();
                let (now, playing, end) = self.place();
                let stem = self.units.get(&id).and_then(|u| self.covered(id, u, now, playing, end));
                let dry = self.units.get(&id).zip(self.plays(id)).is_some_and(|(u, k)| k == u.recipe.key());
                if stem.is_none() && !dry && self.units.get(&id).is_some_and(|u| !self.pool.refused(u.recipe.key())) && !self.affords(id, now, playing, c.shared.launching.load(Ordering::Relaxed)) {
                    c.finish(since, Deck::Arranger, None);
                    self.waiting.insert(id);
                    return Ok(());
                }
                let live = stem.is_none();
                let (at, pos) = self.aim(Deck::Arranger, if live { self.pace * (1 + tries) as f64 } else { 0.0 });
                let (player, chain) = match stem {
                    Some(s) => {
                        let mut p = ClipPlayer::recorded(s, &ArrangementClip::default(), self.seen.0.bpm, sr);
                        p.prepare(pos as i64, 0);
                        (Some(Box::new(p)), None)
                    }
                    None => {
                        // The inserts, as they would be by then.
                        let (arr, files) = (self.seen.0.clone(), self.files.clone());
                        let Some(t) = arr.tracks.get(track) else {
                            c.finish(since, Deck::Arranger, None);
                            return Ok(());
                        };
                        let clips = arr.clips.iter().filter(|c| c.track == t.id).map(|c| (c.clone(), self.units.get(&c.uid).map(|u| u.recipe.key()))).collect();
                        let chain = self.timed(|b| TrackRecipe::new(t, clips, arr.bpm, sr, files).player(Some(b.pool.store())).map(|p| p.into_chain(pos as usize, (PREROLL * sr) as usize)));
                        match chain {
                            Ok(ch) => (None, Some(Box::new(ch))),
                            Err(e) => {
                                c.finish(since, Deck::Arranger, None);
                                return Err(e);
                            }
                        }
                    }
                };
                self.waiting.remove(&id);
                let source = self.units.get(&id).filter(|_| !live).map(|u| u.recipe.clone());
                if self.units.contains_key(&id) {
                    self.sources.insert(id, source);
                } else {
                    self.sources.remove(&id);
                }
                c.finish(since, Deck::Arranger, Some(Cmd::Track { track: track as u8, player, chain, at, tag: tries }));
            }
            Job::Chain { track } => {
                let since = c.begin();
                let arr = lock(&c.project).arr.clone();
                let chain = arr.tracks.get(track).map(|t| Ok::<_, String>(Chain::of(t, sr)?.at(arr.bpm))).transpose();
                let e = chain.as_ref().err().cloned();
                c.finish(since, Deck::Arranger, chain.ok().flatten().map(|ch| Cmd::Chain { track: track as u8, chain: Box::new(ch) }));
                return e.map_or(Ok(()), Err);
            }
            Job::MasterChain => {
                let since = c.begin();
                let arr = lock(&c.project).arr.clone();
                let chain = Chain::new(&arr.master_fx, &[], sr).map(|c| c.at(arr.bpm));
                let e = chain.as_ref().err().cloned();
                c.finish(since, Deck::Arranger, chain.ok().map(|ch| Cmd::MasterChain(Box::new(ch))));
                return e.map_or(Ok(()), Err);
            }
            Job::Master => {
                let since = c.begin();
                let arr = lock(&c.project).arr.clone();
                let m = Master::new(&arr, sr);
                let e = m.as_ref().err().cloned();
                c.finish(since, Deck::Arranger, m.ok().map(|m| Cmd::Master(Box::new(m))));
                return e.map_or(Ok(()), Err);
            }
            Job::Launch { tracks, set } => {
                self.loops = set.clone();
                self.loops_ready(&tracks);
                let since = c.begin();
                let built = (|| {
                    let mut players = Vec::new();
                    for &t in &tracks {
                        if let Some(Some((scene, p))) = set.loops.get(t) {
                            players.push((t as u8, *scene, self.endless(t, p, set.bpm)?));
                        }
                    }
                    // The first launch brings the deck.
                    let deck = if c.shared.launching.load(Ordering::Relaxed) {
                        None
                    } else {
                        let mut m = self.mixer(&set.arrangement(), &[], 0.0, false, &HashMap::new())?;
                        m.enable_dj();
                        Some(m)
                    };
                    Ok::<_, String>((deck, players))
                })();
                c.finish(since, Deck::Launcher, None);
                let (deck, players) = built?;
                let mut tx = lock(&c.tx);
                if let Some(m) = deck {
                    tx.send(Cmd::Launcher(m));
                }
                for (track, scene, player) in players {
                    let s = pattern_sends(set.loops[track as usize].as_ref().map(|(_, p)| p));
                    tx.param(Deck::Launcher, Param::SendReverb { track, v: s.reverb as f32 });
                    tx.param(Deck::Launcher, Param::SendDelay { track, v: s.delay as f32 });
                    tx.send(Cmd::Launch { track, scene, player });
                }
                drop(tx);
                // Another launch right behind must find the deck running.
                for _ in 0..200 {
                    if c.shared.launching.load(Ordering::Acquire) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                c.tell(Event::Started);
            }
            Job::Relaunch { track, set, tries } => {
                let Some(Some((_, p))) = set.loops.get(track) else { return Ok(()) };
                self.loops = set.clone();
                self.refresh();
                let id = LOOPS + track as u32;
                let stem = self.units.get(&id).and_then(|u| self.covered(id, u, 0.0, true, 0.0));
                if stem.is_none() && !self.pool.refused(self.units.get(&id).map_or(0, |u| u.recipe.key())) && !self.affords(id, 0.0, c.shared.playing.load(Ordering::Relaxed), true) {
                    self.waiting.insert(id);
                    return Ok(());
                }
                self.waiting.remove(&id);
                let source = self.units.get(&id).filter(|_| stem.is_some()).map(|u| u.recipe.clone());
                self.sources.insert(id, source);
                let since = c.begin();
                let start = c.shared.read(|s| s.launch_start[track].load(Ordering::Relaxed)) as i64;
                let (at, pos) = self.aim(Deck::Launcher, self.pace * (1 + tries) as f64);
                let built = self.timed(|b| {
                    let mut e = b.endless(track, p, set.bpm)?;
                    e.place(start, start);
                    e.prepare(pos as i64, (PREROLL * sr) as usize);
                    Ok::<_, String>(e)
                });
                let e = built.as_ref().err().cloned();
                c.finish(since, Deck::Launcher, built.ok().map(|p| Cmd::Clip { deck: Deck::Launcher, slot: track as SlotId, track: track as u8, player: Some(p), at, tag: tries }));
                return e.map_or(Ok(()), Err);
            }
            Job::LaunchReload { set } => {
                self.loops = set.clone();
                self.loops_ready(&(0..set.loops.len()).collect::<Vec<_>>());
                let mut m = self.mixer(&set.arrangement(), &[], 0.0, false, &HashMap::new())?;
                m.enable_dj();
                let mut players = Vec::new();
                for (i, l) in set.loops.iter().enumerate() {
                    if let Some((scene, p)) = l {
                        players.push((i, *scene, self.endless(i, p, set.bpm)?));
                    }
                }
                let mut tx = lock(&c.tx);
                tx.send(Cmd::Launcher(m));
                for (track, scene, player) in players {
                    tx.send(Cmd::Launch { track: track as u8, scene, player });
                }
            }
            Job::Preview { which, arr, looped, follow } => {
                let a = *arr;
                let (beat, at) = if follow {
                    let pos = c.shared.preview.load(Ordering::Relaxed);
                    if pos == 0 {
                        return Ok(());
                    }
                    let at = pos - 1 + ((self.pace * 1.5 + 0.03) * sr) as u64;
                    (at as f64 / (sr * 60.0 / a.bpm), Some(at))
                } else {
                    (0.0, None)
                };
                let p = Preview::new(&a, looped, beat, sr, &c.resolver)?;
                lock(&c.tx).send(Cmd::Preview { which, preview: Box::new(p), at });
                if which == 0 && !follow {
                    c.tell(Event::Started);
                }
            }
            Job::Collect | Job::Plan | Job::Quit => {}
        }
        Ok(())
    }

    /// Has the loops about to start rendered, if they are too much to play
    /// live, and notes what each plays from.
    fn loops_ready(&mut self, tracks: &[usize]) {
        let asked = Instant::now();
        let playing = self.c.shared.playing.load(Ordering::Relaxed);
        loop {
            self.refresh();
            let chosen = self.chosen(playing, true);
            let (pos, _, end) = self.place();
            self.ask(&chosen, pos, end);
            let missing = tracks.iter().map(|t| LOOPS + *t as u32).filter(|id| chosen.contains(id)).any(|id| self.pool.store().get(self.units[&id].recipe.key()).is_none_or(|s| !s.is_done()) && !self.pool.refused(self.units[&id].recipe.key()));
            if !missing || asked.elapsed() > HEAD_START {
                break;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        for t in tracks {
            let id = LOOPS + *t as u32;
            if let Some(u) = self.units.get(&id) {
                let whole = self.pool.store().get(u.recipe.key()).filter(|s| s.is_done());
                self.sources.insert(id, whole.map(|_| u.recipe.clone()));
            }
        }
        self.since = Instant::now();
    }

    /// A launcher's loop: its recording when it is to play from one.
    fn endless(&self, track: usize, p: &TrackConfig, bpm: f64) -> Result<Box<ClipPlayer>, String> {
        let stem = self.plays(LOOPS + track as u32).and_then(|k| self.pool.store().get(k));
        let mut e = match stem {
            Some(s) => ClipPlayer::recorded_loop(s),
            None => ClipPlayer::endless(p, bpm, self.c.shared.rate() as f64)?,
        };
        e.prepare(0, 0);
        Ok(Box::new(e))
    }

    /// Clip `i` ready to sound from timeline frame `pos`.
    fn clip(&self, arr: &Arrangement, i: usize, pos: u64) -> Result<(u8, Box<ClipPlayer>), String> {
        let sr = self.c.shared.rate() as f64;
        let clip = &arr.clips[i];
        let track = arr.tracks.iter().position(|t| t.id == clip.track).ok_or("a clip has no track")?;
        let audio = clip_audio(clip, arr.bpm, &self.c.resolver, sr)?;
        let mut p = ClipPlayer::new(&ClipSource { clip, lanes: &arr.tracks[track].automation.lanes, audio }, arr.bpm, sr)?;
        p.prepare(pos as i64, (PREROLL * sr) as usize);
        Ok((track as u8, Box::new(p)))
    }
}

/* ── the player ─────────────────────────────────────────────── */

/// Playback, for a window: the arrangement, the launcher, previews.
pub struct Player {
    c: Arc<Common>,
    pub shared: Arc<Shared>,
    events: Receiver<Event>,
    wake: std::os::unix::net::UnixStream,
    quit: Arc<AtomicBool>,
    threads: Vec<std::thread::JoinHandle<()>>,
    /// The arrangement the audio thread was last told of.
    last: Arc<Arrangement>,
    launch: LaunchSet,
    /// The armed track as the audio thread was last told of it.
    armed: Option<Armed>,
    /// Playing, or about to; and whether it was seen to.
    want: bool,
    heard: bool,
    collected: Instant,
}

impl Player {
    /// Starts the threads; the sound device opens with the first sound.
    /// `stems`: the folder for what is rendered ahead.
    pub fn new(home: PathBuf, stems: PathBuf, spec: Spec, tuning: Tuning) -> Player {
        let rate = 44_100;
        let shared = Arc::new(Shared::default());
        shared.rate.store(rate, Ordering::Relaxed);
        shared.asleep.store(true, Ordering::Relaxed);
        shared.ns();
        let (cmd_tx, cmd_rx) = ring::<Cmd>(4096);
        let (trash_tx, trash_rx) = ring::<Trash>(4096);
        let (etx, erx) = channel();
        let (near, far) = std::os::unix::net::UnixStream::pair().expect("a socket pair");
        let _ = (near.set_nonblocking(true), far.set_nonblocking(true));
        let far = Arc::new(far);
        let quit = Arc::new(AtomicBool::new(false));
        let mut engine = LiveEngine::new(rate as f64, trash_tx);
        engine.scope = shared.scope.clone();
        let audio = AudioThread {
            engine,
            rx: cmd_rx,
            shared: shared.clone(),
            spec,
            tuning,
            events: etx.clone(),
            wake: far.clone(),
            quit: quit.clone(),
        };
        let audio = std::thread::Builder::new().name("studio-audio".into()).spawn(move || audio.run()).expect("a thread");
        let c = Arc::new(Common {
            tx: Mutex::new(Tx { ring: cmd_tx, seq: 0, log: Vec::new(), building: 0, audio: audio.thread().clone() }),
            jobs: Mutex::new(Default::default()),
            ready: Condvar::new(),
            project: Mutex::new(Project { arr: Arc::new(Arrangement::default()), slots: HashMap::new(), looped: false, open: false, from: 0.0, recorded: HashSet::new() }),
            shared: shared.clone(),
            tuning,
            resolver: HomeResolver { home },
            gen: AtomicU32::new(0),
            events: etx,
            wake: far,
        });
        let now = Instant::now();
        let builder = c.clone();
        let files = c.resolver.clone();
        let builder = std::thread::Builder::new().name("studio-build".into()).spawn(move || {
                let empty = (Arc::new(Arrangement::default()), Arc::new(LaunchSet::default()));
                Builder {
                    c: builder,
                    trash: trash_rx,
                    pace: 0.02,
                    files: Arc::new(files),
                    pool: Pool::new(Store::new(stems, None)),
                    gauge: Gauge::new(tuning.speed),
                    loops: empty.1.clone(),
                    seen: empty,
                    units: BTreeMap::new(),
                    sources: HashMap::new(),
                    waiting: HashSet::new(),
                    learned: HashSet::new(),
                    ticked: now,
                    warmed: now,
                    late: 0,
                    share: 1.0,
                    worked: (0.0, 0),
                    since: now,
                }
                .run()
            }).expect("a thread");
        Player { c, shared, events: erx, wake: near, quit, threads: vec![audio, builder], last: Arc::new(Arrangement::default()), launch: LaunchSet::default(), armed: None, want: false, heard: false, collected: Instant::now() }
    }

    /// Makes the engine and its helpers take `factor` times as long: how the
    /// tests try a slower machine, or one that gets hot.
    #[doc(hidden)]
    pub fn pretend_slow(&self, factor: f64) {
        self.shared.slow.store((factor * 100.0) as u32, Ordering::Relaxed);
    }

    /// Readable when [`Player::events`] has something.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    pub fn events(&mut self) -> Vec<Event> {
        let mut buf = [0u8; 64];
        while matches!((&self.wake).read(&mut buf), Ok(n) if n > 0) {}
        let v: Vec<Event> = self.events.try_iter().collect();
        if v.iter().any(|e| matches!(e, Event::NoSound(_)) || matches!(e, Event::Failed(_)) && !self.shared.playing.load(Ordering::Acquire)) {
            self.want = false;
        }
        v
    }

    fn param(&self, deck: Deck, p: Param) {
        lock(&self.c.tx).param(deck, p);
    }

    fn send(&self, c: Cmd) {
        lock(&self.c.tx).send(c);
    }

    /// Playing, or being made ready to.
    pub fn is_playing(&self) -> bool {
        self.want
    }

    /// Call now and then while something plays: frees what is done with, and
    /// notices the end of the song. True when it just ended.
    pub fn poll(&mut self) -> bool {
        if self.collected.elapsed() > Duration::from_millis(400) {
            self.collected = Instant::now();
            self.c.push(Job::Collect);
        }
        let ended = self.want && !self.shared.playing.load(Ordering::Acquire) && lock(&self.c.jobs).iter().all(|j| !matches!(j, Job::Play { .. })) && self.shared.gen_played.load(Ordering::Acquire) == self.c.gen.load(Ordering::Acquire) && self.heard;
        if self.shared.playing.load(Ordering::Acquire) {
            self.heard = true;
        }
        if ended {
            self.want = false;
        }
        ended
    }

    pub fn play(&mut self, a: &Arrangement, beat: f64, looped: bool) {
        self.start(a, beat, looped, false, Start::default());
    }

    /// Plays to record over it: `count` beats of the metronome first, and no
    /// end. `after`: what has to be running before it starts.
    pub fn play_to_record(&mut self, a: &Arrangement, beat: f64, looped: bool, count: u32, after: Option<Arc<AtomicBool>>) {
        self.start(a, beat, looped, true, Start { count, after });
    }

    /// A recording begins over what plays: no end from now on.
    pub fn open_end(&mut self) {
        lock(&self.c.project).open = true;
        self.send(Cmd::End(u64::MAX / 2));
    }

    /// The recording is over: the song ends again where its clips do.
    pub fn close(&mut self) {
        if std::mem::take(&mut lock(&self.c.project).open) {
            self.send(Cmd::End(self.end_frame(&self.last)));
        }
    }

    fn end_frame(&self, a: &Arrangement) -> u64 {
        (end_beats(a) * self.shared.rate() as f64 * 60.0 / a.bpm).ceil() as u64
    }

    fn start(&mut self, a: &Arrangement, beat: f64, looped: bool, open: bool, start: Start) {
        self.sync(a);
        self.stop_only();
        self.want = true;
        self.heard = false;
        {
            let mut p = lock(&self.c.project);
            (p.looped, p.open, p.from) = (looped, open, beat);
        }
        let gen = self.c.gen.load(Ordering::Acquire);
        self.c.push(Job::Play { beat, gen, start });
    }

    fn stop_only(&mut self) {
        // A play asked before this stop is dropped.
        let gen = self.c.gen.fetch_add(1, Ordering::AcqRel) + 1;
        self.send(Cmd::Stop { gen });
        self.want = false;
    }

    pub fn stop(&mut self) {
        lock(&self.c.jobs).retain(|j| !matches!(j, Job::Play { .. } | Job::Reload | Job::Clip { .. } | Job::Chain { .. } | Job::Track { .. }));
        self.stop_only();
    }

    pub fn set_loop(&mut self, a: &Arrangement, on: bool) {
        lock(&self.c.project).looped = on;
        self.send(Cmd::Loop(on.then(|| self.loop_frame(a))));
    }

    fn loop_frame(&self, a: &Arrangement) -> u64 {
        (a.length_beats * self.shared.rate() as f64 * 60.0 / a.bpm).round() as u64
    }

    /// A live knob or pad of the launcher: heard from the next block.
    pub fn dj(&mut self, track: u8, key: crate::dj::Key, v: f32) {
        self.send(Cmd::Dj { track, key, v });
    }

    /// Every live effect back to rest on the next bar.
    pub fn dj_drop(&mut self) {
        self.send(Cmd::DjDrop);
    }

    /// What a launched loop waits for, in beats.
    pub fn set_quant(&mut self, beats: f32) {
        self.send(Cmd::Quant(beats));
    }

    pub fn set_metronome(&mut self, on: bool) {
        self.send(Cmd::Metronome(on));
    }

    /// The gain into the limiter the last loudness measure asked for.
    pub fn set_trim(&mut self, db: f64) {
        self.send(Cmd::Trim(db));
    }

    /* ── by hand ── */

    /// Arms a track to be played by hand with `play` (one instrument), or
    /// with the microphone; `None`: nobody plays. Called again whenever the
    /// project changes: only what differs is built.
    pub fn arm(&mut self, a: &Arrangement, hand: Option<(usize, Option<&TrackConfig>)>, mic: Option<Consumer<f32>>) {
        let Some((track, play)) = hand.filter(|h| h.0 < a.tracks.len()) else {
            if self.armed.take().is_some() {
                self.c.push(Job::Hand(None));
            }
            return;
        };
        let new = Armed { track, arr: hand_arrangement(a, track), play: play.cloned(), mic: mic.is_some() || self.armed.as_ref().is_some_and(|o| o.mic && o.track == track && play.is_none()) };
        let moves = self.armed.as_ref().filter(|_| mic.is_none()).and_then(|old| old.moves(&new));
        match moves {
            Some(m) => m.into_iter().for_each(|m| self.param(Deck::Hand, m)),
            // What cannot be moved in place takes the microphone's line with
            // it: the window arms it again.
            None => self.c.push(Job::Hand(Some(Box::new(Hand { arr: Arc::new(a.clone()), track, play: new.play.clone(), mic })))),
        }
        self.armed = Some(new);
    }

    /// Whether arming `track` for the microphone again, as `a` is now, needs
    /// its line anew.
    pub fn wants_mic(&self, a: &Arrangement, track: usize) -> bool {
        let new = Armed { track, arr: hand_arrangement(a, track), play: None, mic: true };
        self.armed.as_ref().and_then(|o| o.moves(&new)).is_none()
    }

    /// A line to the armed track, for the thread that reads the keyboard.
    pub fn line(&self) -> Line {
        Line { c: self.c.clone() }
    }

    /* ── previews ── */

    /// Plays a pattern on its own; `which` 0 the editor's preview, 1 a note.
    pub fn preview(&mut self, which: u8, p: &TrackConfig, looped: bool) {
        self.c.push(Job::Preview { which, arr: Box::new(pattern_arrangement(p)), looped, follow: false });
    }

    /// The pattern previewed changed: the new one takes over where it is.
    pub fn preview_changed(&mut self, p: &TrackConfig, looped: bool) {
        self.c.push(Job::Preview { which: 0, arr: Box::new(pattern_arrangement(p)), looped, follow: true });
    }

    /// Plays a WAV file under the home folder.
    pub fn preview_file(&mut self, path: &str) {
        let a = Arrangement {
            master: 1.0,
            length_beats: 4.0,
            tracks: vec![ArrangementTrack { id: "f".into(), level: 1.0, ..Default::default() }],
            clips: vec![ArrangementClip { track: "f".into(), audio: Some(crate::engine::AudioClipConfig { src: path.into(), ..Default::default() }), ..Default::default() }],
            ..Arrangement::default()
        };
        self.c.push(Job::Preview { which: 0, arr: Box::new(a), looped: false, follow: false });
    }

    pub fn stop_preview(&mut self, which: u8) {
        lock(&self.c.jobs).retain(|j| !matches!(j, Job::Preview { which: w, .. } if *w == which));
        self.send(Cmd::PreviewStop { which });
    }

    /* ── launcher ── */

    /// Starts the loops of `set` on these tracks at the next bar.
    pub fn launch(&mut self, set: &LaunchSet, tracks: &[usize]) {
        self.launch = set.clone();
        self.c.push(Job::Launch { tracks: tracks.to_vec(), set: Arc::new(set.clone()) });
    }

    pub fn launch_stop(&mut self, track: usize, now: bool) {
        lock(&self.c.jobs).retain(|j| !matches!(j, Job::Relaunch { track: t, .. } if *t == track) && !matches!(j, Job::Launch { tracks, .. } if *tracks == [track]));
        if let Some(l) = self.launch.loops.get_mut(track) {
            *l = None;
        }
        self.send(Cmd::LaunchStop { track: track as u8, now });
    }

    pub fn launch_stop_all(&mut self) {
        lock(&self.c.jobs).retain(|j| !matches!(j, Job::Launch { .. } | Job::Relaunch { .. } | Job::LaunchReload { .. }));
        self.launch.loops.iter_mut().for_each(|l| *l = None);
        self.send(Cmd::LaunchStopAll);
    }

    /// The launcher after an edit (`loops`: what each track plays).
    pub fn sync_launcher(&mut self, set: &LaunchSet) {
        let old = std::mem::replace(&mut self.launch, set.clone());
        if !self.shared.launching.load(Ordering::Acquire) {
            return;
        }
        let ids = |s: &LaunchSet| s.tracks.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        if old.bpm != set.bpm || ids(&old) != ids(set) {
            self.c.push(Job::LaunchReload { set: Arc::new(set.clone()) });
            return;
        }
        let any = |s: &LaunchSet| s.tracks.iter().any(|t| t.solo);
        for (i, (a, b)) in old.tracks.iter().zip(&set.tracks).enumerate() {
            let track = i as u8;
            if a.level != b.level {
                self.param(Deck::Launcher, Param::Level { track, v: b.level });
            }
            if a.pan != b.pan {
                self.param(Deck::Launcher, Param::Pan { track, v: b.pan });
            }
            let open = |s: &LaunchSet, t: &ArrangementTrack| !(t.mute || any(s) && !t.solo);
            if open(&old, a) != open(set, b) {
                self.param(Deck::Launcher, Param::Open { track, on: open(set, b) });
            }
        }
        let shared = Arc::new(set.clone());
        for (i, (a, b)) in old.loops.iter().zip(&set.loops).enumerate() {
            let (Some((sa, pa)), Some((sb, pb))) = (a, b) else { continue };
            if sa != sb || pa == pb {
                continue;
            }
            let same_master = own_master(pa) == own_master(pb);
            match pattern_moves(pa, pb, i as SlotId).filter(|_| same_master) {
                Some(moves) if moves.is_empty() => {
                    let (a, b) = (pattern_sends(Some(pa)), pattern_sends(Some(pb)));
                    if a != b {
                        self.param(Deck::Launcher, Param::SendReverb { track: i as u8, v: b.reverb as f32 });
                        self.param(Deck::Launcher, Param::SendDelay { track: i as u8, v: b.delay as f32 });
                    }
                }
                Some(moves) => moves.into_iter().for_each(|m| self.param(Deck::Launcher, m)),
                None => self.c.push(Job::Relaunch { track: i, set: shared.clone(), tries: 0 }),
            }
        }
    }

    /* ── the arrangement ── */

    /// The arrangement after an edit: what differs from the last one goes to
    /// the audio thread, as little as it can be.
    pub fn sync(&mut self, a: &Arrangement) {
        let a = &*crate::mods::resolved(a);
        if *a == *self.last {
            return;
        }
        let old = std::mem::replace(&mut self.last, Arc::new(a.clone()));
        let new = self.last.clone();
        // Clips keep their slot; new ones take a free one.
        let mut fresh = Vec::new();
        let mut gone = Vec::new();
        {
            let mut p = lock(&self.c.project);
            p.slots.retain(|uid, slot| {
                let here = new.clips.iter().any(|c| c.uid == *uid);
                if !here {
                    gone.push((*uid, *slot));
                }
                here
            });
            let mut used = [false; MAX_CLIPS];
            // A slot just left is still fading out: not taken again at once.
            for s in p.slots.values().chain(gone.iter().map(|(_, s)| s)) {
                used[*s as usize] = true;
            }
            for c in &new.clips {
                if !p.slots.contains_key(&c.uid) {
                    let free = used.iter().position(|u| !u).or_else(|| gone.pop().map(|(_, s)| s as usize)).unwrap_or(0);
                    used[free] = true;
                    p.slots.insert(c.uid, free as SlotId);
                    fresh.push(c.uid);
                }
            }
            p.arr = new.clone();
        }
        self.sync_master(&old, &new);
        if !self.want {
            self.c.push(Job::Plan);
            return;
        }
        let ids = |a: &Arrangement| a.tracks.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        let (ways, now) = (Routes::of(&old), Routes::of(&new));
        if old.bpm != new.bpm || ids(&old) != ids(&new) || !ways.is_like(&now) || crate::plug::any(&old) != crate::plug::any(&new) {
            self.c.push(Job::Reload);
            return;
        }
        if end_beats(&old) != end_beats(&new) || old.length_beats != new.length_beats {
            let (looped, open) = {
                let p = lock(&self.c.project);
                (p.looped, p.open)
            };
            if !open {
                self.send(Cmd::End(self.end_frame(&new)));
            }
            if looped {
                self.send(Cmd::Loop(Some(self.loop_frame(&new))));
            }
        }
        self.sync_returns(&old, &new);
        for (track, (a, b)) in ways.ways.iter().zip(&now.ways).enumerate() {
            for (nth, (_, b)) in a.to.iter().zip(&b.to).enumerate().filter(|(_, (a, b))| a.level != b.level) {
                self.param(Deck::Arranger, Param::To { track: track as u8, nth: nth as u8, v: b.level });
            }
        }
        let mut again = vec![false; new.tracks.len()];
        for (i, (s, t)) in old.tracks.iter().zip(&new.tracks).enumerate() {
            self.sync_track(&old, &new, i as u8, s, t);
            let voice = |t: &ArrangementTrack| t.automation.lanes.iter().filter(|l| l.param.starts_with("voice.") && l.moves()).cloned().collect::<Vec<AutomationLane>>();
            again[i] = voice(s) != voice(t);
        }
        let (slots, recorded) = {
            let p = lock(&self.c.project);
            (p.slots.clone(), p.recorded.clone())
        };
        for (uid, slot) in gone {
            self.c.push(Job::Clip { uid, slot, tries: 0 });
        }
        for c in &new.clips {
            let slot = slots[&c.uid];
            let track = new.tracks.iter().position(|t| t.id == c.track).unwrap_or(0);
            let before = old.clips.iter().find(|o| o.uid == c.uid);
            let moves = match before {
                Some(o) if !again[track] && !fresh.contains(&c.uid) => {
                    if o == c {
                        continue;
                    }
                    clip_moves(o, c, slot)
                }
                _ => None,
            };
            match moves {
                // A recording has its gain apart, everything else is in it.
                Some(m) if !recorded.contains(&c.uid) || m.iter().all(|m| matches!(m, Param::ClipGain { .. })) => m.into_iter().for_each(|m| self.param(Deck::Arranger, m)),
                _ => self.c.push(Job::Clip { uid: c.uid, slot, tries: 0 }),
            }
        }
    }

    fn sync_master(&self, old: &Arrangement, new: &Arrangement) {
        let over = |a: &Arrangement| a.fx.get("master_oversample").copied().unwrap_or(2.0);
        if over(old) != over(new) || old.bpm != new.bpm {
            self.c.push(Job::Master);
        } else {
            for ((k, a), (_, b)) in master_params(old).into_iter().zip(master_params(new)) {
                if a != b {
                    self.param(Deck::Arranger, Param::Master { key: k, v: b });
                }
            }
            match chain_moves(&old.master_fx, &new.master_fx) {
                Some(m) => m.into_iter().for_each(|(slot, key, v)| self.param(Deck::Arranger, Param::MasterFx { slot, key, v })),
                None => self.c.push(Job::MasterChain),
            }
            let lanes = |a: &Arrangement| a.tracks.iter().flat_map(|t| t.automation.lanes.iter()).filter(|l| l.param.starts_with("master.master_")).cloned().collect::<Vec<_>>();
            if lanes(old) != lanes(new) {
                self.send(Cmd::MasterLanes(Box::new(MasterLanes::of(new))));
            }
        }
    }

    fn sync_returns(&self, old: &Arrangement, new: &Arrangement) {
        let ((ra, da), (rb, db)) = (return_params(old), return_params(new));
        for (key, d) in [("size", 0.55), ("damping", 0.45), ("predelay", 18.0), ("width", 1.0), ("mod", 0.5)] {
            let v = |m: &HashMap<String, f64>| m.get(key).copied().unwrap_or(d);
            if v(&ra) != v(&rb) {
                self.param(Deck::Arranger, Param::Reverb { key, v: v(&rb) });
            }
        }
        for (key, d) in [("feedback", 0.35), ("ping_pong", 0.5), ("damp", 0.4)] {
            let v = |m: &HashMap<String, f64>| m.get(key).copied().unwrap_or(d);
            if v(&da) != v(&db) {
                self.param(Deck::Arranger, Param::Delay { key, v: v(&db) });
            }
        }
        if delay_ms(&da, old.bpm) != delay_ms(&db, new.bpm) {
            self.param(Deck::Arranger, Param::Delay { key: "time", v: delay_ms(&db, new.bpm) });
        }
        for (a, b, reverb) in [(old.returns.reverb_level, new.returns.reverb_level, true), (old.returns.delay_level, new.returns.delay_level, false)] {
            if a != b {
                let (key, v) = ("level", b.unwrap_or(1.0));
                self.param(Deck::Arranger, if reverb { Param::Reverb { key, v } } else { Param::Delay { key, v } });
            }
        }
    }

    fn sync_track(&self, old: &Arrangement, new: &Arrangement, track: u8, s: &ArrangementTrack, t: &ArrangementTrack) {
        if s.level != t.level {
            self.param(Deck::Arranger, Param::Level { track, v: t.level });
        }
        if s.pan != t.pan {
            self.param(Deck::Arranger, Param::Pan { track, v: t.pan });
        }
        if is_open(old, s) != is_open(new, t) {
            self.param(Deck::Arranger, Param::Open { track, on: is_open(new, t) });
        }
        let (a, b) = (effective_sends(old, s), effective_sends(new, t));
        if a.reverb != b.reverb {
            self.param(Deck::Arranger, Param::SendReverb { track, v: b.reverb as f32 });
        }
        if a.delay != b.delay {
            self.param(Deck::Arranger, Param::SendDelay { track, v: b.delay as f32 });
        }
        let some = |t: &ArrangementTrack, f: fn(&str) -> bool| t.automation.lanes.iter().filter(|l| f(&l.param) && l.moves()).cloned().collect::<Vec<_>>();
        let fader: fn(&str) -> bool = |p| p.starts_with("track.") || p.starts_with("send.") || p.starts_with("to.") || p.starts_with("master.");
        if some(s, fader) != some(t, fader) {
            self.send(Cmd::Lanes { track, lanes: Box::new(FaderLanes::of(t)) });
        }
        let inserts: fn(&str) -> bool = |p| p.starts_with("fx.");
        let ears = |t: &ArrangementTrack| t.mods.iter().map(|m| m.follows().then(|| m.params.clone())).collect::<Vec<_>>();
        let moves = if some(s, inserts) == some(t, inserts) && ears(s) == ears(t) { chain_moves(&s.fx, &t.fx) } else { None };
        match moves {
            Some(m) => m.into_iter().for_each(|(slot, key, v)| self.param(Deck::Arranger, Param::TrackFx { track, slot, key, v })),
            None => self.c.push(Job::Chain { track: track as usize }),
        }
    }
}

/// The armed track, to see what changed of it.
#[derive(Clone, Debug, PartialEq)]
struct Armed {
    track: usize,
    arr: Arrangement,
    play: Option<TrackConfig>,
    mic: bool,
}

impl Armed {
    /// The parameters that moved, or `None` when it has to be built again.
    fn moves(&self, new: &Armed) -> Option<Vec<Param>> {
        if self.track != new.track || self.mic != new.mic || self.arr.bpm != new.arr.bpm || self.arr.returns != new.arr.returns || self.arr.fx != new.arr.fx {
            return None;
        }
        let mut out = match (&self.play, &new.play) {
            (Some(a), Some(b)) => pattern_moves(a, b, 0)?,
            (None, None) => Vec::new(),
            _ => return None,
        };
        let (s, t) = (self.arr.tracks.first()?, new.arr.tracks.first()?);
        out.extend(chain_moves(&s.fx, &t.fx)?.into_iter().map(|(slot, key, v)| Param::TrackFx { track: 0, slot, key, v }));
        if s.level != t.level {
            out.push(Param::Level { track: 0, v: t.level });
        }
        if s.pan != t.pan {
            out.push(Param::Pan { track: 0, v: t.pan });
        }
        let (a, b) = (s.sends.unwrap_or_default(), t.sends.unwrap_or_default());
        if a != b {
            out.push(Param::SendReverb { track: 0, v: b.reverb as f32 });
            out.push(Param::SendDelay { track: 0, v: b.delay as f32 });
        }
        Some(out)
    }
}

/// Plays the armed track from another thread.
#[derive(Clone)]
pub struct Line {
    c: Arc<Common>,
}

impl Line {
    pub fn strike(&self, s: Strike) {
        lock(&self.c.tx).send(Cmd::Strike(s));
    }

    pub fn let_go(&self) {
        lock(&self.c.tx).send(Cmd::LetGo);
    }

    /// The tempo playing.
    pub fn bpm(&self) -> f64 {
        let spb = f64::from_bits(self.c.shared.spb.load(Ordering::Relaxed));
        if spb > 0.0 { self.c.shared.rate() as f64 * 60.0 / spb } else { 120.0 }
    }

    /// The beat heard now, below the first one during the count-in; `None`
    /// when nothing plays.
    pub fn beat(&self) -> Option<f64> {
        let now = self.c.shared.now();
        let spb = f64::from_bits(self.c.shared.spb.load(Ordering::Relaxed));
        (now.playing && spb > 0.0).then(|| now.hand / spb)
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::Release);
        self.c.push(Job::Quit);
        for t in self.threads.drain(..) {
            t.thread().unpark();
            let _ = t.join();
        }
    }
}

/* ── differences ────────────────────────────────────────────── */

/// The parameters that moved between two insert chains, or `None` when the
/// chain itself changed (an effect came, went, or was bypassed).
fn chain_moves(a: &[EffectConfig], b: &[EffectConfig]) -> Option<Vec<(u8, Key, f64)>> {
    if a.len() != b.len() {
        return None;
    }
    let mut out = Vec::new();
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        if x.kind != y.kind || x.bypass != y.bypass || x.side != y.side || x.file != y.file || x.state != y.state {
            return None;
        }
        if x.params == y.params {
            continue;
        }
        for d in fx::param_defs(&y.kind) {
            let v = |e: &EffectConfig| e.params.get(d.key).copied().unwrap_or(d.default);
            if v(x) != v(y) {
                if fx::is_built(&y.kind, d.key) {
                    return None;
                }
                out.push((i as u8, d.key, v(y)));
            }
        }
    }
    Some(out)
}

/// The parameters that moved in a voice, or `None` when it plays or is built
/// differently.
fn voice_moves(a: &VoiceConfig, b: &VoiceConfig, slot: SlotId, voice: u8, out: &mut Vec<Param>) -> Option<()> {
    if a == b {
        return Some(());
    }
    let same = a.kind == b.kind
        && a.rhythm == b.rhythm
        && (a.degree, a.octave) == (b.degree, b.octave)
        && a.wave == b.wave
        && a.notes == b.notes
        && a.accent.unwrap_or(0.0) == b.accent.unwrap_or(0.0)
        && a.pads == b.pads
        && a.midi == b.midi
        && a.soundfont == b.soundfont
        && a.sample == b.sample;
    if !same {
        return None;
    }
    match (&a.grid, &b.grid) {
        (a, b) if a == b => {}
        (Some(a), Some(b)) => out.extend(crate::grid::moves(a, b)?.into_iter().map(|(module, key, v)| Param::Module { slot, voice, module, key, v })),
        _ => return None,
    }
    let level = |v: &VoiceConfig| v.level.unwrap_or_else(|| voices::default_level(&v.kind));
    let pan = |v: &VoiceConfig| v.pan.unwrap_or_else(|| voices::default_pan(&v.kind));
    if level(a) != level(b) {
        out.push(Param::Voice { slot, voice, key: "level", v: level(b) as f64 });
    }
    if pan(a) != pan(b) {
        out.push(Param::Voice { slot, voice, key: "pan", v: pan(b) as f64 });
    }
    if a.synth != b.synth || a.macros != b.macros {
        let (pa, pb) = (voice_params(a), voice_params(b));
        if pa != pb {
            // Only the shared synth and the drum models take live values, and
            // only those they started with.
            if voices::needs_soundfont(&b.kind) || !(voices::is_melodic(&b.kind) || voices::is_drum(&b.kind)) || pa.len() != pb.len() {
                return None;
            }
            for (k, v) in &pb {
                let was = pa.get(k)?;
                if was != v {
                    let key = voices::param_defs_for(&b.kind).iter().find(|d| d.key == k)?.key;
                    // Where a sample is cut is found out when it is built.
                    if b.kind == "sample" && (matches!(key, "slice" | "parts" | "sense") || matches!(key, "start" | "end") && pb.get("slice").is_some_and(|s| *s != 0.0)) {
                        return None;
                    }
                    if matches!(key, "poly" | "unison" | "a_unison" | "b_unison") {
                        return None;
                    }
                    out.push(Param::Voice { slot, voice, key, v: *v });
                }
            }
        }
    }
    for (i, key, v) in chain_moves(&a.fx, &b.fx)? {
        // The player numbers the effects that are on.
        let before = b.fx[..i as usize].iter().filter(|e| !e.bypass).count() as u8;
        if !b.fx[i as usize].bypass {
            out.push(Param::VoiceFx { slot, voice, fx: before, key, v });
        }
    }
    Some(())
}

/// The parameters that moved in a pattern, or `None` when its music did.
fn pattern_moves(a: &TrackConfig, b: &TrackConfig, slot: SlotId) -> Option<Vec<Param>> {
    if (a.steps, &a.tuning) != (b.steps, &b.tuning) || a.swing != b.swing || a.ref_hz != b.ref_hz || a.voices.len() != b.voices.len() {
        return None;
    }
    let mut out = Vec::new();
    for (i, (x, y)) in a.voices.iter().zip(&b.voices).enumerate() {
        voice_moves(x, y, slot, i as u8, &mut out)?;
    }
    Some(out)
}

/// The same for a clip of the arrangement.
fn clip_moves(a: &ArrangementClip, b: &ArrangementClip, slot: SlotId) -> Option<Vec<Param>> {
    if a.track != b.track || a.start != b.start || a.length_beats != b.length_beats || a.offset_beats != b.offset_beats || a.looped != b.looped || a.audio != b.audio {
        return None;
    }
    let mut out = pattern_moves(&a.pattern, &b.pattern, slot)?;
    if a.gain_db != b.gain_db {
        out.push(Param::ClipGain { slot, db: b.gain_db });
    }
    Some(out)
}

/// Where a file named in a project is.
pub fn resolve(home: &std::path::Path, src: &str) -> Result<PathBuf, String> {
    HomeResolver { home: home.to_path_buf() }.resolve(src)
}
