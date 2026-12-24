//! `lite-clock --mcp`: the Clock tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Ported from LiteAura's clock agent tools
//! (`plugins/clock/src/tools`): same names, parameters and results, on the
//! window's database (`~/.local/share/lite/clock/clock.db`) through the same
//! core.
//!
//! LiteAura's host rang alarms and timers; in Lite the app does
//! (`store::process_due`). After an alarm or timer changes, the running app is
//! told `refresh` (it plans its next wake); when it is not running it is
//! started without a window (`lite-clock background`), so what was set rings.

use std::cell::OnceCell;
use std::rc::Rc;

use lite_clock_core::store;
use lite_clock_core::time::human_span;
use lite_clock_core::MIGRATIONS;
use lite_compat::db::Db;
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use serde_json::{json, Value};

use crate::{APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Clock");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// The database, opened (and migrated) on the first call.
#[derive(Default)]
struct Ctx {
    db: OnceCell<Db>,
}

impl Ctx {
    fn db(&self) -> Result<&Db, ToolError> {
        if let Some(db) = self.db.get() {
            return Ok(db);
        }
        let path = lite_core::paths::data_dir("clock").join("clock.db");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let db = Db::open_file(&path).map_err(|e| ToolError::new(format!("{}: {e}", path.display())))?;
        if let Err(e) = db.migrate(MIGRATIONS) {
            eprintln!("{APP}: migrations: {e}");
        }
        Ok(self.db.get_or_init(|| db))
    }
}

/// An alarm or a timer changed: the widgets show it, the app plans its next
/// ring. With no app running one is started without a window (it ends by
/// itself when nothing is left to ring); not without a display.
fn scheduled() {
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
    if lite_core::bus::send(APP, "refresh") || std::env::var_os("WAYLAND_DISPLAY").is_none() {
        return;
    }
    let exe = std::env::current_exe().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|_| APP.to_string());
    let _ = std::process::Command::new("sh").arg("-c").arg(r#"setsid "$0" background >/dev/null 2>&1 &"#).arg(exe).status();
    // Until it answers: an app opened right after would start beside it and fail on the same socket.
    for _ in 0..100 {
        if lite_core::bus::send(APP, "refresh") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

type Handler = fn(&Ctx, &Value) -> Result<Value, ToolError>;

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx::default());
    let t = |name: &str, f: Handler| {
        let ctx = ctx.clone();
        Tool::new(name, move |a| f(&ctx, a))
    };
    let sound = json!({ "type": "string", "enum": ["classic", "chime", "digital", "gentle", "bell"] });
    vec![
        t("clock_alarm", alarm)
            .title("Alarms")
            .description("Create, list, delete, switch on/off or change alarms. Returns the alarm with rings_in and rings_at.")
            .aliases(&["set_alarm", "alarm", "wake_me", "alarm_create", "create_alarm", "list_alarms", "delete_alarm"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["create", "list", "delete", "toggle", "update"], "description": "Default: create when time or in_minutes is given, else list." },
                    "time": { "type": "string", "description": "07:00, 7am, 19:30." },
                    "in_minutes": { "type": "number", "description": "Create: ring this many minutes from now instead of at a time." },
                    "days": { "type": ["string", "array"], "items": { "type": "string" }, "description": "once (default), daily, weekdays, weekends, or day names [\"mon\",\"wed\"]." },
                    "label": { "type": "string" },
                    "sound": sound,
                    "snooze_minutes": { "type": "integer", "minimum": 1 },
                    "enabled": { "type": "boolean", "description": "Toggle: the state to set (else it flips)." },
                    "alarm": { "type": "string", "description": "Delete, toggle, update: the alarm's id, label or time." }
                }
            }))
            .destructive(),
        t("clock_timer", timer)
            .title("Timers")
            .description("Start, list, cancel, pause, resume or extend countdown timers; several can run at once.")
            .aliases(&["timer", "set_timer", "start_timer", "countdown", "list_timers", "cancel_timer"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["start", "list", "cancel", "pause", "resume", "extend"], "description": "Default: start when a duration or preset is given, else list." },
                    "duration": { "type": ["string", "number"], "description": "10m, 1h30, 90s. Extend: the time to add (default 1 minute)." },
                    "hours": { "type": "number" },
                    "minutes": { "type": "number" },
                    "seconds": { "type": "number" },
                    "label": { "type": "string" },
                    "preset": { "type": "string", "description": "Start: the name of a saved preset instead of a duration." },
                    "sound": sound,
                    "timer": { "type": "string", "description": "The timer's id or label; may be left out when only one is set." },
                    "all": { "type": "boolean", "description": "Cancel: every timer." }
                }
            }))
            .destructive(),
        t("clock_world", world)
            .title("World clock")
            .description("Add, list or remove the cities of the Clock window's world clock. List gives each city's time, UTC offset and whether it is day.")
            .aliases(&["world_clock", "add_city", "world_clocks"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["add", "list", "remove"], "description": "Default: add when city is given, else list." },
                    "city": { "type": "string", "description": "A city name in any common spelling, or an IANA zone like Asia/Tokyo." }
                }
            }))
            .destructive(),
        t("clock_time_in", time_in)
            .title("Time in a place")
            .description("The current time in a city or time zone: local_time, local_date, weekday, offset, difference from here, is_day.")
            .aliases(&["time_in", "what_time_is_it_in", "local_time", "timezone"])
            .schema(json!({
                "type": "object",
                "properties": { "city": { "type": "string", "description": "A city name, or an IANA zone like Asia/Tokyo." } },
                "required": ["city"]
            }))
            .read_only(),
    ]
}

