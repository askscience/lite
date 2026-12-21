//! The library's indexer: one background thread with its own database
//! connection that keeps the index in step with the folders.
//!
//! It scans once at start (incremental: only new or changed files are read)
//! and again after a change: every folder of the library is watched with
//! inotify, and a quiet spell of two seconds after the last event starts an
//! incremental scan. While idle it sleeps in `poll` on the watch and its
//! command socket: no timer, no polling.
//!
//! It runs at the lowest CPU priority (nice 19) and idle I/O priority, and
//! paces itself: after every batch of 32 files read it sleeps as long as the
//! batch took, so a first scan of thousands of photos takes at most half of
//! one of the netbook's cores, and none the user wants. Thumbnails are not
//! made here: the grid asks for the ones it shows.
//!
//! With "Name places online" on, the places of new geotagged photos are
//! named through OpenStreetMap's Nominatim (curl or wget, one request every
//! 1.1 s, as its usage policy asks).

use std::collections::HashMap;
use std::ffi::CString;
use std::io::{Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::time::{Duration, Instant};

use lite_compat::Db;
use lite_photos_core::library::{self, ScanStatus};
use lite_photos_core::{ops, places};
use serde_json::Value as Json;

use crate::USER;

const QUIET: Duration = Duration::from_secs(2);
const MASK: u32 = libc::IN_CREATE | libc::IN_DELETE | libc::IN_MOVED_FROM | libc::IN_MOVED_TO | libc::IN_CLOSE_WRITE | libc::IN_DELETE_SELF;
/// Folders watched at most (inotify watches cost kernel memory).
const MAX_WATCHES: usize = 4000;

pub enum Cmd {
    /// Scan now (`true`: read every file again).
    Scan(bool),
    /// The folders changed: watch them again, then scan.
    Roots,
    /// Name the places now (the setting was turned on).
    Places,
}

pub enum Event {
    Progress(ScanStatus),
    /// A scan finished: whether anything changed.
    Done { changed: bool, error: Option<String> },
    /// Naming places (true) or done (false).
    Naming(bool),
}

pub struct Indexer {
    tx: Sender<Cmd>,
    poke: UnixStream,
    rx: Receiver<Event>,
    wake: UnixStream,
}

impl Indexer {
    pub fn start(db_path: PathBuf, home: PathBuf) -> Option<Indexer> {
        let (wake, wake_tx) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let (poke, poke_rx) = UnixStream::pair().ok()?;
        poke_rx.set_nonblocking(true).ok()?;
        let (tx, cmd_rx) = channel();
        let (ev_tx, rx) = channel();
        std::thread::Builder::new()
            .name("indexer".into())
            .spawn(move || {
                low_priority();
                let Ok(db) = Db::open_file(&db_path) else { return };
                let mut w = Worker { db, home, cmds: cmd_rx, poke: poke_rx, events: ev_tx, wake: wake_tx, watch: Watch::new(), due: None, full: false };
                w.run();
            })
            .ok()?;
        Some(Indexer { tx, poke, rx, wake })
    }

    pub fn send(&mut self, c: Cmd) {
        if self.tx.send(c).is_ok() {
            let _ = self.poke.write(&[1]);
        }
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    pub fn take(&mut self) -> Vec<Event> {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        self.rx.try_iter().collect()
    }
}

/// nice 19 and the idle I/O class for this thread.
fn low_priority() {
    // SAFETY: plain syscalls on this thread's own id.
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 19);
        // ioprio_set(IOPRIO_WHO_PROCESS, tid, IOPRIO_CLASS_IDLE << 13)
        libc::syscall(libc::SYS_ioprio_set, 1, tid, 3 << 13);
    }
}

struct Worker {
    db: Db,
    home: PathBuf,
    cmds: Receiver<Cmd>,
    poke: UnixStream,
    events: Sender<Event>,
    wake: UnixStream,
    watch: Option<Watch>,
    /// A scan to run once things are quiet.
    due: Option<Instant>,
    full: bool,
}

impl Worker {
    fn emit(&mut self, e: Event) {
        if self.events.send(e).is_ok() {
            let _ = self.wake.write(&[1]);
        }
    }

