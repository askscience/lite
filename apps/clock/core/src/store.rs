//! The clock's data: alarms, timers, timer presets, world-clock cities and
//! rings (an alarm or timer that went off and is waiting for Stop/Snooze).
//!
//! Every function takes the database and "now" explicitly, so the scheduler,
//! the routes and the tools share one implementation and the tests can drive
//! time by hand. Times are epoch milliseconds (the SDK's database values have
//! no floating point type).

use chrono::{DateTime, TimeZone, Utc};
use serde_json::{json, Value as Json};
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_text};

use crate::time::{days_list, days_summary, next_fire};

pub const SOUNDS: [&str; 5] = ["classic", "chime", "digital", "gentle", "bell"];
pub const DEFAULT_ALARM_SOUND: &str = "classic";
pub const DEFAULT_TIMER_SOUND: &str = "chime";

/// A ring older than this stops ringing by itself (marked `missed`).
pub const RING_TTL_MS: i64 = 30 * 60_000;
/// After a restart, an alarm or timer that came due while the plugin was down
/// still rings if it is at most this late; older ones are only rescheduled.
pub const CATCH_UP_MS: i64 = 15 * 60_000;

const MAX_ALARMS: i64 = 100;
const MAX_TIMERS: i64 = 50;
const MAX_PRESETS: i64 = 30;
const MAX_CITIES: i64 = 50;
/// Longest timer: 99 hours.
pub const MAX_TIMER_MS: i64 = 99 * 3_600_000;

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

fn opt_int(v: &Value) -> Option<i64> {
    match v {
        Value::Int(n) => Some(*n),
        _ => None,
    }
}

