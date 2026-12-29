//! Notes, tasks, events and contacts through one door, for the computer's service and the
//! phone's app.

use std::path::{Path, PathBuf};

use lite_compat::db::Db;
use lite_compat::errors::AppError;
use lite_compat::util::as_int;
use lite_notes_core::sync as notes;
use serde_json::Value as Json;

use crate::{kind, Base, Done, Far, Near, USER};

/// Both sides must have it: the phone says in its `hello` which it has.
pub const APPS: [&str; 4] = ["notes", "tasks", "calendar", "contacts"];

/// Where an app keeps its rows, in the folder of all apps' data.
pub fn file(data: &Path, app: &str) -> PathBuf {
    data.join(app).join(format!("{app}.db"))
}

/// An app's rows, made when there are none yet.
pub struct Book {
    pub db: Db,
    /// Changes when somebody else writes in it.
    version: i64,
}

impl Book {
    pub fn open(data: &Path, app: &str) -> Result<Book, AppError> {
        let file = file(data, app);
        if let Some(d) = file.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let db = Db::open_file(&file)?;
        db.migrate(kind(app).map_or(lite_notes_core::MIGRATIONS, |k| k.migrations))?;
        let mut b = Book { db, version: 0 };
        b.written();
        Ok(b)
    }

    /// Whether somebody else wrote since the last look.
    pub fn written(&mut self) -> bool {
        let v = self.db.query("PRAGMA data_version", &[]).ok().and_then(|r| r.first().map(|r| as_int(&r[0]))).unwrap_or(0);
        v != std::mem::replace(&mut self.version, v)
    }
}

/// The computer's side of an app.
pub enum Lead {
    Notes(notes::Near),
    Rows(Near),
}

impl Lead {
    pub fn new(app: &str, base: &Json) -> Lead {
        match kind(app) {
            Some(k) => Lead::Rows(Near::new(k, Base::load(base))),
            None => Lead::Notes(notes::Near::new(notes::Base::load(base))),
        }
    }

    pub fn start(&mut self) -> Option<Json> {
        match self {
            Lead::Notes(n) => n.start(),
            Lead::Rows(n) => n.start(),
        }
    }

    pub fn base(&self) -> Json {
        match self {
            Lead::Notes(n) => n.base.save(),
            Lead::Rows(n) => n.base.save(),
        }
    }

    pub fn hear(&mut self, db: &Db, v: &Json) -> Result<Done, AppError> {
        match self {
            Lead::Notes(n) => n.hear(db, USER, v).map(|d| Done { say: d.say, changed: d.changed, agreed: d.agreed }),
            Lead::Rows(n) => n.hear(db, v),
        }
    }
}

/// The phone's side of an app.
pub enum Answer {
    Notes(notes::Far),
    Rows(Far),
}

impl Answer {
    pub fn new(app: &str) -> Answer {
        kind(app).map_or_else(|| Answer::Notes(notes::Far::default()), |k| Answer::Rows(Far(k)))
    }

    /// The answer, and whether something changed here.
    pub fn hear(&mut self, db: &Db, v: &Json) -> Result<(Option<Json>, bool), AppError> {
        match self {
            Answer::Notes(f) => f.hear(db, USER, v),
            Answer::Rows(f) => f.hear(db, v),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_another_program_writes_is_noticed_once() {
        let d = tempfile::tempdir().unwrap();
        for (app, sql) in [
            ("tasks", "INSERT INTO tasks_items (id, user_id, title) VALUES ('a', 'local', 'later')"),
            ("contacts", "INSERT INTO contacts_contacts (id, user_id, uid, given_name) VALUES ('a', 'local', 'a', 'Ann')"),
            ("notes", "INSERT INTO notes (id, user_id, title, body, created_at, updated_at) VALUES ('a', 'local', 'Trip', 'x', '2026', '2026')"),
        ] {
            let mut b = Book::open(d.path(), app).unwrap();
            assert!(!b.written());
            let other = Book::open(d.path(), app).unwrap();
            other.db.execute(sql, &[]).unwrap();
            assert!(b.written() && !b.written());
        }
    }
}
