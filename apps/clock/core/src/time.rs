//! Pure time helpers: parsing what people (and models) type, and computing
//! when an alarm fires next. Nothing here touches the database, so all of it
//! is unit tested.

use chrono::{DateTime, Datelike, Duration, NaiveDate, NaiveTime, TimeZone};

/// Weekday bits: bit 0 is Monday, bit 6 is Sunday (`num_days_from_monday`).
/// A mask of 0 means "once": the alarm fires at the next matching time and
/// switches itself off.
pub const WEEKDAYS: i64 = 0b001_1111;
pub const WEEKEND: i64 = 0b110_0000;
pub const EVERY_DAY: i64 = 0b111_1111;

const DAY_NAMES: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// Parse a wall-clock time: `7`, `07:30`, `7.30`, `7h30`, `730`, `7am`,
/// `7:30 pm`, `19h`. Returns `(hour, minute)`.
pub fn parse_clock_time(raw: &str) -> Option<(u32, u32)> {
    let s = raw.trim().to_lowercase().replace(' ', "");
    if s.is_empty() {
        return None;
    }
    // A full ISO date-time ("2026-12-06T07:00") carries the time after the T.
    let s = match s.rsplit_once('t') {
        Some((date, time)) if date.contains('-') => time.to_string(),
        _ => s,
    };
    let (body, meridiem) = if let Some(b) = s.strip_suffix("am").or_else(|| s.strip_suffix("a.m.")) {
        (b.to_string(), Some(false))
    } else if let Some(b) = s.strip_suffix("pm").or_else(|| s.strip_suffix("p.m.")) {
        (b.to_string(), Some(true))
    } else {
        (s, None)
    };
    let body = body.trim_end_matches('h');
    let (h, m): (u32, u32) = if let Some((h, m)) = body.split_once([':', '.', 'h']) {
        // "07:30:00" keeps only hours and minutes.
        let m = m.split([':', '.']).next().unwrap_or("0");
        (h.parse().ok()?, if m.is_empty() { 0 } else { m.parse().ok()? })
    } else if body.len() >= 3 && body.chars().all(|c| c.is_ascii_digit()) {
        let (h, m) = body.split_at(body.len() - 2);
        (h.parse().ok()?, m.parse().ok()?)
    } else {
        (body.parse().ok()?, 0)
    };
    let h = match meridiem {
        Some(pm) => {
            if h == 0 || h > 12 {
                return None;
            }
            match (pm, h) {
                (false, 12) => 0,
                (true, 12) => 12,
                (true, h) => h + 12,
                (false, h) => h,
            }
        }
        None => h,
    };
    (h < 24 && m < 60).then_some((h, m))
}

/// Parse a duration: `10m`, `10 min`, `1h30`, `1h 30m 10s`, `90s`, `1:30`
/// (minutes:seconds), `1:30:00`, `10 minuti`, `2 ore`, or a bare number of
/// minutes. Returns milliseconds.
pub fn parse_duration_ms(raw: &str) -> Option<i64> {
    let s = raw.trim().to_lowercase();
    if s.is_empty() {
        return None;
    }
    if s.contains(':') {
        let parts: Vec<i64> = s.split(':').map(|p| p.trim().parse().ok()).collect::<Option<_>>()?;
        let secs = match parts.as_slice() {
            [m, sec] => m * 60 + sec,
            [h, m, sec] => h * 3600 + m * 60 + sec,
            _ => return None,
        };
        return (secs > 0).then_some(secs * 1000);
    }
    if let Ok(n) = s.parse::<f64>() {
        return (n > 0.0).then_some((n * 60_000.0).round() as i64);
    }
    // Number + unit pairs; a trailing bare number after hours means minutes
    // ("1h30"), after minutes means seconds ("2m30").
    let mut total = 0.0f64;
    let mut num = String::new();
    let mut last_unit = 0.0f64;
    let mut chars = s.chars().peekable();
    let mut matched = false;
    while let Some(c) = chars.next() {
        if c.is_ascii_digit() || c == '.' || c == ',' {
            num.push(if c == ',' { '.' } else { c });
            continue;
        }
        if c.is_whitespace() || c == '+' {
            continue;
        }
        let mut word = String::from(c);
        while let Some(&n) = chars.peek() {
            if n.is_alphabetic() {
                word.push(n);
                chars.next();
            } else {
                break;
            }
        }
        let unit = match word.as_str() {
            "h" | "hr" | "hrs" | "hour" | "hours" | "ora" | "ore" | "std" | "stunde" | "stunden" | "heure" | "heures" => 3600.0,
            "m" | "min" | "mins" | "minute" | "minutes" | "minuto" | "minuti" | "minuten" | "minutos" => 60.0,
            "s" | "sec" | "secs" | "second" | "seconds" | "secondo" | "secondi" | "sekunden" | "segundos" | "secondes" => 1.0,
            "e" | "and" | "und" | "et" | "y" => continue,
            _ => return None,
        };
        let n: f64 = if num.is_empty() { 1.0 } else { num.parse().ok()? };
        total += n * unit;
        num.clear();
        last_unit = unit;
        matched = true;
    }
    if !num.is_empty() {
        let n: f64 = num.parse().ok()?;
        total += n * if last_unit == 3600.0 { 60.0 } else if last_unit == 60.0 { 1.0 } else { 60.0 };
        matched = true;
    }
    (matched && total > 0.0).then_some((total * 1000.0).round() as i64)
}

