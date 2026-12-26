//! Plug-ins from outside, as effects of a track or of the master and as
//! instruments of a clip: which there are, and one playing. Each runs in a process of its own (`apps/studio/host`),
//! kept a while after its chain is gone: a chain is made again at almost every
//! edit, and a plug-in takes longer to start than a knob to turn.
//!
//! In a project one is `clap:` or `vst3:` and its id, its parameters `p` and
//! their number.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use lite_studio_host::{files, folders, scan, Event, Guest, Param, Place, Player, Plugin, NOTE_OFF, NOTE_ON, PARAM, RESET, TUNE};
use serde::{Deserialize, Serialize};

use crate::engine::{Arrangement, EffectConfig};
use crate::voices::ParamDef;
use crate::dsp::synth::{NoteKind, NoteMsg};

const PREFIXES: [&str; 2] = ["clap:", "vst3:"];
/// How long a plug-in waits for another chain, and how many do.
const KEPT: Duration = Duration::from_secs(20);
const MOST: usize = 12;
/// The longest the sound waits for a block: live, and when it is written to a
/// file, where nobody hears the wait.
const LIVE: Duration = Duration::from_millis(100);
const WRITTEN: Duration = Duration::from_secs(20);

/// A plug-in found on this machine. They are never forgotten while Studio
/// runs: knobs and lines hold on to their names.
pub struct Known {
    pub kind: &'static str,
    pub name: &'static str,
    pub vendor: &'static str,
    defs: OnceLock<&'static [ParamDef]>,
    pub about: Plugin,
    file: PathBuf,
}

static KNOWN: RwLock<Vec<&'static Known>> = RwLock::new(Vec::new());
/// The folder where what was found is written down.
static CACHE: OnceLock<PathBuf> = OnceLock::new();

pub fn use_cache(dir: PathBuf) {
    let _ = CACHE.set(dir);
}

fn list_file() -> Option<PathBuf> {
    Some(CACHE.get()?.join("list.json"))
}

fn params_file(kind: &str) -> Option<PathBuf> {
    let name: String = kind.strip_prefix(PREFIXES[0]).unwrap_or(kind).chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
    Some(CACHE.get()?.join(format!("p-{name}.json")))
}

/// What the last search found, read when it is first needed: a project with
/// plug-ins opens before the search ends.
fn remembered() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        for s in seen() {
            // One that is gone is not known.
            if s.file.exists() {
                s.plugins.into_iter().for_each(|p| learn(&s.file, p));
            }
        }
    });
}

fn seen() -> Vec<Seen> {
    list_file().and_then(|c| std::fs::read(c).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn is(kind: &str) -> bool {
    PREFIXES.iter().any(|p| kind.starts_with(p))
}

/// Whether a project uses any.
pub fn any(a: &Arrangement) -> bool {
    a.tracks.iter().flat_map(|t| &t.fx).chain(&a.master_fx).any(|e| is(&e.kind))
}

pub fn known(kind: &str) -> Option<&'static Known> {
    if !is(kind) {
        return None;
    }
    remembered();
    KNOWN.read().unwrap_or_else(|e| e.into_inner()).iter().find(|k| k.kind == kind).copied()
}

fn by_name(which: impl Fn(&Known) -> bool) -> Vec<&'static Known> {
    remembered();
    let mut v: Vec<_> = KNOWN.read().unwrap_or_else(|e| e.into_inner()).iter().copied().filter(|k| k.about.outs > 0 && which(k)).collect();
    // The same one in both formats is there once: CLAP, that says more.
    v.sort_by_key(|k| (k.name.to_lowercase(), !k.kind.starts_with(PREFIXES[0])));
    v.dedup_by(|b, a| a.name.eq_ignore_ascii_case(b.name) && !a.kind.starts_with(PREFIXES[1]) && b.kind.starts_with(PREFIXES[1]));
    v
}

/// Those that can stand on a track, by name.
pub fn effects() -> Vec<&'static Known> {
    by_name(|k| k.about.ins > 0 && !k.plays())
}