fn opt_value(v: Option<i64>) -> Value {
    v.map(Value::Int).unwrap_or(Value::Null)
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

pub fn clean_label(s: &str) -> String {
    s.trim().chars().filter(|c| !c.is_control()).take(80).collect()
}

pub fn clean_sound(s: Option<&str>, default: &str) -> String {
    match s.map(|s| s.trim().to_lowercase()) {
        Some(s) if SOUNDS.contains(&s.as_str()) => s,
        _ => default.to_string(),
    }
}

fn count(db: &Db, table: &str, uid: &str) -> Result<i64, AppError> {
    let rows = db.query(&format!("SELECT COUNT(*) FROM {table} WHERE user_id = ?1"), &[Value::text(uid)])?;
    Ok(rows.first().map(|r| as_int(&r[0])).unwrap_or(0))
}

/* ── Alarms ──────────────────────────────────────────────────── */

#[derive(Debug, Clone)]
pub struct Alarm {
    pub id: String,
    pub hour: u32,
    pub minute: u32,
    pub days: i64,
    pub label: String,
    pub sound: String,
    pub snooze_min: i64,
    pub enabled: bool,
    pub next_at: Option<i64>,
    pub snoozed_until: Option<i64>,
}

const ALARM_COLS: &str = "id, hour, minute, days, label, sound, snooze_min, enabled, next_at, snoozed_until";

impl Alarm {
    fn from_row(r: &[Value]) -> Self {
        Self {
            id: as_text(&r[0]),
            hour: as_int(&r[1]) as u32,
            minute: as_int(&r[2]) as u32,
            days: as_int(&r[3]),
            label: as_text(&r[4]),
            sound: as_text(&r[5]),
            snooze_min: as_int(&r[6]),
            enabled: as_int(&r[7]) != 0,
            next_at: opt_int(&r[8]),
            snoozed_until: opt_int(&r[9]),
        }
    }

    pub fn time(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }

    pub fn json(&self) -> Json {
        json!({
            "id": self.id,
            "time": self.time(),
            "hour": self.hour,
            "minute": self.minute,
            "days": self.days,
            "days_list": days_list(self.days),
            "repeat": days_summary(self.days),
            "label": self.label,
            "sound": self.sound,
            "snooze_minutes": self.snooze_min,
            "enabled": self.enabled,
            "next_at": self.next_at,
            "snoozed_until": self.snoozed_until,
        })
    }
}

/// What a create or an update may set; `None` keeps the current value.
#[derive(Debug, Default, Clone)]
pub struct AlarmPatch {
    pub hour: Option<u32>,
    pub minute: Option<u32>,
    pub days: Option<i64>,
    pub label: Option<String>,
    pub sound: Option<String>,
    pub snooze_min: Option<i64>,
    pub enabled: Option<bool>,
    /// Drop a pending snooze.
    pub cancel_snooze: bool,
}

pub fn list_alarms(db: &Db, uid: &str) -> Result<Vec<Alarm>, AppError> {
    let rows = db.query(
        &format!("SELECT {ALARM_COLS} FROM clock_alarms WHERE user_id = ?1 ORDER BY hour, minute, created_at"),
        &[Value::text(uid)],
    )?;
    Ok(rows.iter().map(|r| Alarm::from_row(r)).collect())
}

pub fn get_alarm(db: &Db, uid: &str, id: &str) -> Result<Alarm, AppError> {
    let rows = db.query(
        &format!("SELECT {ALARM_COLS} FROM clock_alarms WHERE user_id = ?1 AND id = ?2"),
        &[Value::text(uid), Value::text(id)],
    )?;
    rows.first().map(|r| Alarm::from_row(r)).ok_or_else(|| AppError::NotFound("Alarm not found".into()))
}

/// Find an alarm by id, by label (case-insensitive) or by its time ("07:00").
pub fn resolve_alarm(db: &Db, uid: &str, key: &str) -> Result<Option<Alarm>, AppError> {
    let key = key.trim();
    if key.is_empty() {
        return Ok(None);
    }
    let alarms = list_alarms(db, uid)?;
    if let Some(a) = alarms.iter().find(|a| a.id == key) {
        return Ok(Some(a.clone()));
    }
    let folded = key.to_lowercase();
    if let Some(a) = alarms.iter().find(|a| !a.label.is_empty() && a.label.to_lowercase() == folded) {
        return Ok(Some(a.clone()));
    }
    if let Some((h, m)) = crate::time::parse_clock_time(key) {
        if let Some(a) = alarms.iter().find(|a| a.hour == h && a.minute == m) {
            return Ok(Some(a.clone()));
        }
    }
    Ok(None)
}

pub fn create_alarm<Tz: TimeZone>(db: &Db, uid: &str, p: AlarmPatch, now: &DateTime<Tz>) -> Result<Alarm, AppError> {
    if count(db, "clock_alarms", uid)? >= MAX_ALARMS {
        return Err(AppError::BadRequest(format!("at most {MAX_ALARMS} alarms")));
    }
    let hour = p.hour.ok_or_else(|| AppError::BadRequest("time required".into()))?;
    let minute = p.minute.unwrap_or(0);
    if hour > 23 || minute > 59 {
        return Err(AppError::BadRequest("invalid time".into()));
    }
    let days = p.days.unwrap_or(0) & crate::time::EVERY_DAY;
    let enabled = p.enabled.unwrap_or(true);
    let next_at = if enabled { next_fire(now, hour, minute, days).map(|d| d.timestamp_millis()) } else { None };
    let id = new_id();
    let ts = now.timestamp_millis();
    db.execute(
        "INSERT INTO clock_alarms (id, user_id, hour, minute, days, label, sound, snooze_min, enabled, next_at, created_at, updated_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
        &[
            Value::text(&id),
            Value::text(uid),
            Value::Int(hour as i64),
            Value::Int(minute as i64),
            Value::Int(days),
            Value::text(clean_label(p.label.as_deref().unwrap_or(""))),
            Value::text(clean_sound(p.sound.as_deref(), DEFAULT_ALARM_SOUND)),
            Value::Int(p.snooze_min.unwrap_or(10).clamp(1, 60)),
            Value::Int(enabled as i64),
            opt_value(next_at),
            Value::Int(ts),
        ],
    )?;
    get_alarm(db, uid, &id)
}

pub fn update_alarm<Tz: TimeZone>(db: &Db, uid: &str, id: &str, p: AlarmPatch, now: &DateTime<Tz>) -> Result<Alarm, AppError> {
    let cur = get_alarm(db, uid, id)?;
    let hour = p.hour.unwrap_or(cur.hour);
    let minute = p.minute.unwrap_or(if p.hour.is_some() { 0 } else { cur.minute });
    if hour > 23 || minute > 59 {
        return Err(AppError::BadRequest("invalid time".into()));
    }
    let days = p.days.map(|d| d & crate::time::EVERY_DAY).unwrap_or(cur.days);
    let enabled = p.enabled.unwrap_or(cur.enabled);
    let next_at = if enabled { next_fire(now, hour, minute, days).map(|d| d.timestamp_millis()) } else { None };
    // Switching an alarm off, or editing it, drops a pending snooze.
    let snoozed_until = if p.cancel_snooze || !enabled || p.hour.is_some() || p.days.is_some() { None } else { cur.snoozed_until };
    db.execute(
        "UPDATE clock_alarms SET hour = ?1, minute = ?2, days = ?3, label = ?4, sound = ?5, snooze_min = ?6, \
         enabled = ?7, next_at = ?8, snoozed_until = ?9, updated_at = ?10 WHERE id = ?11 AND user_id = ?12",
        &[
            Value::Int(hour as i64),
            Value::Int(minute as i64),
            Value::Int(days),
            Value::text(p.label.as_deref().map(clean_label).unwrap_or(cur.label)),
            Value::text(match p.sound.as_deref() {
                Some(s) => clean_sound(Some(s), &cur.sound),
                None => cur.sound,
            }),
            Value::Int(p.snooze_min.unwrap_or(cur.snooze_min).clamp(1, 60)),
            Value::Int(enabled as i64),
            opt_value(next_at),
            opt_value(snoozed_until),
            Value::Int(now.timestamp_millis()),
            Value::text(id),
            Value::text(uid),
        ],
    )?;
    get_alarm(db, uid, id)
}

pub fn delete_alarm(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    let n = db.execute("DELETE FROM clock_alarms WHERE id = ?1 AND user_id = ?2", &[Value::text(id), Value::text(uid)])?;
    if n == 0 {
        return Err(AppError::NotFound("Alarm not found".into()));
    }
    db.execute(
        "UPDATE clock_rings SET state = 'dismissed', ended_at = ?1 WHERE ref_id = ?2 AND user_id = ?3 AND state = 'ringing'",
        &[Value::Int(now_ms()), Value::text(id), Value::text(uid)],
    )?;
    Ok(())
}

/* ── Timers ──────────────────────────────────────────────────── */

#[derive(Debug, Clone)]
pub struct Timer {
    pub id: String,
    pub label: String,
    pub duration_ms: i64,
    /// `running`, `paused` or `done`.
    pub state: String,
    pub ends_at: Option<i64>,
    pub remaining_ms: i64,
    pub sound: String,
    pub created_at: i64,
    pub done_at: Option<i64>,
}

const TIMER_COLS: &str = "id, label, duration_ms, state, ends_at, remaining_ms, sound, created_at, done_at";

impl Timer {
    fn from_row(r: &[Value]) -> Self {
        Self {
            id: as_text(&r[0]),
            label: as_text(&r[1]),
            duration_ms: as_int(&r[2]),
            state: as_text(&r[3]),
            ends_at: opt_int(&r[4]),
            remaining_ms: as_int(&r[5]),
            sound: as_text(&r[6]),
            created_at: as_int(&r[7]),
            done_at: opt_int(&r[8]),
        }
    }

    pub fn remaining(&self, now: i64) -> i64 {
        match (self.state.as_str(), self.ends_at) {
            ("running", Some(end)) => (end - now).max(0),
            ("done", _) => 0,
            _ => self.remaining_ms.max(0),
        }
    }

    pub fn json(&self, now: i64) -> Json {
        json!({
            "id": self.id,
            "label": self.label,
            "duration_ms": self.duration_ms,
            "state": self.state,
            "ends_at": self.ends_at,
            "remaining_ms": self.remaining(now),
            "remaining": crate::time::human_span(self.remaining(now)),
            "sound": self.sound,
            "created_at": self.created_at,
            "done_at": self.done_at,
        })
    }
}

pub fn list_timers(db: &Db, uid: &str) -> Result<Vec<Timer>, AppError> {
    let rows = db.query(
        &format!("SELECT {TIMER_COLS} FROM clock_timers WHERE user_id = ?1 ORDER BY created_at"),
        &[Value::text(uid)],
    )?;
    Ok(rows.iter().map(|r| Timer::from_row(r)).collect())
}

pub fn get_timer(db: &Db, uid: &str, id: &str) -> Result<Timer, AppError> {
    let rows = db.query(
        &format!("SELECT {TIMER_COLS} FROM clock_timers WHERE user_id = ?1 AND id = ?2"),
        &[Value::text(uid), Value::text(id)],
    )?;
    rows.first().map(|r| Timer::from_row(r)).ok_or_else(|| AppError::NotFound("Timer not found".into()))
}

/// Find a timer by id or label; with neither, the only timer that is not done.
pub fn resolve_timer(db: &Db, uid: &str, key: Option<&str>) -> Result<Option<Timer>, AppError> {
    let timers = list_timers(db, uid)?;
    match key.map(str::trim).filter(|k| !k.is_empty()) {
        Some(key) => {
            let folded = key.to_lowercase();
            Ok(timers
                .iter()
                .find(|t| t.id == key)
                .or_else(|| timers.iter().find(|t| t.label.to_lowercase() == folded))
                .or_else(|| timers.iter().find(|t| !t.label.is_empty() && t.label.to_lowercase().contains(&folded)))
                .cloned())
        }
        None => {
            let live: Vec<&Timer> = timers.iter().filter(|t| t.state != "done").collect();
            Ok(if live.len() == 1 { Some(live[0].clone()) } else { None })
        }
    }
}

pub fn create_timer(db: &Db, uid: &str, label: &str, duration_ms: i64, sound: Option<&str>, now: i64) -> Result<Timer, AppError> {
    if !(1000..=MAX_TIMER_MS).contains(&duration_ms) {
        return Err(AppError::BadRequest("a timer lasts from 1 second to 99 hours".into()));
    }
    // Finished timers do not count against the limit: drop the oldest ones.
    if count(db, "clock_timers", uid)? >= MAX_TIMERS {
        db.execute(
            "DELETE FROM clock_timers WHERE id IN (SELECT id FROM clock_timers WHERE user_id = ?1 AND state = 'done' ORDER BY created_at LIMIT 5)",
            &[Value::text(uid)],
        )?;
        if count(db, "clock_timers", uid)? >= MAX_TIMERS {
            return Err(AppError::BadRequest(format!("at most {MAX_TIMERS} timers")));
        }
    }
    let id = new_id();
    db.execute(
        "INSERT INTO clock_timers (id, user_id, label, duration_ms, state, ends_at, remaining_ms, sound, created_at) \
         VALUES (?1, ?2, ?3, ?4, 'running', ?5, ?4, ?6, ?7)",
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(clean_label(label)),
            Value::Int(duration_ms),
            Value::Int(now + duration_ms),
            Value::text(clean_sound(sound, DEFAULT_TIMER_SOUND)),
            Value::Int(now),
        ],
    )?;
    get_timer(db, uid, &id)
}

