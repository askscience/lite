//! Everything slow, on one thread: finding the package service, building or
//! loading the catalogue index, fetching Lite's catalogue (at most every six
//! hours), asking what is installed and what can be updated, and running
//! installs, removals and updates with their progress. The thread waits on
//! its channel when there is nothing to do (no polling); the window learns
//! of each result through a byte on a socket it polls.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_store_core::appstream::Lang;
use lite_store_core::backend::{self, Backend, Kind, OpError, Package, Progress, Update};
use lite_store_core::index::{BuildStats, Index};
use lite_store_core::tiers::Machine;
use lite_store_core::{fetch, repo};

/// How often Lite's catalogue is fetched again.
const LITE_MAX_AGE: Duration = Duration::from_secs(6 * 3600);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpKind {
    Install,
    Remove,
    Update,
    Refresh,
}

pub enum Cmd {
    /// A plain package search (no AppStream data on this system).
    Search(String),
    /// Size and version of one package.
    Details(String),
    Op(OpKind, Vec<String>),
    /// Adds Lite's repository (pkexec and the helper).
    AddRepo,
    /// Asks again what is installed and what can be updated.
    Reload,
}

pub enum Event {
    Backend { kind: Kind, describe: String, system_wide: bool },
    Machine(Machine),
    Index(Arc<Index>, BuildStats),
    Installed(HashMap<String, String>),
    Updates(Vec<Update>),
    Found(String, Vec<Package>),
    Details(String, Option<Package>),
    Progress(Progress),
    Done(OpKind, Vec<String>, Result<(), OpError>),
    Repo(Result<bool, String>),
    /// Whether Lite's repository is set up (`None`: this system cannot have it).
    RepoState(Option<bool>),
}

pub struct Worker {
    tx: Sender<Cmd>,
    rx: Receiver<Event>,
    wake: UnixStream,
    pub cancel: Arc<AtomicBool>,
}

