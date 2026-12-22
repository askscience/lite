//! Trips, GPS points, diary entries and saved cards: LiteAura's four travel
//! tables with its SQL (`plugins/traveler/src/tools`, `src/api/trips.rs`), on
//! the synchronous [`Db`]. Times are UTC text, `YYYY-MM-DD HH:MM:SS`.

use chrono::{NaiveDateTime, Utc};
use lite_compat::db::{Db, Value};
use lite_compat::errors::AppError;
use lite_compat::util::{as_int, as_opt_text, as_text};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::cards::Artifact;
use crate::osm::haversine_km;

/// Largest page a listing returns.
pub const MAX_LIST: i64 = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Trip {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub start_time: Option<String>,
    pub end_time: Option<String>,
    /// `planned`, `active` or `completed`.
    pub status: String,
    pub created_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Location {
    pub id: String,
    pub trip_id: Option<String>,
    pub latitude: f64,
    pub longitude: f64,
    pub altitude: Option<f64>,
    /// Metres per second.
    pub speed: Option<f64>,
    pub heading: Option<f64>,
    pub accuracy: Option<f64>,
    pub timestamp: Option<String>,
    pub source: String,
}

/// A point to store.
#[derive(Debug, Clone, Copy, Default)]
pub struct Point {
    pub lat: f64,
    pub lon: f64,
    pub altitude: Option<f64>,
    pub speed: Option<f64>,
    pub heading: Option<f64>,
    pub accuracy: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DiaryEntry {
    pub id: String,
    pub trip_id: Option<String>,
    pub date: String,
    pub title: Option<String>,
    pub content_markdown: String,
    pub summary: Option<String>,
    pub mood: Option<String>,
    pub tags: Option<String>,
    pub auto_generated: Option<i64>,
    pub created_at: Option<String>,
}

const TRIP: &str = "id, name, description, start_time, end_time, status, created_at";
const LOC: &str = "id, trip_id, latitude, longitude, altitude, speed, heading, accuracy, timestamp, source";
const DIARY: &str = "id, trip_id, date, title, content_markdown, summary, mood, tags, auto_generated, created_at";

fn real(v: &Value) -> Option<f64> {
    match v {
        Value::Int(i) => Some(*i as f64),
        Value::Text(s) => s.parse().ok(),
        _ => None,
    }
}

/// A float as the column's REAL affinity takes it.
fn num(v: Option<f64>) -> Value {
    match v.filter(|v| v.is_finite()) {
        Some(v) => Value::Text(v.to_string()),
        None => Value::Null,
    }
}

fn opt(v: Option<&str>) -> Value {
    v.map_or(Value::Null, Value::text)
}

fn trip_row(r: Vec<Value>) -> Trip {
    Trip {
        id: as_text(&r[0]),
        name: as_text(&r[1]),
        description: as_opt_text(&r[2]),
        start_time: as_opt_text(&r[3]),
        end_time: as_opt_text(&r[4]),
        status: as_text(&r[5]),
        created_at: as_opt_text(&r[6]),
    }
}

fn loc_row(r: Vec<Value>) -> Location {
    Location {
        id: as_text(&r[0]),
        trip_id: as_opt_text(&r[1]),
        latitude: real(&r[2]).unwrap_or(0.0),
        longitude: real(&r[3]).unwrap_or(0.0),
        altitude: real(&r[4]),
        speed: real(&r[5]),
        heading: real(&r[6]),
        accuracy: real(&r[7]),
        timestamp: as_opt_text(&r[8]),
        source: as_text(&r[9]),
    }
}

fn diary_row(r: Vec<Value>) -> DiaryEntry {
    DiaryEntry {
        id: as_text(&r[0]),
        trip_id: as_opt_text(&r[1]),
        date: as_text(&r[2]),
        title: as_opt_text(&r[3]),
        content_markdown: as_text(&r[4]),
        summary: as_opt_text(&r[5]),
        mood: as_opt_text(&r[6]),
        tags: as_opt_text(&r[7]),
        auto_generated: Some(as_int(&r[8])),
        created_at: as_opt_text(&r[9]),
    }
}

/// Now, as the tables keep it.
pub fn stamp() -> String {
    Utc::now().format("%Y-%m-%d %H:%M:%S").to_string()
}

/// A stored time: SQLite's `YYYY-MM-DD HH:MM:SS` or RFC 3339.
pub fn parse_ts(s: &str) -> Option<NaiveDateTime> {
    let s = s.trim();
    NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").ok().or_else(|| chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.naive_utc()))
}

// ---------- Trips ----------

pub fn trips(db: &Db, user: &str) -> Result<Vec<Trip>, AppError> {
    let rows = db.query(&format!("SELECT {TRIP} FROM trips WHERE traveler_id = ?1 ORDER BY created_at DESC, rowid DESC"), &[Value::text(user)])?;
    Ok(rows.into_iter().map(trip_row).collect())
}

pub fn trip(db: &Db, user: &str, id: &str) -> Result<Trip, AppError> {
    let rows = db.query(&format!("SELECT {TRIP} FROM trips WHERE id = ?1 AND traveler_id = ?2"), &[Value::text(id), Value::text(user)])?;
    rows.into_iter().next().map(trip_row).ok_or_else(|| AppError::NotFound("Trip not found".into()))
}

pub fn active_trip(db: &Db, user: &str) -> Result<Option<Trip>, AppError> {
    let rows = db.query(&format!("SELECT {TRIP} FROM trips WHERE traveler_id = ?1 AND status = 'active' LIMIT 1"), &[Value::text(user)])?;
    Ok(rows.into_iter().next().map(trip_row))
}

pub fn create_trip(db: &Db, user: &str, name: &str, description: Option<&str>) -> Result<Trip, AppError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(AppError::BadRequest("name required".into()));
    }
    let id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO trips (id, traveler_id, name, description, status, created_at) VALUES (?1, ?2, ?3, ?4, 'planned', datetime('now'))",
        &[Value::text(&id), Value::text(user), Value::text(name), opt(description.map(str::trim).filter(|d| !d.is_empty()))],
    )?;
    trip(db, user, &id)
}

