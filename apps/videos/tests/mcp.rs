//! `lite-videos --mcp` through its real stdio server, in a private home.
//! The library tools scan tiny ffmpeg clips (skipped without ffmpeg); the
//! play and control tools send to a stand-in socket, so no window starts.

use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_lite-videos");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("videos");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-videos");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["videos_control", "videos_discover", "videos_library", "videos_lists", "videos_now_playing", "videos_pins", "videos_play", "videos_search"]);
}

/// The pins file the window reads: a known tag by its name, a text of the
/// user's, their order; the window is told.
#[test]
fn pins_tags_in_order() {
    let sb = Sandbox::new("videos-pins");
    let win = sb.listen("lite-videos");
    let mut c = sb.start(BIN);
    let all = sb.ok(&mut c, "videos_pins", json!({}));
    assert_eq!(all["pinned"], json!([]), "nothing is pinned at the start");
    let known: Vec<&str> = all["available"].as_array().unwrap().iter().flat_map(|g| g["tags"].as_array().unwrap()).filter_map(|t| t["tag"].as_str()).collect();
    assert!(known.contains(&"view:archive/animation"), "{known:?}");
    sb.ok(&mut c, "videos_pins", json!({ "action": "pin", "tag": "view:archive/animation" }));
    sb.ok(&mut c, "videos_pins", json!({ "action": "pin", "tag": "Chaplin" }));
    let v = sb.ok(&mut c, "videos_pins", json!({ "action": "move", "tag": "Chaplin", "position": 1 }));
    assert_eq!(v["pinned"].as_array().unwrap().iter().map(|t| t["tag"].as_str().unwrap()).collect::<Vec<_>>(), ["q:Chaplin", "view:archive/animation"]);
    sb.err(&mut c, "videos_pins", json!({ "action": "unpin", "tag": "nope" }));
    assert_eq!(win.messages(), ["pins", "pins", "pins"]);
}

/// A one second clip, made once per test with ffmpeg (None without it).
fn clip(path: &std::path::Path) -> Option<()> {
    std::fs::create_dir_all(path.parent()?).ok()?;
    let ok = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=160x90:rate=10", "-t", "1", "-c:v", "mpeg4"])
        .arg(path)
        .status()
        .ok()?
        .success();
    ok.then_some(())
}

/// Two episodes of a show and a film in ~/Videos, scanned in-process (no
/// window listens).
fn library() -> Option<(Sandbox, lite_mcp::Client)> {
    let sb = Sandbox::new("videos");
    let v = sb.home().join("Videos");
    clip(&v.join("Night Shift/Night Shift S01E01.mp4"))?;
    std::fs::copy(v.join("Night Shift/Night Shift S01E01.mp4"), v.join("Night Shift/Night Shift S01E02.mp4")).ok()?;
    std::fs::copy(v.join("Night Shift/Night Shift S01E01.mp4"), v.join("Harbour Lights (1951).mkv")).ok()?;
    let mut c = sb.start(BIN);
    let st = sb.ok(&mut c, "videos_library", json!({ "action": "scan" }));
    assert_eq!(st["summary"]["videos"], 3, "{st}");
    assert_eq!(st["summary"]["shows"], 1);
    Some((sb, c))
}

fn ids(v: &Value) -> Vec<String> {
    v["videos"].as_array().unwrap().iter().map(|t| t["id"].as_str().unwrap().to_string()).collect()
}

