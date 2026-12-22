//! `lite-notes --mcp` through its real stdio server, in a private home: every
//! tool, the database the window reads, and the refresh messages.

use lite_compat::db::Db;
use lite_mcp::testing::{Sandbox, TIMEOUT};
use lite_notes_core::store;
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-notes");

/// The note as the window reads it: the same file, through the same core.
fn on_disk(sb: &Sandbox, id: &str) -> Option<store::Note> {
    let db = Db::open_file(&sb.data_dir("notes").join("notes.db")).unwrap();
    store::get(&db, "local", id).unwrap()
}

#[test]
fn tools_are_listed_with_schemas() {
    let sb = Sandbox::new("notes-list");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-notes");
    assert!(c.instructions().contains("note_id"));
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "notes_create", "notes_list", "notes_search", "notes_read", "notes_update", "notes_check", "notes_tag", "notes_pinned_tags", "notes_pin",
            "notes_archive", "notes_delete", "notes_restore", "notes_empty_trash", "notes_tags", "notes_export", "notes_import"
        ]
    );
    let get = |n: &str| tools.iter().find(|t| t.name == n).unwrap();
    for n in ["notes_list", "notes_search", "notes_read", "notes_tags"] {
        assert!(get(n).read_only(), "{n}");
    }
    for n in ["notes_delete", "notes_empty_trash"] {
        assert!(get(n).destructive(), "{n}");
    }
    for n in ["notes_create", "notes_update", "notes_export", "notes_import"] {
        assert!(!get(n).destructive() && !get(n).read_only(), "{n}");
    }
    assert_eq!(get("notes_read").input_schema["required"], json!(["note_id"]));
    assert_eq!(get("notes_check").input_schema["required"], json!(["note_id", "item"]));
    assert_eq!(get("notes_list").input_schema["properties"]["view"]["enum"], json!(["notes", "pinned", "archive", "trash", "all"]));
    // Nothing was opened just to list the tools.
    assert!(!sb.data_dir("notes").join("notes.db").exists());
    let full: usize = tools.iter().map(|t| t.raw.to_string().len()).sum();
    eprintln!("notes: instructions {} chars, tools/list {} chars", c.instructions().len(), full);
}

