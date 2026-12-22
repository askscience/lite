//! `lite-screenshot --mcp` through its real stdio server, in a private home
//! (no display: nothing is ever captured here).

use lite_mcp::testing::{Sandbox, TIMEOUT};
use lite_screenshot_core::{store, MIGRATIONS};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-screenshot");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("screenshot");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-screenshot");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["screenshot_annotate", "screenshot_copy", "screenshot_delete", "screenshot_list", "screenshot_open", "screenshot_save", "screenshot_take"]);
    let del = tools.iter().find(|t| t.name == "screenshot_delete").unwrap();
    assert!(del.destructive());
    assert!(tools.iter().find(|t| t.name == "screenshot_list").unwrap().read_only());
}

#[test]
fn tools_end_to_end() {
    let sb = Sandbox::new("screenshot-e2e");
    let data = sb.data_dir("screenshot");
    std::fs::create_dir_all(&data).unwrap();
    // A shot in the history, the way the window stores one.
    std::env::set_var("LITE_SCREENSHOT_DATA", &data);
    let db = lite_compat::Db::open_file(&data.join("screenshot.db")).unwrap();
    db.migrate(MIGRATIONS).unwrap();
    let img = image::RgbaImage::from_pixel(120, 80, image::Rgba([250, 250, 250, 255]));
    let shot = store::create(&db, "local", &sb.home(), &img, "full", "", false).unwrap();
    drop(db);

    let win = sb.listen("lite-screenshot");
    let mut c = sb.start(BIN);
    let listed = sb.ok(&mut c, "screenshot_list", json!({}));
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["shots"][0]["shot_id"], shot.id.as_str());

    let ann = sb.ok(
        &mut c,
        "screenshot_annotate",
        json!({
            "add": [
                { "kind": "arrow", "x1": 10, "y1": 10, "x2": 60, "y2": 40 },
                { "kind": "box", "x": 5, "y": 5, "w": 30, "h": 20, "color": "blue" },
            ],
            "crop": { "x": 0, "y": 0, "w": 100, "h": 70 },
        }),
    );
    assert_eq!(ann["annotations"].as_array().unwrap().len(), 2);
    assert_eq!(ann["output_size"], "100x70");
    let ann = sb.ok(&mut c, "screenshot_annotate", json!({ "shot_id": shot.id, "undo": 1, "crop": null }));
    assert_eq!(ann["annotations"].as_array().unwrap().len(), 1);
    assert_eq!(ann["output_size"], "120x80");
    sb.err(&mut c, "screenshot_annotate", json!({ "add": [{ "kind": "circle" }] }));

    let saved = sb.ok(&mut c, "screenshot_save", json!({ "name": "bug report" }));
    assert_eq!(saved["home_path"], "Pictures/Screenshots/bug report.png");
    assert!(sb.home().join("Pictures/Screenshots/bug report.png").is_file());

    let opened = sb.ok(&mut c, "screenshot_open", json!({}));
    assert_eq!(opened["open"], "editor");

    // No display in the sandbox: the copy and the capture say so.
    sb.err(&mut c, "screenshot_copy", json!({}));
    sb.err(&mut c, "screenshot_take", json!({ "mode": "region" }));

    sb.err(&mut c, "screenshot_delete", json!({}));
    let del = sb.ok(&mut c, "screenshot_delete", json!({ "shot_id": shot.id }));
    assert_eq!(del["deleted"], true);
    assert!(sb.home().join("Pictures/Screenshots/bug report.png").exists());
    assert_eq!(sb.ok(&mut c, "screenshot_list", json!({}))["count"], 0);

    let msgs = win.messages();
    assert!(msgs.iter().any(|m| m == "refresh"), "{msgs:?}");
    assert!(msgs.iter().any(|m| m == &format!("edit {}", shot.id)), "{msgs:?}");
}