/// Change a timer: `pause`, `resume`, `restart`, `extend` (by `ms`) or
/// `rename` (to `label`).
pub fn timer_op(db: &Db, uid: &str, id: &str, op: &str, ms: Option<i64>, label: Option<&str>, now: i64) -> Result<Timer, AppError> {
    let t = get_timer(db, uid, id)?;
    let (state, ends_at, remaining, duration, label) = match op {
        "pause" if t.state == "running" => ("paused", None, t.remaining(now), t.duration_ms, t.label.clone()),
        "resume" if t.state == "paused" => ("running", Some(now + t.remaining_ms), t.remaining_ms, t.duration_ms, t.label.clone()),
        "pause" | "resume" => return Ok(t),
        "restart" => ("running", Some(now + t.duration_ms), t.duration_ms, t.duration_ms, t.label.clone()),
        "extend" => {
            let add = ms.unwrap_or(60_000).clamp(1000, MAX_TIMER_MS);
            let left = (t.remaining(now) + add).min(MAX_TIMER_MS);
            match t.state.as_str() {
                "paused" => ("paused", None, left, t.duration_ms.max(left), t.label.clone()),
                // A finished timer starts again with the extra time.
                _ => ("running", Some(now + left), left, if t.state == "done" { left } else { t.duration_ms + add }, t.label.clone()),
            }
        }
        "rename" => (t.state.as_str(), t.ends_at, t.remaining_ms, t.duration_ms, clean_label(label.unwrap_or(""))),
        _ => return Err(AppError::BadRequest(format!("unknown timer operation '{op}'"))),
    };
    db.execute(
        "UPDATE clock_timers SET state = ?1, ends_at = ?2, remaining_ms = ?3, duration_ms = ?4, label = ?5, \
         done_at = CASE WHEN ?1 = 'done' THEN done_at ELSE NULL END WHERE id = ?6 AND user_id = ?7",
        &[
            Value::text(state),
            opt_value(ends_at),
            Value::Int(remaining),
            Value::Int(duration),
            Value::text(label),
            Value::text(id),
            Value::text(uid),
        ],
    )?;
    if state == "running" {
        // Restarting ends the ring of the previous run.
        end_rings_for(db, uid, id, "dismissed", now)?;
    }
    get_timer(db, uid, id)
}