/// Parse repeat days from a JSON value: an array of day names, a string such
/// as `"weekdays"`, `"weekends"`, `"daily"`, `"once"`, `"mon,wed,fri"`, or a
/// number (the mask itself). Unknown input is `None`.
pub fn parse_days(value: &serde_json::Value) -> Option<i64> {
    match value {
        serde_json::Value::Null => None,
        serde_json::Value::Number(n) => n.as_i64().map(|m| m & EVERY_DAY),
        serde_json::Value::Array(items) => {
            let mut mask = 0;
            for item in items {
                mask |= match item {
                    serde_json::Value::Number(n) => {
                        // 0..6 Monday-first, or 1..7 ISO.
                        let i = n.as_i64()?;
                        if (1..=7).contains(&i) { 1 << (i - 1) } else if i == 0 { 1 } else { return None }
                    }
                    serde_json::Value::String(s) => parse_days_str(s)?,
                    _ => return None,
                };
            }
            Some(mask)
        }
        serde_json::Value::String(s) => parse_days_str(s),
        _ => None,
    }
}

fn parse_days_str(raw: &str) -> Option<i64> {
    let s = raw.trim().to_lowercase();
    match s.as_str() {
        "" | "once" | "never" | "none" | "no" | "una volta" => return Some(0),
        "daily" | "every day" | "everyday" | "all" | "always" | "ogni giorno" | "tutti i giorni" => return Some(EVERY_DAY),
        "weekdays" | "workdays" | "weekday" | "mon-fri" | "feriali" | "giorni feriali" => return Some(WEEKDAYS),
        "weekends" | "weekend" | "sat-sun" | "fine settimana" => return Some(WEEKEND),
        _ => {}
    }
    let mut mask = 0;
    for part in s.split([',', ' ', ';', '/', '|']).filter(|p| !p.is_empty() && *p != "and" && *p != "e") {
        mask |= 1 << day_index(part)?;
    }
    (mask != 0).then_some(mask)
}

/// Monday-first index of a day name in English or Italian, long or short.
fn day_index(word: &str) -> Option<u32> {
    let w = word.trim_matches(|c: char| !c.is_alphabetic());
    let table: [(&[&str], u32); 7] = [
        (&["mo", "mon", "monday", "lun", "lunedi", "lunedì"], 0),
        (&["tu", "tue", "tues", "tuesday", "mar", "martedi", "martedì"], 1),
        (&["we", "wed", "wednesday", "mer", "mercoledi", "mercoledì"], 2),
        (&["th", "thu", "thur", "thurs", "thursday", "gio", "giovedi", "giovedì"], 3),
        (&["fr", "fri", "friday", "ven", "venerdi", "venerdì"], 4),
        (&["sa", "sat", "saturday", "sab", "sabato"], 5),
        (&["su", "sun", "sunday", "dom", "domenica"], 6),
    ];
    table.iter().find(|(names, _)| names.contains(&w)).map(|(_, i)| *i)
}

