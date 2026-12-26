//! Clips rendered ahead: a clip's own sound (its voices and their effects,
//! before the clip's gain) kept as samples, so playing it costs a copy.
//!
//! A clip renders in blocks counted from its own start and nothing outside it
//! changes them ([`crate::clip`]), so the samples kept are the ones live
//! synthesis or an export would make, bit for bit.
//!
//! A [`Stem`] is a file mapped into memory: long songs stay on disk and the
//! kernel keeps in RAM what is being played. It can be read while it is still
//! being written, up to [`Stem::ready`]. The [`Store`] names stems by what
//! they were made from, keeps within its budget and finds them again the next
//! time the project is opened. The [`Pool`] renders them on threads that only
//! get the time nobody else wants.

use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::audio::AudioResolver;
use crate::clip::{own_master, ClipPlayer, ClipSource, LoopPlayer};
use crate::dsp::BLOCK;
use crate::engine::{ArrangementClip, ArrangementTrack, AutomationLane, PatternPlayer, TrackConfig};
use crate::strip::Chain;

/// Bytes before the samples: the file says what it is.
const HEAD: usize = 4096;
const MAGIC: &[u8; 8] = b"litestm1";
/// Bytes per frame: two `f32`.
const FRAME: usize = 8;
/// Frames rendered (and given their place on disk) at a time.
const SLICE: usize = 8192;

/// A stem's name: what it was made from.
pub type StemKey = u128;

/// A stereo recording of a clip, mapped from its file.
pub struct Stem {
    pub key: StemKey,
    map: *mut u8,
    size: usize,
    /// Frames of music; the rest is its tail.
    pub music: usize,
    /// Where a loop goes back to, and from where (a launcher's pattern).
    pub cycle: Option<(usize, usize)>,
    ready: AtomicUsize,
    /// Its length once whole; `usize::MAX` before.
    len: AtomicUsize,
}

// SAFETY: one worker writes frames past `ready` and then moves it (Release);
// readers look only below it (Acquire).
unsafe impl Send for Stem {}
unsafe impl Sync for Stem {}

impl Drop for Stem {
    fn drop(&mut self) {
        // SAFETY: the mapping made in `map`, once.
        unsafe { libc::munmap(self.map.cast(), self.size) };
    }
}

impl Stem {
    fn map(f: &File, size: usize) -> Result<*mut u8, String> {
        // SAFETY: a fresh shared mapping of a file of at least `size` bytes.
        let p = unsafe { libc::mmap(std::ptr::null_mut(), size, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_SHARED, f.as_raw_fd(), 0) };
        if p == libc::MAP_FAILED {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(p.cast())
    }

    /// Frames that can be read now.
    pub fn ready(&self) -> usize {
        self.ready.load(Ordering::Acquire)
    }

    pub fn is_done(&self) -> bool {
        self.len.load(Ordering::Acquire) != usize::MAX
    }

    /// The whole length, once known.
    pub fn len(&self) -> Option<usize> {
        Some(self.len.load(Ordering::Acquire)).filter(|n| *n != usize::MAX)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == Some(0)
    }

    fn frames(&self) -> &[[f32; 2]] {
        // SAFETY: frames below `ready` are written and never change again.
        unsafe { std::slice::from_raw_parts(self.map.add(HEAD).cast(), self.ready()) }
    }

    /// The place in the recording of frame `at` of an endless loop.
    fn place(&self, at: usize) -> usize {
        match self.cycle {
            Some((to, from)) if at >= from => to + (at - from) % (from - to).max(1),
            _ => at,
        }
    }

    /// [`Stem::place`] for a frame that may be before the start.
    pub fn unwound(&self, at: i64) -> i64 {
        if at < 0 {
            at
        } else {
            self.place(at as usize) as i64
        }
    }

    /// Adds frames `at..`, scaled from `g0` by `step` a frame. False past the
    /// end; frames that are not rendered yet are silent and `missed` counts
    /// them.
    pub fn read(&self, at: usize, g0: f32, step: f32, l: &mut [f32], r: &mut [f32], missed: &mut usize) -> bool {
        let x = self.frames();
        let n = l.len().min(r.len());
        if self.cycle.is_none() {
            if self.len().is_some_and(|len| at >= len) {
                return false;
            }
            let have = x.len().saturating_sub(at).min(n);
            // (Past its music it may well have been silent anyway.)
            if have < n && at < self.music && !self.is_done() {
                *missed += n - have;
            }
            if have > 0 {
                let x = &x[at..at + have];
                if step == 0.0 && g0 == 1.0 {
                    for ((l, r), s) in l.iter_mut().zip(r.iter_mut()).zip(x) {
                        *l += s[0];
                        *r += s[1];
                    }
                } else {
                    for (i, s) in x.iter().enumerate() {
                        let g = if step == 0.0 { g0 } else { (g0 + step * i as f32).max(0.0) };
                        l[i] += s[0] * g;
                        r[i] += s[1] * g;
                    }
                }
            }
            return true;
        }
        for i in 0..n {
            match x.get(self.place(at + i)) {
                Some(s) => {
                    l[i] += s[0];
                    r[i] += s[1];
                }
                None => *missed += 1,
            }
        }
        true
    }

    /// Reads a byte of every page of `frames` frames from `at`, so the audio
    /// thread finds them in memory.
    pub fn warm(&self, at: usize, frames: usize) {
        const PAGE: usize = 4096;
        let ready = self.ready();
        let at = self.place(at).min(ready);
        let end = (at + frames).min(ready);
        let (from, to) = ((HEAD + at * FRAME) / PAGE * PAGE, HEAD + end * FRAME);
        if to <= from {
            return;
        }
        // SAFETY: inside the mapping, below `ready`.
        unsafe {
            libc::madvise(self.map.add(from).cast(), to - from, libc::MADV_WILLNEED);
            for p in (from..to).step_by(PAGE) {
                std::ptr::read_volatile(self.map.add(p));
            }
        }
    }

    /// Appends rendered frames (the pool's worker only).
    fn push(&self, l: &[f32], r: &[f32]) {
        let at = self.ready.load(Ordering::Relaxed);
        debug_assert!(HEAD + (at + l.len()) * FRAME <= self.size);
        // SAFETY: past `ready`, where nobody reads and only this thread writes.
        unsafe {
            let out = self.map.add(HEAD).cast::<[f32; 2]>().add(at);
            for i in 0..l.len() {
                out.add(i).write([l[i], r[i]]);
            }
        }
        self.ready.store(at + l.len(), Ordering::Release);
    }
}

/* ── what a stem is made from ───────────────────────────────── */

/// Everything a recording's sound depends on.
pub enum Recipe {
    /// A clip or a launcher's loop: its voices and their effects.
    Clip(ClipRecipe),
    /// A track up to its fader: its clips, then its inserts.
    Track(TrackRecipe),
}

impl Recipe {
    pub fn key(&self) -> StemKey {
        match self {
            Recipe::Clip(r) => r.key,
            Recipe::Track(r) => r.key,
        }
    }

