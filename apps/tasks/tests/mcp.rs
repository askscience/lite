//! `lite-tasks --mcp` through its real stdio server, in a private home: every
//! tool, the data as the window reads it, and the refresh messages.

use lite_compat::Db;
use lite_mcp::testing::{Listener, Sandbox, TIMEOUT};
use lite_tasks_core::store;
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-tasks");
const USER: &str = "local";

/// The window's database, opened as the window opens it.
fn db(sb: &Sandbox) -> Db {
    Db::open_file(&sb.data_dir("tasks").join("tasks.db")).unwrap()
}

fn refreshed(app: &Listener, widgets: &Listener) {
    assert_eq!(app.messages(), ["refresh"]);
    assert_eq!(widgets.messages(), ["refresh"]);
}

#[test]
fn tools_are_listed_with_schemas() {
    let sb = Sandbox::new("tasks-list");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-tasks");
    assert!(c.instructions().contains("Calendar"));
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["tasks_add", "tasks_list", "tasks_complete", "tasks_update", "tasks_delete", "tasks_lists"]);
    let by = |n: &str| tools.iter().find(|t| t.name == n).unwrap();
    assert!(by("tasks_list").read_only());
    assert!(by("tasks_delete").destructive() && by("tasks_lists").destructive());
    assert!(!by("tasks_add").destructive() && !by("tasks_update").destructive());
    assert_eq!(by("tasks_update").input_schema["required"], json!(["task_id"]));
    assert_eq!(by("tasks_list").input_schema["properties"]["view"]["enum"][0], "today");
    // Nothing was opened before a call: no database yet.
    assert!(!sb.data_dir("tasks").join("tasks.db").exists());
}

#[test]
fn add_list_complete_update_delete() {
    let sb = Sandbox::new("tasks-tools");
    let app = sb.listen("lite-tasks");
    let widgets = sb.listen("lite-tasks-widgets");
    let mut c = sb.start(BIN);

    let t = sb.ok(&mut c, "tasks_add", json!({"title": "Call Anna", "due": "2030-01-07", "time": "17:00", "priority": "high", "list": "Work", "notes": "about the trip"}));
    let id = t["task_id"].as_str().unwrap().to_string();
    assert_eq!((t["title"].as_str(), t["due_date"].as_str(), t["due_time"].as_str()), (Some("Call Anna"), Some("2030-01-07"), Some("17:00")));
    assert_eq!(t["priority_label"], "high");
    assert_eq!(t["list_name"], "Work");
    assert!(t["remind_at"].as_str().unwrap().starts_with("2030-01-07"), "a time reminds: {}", t["remind_at"]);
    refreshed(&app, &widgets);
    // As the window reads it.
    let stored = store::get_task(&db(&sb), USER, &id).unwrap().unwrap();
    assert_eq!((stored.title.as_str(), stored.notes.as_str(), stored.priority), ("Call Anna", "about the trip", 3));
    assert!(store::lists(&db(&sb), USER).unwrap().iter().any(|l| l.name == "Work"));

    // The user's own words, and several at once with shared fields.
    let q = sb.ok(&mut c, "remind_me", json!({"quick": "buy milk 2030-01-08 9am !low"}));
    assert_eq!(q["title"], "buy milk");
    assert_eq!(q["due_date"], "2030-01-08");
    let many = sb.ok(&mut c, "tasks_add", json!({"tasks": ["Eggs", {"title": "Bread", "priority": "medium"}], "list": "Shopping"}));
    assert_eq!(many["count"], 2);
    assert_eq!(many["tasks"][1]["list_name"], "Shopping");
    assert!(sb.err(&mut c, "tasks_add", json!({"notes": "no title"})).contains("title required"));
    assert!(sb.err(&mut c, "tasks_add", json!({"title": "x", "priority": "huge"})).contains("priority"));
    app.messages();
    widgets.messages();

    // Listing does not refresh anything.
    let all = sb.ok(&mut c, "tasks_list", json!({}));
    assert_eq!(all["count"], 4);
    assert_eq!(all["today"].as_str().unwrap().len(), 10);
    assert_eq!(sb.ok(&mut c, "tasks_list", json!({"list": "Shopping"}))["count"], 2);
    assert_eq!(sb.ok(&mut c, "tasks_list", json!({"date": "2030-01-07"}))["tasks"][0]["task_id"], id.as_str());
    assert_eq!(sb.ok(&mut c, "tasks_list", json!({"query": "trip"}))["count"], 1);
    assert_eq!(sb.ok(&mut c, "tasks_list", json!({"view": "upcoming", "limit": 1}))["count"], 1);
    assert!(sb.err(&mut c, "tasks_list", json!({"list": "Nope"})).contains("no list named"));
    assert!(sb.err(&mut c, "tasks_list", json!({"view": "someday"})).contains("view must be one of"));
    assert!(app.messages().is_empty());

    // Complete by title, then undo.
    let done = sb.ok(&mut c, "tasks_complete", json!({"task_id": "buy milk"}));
    assert_eq!(done["task"]["completed"], true);
    assert!(store::get_task(&db(&sb), USER, done["task"]["task_id"].as_str().unwrap()).unwrap().unwrap().is_done());
    refreshed(&app, &widgets);
    let back = sb.ok(&mut c, "tasks_complete", json!({"task_id": "buy milk", "undo": true}));
    assert_eq!(back["task"]["completed"], false);
    let both = sb.ok(&mut c, "tasks_complete", json!({"task_ids": ["Eggs", "Bread"]}));
    assert_eq!(both["count"], 2);
    assert!(sb.err(&mut c, "tasks_complete", json!({"task_id": "nothing like it"})).contains("no task matches"));

    // A repeating task gets its next occurrence.
    let rep = sb.ok(&mut c, "tasks_add", json!({"title": "Water plants", "due": "2030-02-01", "repeat": "weekly"}));
    let r = sb.ok(&mut c, "tasks_complete", json!({"task_id": rep["task_id"]}));
    assert_eq!(r["next"]["due_date"], "2030-02-08");

    // Update: fields, subtasks, position, snooze; "" clears.
    app.messages();
    widgets.messages();
    let u = sb.ok(&mut c, "tasks_update", json!({"task_id": id, "due": "2030-01-09", "add_subtasks": ["tickets", "hotel"], "position": 0}));
    assert_eq!(u["due_date"], "2030-01-09");
    assert_eq!(u["subtasks_total"], 2);
    refreshed(&app, &widgets);
    let u = sb.ok(&mut c, "tasks_update", json!({"task_id": id, "check_subtasks": ["tickets"], "snooze_minutes": 30}));
    assert_eq!(u["subtasks_done"], 1);
    assert!(!u["remind_at"].as_str().unwrap_or("").is_empty());
    let u = sb.ok(&mut c, "tasks_update", json!({"task_id": id, "due": "", "time": "", "remind": false, "list": "Inbox"}));
    assert_eq!(u["due_date"], "");
    assert_eq!(u["list_id"], "inbox");
    let stored = store::get_task(&db(&sb), USER, &id).unwrap().unwrap();
    assert_eq!((stored.due_date.as_str(), stored.subtasks.len()), ("", 2));
    assert!(sb.err(&mut c, "tasks_update", json!({"title": "x"})).contains("task_id required"));
    assert!(sb.err(&mut c, "tasks_update", json!({"task_id": id, "check_subtasks": ["nope"]})).contains("no subtask"));

    // Delete needs confirm.
    app.messages();
    widgets.messages();
    assert!(sb.err(&mut c, "tasks_delete", json!({"task_id": id})).starts_with("refusing"));
    assert!(app.messages().is_empty(), "a refusal changes nothing");
    assert!(store::get_task(&db(&sb), USER, &id).unwrap().is_some());
    assert_eq!(sb.ok(&mut c, "tasks_delete", json!({"task_id": id, "confirm": true})), json!({"task_id": id, "title": "Call Anna"}));
    assert!(store::get_task(&db(&sb), USER, &id).unwrap().is_none());
    refreshed(&app, &widgets);
}

