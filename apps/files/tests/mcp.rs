//! `lite-files --mcp` through its real stdio server, in a private home: every
//! tool on real files, the bookmarks database the window reads, and the
//! refresh messages.

use lite_compat::db::Db;
use lite_files_core::bookmarks;
use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-files");

#[test]
fn tools_are_listed_with_schemas_and_hints() {
    let sb = Sandbox::new("files-list");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-files");
    assert!(c.instructions().contains(".Trash"));
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "file_list", "file_read", "file_write", "file_mkdir", "file_move", "file_copy", "file_delete", "file_restore",
            "file_search", "file_info", "file_compress", "file_extract", "file_archive_contents", "file_bookmarks"
        ]
    );
    let get = |n: &str| tools.iter().find(|t| t.name == n).unwrap();
    for n in ["file_list", "file_read", "file_search", "file_info", "file_archive_contents"] {
        assert!(get(n).read_only() && !get(n).destructive(), "{n}");
    }
    for n in ["file_write", "file_move", "file_copy", "file_delete", "file_bookmarks"] {
        assert!(get(n).destructive() && !get(n).read_only(), "{n}");
    }
    for n in ["file_mkdir", "file_compress", "file_extract", "file_restore"] {
        assert!(!get(n).destructive() && !get(n).read_only(), "{n}");
    }
    assert!(get("file_mkdir").idempotent());
    for t in &tools {
        assert!(!t.open_world(), "{}", t.name);
        assert_eq!(t.input_schema["type"], "object", "{}", t.name);
    }
    assert_eq!(get("file_write").input_schema["required"], json!(["path", "content"]));
    assert_eq!(get("file_move").input_schema["required"], json!(["from", "to"]));
    assert_eq!(get("file_search").input_schema["required"], json!(["query"]));
    assert!(get("file_list").input_schema.get("required").is_none());
    assert_eq!(get("file_compress").input_schema["properties"]["format"]["enum"], json!(["zip", "tar", "tar.gz"]));
    assert_eq!(get("file_bookmarks").input_schema["properties"]["action"]["enum"], json!(["list", "add", "remove"]));
    // Nothing was opened just to list the tools.
    assert!(!sb.data_dir("files").join("files.db").exists());
    let full: usize = tools.iter().map(|t| t.raw.to_string().len()).sum();
    eprintln!("files: instructions {} chars, tools/list {} chars", c.instructions().len(), full);
}