/// Those that play a clip's notes, by name.
pub fn instruments() -> Vec<&'static Known> {
    by_name(Known::plays)
}

/// The number in a parameter's key.
pub fn number(key: &str) -> Option<u32> {
    key.strip_prefix('p')?.parse().ok()
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_string().into_boxed_str())
}

impl Known {
    /// Whether it is an instrument.
    pub fn plays(&self) -> bool {
        self.about.notes && self.about.features.iter().any(|f| f == "instrument")
    }

    /// Its parameters, read when somebody asks: a plug-in may have thousands.
    pub fn defs(&self) -> &'static [ParamDef] {
        self.defs.get_or_init(|| {
            let mut v: Vec<Param> = params_file(self.kind).and_then(|f| std::fs::read(f).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
            // Switches after the rest: many only say what its own window shows.
            v.sort_by_key(|d| d.stepped && (d.min, d.max) == (0.0, 1.0));
            Vec::leak(v.iter().map(def).collect())
        })
    }
}

fn def(d: &Param) -> ParamDef {
    // A list gives the place of what is chosen: only from zero is that its
    // value too.
    let choices: Vec<&'static str> = if d.min == 0.0 { d.choices.iter().map(|c| leak(c)).collect() } else { Vec::new() };
    // Frequencies turn by octaves.
    let log = !d.stepped && d.min > 0.0 && d.max / d.min >= 100.0;
    ParamDef { key: leak(&format!("p{}", d.id)), label: leak(&d.name), group: "Plugin", min: d.min, max: d.max, step: if d.stepped { 1.0 } else { 0.0 }, default: d.default, log, choices: Vec::leak(choices) }
}

fn kind_of(file: &Path, id: &str) -> String {
    let vst = file.extension().is_some_and(|x| x == "vst3");
    format!("{}{id}", PREFIXES[vst as usize])
}

/// `p` without its parameters, which are in a file of their own.
fn learn(file: &Path, p: Plugin) {
    let kind = kind_of(file, &p.id);
    let mut all = KNOWN.write().unwrap_or_else(|e| e.into_inner());
    // The first file that has it wins: the user's own come first.
    if all.iter().any(|k| k.kind == kind) {
        return;
    }
    all.push(Box::leak(Box::new(Known { kind: leak(&kind), name: leak(&p.name), vendor: leak(&p.vendor), defs: OnceLock::new(), about: p, file: file.into() })));
}

/* ── which there are ────────────────────────────────────────── */

/// What was found in a file, as long as it is the same file.
#[derive(Serialize, Deserialize)]
struct Seen {
    file: PathBuf,
    size: u64,
    time: u64,
    plugins: Vec<Plugin>,
}

/// The program that runs them, made for this system's C library.
fn program() -> Option<PathBuf> {
    static P: OnceLock<Option<PathBuf>> = OnceLock::new();
    P.get_or_init(|| {
        if let Some(p) = std::env::var_os("LITE_STUDIO_HOST") {
            return Some(p.into());
        }
        // Alpine may have a loader with glibc's name, that is musl's.
        let glibc = ["/lib64/ld-linux-x86-64.so.2", "/lib/ld-linux-aarch64.so.1"].iter().any(|p| Path::new(p).exists()) && !Path::new("/lib/libgcompat.so.0").exists();
        let name = if glibc { "lite-studio-host-glibc" } else { "lite-studio-host-musl" };
        let here = std::env::current_exe().ok().and_then(|p| Some(p.parent()?.to_path_buf()));
        // Installed, then beside a build.
        [Some(PathBuf::from("/usr/lib/lite").join(name)), here.as_ref().map(|h| h.join(name)), here.as_ref().map(|h| h.join("lite-studio-host"))].into_iter().flatten().find(|p| p.is_file())
    })
    .clone()
}

