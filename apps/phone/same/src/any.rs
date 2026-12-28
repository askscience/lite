//! Notes, tasks, events and contacts through one door, for the computer's service and the
//! phone's app.

use std::path::{Path, PathBuf};

use chrono::{Days, Local, NaiveDateTime};
use lite_compat::db::Db;
use lite_compat::errors::AppError;
use lite_compat::util::as_int;
use lite_notes_core::sync as notes;
use serde_json::{json, Value as Json};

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

/// What a widget of the app shows: the first few.
pub fn first(db: &Db, app: &str, many: usize) -> Result<Json, AppError> {
    first_at(db, app, many, Local::now().naive_local())
}

fn first_at(db: &Db, app: &str, many: usize, now: NaiveDateTime) -> Result<Json, AppError> {
    Ok(match app {
        "tasks" => {
            use lite_tasks_core::store;
            let f = store::Filter { view: "all".into(), limit: many as i64, ..Default::default() };
            store::query_tasks(db, USER, &f, now)?.iter().map(|t| json!({"title": t.title, "late": t.is_overdue(now)})).collect()
        }
        // Today's that are not over, then the next days'.
        "calendar" => {
            use lite_calendar_core::store;
            let (day, hm) = (now.date().to_string(), now.format("%H:%M").to_string());
            let to = now.date().checked_add_days(Days::new(30)).unwrap_or(now.date()).to_string();
            let all = store::occurrences(db, USER, &store::RangeQuery { from: day.clone(), to, ..Default::default() })?;
            all.iter()
                .filter(|o| o.end_date > day || o.event.all_day || o.event.end_time.as_str().max(o.event.start_time.as_str()) >= hm.as_str())
                .take(many)
                .map(|o| json!({"title": o.event.title, "date": o.date.as_str().max(day.as_str()), "time": if o.event.all_day || o.date < day { "" } else { o.event.start_time.as_str() }}))
                .collect()
        }
        "contacts" => {
            let all = lite_contacts_core::store::list(db, USER)?;
            let some = all.iter().any(|c| c.favorite);
            json!({"favorites": some, "names": all.iter().filter(|c| c.favorite || !some).take(many).map(|c| c.full_name()).collect::<Vec<_>>()})
        }
        _ => {
            use lite_notes_core::store;
            let all = store::list(db, USER, &store::ListQuery { limit: Some(many as i64), ..Default::default() })?;
            all.into_iter().map(|n| json!({"title": n.note.display_title(), "body": n.note.body.chars().take(600).collect::<String>()})).collect()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_widgets_show_what_comes_first() {
        let d = tempfile::tempdir().unwrap();
        let now = "2026-12-28T15:00:00".parse().unwrap();
        for app in APPS {
            let mut b = Book::open(d.path(), app).unwrap();
            assert!(!b.written());
            let other = Book::open(d.path(), app).unwrap();
            let sql = match app {
                "tasks" => "INSERT INTO tasks_items (id, user_id, title, due_date) VALUES ('a', 'local', 'later', ''), ('b', 'local', 'late', '2026-12-27')",
                "calendar" => {
                    "INSERT INTO calendar_events (id, user_id, title, date, end_date, start_time, end_time, all_day, uid, calendar_id) SELECT v.*, c.id FROM calendar_calendars c, \
                     (SELECT 'a', 'local', 'over', '2026-12-28', '2026-12-28', '10:00', '11:00', 0, 'a' UNION ALL SELECT 'b', 'local', 'now', '2026-12-28', '2026-12-28', '14:30', '16:00', 0, 'b' \
                     UNION ALL SELECT 'c', 'local', 'next', '2026-12-30', '2026-12-30', '', '', 1, 'c') v"
                }
                "contacts" => "INSERT INTO contacts_contacts (id, user_id, uid, given_name, family_name, favorite) VALUES ('a', 'local', 'a', 'Ann', 'Lee', 0), ('b', 'local', 'b', 'Bo', 'Ray', 1)",
                _ => "INSERT INTO notes (id, user_id, title, body, created_at, updated_at) VALUES ('a', 'local', 'Trip', 'x', '2026', '2026')",
            };
            // (The first look makes the default calendar.)
            first_at(&other.db, app, 5, now).unwrap();
            other.db.execute(sql, &[]).unwrap();
            assert!(b.written() && !b.written());
            let want = match app {
                "tasks" => json!([{"title": "late", "late": true}, {"title": "later", "late": false}]),
                "calendar" => json!([{"title": "now", "date": "2026-12-28", "time": "14:30"}, {"title": "next", "date": "2026-12-30", "time": ""}]),
                "contacts" => json!({"favorites": true, "names": ["Bo Ray"]}),
                _ => json!([{"title": "Trip", "body": "x"}]),
            };
            assert_eq!(first_at(&b.db, app, 5, now).unwrap(), want);
        }
    }
}
