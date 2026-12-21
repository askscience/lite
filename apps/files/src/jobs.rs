//! The window's slow work, on one worker thread: pasting (copy or move),
//! trashing, deleting, restoring, emptying the Trash, archives, the search,
//! Recent, the drive list with mount and eject, and a folder's size for
//! Properties. The window sends a [`Job`] and goes on; the [`Out`] comes back
//! through a channel and a byte on a socket the window polls.
//!
//! [`run`] is the work itself, a plain function: the tests call it directly.

use std::io::{Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

use lite_files_core::actions::{self, block_on};
use lite_files_core::{fs_util, volumes};
use serde_json::Value;

#[derive(Debug)]
pub enum Job {
    /// Copy (`moving` false) or move each (from, to).
    Paste { plan: Vec<(PathBuf, PathBuf)>, moving: bool },
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    /// Names inside the Trash.
    Restore(Vec<String>),
    EmptyTrash,
    Compress { paths: Vec<String>, name: String, format: String, to: String },
    Extract(String),
    /// The contents of an archive for the quick look (`gen` of the look).
    Archive { rel: String, gen: u64 },
    Search { query: String, gen: u64 },
    Recent { gen: u64 },
    Volumes,
    Mount(String),
    Eject(String),
    /// A folder's size, for Properties.
    Size { path: PathBuf, gen: u64 },
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Kind {
    Paste,
    Move,
    Trash,
    Delete,
    Restore,
    EmptyTrash,
    Compress,
    Extract,
    Mount,
    Eject,
}

#[derive(Debug)]
pub enum Out {
    /// A change was made: how many items it touched, the first error, and
    /// what to select after (an archive made, a folder extracted, the copies).
    Done { kind: Kind, ok: usize, err: Option<String>, reveal: Vec<String>, id: String },
    Archive { gen: u64, data: Result<Value, String> },
    Search { gen: u64, found: Vec<Value> },
    Recent { gen: u64, found: Vec<Value> },
    Volumes(volumes::VolumeList),
    Size { gen: u64, bytes: u64, files: u64, dirs: u64 },
}

pub struct Jobs {
    tx: Sender<Job>,
    rx: Receiver<Out>,
    wake: UnixStream,
    /// Jobs sent and not answered.
    pub running: usize,
}

impl Jobs {
    pub fn start(home: PathBuf) -> Option<Jobs> {
        let (wake, mut wake_tx) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let (tx, jrx) = channel::<Job>();
        let (otx, rx) = channel::<Out>();
        std::thread::Builder::new()
            .name("files-jobs".into())
            .spawn(move || {
                while let Ok(job) = jrx.recv() {
                    if otx.send(run(&home, job)).is_err() {
                        return;
                    }
                    let _ = wake_tx.write(&[1]);
                }
            })
            .ok()?;
        Some(Jobs { tx, rx, wake, running: 0 })
    }

    pub fn fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    pub fn send(&mut self, job: Job) {
        if self.tx.send(job).is_ok() {
            self.running += 1;
        }
    }

    /// What came back since the last call.
    pub fn take(&mut self) -> Vec<Out> {
        let mut buf = [0u8; 64];
        while matches!(self.wake.read(&mut buf), Ok(n) if n > 0) {}
        let out: Vec<Out> = self.rx.try_iter().collect();
        self.running = self.running.saturating_sub(out.len());
        out
    }
}

fn err_text(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Runs one job to its end.
pub fn run(home: &Path, job: Job) -> Out {
    let done = |kind, ok, err: Option<String>, reveal: Vec<String>| Out::Done { kind, ok, err, reveal, id: String::new() };
    match job {
        Job::Paste { plan, moving } => {
            let (mut ok, mut err, mut reveal) = (0, None, Vec::new());
            for (from, to) in plan {
                let r = if moving { block_on(fs_util::move_entry(&from, &to)) } else { block_on(fs_util::copy_entry(&from, &to)) };
                match r {
                    Ok(()) => {
                        ok += 1;
                        reveal.push(fs_util::rel_display(home, &to));
                    }
                    Err(e) => {
                        err.get_or_insert(err_text(e));
                    }
                }
            }
            done(if moving { Kind::Move } else { Kind::Paste }, ok, err, reveal)
        }
        Job::Trash(paths) => {
            let (mut ok, mut err) = (0, None);
            for p in paths {
                match block_on(fs_util::move_to_trash(home, &p)) {
                    Ok(_) => ok += 1,
                    Err(e) => {
                        err.get_or_insert(err_text(e));
                    }
                }
            }
            done(Kind::Trash, ok, err, Vec::new())
        }
        Job::Delete(paths) => {
            let (mut ok, mut err) = (0, None);
            for p in paths {
                match block_on(fs_util::delete_permanent(&p)) {
                    Ok(()) => ok += 1,
                    Err(e) => {
                        err.get_or_insert(err_text(e));
                    }
                }
            }
            done(Kind::Delete, ok, err, Vec::new())
        }
        Job::Restore(names) => {
            let (mut ok, mut err, mut reveal) = (0, None, Vec::new());
            for n in names {
                match block_on(fs_util::restore_from_trash(home, &n)) {
                    Ok(rel) => {
                        ok += 1;
                        reveal.push(rel);
                    }
                    Err(e) => {
                        err.get_or_insert(err_text(e));
                    }
                }
            }
            done(Kind::Restore, ok, err, reveal)
        }
        Job::EmptyTrash => match block_on(fs_util::empty_trash(home)) {
            Ok(()) => done(Kind::EmptyTrash, 1, None, Vec::new()),
            Err(e) => done(Kind::EmptyTrash, 0, Some(err_text(e)), Vec::new()),
        },
        Job::Compress { paths, name, format, to } => match block_on(actions::compress_paths(home, &paths, Some(&name), Some(&format), Some(&to))) {
            Ok(v) => done(Kind::Compress, 1, None, v["path"].as_str().map(|s| vec![s.to_string()]).unwrap_or_default()),
            Err(e) => done(Kind::Compress, 0, Some(err_text(e)), Vec::new()),
        },
        Job::Extract(rel) => match block_on(actions::extract_archive(home, &rel, None)) {
            Ok(v) => done(Kind::Extract, 1, None, v["path"].as_str().map(|s| vec![s.to_string()]).unwrap_or_default()),
            Err(e) => done(Kind::Extract, 0, Some(err_text(e)), Vec::new()),
        },
        Job::Archive { rel, gen } => Out::Archive { gen, data: block_on(actions::list_archive(home, &rel)).map_err(err_text) },
        Job::Search { query, gen } => Out::Search { gen, found: block_on(fs_util::search(home, home, &query, 200)).unwrap_or_default() },
        Job::Recent { gen } => Out::Recent { gen, found: block_on(fs_util::recent(home, 60)).unwrap_or_default() },
        Job::Volumes => Out::Volumes(block_on(volumes::list())),
        Job::Mount(id) => match block_on(volumes::mount(&id)) {
            Ok(_) => Out::Done { kind: Kind::Mount, ok: 1, err: None, reveal: Vec::new(), id },
            Err(e) => Out::Done { kind: Kind::Mount, ok: 0, err: Some(e), reveal: Vec::new(), id },
        },
        Job::Eject(id) => match block_on(volumes::eject(&id)) {
            Ok(()) => Out::Done { kind: Kind::Eject, ok: 1, err: None, reveal: Vec::new(), id },
            Err(e) => Out::Done { kind: Kind::Eject, ok: 0, err: Some(e), reveal: Vec::new(), id },
        },
        Job::Size { path, gen } => {
            let (bytes, files, dirs) = tree_size(&path);
            Out::Size { gen, bytes, files, dirs }
        }
    }
}

/// Bytes, files and folders under `dir` (links not followed; bounded).
pub fn tree_size(dir: &Path) -> (u64, u64, u64) {
    let (mut bytes, mut files, mut dirs) = (0u64, 0u64, 0u64);
    let mut stack = vec![dir.to_path_buf()];
    let mut seen = 0usize;
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > 500_000 {
                return (bytes, files, dirs);
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                dirs += 1;
                stack.push(e.path());
            } else {
                files += 1;
                if let Ok(m) = e.metadata() {
                    bytes += m.len();
                }
            }
        }
    }
    (bytes, files, dirs)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_home(tag: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("lite-files-jobs-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(home.join("Documents/Sub")).unwrap();
        std::fs::write(home.join("Documents/a.txt"), b"alpha").unwrap();
        std::fs::write(home.join("Documents/Sub/b.txt"), b"beta!").unwrap();
        home
    }

    #[test]
    fn paste_trash_restore_delete() {
        let home = temp_home("ops");
        let docs = home.join("Documents");
        // Copy a file and a folder into Pictures.
        std::fs::create_dir_all(home.join("Pictures")).unwrap();
        let plan = vec![(docs.join("a.txt"), home.join("Pictures/a.txt")), (docs.join("Sub"), home.join("Pictures/Sub"))];
        match run(&home, Job::Paste { plan, moving: false }) {
            Out::Done { kind: Kind::Paste, ok: 2, err: None, reveal, .. } => assert_eq!(reveal, ["Pictures/a.txt", "Pictures/Sub"]),
            o => panic!("{o:?}"),
        }
        assert_eq!(std::fs::read(home.join("Pictures/Sub/b.txt")).unwrap(), b"beta!");
        assert!(docs.join("a.txt").exists());
        // Move it back under another name.
        let plan = vec![(home.join("Pictures/a.txt"), docs.join("a2.txt"))];
        assert!(matches!(run(&home, Job::Paste { plan, moving: true }), Out::Done { kind: Kind::Move, ok: 1, .. }));
        assert!(!home.join("Pictures/a.txt").exists() && docs.join("a2.txt").exists());
        // Trash, restore (to the home root), delete for good.
        assert!(matches!(run(&home, Job::Trash(vec![docs.join("a2.txt")])), Out::Done { kind: Kind::Trash, ok: 1, .. }));
        assert!(home.join(".Trash/a2.txt").exists());
        match run(&home, Job::Restore(vec!["a2.txt".into()])) {
            Out::Done { kind: Kind::Restore, ok: 1, reveal, .. } => assert_eq!(reveal, ["a2.txt"]),
            o => panic!("{o:?}"),
        }
        assert!(matches!(run(&home, Job::Delete(vec![home.join("a2.txt")])), Out::Done { kind: Kind::Delete, ok: 1, .. }));
        assert!(!home.join("a2.txt").exists());
        run(&home, Job::Trash(vec![home.join("Pictures/Sub")]));
        assert!(matches!(run(&home, Job::EmptyTrash), Out::Done { kind: Kind::EmptyTrash, ok: 1, .. }));
        assert_eq!(std::fs::read_dir(home.join(".Trash")).unwrap().count(), 0);
        // An error is reported, not hidden.
        match run(&home, Job::Trash(vec![home.join("missing")])) {
            Out::Done { ok: 0, err: Some(_), .. } => {}
            o => panic!("{o:?}"),
        }
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn archives_search_and_sizes() {
        let home = temp_home("arch");
        let out = run(&home, Job::Compress { paths: vec!["Documents/Sub".into()], name: "Pack".into(), format: "zip".into(), to: "Documents".into() });
        let Out::Done { kind: Kind::Compress, ok: 1, reveal, .. } = out else { panic!("{out:?}") };
        assert_eq!(reveal, ["Documents/Pack.zip"]);
        let Out::Archive { data: Ok(v), .. } = run(&home, Job::Archive { rel: "Documents/Pack.zip".into(), gen: 3 }) else { panic!() };
        assert_eq!(v["format"], "zip");
        let Out::Done { kind: Kind::Extract, ok: 1, reveal, .. } = run(&home, Job::Extract("Documents/Pack.zip".into())) else { panic!() };
        assert_eq!(reveal.len(), 1);
        assert!(home.join(&reveal[0]).join("Sub/b.txt").exists() || home.join(&reveal[0]).join("b.txt").exists());
        let Out::Search { gen: 9, found } = run(&home, Job::Search { query: "b.tx".into(), gen: 9 }) else { panic!() };
        assert!(found.iter().any(|v| v["path"] == "Documents/Sub/b.txt"));
        let Out::Recent { found, .. } = run(&home, Job::Recent { gen: 1 }) else { panic!() };
        assert!(found.iter().any(|v| v["name"] == "a.txt"));
        assert_eq!(tree_size(&home.join("Documents/Sub")), (5, 1, 0));
        let _ = std::fs::remove_dir_all(&home);
    }
}