    /// Frames of music, without the tail.
    pub fn frames(&self) -> usize {
        match self {
            Recipe::Clip(r) => r.frames(),
            Recipe::Track(r) => r.end,
        }
    }

    fn sr(&self) -> f64 {
        match self {
            Recipe::Clip(r) => r.sr,
            Recipe::Track(r) => r.sr,
        }
    }

    /// Its player, the room it may need, and the loop it goes round.
    #[allow(clippy::type_complexity)]
    fn begin(&self, store: &Store) -> Result<(Maker, usize, Option<(usize, usize)>), String> {
        let _writes = crate::plug::writing();
        match self {
            Recipe::Clip(r) => {
                if r.endless {
                    let p = LoopPlayer::endless(&r.pattern, r.bpm, r.seed, r.sr)?;
                    let cycle = r.passes(p.cycle().unwrap_or(1));
                    return Ok((Maker::Loop(Box::new(p)), cycle.1, Some(cycle)));
                }
                let p = r.player()?;
                let room = p.max_frames();
                Ok((Maker::Clip(p), room, None))
            }
            Recipe::Track(r) => Ok((Maker::Track(Box::new(r.player(Some(store))?)), r.end + (TRACK_TAIL * r.sr) as usize, None)),
        }
    }
}

/// What renders a recording.
enum Maker {
    Clip(PatternPlayer),
    Loop(Box<LoopPlayer>),
    Track(Box<TrackPlayer>),
}

impl Maker {
    fn cycle(&self) -> Option<usize> {
        match self {
            Maker::Loop(p) => p.cycle(),
            Maker::Clip(_) | Maker::Track(_) => None,
        }
    }

    fn render(&mut self, at: usize, l: &mut [f32], r: &mut [f32]) -> bool {
        match self {
            Maker::Clip(p) => p.render(at, l, r),
            Maker::Loop(p) => p.render(at, l, r),
            Maker::Track(p) => p.render(l, r),
        }
    }
}

/// The longest a track's inserts may ring after its last clip, seconds.
const TRACK_TAIL: f64 = 30.0;

/// A track with its clips and inserts.
pub struct TrackRecipe {
    key: StemKey,
    track: ArrangementTrack,
    clips: Vec<(ArrangementClip, Option<StemKey>)>,
    bpm: f64,
    end: usize,
    sr: f64,
    files: Arc<dyn AudioResolver + Send + Sync>,
}

impl TrackRecipe {
    /// `clips`: the track's, each with the key of its own recording.
    pub fn new(track: &ArrangementTrack, clips: Vec<(ArrangementClip, Option<StemKey>)>, bpm: f64, sr: f64, files: Arc<dyn AudioResolver + Send + Sync>) -> TrackRecipe {
        let spb = sr * 60.0 / bpm;
        let end = clips.iter().map(|(c, _)| ((c.start + c.length_beats.unwrap_or_else(|| crate::engine::pattern_beats(&c.pattern))) * spb).ceil() as usize).max().unwrap_or(0);
        let lanes: Vec<&AutomationLane> = track.automation.lanes.iter().filter(|l| l.param.starts_with("fx.") && l.moves()).collect();
        let mut text = format!("track|{bpm}|{sr}|{}|{}", serde_json::to_value(&track.fx).map(|v| v.to_string()).unwrap_or_default(), serde_json::to_string(&lanes).unwrap_or_default());
        for (c, k) in &clips {
            text += &format!("|{}|{}", c.start, c.gain_db);
            match k {
                Some(k) => text += &format!("|{k:x}"),
                // A file is the one it was when it was read.
                None => {
                    let file = c.audio.as_ref().and_then(|a| files.resolve(&a.src).ok()).and_then(|p| std::fs::metadata(&p).ok().map(|m| (p, m.len(), m.modified().ok())));
                    text += &format!("|{:?}|{}|{file:?}", c.length_beats, serde_json::to_string(&c.audio).unwrap_or_default());
                }
            }
        }
        TrackRecipe { key: key_of(&text), track: track.clone(), clips, bpm, end, sr, files }
    }