/// Looks for plug-ins: those seen before are known at once, and only new files
/// are opened. Returns when it is done; `each`, after every file that had to
/// be opened.
pub fn find(mut each: impl FnMut()) {
    let Some(program) = program() else { return };
    remembered();
    let mut seen = seen();
    let files: Vec<(PathBuf, u64, u64)> = files(&folders())
        .into_iter()
        .filter_map(|f| {
            let m = f.metadata().ok()?;
            let t = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
            Some((f, m.len(), t))
        })
        .collect();
    let had = seen.len();
    seen.retain(|s| files.iter().any(|(f, n, t)| (f, n, t) == (&s.file, &s.size, &s.time)));
    let mut changed = seen.len() != had;
    let _ = CACHE.get().map(std::fs::create_dir_all);
    for (file, size, time) in files {
        if seen.iter().any(|s| s.file == file) {
            continue;
        }
        let mut plugins = scan(&program, &file, Duration::from_secs(10));
        for p in &mut plugins {
            let params = std::mem::take(&mut p.params);
            if let Some(f) = params_file(&kind_of(&file, &p.id)) {
                let _ = serde_json::to_vec(&params).map(|b| std::fs::write(f, b));
            }
            learn(&file, p.clone());
        }
        seen.push(Seen { file, size, time, plugins });
        changed = true;
        each();
    }
    if let (true, Some(cache)) = (changed, list_file()) {
        let _ = serde_json::to_vec(&seen).map(|b| std::fs::write(cache, b));
    }
}

/* ── one playing ────────────────────────────────────────────── */

/// A plug-in between two chains.
struct Idle {
    kind: String,
    rate: f64,
    guest: Arc<Guest>,
    /// Its state as it started, to go back to.
    fresh: Option<String>,
    since: Instant,
}

static IDLE: Mutex<Vec<Idle>> = Mutex::new(Vec::new());

fn idle() -> MutexGuard<'static, Vec<Idle>> {
    IDLE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Lets go of the plug-ins nobody took again.
pub fn tidy() {
    let old: Vec<Idle> = {
        let mut v = idle();
        let (keep, old) = std::mem::take(&mut *v).into_iter().partition(|i| i.since.elapsed() < KEPT);
        *v = keep;
        old
    };
    // Ended here, not while the list is held.
    drop(old);
    let mut v = playing();
    v.retain(|p| p.guest.strong_count() > 0);
    // Only one that did not answer is looked at.
    for p in v.iter().filter(|p| p.silent.swap(false, Ordering::Relaxed)) {
        if p.guest.upgrade().is_some_and(|g| !g.is_alive()) {
            STOPPED.lock().unwrap_or_else(|e| e.into_inner()).push(p.name);
        }
    }
}

/// One that plays, to notice when it stops.
struct Playing {
    guest: Weak<Guest>,
    silent: Arc<AtomicBool>,
    kind: &'static str,
    name: &'static str,
}

static PLAYING: Mutex<Vec<Playing>> = Mutex::new(Vec::new());
/// The rate of the last one.
static RATE: AtomicU32 = AtomicU32::new(48_000);
static STARTED: AtomicBool = AtomicBool::new(false);
static STOPPED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

fn playing() -> MutexGuard<'static, Vec<Playing>> {
    PLAYING.lock().unwrap_or_else(|e| e.into_inner())
}

/// A value as the plug-in writes it, with its unit: any that plays says it.
pub fn text(kind: &str, key: &str, value: f64) -> Option<String> {
    type Said = HashMap<(String, u32, u64), Option<String>>;
    static SAID: Mutex<Option<Said>> = Mutex::new(None);
    let at = (kind.to_string(), number(key)?, value.to_bits());
    let mut m = SAID.lock().unwrap_or_else(|e| e.into_inner());
    let m = m.get_or_insert_default();
    if let Some(s) = m.get(&at) {
        return s.clone();
    }
    let Some(guest) = playing().iter().filter(|p| p.kind == kind).find_map(|p| p.guest.upgrade()) else {
        warm(kind);
        return None;
    };
    // A knob being turned leaves many behind.
    if m.len() > 2000 {
        m.clear();
    }
    let s = guest.text(at.1, value).map(|s| tidy_number(s.trim())).filter(|s| !s.is_empty());
    m.insert(at, s.clone());
    s
}

/// Called when one that was not playing can be asked for its values.
static BELL: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

pub fn when_ready(f: impl Fn() + Send + Sync + 'static) {
    let _ = BELL.set(Box::new(f));
}

