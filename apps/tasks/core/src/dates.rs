//! Date and time helpers for the tasks plugin.
//!
//! Everything is local wall-clock time stored as text: dates "YYYY-MM-DD",
//! times "HH:MM", reminder moments "YYYY-MM-DDTHH:MM". Text compares in the
//! same order as time, so SQL can filter with plain string comparisons.

use chrono::{Datelike, Days, Local, Months, NaiveDate, NaiveDateTime, NaiveTime, Timelike};

/// The local "now", truncated to the minute.
pub fn now_local() -> NaiveDateTime {
    let now = Local::now().naive_local();
    now.with_second(0).and_then(|n| n.with_nanosecond(0)).unwrap_or(now)
}

pub fn fmt_date(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

pub fn fmt_time(t: NaiveTime) -> String {
    t.format("%H:%M").to_string()
}

pub fn fmt_moment(dt: NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M").to_string()
}

pub fn parse_date(s: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(s.trim(), "%Y-%m-%d").ok()
}

pub fn parse_time(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s.trim(), "%H:%M").ok()
}

/// "YYYY-MM-DDTHH:MM" (or with a space, seconds or a zone suffix, which is
/// dropped: reminders are local wall-clock moments).
pub fn parse_moment(s: &str) -> Option<NaiveDateTime> {
    let t = s.trim();
    if t.len() < 16 {
        return None;
    }
    let date = parse_date(&t[..10])?;
    let rest = t[10..].trim_start_matches(['T', 't', ' ']);
    let clock: String = rest.chars().take(5).collect();
    let time = parse_time(&clock)?;
    Some(date.and_time(time))
}

/// Normalize a time to "HH:MM" (24-hour). Empty input gives empty output.
/// Accepts "9", "9:30", "14:00", "9.30", "9:30am", "5pm", "12:00 am",
/// "08:15:00".
pub fn normalize_time(s: &str) -> Result<String, String> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(String::new());
    }
    clock_from(&t.to_lowercase()).map(fmt_time).ok_or_else(|| format!("invalid time \"{s}\": use HH:MM"))
}

/// A clock reading such as "9", "9:30", "9.30", "9am", "9:30pm", "21:05:00".
pub fn clock_from(text: &str) -> Option<NaiveTime> {
    let mut body = text.trim().to_string();
    let mut pm: Option<bool> = None;
    for (suffix, is_pm) in [("p.m.", true), ("a.m.", false), ("pm", true), ("am", false)] {
        if let Some(stripped) = body.strip_suffix(suffix) {
            pm = Some(is_pm);
            body = stripped.trim().to_string();
            break;
        }
    }
    let body = body.replace('.', ":");
    let parts: Vec<&str> = body.split(':').collect();
    let parts = if parts.len() == 3 && parts[2].parse::<u32>().is_ok_and(|s| s < 60) {
        &parts[..2]
    } else {
        &parts[..]
    };
    if parts.iter().any(|p| p.is_empty() || p.len() > 2 || !p.chars().all(|c| c.is_ascii_digit())) {
        return None;
    }
    let (mut h, m): (u32, u32) = match parts.len() {
        1 => (parts[0].parse().ok()?, 0),
        2 => {
            if parts[1].len() != 2 {
                return None;
            }
            (parts[0].parse().ok()?, parts[1].parse().ok()?)
        }
        _ => return None,
    };
    match pm {
        Some(true) if h > 12 || h == 0 => return None,
        Some(false) if h > 12 || h == 0 => return None,
        Some(true) if h < 12 => h += 12,
        Some(false) if h == 12 => h = 0,
        _ => {}
    }
    NaiveTime::from_hms_opt(h, m, 0)
}

/// The next occurrence of a repeating task: `interval` units after `from`.
/// Monthly and yearly steps keep the day, clamped to the month's last day
/// (Jan 31 + 1 month = Feb 28/29).
pub fn step(from: NaiveDate, unit: &str, interval: i64) -> Option<NaiveDate> {
    let n = interval.clamp(1, 999) as u64;
    match unit {
        "daily" => from.checked_add_days(Days::new(n)),
        "weekly" => from.checked_add_days(Days::new(n * 7)),
        "monthly" => from.checked_add_months(Months::new(n as u32)),
        "yearly" => from.checked_add_months(Months::new(n as u32 * 12)),
        _ => None,
    }
}

/// The due date of the occurrence after `due`: one step, then more steps
/// until it is no longer in the past, so completing a long-overdue daily
/// task does not leave a trail of overdue copies.
pub fn next_due(due: NaiveDate, unit: &str, interval: i64, today: NaiveDate) -> Option<NaiveDate> {
    let mut next = step(due, unit, interval)?;
    let mut guard = 0;
    while next < today && guard < 5000 {
        next = step(next, unit, interval)?;
        guard += 1;
    }
    Some(next)
}

