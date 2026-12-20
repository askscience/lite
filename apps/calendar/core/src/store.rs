//! The calendar's data model: calendars, events (single, multi-day,
//! recurring with per-occurrence overrides), occurrence expansion over a date
//! range, and the "this occurrence / this and following / all" edits.
//!
//! Routes and tools both go through here, on the plugin's synchronous SQLite
//! handle (`ctx.db()`), so the window and the assistant behave the same.
//!
//! Storage model (RFC 5545 compatible):
//! - an ordinary event is one row (`rrule = ''`, `parent_id = ''`);
//! - a recurring series is a *master* row with an `rrule` and `exdates`;
//! - an occurrence edited on its own is an *override* row: `parent_id` names
//!   the master, `recurrence_id` the occurrence date it replaces, and it
//!   shares the master's `uid` (an iCalendar RECURRENCE-ID instance).
//!
//! A master and its overrides form one CalDAV resource (same calendar + uid);
//! any change marks its rows `dirty` so the next sync pushes it.

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use chrono::{Datelike, NaiveDate};
use serde_json::{json, Value as Json};

use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};

use crate::date::{add_days, days_between, fmt_date, normalize_date, normalize_time, parse_date, split_datetime, time_minutes};
use crate::rrule::{ByDay, Freq, Rule};

/// Colour of the default calendar and the palette new calendars cycle through.
pub const PALETTE: &[&str] = &[
    "#3b82f6", "#ef4444", "#10b981", "#f59e0b", "#8b5cf6", "#ec4899", "#14b8a6", "#64748b",
];
pub const DEFAULT_CALENDAR_NAME: &str = "Personal";
/// Longest reminder lead time: four weeks.
pub const MAX_REMINDER_MINUTES: i64 = 4 * 7 * 24 * 60;
const MAX_REMINDERS: usize = 10;

fn bad(msg: impl Into<String>) -> AppError {
    AppError::BadRequest(msg.into())
}

/* ── Calendars ─────────────────────────────────────────────── */

#[derive(Debug, Clone)]
pub struct Calendar {
    pub id: String,
    pub user_id: String,
    pub name: String,
    pub color: String,
    pub hidden: bool,
    pub position: i64,
    pub is_default: bool,
    pub account_id: String,
    pub remote_url: String,
    pub ctag: String,
    pub read_only: bool,
}

const CAL_COLS: &str =
    "id, user_id, name, color, hidden, position, is_default, COALESCE(account_id, ''), COALESCE(remote_url, ''), ctag, read_only";

fn cal_from_row(r: &[Value]) -> Calendar {
    Calendar {
        id: as_text(&r[0]),
        user_id: as_text(&r[1]),
        name: as_text(&r[2]),
        color: as_text(&r[3]),
        hidden: as_int(&r[4]) != 0,
        position: as_int(&r[5]),
        is_default: as_int(&r[6]) != 0,
        account_id: as_text(&r[7]),
        remote_url: as_text(&r[8]),
        ctag: as_text(&r[9]),
        read_only: as_int(&r[10]) != 0,
    }
}

impl Calendar {
    pub fn is_remote(&self) -> bool {
        !self.account_id.is_empty() && !self.remote_url.is_empty()
    }
    pub fn to_json(&self) -> Json {
        json!({
            "calendar_id": self.id,
            "name": self.name,
            "color": self.color,
            "hidden": self.hidden,
            "position": self.position,
            "is_default": self.is_default,
            "account_id": if self.account_id.is_empty() { Json::Null } else { json!(self.account_id) },
            "remote": self.is_remote(),
            "read_only": self.read_only,
        })
    }
}

/// Users whose default calendar exists and whose events all have one.
fn ready_users() -> &'static Mutex<HashSet<String>> {
    static S: std::sync::OnceLock<Mutex<HashSet<String>>> = std::sync::OnceLock::new();
    S.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Make sure the user has a default calendar ("Personal") and that every
/// event without a calendar (rows written before calendars existed) is in
/// it. Returns the default calendar's id.
pub fn ensure_default(db: &Db, uid: &str) -> Result<String, AppError> {
    let rows = db.query(
        "SELECT id FROM calendar_calendars WHERE user_id = ?1 AND is_default = 1 LIMIT 1",
        &[Value::text(uid)],
    )?;
    let id = match rows.first() {
        Some(r) => as_text(&r[0]),
        None => {
            // A user whose default went missing keeps their other calendars:
            // the first one becomes the default; none at all creates Personal.
            let first = db.query(
                "SELECT id FROM calendar_calendars WHERE user_id = ?1 ORDER BY position, created_at LIMIT 1",
                &[Value::text(uid)],
            )?;
            if let Some(r) = first.first() {
                let id = as_text(&r[0]);
                db.execute("UPDATE calendar_calendars SET is_default = 1 WHERE id = ?1", &[Value::text(&id)])?;
                id
            } else {
                let id = uuid::Uuid::new_v4().to_string();
                db.execute(
                    "INSERT INTO calendar_calendars (id, user_id, name, color, is_default, position) VALUES (?1, ?2, ?3, ?4, 1, 0)",
                    &[Value::text(&id), Value::text(uid), Value::text(DEFAULT_CALENDAR_NAME), Value::text(PALETTE[0])],
                )?;
                id
            }
        }
    };
    // Keyed by connection too, so tests with several databases stay apart.
    let key = format!("{:p}/{uid}", db as *const Db);
    let ready = ready_users().lock().map(|s| s.contains(&key)).unwrap_or(false);
    if !ready {
        db.execute(
            "UPDATE calendar_events SET calendar_id = ?1 WHERE user_id = ?2 AND calendar_id = ''",
            &[Value::text(&id), Value::text(uid)],
        )?;
        db.execute(
            "UPDATE calendar_events SET uid = id WHERE user_id = ?1 AND uid = ''",
            &[Value::text(uid)],
        )?;
        if let Ok(mut s) = ready_users().lock() {
            s.insert(key);
        }
    }
    Ok(id)
}

pub fn list_calendars(db: &Db, uid: &str) -> Result<Vec<Calendar>, AppError> {
    ensure_default(db, uid)?;
    let rows = db.query(
        &format!("SELECT {CAL_COLS} FROM calendar_calendars WHERE user_id = ?1 ORDER BY is_default DESC, position, name"),
        &[Value::text(uid)],
    )?;
    Ok(rows.iter().map(|r| cal_from_row(r)).collect())
}

pub fn get_calendar(db: &Db, uid: &str, id: &str) -> Result<Option<Calendar>, AppError> {
    let rows = db.query(
        &format!("SELECT {CAL_COLS} FROM calendar_calendars WHERE id = ?1 AND user_id = ?2"),
        &[Value::text(id), Value::text(uid)],
    )?;
    Ok(rows.first().map(|r| cal_from_row(r)))
}

/// A calendar by id, or by name (case-insensitive) for the assistant.
pub fn resolve_calendar(db: &Db, uid: &str, id_or_name: &str) -> Result<Calendar, AppError> {
    let key = id_or_name.trim();
    if let Some(c) = get_calendar(db, uid, key)? {
        return Ok(c);
    }
    let cals = list_calendars(db, uid)?;
    cals.into_iter()
        .find(|c| c.name.eq_ignore_ascii_case(key))
        .ok_or_else(|| AppError::NotFound(format!("Calendar \"{key}\" not found")))
}

pub fn normalize_color(c: &str) -> Result<String, AppError> {
    let t = c.trim();
    let hex = t.trim_start_matches('#');
    let ok = (hex.len() == 6 || hex.len() == 3) && hex.chars().all(|ch| ch.is_ascii_hexdigit());
    if !ok {
        // CalDAV servers send "#RRGGBBAA"; keep the colour, drop the alpha.
        if hex.len() == 8 && hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
            return Ok(format!("#{}", hex[..6].to_ascii_lowercase()));
        }
        return Err(bad(format!("invalid colour \"{t}\" (use #RRGGBB)")));
    }
    let full = if hex.len() == 3 {
        hex.chars().flat_map(|ch| [ch, ch]).collect::<String>()
    } else {
        hex.to_string()
    };
    Ok(format!("#{}", full.to_ascii_lowercase()))
}

