//! Reminders, fired by the plugin process.
//!
//! Every event carries a list of lead times in minutes (0 = at the start;
//! an all-day event "starts" at 09:00 for this purpose). The background loop
//! (`plugin.rs`) calls [`scan`] every 30 seconds: it expands the occurrences
//! that may need a reminder now and records each due one in
//! `calendar_reminders_fired`, exactly once per (event, occurrence, lead).
//! The shell's `web/hud.js` collects the undelivered rows with
//! `GET /api/calendar/reminders/due` and shows them as notification banners,
//! whether or not the Calendar window is open. On a host with push
//! (`host::notify`) the loop also pushes each new reminder ([`push_new`]) and
//! the module collects at once; on an older host it polls. Deciding *what*
//! fires and *when* is all here.
//!
//! A reminder is due from its fire time until 10 minutes after the later of
//! its fire time and the event's start, so one missed while the process was
//! down, or set on an event that starts soon, still shows.

use std::collections::HashMap;

use chrono::{Duration, Local, NaiveDate, TimeZone};
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};

use crate::date::{fmt_date, local_timestamp, parse_date, time_minutes};
use crate::store::{event_from_row, EVENT_COLS};

/// How long after it became due a reminder is still delivered.
pub const GRACE_SECS: i64 = 10 * 60;
/// The "start" of an all-day event for reminders: 09:00.
pub const ALL_DAY_MINUTES: i64 = 9 * 60;

/// Record every reminder due at `now` (a UTC timestamp). Returns how many
/// new ones were recorded.
pub fn scan(db: &Db, now: i64) -> Result<usize, AppError> {
    let rows = db.query(
        &format!(
            "SELECT {} FROM calendar_events e LEFT JOIN calendar_calendars c ON c.id = e.calendar_id \
             WHERE e.reminders != '[]' AND e.reminders != '' AND COALESCE(c.hidden, 0) = 0",
            EVENT_COLS.split(", ").map(|c| format!("e.{c}")).collect::<Vec<_>>().join(", ")
        ),
        &[],
    )?;
    if rows.is_empty() {
        return Ok(0);
    }
    let mut replaced: HashMap<String, Vec<NaiveDate>> = HashMap::new();
    for r in db.query("SELECT parent_id, recurrence_id FROM calendar_events WHERE parent_id != ''", &[])? {
        if let Some(d) = parse_date(&as_text(&r[1])) {
            replaced.entry(as_text(&r[0])).or_default().push(d);
        }
    }
    let now_local = Local.timestamp_opt(now, 0).single().map(|t| t.date_naive()).unwrap_or_else(|| Local::now().date_naive());
    let mut recorded = 0;
    for r in &rows {
        let ev = event_from_row(r);
        let Some(&max_lead) = ev.reminders.iter().max() else { continue };
        let span = ev.duration_days();
        let start_min = if ev.all_day || ev.start_time.is_empty() {
            ALL_DAY_MINUTES
        } else {
            time_minutes(&ev.start_time).unwrap_or(0)
        };
        // Occurrences starting between yesterday and the furthest lead ahead.
        let from = now_local - Duration::days(1);
        let to = now_local + Duration::days(max_lead / 1440 + 2);
        let dates: Vec<NaiveDate> = if ev.is_master() {
            let (Some(rule), Some(start)) = (ev.rule(), parse_date(&ev.date)) else { continue };
            let mut excluded: Vec<NaiveDate> = ev.exdates.iter().filter_map(|d| parse_date(d)).collect();
            if let Some(x) = replaced.get(&ev.id) {
                excluded.extend(x.iter().copied());
            }
            rule.expand(start, from, to, &excluded, 400)
        } else {
            parse_date(&ev.date).filter(|d| *d >= from && *d <= to).into_iter().collect()
        };
        let _ = span;
        for d in dates {
            let Some(start_ts) = local_timestamp(d, start_min) else { continue };
            for &m in &ev.reminders {
                let fire = start_ts - m * 60;
                if fire > now || now > fire.max(start_ts) + GRACE_SECS {
                    continue;
                }
                let occurrence = if ev.is_override() { ev.recurrence_id.clone() } else { fmt_date(d) };
                recorded += db.execute(
                    "INSERT OR IGNORE INTO calendar_reminders_fired \
                     (event_id, occurrence_date, minutes, user_id, title, date, start_time, all_day, location, fire_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    &[
                        Value::text(&ev.id),
                        Value::text(&occurrence),
                        Value::Int(m),
                        Value::text(&ev.user_id),
                        Value::text(&ev.title),
                        Value::text(fmt_date(d)),
                        Value::text(&ev.start_time),
                        Value::Int(ev.all_day as i64),
                        Value::text(&ev.location),
                        Value::text(chrono::DateTime::from_timestamp(fire, 0).map(|t| t.to_rfc3339()).unwrap_or_default()),
                    ],
                )?;
            }
        }
    }
    // Old rows only matter for de-duplication while an occurrence is live.
    db.execute("DELETE FROM calendar_reminders_fired WHERE created_at < datetime('now', '-40 days')", &[])?;
    Ok(recorded)
}