#[test]
fn file_tools_end_to_end() {
    let sb = Sandbox::new("files-tools");
    let home = sb.home();
    let window = sb.listen("lite-files");
    let widgets = sb.listen("lite-files-widgets");
    let mut c = sb.start(BIN);
    let refreshed = |what: &str| {
        assert_eq!(window.messages(), ["refresh"], "{what}: window");
        assert_eq!(widgets.messages(), ["refresh"], "{what}: widgets");
    };
    let quiet = |what: &str| {
        assert!(window.messages().is_empty(), "{what}: window");
        assert!(widgets.messages().is_empty(), "{what}: widgets");
    };

    // The home, with its classic folders.
    let ls = sb.ok(&mut c, "file_list", json!({}));
    assert_eq!(ls["path"], "");
    let names: Vec<&str> = ls["entries"].as_array().unwrap().iter().map(|e| e["name"].as_str().unwrap()).collect();
    for d in ["Documents", "Downloads", "Pictures"] {
        assert!(names.contains(&d), "{d} in {names:?}");
    }
    assert_eq!(ls["count"], ls["entries"].as_array().unwrap().len());
    // LiteAura's aliases still answer.
    assert_eq!(sb.ok(&mut c, "ls_home", json!({"path": "Documents"}))["path"], "Documents");
    quiet("list");

    // Write, append, read.
    let w = sb.ok(&mut c, "file_write", json!({"path": "Documents/todo/list.txt", "content": "milk\n"}));
    assert_eq!(w, json!({"path": "Documents/todo/list.txt", "bytes": 5}));
    refreshed("write");
    sb.ok(&mut c, "file_write", json!({"path": "Documents/todo/list.txt", "content": "eggs\n", "append": true}));
    refreshed("append");
    assert_eq!(std::fs::read_to_string(home.join("Documents/todo/list.txt")).unwrap(), "milk\neggs\n");
    let r = sb.ok(&mut c, "file_read", json!({"path": "Documents/todo/list.txt"}));
    assert_eq!(r["content"], "milk\neggs\n");
    assert_eq!(r["size"], 10);
    assert_eq!(r["truncated"], false);
    assert!(sb.err(&mut c, "file_write", json!({"path": "", "content": "x"})).contains("path must name a file"));
    assert!(sb.err(&mut c, "file_write", json!({"path": "a.txt"})).contains("content required"));
    assert!(sb.err(&mut c, "file_read", json!({"path": "Documents"})).contains("use file_list"));
    assert!(sb.err(&mut c, "file_read", json!({"path": "nope.txt"})).contains("file not found"));
    std::fs::write(home.join("blob.bin"), [1u8, 0, 2, 3]).unwrap();
    assert!(sb.err(&mut c, "file_read", json!({"path": "blob.bin"})).contains("binary file"));
    // A big file is cut at 256 KB.
    std::fs::write(home.join("big.txt"), "a".repeat(300 * 1024)).unwrap();
    let big = sb.ok(&mut c, "file_read", json!({"path": "big.txt"}));
    assert_eq!(big["truncated"], true);
    assert_eq!(big["content"].as_str().unwrap().len(), 256 * 1024);
    quiet("reads and failed writes");

    // Out of the home: refused, nothing written.
    for bad in ["../escape.txt", "/tmp/escape.txt", "Documents/../../escape.txt"] {
        let e = sb.err(&mut c, "file_write", json!({"path": bad, "content": "x"}));
        assert!(e.contains("not allowed"), "{bad}: {e}");
        assert!(sb.err(&mut c, "file_list", json!({"path": bad})).contains("not allowed"), "{bad}");
    }
    assert!(!sb.root.join("escape.txt").exists());
    // Nor through a symlink that leads out of it.
    std::fs::create_dir_all(sb.root.join("outside")).unwrap();
    std::fs::write(sb.root.join("outside/secret.txt"), "s").unwrap();
    std::os::unix::fs::symlink(sb.root.join("outside"), home.join("link")).unwrap();
    sb.err(&mut c, "file_read", json!({"path": "link/secret.txt"}));
    sb.err(&mut c, "file_write", json!({"path": "link/new.txt", "content": "x"}));
    assert!(!sb.root.join("outside/new.txt").exists());
    std::fs::remove_file(home.join("link")).unwrap();
    quiet("refused paths");

    // Folders, info, list of a folder.
    assert_eq!(sb.ok(&mut c, "file_mkdir", json!({"path": "Projects/2027"})), json!({"path": "Projects/2027"}));
    refreshed("mkdir");
    assert!(home.join("Projects/2027").is_dir());
    assert!(sb.err(&mut c, "file_mkdir", json!({"path": " "})).contains("path required"));
    let info = sb.ok(&mut c, "file_info", json!({"path": "Documents/todo/list.txt"}));
    assert_eq!(info["kind"], "file");
    assert_eq!(info["size"], 10);
    assert_eq!(info["is_text"], true);
    assert_eq!(info["mime"], "text/plain");
    assert!(info["modified"].as_u64().unwrap() > 0);
    assert_eq!(sb.ok(&mut c, "file_info", json!({"path": "Projects"}))["kind"], "dir");
    assert!(sb.err(&mut c, "file_info", json!({"path": "ghost"})).contains("not found"));
    let todo = sb.ok(&mut c, "file_list", json!({"path": "Documents/todo"}));
    assert_eq!(todo["path"], "Documents/todo");
    assert_eq!(todo["entries"][0]["path"], "Documents/todo/list.txt");
    assert!(sb.err(&mut c, "file_list", json!({"path": "Documents/todo/list.txt"})).contains("not a folder"));
    assert!(sb.err(&mut c, "file_list", json!({"path": "ghost"})).contains("folder not found"));
    quiet("info");

    // Copy and move.
    let cp = sb.ok(&mut c, "file_copy", json!({"from": "Documents/todo", "to": "Projects/todo-copy"}));
    assert_eq!(cp, json!({"from": "Documents/todo", "to": "Projects/todo-copy"}));
    refreshed("copy");
    assert_eq!(std::fs::read_to_string(home.join("Projects/todo-copy/list.txt")).unwrap(), "milk\neggs\n");
    assert!(sb.err(&mut c, "file_copy", json!({"from": "Projects", "to": "Projects/2027/again"})).contains("into itself"));
    let mv = sb.ok(&mut c, "file_move", json!({"from": "Projects/todo-copy/list.txt", "to": "Archive/2026/list.txt"}));
    assert_eq!(mv["to"], "Archive/2026/list.txt");
    refreshed("move");
    assert!(home.join("Archive/2026/list.txt").is_file());
    assert!(!home.join("Projects/todo-copy/list.txt").exists());
    assert!(sb.err(&mut c, "file_move", json!({"from": "ghost", "to": "x"})).contains("source not found"));
    assert!(sb.err(&mut c, "file_move", json!({"from": "", "to": "x"})).contains("home folder"));
    assert!(sb.err(&mut c, "file_copy", json!({"from": "Archive"})).contains("to required"));
    quiet("failed copy and move");

    // Search: shallow first, the Trash skipped.
    let s = sb.ok(&mut c, "file_search", json!({"query": "LIST"}));
    assert_eq!(s["query"], "LIST");
    let paths: Vec<&str> = s["results"].as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["Archive/2026/list.txt", "Documents/todo/list.txt"]);
    assert_eq!(s["count"], 2);
    let s = sb.ok(&mut c, "file_search", json!({"query": "list", "path": "Documents"}));
    assert_eq!(s["count"], 1);
    assert!(sb.err(&mut c, "file_search", json!({"query": "l"})).contains("at least 2 characters"));
    quiet("search");

    // Trash and restore round trip; a path inside .Trash goes for good.
    let d = sb.ok(&mut c, "file_delete", json!({"path": "Archive/2026/list.txt"}));
    assert_eq!(d, json!({"trashed": ".Trash/list.txt"}));
    refreshed("delete");
    assert!(home.join(".Trash/list.txt").is_file() && !home.join("Archive/2026/list.txt").exists());
    let found = sb.ok(&mut c, "file_search", json!({"query": "list"}));
    assert_eq!(found["count"], 1, "the Trash is skipped");
    let back = sb.ok(&mut c, "file_restore", json!({"name": ".Trash/list.txt"}));
    assert_eq!(back, json!({"restored": "list.txt"}));
    refreshed("restore");
    assert!(home.join("list.txt").is_file());
    sb.ok(&mut c, "file_delete", json!({"path": "list.txt"}));
    refreshed("delete again");
    assert_eq!(sb.ok(&mut c, "file_restore", json!({"path": "list.txt"}))["restored"], "list.txt");
    refreshed("restore by path");
    sb.ok(&mut c, "file_delete", json!({"path": "Projects/todo-copy"}));
    refreshed("delete folder");
    let gone = sb.ok(&mut c, "file_delete", json!({"path": "./.Trash/todo-copy"}));
    assert_eq!(gone, json!({"deleted": ".Trash/todo-copy"}));
    refreshed("delete for good");
    assert!(!home.join(".Trash/todo-copy").exists());
    assert!(sb.err(&mut c, "file_restore", json!({"name": "todo-copy"})).contains("not in trash"));
    assert!(sb.err(&mut c, "file_restore", json!({})).contains("name required"));
    assert!(sb.err(&mut c, "file_delete", json!({"path": ""})).contains("cannot delete the home folder"));
    assert!(sb.err(&mut c, "file_delete", json!({"path": "ghost"})).contains("file not found"));
    assert!(sb.err(&mut c, "file_delete", json!({"path": ".Trash"})).contains("inside the Trash"));
    assert!(home.join(".Trash").is_dir());
    // No drive is mounted here: still an error, never a deletion.
    sb.err(&mut c, "file_delete", json!({"path": "@volumes/sdz1/x"}));
    quiet("failed deletes");

    // Bookmarks were not needed: no database was made.
    assert!(!sb.data_dir("files").join("files.db").exists());
}

