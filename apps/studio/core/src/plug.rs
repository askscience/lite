//! Plug-ins from outside, as effects of a track or of the master: which there
//! are, and one playing. Each runs in a process of its own (`apps/studio/host`),
//! kept a while after its chain is gone: a chain is made again at almost every
//! edit, and a plug-in takes longer to start than a knob to turn.
//!
//! In a project one is `clap:` and its id, its parameters `p` and their number.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant};

use lite_studio_host::{files, folders, scan, Event, Guest, Place, Player, Plugin, PARAM, RESET};
use serde::{Deserialize, Serialize};

use crate::engine::EffectConfig;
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
    pub defs: &'static [ParamDef],
    pub about: Plugin,
    file: PathBuf,
}

static KNOWN: RwLock<Vec<&'static Known>> = RwLock::new(Vec::new());

pub fn is(kind: &str) -> bool {
    kind.starts_with(PREFIX)
}

pub fn known(kind: &str) -> Option<&'static Known> {
    if !is(kind) {
        return None;
    }
    KNOWN.read().unwrap_or_else(|e| e.into_inner()).iter().find(|k| k.kind == kind).copied()
}

/// Those that can stand on a track, by name.
pub fn effects() -> Vec<&'static Known> {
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

fn learn(file: &Path, p: Plugin) {
    let kind = format!("{PREFIX}{}", p.id);
    let mut all = KNOWN.write().unwrap_or_else(|e| e.into_inner());
    if all.iter().any(|k| k.kind == kind && k.about == p && k.file == file) {
        return;
    }
    let defs: Vec<ParamDef> = p
        .params
        .iter()
        .map(|d| {
            // A list gives the place of what is chosen: only from zero is that
            // its value too.
            let choices: Vec<&'static str> = if d.min == 0.0 { d.choices.iter().map(|c| leak(c)).collect() } else { Vec::new() };
            // Frequencies turn by octaves.
            let log = !d.stepped && d.min > 0.0 && d.max / d.min >= 100.0;
            ParamDef { key: leak(&format!("p{}", d.id)), label: leak(&d.name), group: leak(&d.module), min: d.min, max: d.max, step: if d.stepped { 1.0 } else { 0.0 }, default: d.default, log, choices: Vec::leak(choices) }
        })
        .collect();
    let k: &'static Known = Box::leak(Box::new(Known { kind: leak(&kind), name: leak(&p.name), vendor: leak(&p.vendor), defs: Vec::leak(defs), about: p, file: file.into() }));
    // The first file that has it wins: the user's own come first.
    match all.iter_mut().find(|k| k.kind == kind) {
        Some(old) if old.file == file => *old = k,
        Some(_) => {}
        None => all.push(k),
    }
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

/// Looks for plug-ins: those seen before are known at once, from `cache`, and
/// only new files are opened. Returns when it is done; `each`, after every
/// file that had to be opened.
pub fn find(cache: &Path, mut each: impl FnMut()) {
    let Some(program) = program() else { return };
    let mut seen: Vec<Seen> = std::fs::read(cache).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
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
    seen.iter().for_each(|s| s.plugins.iter().for_each(|p| learn(&s.file, p.clone())));
    each();
    for (file, size, time) in files {
        if seen.iter().any(|s| s.file == file) {
            continue;
        }
        let plugins = scan(&program, &file, Duration::from_secs(10));
        plugins.iter().for_each(|p| learn(&file, p.clone()));
        seen.push(Seen { file, size, time, plugins });
        changed = true;
        each();
    }
    if changed {
        let _ = cache.parent().map(std::fs::create_dir_all);
        let _ = serde_json::to_vec(&seen).map(|b| std::fs::write(cache, b));
    }
}

/* ── one playing ────────────────────────────────────────────── */

/// A plug-in between two chains.
struct Idle {
    kind: String,
    rate: f64,
    guest: Guest,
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
}

/// A plug-in as an effect. One that is not here, or that stopped working,
/// leaves the sound as it is.
pub struct Plug {
    run: Option<(Idle, Player)>,
    pub place: Place,
    patience: Duration,
}

impl Plug {
    pub fn build(e: &EffectConfig, rate: f64) -> Plug {
        let none = Plug { run: None, place: Place::default(), patience: LIVE };
        let (Some(k), Some(program)) = (known(&e.kind), program()) else { return none };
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
                    (Idle { kind: e.kind.clone(), rate, guest, fresh, since: Instant::now() }, false)
                }
                Err(err) => {
                    eprintln!("lite-studio: {}: {err}", k.name);
                    return none;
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
                None => k.defs.iter().for_each(|d| turn(&mut player, d.key, d.default)),
            },
            None => {}
        }
        for (key, v) in &e.params {
            turn(&mut player, key, *v);
        }
        Plug { run: Some((i, player)), ..none }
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
            p.process(l, r, side, self.place, self.patience);
        }
    }

    /// Frames its sound comes late.
    pub fn latency(&self) -> u32 {
        self.run.as_ref().map_or(0, |(i, _)| i.guest.latency)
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
    known(kind).map_or(&[], |k| k.defs)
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
