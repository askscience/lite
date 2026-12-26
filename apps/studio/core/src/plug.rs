//! Plug-ins from outside, as effects of a track or of the master: which there
//! are, and one playing. Each runs in a process of its own (`apps/studio/host`),
//! kept a while after its chain is gone: a chain is made again at almost every
//! edit, and a plug-in takes longer to start than a knob to turn.
//!
//! In a project one is `clap:` and its id, its parameters `p` and their number.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock, Weak};
use std::time::{Duration, Instant};

use lite_studio_host::{files, folders, scan, Event, Guest, Param, Place, Player, Plugin, PARAM, RESET};
use serde::{Deserialize, Serialize};

use crate::engine::{Arrangement, EffectConfig};
use crate::voices::ParamDef;

const PREFIX: &str = "clap:";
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
    let name: String = kind.strip_prefix(PREFIX)?.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '_' }).collect();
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
    kind.starts_with(PREFIX)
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

/// Those that can stand on a track, by name.
pub fn effects() -> Vec<&'static Known> {
    remembered();
    let mut v: Vec<_> = KNOWN.read().unwrap_or_else(|e| e.into_inner()).iter().copied().filter(|k| k.about.ins > 0 && k.about.outs > 0).collect();
    v.sort_by_key(|k| k.name.to_lowercase());
    v
}

/// The number in a parameter's key.
pub fn number(key: &str) -> Option<u32> {
    key.strip_prefix('p')?.parse().ok()
}

fn leak(s: &str) -> &'static str {
    Box::leak(s.to_string().into_boxed_str())
}

impl Known {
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

/// `p` without its parameters, which are in a file of their own.
fn learn(file: &Path, p: Plugin) {
    let kind = format!("{PREFIX}{}", p.id);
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
        let glibc = ["/lib64/ld-linux-x86-64.so.2", "/lib/ld-linux.so.2", "/lib/ld-linux-aarch64.so.1"].iter().any(|p| Path::new(p).exists());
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
            if let Some(f) = params_file(&format!("{PREFIX}{}", p.id)) {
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
    let id = kind.strip_prefix(PREFIX).unwrap_or(kind);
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