/// A reminder that is still to come.
#[derive(Clone, Debug, PartialEq)]
pub struct Coming {
    /// When it fires (a UTC timestamp).
    pub at: i64,
    pub event: String,
    /// The day of the occurrence it is for.
    pub date: String,
    /// Empty for a whole day.
    pub time: String,
    pub title: String,
    pub location: String,
}

/// The time (a UTC timestamp) of the next reminder after `now`, looking at most
/// `horizon_days` ahead: what a process without a timer loop sleeps until.
pub fn next_fire(db: &Db, now: i64, horizon_days: i64) -> Result<Option<i64>, AppError> {
    Ok(coming(db, now, horizon_days)?.first().map(|c| c.at))
}

/// The reminders after `now`, at most `horizon_days` ahead, the first first. Expands
/// occurrences as [`scan`] does, and records nothing.
pub fn coming(db: &Db, now: i64, horizon_days: i64) -> Result<Vec<Coming>, AppError> {
    let rows = db.query(
        &format!(
            "SELECT {} FROM calendar_events e LEFT JOIN calendar_calendars c ON c.id = e.calendar_id \
             WHERE e.reminders != '[]' AND e.reminders != '' AND COALESCE(c.hidden, 0) = 0",
            EVENT_COLS.split(", ").map(|c| format!("e.{c}")).collect::<Vec<_>>().join(", ")
        ),
        &[],
    )?;
    if rows.is_empty() {
        return Ok(Vec::new());
    }
    let mut replaced: HashMap<String, Vec<NaiveDate>> = HashMap::new();
    for r in db.query("SELECT parent_id, recurrence_id FROM calendar_events WHERE parent_id != ''", &[])? {
        if let Some(d) = parse_date(&as_text(&r[1])) {
            replaced.entry(as_text(&r[0])).or_default().push(d);
        }
    }
    let now_local = Local.timestamp_opt(now, 0).single().map(|t| t.date_naive()).unwrap_or_else(|| Local::now().date_naive());
    let limit = now + horizon_days * 86_400;
    let mut all = Vec::new();
    for r in &rows {
        let ev = event_from_row(r);
        let Some(&max_lead) = ev.reminders.iter().max() else { continue };
        let start_min = if ev.all_day || ev.start_time.is_empty() {
            ALL_DAY_MINUTES
        } else {
            time_minutes(&ev.start_time).unwrap_or(0)
        };
        let from = now_local - Duration::days(1);
        let to = now_local + Duration::days(horizon_days + max_lead / 1440 + 2);
        let dates: Vec<NaiveDate> = if ev.is_master() {
            let (Some(rule), Some(start)) = (ev.rule(), parse_date(&ev.date)) else { continue };
            let mut excluded: Vec<NaiveDate> = ev.exdates.iter().filter_map(|d| parse_date(d)).collect();
            if let Some(x) = replaced.get(&ev.id) {
                excluded.extend(x.iter().copied());
            }
            rule.expand(start, from, to, &excluded, 400)
        } else {
            parse_date(&ev.date).filter(|d| *d >= from && *d <= to).into_iter().collect()
        };
        for d in dates {
            let Some(start_ts) = local_timestamp(d, start_min) else { continue };
            for &m in &ev.reminders {
                let fire = start_ts - m * 60;
                if fire > now && fire <= limit {
                    let time = if ev.all_day { String::new() } else { ev.start_time.clone() };
                    all.push(Coming { at: fire, event: ev.id.clone(), date: fmt_date(d), time, title: ev.title.clone(), location: ev.location.clone() });
                }
            }
        }
    }
    all.sort_by_key(|c| c.at);
    Ok(all)
}

/// The user's fired reminders not shown yet; they are marked delivered.
pub fn take_due(db: &Db, uid: &str) -> Result<Vec<Json>, AppError> {
    scan(db, chrono::Utc::now().timestamp())?;
    let rows = db.query(
        "SELECT event_id, occurrence_date, minutes, title, date, start_time, all_day, location, fire_at \
         FROM calendar_reminders_fired WHERE user_id = ?1 AND delivered = 0 \
         AND created_at >= datetime('now', '-1 hour') ORDER BY fire_at",
        &[Value::text(uid)],
    )?;
    db.execute("UPDATE calendar_reminders_fired SET delivered = 1 WHERE user_id = ?1 AND delivered = 0", &[Value::text(uid)])?;
    Ok(rows
        .iter()
        .map(|r| {
            json!({
                "event_id": as_text(&r[0]),
                "occurrence_date": as_text(&r[1]),
                "minutes": as_int(&r[2]),
                "title": as_text(&r[3]),
                "date": as_text(&r[4]),
                "start_time": as_text(&r[5]),
                "all_day": as_int(&r[6]) != 0,
                "location": as_text(&r[7]),
                "fire_at": as_text(&r[8]),
            })
        })
        .collect())
}