    /// The track playing from its start: clips from their recordings where
    /// `store` has them whole.
    pub fn player(&self, store: Option<&Store>) -> Result<TrackPlayer, String> {
        let _writes = crate::plug::writing();
        let mut clips = Vec::with_capacity(self.clips.len());
        for (c, k) in &self.clips {
            let stem = k.and_then(|k| store?.get(k)).filter(|s| s.is_done());
            clips.push(match stem {
                Some(s) => ClipPlayer::recorded(s, c, self.bpm, self.sr),
                None => {
                    let audio = crate::live::clip_audio(c, self.bpm, &*self.files, self.sr)?;
                    ClipPlayer::new(&ClipSource { clip: c, lanes: &self.track.automation.lanes, audio }, self.bpm, self.sr)?
                }
            });
        }
        Ok(TrackPlayer { clips, chain: Chain::new(&self.track.fx, &self.track.automation.lanes, self.sr)?.at(self.bpm).written(), spb: self.sr * 60.0 / self.bpm, pos: 0, end: self.end, silent: 0, sr: self.sr })
    }
}

/// A track up to its fader, the way [`crate::live::Mixer`] renders it.
pub struct TrackPlayer {
    clips: Vec<ClipPlayer>,
    chain: Chain,
    spb: f64,
    pos: usize,
    end: usize,
    silent: usize,
    sr: f64,
}

impl TrackPlayer {
    /// Adds the next block, which starts on a multiple of [`BLOCK`]. False
    /// once the inserts have been silent for a while.
    fn render(&mut self, l: &mut [f32], r: &mut [f32]) -> bool {
        for c in &mut self.clips {
            c.pull(i64::MAX, l, r);
        }
        self.chain.process(self.pos as f64 / self.spb, l, r);
        self.pos += l.len();
        self.silent = if l.iter().chain(r.iter()).all(|x| *x == 0.0) { self.silent + l.len() } else { 0 };
        self.pos < self.end || (self.silent as f64) < self.sr
    }