/// The folder the system's catalogue files are looked up under:
/// `LITE_STORE_ROOT` (tests, screenshots), else `/`.
pub fn root() -> PathBuf {
    PathBuf::from(std::env::var("LITE_STORE_ROOT").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/".into()))
}

/// The user's locale for the catalogue's texts: the language chosen in
/// Settings, else the system's.
pub fn lang() -> Lang {
    if let Some(l) = lite_ui::i18n::chosen_language().filter(|_| std::env::var_os("LITE_LANG").is_none()) {
        return Lang::new(&l);
    }
    let l = ["LITE_LANG", "LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|v| std::env::var(v).ok().filter(|s| !s.is_empty() && s != "C" && s != "POSIX")).unwrap_or_else(|| "en".into());
    Lang::new(&l)
}

impl Worker {
    pub fn start() -> Option<Worker> {
        let (wake, tell) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let (tx, crx) = channel();
        let (etx, rx) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let c2 = cancel.clone();
        std::thread::Builder::new().name("store".into()).spawn(move || run(crx, Out { tx: etx, tell }, c2)).ok()?;
        Some(Worker { tx, rx, wake, cancel })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    pub fn send(&self, c: Cmd) {
        if matches!(c, Cmd::Op(..)) {
            self.cancel.store(false, Ordering::Relaxed);
        }
        let _ = self.tx.send(c);
    }

    pub fn events(&mut self) -> Vec<Event> {
        let mut buf = [0u8; 256];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        let mut v = Vec::new();
        while let Ok(e) = self.rx.try_recv() {
            v.push(e);
        }
        v
    }
}

struct Out {
    tx: Sender<Event>,
    tell: UnixStream,
}

impl Out {
    fn send(&mut self, e: Event) {
        let _ = self.tx.send(e);
        let _ = self.tell.write_all(b"1");
    }
}

fn open_index(root: &std::path::Path, lang: &Lang, out: &mut Out) -> u64 {
    let sources = lite_store_core::all_sources(root);
    let dir = lite_store_core::cache_dir();
    let (ix, stats) = Index::open(&sources, root, &dir, lang);
    let fp = ix.fingerprint;
    eprintln!("lite-store: index of {} apps from {} catalogues: {} in {} ms", stats.components, stats.sources, if stats.rebuilt { "built" } else { "loaded" }, stats.millis);
    out.send(Event::Index(Arc::new(ix), stats));
    fp
}

fn state(b: &mut dyn Backend, out: &mut Out) {
    match b.installed() {
        Ok(m) => out.send(Event::Installed(m)),
        Err(e) => eprintln!("lite-store: installed packages: {e}"),
    }
    match b.updates() {
        Ok(u) => {
            // The notification never says more than the list does.
            crate::check::reconcile(&u, false);
            out.send(Event::Updates(u));
        }
        Err(e) => eprintln!("lite-store: updates: {e}"),
    }
}

fn repo_state(root: &std::path::Path, b: &dyn Backend) -> Option<bool> {
    (b.system_wide() && repo::supported(root)).then(|| repo::configured(root))
}

fn run(rx: Receiver<Cmd>, mut out: Out, cancel: Arc<AtomicBool>) {
    let root = root();
    let lang = lang();
    let t = Instant::now();
    // The index first: what the window shows does not wait for D-Bus.
    let mut fp = open_index(&root, &lang, &mut out);
    let mut b = backend::detect();
    eprintln!("lite-store: backend {} ({}) in {} ms", b.kind().name(), b.describe(), t.elapsed().as_millis());
    out.send(Event::Backend { kind: b.kind(), describe: b.describe(), system_wide: b.system_wide() });
    out.send(Event::RepoState(repo_state(&root, b.as_ref())));
    state(b.as_mut(), &mut out);
    out.send(Event::Machine(Machine::probe()));
    // Lite's catalogue, when the cached copy is old; the index is rebuilt
    // only when it changed.
    let url = lite_store_core::lite_catalog_url();
    let dest = lite_store_core::lite_catalog_path();
    if let Some(dir) = dest.parent() {
        match fetch::cached(dir, &url, 8 << 20, Some(LITE_MAX_AGE)) {
            // The download stays where `cached` keeps it (its age is the
            // freshness); the indexed copy changes only with its content.
            Ok(p) if p != dest => {
                if let Ok(new) = std::fs::read(&p) {
                    if std::fs::read(&dest).ok().as_deref() != Some(&new[..]) {
                        let tmp = dest.with_extension("part");
                        if std::fs::write(&tmp, &new).is_ok() {
                            let _ = std::fs::rename(&tmp, &dest);
                        }
                    }
                }
            }
            Ok(_) => {}
            Err(e) => eprintln!("lite-store: Lite's catalogue: {e}"),
        }
    }
    let sources = lite_store_core::all_sources(&root);
    if lite_store_core::sources::fingerprint(&sources, &[]) ^ (lite_store_core::index::VERSION as u64) != fp {
        fp = open_index(&root, &lang, &mut out);
    }
    let _ = fp;
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Search(q) => {
                let r = b.search(&q).unwrap_or_default();
                out.send(Event::Found(q, r));
            }
            Cmd::Details(name) => {
                let r = b.details(std::slice::from_ref(&name)).ok().and_then(|v| v.into_iter().find(|p| p.name == name));
                out.send(Event::Details(name, r));
            }
            Cmd::Op(kind, names) => {
                let (tx, tell) = (out.tx.clone(), out.tell.try_clone().ok());
                let cancel = cancel.clone();
                let mut last = Instant::now() - Duration::from_secs(1);
                let mut sent: Option<Progress> = None;
                let mut progress = move |p: &Progress| -> bool {
                    // At most ten updates a second reach the window, and
                    // only changes (the backend also asks once a second
                    // while it waits, to see a cancel).
                    if sent.as_ref() != Some(p) && (last.elapsed() >= Duration::from_millis(100) || p.percent == Some(100)) {
                        last = Instant::now();
                        sent = Some(p.clone());
                        let _ = tx.send(Event::Progress(p.clone()));
                        if let Some(t) = tell.as_ref() {
                            let _ = (&*t).write_all(b"1");
                        }
                    }
                    !cancel.load(Ordering::Relaxed)
                };
                let r = match kind {
                    OpKind::Install => b.install(&names, &mut progress),
                    OpKind::Remove => b.remove(&names, &mut progress),
                    OpKind::Update => b.update(&names, &mut progress),
                    OpKind::Refresh => b.refresh(&mut progress),
                };
                out.send(Event::Done(kind, names, r));
                state(b.as_mut(), &mut out);
            }
            Cmd::AddRepo => {
                let r = repo::add();
                if r == Ok(true) {
                    let _ = b.refresh(&mut |_| true);
                    // The keyring package keeps the key current from then on.
                    let _ = b.install(&["lite-archive-keyring".to_string()], &mut |_| true);
                }
                out.send(Event::Repo(r));
                out.send(Event::RepoState(repo_state(&root, b.as_ref())));
                state(b.as_mut(), &mut out);
            }
            Cmd::Reload => state(b.as_mut(), &mut out),
        }
    }
}
