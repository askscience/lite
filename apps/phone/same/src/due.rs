//! The reminders of tasks and events that come in some time, for a phone that lets Android
//! wake it: there the apps do not run while they are closed.

use std::path::Path;

use chrono::{Local, TimeZone};
use lite_calendar_core::reminders;
use lite_compat::errors::AppError;
use lite_compat::util::as_text;
use lite_tasks_core::dates::parse_moment;
use serde_json::{json, Value as Json};

use crate::{file, Book};

const MANY: usize = 200;

/// Those after `from` and up to `to` (seconds), the first first: `at`, `app`, `id`, `title`,
/// and `day`, `time` and `place` of an event.
pub fn due(data: &Path, from: i64, to: i64) -> Result<Vec<Json>, AppError> {
    let mut all: Vec<(i64, Json)> = Vec::new();
    if file(data, "tasks").exists() {
        let rows = Book::open(data, "tasks")?.db.query("SELECT id, title, remind_at FROM tasks_items WHERE remind_at != '' AND completed_at = ''", &[])?;
        for r in rows {
            let Some(at) = parse_moment(&as_text(&r[2])).and_then(|m| Local.from_local_datetime(&m).earliest()).map(|t| t.timestamp()) else { continue };
            all.push((at, json!({"at": at, "app": "tasks", "id": as_text(&r[0]), "title": as_text(&r[1])})));
        }
    }
    if file(data, "calendar").exists() {
        let days = (to - from).max(0) / 86_400 + 1;
        for c in reminders::coming(&Book::open(data, "calendar")?.db, from, days)? {
            all.push((c.at, json!({"at": c.at, "app": "calendar", "id": c.event, "title": c.title, "day": c.date, "time": c.time, "place": c.location})));
        }
    }
    all.retain(|(at, _)| *at > from && *at <= to);
    all.sort_by_key(|(at, _)| *at);
    all.truncate(MANY);
    Ok(all.into_iter().map(|(_, v)| v).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tasks_and_events_in_their_order() {
        let d = tempfile::tempdir().unwrap();
        assert!(due(d.path(), 0, 10).unwrap().is_empty());
        assert!(!file(d.path(), "tasks").exists());
        let at = |s: &str| Local.from_local_datetime(&parse_moment(s).unwrap()).earliest().unwrap().timestamp();
        let (t, c) = (Book::open(d.path(), "tasks").unwrap(), Book::open(d.path(), "calendar").unwrap());
        for (id, when, done) in [("a", "2027-01-05T12:00", ""), ("b", "2027-01-05T09:00", ""), ("c", "2027-01-05T10:00", "2027-01-01")] {
            t.db.execute(&format!("INSERT INTO tasks_items (id, user_id, title, remind_at, completed_at) VALUES ('{id}', 'local', 'Task {id}', '{when}', '{done}')"), &[]).unwrap();
        }
        let new = json!({"title": "Dentist", "date": "2027-01-05", "start_time": "11:00", "location": "Via Roma", "reminders": [30]});
        lite_calendar_core::store::create_event(&c.db, "local", &lite_calendar_core::store::Patch::from_json(&new).unwrap()).unwrap();
        let all = due(d.path(), at("2027-01-05T08:00"), at("2027-01-06T08:00")).unwrap();
        assert_eq!(all.iter().map(|v| v["title"].as_str().unwrap()).collect::<Vec<_>>(), ["Task b", "Dentist", "Task a"]);
        assert_eq!((all[1]["at"].as_i64(), &all[1]["time"], &all[1]["place"]), (Some(at("2027-01-05T10:30")), &json!("11:00"), &json!("Via Roma")));
        assert_eq!(due(d.path(), at("2027-01-05T09:00"), at("2027-01-05T10:30")).unwrap().len(), 1);
    }
}