pub fn create_calendar(db: &Db, uid: &str, name: &str, color: Option<&str>) -> Result<Calendar, AppError> {
    let existing = list_calendars(db, uid)?;
    let name: String = name.trim().chars().take(100).collect();
    if name.is_empty() {
        return Err(bad("calendar name required"));
    }
    let color = match color.filter(|c| !c.trim().is_empty()) {
        Some(c) => normalize_color(c)?,
        None => PALETTE[existing.len() % PALETTE.len()].to_string(),
    };
    let id = uuid::Uuid::new_v4().to_string();
    let position = existing.iter().map(|c| c.position).max().unwrap_or(0) + 1;
    db.execute(
        "INSERT INTO calendar_calendars (id, user_id, name, color, position) VALUES (?1, ?2, ?3, ?4, ?5)",
        &[Value::text(&id), Value::text(uid), Value::text(&name), Value::text(&color), Value::Int(position)],
    )?;
    get_calendar(db, uid, &id)?.ok_or_else(|| AppError::Internal("calendar vanished".into()))
}

pub fn update_calendar(
    db: &Db,
    uid: &str,
    id: &str,
    name: Option<&str>,
    color: Option<&str>,
    hidden: Option<bool>,
) -> Result<Calendar, AppError> {
    let cal = resolve_calendar(db, uid, id)?;
    let name = match name.map(str::trim).filter(|n| !n.is_empty()) {
        Some(n) => n.chars().take(100).collect(),
        None => cal.name.clone(),
    };
    let color = match color.filter(|c| !c.trim().is_empty()) {
        Some(c) => normalize_color(c)?,
        None => cal.color.clone(),
    };
    let hidden = hidden.unwrap_or(cal.hidden);
    db.execute(
        "UPDATE calendar_calendars SET name = ?1, color = ?2, hidden = ?3, updated_at = datetime('now') WHERE id = ?4 AND user_id = ?5",
        &[Value::text(&name), Value::text(&color), Value::Int(hidden as i64), Value::text(&cal.id), Value::text(uid)],
    )?;
    if name != cal.name {
        // The calendar's name is in its events' subtitles.
        crate::search::refresh_calendar(db, uid, &cal.id);
    }
    get_calendar(db, uid, &cal.id)?.ok_or_else(|| AppError::NotFound("Calendar not found".into()))
}

/// Delete a calendar and its events. The default calendar stays (its events
/// may move elsewhere first); a CalDAV calendar is removed locally only.
pub fn delete_calendar(db: &Db, uid: &str, id: &str) -> Result<Calendar, AppError> {
    let cal = resolve_calendar(db, uid, id)?;
    if cal.is_default {
        return Err(bad("the default calendar cannot be deleted"));
    }
    let ids = crate::search::ids_where(db, "calendar_id = ?1 AND user_id = ?2", &[Value::text(&cal.id), Value::text(uid)]);
    db.execute("DELETE FROM calendar_events WHERE calendar_id = ?1 AND user_id = ?2", &[Value::text(&cal.id), Value::text(uid)])?;
    crate::search::gone(uid, ids);
    db.execute("DELETE FROM calendar_tombstones WHERE calendar_id = ?1", &[Value::text(&cal.id)])?;
    db.execute("DELETE FROM calendar_calendars WHERE id = ?1 AND user_id = ?2", &[Value::text(&cal.id), Value::text(uid)])?;
    Ok(cal)
}

/* ── Events ────────────────────────────────────────────────── */

#[derive(Debug, Clone, Default)]
pub struct Event {
    pub id: String,
    pub user_id: String,
    pub calendar_id: String,
    pub title: String,
    pub description: String,
    pub location: String,
    pub date: String,
    /// Always filled (`date` when the stored column is empty).
    pub end_date: String,
    pub start_time: String,
    pub end_time: String,
    pub all_day: bool,
    pub rrule: String,
    pub exdates: Vec<String>,
    pub parent_id: String,
    pub recurrence_id: String,
    pub reminders: Vec<i64>,
    pub uid: String,
    pub sequence: i64,
    pub href: String,
    pub etag: String,
    pub dirty: bool,
}

pub const EVENT_COLS: &str = "id, user_id, calendar_id, title, description, location, date, end_date, start_time, end_time, all_day, rrule, exdates, parent_id, recurrence_id, reminders, uid, sequence, href, etag, dirty";

pub fn event_from_row(r: &[Value]) -> Event {
    let date = as_text(&r[6]);
    let end = as_text(&r[7]);
    Event {
        id: as_text(&r[0]),
        user_id: as_text(&r[1]),
        calendar_id: as_text(&r[2]),
        title: as_text(&r[3]),
        description: as_text(&r[4]),
        location: as_text(&r[5]),
        end_date: if end.is_empty() || end < date { date.clone() } else { end },
        date,
        start_time: as_text(&r[8]),
        end_time: as_text(&r[9]),
        all_day: as_int(&r[10]) != 0,
        rrule: as_text(&r[11]),
        exdates: split_list(&as_text(&r[12])),
        parent_id: as_text(&r[13]),
        recurrence_id: as_text(&r[14]),
        reminders: parse_reminders_json(&as_text(&r[15])),
        uid: as_text(&r[16]),
        sequence: as_int(&r[17]),
        href: as_text(&r[18]),
        etag: as_text(&r[19]),
        dirty: as_int(&r[20]) != 0,
    }
}

fn split_list(s: &str) -> Vec<String> {
    s.split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect()
}

fn parse_reminders_json(s: &str) -> Vec<i64> {
    serde_json::from_str::<Vec<i64>>(s).unwrap_or_default()
}

impl Event {
    pub fn is_master(&self) -> bool {
        !self.rrule.is_empty() && self.parent_id.is_empty()
    }
    pub fn is_override(&self) -> bool {
        !self.parent_id.is_empty()
    }
    pub fn rule(&self) -> Option<Rule> {
        if self.rrule.is_empty() {
            None
        } else {
            Rule::parse(&self.rrule).ok()
        }
    }
    pub fn duration_days(&self) -> i64 {
        days_between(&self.date, &self.end_date).max(0)
    }

    /// The JSON every route and tool returns for a stored row.
    pub fn to_json(&self) -> Json {
        json!({
            "event_id": self.id,
            "calendar_id": self.calendar_id,
            "title": self.title,
            "date": self.date,
            "end_date": self.end_date,
            "start_time": self.start_time,
            "end_time": self.end_time,
            "all_day": self.all_day,
            "description": self.description,
            "location": self.location,
            "recurring": self.is_master(),
            "rrule": self.rrule,
            "recurrence": self.rule().map(|r| r.to_json()),
            "exdates": self.exdates,
            "series_id": if self.is_override() { &self.parent_id } else { &self.id },
            "recurrence_id": self.recurrence_id,
            "reminders": self.reminders,
            "uid": self.uid,
        })
    }

    fn save(&self, db: &Db) -> Result<(), AppError> {
        db.execute(
            "INSERT INTO calendar_events (id, user_id, calendar_id, title, description, location, date, end_date, \
             start_time, end_time, all_day, rrule, exdates, parent_id, recurrence_id, reminders, uid, sequence, href, etag, dirty, \
             created_at, updated_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, datetime('now'), datetime('now')) \
             ON CONFLICT(id) DO UPDATE SET calendar_id = excluded.calendar_id, title = excluded.title, \
             description = excluded.description, location = excluded.location, date = excluded.date, \
             end_date = excluded.end_date, start_time = excluded.start_time, end_time = excluded.end_time, \
             all_day = excluded.all_day, rrule = excluded.rrule, exdates = excluded.exdates, parent_id = excluded.parent_id, \
             recurrence_id = excluded.recurrence_id, reminders = excluded.reminders, uid = excluded.uid, \
             sequence = excluded.sequence, href = excluded.href, etag = excluded.etag, dirty = excluded.dirty, \
             updated_at = datetime('now')",
            &[
                Value::text(&self.id),
                Value::text(&self.user_id),
                Value::text(&self.calendar_id),
                Value::text(&self.title),
                Value::text(&self.description),
                Value::text(&self.location),
                Value::text(&self.date),
                Value::text(&self.end_date),
                Value::text(&self.start_time),
                Value::text(&self.end_time),
                Value::Int(self.all_day as i64),
                Value::text(&self.rrule),
                Value::text(self.exdates.join(",")),
                Value::text(&self.parent_id),
                Value::text(&self.recurrence_id),
                Value::text(serde_json::to_string(&self.reminders).unwrap_or_else(|_| "[]".into())),
                Value::text(&self.uid),
                Value::Int(self.sequence),
                Value::text(&self.href),
                Value::text(&self.etag),
                Value::Int(self.dirty as i64),
            ],
        )?;
        Ok(())
    }
}