    fn run(&mut self) {
        let _ = ops::prune_trash(&self.db, USER, &self.home);
        self.rewatch();
        self.scan(false);
        loop {
            let timeout = match self.due {
                Some(t) => t.saturating_duration_since(Instant::now()).as_millis() as i32,
                None => -1,
            };
            let mut fds = vec![libc::pollfd { fd: self.poke.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
            if let Some(w) = &self.watch {
                fds.push(libc::pollfd { fd: w.fd.as_raw_fd(), events: libc::POLLIN, revents: 0 });
            }
            // SAFETY: an array of pollfds we own.
            let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, timeout) };
            if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                return;
            }
            if fds[0].revents != 0 {
                let mut buf = [0u8; 64];
                match self.poke.read(&mut buf) {
                    Ok(0) => return,
                    Err(e) if e.kind() != std::io::ErrorKind::WouldBlock => return,
                    _ => {}
                }
                loop {
                    match self.cmds.try_recv() {
                        Ok(Cmd::Scan(full)) => {
                            self.full |= full;
                            self.due = Some(Instant::now());
                        }
                        Ok(Cmd::Roots) => {
                            self.rewatch();
                            self.due = Some(Instant::now());
                        }
                        Ok(Cmd::Places) => self.name_places(),
                        Err(std::sync::mpsc::TryRecvError::Empty) => break,
                        Err(_) => return,
                    }
                }
            }
            if fds.get(1).is_some_and(|f| f.revents != 0) {
                let new_dirs = self.watch.as_mut().map(|w| w.read()).unwrap_or_default();
                if let Some(dirs) = new_dirs {
                    if let Some(w) = &mut self.watch {
                        for d in dirs {
                            w.add_tree(&d);
                        }
                    }
                    self.due = Some(Instant::now() + QUIET);
                }
            }
            if self.due.is_some_and(|t| Instant::now() >= t) {
                self.due = None;
                let full = std::mem::take(&mut self.full);
                self.scan(full);
            }
        }
    }

    fn rewatch(&mut self) {
        let roots = library::roots(&self.db, USER, &self.home);
        self.watch = Watch::new();
        if let Some(w) = &mut self.watch {
            for r in &roots {
                w.add_tree(r);
            }
        }
    }

    fn scan(&mut self, full: bool) {
        if !library::begin_scan(USER) {
            return;
        }
        let events = self.events.clone();
        let mut wake = self.wake.try_clone().ok();
        let mut last = Instant::now();
        let mut pace = |s: &ScanStatus| {
            let took = last.elapsed();
            if events.send(Event::Progress(s.clone())).is_ok() {
                if let Some(w) = &mut wake {
                    let _ = w.write(&[1]);
                }
            }
            // Half of one core at most.
            std::thread::sleep(took.clamp(Duration::from_millis(10), Duration::from_millis(400)));
            last = Instant::now();
        };
        let res = library::scan_paced(&self.db, USER, &self.home, full, &mut pace);
        let (changed, error) = match res {
            Ok(r) => (r.added + r.updated + r.removed + r.offline > 0, None),
            Err(e) => (false, Some(e.to_string())),
        };
        self.emit(Event::Done { changed, error });
        if library::online_places(&self.db, USER) {
            self.name_places();
        }
    }

    fn name_places(&mut self) {
        if !library::online_places(&self.db, USER) || places::pending_count(&self.db) == 0 || fetcher().is_none() {
            return;
        }
        self.emit(Event::Naming(true));
        let mut fetch = |url: &str| fetch_json(url);
        let mut wait = |d: Duration| std::thread::sleep(d);
        let n = places::fill(&self.db, 200, &mut fetch, &mut wait);
        self.emit(Event::Naming(false));
        if n > 0 {
            self.emit(Event::Done { changed: true, error: None });
        }
    }
}

/// curl or wget, whichever is installed.
pub fn fetcher() -> Option<&'static str> {
    static FOUND: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| {
        ["curl", "wget"].into_iter().find(|b| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(b).is_file())))
    })
}