#[test]
fn every_tool_end_to_end() {
    let sb = Sandbox::new("notes-tools");
    let window = sb.listen("lite-notes");
    let widgets = sb.listen("lite-notes-widgets");
    let mut c = sb.start(BIN);
    let refreshed = |what: &str| {
        assert_eq!(window.messages(), ["refresh"], "{what}: window");
        assert_eq!(widgets.messages(), ["refresh"], "{what}: widgets");
    };
    let quiet = |what: &str| {
        assert!(window.messages().is_empty(), "{what}: window");
        assert!(widgets.messages().is_empty(), "{what}: widgets");
    };

    let made = sb.ok(&mut c, "notes_create", json!({"body": "Groceries\n- [ ] milk\n- [ ] eggs #home", "color": "green"}));
    refreshed("create");
    assert_eq!(made["title"], "Groceries");
    assert_eq!(made["tags"], json!(["home"]));
    assert_eq!(made["color"], "green");
    for k in ["note_id", "pinned", "archived", "trashed", "updated_at"] {
        assert!(made.get(k).is_some(), "{k}");
    }
    let id = made["note_id"].as_str().unwrap().to_string();
    assert!(sb.err(&mut c, "notes_create", json!({"body": " "})).contains("body required"));
    assert!(sb.err(&mut c, "notes_create", json!({"body": "x", "color": "plaid"})).contains("color"));
    quiet("failed create");

    // By title, appended: what the window shows.
    let up = sb.ok(&mut c, "notes_update", json!({"note_id": "groceries", "body": "- [ ] bread", "mode": "append"}));
    refreshed("update");
    assert_eq!(up["mode"], "append");
    assert!(on_disk(&sb, &id).unwrap().body.ends_with("#home\n- [ ] bread"));

    let read = sb.ok(&mut c, "notes_read", json!({"note_id": id}));
    quiet("read");
    assert_eq!(read["checklist"], json!({"done": 0, "total": 3}));
    assert!(read["created_at"].is_string());
    assert!(read["body"].as_str().unwrap().starts_with("Groceries"));

    let checked = sb.ok(&mut c, "notes_check", json!({"note_id": id, "item": "eggs"}));
    refreshed("check");
    assert_eq!((checked["item"].as_str(), checked["done"].as_bool()), (Some("eggs #home"), Some(true)));
    assert_eq!(checked["checklist"], "1/3 done");
    let by_number = sb.ok(&mut c, "notes_check", json!({"note_id": id, "item": 1, "done": true}));
    window.messages();
    widgets.messages();
    assert_eq!(by_number["item"], "milk");
    assert!(on_disk(&sb, &id).unwrap().body.contains("- [x] milk"));
    assert!(sb.err(&mut c, "notes_check", json!({"note_id": id, "item": "caviar"})).contains("no checklist item"));

    let tagged = sb.ok(&mut c, "notes_tag", json!({"note_id": id, "add": ["Food"]}));
    refreshed("tag");
    assert!(tagged["tags"].as_array().unwrap().contains(&json!("food")));
    assert!(sb.err(&mut c, "notes_tag", json!({"note_id": id})).contains("add or remove required"));

    assert_eq!(sb.ok(&mut c, "notes_pin", json!({"note_id": id}))["pinned"], true);
    refreshed("pin");
    assert!(on_disk(&sb, &id).unwrap().pinned);

    let second = sb.ok(&mut c, "notes_create", json!({"title": "Passwords", "body": "wifi: hunter2", "pinned": false, "tags": ["home"]}));
    window.messages();
    widgets.messages();
    let id2 = second["note_id"].as_str().unwrap().to_string();

    let listed = sb.ok(&mut c, "notes_list", json!({}));
    quiet("list");
    assert_eq!(listed["view"], "notes");
    assert_eq!(listed["count"], 2);
    assert_eq!(listed["notes"][0]["note_id"], id, "pinned first");
    assert_eq!(listed["notes"][0]["checklist"], "2/3 done");
    assert!(listed["notes"][1]["excerpt"].is_string());
    assert_eq!(sb.ok(&mut c, "notes_list", json!({"view": "pinned"}))["count"], 1);
    assert_eq!(sb.ok(&mut c, "notes_list", json!({"tag": "food"}))["count"], 1);
    assert_eq!(sb.ok(&mut c, "notes_list", json!({"limit": 1}))["count"], 1);
    assert!(sb.err(&mut c, "notes_list", json!({"view": "bin"})).contains("view must be one of"));

    let tags = sb.ok(&mut c, "notes_tags", json!({}));
    assert_eq!(tags["count"], 2);
    assert!(tags["tags"].as_array().unwrap().contains(&json!({"tag": "home", "notes": 2})));

    let found = sb.ok(&mut c, "notes_search", json!({"query": "hunter"}));
    assert_eq!(found["count"], 1);
    assert_eq!(found["query"], "hunter");
    assert_eq!(found["notes"][0]["note_id"], id2);
    assert!(found["notes"][0]["match"].as_str().unwrap().contains("hunter2"));
    assert_eq!(sb.ok(&mut c, "notes_search", json!({"tag": "food"}))["count"], 1);
    assert!(sb.err(&mut c, "notes_search", json!({})).contains("query required"));
    quiet("searches");

    let arch = sb.ok(&mut c, "notes_archive", json!({"note_id": id2}));
    refreshed("archive");
    assert_eq!(arch["archived"], true);
    assert_eq!(sb.ok(&mut c, "notes_list", json!({"view": "archive"}))["count"], 1);
    assert_eq!(sb.ok(&mut c, "notes_archive", json!({"note_id": id2, "archived": false}))["archived"], false);
    refreshed("unarchive");

    // Export to the home, import it back.
    let exported = sb.ok(&mut c, "notes_export", json!({"note_id": id}));
    quiet("export");
    assert_eq!(exported["path"], "Documents/Groceries.md");
    assert!(exported["bytes"].as_u64().unwrap() > 10);
    let file = std::fs::read_to_string(sb.home().join("Documents/Groceries.md")).unwrap();
    assert!(file.contains("- [x] milk"));
    assert_eq!(sb.ok(&mut c, "notes_export", json!({"note_id": id, "folder": "Out"}))["path"], "Out/Groceries.md");
    assert!(sb.err(&mut c, "notes_export", json!({"note_id": id, "folder": "../x"})).contains("inside the home"));
    let imported = sb.ok(&mut c, "notes_import", json!({"path": "Documents/Groceries.md"}));
    refreshed("import");
    assert_eq!(imported["title"], "Groceries");
    assert_ne!(imported["note_id"], json!(id));
    assert!(sb.err(&mut c, "notes_import", json!({})).contains("path required"));

    // Trash, restore, delete for good only with confirm.
    let del = sb.ok(&mut c, "notes_delete", json!({"note_id": id}));
    refreshed("delete");
    assert_eq!((del["trashed"].as_bool(), del["deleted"].as_bool(), del["restorable_days"].as_i64()), (Some(true), Some(false), Some(30)));
    assert!(on_disk(&sb, &id).unwrap().trashed_at.is_some());
    assert!(sb.err(&mut c, "notes_update", json!({"note_id": id, "body": "x"})).contains("restore it first"));
    assert_eq!(sb.ok(&mut c, "notes_restore", json!({"note_id": id}))["trashed"], false);
    refreshed("restore");
    assert!(sb.err(&mut c, "notes_delete", json!({"note_id": id, "permanent": true})).contains("confirm:true"));
    assert!(on_disk(&sb, &id).is_some());
    let gone = sb.ok(&mut c, "notes_delete", json!({"note_id": id, "permanent": true, "confirm": true}));
    refreshed("purge");
    assert_eq!(gone, json!({"note_id": id, "title": "Groceries", "deleted": true}));
    assert!(on_disk(&sb, &id).is_none());
    assert!(sb.err(&mut c, "notes_read", json!({"note_id": id})).contains("Not found"));

    sb.ok(&mut c, "notes_delete", json!({"note_id": id2}));
    window.messages();
    widgets.messages();
    assert!(sb.err(&mut c, "notes_empty_trash", json!({})).contains("confirm required"));
    assert!(sb.err(&mut c, "notes_empty_trash", json!({"confirm": false})).contains("confirm:true"));
    assert_eq!(sb.ok(&mut c, "notes_empty_trash", json!({"confirm": true})), json!({"deleted": 1}));
    refreshed("empty trash");
    assert!(on_disk(&sb, &id2).is_none());
}