    /// The inserts as they are at timeline frame `at`, `pre` frames of sound
    /// before it run through them.
    pub fn into_chain(mut self, at: usize, pre: usize) -> Chain {
        let from = at.saturating_sub(pre) / BLOCK * BLOCK;
        for c in &mut self.clips {
            c.prepare(from as i64, pre);
        }
        self.pos = from;
        let (mut l, mut r) = ([0.0; BLOCK], [0.0; BLOCK]);
        while self.pos < at {
            let n = BLOCK.min(at - self.pos);
            l.fill(0.0);
            r.fill(0.0);
            self.render(&mut l[..n], &mut r[..n]);
        }
        self.chain
    }
}

/// Everything a clip's sound depends on.
#[derive(Clone)]
pub struct ClipRecipe {
    key: StemKey,
    pattern: TrackConfig,
    bpm: f64,
    start: f64,
    beats: f64,
    looped: bool,
    offset: f64,
    lanes: Vec<AutomationLane>,
    seed: u64,
    sr: f64,
    /// Over and over, for the launcher.
    endless: bool,
}

fn key_of(text: &str) -> StemKey {
    // Two passes of FNV-1a over the text with different bases: stable from
    // one run to the next, and far from any chance of a collision.
    let h = |basis: u64| {
        let h = text.bytes().fold(basis, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
        (h ^ h >> 32).wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ h
    };
    (h(0xcbf2_9ce4_8422_2325) as u128) << 64 | h(0x6c62_272e_07bb_0142) as u128
}

/// A map whose keys come out in order: the same clip is the same text.
fn canonical(p: &TrackConfig) -> String {
    let mut p = p.clone();
    // Its name, its sends and its master settings do not change its voices.
    p.title.clear();
    p.fx.clear();
    p.bpm = 0.0;
    serde_json::to_value(&p).map(|v| v.to_string()).unwrap_or_default()
}

impl ClipRecipe {
    /// `None` for an audio clip: its file already is what this would make.
    pub fn of_clip(c: &ArrangementClip, lanes: &[AutomationLane], bpm: f64, seed: u64, sr: f64) -> Option<ClipRecipe> {
        if c.audio.is_some() {
            return None;
        }
        let beats = c.length_beats.unwrap_or_else(|| crate::engine::pattern_beats(&c.pattern));
        let lanes: Vec<AutomationLane> = lanes.iter().filter(|l| l.param.starts_with("voice.") && l.moves()).cloned().collect();
        // Without automation a clip sounds the same wherever it is: its
        // copies share one recording.
        let start = if lanes.is_empty() { 0.0 } else { c.start };
        Some(ClipRecipe::new(&c.pattern, bpm, start, beats, c.looped, c.offset_beats, lanes, seed, sr, false))
    }

    /// A launcher's loop.
    pub fn of_loop(p: &TrackConfig, bpm: f64, seed: u64, sr: f64) -> ClipRecipe {
        ClipRecipe::new(p, bpm, 0.0, crate::engine::pattern_beats(p), false, 0.0, Vec::new(), seed, sr, true)
    }

    #[allow(clippy::too_many_arguments)]
    fn new(p: &TrackConfig, bpm: f64, start: f64, beats: f64, looped: bool, offset: f64, lanes: Vec<AutomationLane>, seed: u64, sr: f64, endless: bool) -> ClipRecipe {
        let mut text = format!("{}|{bpm}|{start}|{beats}|{looped}|{offset}|{}|{seed}|{sr}|{endless}", canonical(p), serde_json::to_string(&lanes).unwrap_or_default());
        if endless {
            text += &format!("|{:?}", own_master(p));
        }
        // A SoundFont is the file it is now.
        for v in p.voices.iter().filter(|v| crate::voices::needs_soundfont(&v.kind)) {
            text += &format!("|{}", crate::dsp::sampler::identity(v.soundfont.as_deref()));
        }
        for v in p.voices.iter().filter(|v| v.kind == "sample") {
            text += &format!("|{}", crate::dsp::sample::identity(v.sample.as_ref()));
        }
        for f in p.voices.iter().flat_map(|v| &v.fx).filter_map(|e| e.file.as_deref()) {
            text += &format!("|{}", crate::dsp::sample::file_identity(f));
        }
        ClipRecipe { key: key_of(&text), pattern: p.clone(), bpm, start, beats, looped, offset, lanes, seed, sr, endless }
    }

    fn player(&self) -> Result<PatternPlayer, String> {
        PatternPlayer::new(&self.pattern, self.bpm, self.start, self.beats, self.looped, self.offset, &self.lanes, self.seed, self.sr)
    }

    /// The loop kept of an endless pattern: from its second pass (the first
    /// has no tail of the one before) to a pass at least 12 s later, so what
    /// moves freely does not repeat too soon. Then the crossfade.
    fn passes(&self, cycle: usize) -> (usize, usize) {
        let n = (12.0 * self.sr / cycle as f64).ceil().clamp(1.0, 64.0) as usize;
        (cycle, cycle * (1 + n))
    }

    pub fn frames(&self) -> usize {
        (self.beats * self.sr * 60.0 / self.bpm.clamp(40.0, 240.0)).ceil() as usize
    }
}

/* ── the files ──────────────────────────────────────────────── */

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Where stems are kept and how much room they may take.
pub struct Store {
    dir: PathBuf,
    /// Changes with the program: another version may sound different.
    salt: u64,
    budget: u64,
    open: Mutex<HashMap<StemKey, Arc<Stem>>>,
}

/// Free bytes on the disk of `dir`.
fn free_space(dir: &Path) -> u64 {
    use std::os::unix::ffi::OsStrExt;
    let Ok(p) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else { return 0 };
    // SAFETY: fills the struct given.
    unsafe {
        let mut s: libc::statvfs = std::mem::zeroed();
        if libc::statvfs(p.as_ptr(), &mut s) != 0 {
            return 0;
        }
        s.f_bavail as u64 * s.f_frsize as u64
    }
}

impl Store {
    /// `budget`: bytes, or by default a quarter of the free disk up to 2 GB.
    pub fn new(dir: PathBuf, budget: Option<u64>) -> Store {
        let made = std::fs::create_dir_all(&dir).is_ok();
        let exe = std::env::current_exe().and_then(std::fs::metadata).ok();
        let salt = exe.map_or(0, |m| m.len() ^ m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64));
        let mut held = 0;
        for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let (name, meta) = (e.file_name(), e.metadata());
            // What a crash left half written.
            let old = meta.as_ref().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|d| d > Duration::from_secs(3600));
            if name.to_string_lossy().contains(".part") && old {
                let _ = std::fs::remove_file(e.path());
            } else {
                held += meta.map_or(0, |m| blocks(&m));
            }
        }
        let budget = budget.unwrap_or_else(|| ((free_space(&dir) + held) / 4).min(2_000_000_000));
        Store { dir, salt, budget: if made { budget } else { 0 }, open: Mutex::new(HashMap::new()) }
    }

    fn path(&self, key: StemKey) -> PathBuf {
        self.dir.join(format!("{key:032x}.stem"))
    }

    /// A stem in use, or found whole on disk.
    pub fn get(&self, key: StemKey) -> Option<Arc<Stem>> {
        let mut open = lock(&self.open);
        if let Some(s) = open.get(&key) {
            return Some(s.clone());
        }
        let path = self.path(key);
        let f = OpenOptions::new().read(true).write(true).open(&path).ok()?;
        let size = f.metadata().ok()?.len() as usize;
        if size < HEAD {
            return None;
        }
        let map = Stem::map(&f, size).ok()?;
        // SAFETY: the head is inside the mapping.
        let head = unsafe { std::slice::from_raw_parts(map, 56) };
        let n = |i: usize| u64::from_le_bytes(head[i..i + 8].try_into().expect("8 bytes"));
        let len = n(16) as usize;
        let s = Stem {
            key,
            map,
            size,
            music: n(24) as usize,
            cycle: Some((n(32) as usize, n(40) as usize)).filter(|c| c.1 > 0),
            ready: AtomicUsize::new(len),
            len: AtomicUsize::new(len),
        };
        let fits = len <= (size - HEAD) / FRAME && s.cycle.is_none_or(|c| c.0 < c.1 && c.1 <= len);
        if &head[..8] != MAGIC || n(8) != self.salt || !fits {
            drop(s);
            let _ = std::fs::remove_file(&path);
            return None;
        }
        let _ = f.set_modified(std::time::SystemTime::now());
        let s = Arc::new(s);
        open.insert(key, s.clone());
        Some(s)
    }

    /// An empty stem with room for `frames`, to be rendered.
    fn create(&self, key: StemKey, frames: usize, music: usize, cycle: Option<(usize, usize)>) -> Result<(Arc<Stem>, File), String> {
        let size = HEAD + frames * FRAME;
        self.make_room(size as u64)?;
        let f = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(self.part(key)).map_err(|e| e.to_string())?;
        // All of its room at once: a full disk is an error here, not a signal
        // while writing, and there is no waiting for the disk on the way.
        grow(&f, size)?;
        let map = Stem::map(&f, size)?;
        let s = Arc::new(Stem { key, map, size, music, cycle, ready: AtomicUsize::new(0), len: AtomicUsize::new(usize::MAX) });
        lock(&self.open).insert(key, s.clone());
        Ok((s, f))
    }

    fn part(&self, key: StemKey) -> PathBuf {
        self.dir.join(format!("{key:032x}.part{}", std::process::id()))
    }

    /// The stem is whole: the file takes its name.
    fn finish(&self, s: &Stem, f: &File) {
        let len = s.ready();
        let (to, from) = s.cycle.unwrap_or((0, 0));
        // SAFETY: the head belongs to the one writer.
        unsafe {
            let put = |i: usize, v: u64| std::ptr::copy_nonoverlapping(v.to_le_bytes().as_ptr(), s.map.add(i), 8);
            std::ptr::copy_nonoverlapping(MAGIC.as_ptr(), s.map, 8);
            put(8, self.salt);
            put(16, len as u64);
            put(24, s.music as u64);
            put(32, to as u64);
            put(40, from as u64);
        }
        let _ = f.set_len((HEAD + len * FRAME) as u64);
        s.len.store(len, Ordering::Release);
        let _ = std::fs::rename(self.part(s.key), self.path(s.key));
    }

    /// Given up half way: forgotten, so it can be asked for again.
    fn forget(&self, s: &Stem) {
        lock(&self.open).remove(&s.key);
        let _ = std::fs::remove_file(self.part(s.key));
    }

    /// Lets go of stems nobody else holds (their files stay).
    pub fn close_unused(&self) {
        lock(&self.open).retain(|_, s| Arc::strong_count(s) > 1 || !s.is_done());
    }

    /// Deletes the files used longest ago until `size` more bytes fit.
    fn make_room(&self, size: u64) -> Result<(), String> {
        let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = std::fs::read_dir(&self.dir)
            .map_err(|e| e.to_string())?
            .flatten()
            .filter_map(|e| e.metadata().ok().map(|m| (m.modified().unwrap_or(std::time::UNIX_EPOCH), blocks(&m), e.path())))
            .collect();
        let mut held: u64 = files.iter().map(|f| f.1).sum();
        files.sort();
        let used: Vec<PathBuf> = lock(&self.open).iter().filter(|(_, s)| Arc::strong_count(s) > 1).map(|(k, _)| self.path(*k)).collect();
        for (_, n, path) in files {
            if held + size <= self.budget {
                break;
            }
            if path.extension().is_some_and(|x| x == "stem") && !used.contains(&path) && std::fs::remove_file(&path).is_ok() {
                held -= n;
            }
        }
        if held + size > self.budget {
            return Err("no room to render ahead".into());
        }
        Ok(())
    }
}