pub fn delete_timer(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    let n = db.execute("DELETE FROM clock_timers WHERE id = ?1 AND user_id = ?2", &[Value::text(id), Value::text(uid)])?;
    if n == 0 {
        return Err(AppError::NotFound("Timer not found".into()));
    }
    end_rings_for(db, uid, id, "dismissed", now_ms())?;
    Ok(())
}

/* ── Presets ─────────────────────────────────────────────────── */

pub fn list_presets(db: &Db, uid: &str) -> Result<Vec<Json>, AppError> {
    let rows = db.query(
        "SELECT id, label, duration_ms FROM clock_presets WHERE user_id = ?1 ORDER BY duration_ms, label",
        &[Value::text(uid)],
    )?;
    Ok(rows
        .iter()
        .map(|r| json!({ "id": as_text(&r[0]), "label": as_text(&r[1]), "duration_ms": as_int(&r[2]) }))
        .collect())
}

pub fn create_preset(db: &Db, uid: &str, label: &str, duration_ms: i64, now: i64) -> Result<Json, AppError> {
    if !(1000..=MAX_TIMER_MS).contains(&duration_ms) {
        return Err(AppError::BadRequest("a preset lasts from 1 second to 99 hours".into()));
    }
    if count(db, "clock_presets", uid)? >= MAX_PRESETS {
        return Err(AppError::BadRequest(format!("at most {MAX_PRESETS} presets")));
    }
    let id = new_id();
    let label = clean_label(label);
    db.execute(
        "INSERT INTO clock_presets (id, user_id, label, duration_ms, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        &[Value::text(&id), Value::text(uid), Value::text(&label), Value::Int(duration_ms), Value::Int(now)],
    )?;
    Ok(json!({ "id": id, "label": label, "duration_ms": duration_ms }))
}

pub fn delete_preset(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    let n = db.execute("DELETE FROM clock_presets WHERE id = ?1 AND user_id = ?2", &[Value::text(id), Value::text(uid)])?;
    if n == 0 {
        return Err(AppError::NotFound("Preset not found".into()));
    }
    Ok(())
}

/// A saved preset by label (case-insensitive).
pub fn find_preset(db: &Db, uid: &str, label: &str) -> Result<Option<(String, i64)>, AppError> {
    let rows = db.query(
        "SELECT label, duration_ms FROM clock_presets WHERE user_id = ?1 AND lower(label) = lower(?2) LIMIT 1",
        &[Value::text(uid), Value::text(label.trim())],
    )?;
    Ok(rows.first().map(|r| (as_text(&r[0]), as_int(&r[1]))))
}

/* ── World clock cities ──────────────────────────────────────── */

#[derive(Debug, Clone)]
pub struct SavedCity {
    pub id: String,
    pub place: crate::cities::Place,
}

impl SavedCity {
    pub fn json(&self, now: DateTime<Utc>) -> Json {
        let mut v = crate::cities::place_json(&self.place, now);
        v["id"] = json!(self.id);
        v
    }
}

pub fn list_cities(db: &Db, uid: &str) -> Result<Vec<SavedCity>, AppError> {
    let rows = db.query(
        "SELECT id, name, country, tz, lat_e4, lon_e4 FROM clock_cities WHERE user_id = ?1 ORDER BY position, created_at",
        &[Value::text(uid)],
    )?;
    Ok(rows
        .iter()
        .map(|r| SavedCity {
            id: as_text(&r[0]),
            place: crate::cities::Place {
                name: as_text(&r[1]),
                country: as_text(&r[2]),
                tz: as_text(&r[3]),
                lat: opt_int(&r[4]).map(|v| v as f64 / 1e4),
                lon: opt_int(&r[5]).map(|v| v as f64 / 1e4),
            },
        })
        .collect())
}

/// Save a place; the same zone and name twice is one entry.
pub fn add_city(db: &Db, uid: &str, place: &crate::cities::Place, now: i64) -> Result<SavedCity, AppError> {
    if place.zone().is_none() {
        return Err(AppError::BadRequest(format!("unknown time zone '{}'", place.tz)));
    }
    let existing = list_cities(db, uid)?;
    if let Some(c) = existing.iter().find(|c| c.place.tz == place.tz && c.place.name == place.name) {
        return Ok(c.clone());
    }
    if existing.len() as i64 >= MAX_CITIES {
        return Err(AppError::BadRequest(format!("at most {MAX_CITIES} cities")));
    }
    let id = new_id();
    let position = existing.len() as i64;
    db.execute(
        "INSERT INTO clock_cities (id, user_id, name, country, tz, lat_e4, lon_e4, position, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
        &[
            Value::text(&id),
            Value::text(uid),
            Value::text(clean_label(&place.name)),
            Value::text(clean_label(&place.country)),
            Value::text(&place.tz),
            opt_value(place.lat.map(|v| (v * 1e4).round() as i64)),
            opt_value(place.lon.map(|v| (v * 1e4).round() as i64)),
            Value::Int(position),
            Value::Int(now),
        ],
    )?;
    Ok(SavedCity { id, place: place.clone() })
}

