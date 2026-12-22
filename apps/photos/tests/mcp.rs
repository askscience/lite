//! `lite-photos --mcp` through its real stdio server, in a private home with
//! a few generated JPEGs in ~/Pictures (dates from the file names): every
//! tool, the store the window reads and the messages it gets.

use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_lite-photos");

fn jpeg(path: &std::path::Path, w: u32, h: u32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let img = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7) as u8, (y * 5) as u8, 90]));
    img.save_with_format(path, image::ImageFormat::Jpeg).unwrap();
}

/// A sandbox with five photos over two years, scanned by `photos_library`.
fn library() -> (Sandbox, lite_mcp::Client) {
    let sb = Sandbox::new("photos");
    let pics = sb.home().join("Pictures");
    jpeg(&pics.join("IMG_20240715_101500.jpg"), 64, 48);
    jpeg(&pics.join("IMG_20240716_120000.jpg"), 48, 64);
    jpeg(&pics.join("Rome/IMG_20250301_090000.jpg"), 64, 48);
    jpeg(&pics.join("Rome/IMG_20250302_090000.jpg"), 64, 48);
    jpeg(&pics.join("Rome/IMG_20250303_090000.jpg"), 80, 40);
    let mut c = sb.start(BIN);
    let st = sb.ok(&mut c, "photos_library", json!({ "action": "scan" }));
    assert_eq!(st["scanned"]["added"], 5, "{st}");
    assert_eq!(st["summary"]["photos"], 5);
    (sb, c)
}

fn ids(v: &Value) -> Vec<i64> {
    v["ids"].as_array().unwrap().iter().map(|x| x.as_i64().unwrap()).collect()
}

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("photos");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-photos");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["image_delete", "image_edit", "image_export", "image_get", "image_list", "photos_albums", "photos_export", "photos_favorite", "photos_get", "photos_library", "photos_pins", "photos_places", "photos_rotate", "photos_search", "photos_show", "photos_trash"]);
    let get = |n: &str| tools.iter().find(|t| t.name == n).unwrap();
    assert!(get("photos_search").read_only());
    assert!(get("photos_trash").destructive());
    assert!(get("image_delete").destructive());
    assert!(c.instructions().split_whitespace().count() < 120);
}

#[test]
fn search_get_and_show() {
    let (sb, mut c) = library();
    let all = sb.ok(&mut c, "photos_search", json!({}));
    assert_eq!(all["count"], 5);
    assert_eq!(all["span"]["first"].as_str().unwrap()[..10], *"2024-07-15");
    let y2025 = sb.ok(&mut c, "photos_search", json!({ "from": "2025", "to": "2025" }));
    assert_eq!(y2025["count"], 3);
    assert_eq!(y2025["selection"], "from 2025 to 2025");
    let rome = sb.ok(&mut c, "photos_search", json!({ "text": "Rome", "limit": 2 }));
    assert_eq!(rome["count"], 3);
    assert_eq!(rome["photos"].as_array().unwrap().len(), 2);

    let id = ids(&y2025)[0];
    let one = sb.ok(&mut c, "photos_get", json!({ "id": id }));
    assert_eq!(one["id"], id);
    assert!(one.get("thumb_url").is_none());
    assert!(sb.err(&mut c, "photos_get", json!({})).contains("id required"));

    let win = sb.listen("lite-photos");
    let shown = sb.ok(&mut c, "photos_show", json!({ "from": "2025-03-01", "to": "2025-03-01", "title": "Rome" }));
    assert_eq!(shown["count"], 1);
    assert_eq!(shown["viewer"], true);
    let msgs = win.messages();
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    let sent: Value = serde_json::from_str(msgs[0].strip_prefix("view ").unwrap()).unwrap();
    assert_eq!(sent["title"], "Rome");
    assert_eq!(sent["ids"].as_array().unwrap().len(), 1);
    assert_eq!(sb.ok(&mut c, "photos_show", json!({ "view": "favorites" }))["view"], "favorites");
    assert!(sb.err(&mut c, "photos_show", json!({ "from": "2030" })).contains("No photos match"));
    let lib = sb.ok(&mut c, "photos_show", json!({}));
    assert_eq!(lib["view"], "all");
}

#[test]
fn albums_favourites_rotate_and_export() {
    let (sb, mut c) = library();
    let win = sb.listen("lite-photos");
    let made = sb.ok(&mut c, "photos_albums", json!({ "action": "create", "name": "Italy", "text": "Rome" }));
    assert_eq!(made["added"], 3);
    let list = sb.ok(&mut c, "photos_albums", json!({}));
    assert_eq!(list["albums"][0]["name"], "Italy");
    assert_eq!(list["albums"][0]["count"], 3);
    let in_album = sb.ok(&mut c, "photos_search", json!({ "album": "Italy" }));
    let first = ids(&in_album)[0];
    sb.ok(&mut c, "photos_albums", json!({ "action": "remove", "album": "Italy", "ids": [first] }));
    sb.ok(&mut c, "photos_albums", json!({ "action": "rename", "album": "Italy", "name": "Roma" }));
    sb.ok(&mut c, "photos_albums", json!({ "action": "cover", "album": "Roma", "ids": [ids(&in_album)[1]] }));
    assert!(sb.err(&mut c, "photos_albums", json!({ "action": "add", "album": "Nope", "ids": [1] })).contains("No album"));
    assert!(sb.err(&mut c, "photos_albums", json!({ "action": "add", "album": "Roma" })).contains("no photos"));
    sb.ok(&mut c, "photos_albums", json!({ "action": "delete", "album": "Roma" }));
    assert!(win.messages().iter().all(|m| m == "refresh"));

    let fav = sb.ok(&mut c, "photos_favorite", json!({ "ids": [first] }));
    assert_eq!(fav["changed"], 1);
    assert_eq!(sb.ok(&mut c, "photos_search", json!({ "favorites": true }))["count"], 1);

    let r = sb.ok(&mut c, "photos_rotate", json!({ "id": first, "direction": "left" }));
    assert!(r.is_object());
    let after = sb.ok(&mut c, "photos_get", json!({ "id": first }));
    assert_eq!(after["id"], first);

    let out = sb.ok(&mut c, "photos_export", json!({ "ids": [first], "folder": "~/Desktop/Share" }));
    assert_eq!(out["copied"], 1);
    assert_eq!(std::fs::read_dir(sb.home().join("Desktop/Share")).unwrap().count(), 1);

    let places = sb.ok(&mut c, "photos_places", json!({}));
    assert!(places["places"].as_array().unwrap().is_empty());
}