/// Bytes a file takes on disk.
fn blocks(m: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::blocks(m) * 512
}

/// Gives a file its size and its place on disk.
fn grow(f: &File, size: usize) -> Result<(), String> {
    // SAFETY: a plain system call on an open file.
    let e = unsafe { libc::posix_fallocate(f.as_raw_fd(), 0, size as libc::off_t) };
    if e == 0 {
        Ok(())
    } else {
        Err(std::io::Error::from_raw_os_error(e).to_string())
    }
}

/* ── rendering ──────────────────────────────────────────────── */

/// Something to render, and when it is needed (seconds from now).
#[derive(Clone)]
pub struct Want {
    pub recipe: Arc<Recipe>,
    pub due: f64,
}

struct Task {
    want: Want,
    /// Its rendering so far; away while a worker has it.
    work: Option<Box<Work>>,
    busy: bool,
    /// Asked for by the last plan.
    keep: bool,
}

struct Work {
    player: Maker,
    stem: Arc<Stem>,
    file: File,
    room: usize,
    /// The start of the pass the loop goes back to, for its crossfade.
    fade: Option<(Vec<f32>, Vec<f32>)>,
    end: usize,
}

struct Inner {
    store: Store,
    tasks: Mutex<Vec<Task>>,
    ready: Condvar,
    quit: AtomicBool,
    /// What could not be started (no room, a bad patch): not asked for again.
    refused: Mutex<HashSet<StemKey>>,
    /// Processor seconds per second of sound of the stems rendered here.
    costs: Mutex<HashMap<StemKey, f32>>,
    /// How much slower than it is this machine should pretend to be (tests),
    /// in tenths.
    slow: AtomicU8,
    /// Frames rendered, for the bench and the tests; processor time it took.
    frames: AtomicU64,
    spent_us: AtomicU64,
}