pub fn remove_city(db: &Db, uid: &str, id: &str) -> Result<(), AppError> {
    let n = db.execute("DELETE FROM clock_cities WHERE id = ?1 AND user_id = ?2", &[Value::text(id), Value::text(uid)])?;
    if n == 0 {
        return Err(AppError::NotFound("City not found".into()));
    }
    Ok(())
}

/// Move a saved city one place up (`-1`) or down (`1`).
pub fn move_city(db: &Db, uid: &str, id: &str, delta: i64) -> Result<(), AppError> {
    let mut cities = list_cities(db, uid)?;
    let Some(i) = cities.iter().position(|c| c.id == id) else {
        return Err(AppError::NotFound("City not found".into()));
    };
    let j = (i as i64 + delta).clamp(0, cities.len() as i64 - 1) as usize;
    let c = cities.remove(i);
    cities.insert(j, c);
    for (pos, c) in cities.iter().enumerate() {
        db.execute(
            "UPDATE clock_cities SET position = ?1 WHERE id = ?2 AND user_id = ?3",
            &[Value::Int(pos as i64), Value::text(&c.id), Value::text(uid)],
        )?;
    }
    Ok(())
}

/// A saved city by id, name or zone (case-insensitive).
pub fn resolve_city(db: &Db, uid: &str, key: &str) -> Result<Option<SavedCity>, AppError> {
    let k = crate::cities::fold(key.trim());
    Ok(list_cities(db, uid)?.into_iter().find(|c| {
        c.id == key.trim() || crate::cities::fold(&c.place.name) == k || crate::cities::fold(&c.place.tz) == k
    }))
}

/* ── Rings ───────────────────────────────────────────────────── */

#[derive(Debug, Clone)]
pub struct Ring {
    pub id: String,
    pub kind: String,
    pub ref_id: String,
    pub label: String,
    pub sound: String,
    pub fired_at: i64,
    /// Alarms only: whether Snooze is offered.
    pub snooze_min: i64,
}