/// Starts recording a trip. Only one records at a time: another active trip
/// is an error, as its points would go nowhere.
pub fn start_trip(db: &Db, user: &str, id: &str) -> Result<Trip, AppError> {
    let t = trip(db, user, id)?;
    if t.status == "active" {
        return Err(AppError::BadRequest("Trip is already active".into()));
    }
    if let Some(other) = active_trip(db, user)? {
        return Err(AppError::BadRequest(format!("Another trip is active: {}. End it first.", other.name)));
    }
    db.execute("UPDATE trips SET status = 'active', start_time = ?1, end_time = NULL WHERE id = ?2", &[Value::text(stamp()), Value::text(id)])?;
    trip(db, user, id)
}

pub fn end_trip(db: &Db, user: &str, id: &str) -> Result<Trip, AppError> {
    let t = trip(db, user, id)?;
    if t.status != "active" {
        return Err(AppError::BadRequest("Trip is not active".into()));
    }
    db.execute("UPDATE trips SET status = 'completed', end_time = ?1 WHERE id = ?2", &[Value::text(stamp()), Value::text(id)])?;
    trip(db, user, id)
}

/// A trip's points in order.
pub fn track(db: &Db, trip_id: &str) -> Result<Vec<Location>, AppError> {
    let rows = db.query(&format!("SELECT {LOC} FROM locations WHERE trip_id = ?1 ORDER BY timestamp ASC, rowid ASC"), &[Value::text(trip_id)])?;
    Ok(rows.into_iter().map(loc_row).collect())
}

fn point_json(l: &Location) -> serde_json::Value {
    json!({ "lat": l.latitude, "lon": l.longitude, "timestamp": l.timestamp })
}

/// Stats for one trip. Duration runs from the trip's `start_time` (else its
/// first GPS point) to its `end_time` (else `now` while it is active, else its
/// last GPS point); `null` when either end is unknown.
pub fn trip_stats(trip: &Trip, points: &[Location], now: NaiveDateTime) -> serde_json::Value {
    let km: f64 = points.windows(2).map(|w| haversine_km(w[0].latitude, w[0].longitude, w[1].latitude, w[1].longitude)).sum();
    // Average over all recorded speeds (m/s to km/h).
    let speeds: Vec<f64> = points.iter().filter_map(|l| l.speed).collect();
    let avg = (!speeds.is_empty()).then(|| speeds.iter().sum::<f64>() / speeds.len() as f64 * 3.6);
    let (first, last) = (points.first(), points.last());
    let ts = |l: Option<&Location>| l.and_then(|l| l.timestamp.as_deref()).and_then(parse_ts);
    let start = trip.start_time.as_deref().and_then(parse_ts).or_else(|| ts(first));
    let end = trip.end_time.as_deref().and_then(parse_ts).or_else(|| if trip.status == "active" { Some(now) } else { ts(last) });
    let hours = match (start, end) {
        (Some(s), Some(e)) if e >= s => Some((e - s).num_seconds() as f64 / 3600.0),
        _ => None,
    };
    json!({
        "total_distance_km": km,
        "total_duration_hours": hours,
        "point_count": points.len(),
        "avg_speed_kmh": avg,
        "start_location": first.map(point_json),
        "end_location": last.map(point_json),
    })
}