/* ── Helpers (as LiteAura's tools) ──────────────────────────── */

fn action(a: &Value, default: &str) -> String {
    a.param_str("action")
        .or_else(|| a.param_str("op"))
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn key(a: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| a.param_str(k)).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

/// An alarm's JSON plus how long until it rings, for the model's reply.
fn alarm_out(a: &store::Alarm, now: i64) -> Value {
    let mut v = a.json();
    if let Some(at) = a.next_at {
        v["rings_in"] = json!(human_span(at - now));
        v["rings_at"] = json!(chrono::DateTime::from_timestamp_millis(at).map(|d| d.with_timezone(&chrono::Local).format("%a %Y-%m-%d %H:%M").to_string()));
    }
    v
}

/// "same time as here", "3 h ahead", "5 h 30 min behind".
pub fn difference_label(secs: i32) -> String {
    if secs == 0 {
        return "same time as here".into();
    }
    let a = secs.unsigned_abs();
    let (h, m) = (a / 3600, (a % 3600) / 60);
    let span = match (h, m) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    };
    format!("{span} {}", if secs > 0 { "ahead" } else { "behind" })
}

/* ── Tools ──────────────────────────────────────────────────── */

fn alarm(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let now = chrono::Local::now();
    let now_ms = now.timestamp_millis();
    let act = action(a, if a.get("time").is_some() || a.get("in_minutes").is_some() { "create" } else { "list" });
    let pick = || -> Result<store::Alarm, ToolError> {
        let k = key(a, &["alarm", "id", "alarm_id", "label", "time"]).ok_or_else(|| ToolError::new("say which alarm: `alarm` = its id, label or time"))?;
        store::resolve_alarm(db, USER, &k)?.ok_or_else(|| ToolError::new(format!("Not found: no alarm matches '{k}'")))
    };
    let out = match act.as_str() {
        "list" | "show" => {
            let alarms: Vec<Value> = store::list_alarms(db, USER)?.iter().map(|al| alarm_out(al, now_ms)).collect();
            return Ok(json!({ "action": "list", "alarms": alarms }));
        }
        "create" | "add" | "set" | "new" => {
            let mut patch = lite_clock_core::input::alarm_patch(a)?;
            if let Some(mins) = a.param_f64("in_minutes").or_else(|| a.param_f64("in")) {
                let at = now + chrono::Duration::seconds((mins * 60.0).round() as i64);
                use chrono::Timelike;
                patch.hour = Some(at.hour());
                patch.minute = Some(at.minute());
            }
            let al = store::create_alarm(db, USER, patch, &now)?;
            json!({ "action": "create", "alarm": alarm_out(&al, now_ms) })
        }
        "delete" | "remove" | "cancel" => {
            let al = pick()?;
            store::delete_alarm(db, USER, &al.id)?;
            json!({ "action": "delete", "alarm": al.json() })
        }
        "toggle" | "enable" | "disable" | "on" | "off" => {
            let al = pick()?;
            let enabled = a.param_bool("enabled").unwrap_or(match act.as_str() {
                "enable" | "on" => true,
                "disable" | "off" => false,
                _ => !al.enabled,
            });
            let al = store::update_alarm(db, USER, &al.id, store::AlarmPatch { enabled: Some(enabled), ..Default::default() }, &now)?;
            json!({ "action": "toggle", "alarm": alarm_out(&al, now_ms) })
        }
        "update" | "edit" | "change" => {
            let k = key(a, &["alarm", "id", "alarm_id"]).ok_or_else(|| ToolError::new("say which alarm: `alarm` = its id, label or time"))?;
            let al = store::resolve_alarm(db, USER, &k)?.ok_or_else(|| ToolError::new(format!("Not found: no alarm matches '{k}'")))?;
            let patch = lite_clock_core::input::alarm_patch(a)?;
            let al = store::update_alarm(db, USER, &al.id, patch, &now)?;
            json!({ "action": "update", "alarm": alarm_out(&al, now_ms) })
        }
        other => return Err(ToolError::new(format!("unknown action '{other}': use create, list, delete, toggle or update"))),
    };
    scheduled();
    Ok(out)
}