#[test]
fn lists() {
    let sb = Sandbox::new("tasks-lists");
    let app = sb.listen("lite-tasks");
    let mut c = sb.start(BIN);

    let l = sb.ok(&mut c, "tasks_lists", json!({}));
    assert_eq!(l["action"], "list");
    assert_eq!(l["lists"][0]["list_id"], "inbox");
    assert_eq!(l["colors"][0], "red");
    let created = sb.ok(&mut c, "tasks_lists", json!({"action": "create", "name": "Shopping", "color": "green", "icon": "ui/home"}));
    assert_eq!(created["list"]["name"], "Shopping");
    assert_eq!(created["list"]["color"], "green");
    sb.ok(&mut c, "tasks_lists", json!({"action": "create", "name": "Work"}));
    sb.ok(&mut c, "tasks_add", json!({"title": "Milk", "list": "Shopping"}));
    let up = sb.ok(&mut c, "tasks_lists", json!({"action": "update", "list": "Shopping", "new_name": "Groceries"}));
    assert_eq!(up["list"]["name"], "Groceries");
    assert!(sb.err(&mut c, "tasks_lists", json!({"action": "update", "list": "inbox", "new_name": "X"})).contains("cannot be changed"));
    let ro = sb.ok(&mut c, "tasks_lists", json!({"action": "reorder", "order": ["Work", "Groceries"]}));
    let names: Vec<&str> = ro["lists"].as_array().unwrap().iter().map(|l| l["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Inbox", "Work", "Groceries"]);
    assert!(sb.err(&mut c, "tasks_lists", json!({"action": "delete", "list": "Groceries"})).starts_with("refusing"));
    let del = sb.ok(&mut c, "tasks_lists", json!({"action": "delete", "list": "Groceries", "confirm": true}));
    assert_eq!(del["tasks_moved_to_inbox"], 1);
    let lists = store::lists(&db(&sb), USER).unwrap();
    assert!(!lists.iter().any(|l| l.name == "Groceries"));
    assert_eq!(store::get_task(&db(&sb), USER, &store::resolve_task(&db(&sb), USER, "Milk").unwrap().unwrap()).unwrap().unwrap().list_id, "inbox");
    assert!(sb.err(&mut c, "tasks_lists", json!({"action": "explode"})).contains("action must be one of"));
    assert!(app.messages().iter().all(|m| m == "refresh"));
}