/// GETs `url` as JSON through curl or wget (Nominatim asks for a real User-Agent).
pub fn fetch_json(url: &str) -> Option<Json> {
    let bin = fetcher()?;
    let mut cmd = std::process::Command::new(bin);
    if bin == "curl" {
        cmd.args(["-fsSL", "-m", "15", "-A", places::USER_AGENT, url]);
    } else {
        cmd.args(["-q", "-O", "-", "-T", "15", "-U", places::USER_AGENT, url]);
    }
    let out = cmd.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    if !out.status.success() {
        return None;
    }
    serde_json::from_slice(&out.stdout).ok()
}

/// inotify on every folder under the library's roots.
struct Watch {
    fd: OwnedFd,
    dirs: HashMap<i32, PathBuf>,
}

impl Watch {
    fn new() -> Option<Watch> {
        // SAFETY: plain syscall; the result is checked.
        let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if raw < 0 {
            return None;
        }
        // SAFETY: a fresh descriptor we own.
        Some(Watch { fd: unsafe { OwnedFd::from_raw_fd(raw) }, dirs: HashMap::new() })
    }

    fn add(&mut self, dir: &Path) {
        if self.dirs.len() >= MAX_WATCHES {
            return;
        }
        let Ok(c) = CString::new(dir.as_os_str().as_bytes()) else { return };
        // SAFETY: a valid C string and our descriptor.
        let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), c.as_ptr(), MASK | libc::IN_ONLYDIR) };
        if wd >= 0 {
            self.dirs.insert(wd, dir.to_path_buf());
        }
    }

    /// `dir` and the folders under it (hidden ones and the app's own trash left out).
    fn add_tree(&mut self, dir: &Path) {
        let mut stack = vec![dir.to_path_buf()];
        while let Some(d) = stack.pop() {
            self.add(&d);
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let name = e.file_name();
                if name.as_bytes().first() == Some(&b'.') {
                    continue;
                }
                if e.file_type().is_ok_and(|t| t.is_dir()) {
                    stack.push(e.path());
                }
            }
        }
    }

    /// Reads the pending events: `Some(new folders)` when something
    /// relevant changed.
    fn read(&mut self) -> Option<Vec<PathBuf>> {
        let mut buf = [0u8; 4096];
        let mut any = false;
        let mut new_dirs = Vec::new();
        loop {
            // SAFETY: reading into a buffer we own.
            let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
            if n <= 0 {
                break;
            }
            let head = std::mem::size_of::<libc::inotify_event>();
            let mut i = 0usize;
            while i + head <= n as usize {
                // SAFETY: the kernel wrote whole events; read_unaligned copes with the byte buffer.
                let ev: libc::inotify_event = unsafe { std::ptr::read_unaligned(buf.as_ptr().add(i).cast()) };
                let name = &buf[i + head..(i + head + ev.len as usize).min(n as usize)];
                let name = name.split(|b| *b == 0).next().unwrap_or(&[]);
                if !name.starts_with(b".") {
                    any = true;
                    if ev.mask & libc::IN_ISDIR != 0 && ev.mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0 {
                        if let Some(parent) = self.dirs.get(&ev.wd) {
                            new_dirs.push(parent.join(std::ffi::OsStr::from_bytes(name)));
                        }
                    }
                }
                if ev.mask & libc::IN_IGNORED != 0 {
                    self.dirs.remove(&ev.wd);
                }
                i += head + ev.len as usize;
            }
        }
        any.then_some(new_dirs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watch_sees_new_files_and_folders() {
        let dir = std::env::temp_dir().join(format!("lite-photos-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a")).unwrap();
        let mut w = Watch::new().unwrap();
        w.add_tree(&dir);
        assert_eq!(w.dirs.len(), 2);
        assert_eq!(w.read(), None);
        std::fs::write(dir.join("a/x.jpg"), b"1").unwrap();
        assert_eq!(w.read(), Some(Vec::new()));
        std::fs::create_dir(dir.join("b")).unwrap();
        assert_eq!(w.read(), Some(vec![dir.join("b")]));
        std::fs::write(dir.join(".hidden"), b"1").unwrap();
        assert_eq!(w.read(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