/// Insert or replace a row exactly as given (sync and import use this).
pub fn save_raw(db: &Db, ev: &Event) -> Result<(), AppError> {
    ev.save(db)
}

pub fn get_event(db: &Db, uid: &str, id: &str) -> Result<Option<Event>, AppError> {
    let rows = db.query(
        &format!("SELECT {EVENT_COLS} FROM calendar_events WHERE id = ?1 AND user_id = ?2"),
        &[Value::text(id), Value::text(uid)],
    )?;
    Ok(rows.first().map(|r| event_from_row(r)))
}

pub fn overrides_of(db: &Db, master_id: &str) -> Result<Vec<Event>, AppError> {
    let rows = db.query(
        &format!("SELECT {EVENT_COLS} FROM calendar_events WHERE parent_id = ?1 ORDER BY recurrence_id"),
        &[Value::text(master_id)],
    )?;
    Ok(rows.iter().map(|r| event_from_row(r)).collect())
}

/// Every row of one CalDAV resource / ICS object: same calendar and uid.
pub fn resource_rows(db: &Db, calendar_id: &str, ical_uid: &str) -> Result<Vec<Event>, AppError> {
    let rows = db.query(
        &format!("SELECT {EVENT_COLS} FROM calendar_events WHERE calendar_id = ?1 AND uid = ?2 ORDER BY parent_id, recurrence_id"),
        &[Value::text(calendar_id), Value::text(ical_uid)],
    )?;
    Ok(rows.iter().map(|r| event_from_row(r)).collect())
}

/// Resolve the assistant's `event_id`: the UUID, or an exact title
/// (case-insensitive, the latest-dated match).
pub fn resolve_event(db: &Db, uid: &str, id_or_title: &str) -> Result<Event, AppError> {
    let key = id_or_title.trim();
    if key.is_empty() {
        return Err(bad("event_id required"));
    }
    if let Some(ev) = get_event(db, uid, key)? {
        return Ok(ev);
    }
    let rows = db.query(
        &format!(
            "SELECT {EVENT_COLS} FROM calendar_events WHERE user_id = ?1 AND lower(title) = lower(?2) \
             ORDER BY (parent_id = '') DESC, date DESC, updated_at DESC LIMIT 1"
        ),
        &[Value::text(uid), Value::text(key)],
    )?;
    rows.first()
        .map(|r| event_from_row(r))
        .ok_or_else(|| AppError::NotFound("Event not found".into()))
}

/* ── Patches: what a create / update carries ───────────────── */

/// The fields a create or update may set. `None` = unchanged.
#[derive(Debug, Clone, Default)]
pub struct Patch {
    pub title: Option<String>,
    pub description: Option<String>,
    pub location: Option<String>,
    pub date: Option<String>,
    pub end_date: Option<String>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    pub all_day: Option<bool>,
    pub calendar: Option<String>,
    /// `Some("")` removes the recurrence.
    pub rrule: Option<String>,
    pub reminders: Option<Vec<i64>>,
}

fn str_of(v: &Json, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| match v.get(*k) {
        Some(Json::String(s)) => Some(s.clone()),
        Some(Json::Number(n)) => Some(n.to_string()),
        _ => None,
    })
}

fn bool_of(v: &Json, key: &str) -> Option<bool> {
    match v.get(key) {
        Some(Json::Bool(b)) => Some(*b),
        Some(Json::String(s)) => match s.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "1" => Some(true),
            "false" | "no" | "0" => Some(false),
            _ => None,
        },
        Some(Json::Number(n)) => n.as_i64().map(|x| x != 0),
        _ => None,
    }
}

/// One reminder spelled as minutes (10), a string ("10m", "1h", "2 days",
/// "at time") or an object ({ minutes } / { value, unit }).
pub fn parse_reminder(v: &Json) -> Result<i64, String> {
    let minutes = match v {
        Json::Number(n) => n.as_f64().map(|f| f.round() as i64).ok_or("invalid reminder")?,
        Json::String(s) => parse_reminder_text(s)?,
        Json::Object(o) => {
            if let Some(m) = o.get("minutes").or_else(|| o.get("minutes_before")) {
                return parse_reminder(m);
            }
            let value = o.get("value").or_else(|| o.get("amount")).and_then(|x| x.as_f64()
                .or_else(|| x.as_str().and_then(|s| s.trim().parse().ok())))
                .ok_or("reminder needs minutes, or value and unit")?;
            let unit = o.get("unit").and_then(|u| u.as_str()).unwrap_or("minutes");
            (value * unit_minutes(unit)? as f64).round() as i64
        }
        _ => return Err("invalid reminder".into()),
    };
    if minutes < 0 {
        return Err("reminders fire at or before the start (use a positive lead time)".into());
    }
    Ok(minutes.min(MAX_REMINDER_MINUTES))
}

fn unit_minutes(unit: &str) -> Result<i64, String> {
    let u = unit.trim().to_ascii_lowercase();
    Ok(match u.trim_end_matches('s') {
        "" | "m" | "min" | "minute" | "mins" => 1,
        "h" | "hr" | "hour" => 60,
        "d" | "day" => 1440,
        "w" | "wk" | "week" => 10080,
        _ => return Err(format!("unknown reminder unit \"{unit}\"")),
    })
}

fn parse_reminder_text(s: &str) -> Result<i64, String> {
    let t = s.trim().to_ascii_lowercase();
    if matches!(t.as_str(), "0" | "at time" | "at start" | "at the start" | "on time" | "start" | "now") {
        return Ok(0);
    }
    let t = t.trim_end_matches(" before").trim();
    let num: String = t.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    if num.is_empty() {
        return Err(format!("invalid reminder \"{s}\""));
    }
    let value: f64 = num.parse().map_err(|_| format!("invalid reminder \"{s}\""))?;
    let unit = t[num.len()..].trim();
    Ok((value * unit_minutes(unit)? as f64).round() as i64)
}

pub fn parse_reminders(v: &Json) -> Result<Vec<i64>, String> {
    let mut out = match v {
        Json::Null => Vec::new(),
        Json::Bool(false) => Vec::new(),
        Json::Array(a) => a.iter().map(parse_reminder).collect::<Result<Vec<_>, _>>()?,
        Json::String(s) if s.trim().is_empty() || s.trim().eq_ignore_ascii_case("none") => Vec::new(),
        Json::String(s) if s.contains(',') => s
            .split(',')
            .map(|p| parse_reminder(&Json::String(p.to_string())))
            .collect::<Result<Vec<_>, _>>()?,
        other => vec![parse_reminder(other)?],
    };
    out.sort_unstable();
    out.dedup();
    out.truncate(MAX_REMINDERS);
    Ok(out)
}

impl Patch {
    /// Read a patch from the JSON the window or the assistant sends, with the
    /// aliases models use (`summary`, ISO `start`/`end`, `time`, `repeat`).
    pub fn from_json(v: &Json) -> Result<Patch, String> {
        let mut p = Patch {
            title: str_of(v, &["title", "summary", "name", "subject", "event"]),
            description: str_of(v, &["description", "notes", "note"]),
            location: str_of(v, &["location", "place", "where"]),
            all_day: bool_of(v, "all_day").or_else(|| bool_of(v, "allday")),
            calendar: str_of(v, &["calendar_id", "calendar"]),
            ..Default::default()
        };
        // ISO date-times in one field carry the date as well.
        let start = ["start", "start_datetime", "datetime", "when", "start_time", "time"]
            .iter()
            .find_map(|k| v.get(*k).and_then(|x| x.as_str()).and_then(split_datetime));
        let end = ["end", "end_datetime", "end_time"]
            .iter()
            .find_map(|k| v.get(*k).and_then(|x| x.as_str()).and_then(split_datetime));
        p.date = str_of(v, &["date", "day", "start_date"]).or_else(|| start.as_ref().map(|s| s.0.clone()));
        p.start_time = start
            .as_ref()
            .map(|s| s.1.clone())
            .or_else(|| str_of(v, &["start_time", "time"]));
        p.end_date = str_of(v, &["end_date", "until_date"]).or_else(|| end.as_ref().map(|s| s.0.clone()));
        p.end_time = end.as_ref().map(|s| s.1.clone()).or_else(|| str_of(v, &["end_time"]));
        // A bare time in `start`/`end` ("09:00") is a time, not a date-time.
        if p.start_time.is_none() {
            p.start_time = str_of(v, &["start"]).filter(|s| s.contains(':') && s.len() <= 8);
        }
        if p.end_time.is_none() {
            p.end_time = str_of(v, &["end"]).filter(|s| s.contains(':') && s.len() <= 8);
        }
        if let Some(r) = v.get("rrule").or_else(|| v.get("recurrence")).or_else(|| v.get("repeat")) {
            p.rrule = Some(match r {
                Json::Null | Json::Bool(false) => String::new(),
                Json::String(s) if s.trim().is_empty() || s.trim().eq_ignore_ascii_case("none") => String::new(),
                other => Rule::from_json(other)?.to_rrule(),
            });
        }
        if let Some(r) = v.get("reminders").or_else(|| v.get("reminder")).or_else(|| v.get("alarms")) {
            p.reminders = Some(parse_reminders(r)?);
        }
        Ok(p)
    }
}