/// Starts a plug-in that nobody plays yet, once: playback finds it ready.
fn warm(kind: &str) {
    static ASKED: Mutex<Vec<(&'static str, Instant)>> = Mutex::new(Vec::new());
    let (Some(k), Some(program), Some(bell)) = (known(kind), program(), BELL.get()) else { return };
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    asked.retain(|(_, t)| t.elapsed() < KEPT);
    if asked.iter().any(|(x, _)| *x == k.kind) {
        return;
    }
    asked.push((k.kind, Instant::now()));
    let _ = std::thread::Builder::new().name("studio-plugin".into()).spawn(move || {
        let rate = RATE.load(Ordering::Relaxed) as f64;
        let guest = match Guest::start(&program, &k.file, &k.about.id, rate) {
            Ok(g) => g,
            Err(e) => return eprintln!("lite-studio: {}: {e}", k.name),
        };
        let i = Idle { kind: k.kind.into(), rate, fresh: guest.state(), guest: Arc::new(guest), since: Instant::now() };
        playing().push(Playing { guest: Arc::downgrade(&i.guest), silent: Arc::default(), kind: k.kind, name: k.name });
        idle().push(i);
        STARTED.store(true, Ordering::Relaxed);
        bell();
    });
}

/// `80.000000 %` is `80 %`: three figures are enough.
fn tidy_number(s: &str) -> String {
    let end = s.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+')).unwrap_or(s.len());
    let (n, unit) = s.split_at(end);
    let Some(v) = n.parse::<f64>().ok().filter(|v| n.contains('.') || (unit == " Hz" && *v >= 1000.0)) else { return s.to_string() };
    let (v, unit) = if unit == " Hz" && v >= 1000.0 { (v / 1000.0, " kHz") } else { (v, unit) };
    let places = match v.abs() {
        a if a >= 100.0 => 0,
        a if a >= 10.0 => 1,
        _ => 2,
    };
    let n = format!("{v:.places$}");
    let n = if places > 0 { n.trim_end_matches('0').trim_end_matches('.') } else { &n };
    format!("{}{unit}", if n == "-0" { "0" } else { n })
}

/// Whether one started since the last time this was asked: its values can be
/// written now.
pub fn started() -> bool {
    STARTED.swap(false, Ordering::Relaxed)
}

/// The plug-ins that died since the last time this was asked.
pub fn stopped() -> Vec<&'static str> {
    std::mem::take(&mut *STOPPED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// A plug-in as an effect. One that is not here, or that stopped working,
/// leaves the sound as it is.
pub struct Plug {
    run: Option<(Idle, Player)>,
    pub place: Place,
    patience: Duration,
    /// It did not answer in time: said once.
    silent: Arc<AtomicBool>,
    told: bool,
}

impl Plug {
    pub fn build(e: &EffectConfig, rate: f64) -> Plug {
        let mut plug = Plug { run: None, place: Place::default(), patience: LIVE, silent: Arc::default(), told: false };
        let (Some(k), Some(program)) = (known(&e.kind), program()) else { return plug };
        let reused = {
            let mut v = idle();
            v.iter().position(|i| i.kind == e.kind && i.rate == rate).map(|i| v.swap_remove(i))
        }
        .filter(|i| i.guest.is_alive());
        let (i, again) = match reused {
            Some(i) => (i, true),
            None => match Guest::start(&program, &k.file, &k.about.id, rate) {
                Ok(guest) => {
                    let fresh = guest.state();
                    (Idle { kind: e.kind.clone(), rate, guest: Arc::new(guest), fresh, since: Instant::now() }, false)
                }
                Err(err) => {
                    eprintln!("lite-studio: {}: {err}", k.name);
                    return plug;
                }
            },
        };
        let mut player = i.guest.player();
        if again {
            player.send(Event { what: RESET, ..Default::default() });
        }
        // Its own state first, then the knobs turned since.
        match &e.state {
            Some(s) => drop(i.guest.set_state(s)),
            None if again => match &i.fresh {
                Some(s) => drop(i.guest.set_state(s)),
                None => k.defs().iter().for_each(|d| turn(&mut player, d.key, d.default)),
            },
            None => {}
        }
        for (key, v) in &e.params {
            turn(&mut player, key, *v);
        }
        if again || e.state.is_some() || !e.params.is_empty() {
            i.guest.settle(&mut player);
        }
        playing().push(Playing { guest: Arc::downgrade(&i.guest), silent: plug.silent.clone(), kind: k.kind, name: k.name });
        RATE.store(rate as u32, Ordering::Relaxed);
        STARTED.store(true, Ordering::Relaxed);
        plug.run = Some((i, player));
        plug
    }

    /// Waits as long as it takes: the sound goes to a file.
    pub fn written(&mut self) {
        self.patience = WRITTEN;
    }

    pub fn set_param(&mut self, key: &str, v: f64) {
        if let Some((_, p)) = &mut self.run {
            turn(p, key, v);
        }
    }

    pub fn reset(&mut self) {
        if let Some((_, p)) = &mut self.run {
            p.send(Event { what: RESET, ..Default::default() });
        }
    }

    pub fn process(&mut self, l: &mut [f32], r: &mut [f32], side: Option<(&[f32], &[f32])>) {
        if let Some((_, p)) = &mut self.run {
            let answered = p.process(l, r, side, self.place, self.patience);
            if !answered && !self.told {
                self.silent.store(true, Ordering::Relaxed);
            }
            self.told = !answered;
        }
    }

    /// Frames its sound comes late.
    pub fn latency(&self) -> u32 {
        self.run.as_ref().map_or(0, |(_, p)| p.latency())
    }
}

fn turn(p: &mut Player, key: &str, value: f64) {
    if let Some(id) = number(key) {
        p.send(Event { what: PARAM, id, value, ..Default::default() });
    }
}

impl Drop for Plug {
    fn drop(&mut self) {
        let Some((mut i, _)) = self.run.take() else { return };
        i.since = Instant::now();
        let mut v = idle();
        if v.len() < MOST {
            v.push(i);
        }
    }
}

/* ── as an instrument ───────────────────────────────────────── */

/// The clips of a track that play the same plug-in: thirty of them must not
/// start thirty processes. Two are enough, for the end of one clip to ring
/// under the start of the next.
struct Seats {
    kind: String,
    rate: f64,
    /// Whose clips they are, and which writing to a file (0: live).
    who: (u64, u64),
    seats: [OnceLock<Mutex<Seat>>; 2],
}

struct Seat {
    plug: Plug,
    /// Who plays it, and since when; 0: nobody.
    owner: u64,
    since: u64,
    /// No key is down: it only rings.
    ringing: bool,
    /// The values it has now.
    has: Vec<(u32, f64)>,
}

static SEATS: Mutex<Vec<Weak<Seats>>> = Mutex::new(Vec::new());
/// Gives everyone who plays a number, and every start its place in time.
static COUNT: AtomicU64 = AtomicU64::new(1);

fn count() -> u64 {
    COUNT.fetch_add(1, Ordering::Relaxed)
}

thread_local!(static WRITES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) });