/// The mask as a list of short English day names (`["mon", "wed"]`).
pub fn days_list(mask: i64) -> Vec<&'static str> {
    (0..7).filter(|i| mask & (1 << i) != 0).map(|i| DAY_NAMES[i]).collect()
}

/// English summary for the model: "once", "every day", "weekdays",
/// "weekends" or "mon, wed".
pub fn days_summary(mask: i64) -> String {
    match mask & EVERY_DAY {
        0 => "once".into(),
        EVERY_DAY => "every day".into(),
        WEEKDAYS => "weekdays".into(),
        WEEKEND => "weekends".into(),
        m => days_list(m).join(", "),
    }
}

/// The local wall-clock time `hour:minute` on `date`, resolved in `tz`. A time
/// that falls in a DST gap moves forward by the gap (02:30 on the spring
/// change becomes 03:30); an ambiguous one takes the first occurrence.
fn resolve_local<Tz: TimeZone>(tz: &Tz, date: NaiveDate, hour: u32, minute: u32) -> Option<DateTime<Tz>> {
    let naive = date.and_time(NaiveTime::from_hms_opt(hour, minute, 0)?);
    if let Some(dt) = tz.from_local_datetime(&naive).earliest() {
        return Some(dt);
    }
    // A DST gap: try the following hour.
    tz.from_local_datetime(&(naive + Duration::hours(1))).earliest()
}

/// The first time strictly after `now` at which an alarm set for
/// `hour:minute` on `days` (0 = any day, once) rings, in `now`'s zone.
pub fn next_fire<Tz: TimeZone>(now: &DateTime<Tz>, hour: u32, minute: u32, days: i64) -> Option<DateTime<Tz>> {
    let tz = now.timezone();
    let today = now.date_naive();
    for offset in 0..=8 {
        let date = today + Duration::days(offset);
        let bit = 1 << date.weekday().num_days_from_monday();
        if days & EVERY_DAY != 0 && days & bit == 0 {
            continue;
        }
        if let Some(dt) = resolve_local(&tz, date, hour, minute) {
            if dt > *now {
                return Some(dt);
            }
        }
    }
    None
}

/// "1 h 05 min", "4 min 10 s", "35 s": the English rendering of a span for
/// the model's replies.
pub fn human_span(ms: i64) -> String {
    let secs = (ms.max(0) + 999) / 1000;
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        if m > 0 { format!("{h} h {m:02} min") } else { format!("{h} h") }
    } else if m > 0 {
        if s > 0 { format!("{m} min {s} s") } else { format!("{m} min") }
    } else {
        format!("{s} s")
    }
}