/// Apply a patch's fields to an event (new or existing), normalizing and
/// validating. Date changes without an end date keep the event's length.
fn apply_patch(ev: &mut Event, p: &Patch) -> Result<(), AppError> {
    if let Some(t) = &p.title {
        let t: String = t.trim().chars().take(200).collect();
        if t.is_empty() {
            return Err(bad("title required"));
        }
        ev.title = t;
    }
    if let Some(d) = &p.description {
        ev.description = d.trim().chars().take(4000).collect();
    }
    if let Some(l) = &p.location {
        ev.location = l.trim().chars().take(500).collect();
    }
    let span = ev.duration_days();
    if let Some(d) = p.date.as_deref().filter(|d| !d.trim().is_empty()) {
        ev.date = normalize_date(d).map_err(AppError::BadRequest)?;
        if p.end_date.is_none() {
            ev.end_date = add_days(&ev.date, span).unwrap_or_else(|| ev.date.clone());
        }
    }
    if ev.date.is_empty() {
        return Err(bad("date required: use YYYY-MM-DD (or \"today\"/\"tomorrow\")"));
    }
    let explicit_end = p.end_date.as_deref().is_some_and(|d| !d.trim().is_empty());
    match p.end_date.as_deref() {
        Some(d) if !d.trim().is_empty() => ev.end_date = normalize_date(d).map_err(AppError::BadRequest)?,
        Some(_) => ev.end_date = ev.date.clone(),
        None => {}
    }
    if ev.end_date.is_empty() || ev.end_date < ev.date {
        if explicit_end {
            return Err(bad("the event ends before it starts"));
        }
        ev.end_date = ev.date.clone();
    }
    if let Some(s) = &p.start_time {
        ev.start_time = normalize_time(s).map_err(AppError::BadRequest)?;
    }
    if let Some(s) = &p.end_time {
        ev.end_time = normalize_time(s).map_err(AppError::BadRequest)?;
    }
    if let Some(a) = p.all_day {
        ev.all_day = a;
    } else if p.start_time.as_deref().is_some_and(|s| !s.trim().is_empty()) {
        // Giving a start time makes an all-day event timed.
        ev.all_day = false;
    }
    if ev.all_day {
        ev.start_time.clear();
        ev.end_time.clear();
    } else if ev.start_time.is_empty() {
        ev.end_time.clear();
    } else if !ev.end_time.is_empty() && ev.end_date == ev.date {
        let (s, e) = (time_minutes(&ev.start_time).unwrap_or(0), time_minutes(&ev.end_time).unwrap_or(0));
        if e < s {
            if explicit_end {
                return Err(bad("the event ends before it starts"));
            }
            // "22:00 to 01:00": an overnight event ends the next day.
            ev.end_date = add_days(&ev.date, 1).unwrap_or_else(|| ev.date.clone());
        }
    }
    if let Some(r) = &p.rrule {
        if r.is_empty() {
            ev.rrule.clear();
            ev.exdates.clear();
        } else {
            if ev.is_override() {
                return Err(bad("a single occurrence cannot have its own recurrence; edit the whole series"));
            }
            let start = parse_date(&ev.date).ok_or_else(|| bad("invalid date"))?;
            let rule = Rule::parse(r).map_err(AppError::BadRequest)?.anchored(start);
            if let Some(u) = rule.until {
                if u < start {
                    return Err(bad("the recurrence ends before the event starts"));
                }
            }
            ev.rrule = rule.to_rrule();
        }
    }
    if let Some(r) = &p.reminders {
        let mut r: Vec<i64> = r.iter().map(|m| (*m).clamp(0, MAX_REMINDER_MINUTES)).collect();
        r.sort_unstable();
        r.dedup();
        r.truncate(MAX_REMINDERS);
        ev.reminders = r;
    }
    Ok(())
}

fn writable_calendar(db: &Db, uid: &str, id_or_name: &str) -> Result<Calendar, AppError> {
    let cal = resolve_calendar(db, uid, id_or_name)?;
    if cal.read_only {
        return Err(bad(format!("the calendar \"{}\" is read-only", cal.name)));
    }
    Ok(cal)
}

/// Mark rows changed: a remote calendar's resource waits for a push.
fn mark_changed(db: &Db, ev: &mut Event) -> Result<(), AppError> {
    ev.sequence += 1;
    let remote = !db
        .query(
            "SELECT 1 FROM calendar_calendars WHERE id = ?1 AND account_id IS NOT NULL AND account_id != ''",
            &[Value::text(&ev.calendar_id)],
        )?
        .is_empty();
    ev.dirty = remote;
    Ok(())
}

/// Record a remote resource deletion for the next sync.
fn tombstone(db: &Db, calendar_id: &str, href: &str, etag: &str) -> Result<(), AppError> {
    if href.is_empty() {
        return Ok(());
    }
    db.execute(
        "INSERT OR REPLACE INTO calendar_tombstones (calendar_id, href, etag) VALUES (?1, ?2, ?3)",
        &[Value::text(calendar_id), Value::text(href), Value::text(etag)],
    )?;
    Ok(())
}

/// Create an event. Timed events get a reminder 10 minutes before unless
/// the patch says otherwise.
pub fn create_event(db: &Db, uid: &str, p: &Patch) -> Result<Event, AppError> {
    let default_cal = ensure_default(db, uid)?;
    let cal = match p.calendar.as_deref().filter(|c| !c.trim().is_empty()) {
        Some(c) => writable_calendar(db, uid, c)?,
        None => writable_calendar(db, uid, &default_cal)?,
    };
    if p.title.as_deref().map(str::trim).unwrap_or("").is_empty() {
        return Err(bad("title required"));
    }
    let id = uuid::Uuid::new_v4().to_string();
    let mut ev = Event {
        id: id.clone(),
        user_id: uid.to_string(),
        calendar_id: cal.id.clone(),
        uid: id,
        ..Default::default()
    };
    apply_patch(&mut ev, p)?;
    if p.reminders.is_none() && !ev.all_day && !ev.start_time.is_empty() {
        ev.reminders = vec![10];
    }
    ev.sequence = -1;
    mark_changed(db, &mut ev)?;
    ev.save(db)?;
    crate::search::refresh(db, uid, [&ev.id]);
    Ok(ev)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    This,
    Following,
    All,
}

impl Scope {
    pub fn parse(s: Option<&str>) -> Result<Scope, AppError> {
        match s.map(|x| x.trim().to_ascii_lowercase()).as_deref() {
            None | Some("") | Some("all") | Some("series") | Some("every") => Ok(Scope::All),
            Some("this") | Some("one") | Some("occurrence") | Some("single") | Some("instance") => Ok(Scope::This),
            Some("following") | Some("future") | Some("this_and_following") | Some("thisandfuture") => Ok(Scope::Following),
            Some(other) => Err(bad(format!("unknown scope \"{other}\" (use this, following or all)"))),
        }
    }
}

/// The occurrence a scoped edit targets; defaults to the series' first date.
fn occurrence_or_first(master: &Event, occurrence: Option<&str>) -> Result<String, AppError> {
    match occurrence.filter(|o| !o.trim().is_empty()) {
        Some(o) => {
            let o = normalize_date(o).map_err(AppError::BadRequest)?;
            if o < master.date {
                return Err(bad("that occurrence is before the series starts"));
            }
            Ok(o)
        }
        None => Ok(master.date.clone()),
    }
}