#[test]
fn archives_end_to_end() {
    let sb = Sandbox::new("files-archives");
    let home = sb.home();
    let window = sb.listen("lite-files");
    let widgets = sb.listen("lite-files-widgets");
    let mut c = sb.start(BIN);
    let refreshed = |what: &str| {
        assert_eq!(window.messages(), ["refresh"], "{what}: window");
        assert_eq!(widgets.messages(), ["refresh"], "{what}: widgets");
    };

    std::fs::create_dir_all(home.join("Documents/report")).unwrap();
    std::fs::write(home.join("Documents/report/a.txt"), "alpha").unwrap();
    std::fs::write(home.join("Documents/report/b.txt"), "beta").unwrap();
    std::fs::write(home.join("Documents/notes.txt"), "notes").unwrap();

    let zip = sb.ok(&mut c, "file_compress", json!({"paths": ["Documents/report", "Documents/notes.txt"], "name": "Report"}));
    refreshed("compress");
    assert_eq!(zip["path"], "Documents/Report.zip");
    assert_eq!(zip["files"], 3);
    assert!(home.join("Documents/Report.zip").is_file());
    // Never overwrites: the same name gets a number.
    let again = sb.ok(&mut c, "file_compress", json!({"path": "Documents/notes.txt", "name": "Report"}));
    refreshed("compress again");
    assert_ne!(again["path"], "Documents/Report.zip");
    let tgz = sb.ok(&mut c, "file_compress", json!({"path": "Documents/report", "format": "tar.gz", "to": "Downloads"}));
    refreshed("tar.gz");
    assert_eq!(tgz["path"], "Downloads/report.tar.gz");
    assert!(sb.err(&mut c, "file_compress", json!({"paths": ["Documents/notes.txt"], "format": "rar"})).contains("format"));

    let inside = sb.ok(&mut c, "file_archive_contents", json!({"path": "Documents/Report.zip"}));
    assert_eq!(inside["total_entries"].as_u64().unwrap(), inside["entries"].as_array().unwrap().len() as u64);
    assert_eq!(inside["total_size"], 14);
    let listed: Vec<&str> = inside["entries"].as_array().unwrap().iter().map(|e| e["path"].as_str().unwrap()).collect();
    assert!(listed.contains(&"report/a.txt") && listed.contains(&"notes.txt"), "{listed:?}");
    assert!(window.messages().is_empty() && widgets.messages().is_empty(), "contents is a read");

    let out = sb.ok(&mut c, "file_extract", json!({"path": "Documents/Report.zip", "to": "Projects"}));
    refreshed("extract");
    let dir = out["path"].as_str().unwrap();
    assert!(dir.starts_with("Projects/"), "{dir}");
    assert_eq!(std::fs::read_to_string(home.join(dir).join("report/a.txt")).unwrap(), "alpha");
    assert_eq!(std::fs::read_to_string(home.join(dir).join("notes.txt")).unwrap(), "notes");
    let t = sb.ok(&mut c, "file_extract", json!({"path": "Downloads/report.tar.gz"}));
    refreshed("extract tar.gz");
    let tdir = t["path"].as_str().unwrap();
    assert!(home.join(tdir).join("b.txt").is_file() || home.join(tdir).join("report/b.txt").is_file(), "{tdir}");
    assert!(sb.err(&mut c, "file_extract", json!({"path": "Documents/notes.txt"})).contains("not an archive"));
    assert!(sb.err(&mut c, "file_extract", json!({"path": "ghost.zip"})).contains("archive not found"));
    assert!(sb.err(&mut c, "file_archive_contents", json!({"path": "Documents"})).contains("not a file"));

    // A big archive: only the first 200 entries come back.
    std::fs::create_dir_all(home.join("many")).unwrap();
    for i in 0..230 {
        std::fs::write(home.join(format!("many/f{i:03}.txt")), "x").unwrap();
    }
    sb.ok(&mut c, "file_compress", json!({"path": "many"}));
    refreshed("compress many");
    let many = sb.ok(&mut c, "file_archive_contents", json!({"path": "many.zip"}));
    assert_eq!(many["entries"].as_array().unwrap().len(), 200);
    assert_eq!(many["truncated"], true);
    assert!(many["total_entries"].as_u64().unwrap() >= 230);
}