/// While it is held, the instruments made on this thread are for a file:
/// apart from those heard now, and waited for as long as they take.
pub struct Writing(u64);

pub fn writing() -> Writing {
    Writing(WRITES.replace(count()))
}

impl Drop for Writing {
    fn drop(&mut self) {
        WRITES.set(self.0);
    }
}

/// The most values sent in one block: notes need room too.
const VALUES: usize = 128;
/// Below this it is silence, and so many seconds of it end a sound; one that
/// never ends is let go after the longest tail.
const SILENCE: f32 = 1e-5;
const RINGS: f64 = 1.0;
const LONGEST: f64 = 20.0;

/// A plug-in that plays the notes of one voice of one clip.
pub struct Inst {
    at: Option<Arc<Seats>>,
    me: u64,
    /// The seat it plays on.
    seat: Option<usize>,
    values: Vec<(u32, f64)>,
    /// Some of them were not sent yet.
    dirty: bool,
    /// The keys that are down: the note's number and its key.
    held: Vec<(u32, i32)>,
    let_go: bool,
    /// Frames of silence, and since the last key went up.
    silent: usize,
    alone: usize,
    rate: f64,
    pub place: Place,
}

/// Every key there is.
const KEYS: usize = 128;

impl Inst {
    /// `params` are all the values it starts from; `who`, the same for the
    /// clips of a track.
    pub fn build(kind: &str, params: &HashMap<String, f64>, who: u64, rate: f64) -> Inst {
        let values: Vec<(u32, f64)> = defs(kind).iter().filter_map(|d| Some((number(d.key)?, params.get(d.key).copied().unwrap_or(d.default)))).collect();
        let mut inst = Inst { at: None, me: count(), seat: None, values, dirty: false, held: Vec::with_capacity(KEYS), let_go: false, silent: 0, alone: 0, rate, place: Place::default() };
        if known(kind).is_none() {
            return inst;
        }
        let writes = WRITES.get();
        let who = (who, writes);
        let seats = {
            let mut all = SEATS.lock().unwrap_or_else(|e| e.into_inner());
            all.retain(|s| s.strong_count() > 0);
            all.iter().filter_map(Weak::upgrade).find(|s| s.kind == kind && s.rate == rate && s.who == who).unwrap_or_else(|| {
                let s = Arc::new(Seats { kind: kind.into(), rate, who, seats: Default::default() });
                all.push(Arc::downgrade(&s));
                s
            })
        };
        // The second when there is a second clip.
        if let Some(free) = seats.seats.iter().find(|s| s.get().is_none()) {
            free.get_or_init(|| {
                let own = |(d, (_, v)): (&ParamDef, &(u32, f64))| (d.default != *v).then(|| (d.key.to_string(), *v));
                let e = EffectConfig { kind: kind.into(), params: defs(kind).iter().zip(&inst.values).filter_map(own).collect(), ..EffectConfig::default() };
                let mut plug = Plug::build(&e, rate);
                if writes != 0 {
                    plug.written();
                }
                Mutex::new(Seat { plug, owner: 0, since: 0, ringing: false, has: inst.values.clone() })
            });
        }
        inst.at = Some(seats);
        inst
    }

