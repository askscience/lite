//! The diary entry of a day, written from its GPS points.
//!
//! LiteAura asks its local model to turn the points into prose. In Lite the
//! assistant is the model that calls the tool, so this writes the facts (where
//! you stopped, from when to when, how far you went) with no model at all;
//! the assistant may hand better prose back (`generate_diary` with `content`).

use chrono::{Local, TimeZone};
use lite_compat::db::Db;
use lite_compat::errors::AppError;
use serde::Serialize;

use crate::osm::haversine_km;
use crate::store::{self, DiaryEntry, Location};

/// A stop longer than this is worth a line.
const STOP_MIN: i64 = 10;
/// Points this near belong to one stop (km).
const STOP_KM: f64 = 0.15;
/// At most this many lines, so at most as many place lookups.
const MAX_STOPS: usize = 12;

/// A place where the day stood still, or its first or last point.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stop {
    pub lat: f64,
    pub lon: f64,
    /// Local times, `HH:MM`.
    pub from: String,
    pub to: String,
    #[serde(skip)]
    minutes: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
}

fn clock(ts: Option<&str>) -> String {
    ts.and_then(store::parse_ts).map(|t| Local.from_utc_datetime(&t).format("%H:%M").to_string()).unwrap_or_default()
}

/// The day's stops in time order.
pub fn stops(points: &[Location]) -> Vec<Stop> {
    let mut all: Vec<Stop> = Vec::new();
    let mut i = 0;
    while i < points.len() {
        let a = &points[i];
        let mut j = i;
        while j + 1 < points.len() && haversine_km(a.latitude, a.longitude, points[j + 1].latitude, points[j + 1].longitude) <= STOP_KM {
            j += 1;
        }
        let b = &points[j];
        let at = |l: &Location| l.timestamp.as_deref().and_then(store::parse_ts);
        let minutes = match (at(a), at(b)) {
            (Some(x), Some(y)) => (y - x).num_minutes(),
            _ => 0,
        };
        if minutes >= STOP_MIN || i == 0 || j + 1 == points.len() {
            all.push(Stop { lat: a.latitude, lon: a.longitude, from: clock(a.timestamp.as_deref()), to: clock(b.timestamp.as_deref()), minutes, place: None });
        }
        i = j + 1;
    }
    // Too many: the first, the last and the longest ones.
    while all.len() > MAX_STOPS {
        let n = all.len();
        let k = (1..n - 1).min_by_key(|&k| all[k].minutes).unwrap_or(1);
        all.remove(k);
    }
    all
}

/// The entry's text: a Markdown list, one stop a line, and the distance.
pub fn write(stops: &[Stop], km: f64) -> String {
    let mut s = String::new();
    for p in stops {
        let name = p.place.clone().unwrap_or_else(|| format!("{:.4}, {:.4}", p.lat, p.lon));
        let when = if p.from == p.to { p.from.clone() } else { format!("{} - {}", p.from, p.to) };
        s.push_str(&format!("- **{name}** ({:.4}, {:.4}): {when}\n", p.lat, p.lon));
    }
    s.push_str(&format!("\n*{km:.1} km*"));
    s
}

/// The trip a day belongs to: the active one, else one whose dates hold it.
pub fn trip_of(db: &Db, user: &str, date: &str) -> Result<Option<store::Trip>, AppError> {
    let day = |t: &Option<String>| t.as_deref().and_then(|s| s.get(..10)).map(String::from);
    Ok(store::trips(db, user)?.into_iter().find(|t| match (day(&t.start_time), day(&t.end_time)) {
        (Some(a), Some(b)) => a.as_str() <= date && date <= b.as_str(),
        (Some(a), None) => t.status == "active" && a.as_str() <= date,
        _ => false,
    }))
}

