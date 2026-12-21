//! What is playing right now, per user. Playback happens in the window (an
//! `<audio>` element in the user's browser), so the window reports its state
//! here when it changes; the assistant reads it back through
//! `music_now_playing`, and `GET /api/music/state` serves it to any other
//! part of the desktop that wants to show it.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// A report older than this is stale (the window was closed without a
/// final report, or the browser went away).
const STALE: Duration = Duration::from_secs(6 * 3600);

fn states() -> &'static Mutex<HashMap<String, (Instant, Value)>> {
    static S: OnceLock<Mutex<HashMap<String, (Instant, Value)>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Keep only the known fields, bounded, so a client cannot park megabytes
/// in the plugin's memory.
pub fn sanitize(v: &Value) -> Value {
    let s = |k: &str| -> Value {
        v.get(k)
            .and_then(|x| x.as_str())
            .map(|x| Value::String(x.chars().take(300).collect()))
            .unwrap_or(Value::Null)
    };
    let n = |k: &str| v.get(k).and_then(|x| x.as_f64()).filter(|x| x.is_finite()).map(|x| json!(x)).unwrap_or(Value::Null);
    let b = |k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    let kind = match v.get("kind").and_then(|x| x.as_str()) {
        Some("track") => "track",
        Some("station") => "station",
        _ => "none",
    };
    let repeat = match v.get("repeat").and_then(|x| x.as_str()) {
        Some("all") => "all",
        Some("one") => "one",
        _ => "off",
    };
    json!({
        "kind": kind,
        "playing": b("playing"),
        "track_id": s("track_id"),
        "title": s("title"),
        "artist": s("artist"),
        "album": s("album"),
        "station": s("station"),
        "stationuuid": s("stationuuid"),
        "cover_url": s("cover_url"),
        "position_s": n("position_s"),
        "duration_s": n("duration_s"),
        "volume": n("volume"),
        "muted": b("muted"),
        "shuffle": b("shuffle"),
        "repeat": repeat,
        "queue_length": n("queue_length"),
        "queue_index": n("queue_index"),
    })
}

pub fn report(uid: &str, v: &Value) {
    if let Ok(mut s) = states().lock() {
        if s.len() > 1000 {
            s.retain(|_, (at, _)| at.elapsed() < STALE);
        }
        s.insert(uid.to_string(), (Instant::now(), sanitize(v)));
    }
}

/// The last report, with the position advanced by the time since it was
/// made while playing.
pub fn current(uid: &str) -> Value {
    let Some((at, mut v)) = states().lock().ok().and_then(|s| s.get(uid).cloned()) else {
        return json!({ "kind": "none", "playing": false });
    };
    if at.elapsed() > STALE {
        return json!({ "kind": "none", "playing": false });
    }
    if v["playing"].as_bool() == Some(true) {
        if let Some(p) = v["position_s"].as_f64() {
            let mut now = p + at.elapsed().as_secs_f64();
            if let Some(d) = v["duration_s"].as_f64().filter(|d| *d > 0.0) {
                now = now.min(d);
            }
            v["position_s"] = json!((now * 10.0).round() / 10.0);
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_are_bounded_and_read_back() {
        assert_eq!(current("nobody")["kind"], "none");
        report(
            "u",
            &json!({ "kind": "track", "playing": false, "title": "x".repeat(1000), "position_s": 12.5,
                     "repeat": "bogus", "junk": [1, 2, 3] }),
        );
        let v = current("u");
        assert_eq!(v["kind"], "track");
        assert_eq!(v["title"].as_str().unwrap().len(), 300);
        assert_eq!(v["position_s"], 12.5);
        assert_eq!(v["repeat"], "off");
        assert!(v.get("junk").is_none());
    }
}