#[test]
fn bookmarks_are_the_windows() {
    let sb = Sandbox::new("files-bookmarks");
    let home = sb.home();
    let window = sb.listen("lite-files");
    let widgets = sb.listen("lite-files-widgets");
    let mut c = sb.start(BIN);
    std::fs::create_dir_all(home.join("Projects/lite")).unwrap();
    let on_disk = || {
        let db = Db::open_file(&sb.data_dir("files").join("files.db")).unwrap();
        bookmarks::list(&db, "local").unwrap().into_iter().map(|b| (b.path, b.name)).collect::<Vec<_>>()
    };

    assert_eq!(sb.ok(&mut c, "file_bookmarks", json!({})), json!({"bookmarks": [], "action": "list"}));
    assert!(window.messages().is_empty(), "list");
    let added = sb.ok(&mut c, "file_bookmarks", json!({"action": "add", "path": "./Projects/lite", "name": "Lite"}));
    assert_eq!(added["action"], "add");
    assert_eq!(added["path"], "Projects/lite");
    assert_eq!(added["bookmarks"], json!([{"path": "Projects/lite", "name": "Lite", "exists": true}]));
    assert_eq!(window.messages(), ["refresh"]);
    assert!(widgets.messages().is_empty(), "the sidebar only");
    assert_eq!(on_disk(), [("Projects/lite".to_string(), "Lite".to_string())]);
    assert!(sb.err(&mut c, "file_bookmarks", json!({"action": "add", "path": "ghost"})).contains("folder not found"));
    assert!(sb.err(&mut c, "file_bookmarks", json!({"action": "add"})).contains("path required"));
    assert!(sb.err(&mut c, "file_bookmarks", json!({"action": "pin", "path": "x"})).contains("list, add, remove"));

    // A moved folder keeps its bookmark.
    sb.ok(&mut c, "file_move", json!({"from": "Projects", "to": "Work"}));
    assert_eq!(on_disk(), [("Work/lite".to_string(), "Lite".to_string())]);
    window.messages();
    widgets.messages();

    // A folder gone from disk is listed as missing and removed as typed.
    std::fs::remove_dir_all(home.join("Work/lite")).unwrap();
    let listed = sb.ok(&mut c, "file_bookmarks", json!({"action": "list"}));
    assert_eq!(listed["bookmarks"][0]["exists"], false);
    let removed = sb.ok(&mut c, "file_bookmarks", json!({"action": "remove", "path": "Work/lite"}));
    assert_eq!(removed["bookmarks"], json!([]));
    assert_eq!(window.messages(), ["refresh"]);
    assert!(on_disk().is_empty());
}
