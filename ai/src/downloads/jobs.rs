//! `lite-settings --models-daemon`: the small process that downloads what
//! Settings was asked for, so closing Settings does not stop them.
//!
//! It exists only while something downloads. Settings hands it a [`Job`] (the
//! files, each with its address, size and SHA-256) on
//! `$XDG_RUNTIME_DIR/lite/lite-models.sock`; it takes one job at a time,
//! writes where each one is to `$XDG_RUNTIME_DIR/lite/lite-models.json` twice
//! a second (telling an open Settings, [`CHANGED`]) and ends when none is left
//! to do. The list itself is in `~/.local/share/lite/downloads.json`: a download that was under way when the computer
//! went off is there as paused, with what it had already got.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub use super::Failure;

/// Bus name of the process (its message socket).
pub const NAME: &str = "lite-models";
/// The flag of the program that runs it.
pub const FLAG: &str = "--models-daemon";

/// What an open Settings hears when a download moved, began or ended.
pub const CHANGED: &str = "downloads";

/// A file to have.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Want {
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub to: PathBuf,
}

/// An archive with a program in it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Program {
    /// The folder it goes to, replaced whole.
    pub to: PathBuf,
    /// The archive's folder that is taken.
    pub inside: String,
    /// Files left out, by the start of their name.
    pub leave: Vec<String>,
    /// The program; tried with `--help` before it takes its place.
    pub exe: String,
}

/// What is done with a file once it is whole.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum After {
    #[default]
    Keep,
    Unpack(Program),
    /// YuE2's decoder: smaller tiles, or 8 GB Radeons hang.
    VaeTile,
    /// The local model, made into what its engine reads.
    Convert(crate::strata_install::Convert),
    /// The same for Neutrino's.
    Neutrino(crate::neutrino::install::Convert),
}

impl After {
    /// It writes the file again beside it.
    fn converts(&self) -> bool {
        matches!(self, After::Convert(_) | After::Neutrino(_))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Item {
    pub want: Want,
    /// Copies the computer may already have: checked, then linked.
    pub copies: Vec<PathBuf>,
    /// The SHA-256 after [`After::VaeTile`].
    pub also: String,
    pub after: After,
    /// What to have in its place when it is gone from the network, or is another file.
    pub instead: Vec<Item>,
    pub ready: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Queued,
    Running,
    Paused,
    Failed,
    Done,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Download,
    Check,
    Unpack,
    /// Its step is in [`Job::file`].
    Convert,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Job {
    /// `<family>/<which>`: a family's downloads share files, so the page has
    /// one of them at a time.
    pub id: String,
    /// What the page calls it.
    pub title: String,
    pub items: Vec<Item>,
    /// The chat uses the local model once it is there.
    pub chat: bool,
    pub state: State,
    pub phase: Phase,
    /// Bytes on the disk of all its files.
    pub done: u64,
    /// Bytes a second, the last seconds.
    pub speed: u64,
    /// The file at work.
    pub file: String,
    pub failure: Option<Failure>,
    /// What went wrong, in English.
    pub detail: String,
}

impl Job {
    pub fn total(&self) -> u64 {
        self.items.iter().map(|i| i.want.size).sum()
    }

    pub fn fraction(&self) -> f32 {
        match self.total() {
            0 => 0.0,
            t => (self.done as f64 / t as f64).min(1.0) as f32,
        }
    }

    pub fn active(&self) -> bool {
        matches!(self.state, State::Queued | State::Running)
    }

    /// Seconds left at this speed.
    pub fn left(&self) -> Option<u64> {
        (self.speed > 0 && self.phase == Phase::Download).then(|| (self.total() - self.done.min(self.total())) / self.speed)
    }
}

/// What the page asks of the process.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Ask {
    /// Start it, or go on with the one of the same id.
    Add(Box<Job>),
    Pause(String),
    Resume(String),
    /// Forget it and delete what it got.
    Cancel(String),
}

/// The list on the disk.
fn queue() -> PathBuf {
    crate::paths::data_dir("downloads.json")
}

fn live() -> PathBuf {
    crate::paths::socket(NAME).with_extension("json")
}

fn read(p: &Path) -> Vec<Job> {
    std::fs::read(p).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// The jobs kept on the disk, none of them at work.
fn kept(queue: &Path) -> Vec<Job> {
    let mut v = read(queue);
    v.retain(|j| j.state != State::Done);
    for j in &mut v {
        if j.active() {
            j.state = State::Paused;
        }
        j.speed = 0;
    }
    v
}

pub fn running() -> bool {
    crate::daemon::send(NAME, "ping")
}

/// The download of a family that is not done yet.
pub fn of<'a>(jobs: &'a [Job], family: &str) -> Option<&'a Job> {
    jobs.iter().find(|j| j.state != State::Done && j.id.split('/').next() == Some(family))
}

/// Every download and where it is.
pub fn list() -> Vec<Job> {
    if running() {
        if let Some(v) = std::fs::read(live()).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
            return v;
        }
    }
    kept(&queue())
}