#[test]
fn tool_hints() {
    let sb = Sandbox::new("videos");
    let mut c = sb.start(BIN);
    let tools = c.list_tools(TIMEOUT).unwrap();
    let get = |n: &str| tools.iter().find(|t| t.name == n).unwrap();
    assert!(get("videos_search").read_only());
    assert!(get("videos_now_playing").read_only());
    assert!(get("videos_discover").open_world());
    assert!(get("videos_lists").destructive());
    assert!(!get("videos_play").destructive());
    assert!(c.instructions().split_whitespace().count() < 120);
    // Nothing plays while the window is closed.
    assert_eq!(sb.ok(&mut c, "videos_now_playing", json!({}))["kind"], "none");
    assert!(sb.err(&mut c, "videos_control", json!({ "command": "pause" })).contains("closed"));
    assert!(sb.err(&mut c, "videos_control", json!({ "command": "explode" })).contains("must be one of"));
    assert!(sb.err(&mut c, "videos_discover", json!({ "source": "vhs" })).contains("must be one of"));
    assert!(sb.err(&mut c, "videos_play", json!({})).contains("Say what to play"));
}

#[test]
fn search_play_and_control() {
    let Some((sb, mut c)) = library() else { return eprintln!("no ffmpeg: skipped") };
    let r = sb.ok(&mut c, "videos_search", json!({ "query": "night" }));
    assert_eq!(r["shows"][0]["name"], "Night Shift", "{r}");
    assert_eq!(r["videos"].as_array().unwrap().len(), 2);
    let film = sb.ok(&mut c, "videos_search", json!({ "query": "harbour" }));
    assert_eq!(film["videos"][0]["year"], 1951, "{film}");
    assert!(sb.ok(&mut c, "videos_search", json!({ "query": "zebra" }))["hint"].is_string());

    let window = sb.listen("lite-videos");
    let p = sb.ok(&mut c, "videos_play", json!({ "show": "night shift", "episode": 2, "fullscreen": true }));
    assert_eq!(p["label"], "Night Shift S01E02");
    assert_eq!(p["start"], 1);
    let msgs = window.messages();
    assert_eq!(msgs.len(), 1);
    let sent: Value = serde_json::from_str(msgs[0].strip_prefix("play ").unwrap()).unwrap();
    assert_eq!(sent["video_ids"].as_array().unwrap().len(), 2);
    assert_eq!((sent["start"].as_u64(), sent["fullscreen"].as_bool()), (Some(1), Some(true)));

    let ctl = sb.ok(&mut c, "videos_control", json!({ "command": "seek", "value": 30 }));
    assert_eq!(ctl["command"], "seek");
    let msgs = window.messages();
    let sent: Value = serde_json::from_str(msgs[0].strip_prefix("control ").unwrap()).unwrap();
    assert_eq!((sent["command"].as_str(), sent["value"].as_i64()), (Some("seek"), Some(30)));
    assert!(sb.err(&mut c, "videos_play", json!({ "show": "Lost" })).contains("No show"));
}

#[test]
fn lists_hold_videos() {
    let Some((sb, mut c)) = library() else { return eprintln!("no ffmpeg: skipped") };
    let all = ids(&sb.ok(&mut c, "videos_search", json!({})));
    assert_eq!(all.len(), 3);
    let made = sb.ok(&mut c, "videos_lists", json!({ "action": "create", "name": "Rainy day", "video_ids": [all[0]] }));
    assert_eq!(made["name"], "Rainy day");
    let shown = sb.ok(&mut c, "videos_lists", json!({ "action": "show", "list": "rainy day" }));
    assert_eq!(shown["count"], 1, "{shown}");
    sb.ok(&mut c, "videos_lists", json!({ "action": "add", "video_ids": [all[1], all[2]] }));
    let later = sb.ok(&mut c, "videos_lists", json!({ "action": "show" }));
    assert_eq!(later["count"], 2, "{later}");
    sb.ok(&mut c, "videos_lists", json!({ "action": "remove", "list": "Rainy day", "video_ids": [all[0]] }));
    assert_eq!(sb.ok(&mut c, "videos_lists", json!({ "action": "show", "list": "Rainy day" }))["count"], 0);
    sb.ok(&mut c, "videos_lists", json!({ "action": "delete", "list": "Rainy day" }));
    assert!(sb.err(&mut c, "videos_lists", json!({ "action": "show", "list": "Rainy day" })).contains("No such list"));
}