/// Whether `date` is a real occurrence of the series (exdates included).
fn is_occurrence(master: &Event, date: &str) -> bool {
    let (Some(rule), Some(start), Some(d)) = (master.rule(), parse_date(&master.date), parse_date(date)) else {
        return false;
    };
    rule.expand(start, d, d, &[], 1).first() == Some(&d)
}

/// Update an event. For an occurrence of a recurring series, `scope` picks
/// what changes: `This` (an override for `occurrence`), `Following` (the
/// series splits at `occurrence`) or `All` (the master; a date change there
/// moves the whole series by the same number of days).
pub fn update_event(
    db: &Db,
    uid: &str,
    id: &str,
    occurrence: Option<&str>,
    scope: Scope,
    p: &Patch,
) -> Result<Event, AppError> {
    let before = get_event(db, uid, id)?.map(|e| e.parent_id).unwrap_or_default();
    let ev = update_event_at(db, uid, id, occurrence, scope, p)?;
    // A split series has a new master; an override's series changed too.
    crate::search::refresh(db, uid, [id, before.as_str(), ev.id.as_str(), ev.parent_id.as_str()]);
    Ok(ev)
}

fn update_event_at(
    db: &Db,
    uid: &str,
    id: &str,
    occurrence: Option<&str>,
    scope: Scope,
    p: &Patch,
) -> Result<Event, AppError> {
    ensure_default(db, uid)?;
    let target = get_event(db, uid, id)?.ok_or_else(|| AppError::NotFound("Event not found".into()))?;
    let cal = writable_calendar(db, uid, &target.calendar_id)?;

    // An override edited "this": just that row.
    if target.is_override() {
        let master = get_event(db, uid, &target.parent_id)?;
        if scope == Scope::This || master.is_none() {
            let mut ev = target.clone();
            if p.calendar.is_some() && master.is_none() {
                move_calendar(db, uid, &mut ev, p.calendar.as_deref().unwrap_or(""))?;
            }
            let mut q = p.clone();
            q.rrule = None;
            apply_patch(&mut ev, &q)?;
            mark_changed(db, &mut ev)?;
            ev.save(db)?;
            if let Some(mut m) = master {
                mark_changed(db, &mut m)?;
                m.save(db)?;
            }
            return Ok(ev);
        }
        // "following"/"all" from an override act on the master, anchored at
        // the occurrence the override replaces.
        let master = master.unwrap_or_else(|| target.clone());
        let rid = target.recurrence_id.clone();
        // The override's own dates are where the user saw it; translate the
        // patch into the occurrence's original frame.
        let mut q = p.clone();
        if let Some(d) = q.date.as_deref().filter(|d| !d.trim().is_empty()) {
            let new = normalize_date(d).map_err(AppError::BadRequest)?;
            let delta = days_between(&target.date, &new);
            q.date = add_days(&rid, delta);
        }
        return update_event_at(db, uid, &master.id, Some(&rid), scope, &q);
    }

    if !target.is_master() || scope == Scope::All {
        return update_all(db, uid, target, occurrence, p, &cal);
    }

    let occ = occurrence_or_first(&target, occurrence)?;
    if !is_occurrence(&target, &occ) {
        return Err(bad(format!("{occ} is not an occurrence of this event")));
    }
    match scope {
        Scope::This => {
            // An existing override for this date is edited in place.
            if let Some(existing) = overrides_of(db, &target.id)?.into_iter().find(|o| o.recurrence_id == occ) {
                return update_event_at(db, uid, &existing.id, None, Scope::This, p);
            }
            let mut ov = target.clone();
            ov.id = uuid::Uuid::new_v4().to_string();
            ov.parent_id = target.id.clone();
            ov.recurrence_id = occ.clone();
            ov.rrule.clear();
            ov.exdates.clear();
            ov.date = occ.clone();
            ov.end_date = add_days(&occ, target.duration_days()).unwrap_or_else(|| occ.clone());
            ov.href = target.href.clone();
            ov.etag = target.etag.clone();
            let mut q = p.clone();
            q.rrule = None;
            q.calendar = None;
            apply_patch(&mut ov, &q)?;
            mark_changed(db, &mut ov)?;
            ov.save(db)?;
            let mut m = target;
            mark_changed(db, &mut m)?;
            m.save(db)?;
            Ok(ov)
        }
        Scope::Following => {
            if occ == target.date {
                return update_all(db, uid, target, Some(&occ), p, &cal);
            }
            let new_master = split_series(db, uid, target, &occ)?;
            update_all(db, uid, new_master, Some(&occ), p, &cal)
        }
        Scope::All => unreachable!(),
    }
}

/// End `master` the day before `occ` and start a copy of it at `occ` (same
/// fields, a new id and uid). Overrides and exdates from `occ` on move to
/// the new series. Returns the new master.
fn split_series(db: &Db, uid: &str, mut master: Event, occ: &str) -> Result<Event, AppError> {
    let start = parse_date(&master.date).ok_or_else(|| bad("invalid date"))?;
    let occ_d = parse_date(occ).ok_or_else(|| bad("invalid date"))?;
    let mut rule = master.rule().ok_or_else(|| bad("not a recurring event"))?;
    let mut new_rule = rule.clone();
    if let Some(c) = rule.count {
        let before = rule.count_before(start, occ_d);
        new_rule.count = Some(c.saturating_sub(before).max(1));
    }
    rule.count = None;
    rule.until = occ_d.pred_opt();

    let mut new_master = master.clone();
    new_master.id = uuid::Uuid::new_v4().to_string();
    new_master.uid = new_master.id.clone();
    new_master.href.clear();
    new_master.etag.clear();
    new_master.date = occ.to_string();
    new_master.end_date = add_days(occ, master.duration_days()).unwrap_or_else(|| occ.to_string());
    new_master.rrule = new_rule.to_rrule();
    new_master.exdates = master.exdates.iter().filter(|d| d.as_str() >= occ).cloned().collect();
    new_master.sequence = -1;
    master.exdates.retain(|d| d.as_str() < occ);
    master.rrule = rule.to_rrule();
    mark_changed(db, &mut master)?;
    master.save(db)?;
    mark_changed(db, &mut new_master)?;
    new_master.save(db)?;
    for mut o in overrides_of(db, &master.id)? {
        if o.recurrence_id.as_str() >= occ {
            o.parent_id = new_master.id.clone();
            o.uid = new_master.uid.clone();
            o.href.clear();
            o.etag.clear();
            mark_changed(db, &mut o)?;
            o.save(db)?;
        }
    }
    let _ = uid;
    Ok(new_master)
}

/// Shift a rule's single weekday / month day along with a moved series.
fn shift_rule(rrule: &str, old: NaiveDate, new: NaiveDate) -> String {
    let Ok(mut rule) = Rule::parse(rrule) else { return rrule.to_string() };
    // Weekly days all move with the series ("Mon, Wed" moved a day later
    // becomes "Tue, Thu").
    let shift = (new - old).num_days().rem_euclid(7);
    if rule.freq == Freq::Weekly && shift != 0 && rule.by_day.iter().all(|b| b.nth == 0) {
        let mut days: Vec<ByDay> = rule
            .by_day
            .iter()
            .map(|b| {
                let mut w = b.weekday;
                for _ in 0..shift {
                    w = w.succ();
                }
                ByDay { nth: 0, weekday: w }
            })
            .collect();
        days.sort_by_key(|b| b.weekday.num_days_from_monday());
        rule.by_day = days;
    }
    if matches!(rule.freq, Freq::Monthly | Freq::Yearly) && rule.by_month_day.len() == 1 && rule.by_month_day[0] == old.day() as i32 {
        rule.by_month_day = vec![new.day() as i32];
    }
    if rule.freq == Freq::Yearly && rule.by_month.len() == 1 && rule.by_month[0] == old.month() {
        rule.by_month = vec![new.month()];
    }
    rule.to_rrule()
}

