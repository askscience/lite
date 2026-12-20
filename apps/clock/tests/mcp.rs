//! `lite-clock --mcp` through its real stdio server, in a private home (UTC):
//! every tool and action, the database the window reads, and the refresh
//! messages.

use lite_clock_core::store;
use lite_compat::db::Db;
use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-clock");

/// The database as the window reads it.
fn db(sb: &Sandbox) -> Db {
    Db::open_file(&sb.data_dir("clock").join("clock.db")).unwrap()
}

#[test]
fn tools_are_listed_with_schemas() {
    let sb = Sandbox::new("clock-list");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-clock");
    assert!(c.instructions().contains("timer"));
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["clock_alarm", "clock_timer", "clock_world", "clock_time_in"]);
    // The three managers can delete; the lookup only reads.
    for t in &tools[..3] {
        assert!(t.destructive(), "{}", t.name);
    }
    assert!(tools[3].read_only());
    assert_eq!(tools[3].input_schema["required"], json!(["city"]));
    assert_eq!(tools[0].input_schema["properties"]["action"]["enum"], json!(["create", "list", "delete", "toggle", "update"]));
    assert!(!sb.data_dir("clock").join("clock.db").exists(), "nothing opened to list the tools");
    let full: usize = tools.iter().map(|t| t.raw.to_string().len()).sum();
    eprintln!("clock: instructions {} chars, tools/list {} chars", c.instructions().len(), full);
}

#[test]
fn alarms() {
    let sb = Sandbox::new("clock-alarms");
    let app = sb.listen("lite-clock");
    let widgets = sb.listen("lite-clock-widgets");
    let mut c = sb.start(BIN);
    let refreshed = |what: &str| {
        assert_eq!(app.messages(), ["refresh"], "{what}: app");
        assert_eq!(widgets.messages(), ["refresh"], "{what}: widgets");
    };

    assert_eq!(sb.ok(&mut c, "clock_alarm", json!({})), json!({"action": "list", "alarms": []}));
    assert!(app.messages().is_empty(), "a list changes nothing");

    // `time` alone means create.
    let r = sb.ok(&mut c, "clock_alarm", json!({"time": "7am", "days": "weekdays", "label": "Gym", "sound": "bell"}));
    refreshed("create");
    assert_eq!(r["action"], "create");
    let al = &r["alarm"];
    assert_eq!((al["time"].as_str(), al["label"].as_str(), al["sound"].as_str(), al["enabled"].as_bool()), (Some("07:00"), Some("Gym"), Some("bell"), Some(true)));
    assert_eq!(al["days_list"], json!(["mon", "tue", "wed", "thu", "fri"]));
    assert!(al["rings_in"].is_string() && al["rings_at"].is_string());
    let id = al["id"].as_str().unwrap().to_string();

    let r = sb.ok(&mut c, "clock_alarm", json!({"action": "create", "in_minutes": 90}));
    refreshed("create in");
    let soon = r["alarm"]["id"].as_str().unwrap().to_string();
    assert!(r["alarm"]["rings_in"].as_str().unwrap().starts_with("1 h 29") || r["alarm"]["rings_in"].as_str().unwrap().starts_with("1 h 30"));

    // What the window shows.
    let saved = store::list_alarms(&db(&sb), "local").unwrap();
    assert_eq!(saved.len(), 2);
    assert!(saved.iter().any(|a| a.id == id && a.hour == 7 && a.label == "Gym"));

    // Toggle by time, by label; update; delete.
    let r = sb.ok(&mut c, "clock_alarm", json!({"action": "toggle", "alarm": "07:00"}));
    refreshed("toggle");
    assert_eq!(r["alarm"]["enabled"], false);
    assert!(!store::get_alarm(&db(&sb), "local", &id).unwrap().enabled);
    let r = sb.ok(&mut c, "clock_alarm", json!({"action": "toggle", "alarm": "Gym", "enabled": true}));
    assert_eq!(r["alarm"]["enabled"], true);
    refreshed("toggle on");
    let r = sb.ok(&mut c, "clock_alarm", json!({"action": "update", "alarm": id, "time": "06:45", "snooze_minutes": 5}));
    refreshed("update");
    assert_eq!((r["alarm"]["time"].as_str(), r["alarm"]["snooze_minutes"].as_i64()), (Some("06:45"), Some(5)));
    assert_eq!(store::get_alarm(&db(&sb), "local", &id).unwrap().minute, 45);

    assert_eq!(sb.ok(&mut c, "clock_alarm", json!({"action": "list"}))["alarms"].as_array().unwrap().len(), 2);
    let r = sb.ok(&mut c, "clock_alarm", json!({"action": "delete", "alarm": soon}));
    refreshed("delete");
    assert_eq!(r["action"], "delete");
    assert_eq!(store::list_alarms(&db(&sb), "local").unwrap().len(), 1);

    assert!(sb.err(&mut c, "clock_alarm", json!({"action": "delete", "alarm": "Nap"})).contains("no alarm matches"));
    assert!(sb.err(&mut c, "clock_alarm", json!({"action": "delete"})).contains("say which alarm"));
    assert!(sb.err(&mut c, "clock_alarm", json!({"time": "25:99"})).contains("cannot read the time"));
    assert!(sb.err(&mut c, "clock_alarm", json!({"action": "snooze"})).contains("must be one of"));
    assert!(app.messages().is_empty());
}

