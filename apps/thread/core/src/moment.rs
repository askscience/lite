//! One thing on the thread.

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeZone, Utc};
use serde::{Deserialize, Serialize};

/// Where a thing stands from now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum When {
    #[default]
    Past,
    Now,
    Next,
}

/// What a tap does.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Open {
    #[default]
    Nothing,
    /// A message to a Lite app ("open <id>").
    App { app: String, message: String },
    File(String),
    /// A window that is open now (sway's container).
    Window(i64),
    /// A program by its desktop entry.
    Program(String),
    /// The things inside it, on the thread.
    Inside,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Moment {
    /// "<app>:<the app's own id>", the same at every reading.
    pub id: String,
    /// The app's short name: "notes", "files"…
    pub app: String,
    pub title: String,
    pub sub: String,
    /// Seconds since the epoch; `end` is 0 without one.
    pub at: i64,
    pub end: i64,
    /// Only the day is known.
    pub all_day: bool,
    pub when: When,
    pub open: Open,
    /// Folder, sender, list: things of one place belong together.
    pub place: String,
    /// More words a search finds it by.
    pub words: String,
    /// A picture's file.
    pub picture: Option<String>,
    /// How many questions a chat has.
    #[serde(default)]
    pub parts: u32,
    /// What a group, a day or a month holds.
    pub inside: Vec<Moment>,
}

impl Moment {
    /// How many things it stands for.
    pub fn count(&self) -> usize {
        if self.inside.is_empty() { 1 } else { self.inside.iter().map(Moment::count).sum() }
    }

    pub fn is_group(&self) -> bool {
        !self.inside.is_empty()
    }

    /// Finds a thing here or inside.
    pub fn find(&self, id: &str) -> Option<&Moment> {
        if self.id == id { Some(self) } else { self.inside.iter().find_map(|m| m.find(id)) }
    }
}

/// The seconds of a time as the apps write it: RFC 3339, SQLite's `datetime('now')`
/// (both UTC) or a number of seconds or milliseconds.
pub fn stamp(s: &str) -> Option<i64> {
    let s = s.trim();
    if let Ok(n) = s.parse::<i64>() {
        return Some(seconds(n));
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.timestamp());
    }
    ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S%.f"].iter().find_map(|f| NaiveDateTime::parse_from_str(s, f).ok()).map(|t| Utc.from_utc_datetime(&t).timestamp())
}

/// Seconds, whether `n` counts seconds or milliseconds.
pub fn seconds(n: i64) -> i64 {
    if n.abs() > 100_000_000_000 { n / 1000 } else { n }
}

/// The local day of a time.
pub fn day_of(at: i64) -> NaiveDate {
    Local.timestamp_opt(at, 0).single().map_or(NaiveDate::from_ymd_opt(1970, 1, 1).unwrap_or_default(), |t| t.date_naive())
}

/// The seconds of a local day and time ("HH:MM"; the start of the day without one).
pub fn local(day: NaiveDate, time: &str) -> i64 {
    let t = NaiveTime::parse_from_str(time, "%H:%M").unwrap_or(NaiveTime::MIN);
    at_time(day, t)
}

fn at_time(day: NaiveDate, t: NaiveTime) -> i64 {
    let naive = day.and_time(t);
    // An hour that the clocks skip counts as the next one.
    Local.from_local_datetime(&naive).earliest().or_else(|| Local.from_local_datetime(&(naive + chrono::Duration::hours(1))).earliest()).map_or(0, |t| t.timestamp())
}

/// The start of a day, and of the day after.
pub fn bounds(day: NaiveDate) -> (i64, i64) {
    (local(day, ""), local(day.succ_opt().unwrap_or(day), ""))
}

/// The first day of a month and of the next one.
pub fn month(year: i32, month: u32) -> (NaiveDate, NaiveDate) {
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or_default();
    let next = if month >= 12 { NaiveDate::from_ymd_opt(year + 1, 1, 1) } else { NaiveDate::from_ymd_opt(year, month + 1, 1) };
    (first, next.unwrap_or(first))
}

/// Year and month of a day.
pub fn ym(day: NaiveDate) -> (i32, u32) {
    (day.year(), day.month())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_way_the_apps_write_a_time() {
        let t = 1_767_000_000;
        assert_eq!(stamp("2025-12-29T09:20:00Z"), Some(t));
        assert_eq!(stamp("2025-12-29 09:20:00"), Some(t));
        assert_eq!(stamp("2025-12-29T09:20:00.123Z"), Some(t));
        assert_eq!(stamp("1767000000"), Some(t));
        assert_eq!(stamp("1767000000123"), Some(t));
        assert_eq!(stamp(""), None);
        assert_eq!(stamp("tomorrow"), None);
    }

    #[test]
    fn a_day_holds_its_own_times() {
        let d = NaiveDate::from_ymd_opt(2026, 3, 29).unwrap();
        let (a, b) = bounds(d);
        assert!(b > a && b - a <= 25 * 3600);
        assert_eq!(day_of(a), d);
        assert_eq!(day_of(b - 1), d);
        assert_eq!(day_of(local(d, "23:59")), d);
        assert_eq!(month(2026, 12), (NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(), NaiveDate::from_ymd_opt(2027, 1, 1).unwrap()));
    }
}