/// Writes the entry of `date`: `content` when given, else the facts, with
/// `name_of` looking up each stop's place. The stops come back too, for the
/// assistant to write from.
pub fn generate(db: &Db, user: &str, date: &str, content: Option<&str>, mut name_of: impl FnMut(f64, f64) -> Option<String>) -> Result<(DiaryEntry, Vec<Stop>, f64), AppError> {
    let points = store::day_points(db, user, date)?;
    let km = store::day_distance(&points) / 1000.0;
    let trip = trip_of(db, user, date)?;
    let title = trip.as_ref().map(|t| t.name.clone()).unwrap_or_else(|| date.to_string());
    let trip_id = trip.map(|t| t.id);
    if let Some(text) = content.map(str::trim).filter(|t| !t.is_empty()) {
        let e = store::put_diary(db, user, trip_id.as_deref(), date, &title, text, true)?;
        return Ok((e, stops(&points), km));
    }
    if points.is_empty() {
        return Err(AppError::BadRequest(format!("No GPS points were recorded on {date}: nothing to write from. Pass content to write the entry yourself.")));
    }
    let mut list = stops(&points);
    for s in &mut list {
        s.place = name_of(s.lat, s.lon);
    }
    let e = store::put_diary(db, user, trip_id.as_deref(), date, &title, &write(&list, km), true)?;
    Ok((e, list, km))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(lat: f64, hm: &str) -> Location {
        Location { id: String::new(), trip_id: None, latitude: lat, longitude: 9.0, altitude: None, speed: None, heading: None, accuracy: None, timestamp: Some(format!("2026-05-01 {hm}:00")), source: "gps".into() }
    }

    #[test]
    fn stops_are_where_the_day_stood_still() {
        // Home, a drive, half an hour at the lake, a drive, arrival.
        let p = [at(45.0, "08:00"), at(45.1, "08:10"), at(45.2, "08:20"), at(45.2003, "08:35"), at(45.2005, "08:50"), at(45.3, "09:00"), at(45.4, "09:10")];
        let s = stops(&p);
        assert_eq!(s.iter().map(|s| s.lat).collect::<Vec<_>>(), [45.0, 45.2, 45.4]);
        assert_eq!(s[1].minutes, 30);
        let text = write(&[Stop { place: Some("Braies".into()), ..s[1].clone() }], 12.34);
        assert!(text.starts_with("- **Braies** (45.2000, 9.0000): ") && text.ends_with("*12.3 km*"), "{text}");
        assert!(stops(&[]).is_empty());
    }

    #[test]
    fn a_long_day_keeps_its_ends_and_longest_stops() {
        let mut p = Vec::new();
        for h in 0..20 {
            p.push(at(40.0 + h as f64, &format!("{h:02}:00")));
            p.push(at(40.0 + h as f64, &format!("{h:02}:{}", 15 + h)));
        }
        let s = stops(&p);
        assert_eq!(s.len(), MAX_STOPS);
        assert_eq!((s[0].lat, s[11].lat, s[1].lat), (40.0, 59.0, 49.0));
    }

    #[test]
    fn the_entry_is_written_or_taken_as_given() {
        let db = Db::open("sqlite::memory:").unwrap();
        db.migrate(crate::MIGRATIONS).unwrap();
        let today = Local::now().format("%Y-%m-%d").to_string();
        assert!(generate(&db, "me", &today, None, |_, _| None).is_err(), "no points");
        store::add_location(&db, "me", None, &store::Point { lat: 45.0, lon: 9.0, ..Default::default() }, "gps").unwrap();
        let (e, s, _) = generate(&db, "me", &today, None, |_, _| Some("Casa".into())).unwrap();
        assert!(e.content_markdown.contains("**Casa**") && s.len() == 1);
        let (e, _, _) = generate(&db, "me", &today, Some("Una bella giornata."), |_, _| None).unwrap();
        assert_eq!(e.content_markdown, "Una bella giornata.");
        assert_eq!(store::diary(&db, "me", 9).unwrap().len(), 1);
    }
}