fn timer(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let now = store::now_ms();
    let has_duration = lite_clock_core::input::duration_ms(a)?.is_some() || a.get("preset").is_some();
    let act = action(a, if has_duration { "start" } else { "list" });
    let pick = || -> Result<store::Timer, ToolError> {
        let k = key(a, &["timer", "id", "timer_id", "name"]).or_else(|| if act == "start" { None } else { key(a, &["label"]) });
        store::resolve_timer(db, USER, k.as_deref())?.ok_or_else(|| match k {
            Some(k) => ToolError::new(format!("Not found: no timer matches '{k}'")),
            None => ToolError::new("several timers (or none) are set: say which with `timer`"),
        })
    };
    let out = match act.as_str() {
        "list" | "show" | "status" => {
            let timers: Vec<Value> = store::list_timers(db, USER)?.iter().map(|t| t.json(now)).collect();
            return Ok(json!({ "action": "list", "timers": timers }));
        }
        "start" | "create" | "set" | "new" | "add" => {
            let mut label = a.param_str("label").or_else(|| a.param_str("name")).unwrap_or_default();
            let ms = match lite_clock_core::input::duration_ms(a)? {
                Some(ms) => ms,
                None => {
                    let preset = a.param_str("preset").unwrap_or_default();
                    let (name, ms) = store::find_preset(db, USER, &preset)?
                        .ok_or_else(|| ToolError::new("duration required (e.g. \"10m\"), or the name of a saved preset"))?;
                    if label.is_empty() {
                        label = name;
                    }
                    ms
                }
            };
            let sound = a.param_str("sound");
            let t = store::create_timer(db, USER, &label, ms, sound.as_deref(), now)?;
            json!({ "action": "start", "timer": t.json(now) })
        }
        "cancel" | "delete" | "stop" | "remove" => {
            let victims = if a.param_bool("all").unwrap_or(false) { store::list_timers(db, USER)? } else { vec![pick()?] };
            for t in &victims {
                store::delete_timer(db, USER, &t.id)?;
            }
            json!({ "action": "cancel", "cancelled": victims.iter().map(|t| t.json(now)).collect::<Vec<_>>() })
        }
        "pause" | "resume" => {
            let t = pick()?;
            let t = store::timer_op(db, USER, &t.id, &act, None, None, now)?;
            json!({ "action": act, "timer": t.json(now) })
        }
        "extend" | "more" | "add_time" | "plus" => {
            let t = pick()?;
            let ms = lite_clock_core::input::duration_ms(a)?.unwrap_or(60_000);
            let t = store::timer_op(db, USER, &t.id, "extend", Some(ms), None, now)?;
            json!({ "action": "extend", "timer": t.json(now) })
        }
        other => return Err(ToolError::new(format!("unknown action '{other}': use start, list, cancel, pause, resume or add"))),
    };
    scheduled();
    Ok(out)
}

fn world(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let utc = chrono::Utc::now();
    let city = key(a, &["city", "place", "name", "tz", "timezone", "zone"]);
    let act = action(a, if city.is_some() { "add" } else { "list" });
    let out = match act.as_str() {
        "list" | "show" => {
            return Ok(json!({ "action": "list", "cities": store::list_cities(db, USER)?.iter().map(|c| c.json(utc)).collect::<Vec<_>>() }));
        }
        "add" | "create" => {
            let q = city.ok_or_else(|| ToolError::new("city required"))?;
            let place = lite_clock_core::cities::resolve(&q).ok_or_else(|| ToolError::new(format!("Not found: no city or time zone matches '{q}'")))?;
            let c = store::add_city(db, USER, &place, store::now_ms())?;
            json!({ "action": "add", "city": c.json(utc) })
        }
        "remove" | "delete" => {
            let q = city.ok_or_else(|| ToolError::new("city required"))?;
            let saved = match store::resolve_city(db, USER, &q)? {
                Some(c) => Some(c),
                None => match lite_clock_core::cities::resolve(&q) {
                    Some(p) => store::list_cities(db, USER)?.into_iter().find(|c| c.place.tz == p.tz && c.place.name == p.name),
                    None => None,
                },
            };
            let c = saved.ok_or_else(|| ToolError::new(format!("Not found: '{q}' is not on the world clock")))?;
            store::remove_city(db, USER, &c.id)?;
            json!({ "action": "remove", "city": c.json(utc) })
        }
        other => return Err(ToolError::new(format!("unknown action '{other}': use add, list or remove"))),
    };
    // Only the window shows the world clock.
    lite_core::bus::send(APP, "refresh");
    Ok(out)
}

fn time_in(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let q = key(a, &["city", "place", "location", "tz", "timezone", "zone", "name"]).ok_or_else(|| ToolError::new("city required"))?;
    let place = lite_clock_core::cities::resolve(&q).ok_or_else(|| ToolError::new(format!("Not found: no city or time zone matches '{q}'")))?;
    let utc = chrono::Utc::now();
    let mut v = lite_clock_core::cities::place_json(&place, utc);
    use chrono::Offset;
    let here = chrono::Local::now().offset().fix().local_minus_utc();
    let theirs = v["offset_seconds"].as_i64().unwrap_or(0) as i32;
    v["difference"] = json!(difference_label(theirs - here));
    v["local_here"] = json!(chrono::Local::now().format("%H:%M").to_string());
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::difference_label;

    #[test]
    fn differences() {
        assert_eq!(difference_label(0), "same time as here");
        assert_eq!(difference_label(3 * 3600), "3 h ahead");
        assert_eq!(difference_label(-(5 * 3600 + 1800)), "5 h 30 min behind");
        assert_eq!(difference_label(2700), "45 min ahead");
    }
}