/// The threads that render ahead.
pub struct Pool {
    i: Arc<Inner>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

fn thread_cpu() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: fills the struct given.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
}

/// Runs this thread only when no other one wants the processor.
fn idle_priority() {
    crate::rt::give_way(19);
    // SAFETY: a plain system call on this thread; failing changes nothing.
    unsafe {
        let p: libc::sched_param = std::mem::zeroed();
        libc::sched_setscheduler(0, libc::SCHED_IDLE, &p);
    }
}

impl Pool {
    pub fn new(store: Store) -> Pool {
        let i = Arc::new(Inner {
            store,
            tasks: Mutex::new(Vec::new()),
            ready: Condvar::new(),
            quit: AtomicBool::new(false),
            refused: Mutex::new(HashSet::new()),
            costs: Mutex::new(HashMap::new()),
            slow: AtomicU8::new(10),
            frames: AtomicU64::new(0),
            spent_us: AtomicU64::new(0),
        });
        let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        let threads = (0..(cores - 1).clamp(1, 4))
            .filter_map(|n| {
                let i = i.clone();
                std::thread::Builder::new().name("studio-ahead".into()).spawn(move || i.run(n > 0)).ok()
            })
            .collect();
        Pool { i, threads }
    }

    pub fn store(&self) -> &Store {
        &self.i.store
    }

    pub fn workers(&self) -> usize {
        self.threads.len()
    }

    /// What to render from now on, replacing what was asked before.
    pub fn want(&self, list: Vec<Want>) {
        let mut tasks = lock(&self.i.tasks);
        for t in tasks.iter_mut() {
            t.keep = false;
        }
        for w in list {
            match tasks.iter_mut().find(|t| t.want.recipe.key() == w.recipe.key()) {
                Some(t) => {
                    t.keep = true;
                    t.want.due = w.due;
                }
                None => tasks.push(Task { want: w, work: None, busy: false, keep: true }),
            }
        }
        // What nobody wants any more is dropped, unless a worker has it now
        // (it drops it itself).
        tasks.retain(|t| {
            if !t.keep && !t.busy {
                if let Some(w) = &t.work {
                    self.i.store.forget(&w.stem);
                }
            }
            t.keep || t.busy
        });
        drop(tasks);
        self.i.ready.notify_all();
    }

    /// It cannot be rendered ahead: the clip plays live.
    pub fn refused(&self, key: StemKey) -> bool {
        lock(&self.i.refused).contains(&key)
    }

    /// Lets what was refused be asked for again (there may be room now).
    pub fn forgive(&self) {
        lock(&self.i.refused).clear();
    }

    /// Anything still to render.
    pub fn is_busy(&self) -> bool {
        !lock(&self.i.tasks).is_empty()
    }

    /// Processor seconds per second of sound a stem took, if it was rendered
    /// here.
    pub fn cost(&self, key: StemKey) -> Option<f32> {
        lock(&self.i.costs).get(&key).copied()
    }

    pub fn set_slow(&self, factor: f64) {
        self.i.slow.store((factor * 10.0).clamp(10.0, 250.0) as u8, Ordering::Relaxed);
    }

    /// Processor seconds the workers used since the start.
    pub fn spent(&self) -> f64 {
        self.i.spent_us.load(Ordering::Relaxed) as f64 / 1e6
    }

    /// Workers with something to do.
    pub fn at_work(&self) -> usize {
        lock(&self.i.tasks).len().min(self.threads.len())
    }

    /// Frames rendered since the start.
    pub fn frames(&self) -> u64 {
        self.i.frames.load(Ordering::Relaxed)
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.i.quit.store(true, Ordering::Release);
        self.i.ready.notify_all();
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        for t in lock(&self.i.tasks).drain(..) {
            if let Some(w) = t.work {
                self.i.store.forget(&w.stem);
            }
        }
    }
}

impl Inner {
    /// `shy`: only in the time nobody else wants. One worker is not: music
    /// waits for it, on a busy machine too.
    fn run(&self, shy: bool) {
        if shy {
            idle_priority();
        }
        crate::dsp::util::denormals_off();
        loop {
            let (want, work) = {
                let mut tasks = lock(&self.tasks);
                loop {
                    if self.quit.load(Ordering::Acquire) {
                        return;
                    }
                    if let Some(t) = tasks.iter_mut().filter(|t| !t.busy).min_by(|a, b| a.want.due.total_cmp(&b.want.due)) {
                        t.busy = true;
                        break (t.want.clone(), t.work.take());
                    }
                    tasks = self.ready.wait(tasks).unwrap_or_else(|e| e.into_inner());
                }
            };
            let more = self.step(&want, work);
            let mut tasks = lock(&self.tasks);
            if let Some(i) = tasks.iter().position(|t| t.want.recipe.key() == want.recipe.key()) {
                match more {
                    Some(w) if tasks[i].keep => {
                        tasks[i].work = Some(w);
                        tasks[i].busy = false;
                        // Sooner needed ones get their turn.
                        tasks[i].want.due += SLICE as f64 / want.recipe.sr();
                    }
                    Some(w) => {
                        self.store.forget(&w.stem);
                        tasks.remove(i);
                    }
                    None => {
                        tasks.remove(i);
                    }
                }
            }
        }
    }

