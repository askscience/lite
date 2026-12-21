//! `lite-editor --mcp` through its real stdio server, in a private home: every
//! tool on real files, the window's database (tabs, drafts, recent files, the
//! open queue) and the messages the window and the widgets get.

use lite_compat::Db;
use lite_editor_core::store::{self, TabIn};
use lite_editor_core::MIGRATIONS;
use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-editor");

#[test]
fn tools_are_listed_with_schemas_and_hints() {
    let sb = Sandbox::new("editor-list");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-editor");
    assert!(c.instructions().split_whitespace().count() < 120);
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["editor_find", "editor_list_open", "editor_open", "editor_patch", "editor_read", "editor_write"]);
    let get = |n: &str| tools.iter().find(|t| t.name == n).unwrap();
    for n in ["editor_find", "editor_list_open", "editor_read"] {
        assert!(get(n).read_only(), "{n}");
    }
    for n in ["editor_write", "editor_patch"] {
        assert!(get(n).destructive() && !get(n).read_only(), "{n}");
    }
    assert!(!get("editor_open").destructive() && get("editor_open").idempotent());
    for t in &tools {
        assert!(!t.open_world(), "{}", t.name);
    }
    assert_eq!(get("editor_patch").input_schema["required"], json!(["path", "edits"]));
    // Nothing was opened just to list the tools.
    assert!(!sb.data_dir("editor").join("editor.db").exists());
    let full: usize = tools.iter().map(|t| t.raw.to_string().len()).sum();
    eprintln!("editor: instructions {} chars, tools/list {} chars", c.instructions().len(), full);
}

