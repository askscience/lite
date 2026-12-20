//! Reading alarm and timer fields from JSON, shared by the window's routes and
//! the assistant's tools so both accept the same shapes.

use serde_json::Value;
use lite_compat::errors::AppError;

use crate::store::AlarmPatch;
use crate::time::{parse_clock_time, parse_days, parse_duration_ms};

fn str_of<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str)).map(str::trim).filter(|s| !s.is_empty())
}

fn num_of(v: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|k| {
        let x = v.get(*k)?;
        x.as_f64().or_else(|| x.as_str().and_then(|s| s.trim().parse().ok()))
    })
}

/// Alarm fields: `time` ("07:30", "7am"; also `at`/`when`), or `hour` and
/// `minute`; `days`/`repeat`; `label`/`name`; `sound`; `snooze_minutes`;
/// `enabled`; `cancel_snooze`.
pub fn alarm_patch(v: &Value) -> Result<AlarmPatch, AppError> {
    let mut p = AlarmPatch::default();
    if let Some(t) = str_of(v, &["time", "at", "when", "alarm_time"]) {
        let (h, m) = parse_clock_time(t).ok_or_else(|| AppError::BadRequest(format!("cannot read the time '{t}'")))?;
        p.hour = Some(h);
        p.minute = Some(m);
    } else if let Some(h) = num_of(v, &["hour"]) {
        p.hour = Some(h as u32);
        p.minute = Some(num_of(v, &["minute", "minutes"]).unwrap_or(0.0) as u32);
    }
    for key in ["days", "repeat", "repeat_days", "recurrence"] {
        if let Some(d) = v.get(key).filter(|d| !d.is_null()) {
            p.days = Some(parse_days(d).ok_or_else(|| AppError::BadRequest(format!("cannot read the days '{d}'")))?);
            break;
        }
    }
    if let Some(l) = ["label", "name", "title"].iter().find_map(|k| v.get(*k).and_then(Value::as_str)) {
        p.label = Some(l.to_string());
    }
    p.sound = str_of(v, &["sound", "tone", "ringtone"]).map(str::to_string);
    p.snooze_min = num_of(v, &["snooze_minutes", "snooze", "snooze_min"]).map(|n| n.round() as i64);
    p.enabled = v.get("enabled").and_then(Value::as_bool);
    p.cancel_snooze = v.get("cancel_snooze").and_then(Value::as_bool).unwrap_or(false);
    Ok(p)
}

/// A duration in milliseconds from `duration_ms`, `duration` ("10m",
/// "1h30", "90s"), or `hours`/`minutes`/`seconds` (summed).
pub fn duration_ms(v: &Value) -> Result<Option<i64>, AppError> {
    if let Some(ms) = num_of(v, &["duration_ms", "ms"]) {
        return Ok(Some(ms.round() as i64));
    }
    if let Some(d) = v.get("duration").or_else(|| v.get("length")).or_else(|| v.get("for")) {
        if let Some(n) = d.as_f64() {
            // A bare number from a model is seconds when large, minutes when small.
            return Ok(Some(if n >= 100.0 { (n * 1000.0) as i64 } else { (n * 60_000.0) as i64 }));
        }
        if let Some(s) = d.as_str().filter(|s| !s.trim().is_empty()) {
            return parse_duration_ms(s)
                .map(Some)
                .ok_or_else(|| AppError::BadRequest(format!("cannot read the duration '{s}'")));
        }
    }
    let h = num_of(v, &["hours", "h"]).unwrap_or(0.0);
    let m = num_of(v, &["minutes", "mins", "m"]).unwrap_or(0.0);
    let s = num_of(v, &["seconds", "secs", "s"]).unwrap_or(0.0);
    let total = ((h * 3600.0 + m * 60.0 + s) * 1000.0).round() as i64;
    Ok((total > 0).then_some(total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn alarm_fields() {
        let p = alarm_patch(&json!({ "time": "7am", "days": "weekdays", "label": "Work", "snooze_minutes": 5 })).unwrap();
        assert_eq!((p.hour, p.minute, p.days, p.snooze_min), (Some(7), Some(0), Some(crate::time::WEEKDAYS), Some(5)));
        assert_eq!(p.label.as_deref(), Some("Work"));
        let p = alarm_patch(&json!({ "hour": 6, "minute": "45" })).unwrap();
        assert_eq!((p.hour, p.minute), (Some(6), Some(45)));
        assert!(alarm_patch(&json!({ "time": "later" })).is_err());
        assert!(alarm_patch(&json!({ "enabled": false })).unwrap().hour.is_none());
    }

    #[test]
    fn durations() {
        assert_eq!(duration_ms(&json!({ "duration": "10m" })).unwrap(), Some(600_000));
        assert_eq!(duration_ms(&json!({ "minutes": 10 })).unwrap(), Some(600_000));
        assert_eq!(duration_ms(&json!({ "minutes": 1, "seconds": 30 })).unwrap(), Some(90_000));
        assert_eq!(duration_ms(&json!({ "duration": 5 })).unwrap(), Some(300_000));
        assert_eq!(duration_ms(&json!({ "duration": 300 })).unwrap(), Some(300_000));
        assert_eq!(duration_ms(&json!({ "duration_ms": 1500 })).unwrap(), Some(1500));
        assert_eq!(duration_ms(&json!({})).unwrap(), None);
        assert!(duration_ms(&json!({ "duration": "a while" })).is_err());
    }
}