// ---------- Locations ----------

pub fn add_location(db: &Db, user: &str, trip_id: Option<&str>, p: &Point, source: &str) -> Result<Location, AppError> {
    if !p.lat.is_finite() || !p.lon.is_finite() || p.lat.abs() > 90.0 || p.lon.abs() > 180.0 {
        return Err(AppError::BadRequest("latitude or longitude out of range".into()));
    }
    let id = Uuid::new_v4().to_string();
    db.execute(
        "INSERT INTO locations (id, trip_id, traveler_id, latitude, longitude, altitude, speed, heading, accuracy, timestamp, source) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, datetime('now'), ?10)",
        &[Value::text(&id), opt(trip_id), Value::text(user), num(Some(p.lat)), num(Some(p.lon)), num(p.altitude), num(p.speed), num(p.heading), num(p.accuracy), Value::text(source)],
    )?;
    let rows = db.query(&format!("SELECT {LOC} FROM locations WHERE id = ?1"), &[Value::text(&id)])?;
    rows.into_iter().next().map(loc_row).ok_or_else(|| AppError::Internal("the point was not stored".into()))
}

/// The newest points first, of one trip or of all.
pub fn locations(db: &Db, user: &str, trip_id: Option<&str>, limit: i64) -> Result<Vec<Location>, AppError> {
    let limit = Value::Int(limit.clamp(1, MAX_LIST));
    let rows = match trip_id {
        Some(t) => db.query(
            &format!("SELECT {LOC} FROM locations WHERE traveler_id = ?1 AND trip_id = ?2 ORDER BY timestamp DESC, rowid DESC LIMIT ?3"),
            &[Value::text(user), Value::text(t), limit],
        )?,
        None => db.query(&format!("SELECT {LOC} FROM locations WHERE traveler_id = ?1 ORDER BY timestamp DESC, rowid DESC LIMIT ?2"), &[Value::text(user), limit])?,
    };
    Ok(rows.into_iter().map(loc_row).collect())
}

/// The points of a local calendar day (`YYYY-MM-DD`), oldest first.
pub fn day_points(db: &Db, user: &str, date: &str) -> Result<Vec<Location>, AppError> {
    let rows = db.query(
        &format!("SELECT {LOC} FROM locations WHERE traveler_id = ?1 AND date(timestamp, 'localtime') = ?2 ORDER BY timestamp ASC, rowid ASC LIMIT 20000"),
        &[Value::text(user), Value::text(date)],
    )?;
    Ok(rows.into_iter().map(loc_row).collect())
}

/// Metres along points in time order, leaving out GPS noise: steps under 3 m
/// or over 30 km (the widget's distance).
pub fn day_distance(points: &[Location]) -> f64 {
    points
        .windows(2)
        .map(|w| haversine_km(w[0].latitude, w[0].longitude, w[1].latitude, w[1].longitude) * 1000.0)
        .filter(|d| (3.0..=30_000.0).contains(d))
        .sum()
}

// ---------- Diary ----------

pub fn diary(db: &Db, user: &str, limit: i64) -> Result<Vec<DiaryEntry>, AppError> {
    let rows = db.query(
        &format!("SELECT {DIARY} FROM diary_entries WHERE traveler_id = ?1 ORDER BY date DESC LIMIT ?2"),
        &[Value::text(user), Value::Int(limit.clamp(1, MAX_LIST))],
    )?;
    Ok(rows.into_iter().map(diary_row).collect())
}

pub fn diary_day(db: &Db, user: &str, date: &str) -> Result<Option<DiaryEntry>, AppError> {
    let rows = db.query(&format!("SELECT {DIARY} FROM diary_entries WHERE traveler_id = ?1 AND date = ?2 ORDER BY created_at DESC"), &[Value::text(user), Value::text(date)])?;
    Ok(rows.into_iter().next().map(diary_row))
}

