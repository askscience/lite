//! `lite-calendar --mcp` through its real stdio server, in a private home:
//! every tool, the data as the window reads it, and the refresh messages.
//! CalDAV is only tried against a closed local port: no network.

use lite_calendar_core::store::{self, RangeQuery};
use lite_calendar_core::{caldav, MIGRATIONS};
use lite_compat::Db;
use lite_mcp::testing::{Listener, Sandbox, TIMEOUT};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-calendar");
const USER: &str = "local";

/// The window's database, opened as the window opens it.
fn db(sb: &Sandbox) -> Db {
    let db = Db::open_file(&sb.data_dir("calendar").join("calendar.db")).unwrap();
    db.migrate(MIGRATIONS).unwrap();
    db
}

fn refreshed(app: &Listener, widgets: &Listener) {
    assert_eq!(app.messages(), ["refresh"]);
    assert_eq!(widgets.messages(), ["refresh"]);
}

#[test]
fn tools_are_listed_with_schemas() {
    let sb = Sandbox::new("calendar-list");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-calendar");
    assert!(c.instructions().contains("Tasks"));
    let tools = c.list_tools(TIMEOUT).unwrap();
    assert_eq!(tools.len(), 15);
    let by = |n: &str| tools.iter().find(|t| t.name == n).unwrap_or_else(|| panic!("{n}"));
    for n in ["calendar_list", "calendar_get", "calendar_calendars"] {
        assert!(by(n).read_only(), "{n}");
    }
    for n in ["calendar_delete", "calendar_calendar_delete", "calendar_account_remove"] {
        assert!(by(n).destructive(), "{n}");
    }
    for n in ["calendar_create", "calendar_update", "calendar_import", "calendar_export"] {
        assert!(!by(n).destructive() && !by(n).open_world(), "{n}");
    }
    assert!(by("calendar_sync").open_world() && by("calendar_account_add").open_world());
    assert_eq!(by("calendar_create").input_schema["required"], json!(["title", "date"]));
    assert_eq!(by("calendar_update").input_schema["properties"]["scope"]["enum"], json!(["this", "following", "all"]));
    assert!(!sb.data_dir("calendar").join("calendar.db").exists(), "nothing opened before a call");
}