/// Every user's recorded, not yet delivered reminders, as
/// `(user_id, key, title)` with `key` = `event:<id>:<occurrence>:<lead>`.
pub fn undelivered_all(db: &Db) -> Result<Vec<(String, String, String)>, AppError> {
    let rows = db.query(
        "SELECT user_id, event_id, occurrence_date, minutes, title FROM calendar_reminders_fired \
         WHERE delivered = 0 AND created_at >= datetime('now', '-1 hour') ORDER BY fire_at",
        &[],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                as_text(&r[0]),
                format!("event:{}:{}:{}", as_text(&r[1]), as_text(&r[2]), as_int(&r[3])),
                as_text(&r[4]),
            )
        })
        .collect())
}



#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{create_event, tests::test_db, update_event, Patch, Scope};

    fn ts(date: &str, hm: &str) -> i64 {
        local_timestamp(parse_date(date).unwrap(), time_minutes(hm).unwrap()).unwrap()
    }

    #[test]
    fn next_fire_finds_the_nearest_lead() {
        let db = test_db();
        assert_eq!(next_fire(&db, ts("2026-12-07", "08:00"), 30).unwrap(), None);
        create_event(&db, "u", &Patch::from_json(&json!({"title":"Call","date":"2026-12-07","start_time":"10:00",
            "reminders":[0, 15], "recurrence":"FREQ=DAILY;COUNT=3"})).unwrap()).unwrap();
        assert_eq!(next_fire(&db, ts("2026-12-07", "08:00"), 30).unwrap(), Some(ts("2026-12-07", "09:45")));
        assert_eq!(next_fire(&db, ts("2026-12-07", "09:45"), 30).unwrap(), Some(ts("2026-12-07", "10:00")));
        assert_eq!(next_fire(&db, ts("2026-12-07", "10:00"), 30).unwrap(), Some(ts("2026-12-08", "09:45")));
        assert_eq!(next_fire(&db, ts("2026-12-09", "10:00"), 30).unwrap(), None);
        let all = coming(&db, ts("2026-12-07", "09:50"), 30).unwrap();
        assert_eq!((all.len(), all[1].date.as_str(), all[1].time.as_str(), all[1].title.as_str()), (5, "2026-12-08", "10:00", "Call"));
        // Beyond the horizon: nothing yet.
        assert_eq!(next_fire(&db, ts("2026-11-01", "10:00"), 7).unwrap(), None);
    }

    #[test]
    fn fires_once_per_occurrence_and_lead() {
        let db = test_db();
        let ev = create_event(&db, "u", &Patch::from_json(&json!({"title":"Call","date":"2026-12-07","start_time":"10:00",
            "reminders":[0, 15], "recurrence":"FREQ=DAILY;COUNT=3"})).unwrap()).unwrap();
        assert_eq!(scan(&db, ts("2026-12-07", "09:30")).unwrap(), 0);
        assert_eq!(scan(&db, ts("2026-12-07", "09:45")).unwrap(), 1);
        assert_eq!(scan(&db, ts("2026-12-07", "09:50")).unwrap(), 0, "no duplicate");
        assert_eq!(scan(&db, ts("2026-12-07", "10:00")).unwrap(), 1);
        // A missed reminder still shows within the grace period, not after.
        assert_eq!(scan(&db, ts("2026-12-08", "10:05")).unwrap(), 2);
        assert_eq!(scan(&db, ts("2026-12-09", "11:00")).unwrap(), 0);
        // An overridden occurrence uses its own time.
        update_event(&db, "u", &ev.id, Some("2026-12-09"), Scope::This, &Patch::from_json(&json!({"start_time":"12:00"})).unwrap()).unwrap();
        assert_eq!(scan(&db, ts("2026-12-09", "11:45")).unwrap(), 1);
        let pending = undelivered_all(&db).unwrap();
        assert!(!pending.is_empty());
        assert!(pending.iter().all(|(u, k, t)| u == "u" && k.starts_with("event:") && t == "Call"));
        let due = take_due(&db, "u").unwrap();
        assert!(!due.is_empty());
        assert!(take_due(&db, "u").unwrap().is_empty());
        assert!(undelivered_all(&db).unwrap().is_empty());
    }

    #[test]
    fn all_day_reminders_use_nine_and_hidden_calendars_stay_quiet() {
        let db = test_db();
        create_event(&db, "u", &Patch::from_json(&json!({"title":"Birthday","date":"2026-12-10","all_day":true,"reminders":["1d"]})).unwrap()).unwrap();
        assert_eq!(scan(&db, ts("2026-12-09", "08:59")).unwrap(), 0);
        assert_eq!(scan(&db, ts("2026-12-09", "09:00")).unwrap(), 1);
        let work = crate::store::create_calendar(&db, "u", "Work", None).unwrap();
        create_event(&db, "u", &Patch::from_json(&json!({"title":"Hidden","date":"2026-12-10","start_time":"10:00","calendar":work.id})).unwrap()).unwrap();
        crate::store::update_calendar(&db, "u", &work.id, None, None, Some(true)).unwrap();
        assert_eq!(scan(&db, ts("2026-12-10", "09:55")).unwrap(), 0);
    }
}