impl Ring {
    pub fn json(&self) -> Json {
        json!({
            "id": self.id,
            "kind": self.kind,
            "ref_id": self.ref_id,
            "label": self.label,
            "sound": self.sound,
            "fired_at": self.fired_at,
            "snooze_minutes": self.snooze_min,
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_ring(db: &Db, uid: &str, kind: &str, ref_id: &str, label: &str, sound: &str, at: i64, state: &str) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO clock_rings (id, user_id, kind, ref_id, label, sound, fired_at, state, ended_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, CASE WHEN ?8 = 'ringing' THEN NULL ELSE ?7 END)",
        &[
            Value::text(new_id()),
            Value::text(uid),
            Value::text(kind),
            Value::text(ref_id),
            Value::text(label),
            Value::text(sound),
            Value::Int(at),
            Value::text(state),
        ],
    )?;
    Ok(())
}

fn end_rings_for(db: &Db, uid: &str, ref_id: &str, state: &str, now: i64) -> Result<(), AppError> {
    db.execute(
        "UPDATE clock_rings SET state = ?1, ended_at = ?2 WHERE user_id = ?3 AND ref_id = ?4 AND state = 'ringing'",
        &[Value::text(state), Value::Int(now), Value::text(uid), Value::text(ref_id)],
    )?;
    Ok(())
}

pub fn ringing(db: &Db, uid: &str) -> Result<Vec<Ring>, AppError> {
    let rows = db.query(
        "SELECT r.id, r.kind, r.ref_id, r.label, r.sound, r.fired_at, COALESCE(a.snooze_min, 0) \
         FROM clock_rings r LEFT JOIN clock_alarms a ON a.id = r.ref_id AND r.kind = 'alarm' \
         WHERE r.user_id = ?1 AND r.state = 'ringing' ORDER BY r.fired_at",
        &[Value::text(uid)],
    )?;
    Ok(rows
        .iter()
        .map(|r| Ring {
            id: as_text(&r[0]),
            kind: as_text(&r[1]),
            ref_id: as_text(&r[2]),
            label: as_text(&r[3]),
            sound: as_text(&r[4]),
            fired_at: as_int(&r[5]),
            snooze_min: as_int(&r[6]),
        })
        .collect())
}

/// Every user's ringing rings, as `(user_id, ring)`, for the scheduler's
/// push to the desktops.
pub fn ringing_all(db: &Db) -> Result<Vec<(String, Ring)>, AppError> {
    let rows = db.query(
        "SELECT DISTINCT user_id FROM clock_rings WHERE state = 'ringing'",
        &[],
    )?;
    let mut out = Vec::new();
    for r in &rows {
        let uid = as_text(&r[0]);
        for ring in ringing(db, &uid)? {
            out.push((uid.clone(), ring));
        }
    }
    Ok(out)
}

/// Stop a ring (`dismiss`) or put its alarm off by its snooze time
/// (`snooze`, alarms only). Unknown or already-ended rings are not an error:
/// two screens may press Stop at once.
pub fn ring_op(db: &Db, uid: &str, id: &str, op: &str, now: i64) -> Result<Json, AppError> {
    let rows = db.query(
        "SELECT kind, ref_id, state FROM clock_rings WHERE id = ?1 AND user_id = ?2",
        &[Value::text(id), Value::text(uid)],
    )?;
    let Some(r) = rows.first() else {
        return Err(AppError::NotFound("Ring not found".into()));
    };
    let (kind, ref_id, state) = (as_text(&r[0]), as_text(&r[1]), as_text(&r[2]));
    if state != "ringing" {
        return Ok(json!({ "id": id, "state": state }));
    }
    match op {
        "dismiss" | "stop" => {
            db.execute(
                "UPDATE clock_rings SET state = 'dismissed', ended_at = ?1 WHERE id = ?2",
                &[Value::Int(now), Value::text(id)],
            )?;
            Ok(json!({ "id": id, "state": "dismissed" }))
        }
        "snooze" if kind == "alarm" => {
            let alarm = get_alarm(db, uid, &ref_id)?;
            let until = now + alarm.snooze_min.clamp(1, 60) * 60_000;
            db.execute(
                "UPDATE clock_alarms SET snoozed_until = ?1 WHERE id = ?2 AND user_id = ?3",
                &[Value::Int(until), Value::text(&ref_id), Value::text(uid)],
            )?;
            db.execute(
                "UPDATE clock_rings SET state = 'snoozed', ended_at = ?1 WHERE id = ?2",
                &[Value::Int(now), Value::text(id)],
            )?;
            Ok(json!({ "id": id, "state": "snoozed", "snoozed_until": until }))
        }
        _ => Err(AppError::BadRequest(format!("cannot {op} this ring"))),
    }
}

/* ── Scheduling ──────────────────────────────────────────────── */

/// Fire everything that is due at `now`, for every user: alarms (and their
/// snoozes) ring and move to their next day, timers finish, stale rings end.
/// Returns the epoch milliseconds of the next thing that will be due.
pub fn process_due<Tz: TimeZone>(db: &Db, now: &DateTime<Tz>) -> Result<Option<i64>, AppError> {
    let ms = now.timestamp_millis();

    // Alarms whose time came.
    let due = db.query(
        &format!("SELECT {ALARM_COLS}, user_id FROM clock_alarms WHERE enabled = 1 AND next_at IS NOT NULL AND next_at <= ?1"),
        &[Value::Int(ms)],
    )?;
    for r in &due {
        let a = Alarm::from_row(r);
        let uid = as_text(&r[10]);
        let at = a.next_at.unwrap_or(ms);
        let state = if ms - at <= CATCH_UP_MS { "ringing" } else { "missed" };
        end_rings_for(db, &uid, &a.id, "missed", ms)?;
        insert_ring(db, &uid, "alarm", &a.id, &a.label, &a.sound, at, state)?;
        if a.days == 0 {
            db.execute(
                "UPDATE clock_alarms SET enabled = 0, next_at = NULL, snoozed_until = NULL WHERE id = ?1",
                &[Value::text(&a.id)],
            )?;
        } else {
            let next = next_fire(now, a.hour, a.minute, a.days).map(|d| d.timestamp_millis());
            db.execute(
                "UPDATE clock_alarms SET next_at = ?1, snoozed_until = NULL WHERE id = ?2",
                &[opt_value(next), Value::text(&a.id)],
            )?;
        }
    }

    // Snoozes that ran out.
    let snoozed = db.query(
        &format!("SELECT {ALARM_COLS}, user_id FROM clock_alarms WHERE snoozed_until IS NOT NULL AND snoozed_until <= ?1"),
        &[Value::Int(ms)],
    )?;
    for r in &snoozed {
        let a = Alarm::from_row(r);
        let uid = as_text(&r[10]);
        let at = a.snoozed_until.unwrap_or(ms);
        let state = if ms - at <= CATCH_UP_MS { "ringing" } else { "missed" };
        end_rings_for(db, &uid, &a.id, "missed", ms)?;
        insert_ring(db, &uid, "alarm", &a.id, &a.label, &a.sound, at, state)?;
        db.execute("UPDATE clock_alarms SET snoozed_until = NULL WHERE id = ?1", &[Value::text(&a.id)])?;
    }

    // Timers that reached zero.
    let done = db.query(
        &format!("SELECT {TIMER_COLS}, user_id FROM clock_timers WHERE state = 'running' AND ends_at IS NOT NULL AND ends_at <= ?1"),
        &[Value::Int(ms)],
    )?;
    for r in &done {
        let t = Timer::from_row(r);
        let uid = as_text(&r[9]);
        let at = t.ends_at.unwrap_or(ms);
        db.execute(
            "UPDATE clock_timers SET state = 'done', remaining_ms = 0, done_at = ?1 WHERE id = ?2",
            &[Value::Int(at), Value::text(&t.id)],
        )?;
        let state = if ms - at <= CATCH_UP_MS { "ringing" } else { "missed" };
        insert_ring(db, &uid, "timer", &t.id, &t.label, &t.sound, at, state)?;
    }

    // Rings nobody answered.
    db.execute(
        "UPDATE clock_rings SET state = 'missed', ended_at = ?1 WHERE state = 'ringing' AND fired_at <= ?2",
        &[Value::Int(ms), Value::Int(ms - RING_TTL_MS)],
    )?;
    // Keep a week of ring history.
    db.execute("DELETE FROM clock_rings WHERE state != 'ringing' AND fired_at < ?1", &[Value::Int(ms - 7 * 86_400_000)])?;

    let next = db.query(
        "SELECT MIN(t) FROM ( \
           SELECT MIN(next_at) AS t FROM clock_alarms WHERE enabled = 1 AND next_at IS NOT NULL \
           UNION ALL SELECT MIN(snoozed_until) FROM clock_alarms WHERE snoozed_until IS NOT NULL \
           UNION ALL SELECT MIN(ends_at) FROM clock_timers WHERE state = 'running' AND ends_at IS NOT NULL \
           UNION ALL SELECT MIN(fired_at) + ?1 FROM clock_rings WHERE state = 'ringing')",
        &[Value::Int(RING_TTL_MS)],
    )?;
    Ok(next.first().and_then(|r| opt_int(&r[0])))
}

/// The next thing that will ring for one user (an alarm, a snooze or a
/// timer), for the top bar and the window's headline.
pub fn next_for_user(db: &Db, uid: &str, now: i64) -> Result<Json, AppError> {
    let mut best: Option<Json> = None;
    let mut best_at = i64::MAX;
    let mut next_alarm: Option<Json> = None;
    let mut alarm_at = i64::MAX;
    for a in list_alarms(db, uid)? {
        for (at, kind) in [(a.next_at.filter(|_| a.enabled), "alarm"), (a.snoozed_until, "snooze")] {
            let Some(at) = at else { continue };
            let item = json!({ "kind": kind, "id": a.id, "label": a.label, "at": at, "time": a.time(), "repeat": days_summary(a.days) });
            if at < alarm_at {
                alarm_at = at;
                next_alarm = Some(item.clone());
            }
            if at < best_at {
                best_at = at;
                best = Some(item);
            }
        }
    }
    for t in list_timers(db, uid)? {
        if let (true, Some(at)) = (t.state == "running", t.ends_at) {
            if at < best_at {
                best_at = at;
                best = Some(json!({ "kind": "timer", "id": t.id, "label": t.label, "at": at }));
            }
        }
    }
    let rings: Vec<Json> = ringing(db, uid)?.iter().map(Ring::json).collect();
    Ok(json!({ "now": now, "next": best, "next_alarm": next_alarm, "ringing": rings }))
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use chrono::Duration;
    use chrono_tz::Europe::Rome;

    /// A fresh database with the plugin's migrations applied.
    pub fn test_db() -> (Db, std::path::PathBuf) {
        let path = std::env::temp_dir().join(format!("clock-test-{}.db", uuid::Uuid::new_v4()));
        let db = Db::open(&format!("sqlite:{}", path.display())).unwrap();
        for file in [include_str!("../migrations/001_init.sql")] {
            let sql: String = file.lines().filter(|l| !l.trim_start().starts_with("--")).collect::<Vec<_>>().join("\n");
            for stmt in sql.split(';').map(str::trim).filter(|s| !s.is_empty()) {
                db.execute(stmt, &[]).unwrap();
            }
        }
        (db, path)
    }

    fn at(h: u32, m: u32) -> DateTime<chrono_tz::Tz> {
        Rome.with_ymd_and_hms(2026, 12, 5, h, m, 0).unwrap()
    }

    #[test]
    fn alarm_once_rings_and_switches_off() {
        let (db, path) = test_db();
        let a = create_alarm(&db, "u1", AlarmPatch { hour: Some(7), minute: Some(30), label: Some("Gym".into()), ..Default::default() }, &at(6, 0)).unwrap();
        assert_eq!(a.next_at, Some(at(7, 30).timestamp_millis()));
        assert!(process_due(&db, &at(7, 29)).unwrap().is_some());
        assert!(ringing(&db, "u1").unwrap().is_empty());
        process_due(&db, &at(7, 30)).unwrap();
        let rings = ringing(&db, "u1").unwrap();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0].label, "Gym");
        assert_eq!(rings[0].snooze_min, 10);
        let a = get_alarm(&db, "u1", &a.id).unwrap();
        assert!(!a.enabled && a.next_at.is_none());
        // Another user sees nothing.
        assert!(ringing(&db, "u2").unwrap().is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn repeating_alarm_moves_on_and_snoozes() {
        let (db, path) = test_db();
        let a = create_alarm(&db, "u1", AlarmPatch { hour: Some(8), days: Some(crate::time::EVERY_DAY), ..Default::default() }, &at(7, 0)).unwrap();
        process_due(&db, &at(8, 0)).unwrap();
        let ring = ringing(&db, "u1").unwrap().remove(0);
        let a2 = get_alarm(&db, "u1", &a.id).unwrap();
        assert!(a2.enabled);
        assert_eq!(a2.next_at, Some((at(8, 0) + Duration::days(1)).timestamp_millis()));
        // Snooze for ten minutes: it rings again at 08:11.
        let now = at(8, 1).timestamp_millis();
        let v = ring_op(&db, "u1", &ring.id, "snooze", now).unwrap();
        assert_eq!(v["state"], "snoozed");
        assert!(ringing(&db, "u1").unwrap().is_empty());
        let next = next_for_user(&db, "u1", now).unwrap();
        assert_eq!(next["next"]["kind"], "snooze");
        process_due(&db, &at(8, 11)).unwrap();
        let again = ringing(&db, "u1").unwrap();
        assert_eq!(again.len(), 1);
        ring_op(&db, "u1", &again[0].id, "dismiss", now).unwrap();
        assert!(ringing(&db, "u1").unwrap().is_empty());
        // A second Stop on the same ring is harmless.
        assert_eq!(ring_op(&db, "u1", &again[0].id, "dismiss", now).unwrap()["state"], "dismissed");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn alarms_missed_while_down_are_rescheduled_quietly() {
        let (db, path) = test_db();
        create_alarm(&db, "u1", AlarmPatch { hour: Some(6), days: Some(crate::time::WEEKDAYS), ..Default::default() }, &at(5, 0)).unwrap();
        // The plugin comes back at 09:00 (Saturday): the 06:00 ring is missed.
        process_due(&db, &at(9, 0)).unwrap();
        assert!(ringing(&db, "u1").unwrap().is_empty());
        let a = &list_alarms(&db, "u1").unwrap()[0];
        // Next weekday: Monday 7 December.
        assert_eq!(a.next_at, Some(Rome.with_ymd_and_hms(2026, 12, 7, 6, 0, 0).unwrap().timestamp_millis()));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn alarm_update_and_toggle() {
        let (db, path) = test_db();
        let a = create_alarm(&db, "u1", AlarmPatch { hour: Some(7), ..Default::default() }, &at(6, 0)).unwrap();
        let off = update_alarm(&db, "u1", &a.id, AlarmPatch { enabled: Some(false), ..Default::default() }, &at(6, 0)).unwrap();
        assert!(!off.enabled && off.next_at.is_none());
        let on = update_alarm(&db, "u1", &a.id, AlarmPatch { enabled: Some(true), hour: Some(9), minute: Some(15), sound: Some("bell".into()), ..Default::default() }, &at(10, 0)).unwrap();
        assert_eq!(on.time(), "09:15");
        assert_eq!(on.sound, "bell");
        assert_eq!(on.next_at, Some((at(9, 15) + Duration::days(1)).timestamp_millis()));
        assert_eq!(resolve_alarm(&db, "u1", "9:15").unwrap().unwrap().id, a.id);
        assert!(update_alarm(&db, "u2", &a.id, AlarmPatch::default(), &at(6, 0)).is_err());
        delete_alarm(&db, "u1", &a.id).unwrap();
        assert!(list_alarms(&db, "u1").unwrap().is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn timers_run_pause_and_finish() {
        let (db, path) = test_db();
        let t0 = at(12, 0).timestamp_millis();
        let t = create_timer(&db, "u1", "Pasta", 600_000, None, t0).unwrap();
        assert_eq!(t.remaining(t0 + 60_000), 540_000);
        let p = timer_op(&db, "u1", &t.id, "pause", None, None, t0 + 60_000).unwrap();
        assert_eq!(p.state, "paused");
        assert_eq!(p.remaining(t0 + 999_999), 540_000);
        let r = timer_op(&db, "u1", &t.id, "resume", None, None, t0 + 120_000).unwrap();
        assert_eq!(r.ends_at, Some(t0 + 660_000));
        let e = timer_op(&db, "u1", &t.id, "extend", Some(60_000), None, t0 + 120_000).unwrap();
        assert_eq!(e.ends_at, Some(t0 + 720_000));
        // Due at +12 min.
        let next = process_due(&db, &at(12, 5)).unwrap();
        assert_eq!(next, Some(t0 + 720_000));
        process_due(&db, &at(12, 12)).unwrap();
        let done = get_timer(&db, "u1", &t.id).unwrap();
        assert_eq!(done.state, "done");
        let rings = ringing(&db, "u1").unwrap();
        assert_eq!(rings[0].kind, "timer");
        assert_eq!(rings[0].label, "Pasta");
        // Restart ends the ring and runs the whole duration again.
        let again = timer_op(&db, "u1", &t.id, "restart", None, None, t0 + 800_000).unwrap();
        assert_eq!(again.state, "running");
        assert!(ringing(&db, "u1").unwrap().is_empty());
        assert_eq!(resolve_timer(&db, "u1", None).unwrap().unwrap().id, t.id);
        assert_eq!(resolve_timer(&db, "u1", Some("pasta")).unwrap().unwrap().id, t.id);
        assert!(create_timer(&db, "u1", "", 10, None, t0).is_err());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn stale_rings_end_by_themselves() {
        let (db, path) = test_db();
        let t0 = at(12, 0).timestamp_millis();
        create_timer(&db, "u1", "", 60_000, None, t0).unwrap();
        process_due(&db, &at(12, 1)).unwrap();
        assert_eq!(ringing(&db, "u1").unwrap().len(), 1);
        process_due(&db, &at(12, 40)).unwrap();
        assert!(ringing(&db, "u1").unwrap().is_empty());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn cities_and_presets() {
        let (db, path) = test_db();
        let tokyo = crate::cities::resolve("Tokyo").unwrap();
        let c = add_city(&db, "u1", &tokyo, 1).unwrap();
        // Adding twice keeps one.
        assert_eq!(add_city(&db, "u1", &tokyo, 2).unwrap().id, c.id);
        add_city(&db, "u1", &crate::cities::resolve("Lima").unwrap(), 3).unwrap();
        move_city(&db, "u1", &c.id, 1).unwrap();
        let list = list_cities(&db, "u1").unwrap();
        assert_eq!(list[1].place.name, "Tokyo");
        assert!((list[1].place.lat.unwrap() - 35.6762).abs() < 1e-3);
        assert_eq!(resolve_city(&db, "u1", "tokyo").unwrap().unwrap().id, c.id);
        remove_city(&db, "u1", &c.id).unwrap();
        assert_eq!(list_cities(&db, "u1").unwrap().len(), 1);

        create_preset(&db, "u1", "Tea", 180_000, 1).unwrap();
        assert_eq!(find_preset(&db, "u1", "tea").unwrap(), Some(("Tea".into(), 180_000)));
        let id = list_presets(&db, "u1").unwrap()[0]["id"].as_str().unwrap().to_string();
        delete_preset(&db, "u1", &id).unwrap();
        assert!(list_presets(&db, "u1").unwrap().is_empty());
        let _ = std::fs::remove_file(path);
    }
}