    fn begin(&self, r: &Recipe) -> Result<Box<Work>, String> {
        let (player, room, cycle) = r.begin(&self.store)?;
        let (stem, file) = self.store.create(r.key(), room, r.frames(), cycle)?;
        Ok(Box::new(Work { player, stem, file, room, fade: None, end: 0 }))
    }

    /// Renders a slice; `None` when the stem is whole or cannot be.
    fn step(&self, w: &Want, work: Option<Box<Work>>) -> Option<Box<Work>> {
        let r = &w.recipe;
        if work.is_none() && self.store.get(r.key()).is_some() {
            return None;
        }
        let mut w = match work.map_or_else(|| self.begin(r), Ok) {
            Ok(w) => w,
            Err(_) => {
                self.refused.lock().unwrap_or_else(|e| e.into_inner()).insert(r.key());
                return None;
            }
        };
        let t = Instant::now();
        let cpu = thread_cpu();
        let at = w.stem.ready();
        let n = SLICE.min(w.room - at);
        let (mut l, mut rr) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
        let mut over = false;
        let mut done = 0;
        while done < n && !over {
            let m = BLOCK.min(n - done);
            // An endless loop's passes need not end on a block.
            let m = match w.player.cycle() {
                Some(c) => m.min(c - (at + done) % c),
                None => m,
            };
            l[..m].fill(0.0);
            rr[..m].fill(0.0);
            let any = w.player.render(at + done, &mut l[..m], &mut rr[..m]);
            w.loop_back(at + done, &mut l[..m], &mut rr[..m]);
            w.stem.push(&l[..m], &rr[..m]);
            done += m;
            over = !any && at + done >= w.stem.music;
        }
        w.end = at + done;
        let slow = self.slow.load(Ordering::Relaxed) as f32 / 10.0;
        if slow > 1.0 {
            std::thread::sleep(t.elapsed().mul_f32(slow - 1.0));
        }
        self.frames.fetch_add(done as u64, Ordering::Relaxed);
        let spent = (thread_cpu() - cpu) * slow as f64;
        self.spent_us.fetch_add((spent * 1e6) as u64, Ordering::Relaxed);
        let cost = (spent * r.sr() / done.max(1) as f64) as f32;
        {
            let mut costs = lock(&self.costs);
            let c = costs.entry(r.key()).or_insert(cost);
            *c += (cost - *c) * 0.2;
        }
        if over || w.end == w.room {
            self.store.finish(&w.stem, &w.file);
            return None;
        }
        Some(w)
    }
}