#[test]
fn trash_and_restore() {
    let (sb, mut c) = library();
    let all = sb.ok(&mut c, "photos_search", json!({}));
    let (a, b) = (ids(&all)[0], ids(&all)[1]);
    assert_eq!(sb.ok(&mut c, "photos_trash", json!({ "ids": [a, b] }))["trashed"], 2);
    assert_eq!(sb.ok(&mut c, "photos_search", json!({}))["count"], 3);
    assert_eq!(sb.ok(&mut c, "photos_search", json!({ "view": "trash" }))["count"], 2);
    sb.ok(&mut c, "photos_trash", json!({ "action": "restore", "ids": [a] }));
    assert_eq!(sb.ok(&mut c, "photos_search", json!({}))["count"], 4);
    assert_eq!(sb.ok(&mut c, "photos_trash", json!({ "action": "empty" }))["deleted"], 1);
    assert!(sb.err(&mut c, "photos_trash", json!({})).contains("ids required"));
}

#[test]
fn library_folders_and_settings() {
    let (sb, mut c) = library();
    jpeg(&sb.home().join("Old/IMG_20190101_100000.jpg"), 32, 32);
    let st = sb.ok(&mut c, "photos_library", json!({ "action": "add_folder", "folder": "~/Old" }));
    assert_eq!(st["summary"]["photos"], 6, "{st}");
    let st = sb.ok(&mut c, "photos_library", json!({ "action": "remove_folder", "folder": "~/Old" }));
    assert_eq!(st["summary"]["photos"], 5);
    let st = sb.ok(&mut c, "photos_library", json!({ "online_places": true }));
    assert!(st["library"].is_object() || st["library"].is_array());
    // A running window scans in its indexer.
    let win = sb.listen("lite-photos");
    let st = sb.ok(&mut c, "photos_library", json!({ "action": "scan" }));
    assert_eq!(st["scan_started"], true);
    assert_eq!(win.messages(), ["scan"]);
}

#[test]
fn image_tools_keep_an_edit_recipe() {
    let (sb, mut c) = library();
    let all = sb.ok(&mut c, "photos_search", json!({ "text": "20250303" }));
    let id = ids(&all)[0];
    assert!(sb.err(&mut c, "image_get", json!({})).contains("image_id required"));
    let got = sb.ok(&mut c, "image_get", json!({ "image_id": id }));
    assert_eq!((got["width"].as_u64(), got["height"].as_u64()), (Some(80), Some(40)));
    let ed = sb.ok(&mut c, "image_edit", json!({ "image_id": id.to_string(), "operations": [
        { "op": "brightness", "amount": 20 },
        { "op": "rotate", "angle": 90 },
        { "op": "crop", "ratio": "1:1" }
    ] }));
    assert_eq!((ed["width"].as_u64(), ed["height"].as_u64()), (Some(40), Some(40)));
    assert_eq!(ed["adjust"]["brightness"], 20.0);
    assert_eq!(ed["rotate"], 90);
    assert!(sb.err(&mut c, "image_edit", json!({ "image_id": id, "operations": [{ "op": "text", "text": "hi" }] })).contains("not available"));
    // Without image_id: the last edited photo.
    assert_eq!(sb.ok(&mut c, "image_get", json!({}))["image_id"], id.to_string());
    let list = sb.ok(&mut c, "image_list", json!({}));
    assert_eq!(list["count"], 1);
    let out = sb.ok(&mut c, "image_export", json!({ "format": "png" }));
    let path = sb.home().join(out["path"].as_str().unwrap());
    assert!(path.starts_with(sb.home().join("Pictures")), "{out}");
    let (w, h) = image::image_dimensions(&path).unwrap();
    assert_eq!((w, h), (40, 40));
    assert!(sb.err(&mut c, "image_delete", json!({ "image_id": id })).contains("confirm"));
    sb.ok(&mut c, "image_delete", json!({ "image_id": id, "confirm": true }));
    assert_eq!(sb.ok(&mut c, "image_list", json!({}))["count"], 0);
    // The photo itself is untouched.
    assert_eq!(image::image_dimensions(sb.home().join("Pictures/Rome/IMG_20250303_090000.jpg")).unwrap(), (80, 40));
}