/// Update a plain event or a whole series. For a series, a new `date` is read
/// as "move the occurrence `occurrence` there", and the whole series moves by
/// the same number of days (exceptions with it).
fn update_all(
    db: &Db,
    uid: &str,
    mut ev: Event,
    occurrence: Option<&str>,
    p: &Patch,
    _cal: &Calendar,
) -> Result<Event, AppError> {
    let mut q = p.clone();
    let mut delta = 0i64;
    if ev.is_master() {
        let occ = occurrence_or_first(&ev, occurrence)?;
        if let Some(d) = q.date.as_deref().filter(|d| !d.trim().is_empty()) {
            let new = normalize_date(d).map_err(AppError::BadRequest)?;
            delta = days_between(&occ, &new);
            q.date = add_days(&ev.date, delta);
            if let Some(e) = q.end_date.as_deref().filter(|e| !e.trim().is_empty()) {
                let new_end = normalize_date(e).map_err(AppError::BadRequest)?;
                let span = days_between(&new, &new_end);
                q.end_date = q.date.as_deref().and_then(|d| add_days(d, span));
            }
        } else if let Some(e) = q.end_date.as_deref().filter(|e| !e.trim().is_empty()) {
            // A new end for the occurrence: same length for the series.
            let new_end = normalize_date(e).map_err(AppError::BadRequest)?;
            let span = days_between(&occ, &new_end);
            if span < 0 {
                return Err(bad("the event ends before it starts"));
            }
            q.end_date = add_days(&ev.date, span);
        }
    }
    if let Some(c) = q.calendar.take().filter(|c| !c.trim().is_empty()) {
        move_calendar(db, uid, &mut ev, &c)?;
    }
    let old_date = ev.date.clone();
    apply_patch(&mut ev, &q)?;
    if ev.is_master() && delta != 0 {
        if let (Some(o), Some(n)) = (parse_date(&old_date), parse_date(&ev.date)) {
            if q.rrule.is_none() {
                ev.rrule = shift_rule(&ev.rrule, o, n);
            }
        }
        ev.exdates = ev.exdates.iter().filter_map(|d| add_days(d, delta)).collect();
    }
    mark_changed(db, &mut ev)?;
    ev.save(db)?;
    if ev.is_master() || p.rrule.as_deref() == Some("") {
        for mut o in overrides_of(db, &ev.id)? {
            if ev.rrule.is_empty() {
                // The series became a single event: its exceptions go.
                db.execute("DELETE FROM calendar_events WHERE id = ?1", &[Value::text(&o.id)])?;
                continue;
            }
            if delta != 0 {
                o.recurrence_id = add_days(&o.recurrence_id, delta).unwrap_or(o.recurrence_id);
            }
            o.calendar_id = ev.calendar_id.clone();
            o.href = ev.href.clone();
            o.etag = ev.etag.clone();
            mark_changed(db, &mut o)?;
            o.save(db)?;
        }
    }
    Ok(ev)
}

/// Move a series (master + overrides) to another calendar.
fn move_calendar(db: &Db, uid: &str, ev: &mut Event, target: &str) -> Result<(), AppError> {
    let cal = writable_calendar(db, uid, target)?;
    if cal.id == ev.calendar_id {
        return Ok(());
    }
    if !ev.href.is_empty() {
        tombstone(db, &ev.calendar_id, &ev.href, &ev.etag)?;
    }
    ev.calendar_id = cal.id.clone();
    ev.href.clear();
    ev.etag.clear();
    db.execute(
        "UPDATE calendar_events SET calendar_id = ?1, href = '', etag = '' WHERE parent_id = ?2 AND user_id = ?3",
        &[Value::text(&cal.id), Value::text(&ev.id), Value::text(uid)],
    )?;
    Ok(())
}

/// What a delete removed, for the reply.
#[derive(Debug, Clone)]
pub struct Deleted {
    pub event_id: String,
    pub title: String,
    pub scope: Scope,
    pub occurrence_date: String,
}

/// Delete an event, one occurrence, or an occurrence and the rest.
pub fn delete_event(db: &Db, uid: &str, id: &str, occurrence: Option<&str>, scope: Scope) -> Result<Deleted, AppError> {
    let before = get_event(db, uid, id)?.map(|e| e.parent_id).unwrap_or_default();
    let d = delete_event_at(db, uid, id, occurrence, scope)?;
    crate::search::refresh(db, uid, [id, before.as_str(), d.event_id.as_str()]);
    Ok(d)
}

fn delete_event_at(db: &Db, uid: &str, id: &str, occurrence: Option<&str>, scope: Scope) -> Result<Deleted, AppError> {
    ensure_default(db, uid)?;
    let target = get_event(db, uid, id)?.ok_or_else(|| AppError::NotFound("Event not found".into()))?;
    writable_calendar(db, uid, &target.calendar_id)?;
    let title = target.title.clone();

    if target.is_override() {
        if let Some(master) = get_event(db, uid, &target.parent_id)? {
            if scope == Scope::This {
                db.execute("DELETE FROM calendar_events WHERE id = ?1", &[Value::text(&target.id)])?;
                let mut m = master;
                if !m.exdates.contains(&target.recurrence_id) {
                    m.exdates.push(target.recurrence_id.clone());
                    m.exdates.sort();
                }
                mark_changed(db, &mut m)?;
                m.save(db)?;
                return Ok(Deleted { event_id: target.id, title, scope, occurrence_date: target.recurrence_id });
            }
            return delete_event_at(db, uid, &master.id, Some(&target.recurrence_id), scope);
        }
        // An orphan override is a plain event.
    }

    if !target.is_master() || scope == Scope::All {
        db.execute("DELETE FROM calendar_events WHERE parent_id = ?1 AND user_id = ?2", &[Value::text(&target.id), Value::text(uid)])?;
        db.execute("DELETE FROM calendar_events WHERE id = ?1 AND user_id = ?2", &[Value::text(&target.id), Value::text(uid)])?;
        // Other rows of the same resource (orphans) keep it alive remotely.
        if resource_rows(db, &target.calendar_id, &target.uid)?.is_empty() {
            tombstone(db, &target.calendar_id, &target.href, &target.etag)?;
        }
        return Ok(Deleted { event_id: target.id.clone(), title, scope: Scope::All, occurrence_date: target.date });
    }

    let occ = occurrence_or_first(&target, occurrence)?;
    match scope {
        Scope::This => {
            let mut m = target;
            for o in overrides_of(db, &m.id)? {
                if o.recurrence_id == occ {
                    db.execute("DELETE FROM calendar_events WHERE id = ?1", &[Value::text(&o.id)])?;
                }
            }
            if !m.exdates.contains(&occ) {
                m.exdates.push(occ.clone());
                m.exdates.sort();
            }
            mark_changed(db, &mut m)?;
            m.save(db)?;
            Ok(Deleted { event_id: m.id, title, scope, occurrence_date: occ })
        }
        Scope::Following => {
            if occ <= target.date {
                return delete_event_at(db, uid, &target.id, None, Scope::All);
            }
            let mut m = target;
            let mut rule = m.rule().ok_or_else(|| bad("not a recurring event"))?;
            rule.count = None;
            rule.until = parse_date(&occ).and_then(|d| d.pred_opt());
            m.rrule = rule.to_rrule();
            m.exdates.retain(|d| d.as_str() < occ.as_str());
            for o in overrides_of(db, &m.id)? {
                if o.recurrence_id.as_str() >= occ.as_str() {
                    db.execute("DELETE FROM calendar_events WHERE id = ?1", &[Value::text(&o.id)])?;
                }
            }
            mark_changed(db, &mut m)?;
            m.save(db)?;
            Ok(Deleted { event_id: m.id, title, scope, occurrence_date: occ })
        }
        Scope::All => unreachable!(),
    }
}

/* ── Bulk writes: ICS import and CalDAV pull ───────────────── */

/// How a resource write treats sync state.
#[derive(Debug, Clone)]
pub enum Origin {
    /// From an ICS file: existing href/etag are kept; a remote calendar's
    /// rows wait for a push.
    Import,
    /// From the server: the resource's href and etag, nothing to push.
    Remote { href: String, etag: String },
}