/// Canonical repeat unit for the spellings users and models use.
pub fn repeat_unit(s: &str) -> Option<&'static str> {
    match s.trim().to_lowercase().as_str() {
        "" | "none" | "never" | "no" | "off" | "nessuna" | "mai" => Some(""),
        "day" | "days" | "daily" | "giorno" | "giorni" | "giornaliero" | "quotidiano" => Some("daily"),
        "week" | "weeks" | "weekly" | "settimana" | "settimane" | "settimanale" => Some("weekly"),
        "month" | "months" | "monthly" | "mese" | "mesi" | "mensile" => Some("monthly"),
        "year" | "years" | "yearly" | "annually" | "annual" | "anno" | "anni" | "annuale" => Some("yearly"),
        _ => None,
    }
}

/// The weekday after `from` (strictly later) with the given number
/// (0 = Monday).
pub fn next_weekday(from: NaiveDate, weekday: u32, include_today: bool) -> NaiveDate {
    let cur = from.weekday().num_days_from_monday();
    let mut delta = (7 + weekday as i64 - cur as i64) % 7;
    if delta == 0 && !include_today {
        delta = 7;
    }
    from + chrono::Duration::days(delta)
}

/// First day of the month after `d`.
pub fn first_of_next_month(d: NaiveDate) -> NaiveDate {
    let (y, m) = if d.month() == 12 { (d.year() + 1, 1) } else { (d.year(), d.month() + 1) };
    NaiveDate::from_ymd_opt(y, m, 1).unwrap_or(d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> NaiveDate {
        parse_date(s).unwrap()
    }

    #[test]
    fn times() {
        assert_eq!(normalize_time("9:30").unwrap(), "09:30");
        assert_eq!(normalize_time("9.30").unwrap(), "09:30");
        assert_eq!(normalize_time("9:30am").unwrap(), "09:30");
        assert_eq!(normalize_time("5pm").unwrap(), "17:00");
        assert_eq!(normalize_time("12:00 am").unwrap(), "00:00");
        assert_eq!(normalize_time("12pm").unwrap(), "12:00");
        assert_eq!(normalize_time("08:15:00").unwrap(), "08:15");
        assert_eq!(normalize_time("").unwrap(), "");
        assert!(normalize_time("25:00").is_err());
        assert!(normalize_time("13pm").is_err());
        assert!(normalize_time("9:3").is_err());
    }

    #[test]
    fn moments() {
        let m = parse_moment("2026-12-05T09:30:00Z").unwrap();
        assert_eq!(fmt_moment(m), "2026-12-05T09:30");
        assert_eq!(fmt_moment(parse_moment("2026-12-05 21:05").unwrap()), "2026-12-05T21:05");
        assert!(parse_moment("2026-12-05").is_none());
    }

    #[test]
    fn repeat_steps() {
        assert_eq!(step(d("2026-01-31"), "monthly", 1), Some(d("2026-02-28")));
        assert_eq!(step(d("2024-02-29"), "yearly", 1), Some(d("2025-02-28")));
        assert_eq!(step(d("2026-12-05"), "weekly", 2), Some(d("2026-12-19")));
        assert_eq!(step(d("2026-12-05"), "daily", 3), Some(d("2026-12-08")));
        assert_eq!(step(d("2026-12-05"), "", 1), None);
    }

    #[test]
    fn next_due_skips_the_past() {
        let today = d("2026-12-05");
        assert_eq!(next_due(d("2026-12-01"), "daily", 1, today), Some(d("2026-12-05")));
        assert_eq!(next_due(d("2026-12-05"), "daily", 1, today), Some(d("2026-12-06")));
        assert_eq!(next_due(d("2026-11-01"), "monthly", 1, today), Some(d("2027-01-01")));
    }

    #[test]
    fn weekdays() {
        // 2026-12-05 is a Saturday.
        let sat = d("2026-12-05");
        assert_eq!(next_weekday(sat, 0, false), d("2026-12-07"));
        assert_eq!(next_weekday(sat, 5, false), d("2026-12-12"));
        assert_eq!(next_weekday(sat, 5, true), sat);
        assert_eq!(first_of_next_month(d("2026-12-05")), d("2027-01-01"));
    }

    #[test]
    fn units() {
        assert_eq!(repeat_unit("Weekly"), Some("weekly"));
        assert_eq!(repeat_unit("mesi"), Some("monthly"));
        assert_eq!(repeat_unit("none"), Some(""));
        assert_eq!(repeat_unit("fortnightly"), None);
    }
}