#[test]
fn events() {
    let sb = Sandbox::new("calendar-events");
    let app = sb.listen("lite-calendar");
    let widgets = sb.listen("lite-calendar-widgets");
    let mut c = sb.start(BIN);

    let ev = sb.ok(&mut c, "calendar_create", json!({"title": "Dentist", "date": "2030-08-14", "start_time": "9:30am", "end_time": "10:00", "location": "Clinic"}));
    let id = ev["event_id"].as_str().unwrap().to_string();
    assert_eq!((ev["date"].as_str(), ev["start_time"].as_str(), ev["end_time"].as_str()), (Some("2030-08-14"), Some("09:30"), Some("10:00")));
    assert_eq!(ev["reminders"], json!([10]), "timed events remind 10 minutes before");
    refreshed(&app, &widgets);
    // As the window reads it.
    let stored = store::get_event(&db(&sb), USER, &id).unwrap().unwrap();
    assert_eq!((stored.title.as_str(), stored.location.as_str()), ("Dentist", "Clinic"));

    let trip = sb.ok(&mut c, "add_event", json!({"title": "Ski trip", "date": "2030-12-26", "end_date": "2030-12-30", "all_day": true}));
    assert_eq!(trip["reminders"], json!([]));
    let weekly = sb.ok(&mut c, "calendar_create", json!({"title": "Yoga", "date": "2030-08-05", "start_time": "18:00", "recurrence": {"freq": "weekly", "byday": ["MO"], "count": 4}, "reminders": ["1h"]}));
    let yoga = weekly["event_id"].as_str().unwrap().to_string();
    assert_eq!(weekly["recurring"], true);
    assert_eq!(weekly["reminders"], json!([60]));
    assert!(sb.err(&mut c, "calendar_create", json!({"title": "No date"})).contains("date required"));
    assert!(sb.err(&mut c, "calendar_create", json!({"title": "Bad", "date": "someday"})).len() > 3);

    // Listing: occurrences expanded, nothing refreshed.
    app.messages();
    widgets.messages();
    let aug = sb.ok(&mut c, "calendar_list", json!({"month": "2030-08"}));
    assert_eq!(aug["count"], 5, "the dentist and four Mondays");
    assert_eq!((aug["from"].as_str(), aug["to"].as_str()), (Some("2030-08-01"), Some("2030-08-31")));
    assert_eq!(aug["events"][0]["calendar_name"].as_str().map(|s| !s.is_empty()), Some(true));
    assert_eq!(sb.ok(&mut c, "calendar_list", json!({"from": "2030-08-10", "to": "2030-08-15", "query": "dent"}))["count"], 1);
    let day = sb.ok(&mut c, "calendar_get", json!({"date": "2030-12-28"}));
    assert_eq!(day["events"][0]["title"], "Ski trip");
    let rec = sb.ok(&mut c, "calendar_get", json!({"event_id": yoga}));
    assert!(rec["rrule"].as_str().unwrap().contains("FREQ=WEEKLY"));
    assert_eq!(rec["overrides"], json!([]));
    assert!(app.messages().is_empty());

    // Update: one field; one occurrence of the series; the whole series.
    let moved = sb.ok(&mut c, "calendar_update", json!({"event_id": id, "start_time": "11:00", "end_time": "11:30"}));
    assert_eq!(moved["start_time"], "11:00");
    refreshed(&app, &widgets);
    sb.ok(&mut c, "calendar_update", json!({"event_id": yoga, "occurrence_date": "2030-08-12", "scope": "this", "start_time": "19:00"}));
    let rec = sb.ok(&mut c, "calendar_get", json!({"event_id": "Yoga"}));
    assert_eq!(rec["overrides"].as_array().unwrap().len(), 1);
    assert_eq!(rec["overrides"][0]["start_time"], "19:00");
    assert!(sb.err(&mut c, "calendar_update", json!({"event_id": yoga, "scope": "sometimes"})).contains("scope must be one of"));
    assert!(sb.err(&mut c, "calendar_update", json!({"title": "x"})).contains("event_id required"));

    // Delete: refused without confirm, then one occurrence, then the event.
    app.messages();
    widgets.messages();
    assert!(sb.err(&mut c, "calendar_delete", json!({"event_id": id})).starts_with("refusing"));
    assert!(app.messages().is_empty());
    let d = sb.ok(&mut c, "calendar_delete", json!({"event_id": yoga, "occurrence_date": "2030-08-19", "scope": "this", "confirm": true}));
    assert_eq!((d["scope"].as_str(), d["occurrence_date"].as_str()), (Some("this"), Some("2030-08-19")));
    refreshed(&app, &widgets);
    let d = sb.ok(&mut c, "calendar_delete", json!({"event_id": id, "confirm": true}));
    assert_eq!(d["title"], "Dentist");
    refreshed(&app, &widgets);
    assert!(store::get_event(&db(&sb), USER, &id).unwrap().is_none());
    let occ = store::occurrences(&db(&sb), USER, &RangeQuery { from: "2030-08-01".into(), to: "2030-08-31".into(), ..Default::default() }).unwrap();
    assert_eq!(occ.len(), 3, "the window sees three Mondays left");
}