/// `"+05:30"` style offset from seconds east of UTC.
pub fn offset_label(secs: i32) -> String {
    let sign = if secs < 0 { '-' } else { '+' };
    let a = secs.unsigned_abs();
    format!("{sign}{:02}:{:02}", a / 3600, (a % 3600) / 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono_tz::Europe::Rome;

    #[test]
    fn clock_times() {
        assert_eq!(parse_clock_time("7"), Some((7, 0)));
        assert_eq!(parse_clock_time("07:30"), Some((7, 30)));
        assert_eq!(parse_clock_time("7.05"), Some((7, 5)));
        assert_eq!(parse_clock_time("7h30"), Some((7, 30)));
        assert_eq!(parse_clock_time("19h"), Some((19, 0)));
        assert_eq!(parse_clock_time("730"), Some((7, 30)));
        assert_eq!(parse_clock_time("1945"), Some((19, 45)));
        assert_eq!(parse_clock_time("7am"), Some((7, 0)));
        assert_eq!(parse_clock_time("12 am"), Some((0, 0)));
        assert_eq!(parse_clock_time("12pm"), Some((12, 0)));
        assert_eq!(parse_clock_time("7:30 PM"), Some((19, 30)));
        assert_eq!(parse_clock_time("06:45:00"), Some((6, 45)));
        assert_eq!(parse_clock_time("2026-12-06T07:15"), Some((7, 15)));
        assert_eq!(parse_clock_time("25:00"), None);
        assert_eq!(parse_clock_time("13pm"), None);
        assert_eq!(parse_clock_time("soon"), None);
    }

    #[test]
    fn durations() {
        assert_eq!(parse_duration_ms("10m"), Some(600_000));
        assert_eq!(parse_duration_ms("10 min"), Some(600_000));
        assert_eq!(parse_duration_ms("10 minuti"), Some(600_000));
        assert_eq!(parse_duration_ms("1h30"), Some(5_400_000));
        assert_eq!(parse_duration_ms("1h 30m 10s"), Some(5_410_000));
        assert_eq!(parse_duration_ms("2m30"), Some(150_000));
        assert_eq!(parse_duration_ms("90s"), Some(90_000));
        assert_eq!(parse_duration_ms("1:30"), Some(90_000));
        assert_eq!(parse_duration_ms("1:00:00"), Some(3_600_000));
        assert_eq!(parse_duration_ms("2 ore e 5 minuti"), Some(7_500_000));
        assert_eq!(parse_duration_ms("5"), Some(300_000));
        assert_eq!(parse_duration_ms("1.5h"), Some(5_400_000));
        assert_eq!(parse_duration_ms("0"), None);
        assert_eq!(parse_duration_ms("forever"), None);
    }

    #[test]
    fn days() {
        use serde_json::json;
        assert_eq!(parse_days(&json!("weekdays")), Some(WEEKDAYS));
        assert_eq!(parse_days(&json!("daily")), Some(EVERY_DAY));
        assert_eq!(parse_days(&json!("once")), Some(0));
        assert_eq!(parse_days(&json!("mon, wed and fri")), Some(0b10101));
        assert_eq!(parse_days(&json!(["sat", "domenica"])), Some(WEEKEND));
        assert_eq!(parse_days(&json!([1, 7])), Some(0b100_0001));
        assert_eq!(parse_days(&json!("blursday")), None);
        assert_eq!(days_summary(WEEKDAYS), "weekdays");
        assert_eq!(days_summary(0b101), "mon, wed");
    }

    #[test]
    fn next_fire_once_and_repeating() {
        // Saturday 5 December 2026, 08:00 in Rome.
        let now = Rome.with_ymd_and_hms(2026, 12, 5, 8, 0, 0).unwrap();
        // Later today.
        assert_eq!(next_fire(&now, 9, 0, 0).unwrap(), Rome.with_ymd_and_hms(2026, 12, 5, 9, 0, 0).unwrap());
        // Already past: tomorrow.
        assert_eq!(next_fire(&now, 7, 0, 0).unwrap(), Rome.with_ymd_and_hms(2026, 12, 6, 7, 0, 0).unwrap());
        // Exactly now is not "after now".
        assert_eq!(next_fire(&now, 8, 0, 0).unwrap(), Rome.with_ymd_and_hms(2026, 12, 6, 8, 0, 0).unwrap());
        // Weekdays from a Saturday: Monday.
        assert_eq!(next_fire(&now, 7, 0, WEEKDAYS).unwrap(), Rome.with_ymd_and_hms(2026, 12, 7, 7, 0, 0).unwrap());
        // Only Saturdays, time already past: next week.
        assert_eq!(next_fire(&now, 7, 0, 1 << 5).unwrap(), Rome.with_ymd_and_hms(2026, 12, 12, 7, 0, 0).unwrap());
    }

    #[test]
    fn next_fire_across_dst() {
        // Spring forward in Rome: 29 March 2026, 02:00 becomes 03:00.
        let now = Rome.with_ymd_and_hms(2026, 3, 28, 23, 0, 0).unwrap();
        let fire = next_fire(&now, 2, 30, 0).unwrap();
        assert_eq!(fire.naive_local().to_string(), "2026-03-29 03:30:00");
        // Fall back: 25 October 2026, 02:30 happens twice; the first wins.
        let now = Rome.with_ymd_and_hms(2026, 10, 24, 23, 0, 0).unwrap();
        let fire = next_fire(&now, 2, 30, 0).unwrap();
        assert_eq!(fire.offset().to_string(), "CEST");
    }

    #[test]
    fn spans_and_offsets() {
        assert_eq!(human_span(600_000), "10 min");
        assert_eq!(human_span(3_900_000), "1 h 05 min");
        assert_eq!(human_span(250_000), "4 min 10 s");
        assert_eq!(human_span(1), "1 s");
        assert_eq!(offset_label(19_800), "+05:30");
        assert_eq!(offset_label(-18_000), "-05:00");
    }
}