    pub fn set_param(&mut self, key: &str, v: f64) {
        if let Some(x) = number(key).and_then(|n| self.values.iter_mut().find(|x| x.0 == n)) {
            x.1 = v;
            self.dirty = true;
        }
    }

    /// Every key goes up at the next block.
    pub fn all_off(&mut self) {
        self.let_go = true;
    }

    pub fn is_active(&self) -> bool {
        self.seat.is_some()
    }

    /// Takes a free seat, or the one that only rings, or the oldest. Never
    /// waits: one in use this very moment is somebody else's.
    fn sit(&mut self) {
        let Some(at) = &self.at else { return };
        let of = |i: usize| at.seats[i].get().and_then(|s| s.try_lock().ok());
        let best = (0..at.seats.len()).filter_map(|i| of(i).map(|s| ((s.owner != 0, !s.ringing, s.since), i))).min();
        let Some(mut s) = best.and_then(|(_, i)| of(i)) else { return };
        s.plug.reset();
        (s.owner, s.since, s.ringing) = (self.me, count(), false);
        self.seat = best.map(|b| b.1);
        self.dirty = true;
        self.held.clear();
        (self.silent, self.alone) = (0, 0);
    }

    /// One block, into `l` and `r`, which are silent.
    pub fn render(&mut self, l: &mut [f32], r: &mut [f32], notes: &[NoteMsg]) {
        if self.seat.is_none() {
            self.let_go = false;
            if notes.iter().any(|n| matches!(n.kind, NoteKind::On { .. })) {
                self.sit();
            }
        }
        let (Some(at), Some(i)) = (&self.at, self.seat) else { return };
        let Some(mut s) = at.seats[i].get().and_then(|s| s.try_lock().ok()) else { return };
        if s.owner != self.me {
            // Somebody needed it more.
            self.seat = None;
            return;
        }
        let Seat { plug, has, ringing, .. } = &mut *s;
        let Some((_, p)) = &mut plug.run else {
            s.owner = 0;
            self.seat = None;
            return;
        };
        if self.dirty {
            let mut sent = 0;
            for (new, old) in self.values.iter().zip(has.iter_mut()).filter(|(a, b)| a.1 != b.1).take(VALUES) {
                p.send(Event { what: PARAM, id: new.0, value: new.1, ..Default::default() });
                old.1 = new.1;
                sent += 1;
            }
            self.dirty = sent == VALUES;
        }
        if std::mem::take(&mut self.let_go) {
            for (id, key) in self.held.drain(..) {
                p.send(Event { what: NOTE_OFF, id, key, ..Default::default() });
            }
        }
        for n in notes {
            let (time, id) = (n.at as u32, n.id as u32 & 0x7fff_ffff);
            match n.kind {
                NoteKind::On { freq, velocity } => {
                    let exact = 69.0 + 12.0 * (freq / 440.0).log2();
                    if !exact.is_finite() || self.held.len() == KEYS {
                        continue;
                    }
                    let key = exact.round().clamp(0.0, 127.0);
                    p.send(Event { time, what: NOTE_ON, id, key: key as i32, value: velocity.clamp(0.0, 1.0) });
                    if (exact - key).abs() > 0.005 {
                        p.send(Event { time, what: TUNE, id, key: key as i32, value: exact - key });
                    }
                    self.held.push((id, key as i32));
                }
                NoteKind::Off => {
                    if let Some(k) = self.held.iter().position(|h| h.0 == id) {
                        let (_, key) = self.held.remove(k);
                        p.send(Event { time, what: NOTE_OFF, id, key, ..Default::default() });
                    }
                }
            }
        }
        *ringing = self.held.is_empty();
        plug.place = self.place;
        plug.process(l, r, None);
        if !self.held.is_empty() || l.iter().chain(r.iter()).any(|x| x.abs() > SILENCE) {
            self.silent = 0;
        } else {
            self.silent += l.len();
        }
        self.alone = if self.held.is_empty() { self.alone + l.len() } else { 0 };
        if self.silent as f64 > RINGS * self.rate || self.alone as f64 > LONGEST * self.rate {
            s.owner = 0;
            self.seat = None;
        }
    }
}