/// Write `rows` (already linked master/overrides, from `ics::to_rows`) into
/// their calendar, one UID at a time: rows already stored under the same
/// UID are replaced (their ids kept where the occurrence matches), so a
/// re-import updates instead of duplicating. Returns (created, updated).
pub fn write_resources(db: &Db, uid: &str, calendar_id: &str, rows: Vec<Event>, origin: &Origin) -> Result<(usize, usize), AppError> {
    let remote_cal = get_calendar(db, uid, calendar_id)?.map(|c| c.is_remote()).unwrap_or(false);
    let mut groups: Vec<(String, Vec<Event>)> = Vec::new();
    for r in rows {
        match groups.iter_mut().find(|(u, _)| *u == r.uid) {
            Some((_, g)) => g.push(r),
            None => groups.push((r.uid.clone(), vec![r])),
        }
    }
    let (mut created, mut updated) = (0, 0);
    let mut touched: Vec<String> = Vec::new();
    for (ical_uid, mut group) in groups {
        let existing = resource_rows(db, calendar_id, &ical_uid)?;
        let keep_href = existing.first().map(|e| (e.href.clone(), e.etag.clone())).unwrap_or_default();
        if existing.is_empty() { created += 1 } else { updated += 1 }
        // Keep ids stable: the master keeps the master's id, an override the
        // id of the override for the same occurrence.
        let mut remap: HashMap<String, String> = HashMap::new();
        for r in &group {
            let old = existing.iter().find(|e| e.recurrence_id == r.recurrence_id && e.parent_id.is_empty() == r.parent_id.is_empty());
            if let Some(o) = old {
                remap.insert(r.id.clone(), o.id.clone());
            }
        }
        for r in group.iter_mut() {
            if let Some(n) = remap.get(&r.id) {
                r.id = n.clone();
            }
            if let Some(n) = remap.get(&r.parent_id) {
                r.parent_id = n.clone();
            }
            r.user_id = uid.to_string();
            r.calendar_id = calendar_id.to_string();
            match origin {
                Origin::Import => {
                    r.href = keep_href.0.clone();
                    r.etag = keep_href.1.clone();
                    r.dirty = remote_cal;
                }
                Origin::Remote { href, etag } => {
                    r.href = href.clone();
                    r.etag = etag.clone();
                    r.dirty = false;
                }
            }
        }
        let kept: HashSet<&str> = group.iter().map(|r| r.id.as_str()).collect();
        for e in &existing {
            if !kept.contains(e.id.as_str()) {
                db.execute("DELETE FROM calendar_events WHERE id = ?1", &[Value::text(&e.id)])?;
                touched.push(e.id.clone());
            }
        }
        for r in &group {
            r.save(db)?;
            touched.push(r.id.clone());
        }
    }
    // One batch for the whole import or pull.
    crate::search::refresh(db, uid, touched);
    Ok((created, updated))
}

/* ── Occurrences over a range ──────────────────────────────── */

/// One concrete appearance of an event in the calendar.
#[derive(Debug, Clone)]
pub struct Occurrence {
    pub event: Event,
    /// Where this occurrence starts and ends (dates, inclusive).
    pub date: String,
    pub end_date: String,
    /// The series date this occurrence stands for (RECURRENCE-ID); equals
    /// `date` for plain events.
    pub occurrence_date: String,
    /// The event belongs to a series (a master's occurrence or an override).
    pub recurring: bool,
}

impl Occurrence {
    pub fn to_json(&self, cal: Option<&Calendar>) -> Json {
        let mut v = self.event.to_json();
        let o = v.as_object_mut().expect("object");
        o.insert("date".into(), json!(self.date));
        o.insert("end_date".into(), json!(self.end_date));
        o.insert("occurrence_date".into(), json!(self.occurrence_date));
        o.insert("recurring".into(), json!(self.recurring));
        o.insert("exception".into(), json!(self.event.is_override()));
        o.insert("kind".into(), json!("event"));
        o.insert("multi_day".into(), json!(self.end_date != self.date));
        if let Some(c) = cal {
            o.insert("color".into(), json!(c.color));
            o.insert("calendar_name".into(), json!(c.name));
            o.insert("read_only".into(), json!(c.read_only));
        }
        v
    }

    /// Minutes from the occurrence's start date midnight to its start.
    pub fn start_minutes(&self) -> i64 {
        if self.event.all_day {
            0
        } else {
            time_minutes(&self.event.start_time).unwrap_or(0)
        }
    }
}

/// Options for a range query.
#[derive(Debug, Clone, Default)]
pub struct RangeQuery {
    pub from: String,
    pub to: String,
    /// Only these calendars (ids); empty = all.
    pub calendars: Vec<String>,
    pub include_hidden: bool,
    pub limit: usize,
    /// Case-insensitive text filter on title, description and location.
    pub search: Option<String>,
}

/// All occurrences overlapping `[from, to]`, sorted by start.
pub fn occurrences(db: &Db, uid: &str, q: &RangeQuery) -> Result<Vec<Occurrence>, AppError> {
    ensure_default(db, uid)?;
    let from_d = parse_date(&q.from).ok_or_else(|| bad("invalid from date"))?;
    let to_d = parse_date(&q.to).ok_or_else(|| bad("invalid to date"))?;
    if to_d < from_d {
        return Err(bad("the range ends before it starts"));
    }
    let limit = if q.limit == 0 { 2000 } else { q.limit };
    let cals: HashMap<String, Calendar> = list_calendars(db, uid)?.into_iter().map(|c| (c.id.clone(), c)).collect();
    let visible = |cal_id: &str| -> bool {
        if !q.calendars.is_empty() && !q.calendars.iter().any(|c| c == cal_id) {
            return false;
        }
        q.include_hidden || !cals.get(cal_id).map(|c| c.hidden).unwrap_or(false)
    };
    let rows = db.query(
        &format!(
            "SELECT {EVENT_COLS} FROM calendar_events WHERE user_id = ?1 AND date <= ?3 AND \
             (rrule != '' OR (CASE WHEN end_date > date THEN end_date ELSE date END) >= ?2)"
        ),
        &[Value::text(uid), Value::text(&q.from), Value::text(&q.to)],
    )?;
    let events: Vec<Event> = rows.iter().map(|r| event_from_row(r)).collect();
    // Overrides replace their master's occurrence wherever they moved to.
    let mut replaced: HashMap<String, Vec<NaiveDate>> = HashMap::new();
    for r in db.query(
        "SELECT parent_id, recurrence_id FROM calendar_events WHERE user_id = ?1 AND parent_id != ''",
        &[Value::text(uid)],
    )? {
        if let Some(d) = parse_date(&as_text(&r[1])) {
            replaced.entry(as_text(&r[0])).or_default().push(d);
        }
    }
    let needle = q.search.as_deref().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty());

    let mut out = Vec::new();
    for ev in events {
        if !visible(&ev.calendar_id) {
            continue;
        }
        if let Some(n) = &needle {
            let hay = format!("{} {} {}", ev.title, ev.description, ev.location).to_lowercase();
            if !hay.contains(n) {
                continue;
            }
        }
        let span = ev.duration_days();
        if ev.is_master() {
            let (Some(rule), Some(start)) = (ev.rule(), parse_date(&ev.date)) else { continue };
            let mut excluded: Vec<NaiveDate> = ev.exdates.iter().filter_map(|d| parse_date(d)).collect();
            if let Some(r) = replaced.get(&ev.id) {
                excluded.extend(r.iter().copied());
            }
            let from_shifted = from_d - chrono::Duration::days(span);
            for d in rule.expand(start, from_shifted, to_d, &excluded, limit) {
                let date = fmt_date(d);
                let end = add_days(&date, span).unwrap_or_else(|| date.clone());
                out.push(Occurrence { event: ev.clone(), occurrence_date: date.clone(), date, end_date: end, recurring: true });
            }
        } else {
            let recurring = ev.is_override();
            let occurrence_date = if recurring { ev.recurrence_id.clone() } else { ev.date.clone() };
            out.push(Occurrence {
                date: ev.date.clone(),
                end_date: ev.end_date.clone(),
                occurrence_date,
                recurring,
                event: ev,
            });
        }
    }
    out.sort_by(|a, b| {
        a.date
            .cmp(&b.date)
            .then(b.event.all_day.cmp(&a.event.all_day))
            .then(a.start_minutes().cmp(&b.start_minutes()))
            .then(a.event.title.to_lowercase().cmp(&b.event.title.to_lowercase()))
    });
    out.truncate(limit);
    Ok(out)
}

/// The calendar each occurrence belongs to, for JSON output.
pub fn occurrences_json(db: &Db, uid: &str, occ: &[Occurrence]) -> Result<Vec<Json>, AppError> {
    let cals: HashMap<String, Calendar> = list_calendars(db, uid)?.into_iter().map(|c| (c.id.clone(), c)).collect();
    Ok(occ.iter().map(|o| o.to_json(cals.get(&o.event.calendar_id))).collect())
}

