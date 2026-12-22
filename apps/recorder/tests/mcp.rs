//! `lite-recorder --mcp` through its real stdio server, in a private home
//! (no microphone and no speech model: nothing is recorded or transcribed).

use lite_mcp::testing::{Sandbox, TIMEOUT};
use lite_recorder_core::{flac, ops, MIGRATIONS};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-recorder");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("recorder");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-recorder");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    names.sort();
    assert_eq!(
        names,
        ["recorder_delete", "recorder_export", "recorder_get", "recorder_list", "recorder_record", "recorder_rename", "recorder_search", "recorder_settings", "recorder_transcribe", "recorder_trim"]
    );
    assert!(tools.iter().find(|t| t.name == "recorder_delete").unwrap().destructive());
    assert!(tools.iter().find(|t| t.name == "recorder_list").unwrap().read_only());
}

#[test]
fn tools_end_to_end() {
    let sb = Sandbox::new("recorder-e2e");
    let data = sb.data_dir("recorder");
    std::fs::create_dir_all(&data).unwrap();
    // A finished memo, the way the window leaves one: 3 s of a tone.
    let db = lite_compat::Db::open_file(&data.join("recorder.db")).unwrap();
    db.migrate(MIGRATIONS).unwrap();
    let rec = ops::start(&db, &sb.home(), "local", Some("Shopping list"), "audio/flac").unwrap();
    let pcm: Vec<i16> = (0..24_000 * 3).map(|i| ((i as f32 * 0.05).sin() * 8000.0) as i16).collect();
    flac::write_file(std::path::Path::new(&rec.path), 24_000, &pcm).unwrap();
    ops::finish(&db, "local", &rec.id, 3.0, None).unwrap();
    drop(db);

    let win = sb.listen("lite-recorder");
    let mut c = sb.start(BIN);
    let listed = sb.ok(&mut c, "recorder_list", json!({ "day": "today" }));
    assert_eq!(listed["count"], 1);
    assert_eq!(listed["recordings"][0]["id"], rec.id.as_str());
    assert_eq!(listed["recordings"][0]["duration"], "0:03");
    sb.err(&mut c, "recorder_list", json!({ "day": "someday" }));

    let got = sb.ok(&mut c, "recorder_get", json!({ "id": "latest" }));
    assert_eq!(got["title"], "Shopping list");
    assert_eq!(got["path"], "Recordings/Shopping list.flac");

    let renamed = sb.ok(&mut c, "recorder_rename", json!({ "id": "Shopping list", "title": "Groceries", "tags": ["home"] }));
    assert_eq!(renamed["title"], "Groceries");
    assert_eq!(renamed["tags"], json!(["home"]));
    assert!(sb.home().join("Recordings/Groceries.flac").is_file());

    let trimmed = sb.ok(&mut c, "recorder_trim", json!({ "id": rec.id, "start": 0.5, "end": 2.5 }));
    assert_eq!(trimmed["duration"], "0:02");
    sb.err(&mut c, "recorder_trim", json!({ "id": rec.id, "start": 2.0, "end": 1.0 }));

    let wav = sb.ok(&mut c, "recorder_export", json!({ "id": rec.id, "format": "wav" }));
    assert_eq!(wav["format"], "wav");
    assert!(sb.home().join(wav["path"].as_str().unwrap()).is_file());
    sb.err(&mut c, "recorder_export", json!({ "id": rec.id, "format": "exe" }));

    let s = sb.ok(&mut c, "recorder_settings", json!({ "auto_transcribe": false }));
    assert_eq!(s["changed"], true);
    assert_eq!(s["folder"], "Recordings");

    let armed = sb.ok(&mut c, "recorder_record", json!({ "title": "Call  notes" }));
    assert_eq!(armed["pending"], true);

    let del = sb.ok(&mut c, "recorder_delete", json!({ "id": rec.id }));
    assert!(del.is_object(), "{del}");
    assert_eq!(sb.ok(&mut c, "recorder_list", json!({}))["count"], 0);

    let msgs = win.messages();
    assert!(msgs.iter().any(|m| m == "refresh"), "{msgs:?}");
    assert!(msgs.iter().any(|m| m == "arm Call notes"), "{msgs:?}");
}