impl Work {
    /// The end of an endless recording fades into what comes before the pass
    /// it goes back to, so the jump is not heard: what moves freely (an LFO,
    /// drift) is elsewhere by then.
    fn loop_back(&mut self, at: usize, l: &mut [f32], r: &mut [f32]) {
        const FADE: usize = 2048;
        let Some((to, from)) = self.stem.cycle else { return };
        let fade = FADE.min(to);
        let head = self.fade.get_or_insert_with(|| (Vec::with_capacity(fade), Vec::with_capacity(fade)));
        for i in 0..l.len() {
            let p = at + i;
            if p >= to - fade && p < to {
                head.0.push(l[i]);
                head.1.push(r[i]);
            } else if p >= from - fade {
                let k = p - (from - fade);
                let t = k as f32 / fade as f32;
                l[i] += (head.0[k] - l[i]) * t;
                r[i] += (head.1[k] - r[i]) * t;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lite-studio-stems-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn clip(v: serde_json::Value) -> ArrangementClip {
        crate::engine::parse_arrangement(&json!({ "bpm": 120, "tracks": [{ "id": "t" }], "clips": [v] })).unwrap().clips.remove(0)
    }

    fn recipe(degree: i32) -> Arc<Recipe> {
        let c = clip(json!({ "track": "t", "start": 3, "length_beats": 2, "pattern": { "steps": 8, "voices": [{ "kind": "pluck", "notes": [{ "step": 1, "length": 3, "degree": degree }] }, { "kind": "hat", "rhythm": "e4,0" }] } }));
        Arc::new(Recipe::Clip(ClipRecipe::of_clip(&c, &[], 120.0, 7, 44_100.0).unwrap()))
    }

    fn wait(p: &Pool) {
        let t = Instant::now();
        while p.is_busy() {
            assert!(t.elapsed() < Duration::from_secs(60));
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn reference(r: &Recipe) -> (Vec<f32>, Vec<f32>) {
        let Recipe::Clip(r) = r else { panic!() };
        crate::engine::render_pattern_clip(&r.pattern, r.bpm, r.start, r.beats, r.looped, r.offset, &r.lanes, r.seed, r.sr).unwrap()
    }

    #[test]
    fn a_stem_is_the_clip_and_comes_back_from_disk() {
        let d = dir("same");
        let r = recipe(0);
        let (l, right) = reference(&r);
        let check = |s: &Stem| {
            let (mut a, mut b) = (vec![0.0; l.len()], vec![0.0; l.len()]);
            let mut missed = 0;
            assert!(s.read(0, 1.0, 0.0, &mut a, &mut b, &mut missed));
            assert!(a == l && b == right && missed == 0);
            assert!(!s.read(s.len().unwrap(), 1.0, 0.0, &mut a, &mut b, &mut missed), "past the end");
        };
        {
            let p = Pool::new(Store::new(d.clone(), Some(100_000_000)));
            p.want(vec![Want { recipe: r.clone(), due: 0.0 }]);
            wait(&p);
            check(&p.store().get(r.key()).expect("rendered"));
            assert!(p.cost(r.key()).unwrap() > 0.0);
        }
        // Another run of the program finds it.
        let s = Store::new(d.clone(), Some(100_000_000));
        check(&s.get(r.key()).expect("on disk"));
        assert!(s.get(1).is_none());
        // Another program does not.
        let other = Store { salt: s.salt ^ 1, ..Store::new(d.clone(), Some(1)) };
        assert!(other.get(r.key()).is_none());
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn copies_share_a_stem_and_automation_does_not() {
        let base = json!({ "track": "t", "start": 0, "pattern": { "title": "A", "voices": [{ "kind": "bass" }] } });
        let mut later = base.clone();
        (later["start"], later["pattern"]["title"]) = (json!(8), json!("B"));
        let key = |v: &serde_json::Value, lanes: &[AutomationLane]| ClipRecipe::of_clip(&clip(v.clone()), lanes, 120.0, 7, 44_100.0).unwrap().key;
        assert_eq!(key(&base, &[]), key(&later, &[]));
        let lane = [AutomationLane { param: "voice.0.cutoff".into(), points: vec![crate::engine::AutomationPoint { beat: 0.0, value: 500.0 }], hidden: false, mods: Vec::new() }];
        assert_ne!(key(&base, &lane), key(&later, &lane));
        later["pattern"]["voices"][0]["synth"] = json!({ "cutoff": 501 });
        assert_ne!(key(&base, &[]), key(&later, &[]));
    }

    #[test]
    fn the_oldest_go_when_room_runs_out() {
        let d = dir("room");
        let one = (HEAD + recipe(0).begin(&Store::new(d.clone(), Some(0))).unwrap().1 * FRAME) as u64;
        // Room for one being written and little more.
        let p = Pool::new(Store::new(d.clone(), Some(one + one / 4)));
        for i in 0..4 {
            p.want(vec![Want { recipe: recipe(i), due: 0.0 }]);
            wait(&p);
            p.store().close_unused();
            std::thread::sleep(Duration::from_millis(15));
        }
        let held: u64 = std::fs::read_dir(&d).unwrap().flatten().map(|e| blocks(&e.metadata().unwrap())).sum();
        assert!(held <= one + one / 4, "{held} of {one}");
        assert!(p.store().get(recipe(3).key()).is_some(), "the last one is there");
        // No room at all: the clip just is not rendered ahead.
        let p = Pool::new(Store::new(dir("none"), Some(1000)));
        p.want(vec![Want { recipe: recipe(0), due: 0.0 }]);
        wait(&p);
        assert!(p.store().get(recipe(0).key()).is_none());
        let _ = std::fs::remove_dir_all(dir("none"));
        let _ = std::fs::remove_dir_all(d);
    }

    #[test]
    fn a_loop_goes_round_without_a_seam() {
        let d = dir("loop");
        let p = crate::engine::parse_config(&json!({ "bpm": 120, "steps": 8, "voices": [{ "kind": "synthme", "notes": [{ "step": 0, "length": 8, "degree": 0 }], "synth": { "o1w": 0, "b_level": 0, "analog": 0.0, "sustain": 1, "release": 0.3, "cutoff": 20000, "lfo_rate": 0.37, "lfo_amp": 0.3 } }] })).unwrap();
        let r = Arc::new(Recipe::Clip(ClipRecipe::of_loop(&p, 120.0, 1, 44_100.0)));
        let pool = Pool::new(Store::new(d.clone(), Some(100_000_000)));
        pool.want(vec![Want { recipe: r.clone(), due: 0.0 }]);
        wait(&pool);
        let s = pool.store().get(r.key()).unwrap();
        let (to, from) = s.cycle.unwrap();
        assert!((from - to) as f64 >= 12.0 * 44_100.0 && to == 44_100);
        let (mut a, mut b, mut missed) = (vec![0.0; 40_000], vec![0.0; 40_000], 0);
        assert!(s.read(from - 20_000, 1.0, 0.0, &mut a, &mut b, &mut missed));
        assert_eq!(missed, 0);
        let hop = |x: &[f32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
        let around = hop(&a[19_900..20_100]);
        // No worse than anywhere else in the recording.
        let (mut c, mut e) = (vec![0.0; from], vec![0.0; from]);
        s.read(0, 1.0, 0.0, &mut c, &mut e, &mut missed);
        assert!(around <= hop(&c) * 1.05, "{around}, elsewhere {}", hop(&c));
        let _ = std::fs::remove_dir_all(d);
    }
}