/// Bytes a folder alone holds: a file with a second name elsewhere is not counted.
pub fn used(dir: &Path) -> u64 {
    use std::os::unix::fs::MetadataExt;
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((e.path(), std::fs::symlink_metadata(e.path()).ok()?)))
        .map(|(p, m)| if m.is_dir() { used(&p) } else if m.nlink() == 1 { m.len() } else { 0 })
        .sum()
}

/// Hands the process something to do, starting it when it is not there.
pub fn ask(a: &Ask) -> Result<(), String> {
    let msg = serde_json::to_string(a).map_err(|e| e.to_string())?;
    for _ in 0..2 {
        if crate::daemon::send(NAME, &msg) {
            return Ok(());
        }
        if !crate::daemon::spawn(FLAG) {
            return Err("could not start the download".into());
        }
        for _ in 0..60 {
            if running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    Err("the download did not start".into())
}

#[cfg(feature = "net")]
pub use work::run;

#[cfg(feature = "net")]
mod work {
    use std::fs;
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::super::fetch::{self, Fail, Patience, Step};
    use super::super::unpack;
    use super::*;
    use crate::gguf;

    const GO: u8 = 0;
    const PAUSE: u8 = 1;
    const CANCEL: u8 = 2;
    /// The process stays this long with nothing to do, for the page to see the end.
    const LINGER: Duration = Duration::from_secs(3);

    /// The list, shared by the two threads.
    #[derive(Clone, Default)]
    pub struct Board {
        jobs: Arc<Mutex<Vec<Job>>>,
        order: Arc<AtomicU8>,
    }

    impl Board {
        pub fn new(jobs: Vec<Job>) -> Board {
            Board { jobs: Arc::new(Mutex::new(jobs)), order: Arc::default() }
        }

        pub fn jobs(&self) -> Vec<Job> {
            self.jobs.lock().map(|j| j.clone()).unwrap_or_default()
        }

        fn change(&self, id: &str, f: impl FnOnce(&mut Job)) {
            if let Some(j) = self.jobs.lock().ok().as_mut().and_then(|v| v.iter_mut().find(|j| j.id == id)) {
                f(j);
            }
        }

        pub fn take(&self, a: Ask) {
            let Ok(mut v) = self.jobs.lock() else { return };
            let state = |v: &[Job], id: &str| v.iter().find(|j| j.id == id).map(|j| j.state);
            match a {
                Ask::Add(mut j) => match v.iter_mut().find(|x| x.id == j.id) {
                    Some(x) if x.active() => {}
                    Some(x) => {
                        // What is ready stays ready while the files are the same.
                        for i in &mut j.items {
                            i.ready = x.items.iter().any(|o| o.ready && o.want == i.want);
                        }
                        j.state = State::Queued;
                        *x = *j;
                    }
                    None => {
                        j.state = State::Queued;
                        v.push(*j);
                    }
                },
                Ask::Pause(id) => match state(&v, &id) {
                    Some(State::Running) => self.order.store(PAUSE, Ordering::SeqCst),
                    Some(State::Queued) => {
                        if let Some(j) = v.iter_mut().find(|j| j.id == id) {
                            j.state = State::Paused;
                        }
                    }
                    _ => {}
                },
                Ask::Resume(id) => {
                    if let Some(j) = v.iter_mut().find(|j| j.id == id && matches!(j.state, State::Paused | State::Failed)) {
                        j.state = State::Queued;
                        j.failure = None;
                        j.detail.clear();
                    }
                }
                Ask::Cancel(id) => match state(&v, &id) {
                    Some(State::Running) => self.order.store(CANCEL, Ordering::SeqCst),
                    Some(_) => {
                        if let Some(i) = v.iter().position(|j| j.id == id) {
                            forget(&v.remove(i), &v);
                        }
                    }
                    None => {}
                },
            }
        }

        /// Runs the first job waiting; false when none is.
        pub fn step(&self, patience: Patience) -> bool {
            let job = {
                let Ok(mut v) = self.jobs.lock() else { return false };
                let Some(j) = v.iter_mut().find(|j| j.state == State::Queued) else { return false };
                self.order.store(GO, Ordering::SeqCst);
                j.state = State::Running;
                j.phase = Phase::Download;
                j.clone()
            };
            let mut job = job;
            let end = loop {
                let end = self.work(&job, patience);
                if !matches!(end, Err((Failure::Gone | Failure::Checksum, _))) || !self.instead(&mut job) {
                    break end;
                }
            };
            let order = self.order.swap(GO, Ordering::SeqCst);
            if order == CANCEL {
                if let Ok(mut v) = self.jobs.lock() {
                    if let Some(i) = v.iter().position(|j| j.id == job.id) {
                        forget(&v.remove(i), &v);
                    }
                }
                return true;
            }
            self.change(&job.id, |j| {
                j.speed = 0;
                match end {
                    Ok(()) => j.state = State::Done,
                    Err((Failure::Stopped, _)) => j.state = State::Paused,
                    Err((f, detail)) => {
                        j.state = State::Failed;
                        j.failure = Some(f);
                        j.detail = detail;
                    }
                }
            });
            true
        }

        /// Puts what there is in place of the file that could not be had; false: nothing.
        fn instead(&self, job: &mut Job) -> bool {
            let Some(now) = self.jobs().into_iter().find(|j| j.id == job.id) else { return false };
            *job = now;
            let Some(n) = job.items.iter().position(|i| !i.ready) else { return false };
            let other = std::mem::take(&mut job.items[n].instead);
            if other.is_empty() {
                return false;
            }
            let _ = fs::remove_file(fetch::part_of(&job.items[n].want.to));
            job.items.splice(n..=n, other);
            self.change(&job.id, |j| j.items.clone_from(&job.items));
            true
        }

        fn work(&self, job: &Job, patience: Patience) -> Result<(), Fail> {
            let client = fetch::client()?;
            let stop = || self.order.load(Ordering::SeqCst) != GO;
            // The whole of it must fit, not each file alone.
            let missing: u64 = job.items.iter().filter(|i| !i.ready).map(|i| i.want.size.saturating_sub(fetch::have(&i.want))).sum();
            // A conversion writes its file again.
            let missing = missing + job.items.iter().filter(|i| !i.ready && i.after.converts()).map(|i| i.want.size).sum::<u64>();
            if let Some(i) = job.items.iter().find(|i| !i.ready) {
                fetch::room_for(&i.want.to, missing)?;
            }
            let have = |but: usize, n: u64| -> u64 {
                job.items.iter().enumerate().map(|(k, i)| if k == but { n } else if k < but || i.ready { i.want.size } else { fetch::have(&i.want) }).sum()
            };
            for (n, item) in job.items.iter().enumerate() {
                if item.ready {
                    continue;
                }
                let name = item.want.to.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
                let before = have(n, 0);
                let mut meter = Meter::default();
                let mut tell = |s: Step| {
                    let (phase, got) = match s {
                        Step::Checking(b) => (Phase::Check, b),
                        Step::Got(b) => (Phase::Download, b),
                    };
                    if let Some(speed) = meter.see(phase, got) {
                        self.change(&job.id, |j| {
                            j.phase = phase;
                            j.file = name.clone();
                            if phase == Phase::Download {
                                j.done = before + got;
                            }
                            j.speed = speed;
                        });
                    }
                };
                if !adopt(item, &mut tell, &stop)? {
                    fetch::fetch(&client, &item.want, patience, &mut tell, &stop)?;
                }
                match &item.after {
                    After::Keep => {}
                    After::VaeTile => small_tiles(&item.want.to).map_err(|e| (Failure::Engine, e))?,
                    After::Unpack(p) => {
                        self.change(&job.id, |j| j.phase = Phase::Unpack);
                        install(&item.want.to, p, &stop)?;
                        let _ = fs::remove_file(&item.want.to);
                    }
                    After::Convert(_) | After::Neutrino(_) => {
                        let mut step = |s: &str| {
                            self.change(&job.id, |j| {
                                j.phase = Phase::Convert;
                                j.file = s.into();
                                j.done = before + item.want.size;
                                j.speed = 0;
                            })
                        };
                        let made = match &item.after {
                            After::Neutrino(c) => c.run(&item.want.to, &mut step, &stop),
                            After::Convert(c) => c.run(&item.want.to, &mut step, &stop),
                            _ => Ok(()),
                        };
                        made.map_err(|e| (if stop() { Failure::Stopped } else { Failure::Engine }, e))?;
                    }
                }
                self.change(&job.id, |j| {
                    j.done = before + item.want.size;
                    if let Some(i) = j.items.get_mut(n) {
                        i.ready = true;
                    }
                });
            }
            if job.chat {
                let neutrino = job.id.split('/').next() == Some(crate::neutrino::install::FAMILY);
                let done = if neutrino { crate::neutrino::install::done() } else { crate::strata_install::done() };
                done.map_err(|e| (Failure::Engine, e))?;
            }
            Ok(())
        }
    }

    /// Bytes a second over the last seconds, told four times a second.
    #[derive(Default)]
    struct Meter {
        last: Option<(Instant, u64)>,
        phase: Option<Phase>,
        speed: f64,
    }

    impl Meter {
        fn see(&mut self, phase: Phase, got: u64) -> Option<u64> {
            let now = Instant::now();
            if self.phase != Some(phase) {
                self.phase = Some(phase);
                self.last = Some((now, got));
                self.speed = 0.0;
                return Some(0);
            }
            let (then, had) = self.last?;
            let dt = now.duration_since(then).as_secs_f64();
            if dt < 0.25 {
                return None;
            }
            let v = got.saturating_sub(had) as f64 / dt;
            self.speed = if self.speed == 0.0 { v } else { self.speed * 0.8 + v * 0.2 };
            self.last = Some((now, got));
            Some(if phase == Phase::Download { self.speed as u64 } else { 0 })
        }
    }

    /// Deletes what a job that is given up left behind: a part of a model is
    /// of no use. A file another job wants too stays.
    fn forget(j: &Job, others: &[Job]) {
        for i in j.items.iter().filter(|i| !others.iter().any(|o| o.items.iter().any(|x| x.want.to == i.want.to))) {
            let _ = fs::remove_file(fetch::part_of(&i.want.to));
            match &i.after {
                After::Convert(c) => c.undo(),
                After::Neutrino(c) => c.undo(),
                _ => {}
            }
            if i.after.converts() {
                let _ = fs::remove_file(&i.want.to);
            }
            if i.ready {
                let _ = match &i.after {
                    After::Unpack(p) => fs::remove_dir_all(&p.to),
                    _ => fs::remove_file(&i.want.to),
                };
            }
            if let Some(d) = i.want.to.parent() {
                // Only when it is empty.
                let _ = fs::remove_dir(d);
            }
        }
    }

    /// Takes a copy the computer already has: the same size and the same
    /// SHA-256. Linked, so it takes no room twice.
    fn adopt(item: &Item, tell: &mut dyn FnMut(Step), stop: &dyn Fn() -> bool) -> Result<bool, Fail> {
        let w = &item.want;
        let good = |p: &Path, tell: &mut dyn FnMut(Step)| -> Result<bool, Fail> {
            if !fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == w.size) {
                return Ok(false);
            }
            if fetch::is(p, &w.sha256, tell, stop)? {
                return Ok(true);
            }
            Ok(!item.also.is_empty() && fetch::is(p, &item.also, tell, stop)?)
        };
        if good(&w.to, tell)? {
            return Ok(true);
        }
        for c in &item.copies {
            if *c == w.to || !good(c, tell)? {
                continue;
            }
            if let Some(d) = w.to.parent() {
                let _ = fs::create_dir_all(d);
            }
            let _ = fs::remove_file(&w.to);
            // A file that is changed afterwards must not change the other program's.
            let linked = if item.after == After::VaeTile { fs::copy(c, &w.to).map(|_| ()) } else { fs::hard_link(c, &w.to).or_else(|_| std::os::unix::fs::symlink(c, &w.to)) };
            if linked.is_ok() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    const TILE_KEY: &str = "yue2vae.decode_core_frames";
    const TILE: u32 = 128;

    /// YuE2's decoder works on 1024 frames at a time, which hangs RADV on
    /// 8 GB cards; 128 is faster there and harmless elsewhere (LiteAura's
    /// `download_yue2.py`).
    fn small_tiles(path: &Path) -> Result<(), String> {
        use std::io::{Seek, SeekFrom, Write};
        let (at, now) = gguf::find_u32(path, TILE_KEY).ok_or("the decoder has no tile size")?;
        if now == TILE {
            return Ok(());
        }
        let mut f = fs::OpenOptions::new().write(true).open(path).map_err(|e| e.to_string())?;
        f.seek(SeekFrom::Start(at)).and_then(|_| f.write_all(&TILE.to_le_bytes())).and_then(|_| f.sync_all()).map_err(|e| e.to_string())
    }

    /// Unpacks a program and makes sure it runs. The old one goes only when
    /// the new one works.
    fn install(archive: &Path, p: &Program, stop: &dyn Fn() -> bool) -> Result<(), Fail> {
        let io = |e: std::io::Error| if stop() { (Failure::Stopped, String::new()) } else { (if matches!(e.raw_os_error(), Some(28 | 122)) { Failure::Disk } else { Failure::Engine }, e.to_string()) };
        let (new, old) = (p.to.with_extension("new"), p.to.with_extension("old"));
        let _ = fs::remove_dir_all(&new);
        let f = std::io::BufReader::new(fs::File::open(archive).map_err(io)?);
        unpack::tar(flate2::read::GzDecoder::new(f), &new, &p.inside, &p.leave, stop).map_err(io)?;
        let quiet = std::process::Stdio::null;
        let runs = std::process::Command::new(new.join(&p.exe)).arg("--help").current_dir(&new).stdin(quiet()).stdout(quiet()).stderr(quiet()).status();
        // 1: tts-server's answer to a question for help. A loader that finds no
        // library gives 127, a processor without an instruction a signal.
        if !runs.is_ok_and(|s| matches!(s.code(), Some(0 | 1))) {
            let _ = fs::remove_dir_all(&new);
            return Err((Failure::Engine, format!("{} does not run on this system", p.exe)));
        }
        let _ = fs::remove_dir_all(&old);
        if p.to.exists() {
            fs::rename(&p.to, &old).map_err(io)?;
        }
        fs::rename(&new, &p.to).map_err(io)?;
        let _ = fs::remove_dir_all(&old);
        Ok(())
    }

    fn write(path: &Path, jobs: &[Job]) {
        if let Ok(b) = serde_json::to_vec(jobs) {
            let _ = crate::paths::write_private(path, &b);
        }
    }

    /// The process's main: returns the exit code.
    pub fn run() -> i32 {
        if running() {
            return 0;
        }
        let Some(sock) = crate::daemon::bind(NAME) else { return 1 };
        // SAFETY: a plain system call on this process.
        unsafe {
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
        }
        let queue = queue();
        let board = Board::new(kept(&queue));
        let settings = std::os::unix::net::UnixDatagram::unbound().and_then(|s| s.set_nonblocking(true).map(|_| s));
        let tell = || {
            // Nobody listening, or too busy to: nothing to do about it.
            if let Ok(s) = &settings {
                let _ = s.send_to(CHANGED.as_bytes(), crate::paths::socket(crate::daemon::PROGRAM));
            }
        };
        let hand = board.clone();
        let _ = std::thread::Builder::new().name("download".into()).spawn(move || loop {
            if !hand.step(Patience::default()) {
                std::thread::sleep(Duration::from_millis(200));
            }
        });
        let _ = sock.set_read_timeout(Some(Duration::from_millis(500)));
        let mut buf = vec![0u8; 256 * 1024];
        let mut shown = Vec::new();
        let mut states = Vec::new();
        let mut idle = Instant::now();
        loop {
            if let Ok(n) = sock.recv(&mut buf) {
                if let Ok(a) = serde_json::from_slice(&buf[..n]) {
                    board.take(a);
                }
            }
            let jobs = board.jobs();
            if jobs != shown || !live().exists() {
                write(&live(), &jobs);
                // The disk is written only when something begins or ends.
                let now: Vec<_> = jobs.iter().map(|j| (j.id.clone(), j.state, j.items.iter().filter(|i| i.ready).count())).collect();
                if now != states {
                    keep(&queue, &jobs);
                    states = now;
                }
                shown = jobs;
                tell();
            }
            if shown.iter().any(Job::active) {
                idle = Instant::now();
            } else if idle.elapsed() >= LINGER {
                break;
            }
        }
        // Nobody can write to it any more; what was written in the last
        // moment goes to the next process.
        let _ = fs::remove_file(crate::paths::socket(NAME));
        let _ = fs::remove_file(live());
        tell();
        let _ = sock.set_nonblocking(true);
        while let Ok(n) = sock.recv(&mut buf) {
            if let Ok(a) = serde_json::from_slice::<Ask>(&buf[..n]) {
                let _ = ask(&a);
            }
        }
        0
    }

    /// The list on the disk, without what is done.
    fn keep(queue: &Path, jobs: &[Job]) {
        let left: Vec<Job> = jobs.iter().filter(|j| j.state != State::Done).cloned().collect();
        if left.is_empty() {
            let _ = fs::remove_file(queue);
        } else {
            write(queue, &left);
        }
    }

    #[cfg(test)]
    mod tests {
        use super::super::super::fetch::sha;
        use super::*;
        use crate::testing::Files;

        const FAST: Patience = Patience { tries: 1, wait: Duration::from_millis(5) };

        fn item(s: &Files, path: &str, data: &[u8], to: PathBuf) -> Item {
            Item { want: Want { url: format!("{}{path}", s.url()), sha256: sha(data), size: data.len() as u64, to }, ..Item::default() }
        }

        fn only(b: &Board) -> Job {
            b.jobs().into_iter().next().unwrap()
        }

        #[test]
        fn a_model_in_two_parts_paused_resumed_and_cancelled() {
            let (a, b) = (vec![1u8; 900_000], vec![2u8; 700_000]);
            let s = Files::start(vec![("/a", a.clone()), ("/b", b.clone())]);
            let dir = tempfile::tempdir().unwrap();
            let to = dir.path().join("org--repo");
            let job = Job { id: "m".into(), title: "M".into(), items: vec![item(&s, "/a", &a, to.join("a.gguf")), item(&s, "/b", &b, to.join("b.gguf"))], ..Job::default() };
            let board = Board::default();
            board.take(Ask::Add(Box::new(job.clone())));
            board.take(Ask::Add(Box::new(job.clone())));
            assert_eq!(board.jobs().len(), 1);
            // The second part breaks for good: the first is not asked again.
            s.deny("/b");
            assert!(board.step(FAST) && !board.step(FAST));
            let j = only(&board);
            assert_eq!((j.state, j.failure, j.done), (State::Failed, Some(Failure::Gone), 900_000));
            assert!(j.items[0].ready && !j.items[1].ready);
            let s2 = Files::start(vec![("/b", b.clone())]);
            let mut again = job.clone();
            again.items[1].want.url = format!("{}/b", s2.url());
            board.take(Ask::Add(Box::new(again.clone())));
            assert!(board.step(FAST));
            assert_eq!((only(&board).state, only(&board).fraction()), (State::Done, 1.0));
            assert_eq!(fs::read(to.join("b.gguf")).unwrap(), b);
            assert_eq!(s.ranges().len(), 2);
            // Waiting, paused, resumed, then given up: nothing stays.
            let board = Board::default();
            again.items[0].ready = true;
            fs::remove_file(to.join("b.gguf")).unwrap();
            fs::write(to.join("b.gguf.part"), &b[..1000]).unwrap();
            board.take(Ask::Add(Box::new(again)));
            board.take(Ask::Pause("m".into()));
            assert_eq!(only(&board).state, State::Paused);
            assert!(!board.step(FAST));
            board.take(Ask::Resume("m".into()));
            assert!(only(&board).active());
            board.take(Ask::Cancel("m".into()));
            assert!(board.jobs().is_empty() && !to.exists());
        }

        #[test]
        fn a_file_that_is_gone_or_another_is_replaced() {
            let (a, x, y) = (vec![1u8; 9_000], vec![2u8; 5_000], vec![3u8; 7_000]);
            for gone in [true, false] {
                // Gone, or not the promised bytes.
                let s = Files::start(vec![("/a", vec![9u8; 9_000]), ("/x", x.clone()), ("/y", y.clone())]);
                if gone {
                    s.deny("/a");
                }
                let dir = tempfile::tempdir().unwrap();
                let to = |n: &str| dir.path().join(n);
                let first = Item { instead: vec![item(&s, "/x", &x, to("x")), item(&s, "/y", &y, to("y"))], ..item(&s, "/a", &a, to("a")) };
                let board = Board::default();
                board.take(Ask::Add(Box::new(Job { id: "m".into(), items: vec![first], ..Job::default() })));
                assert!(board.step(FAST));
                let j = only(&board);
                assert_eq!((j.state, j.items.len(), j.total(), j.done), (State::Done, 2, 12_000, 12_000));
                assert!(!to("a").exists() && !fetch::part_of(&to("a")).exists());
                assert_eq!((fs::read(to("x")).unwrap(), fs::read(to("y")).unwrap()), (x.clone(), y.clone()));
            }
            // No connection: the same file is asked again later.
            let dir = tempfile::tempdir().unwrap();
            let s = Files::start(vec![("/x", x.clone())]);
            let mut first = Item { instead: vec![item(&s, "/x", &x, dir.path().join("x"))], ..item(&s, "/a", &a, dir.path().join("a")) };
            first.want.url = "http://127.0.0.1:1/a".into();
            let board = Board::default();
            board.take(Ask::Add(Box::new(Job { id: "m".into(), items: vec![first], ..Job::default() })));
            assert!(board.step(FAST));
            let j = only(&board);
            assert_eq!((j.failure, j.items.len(), j.items[0].instead.len()), (Some(Failure::Network), 1, 1));
        }

        /// Neutrino as Settings installs it, its ready file gone from the network: the real
        /// engine, the real weights, converted. `LITE_NEUTRINO_DATA` and `XDG_CONFIG_HOME` say
        /// where, so that nothing of the user's is touched.
        #[test]
        #[ignore = "downloads up to 5 GB"]
        fn neutrino_without_the_ready_file() {
            use crate::neutrino::{install, Ctx};
            assert!(std::env::var_os("LITE_NEUTRINO_DATA").is_some() && std::env::var_os("XDG_CONFIG_HOME").is_some());
            let mut job = install::job();
            let last = job.items.last_mut().unwrap();
            last.want.url = last.want.url.replace("packed.gguf", "gone.gguf");
            last.copies.clear();
            let board = Board::default();
            board.take(Ask::Add(Box::new(job)));
            assert!(board.step(Patience::default()));
            let j = only(&board);
            assert_eq!((j.state, j.failure, j.detail.as_str()), (State::Done, None, ""));
            let ctx = Ctx::from_env();
            assert!(ctx.engine().is_some() && ctx.model().is_some());
            let left: Vec<_> = fs::read_dir(&ctx.data).unwrap().flatten().map(|e| e.file_name()).collect();
            assert_eq!(left.len(), 2, "{left:?}");
            assert_eq!(crate::config::Config::load().openai_model, crate::neutrino::MODEL_NAME);
        }

        #[test]
        fn a_file_two_downloads_share_stays_for_the_other() {
            let dir = tempfile::tempdir().unwrap();
            let s = Files::start(vec![]);
            let job = |id: &str, files: &[&str]| Job { id: id.into(), items: files.iter().map(|f| Item { ready: true, ..item(&s, "/x", b"x", dir.path().join(f)) }).collect(), ..Job::default() };
            for f in ["one", "two", "shared"] {
                fs::write(dir.path().join(f), "x").unwrap();
            }
            let jobs = [job("q/1", &["one", "shared"]), job("q/2", &["two", "shared"])];
            assert_eq!((of(&jobs, "q").map(|j| j.id.as_str()), of(&jobs, "y")), (Some("q/1"), None));
            let board = Board::new(jobs.into());
            board.take(Ask::Cancel("q/1".into()));
            assert!(!dir.path().join("one").exists() && dir.path().join("shared").exists());
            board.take(Ask::Cancel("q/2".into()));
            assert!(!dir.path().join("two").exists() && !dir.path().join("shared").exists());
        }

        #[test]
        fn a_file_that_is_there_is_linked_not_fetched() {
            let data = vec![5u8; 10_000];
            let s = Files::start(vec![]);
            let dir = tempfile::tempdir().unwrap();
            let (good, bad) = (dir.path().join("Downloads/m.gguf"), dir.path().join("other/m.gguf"));
            for (p, d) in [(&good, data.clone()), (&bad, vec![6u8; 10_000])] {
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, d).unwrap();
            }
            let mut i = item(&s, "/m", &data, dir.path().join("models/m.gguf"));
            i.copies = vec![dir.path().join("none"), bad, good];
            let board = Board::default();
            board.take(Ask::Add(Box::new(Job { id: "m".into(), items: vec![i.clone()], ..Job::default() })));
            assert!(board.step(FAST));
            assert_eq!(only(&board).state, State::Done);
            assert!(s.ranges().is_empty());
            assert_eq!(fs::read(&i.want.to).unwrap(), data);
        }

        #[test]
        fn yue2s_decoder_gets_its_tiles() {
            let was = gguf::fake(&[(TILE_KEY, 1024)], 100);
            let s = Files::start(vec![("/vae", was.clone())]);
            let dir = tempfile::tempdir().unwrap();
            let to = dir.path().join("vae.gguf");
            let mut now = was.clone();
            let mut i = Item { after: After::VaeTile, ..item(&s, "/vae", &was, to.clone()) };
            let board = Board::default();
            board.take(Ask::Add(Box::new(Job { id: "v".into(), items: vec![i.clone()], ..Job::default() })));
            assert!(board.step(FAST));
            assert_eq!(gguf::find_u32(&to, TILE_KEY).unwrap().1, TILE);
            // The changed file is known by its other SHA-256.
            let at = gguf::find_u32(&to, TILE_KEY).unwrap().0 as usize;
            now[at..at + 4].copy_from_slice(&TILE.to_le_bytes());
            i.also = sha(&now);
            assert!(adopt(&i, &mut |_| {}, &|| false).unwrap());
            i.also.clear();
            assert!(!adopt(&i, &mut |_| {}, &|| false).unwrap());
        }

        fn archive(script: &str) -> Vec<u8> {
            let mut t = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
            let mut h = tar::Header::new_gnu();
            h.set_size(script.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            t.append_data(&mut h, "engine/ace-server", script.as_bytes()).unwrap();
            t.into_inner().unwrap().finish().unwrap()
        }

        #[test]
        fn an_engine_is_tried_before_it_takes_its_place() {
            let dir = tempfile::tempdir().unwrap();
            let (good, bad) = (archive("#!/bin/sh\n[ \"$1\" = --help ]\n"), archive("#!/nonexistent/loader\n"));
            let lacks = archive("#!/bin/sh\nexit 127\n");
            let s = Files::start(vec![("/good", good.clone()), ("/bad", bad.clone()), ("/lacks", lacks.clone())]);
            let to = dir.path().join("engine");
            let run = |path: &str, data: &[u8]| {
                let p = Program { to: to.clone(), inside: "engine".into(), leave: Vec::new(), exe: "ace-server".into() };
                let i = Item { after: After::Unpack(p), ..item(&s, path, data, dir.path().join("a.tar.gz")) };
                let board = Board::default();
                board.take(Ask::Add(Box::new(Job { id: "e".into(), items: vec![i], ..Job::default() })));
                board.step(FAST);
                only(&board)
            };
            assert_eq!(run("/good", &good).state, State::Done);
            assert!(to.join("ace-server").is_file() && !dir.path().join("a.tar.gz").exists());
            // Those that do not start here: the one before stays.
            for (path, data) in [("/bad", &bad), ("/lacks", &lacks)] {
                let j = run(path, data);
                assert_eq!((j.state, j.failure), (State::Failed, Some(Failure::Engine)));
            }
            assert!(fs::read_to_string(to.join("ace-server")).unwrap().contains("--help") && !dir.path().join("engine.new").exists());
        }

        /// The process itself: it takes a job, writes where it is, ends.
        #[test]
        fn the_process_comes_and_goes() {
            let data = vec![3u8; 2_000_000];
            let s = Files::start(vec![("/m", data.clone())]);
            let dir = tempfile::tempdir().unwrap();
            let to = dir.path().join("lite/qwen-tts/m.gguf");
            // A download the computer went off in the middle of.
            let mut j = Job { id: "m".into(), state: State::Running, items: vec![item(&s, "/m", &data, to.clone())], ..Job::default() };
            j.done = 500_000;
            fs::create_dir_all(to.parent().unwrap()).unwrap();
            fs::write(fetch::part_of(&to), &data[..500_000]).unwrap();
            fs::write(dir.path().join("lite/downloads.json"), serde_json::to_vec(&[&j]).unwrap()).unwrap();
            assert_eq!(kept(&dir.path().join("lite/downloads.json"))[0].state, State::Paused);
            let rt = dir.path().join("run");
            fs::create_dir_all(rt.join("lite")).unwrap();
            // An open Settings hears of it.
            let settings = std::os::unix::net::UnixDatagram::bind(rt.join("lite/lite-settings.sock")).unwrap();
            settings.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut child = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "downloads::jobs::work::tests::child_main", "--ignored", "--nocapture"])
                .env("LITE_RUN_DAEMON", "1")
                .env("XDG_RUNTIME_DIR", &rt)
                .env("XDG_DATA_HOME", dir.path())
                .spawn()
                .unwrap();
            let sock = rt.join("lite/lite-models.sock");
            let say = std::os::unix::net::UnixDatagram::unbound().unwrap();
            let msg = serde_json::to_vec(&Ask::Resume("m".into())).unwrap();
            let sent = (0..200).any(|_| {
                std::thread::sleep(Duration::from_millis(25));
                say.send_to(&msg, &sock).is_ok()
            });
            assert!(sent);
            assert!(child.wait().unwrap().success());
            assert_eq!(fs::read(&to).unwrap(), data);
            assert_eq!(s.ranges(), [Some(500_000)]);
            let mut buf = [0u8; 64];
            let n = settings.recv(&mut buf).unwrap();
            assert_eq!(&buf[..n], CHANGED.as_bytes());
            // Nothing of it stays.
            assert!(!sock.exists() && !rt.join("lite/lite-models.json").exists() && !dir.path().join("lite/downloads.json").exists());
        }

        #[test]
        #[ignore]
        fn child_main() {
            if std::env::var("LITE_RUN_DAEMON").is_ok() {
                assert_eq!(run(), 0);
            }
        }
    }
}