/// How many processes play instruments live.
pub fn seated() -> usize {
    SEATS.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(Weak::upgrade).filter(|s| s.who.1 == 0).map(|s| s.seats.iter().filter(|s| s.get().is_some()).count()).sum()
}

impl Drop for Inst {
    fn drop(&mut self) {
        let Some(s) = self.at.as_ref().zip(self.seat).and_then(|(at, i)| at.seats[i].get()) else { return };
        let mut s = s.lock().unwrap_or_else(|e| e.into_inner());
        if s.owner == self.me {
            s.owner = 0;
        }
    }
}

/// The parameters of a kind, for a project that has it.
pub fn defs(kind: &str) -> &'static [ParamDef] {
    known(kind).map_or(&[], |k| k.defs())
}

/// The name of a kind; one that is not here is called by its id.
pub fn label(kind: &str) -> &'static str {
    if let Some(k) = known(kind) {
        return k.name;
    }
    static LOST: Mutex<Option<HashMap<String, &'static str>>> = Mutex::new(None);
    let mut m = LOST.lock().unwrap_or_else(|e| e.into_inner());
    let id = kind.split_once(':').map_or(kind, |k| k.1);
    m.get_or_insert_default().entry(id.to_string()).or_insert_with(|| leak(id))
}

#[cfg(test)]
mod tests {
    use super::tidy_number;

    #[test]
    fn numbers_are_short_and_keep_their_unit() {
        for (a, b) in [("80.000000", "80"), ("7600.000000", "7600"), ("1.300000 s", "1.3 s"), ("-0.000000 dB", "0 dB"), ("-inf", "-inf"), ("440 Hz", "440 Hz"), ("20000 Hz", "20 kHz"), ("Hall", "Hall")] {
            assert_eq!(tidy_number(a), b);
        }
    }
}
