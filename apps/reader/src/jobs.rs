//! The library worker: scanning the book folders, importing files, indexing
//! a file opened from outside, saving the reading position. One thread with
//! its own connection to the store, so the window never waits on the disk.

use std::path::{Path, PathBuf};

use lite_compat::Db;
use lite_reader_core::book::Format;
use lite_reader_core::store::{self, BookRow, Position};
use lite_reader_core::{library, paths};

use crate::data::{self, USER};
use crate::worker::{Reply, Worker};

pub enum Job {
    /// Look for new books (`force`: even when a scan ran lately).
    Scan { force: bool },
    /// Copy the files into the books folder and add them.
    Import(Vec<PathBuf>),
    /// Add a file where it is and open it.
    OpenPath(PathBuf),
    /// Index a book again (a PDF just reflowed).
    Refresh(PathBuf),
    Save { id: String, pos: Position },
}

pub enum Answer {
    Scanned(Result<library::ScanReport, String>),
    /// One imported file: its name and the result.
    Imported { name: String, result: Result<BookRow, String>, last: bool, open: bool },
    Opened(Result<BookRow, String>),
    Refreshed(Result<BookRow, String>),
    Saved { id: String, finished: bool },
}

pub type Jobs = Worker<Job, Answer>;

pub fn spawn() -> Jobs {
    Worker::spawn("reader-library", || data::open_db().ok(), work)
}

fn import_one(db: &Db, path: &Path) -> Result<BookRow, String> {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "book.epub".into());
    let name = paths::safe_name(&name);
    if Format::from_path(Path::new(&name)).is_none() {
        return Err("the reader opens EPUB, PDF, TXT, MD and CBZ files".into());
    }
    let home = data::home();
    let dir = paths::books_dir(&home);
    // A file already in a library folder is added where it is.
    let inside = paths::library_folders(&home).iter().any(|f| path.starts_with(f));
    let target = if inside {
        path.to_path_buf()
    } else {
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let t = paths::unique_in(&dir, &name);
        std::fs::copy(path, &t).map_err(|e| format!("cannot save the book: {e}"))?;
        t
    };
    match library::index_file_blocking(db, USER, &target) {
        Ok(b) => Ok(b),
        Err(e) => {
            if !inside {
                let _ = std::fs::remove_file(&target);
            }
            Err(e.to_string())
        }
    }
}

fn work(db: &mut Option<Db>, job: Job, reply: &Reply<Answer>) {
    let Some(db) = db.as_ref() else {
        if let Job::Scan { .. } = job {
            reply.send(Answer::Scanned(Err("no store".into())));
        }
        return;
    };
    match job {
        Job::Scan { force } => {
            if !force && !library::scan_due(USER) {
                return;
            }
            let r = library::scan_blocking(db, USER, &data::home()).map_err(|e| e.to_string());
            reply.send(Answer::Scanned(r));
        }
        Job::Import(files) => {
            let n = files.len();
            for (i, p) in files.into_iter().enumerate() {
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let result = import_one(db, &p);
                reply.send(Answer::Imported { name, result, last: i + 1 == n, open: n == 1 });
            }
        }
        Job::OpenPath(p) => {
            let r = library::index_file_blocking(db, USER, &p).map_err(|e| e.to_string());
            if let Ok(b) = &r {
                let _ = store::touch(db, USER, &b.id);
            }
            reply.send(Answer::Opened(r));
        }
        Job::Refresh(p) => {
            let r = library::refresh_file_blocking(db, USER, &p).map_err(|e| e.to_string());
            reply.send(Answer::Refreshed(r));
        }
        Job::Save { id, pos } => match store::set_position(db, USER, &id, &pos) {
            Ok(b) => reply.send(Answer::Saved { id, finished: b.finished }),
            Err(e) => eprintln!("{}: saving the place: {e}", crate::APP),
        },
    }
}
