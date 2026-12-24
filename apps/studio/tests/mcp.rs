//! `lite-studio --mcp` through its real stdio server, in a private home.
//! Nothing is played: the tools only render to memory and to files.

use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-studio");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("studio");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-studio");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    names.sort();
    assert_eq!(names, ["studio_analyze", "studio_arrangement_delete", "studio_arrangement_edit", "studio_arrangement_get", "studio_arrangement_list", "studio_arrangement_save", "studio_audio_info", "studio_catalog", "studio_create", "studio_delete", "studio_export", "studio_get", "studio_import_audio", "studio_list", "studio_mix_analyze", "studio_preset_delete", "studio_preset_list", "studio_preset_save", "studio_render", "studio_update"]);
}

#[test]
fn patterns_and_presets() {
    let sb = Sandbox::new("studio-patterns");
    let win = sb.listen("lite-studio");
    let mut c = sb.start(BIN);
    let cat = sb.ok(&mut c, "studio_catalog", json!({}));
    assert!(cat.to_string().contains("synthme"));
    let beat = json!({ "title": "Beat", "bpm": 120, "steps": 16, "voices": [{ "kind": "kick", "rhythm": "e4,0" }] });
    let made = sb.ok(&mut c, "studio_create", beat.clone());
    let id = made["track_id"].as_str().unwrap().to_string();
    assert!(made["duration_ms"].as_f64().unwrap() >= 2000.0, "{made}");
    assert!(made["peak"].as_f64().unwrap() > 0.1, "{made}");
    assert_eq!(sb.ok(&mut c, "studio_list", json!({}))["count"], 1);
    // By title too.
    assert_eq!(sb.ok(&mut c, "studio_get", json!({ "track_id": "Beat" }))["track_id"], id.as_str());
    let up = sb.ok(&mut c, "studio_update", json!({ "track_id": id, "title": "Beat", "bpm": 90, "voices": [{ "kind": "hat" }] }));
    assert_eq!(up["has_audio"], false);
    let r = sb.ok(&mut c, "studio_render", json!({ "track_id": id }));
    assert!(r["duration_ms"].as_f64().unwrap() > 2600.0, "a bar at 90: {r}");
    let m = sb.ok(&mut c, "studio_analyze", beat);
    assert!(m["lufs"].is_number() && m["bands"].as_array().is_some_and(|b| b.len() == 5), "{m}");
    sb.err(&mut c, "studio_analyze", json!({ "voices": [{ "kind": "theremin" }] }));
    let p = sb.ok(&mut c, "studio_preset_save", json!({ "name": "Soft", "kind": "pad", "params": { "level": 0.4 } }));
    assert_eq!(sb.ok(&mut c, "studio_preset_list", json!({}))["count"], 1);
    sb.ok(&mut c, "studio_preset_delete", json!({ "id": p["id"] }));
    sb.err(&mut c, "studio_preset_delete", json!({ "id": p["id"] }));
    sb.err(&mut c, "studio_delete", json!({ "track_id": id }));
    sb.ok(&mut c, "studio_delete", json!({ "track_id": id, "confirm": true }));
    assert_eq!(sb.ok(&mut c, "studio_list", json!({}))["count"], 0);
    let msgs = win.messages();
    assert!(msgs.iter().any(|m| *m == format!("track {id}")), "{msgs:?}");
}

#[test]
fn a_song_from_nothing_to_a_wav() {
    let sb = Sandbox::new("studio-song");
    let win = sb.listen("lite-studio");
    let mut c = sb.start(BIN);
    sb.err(&mut c, "studio_export", json!({}));
    let made = sb.ok(&mut c, "studio_arrangement_save", json!({ "title": "Song", "bpm": 120, "length_beats": 4, "tracks": [], "clips": [] }));
    let id = made["id"].as_str().unwrap().to_string();
    let s = sb.ok(&mut c, "studio_arrangement_edit", json!({ "arrangement_id": "Song", "ops": [
        { "op": "add_track", "id": "d", "name": "Drums" },
        { "op": "add_track", "name": "Extra" },
        { "op": "add_clip", "track": "drums", "start": 0, "pattern": { "steps": 16, "voices": [{ "kind": "kick", "rhythm": "e4,0" }] } },
        { "op": "add_clip", "track": "d", "start": 9, "pattern": { "voices": [{ "kind": "hat" }] } },
        { "op": "update_track", "track": "d", "level": 0.5 },
        { "op": "set_automation", "track": "d", "param": "track.pan", "points": [{ "beat": 0, "value": -1 }] },
        { "op": "remove_clip", "index": 1 },
        { "op": "remove_track", "track": "Extra" },
        { "op": "set", "fx": { "ceiling": -3.0 } },
    ] }));
    assert_eq!(s["tracks"].as_array().unwrap().len(), 1, "{s}");
    assert_eq!(s["clips"].as_array().unwrap().len(), 1, "{s}");
    // A clip given no content plays its track's own instrument.
    let added = sb.ok(&mut c, "studio_arrangement_edit", json!({ "ops": [{ "op": "add_clip", "track": "d", "start": 8 }] }));
    assert_eq!(added["clips"].as_array().unwrap().len(), 2, "{added}");
    let got = sb.ok(&mut c, "studio_arrangement_get", json!({ "id": id }));
    let clips = got["clips"].as_array().or_else(|| got["arrangement"]["clips"].as_array()).unwrap();
    assert_eq!(clips[1]["pattern"]["voices"][0]["kind"], clips[0]["pattern"]["voices"][0]["kind"], "{got}");
    sb.ok(&mut c, "studio_arrangement_edit", json!({ "ops": [{ "op": "remove_clip", "index": 1 }] }));
    assert_eq!(s["tracks"][0]["level"], 0.5);
    let full = sb.ok(&mut c, "studio_arrangement_get", json!({ "id": id }));
    assert_eq!(full["tracks"][0]["automation"]["lanes"][0]["param"], "track.pan");
    // One wrong step and nothing is saved.
    sb.err(&mut c, "studio_arrangement_edit", json!({ "ops": [{ "op": "set", "bpm": 60 }, { "op": "explode" }] }));
    assert_eq!(sb.ok(&mut c, "studio_arrangement_get", json!({ "id": id }))["bpm"], 120.0);

    let mix = sb.ok(&mut c, "studio_mix_analyze", json!({}));
    assert_eq!(mix["id"], id.as_str());
    let out = sb.ok(&mut c, "studio_export", json!({ "name": "My song", "bits": 24 }));
    let path = out["path"].as_str().unwrap().to_string();
    assert!(path.starts_with("Music/Studio/"), "{path}");
    assert!(sb.home().join(&path).is_file());
    let info = sb.ok(&mut c, "studio_audio_info", json!({ "path": path }));
    assert!(info["duration"].as_f64().unwrap() >= 2.0, "{info}");
    assert_eq!(sb.ok(&mut c, "studio_audio_info", json!({}))["files"].as_array().unwrap().len(), 1);
    sb.err(&mut c, "studio_audio_info", json!({ "path": "../../etc/passwd" }));

    let i = sb.ok(&mut c, "studio_import_audio", json!({ "path": path, "create": true, "track_name": "Vox" }));
    assert_ne!(i["id"], id.as_str());
    assert_eq!(sb.ok(&mut c, "studio_arrangement_list", json!({}))["count"], 2);
    sb.err(&mut c, "studio_arrangement_delete", json!({ "id": id }));
    sb.ok(&mut c, "studio_arrangement_delete", json!({ "id": id, "confirm": true }));
    let msgs = win.messages();
    assert!(msgs.iter().any(|m| *m == format!("changed {id}")), "{msgs:?}");
}