pub fn search_diary(db: &Db, user: &str, q: &str, limit: i64) -> Result<Vec<DiaryEntry>, AppError> {
    let pattern = format!("%{}%", q.trim().replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let rows = db.query(
        &format!(
            "SELECT {DIARY} FROM diary_entries WHERE traveler_id = ?1 AND \
             (content_markdown LIKE ?2 ESCAPE '\\' OR title LIKE ?2 ESCAPE '\\' OR summary LIKE ?2 ESCAPE '\\' OR tags LIKE ?2 ESCAPE '\\') \
             ORDER BY date DESC LIMIT ?3"
        ),
        &[Value::text(user), Value::Text(pattern), Value::Int(limit.clamp(1, MAX_LIST))],
    )?;
    Ok(rows.into_iter().map(diary_row).collect())
}

/// Writes the entry of `date`, replacing the one there is.
pub fn put_diary(db: &Db, user: &str, trip_id: Option<&str>, date: &str, title: &str, content: &str, auto: bool) -> Result<DiaryEntry, AppError> {
    if chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").is_err() {
        return Err(AppError::BadRequest(format!("Invalid date '{date}': expected YYYY-MM-DD")));
    }
    db.execute("DELETE FROM diary_entries WHERE traveler_id = ?1 AND date = ?2", &[Value::text(user), Value::text(date)])?;
    let summary: String = content.chars().take(200).collect();
    db.execute(
        "INSERT INTO diary_entries (id, traveler_id, trip_id, date, title, content_markdown, summary, auto_generated, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, datetime('now'))",
        &[
            Value::text(Uuid::new_v4().to_string()),
            Value::text(user),
            opt(trip_id),
            Value::text(date),
            Value::text(title),
            Value::text(content),
            Value::Text(summary),
            Value::Int(auto as i64),
        ],
    )?;
    diary_day(db, user, date)?.ok_or_else(|| AppError::Internal("the entry was not stored".into()))
}

// ---------- Cards ----------

/// The saved cards, newest first.
pub fn cards(db: &Db, user: &str) -> Result<Vec<Artifact>, AppError> {
    let rows = db.query("SELECT payload_json FROM saved_artifacts WHERE traveler_id = ?1 ORDER BY updated_at DESC, rowid DESC LIMIT 200", &[Value::text(user)])?;
    Ok(rows.iter().filter_map(|r| serde_json::from_str(&as_text(&r[0])).ok()).collect())
}

pub fn card(db: &Db, user: &str, id: &str) -> Result<Artifact, AppError> {
    let rows = db.query("SELECT payload_json FROM saved_artifacts WHERE id = ?1 AND traveler_id = ?2", &[Value::text(id), Value::text(user)])?;
    let row = rows.first().ok_or_else(|| AppError::NotFound("Artifact not found".into()))?;
    serde_json::from_str(&as_text(&row[0])).map_err(|e| AppError::Internal(format!("Invalid artifact JSON: {e}")))
}

pub fn save_card(db: &Db, user: &str, a: &Artifact) -> Result<(), AppError> {
    db.execute(
        "INSERT INTO saved_artifacts (id, traveler_id, trip_id, artifact_type, title, payload_json, created_at, updated_at) \
         VALUES (?1, ?2, NULL, ?3, ?4, ?5, datetime('now'), datetime('now')) \
         ON CONFLICT(id) DO UPDATE SET artifact_type = excluded.artifact_type, title = excluded.title, \
           payload_json = excluded.payload_json, updated_at = datetime('now') \
         WHERE saved_artifacts.traveler_id = excluded.traveler_id",
        &[Value::text(&a.id), Value::text(user), Value::text(&a.artifact_type), Value::text(&a.title), Value::Text(serde_json::to_string(a)?)],
    )?;
    Ok(())
}