#[test]
fn timers() {
    let sb = Sandbox::new("clock-timers");
    let app = sb.listen("lite-clock");
    let widgets = sb.listen("lite-clock-widgets");
    let mut c = sb.start(BIN);
    let refreshed = |what: &str| {
        assert_eq!(app.messages(), ["refresh"], "{what}: app");
        assert_eq!(widgets.messages(), ["refresh"], "{what}: widgets");
    };

    let r = sb.ok(&mut c, "clock_timer", json!({"duration": "10m", "label": "Pasta"}));
    refreshed("start");
    assert_eq!(r["action"], "start");
    let t = &r["timer"];
    assert_eq!((t["label"].as_str(), t["duration_ms"].as_i64(), t["state"].as_str()), (Some("Pasta"), Some(600_000), Some("running")));
    assert!(t["remaining"].as_str().unwrap().contains("min"));

    // With one timer, `timer` may be left out.
    let r = sb.ok(&mut c, "clock_timer", json!({"action": "pause"}));
    refreshed("pause");
    assert_eq!((r["action"].as_str(), r["timer"]["state"].as_str()), (Some("pause"), Some("paused")));
    let r = sb.ok(&mut c, "clock_timer", json!({"action": "extend", "duration": "2m"}));
    refreshed("extend");
    assert!(r["timer"]["remaining_ms"].as_i64().unwrap() > 700_000);
    let r = sb.ok(&mut c, "clock_timer", json!({"action": "resume", "timer": "Pasta"}));
    refreshed("resume");
    assert_eq!(r["timer"]["state"], "running");

    let r = sb.ok(&mut c, "clock_timer", json!({"action": "start", "minutes": 3, "seconds": 30, "label": "Tea"}));
    refreshed("second");
    assert_eq!(r["timer"]["duration_ms"], 210_000);
    assert!(sb.err(&mut c, "clock_timer", json!({"action": "pause"})).contains("say which"));
    assert!(sb.err(&mut c, "clock_timer", json!({"action": "start"})).contains("duration required"));
    assert!(sb.err(&mut c, "clock_timer", json!({"duration": "soon"})).contains("cannot read the duration"));

    let saved = store::list_timers(&db(&sb), "local").unwrap();
    assert_eq!(saved.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(), ["Pasta", "Tea"]);
    let listed = sb.ok(&mut c, "clock_timer", json!({}));
    assert_eq!((listed["action"].as_str(), listed["timers"].as_array().unwrap().len()), (Some("list"), 2));
    assert!(app.messages().is_empty());

    let r = sb.ok(&mut c, "clock_timer", json!({"action": "cancel", "timer": "Tea"}));
    refreshed("cancel");
    assert_eq!(r["cancelled"][0]["label"], "Tea");
    sb.ok(&mut c, "clock_timer", json!({"duration": 90}));
    refreshed("bare number");
    let r = sb.ok(&mut c, "clock_timer", json!({"action": "cancel", "all": true}));
    refreshed("cancel all");
    assert_eq!(r["cancelled"].as_array().unwrap().len(), 2);
    assert!(store::list_timers(&db(&sb), "local").unwrap().is_empty());
}

#[test]
fn world_clock_and_time_in() {
    let sb = Sandbox::new("clock-world");
    let app = sb.listen("lite-clock");
    let widgets = sb.listen("lite-clock-widgets");
    let mut c = sb.start(BIN);

    let r = sb.ok(&mut c, "clock_world", json!({"city": "tokyo"}));
    assert_eq!(app.messages(), ["refresh"]);
    assert!(widgets.messages().is_empty(), "the widgets show no cities");
    assert_eq!(r["action"], "add");
    assert_eq!((r["city"]["name"].as_str(), r["city"]["tz"].as_str(), r["city"]["offset_seconds"].as_i64()), (Some("Tokyo"), Some("Asia/Tokyo"), Some(9 * 3600)));
    sb.ok(&mut c, "clock_world", json!({"action": "add", "city": "Europe/London"}));
    app.messages();
    let saved = store::list_cities(&db(&sb), "local").unwrap();
    assert_eq!(saved.iter().map(|s| s.place.tz.as_str()).collect::<Vec<_>>(), ["Asia/Tokyo", "Europe/London"]);

    let list = sb.ok(&mut c, "clock_world", json!({}));
    assert_eq!(list["action"], "list");
    assert_eq!(list["cities"].as_array().unwrap().len(), 2);
    assert!(list["cities"][0]["is_day"].is_boolean());
    assert!(app.messages().is_empty());

    let r = sb.ok(&mut c, "clock_world", json!({"action": "remove", "city": "Tokyo"}));
    assert_eq!(app.messages(), ["refresh"]);
    assert_eq!(r["city"]["name"], "Tokyo");
    assert_eq!(store::list_cities(&db(&sb), "local").unwrap().len(), 1);
    assert!(sb.err(&mut c, "clock_world", json!({"action": "remove", "city": "Lima"})).contains("not on the world clock"));
    assert!(sb.err(&mut c, "clock_world", json!({"city": "Qwzxv"})).contains("no city"));
    assert!(sb.err(&mut c, "clock_world", json!({"action": "add"})).contains("city required"));

    let r = sb.ok(&mut c, "clock_time_in", json!({"city": "Tokyo"}));
    assert_eq!(r["difference"], "9 h ahead", "the sandbox runs in UTC");
    for k in ["local_time", "local_date", "weekday", "offset", "is_day", "local_here"] {
        assert!(r.get(k).is_some(), "{k}");
    }
    assert_eq!(sb.ok(&mut c, "clock_time_in", json!({"city": "UTC"}))["difference"], "same time as here");
    assert!(sb.err(&mut c, "clock_time_in", json!({})).contains("city required"));
    assert!(app.messages().is_empty() && widgets.messages().is_empty());
}