#[test]
fn editor_tools_end_to_end() {
    let sb = Sandbox::new("editor-tools");
    let home = sb.home();
    let window = sb.listen("lite-editor");
    let widgets = sb.listen("lite-editor-widgets");
    let mut c = sb.start(BIN);

    // Write creates the file and its folders, and tells the window.
    let r = sb.ok(&mut c, "editor_write", json!({ "path": "Documents/todo.md", "content": "one\ntwo\nthree\n" }));
    assert_eq!(r["created"], true);
    assert_eq!(r["lines"], 3);
    assert_eq!(r["changed"], json!([{ "start_line": 1, "end_line": 3 }]));
    assert_eq!(std::fs::read_to_string(home.join("Documents/todo.md")).unwrap(), "one\ntwo\nthree\n");
    assert_eq!(window.messages(), ["changed 1-3 Documents/todo.md"]);
    assert_eq!(widgets.messages(), ["refresh"]);

    // An existing CRLF file keeps its line endings.
    std::fs::write(home.join("dos.txt"), "a\r\nb\r\n").unwrap();
    let r = sb.ok(&mut c, "editor_write", json!({ "path": "dos.txt", "content": "a\nB\n" }));
    assert_eq!(r["created"], false);
    assert_eq!(r["changed"], json!([{ "start_line": 2, "end_line": 2 }]));
    assert_eq!(std::fs::read(home.join("dos.txt")).unwrap(), b"a\r\nB\r\n");

    // Read: numbered lines and ranges.
    let r = sb.ok(&mut c, "editor_read", json!({ "path": "Documents/todo.md", "start_line": 2 }));
    assert_eq!(r["content"], "    2 | two\n    3 | three\n");
    assert_eq!((r["start_line"].as_u64(), r["end_line"].as_u64(), r["total_lines"].as_u64()), (Some(2), Some(3), Some(3)));
    assert_eq!(r["truncated"], false);
    assert_eq!(r["unsaved_changes"], false);

    // Patch: an exact snippet, then a dry run that leaves the file alone.
    let r = sb.ok(&mut c, "editor_patch", json!({ "path": "Documents/todo.md", "edits": [{ "old": "two", "new": "2" }] }));
    assert_eq!(r["replacements"], 1);
    assert_eq!(r["changed"], json!([{ "start_line": 2, "end_line": 2 }]));
    assert!(r["preview"].as_str().unwrap().contains("    2 | 2"));
    assert_eq!(std::fs::read_to_string(home.join("Documents/todo.md")).unwrap(), "one\n2\nthree\n");
    let _ = window.messages();
    let r = sb.ok(&mut c, "editor_patch", json!({ "path": "Documents/todo.md", "edits": { "start_line": 1, "text": "" }, "dry_run": true }));
    assert_eq!(r["dry_run"], true);
    assert!(r.get("mtime").is_none());
    assert_eq!(std::fs::read_to_string(home.join("Documents/todo.md")).unwrap(), "one\n2\nthree\n");
    assert!(window.messages().is_empty());
    let e = sb.err(&mut c, "editor_patch", json!({ "path": "Documents/todo.md", "edits": [{ "old": "missing", "new": "x" }] }));
    assert!(!e.is_empty());
    let e = sb.err(&mut c, "editor_patch", json!({ "path": "nope.txt", "edits": [{ "old": "a", "new": "b" }] }));
    assert!(e.contains("use editor_write"), "{e}");

    // Find: case-insensitive by default, regex on request.
    std::fs::write(home.join("code.rs"), "fn main() {\n    let Foo = 1;\n    foo(Foo);\n}\n").unwrap();
    let r = sb.ok(&mut c, "editor_find", json!({ "path": "code.rs", "query": "foo" }));
    assert_eq!(r["total"], 3);
    assert_eq!(r["matches"][0], json!({ "line": 2, "column": 9, "text": "Foo", "line_text": "    let Foo = 1;" }));
    let r = sb.ok(&mut c, "editor_find", json!({ "path": "code.rs", "query": "f\\w+\\(", "regex": true, "case_sensitive": true, "max": 1 }));
    assert_eq!(r["total"], 1);
    assert_eq!(r["matches"].as_array().unwrap().len(), 1);

    // Open: queued for the window, remembered as recent; create makes the file.
    let r = sb.ok(&mut c, "editor_open", json!({ "path": "code.rs", "line": 3 }));
    assert_eq!((r["path"].as_str(), r["line"].as_i64(), r["lines"].as_u64()), (Some("code.rs"), Some(3), Some(4)));
    assert_eq!(window.messages(), ["pending"]);
    let e = sb.err(&mut c, "editor_open", json!({ "path": "new/notes.txt" }));
    assert!(e.contains("create: true"), "{e}");
    let r = sb.ok(&mut c, "editor_open", json!({ "path": "new/notes.txt", "create": true }));
    assert_eq!(r["created"], true);
    assert!(home.join("new/notes.txt").is_file());
    let e = sb.err(&mut c, "editor_read", json!({ "path": "../outside.txt" }));
    assert!(!e.is_empty());

    // What the window reads: the queue, in order, and the recent list.
    let db = Db::open_file(&sb.data_dir("editor").join("editor.db")).unwrap();
    db.migrate(MIGRATIONS).unwrap();
    let pending = store::drain_pending(&db, "local").unwrap();
    assert_eq!(pending, vec![json!({ "path": "code.rs", "line": 3 }), json!({ "path": "new/notes.txt", "line": null })]);

    // A tab with unsaved changes: list_open sees it, read can take the draft.
    let tab = TabIn {
        id: "t1".into(),
        path: Some("code.rs".into()),
        title: Some("code.rs".into()),
        language: Some("rust".into()),
        dirty: true,
        draft: Some(Some("draft line\n".into())),
        ..Default::default()
    };
    store::save_session(&db, "local", &[tab], Some("t1")).unwrap();
    let r = sb.ok(&mut c, "editor_list_open", json!({}));
    assert_eq!(r["open"], json!([{ "path": "code.rs", "title": "code.rs", "language": "rust", "dirty": true, "active": true }]));
    let recent: Vec<&str> = r["recent"].as_array().unwrap().iter().filter_map(|v| v["path"].as_str()).collect();
    for p in ["new/notes.txt", "code.rs", "dos.txt", "Documents/todo.md"] {
        assert!(recent.contains(&p), "{p}");
    }
    let r = sb.ok(&mut c, "editor_read", json!({ "path": "code.rs", "unsaved": true }));
    assert_eq!(r["content"], "    1 | draft line\n");
    assert_eq!(r["from_unsaved_buffer"], true);
    let r = sb.ok(&mut c, "editor_write", json!({ "path": "code.rs", "content": "fn main() {}\n" }));
    assert_eq!(r["window_had_unsaved_changes"], true);
}