pub fn delete_card(db: &Db, user: &str, id: &str) -> Result<bool, AppError> {
    Ok(db.execute("DELETE FROM saved_artifacts WHERE id = ?1 AND traveler_id = ?2", &[Value::text(id), Value::text(user)])? > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn db() -> Db {
        let db = Db::open("sqlite::memory:").unwrap();
        db.migrate(crate::MIGRATIONS).unwrap();
        db
    }

    fn trip_of(status: &str, start: Option<&str>, end: Option<&str>) -> Trip {
        Trip { id: "t".into(), name: "t".into(), description: None, start_time: start.map(String::from), end_time: end.map(String::from), status: status.into(), created_at: None }
    }

    fn loc(lat: f64, lon: f64, ts: &str, speed: Option<f64>) -> Location {
        Location { id: "l".into(), trip_id: None, latitude: lat, longitude: lon, altitude: None, speed, heading: None, accuracy: None, timestamp: Some(ts.into()), source: "gps".into() }
    }

    fn now() -> NaiveDateTime {
        parse_ts("2026-01-01 12:00:00").unwrap()
    }

    #[test]
    fn stats_use_trip_times_and_first_last_points() {
        let t = trip_of("completed", Some("2026-01-01 08:00:00"), Some("2026-01-01 10:30:00"));
        let locs = vec![loc(45.0, 9.0, "2026-01-01 08:05:00", Some(10.0)), loc(45.1, 9.0, "2026-01-01 10:00:00", Some(20.0))];
        let s = trip_stats(&t, &locs, now());
        assert_eq!(s["total_duration_hours"], 2.5);
        assert_eq!(s["start_location"]["lat"], 45.0);
        assert_eq!(s["end_location"]["lat"], 45.1);
        assert_eq!(s["point_count"], 2);
        assert!((s["avg_speed_kmh"].as_f64().unwrap() - 54.0).abs() < 1e-9);
        assert!(s["total_distance_km"].as_f64().unwrap() > 11.0);
    }

    #[test]
    fn stats_fall_back_to_points_and_now() {
        let locs = vec![loc(45.0, 9.0, "2026-01-01 09:00:00", None), loc(45.0, 9.1, "2026-01-01 10:00:00", None)];
        assert_eq!(trip_stats(&trip_of("completed", None, None), &locs, now())["total_duration_hours"], 1.0);
        assert_eq!(trip_stats(&trip_of("active", Some("2026-01-01 11:00:00"), None), &locs, now())["total_duration_hours"], 1.0);
        let s = trip_stats(&trip_of("planned", None, None), &[], now());
        assert!(s["total_duration_hours"].is_null() && s["start_location"].is_null() && s["avg_speed_kmh"].is_null());
    }

    #[test]
    fn a_trip_from_start_to_end() {
        let db = db();
        let t = create_trip(&db, "me", " Dolomiti ", Some("Laghi")).unwrap();
        assert_eq!((t.name.as_str(), t.status.as_str()), ("Dolomiti", "planned"));
        assert!(create_trip(&db, "me", "  ", None).is_err());
        assert!(end_trip(&db, "me", &t.id).is_err());
        start_trip(&db, "me", &t.id).unwrap();
        assert!(start_trip(&db, "me", &t.id).is_err());
        let other = create_trip(&db, "me", "Other", None).unwrap();
        assert!(start_trip(&db, "me", &other.id).is_err(), "one at a time");
        let p = Point { lat: 46.694_123_4, lon: 12.085_6, speed: Some(1.5), ..Default::default() };
        let l = add_location(&db, "me", Some(&t.id), &p, "gps").unwrap();
        assert_eq!((l.latitude, l.longitude, l.speed, l.altitude), (46.694_123_4, 12.085_6, Some(1.5), None));
        assert!(add_location(&db, "me", None, &Point { lat: 91.0, ..p }, "gps").is_err());
        assert_eq!(track(&db, &t.id).unwrap().len(), 1);
        assert_eq!(locations(&db, "me", None, 9999).unwrap().len(), 1);
        assert_eq!(day_points(&db, "me", &chrono::Local::now().format("%Y-%m-%d").to_string()).unwrap().len(), 1);
        let t = end_trip(&db, "me", &t.id).unwrap();
        assert!(t.status == "completed" && t.end_time.is_some());
        assert!(active_trip(&db, "me").unwrap().is_none());
        assert!(trip(&db, "you", &t.id).is_err());
    }

    #[test]
    fn a_day_has_one_entry_and_a_percent_sign_is_literal() {
        let db = db();
        put_diary(&db, "me", None, "2026-05-01", "Day", "- **Braies**: lago", true).unwrap();
        put_diary(&db, "me", None, "2026-05-01", "Day", "- **Braies**: 100% sole", false).unwrap();
        assert_eq!(diary(&db, "me", 20).unwrap().len(), 1);
        assert_eq!(search_diary(&db, "me", "100%", 20).unwrap().len(), 1);
        assert_eq!(search_diary(&db, "me", "%lago%", 20).unwrap().len(), 0);
        assert!(put_diary(&db, "me", None, "2026-13-01", "", "x", true).is_err());
    }

    #[test]
    fn a_card_is_saved_and_changed() {
        let db = db();
        let mut a = crate::cards::build_from_params(&json!({ "title": "Roma", "type": "travel_plan" }));
        save_card(&db, "me", &a).unwrap();
        a.title = "Roma, 3 giorni".into();
        save_card(&db, "me", &a).unwrap();
        assert_eq!(card(&db, "me", &a.id).unwrap(), a);
        assert_eq!(cards(&db, "me").unwrap().len(), 1);
        assert!(card(&db, "you", &a.id).is_err());
        assert!(delete_card(&db, "me", &a.id).unwrap());
    }

    #[test]
    fn the_day_distance_leaves_noise_out() {
        let p = [loc(45.0, 9.0, "", None), loc(45.00001, 9.0, "", None), loc(45.01, 9.0, "", None), loc(47.0, 9.0, "", None)];
        let d = day_distance(&p);
        assert!((1000.0..1200.0).contains(&d), "{d}");
    }
}