#[test]
fn calendars_and_ics_files() {
    let sb = Sandbox::new("calendar-cals");
    let app = sb.listen("lite-calendar");
    let mut c = sb.start(BIN);

    let cals = sb.ok(&mut c, "calendar_calendars", json!({}));
    assert_eq!(cals["accounts"], json!([]));
    assert!(cals["calendars"].as_array().unwrap().iter().any(|c| c["is_default"] == true));
    let work = sb.ok(&mut c, "calendar_calendar_create", json!({"name": "Work", "color": "#3366cc"}));
    assert_eq!(work["name"], "Work");
    let up = sb.ok(&mut c, "calendar_calendar_update", json!({"calendar": "Work", "new_name": "Job", "hidden": true}));
    assert_eq!((up["name"].as_str(), up["hidden"].as_bool()), (Some("Job"), Some(true)));
    assert!(store::list_calendars(&db(&sb), USER).unwrap().iter().any(|c| c.name == "Job" && c.hidden));

    // Export one event to the home folder, import it into the other calendar.
    let ev = sb.ok(&mut c, "calendar_create", json!({"title": "Standup", "date": "2030-03-02", "start_time": "09:00"}));
    let out = sb.ok(&mut c, "calendar_export", json!({"event_id": ev["event_id"]}));
    let path = out["path"].as_str().unwrap();
    assert!(path.starts_with("Documents/") && path.ends_with(".ics"), "{path}");
    assert_eq!(out["count"], 1);
    let text = std::fs::read_to_string(sb.home().join(path)).unwrap();
    assert!(text.contains("SUMMARY:Standup"));
    let imp = sb.ok(&mut c, "calendar_import", json!({"path": path, "calendar": "Job"}));
    assert_eq!((imp["created"].as_u64(), imp["calendar_name"].as_str()), (Some(1), Some("Job")));
    let again = sb.ok(&mut c, "calendar_import", json!({"ics": text, "calendar": "Job"}));
    assert_eq!((again["created"].as_u64(), again["updated"].as_u64()), (Some(0), Some(1)), "same UID: updated");
    assert!(sb.err(&mut c, "calendar_import", json!({"path": "../outside.ics"})).contains("home folder"));
    assert!(sb.err(&mut c, "calendar_import", json!({})).contains("pass `path`"));
    let whole = sb.ok(&mut c, "calendar_export", json!({"calendar": "Job", "path": "Backup/"}));
    assert!(whole["path"].as_str().unwrap().starts_with("Backup/"));

    app.messages();
    assert!(sb.err(&mut c, "calendar_calendar_delete", json!({"calendar": "Job"})).starts_with("refusing"));
    let gone = sb.ok(&mut c, "calendar_calendar_delete", json!({"calendar": "Job", "confirm": true}));
    assert_eq!(gone["name"], "Job");
    assert_eq!(app.messages(), ["refresh"]);
    assert!(!store::list_calendars(&db(&sb), USER).unwrap().iter().any(|c| c.name == "Job"));
}

#[test]
fn caldav_accounts_without_network() {
    let sb = Sandbox::new("calendar-dav");
    let mut c = sb.start(BIN);
    // Nothing listens on port 1: the account is not kept.
    let e = sb.err(&mut c, "calendar_account_add", json!({"url": "http://127.0.0.1:1/dav", "username": "me", "password": "secret"}));
    assert!(e.starts_with("could not connect"), "{e}");
    assert!(!e.contains("secret"));
    assert!(caldav::list_accounts(&db(&sb), USER).unwrap().is_empty());
    assert!(sb.err(&mut c, "calendar_sync", json!({})).contains("no CalDAV account"));
    assert!(sb.err(&mut c, "calendar_account_add", json!({"url": "http://x"})).contains("required"));

    // An account stored as the window stores it (same key file as the server).
    std::env::set_var("SHINY_CALENDAR_KEY_FILE", sb.data_dir("calendar").join("calendar.key"));
    let acc = caldav::add_account(&db(&sb), USER, &caldav::NewAccount { name: "Home", url: "http://127.0.0.1:1/dav", username: "me", password: "pw", sync_minutes: None }).unwrap();
    let up = sb.ok(&mut c, "calendar_account_update", json!({"account": "Home", "name": "House", "sync_minutes": 30, "password": "pw2"}));
    assert_eq!((up["name"].as_str(), up["sync_minutes"].as_i64()), (Some("House"), Some(30)));
    assert!(up.get("password").is_none());
    assert_eq!(caldav::get_account(&db(&sb), USER, &acc.id).unwrap().password, "pw2");
    let listed = sb.ok(&mut c, "calendar_calendars", json!({}));
    assert_eq!(listed["accounts"][0]["name"], "House");
    let all = sb.ok(&mut c, "calendar_sync", json!({}));
    assert_eq!(all["count"], 1);
    assert!(all["accounts"][0].get("error").is_some() || all["accounts"][0]["result"]["ok"] == false);
    assert!(sb.err(&mut c, "calendar_account_remove", json!({"account": "House"})).starts_with("refusing"));
    let gone = sb.ok(&mut c, "calendar_account_remove", json!({"account": "House", "confirm": true}));
    assert_eq!(gone["name"], "House");
    assert!(caldav::list_accounts(&db(&sb), USER).unwrap().is_empty());
}