/// One entry per day an occurrence covers, inside `[from, to]` (the shape the
/// clock popover and older callers read: they group events by `date`).
/// The first day keeps the start time, the last the end time, days in
/// between read as all-day.
pub fn split_by_day(items: &[Json], from: &str, to: &str) -> Vec<Json> {
    let mut out = Vec::new();
    for v in items {
        let date = v["date"].as_str().unwrap_or_default().to_string();
        let end = v["end_date"].as_str().unwrap_or_default().to_string();
        if end.is_empty() || end == date {
            out.push(v.clone());
            continue;
        }
        let all_day = v["all_day"].as_bool().unwrap_or(false);
        let mut day = date.clone();
        let mut guard = 0;
        while day <= end && guard < 400 {
            guard += 1;
            if day.as_str() >= from && day.as_str() <= to {
                let mut e = v.clone();
                let o = e.as_object_mut().expect("object");
                o.insert("date".into(), json!(day));
                o.insert("span_start".into(), json!(date));
                o.insert("span_end".into(), json!(end));
                if !all_day {
                    if day != date && day != end {
                        o.insert("all_day".into(), json!(true));
                        o.insert("start_time".into(), json!(""));
                        o.insert("end_time".into(), json!(""));
                    } else if day == date {
                        o.insert("end_time".into(), json!(""));
                    } else {
                        let end_time = v["end_time"].as_str().unwrap_or_default().to_string();
                        o.insert("start_time".into(), json!("00:00"));
                        o.insert("end_time".into(), json!(end_time));
                    }
                }
                out.push(e);
            }
            day = match add_days(&day, 1) {
                Some(d) => d,
                None => break,
            };
        }
    }
    out
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A fresh database with the plugin's migrations applied.
    pub fn test_db() -> Db {
        let dir = std::env::temp_dir().join(format!("cal-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = Db::open(&format!("sqlite://{}", dir.join("t.db").display())).unwrap();
        for sql in [
            include_str!("../migrations/001_init.sql"),
            include_str!("../migrations/002_calendars_recurrence_sync.sql"),
        ] {
            let body: String = sql.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
            for stmt in body.split(';') {
                if !stmt.trim().is_empty() {
                    db.execute(stmt, &[]).unwrap();
                }
            }
        }
        db
    }

    fn patch(v: Json) -> Patch {
        Patch::from_json(&v).unwrap()
    }

    fn range(db: &Db, from: &str, to: &str) -> Vec<(String, String)> {
        occurrences(db, "u", &RangeQuery { from: from.into(), to: to.into(), ..Default::default() })
            .unwrap()
            .into_iter()
            .map(|o| (o.date, o.event.title))
            .collect()
    }

    #[test]
    fn legacy_rows_get_the_default_calendar() {
        let db = test_db();
        db.execute(
            "INSERT INTO calendar_events (id, user_id, title, date, start_time) VALUES ('old', 'legacy', 'Old', '2026-12-05', '09:00')",
            &[],
        )
        .unwrap();
        let def = ensure_default(&db, "legacy").unwrap();
        let ev = get_event(&db, "legacy", "old").unwrap().unwrap();
        assert_eq!(ev.calendar_id, def);
        assert_eq!(ev.end_date, "2026-12-05");
        let n = occurrences(&db, "legacy", &RangeQuery { from: "2026-12-01".into(), to: "2026-12-31".into(), ..Default::default() }).unwrap();
        assert_eq!(n.len(), 1);
    }

    #[test]
    fn multi_day_and_overnight() {
        let db = test_db();
        let ev = create_event(&db, "u", &patch(json!({"title":"Trip","date":"2026-12-30","end_date":"2027-01-02","all_day":true}))).unwrap();
        assert_eq!(ev.end_date, "2027-01-02");
        assert!(ev.reminders.is_empty());
        assert_eq!(range(&db, "2027-01-01", "2027-01-31").len(), 1);
        let night = create_event(&db, "u", &patch(json!({"title":"Night","date":"2026-12-05","start_time":"22:00","end_time":"01:00"}))).unwrap();
        assert_eq!(night.end_date, "2026-12-06");
        assert_eq!(night.reminders, vec![10]);
        assert!(create_event(&db, "u", &patch(json!({"title":"Bad","date":"2026-12-05","end_date":"2026-12-04"}))).is_err());
        let items = occurrences_json(&db, "u", &occurrences(&db, "u", &RangeQuery { from: "2026-12-29".into(), to: "2027-01-01".into(), ..Default::default() }).unwrap()).unwrap();
        let split = split_by_day(&items, "2026-12-29", "2027-01-01");
        assert_eq!(split.len(), 3);
        assert_eq!(split[2]["date"], "2027-01-01");
    }

    #[test]
    fn recurring_scopes() {
        let db = test_db();
        let ev = create_event(&db, "u", &patch(json!({"title":"Gym","date":"2026-12-07","start_time":"18:00","end_time":"19:00",
            "recurrence":{"freq":"weekly","byday":["MO","WE"]}}))).unwrap();
        assert_eq!(ev.rrule, "FREQ=WEEKLY;BYDAY=MO,WE");
        assert_eq!(range(&db, "2026-12-07", "2026-12-20").len(), 4);

        // This occurrence: moved to Thursday.
        let ov = update_event(&db, "u", &ev.id, Some("2026-12-09"), Scope::This, &patch(json!({"date":"2026-12-10","title":"Gym (moved)"}))).unwrap();
        assert_eq!(ov.parent_id, ev.id);
        assert_eq!(ov.recurrence_id, "2026-12-09");
        let r = range(&db, "2026-12-07", "2026-12-13");
        assert_eq!(r, [("2026-12-07".into(), "Gym".into()), ("2026-12-10".into(), "Gym (moved)".into())]);

        // Delete one occurrence.
        delete_event(&db, "u", &ev.id, Some("2026-12-14"), Scope::This).unwrap();
        assert_eq!(range(&db, "2026-12-14", "2026-12-20"), [("2026-12-16".into(), "Gym".into())]);

        // This and following: new title from Dec 21.
        let nm = update_event(&db, "u", &ev.id, Some("2026-12-21"), Scope::Following, &patch(json!({"title":"Gym 2"}))).unwrap();
        assert_ne!(nm.id, ev.id);
        let old = get_event(&db, "u", &ev.id).unwrap().unwrap();
        assert!(old.rrule.contains("UNTIL=20261220"), "{}", old.rrule);
        let r = range(&db, "2026-12-14", "2026-12-24");
        assert_eq!(r, [("2026-12-16".into(), "Gym".into()), ("2026-12-21".into(), "Gym 2".into()), ("2026-12-23".into(), "Gym 2".into())]);

        // All: move the second series by one day (Mon/Wed -> Tue/Thu).
        update_event(&db, "u", &nm.id, Some("2026-12-23"), Scope::All, &patch(json!({"date":"2026-12-24"}))).unwrap();
        let moved = get_event(&db, "u", &nm.id).unwrap().unwrap();
        assert_eq!(moved.date, "2026-12-22");

        // Delete following.
        delete_event(&db, "u", &ev.id, Some("2026-12-09"), Scope::Following).unwrap();
        assert!(get_event(&db, "u", &ov.id).unwrap().is_none(), "overrides after the cut go");
        assert_eq!(range(&db, "2026-12-07", "2026-12-20"), [("2026-12-07".into(), "Gym".into())]);

        // Delete all.
        delete_event(&db, "u", &nm.id, None, Scope::All).unwrap();
        assert!(range(&db, "2026-12-21", "2027-01-31").is_empty());
    }

    #[test]
    fn calendars_and_hidden() {
        let db = test_db();
        let work = create_calendar(&db, "u", "Work", Some("#F00")).unwrap();
        assert_eq!(work.color, "#ff0000");
        create_event(&db, "u", &patch(json!({"title":"Standup","date":"2026-12-07","calendar":"work"}))).unwrap();
        assert_eq!(range(&db, "2026-12-01", "2026-12-31").len(), 1);
        update_calendar(&db, "u", &work.id, None, None, Some(true)).unwrap();
        assert!(range(&db, "2026-12-01", "2026-12-31").is_empty());
        let def = ensure_default(&db, "u").unwrap();
        assert!(delete_calendar(&db, "u", &def).is_err());
        delete_calendar(&db, "u", &work.id).unwrap();
        assert_eq!(list_calendars(&db, "u").unwrap().len(), 1);
    }

    #[test]
    fn reminder_spellings() {
        assert_eq!(parse_reminders(&json!(["at time", "10m", "1h", "2 days", {"value":1,"unit":"week"}])).unwrap(), vec![0, 10, 60, 2880, 10080]);
        assert_eq!(parse_reminders(&json!("none")).unwrap(), Vec::<i64>::new());
        assert!(parse_reminders(&json!(-5)).is_err());
    }
}
