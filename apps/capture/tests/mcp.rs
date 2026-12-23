//! `lite-capture --mcp` through its real stdio server, in a private home
//! (no screen: nothing is ever recorded here).

use lite_mcp::testing::{Sandbox, TIMEOUT};
use serde_json::json;

const BIN: &str = env!("CARGO_BIN_EXE_lite-capture");

#[test]
fn lists_liteauras_tools() {
    let sb = Sandbox::new("capture");
    let mut c = sb.start(BIN);
    assert_eq!(c.server_info()["name"], "lite-capture");
    let tools = c.list_tools(TIMEOUT).unwrap();
    let mut names: Vec<&str> = tools.iter().map(|t| t.name.as_str()).collect();
    names.sort();
    #[rustfmt::skip]
    let liteaura = [
        "capture_edit", "capture_export", "capture_graphic", "capture_import", "capture_live_start", "capture_marker", "capture_project_create", "capture_project_get", "capture_projects",
        "capture_proposal", "capture_propose", "capture_record_start", "capture_recordings", "capture_status", "capture_stop", "capture_style", "capture_transcribe", "capture_undo",
        "capture_voice", "capture_voices",
    ];
    assert_eq!(names, liteaura);
    assert!(tools.iter().find(|t| t.name == "capture_status").unwrap().read_only());
    assert!(tools.iter().find(|t| t.name == "capture_recordings").unwrap().read_only());
}

#[test]
fn tools_end_to_end() {
    let sb = Sandbox::new("capture-e2e");
    // A finished recording, the way the engine leaves one.
    let dir = sb.home().join("Videos/Screen recordings");
    std::fs::create_dir_all(&dir).unwrap();
    let video = dir.join("Screen recording 2026-12-21 10.00.00.mp4");
    std::fs::write(&video, vec![0u8; 2048]).unwrap();
    let meta = json!({ "duration_us": 12_500_000u64, "window": "Firefox", "markers": [{ "t_us": 1, "label": "intro" }] });
    std::fs::write(dir.join(".Screen recording 2026-12-21 10.00.00.mp4.capture.json"), meta.to_string()).unwrap();

    let win = sb.listen("lite-capture");
    let mut c = sb.start(BIN);
    let st = sb.ok(&mut c, "capture_status", json!({}));
    assert_eq!(st["recording"], false);
    sb.err(&mut c, "capture_stop", json!({}));
    sb.err(&mut c, "capture_marker", json!({ "label": "x" }));

    let list = sb.ok(&mut c, "capture_recordings", json!({ "limit": 5 }));
    let recs = list["recordings"].as_array().unwrap();
    assert_eq!(recs.len(), 1);
    assert_eq!(recs[0]["id"], "Screen recording 2026-12-21 10.00.00.mp4");
    assert_eq!(recs[0]["duration_s"], 12.5);
    assert_eq!(recs[0]["markers"], 1);

    let ask = sb.ok(&mut c, "capture_record_start", json!({ "source": "window", "window": "Text Editor", "mic": true }));
    assert_eq!(ask["pending"], true);
    assert_eq!(ask["request"]["source"], "window");

    // Going live needs a destination of the user's; its key stays out of every answer.
    assert!(sb.err(&mut c, "capture_live_start", json!({})).to_string().contains("no live destinations"));
    let data = sb.data_dir("capture");
    std::fs::create_dir_all(&data).unwrap();
    let one = |id: &str, platform: &str, name: &str, on: bool| json!({ "id": id, "platform": platform, "name": name, "server": "rtmp://127.0.0.1:1/live", "on": on, "key": "sealed-key", "hint": "" });
    std::fs::write(data.join("destinations.json"), json!([one("a1", "twitch", "My channel", true), one("b2", "custom", "Club", false)]).to_string()).unwrap();
    sb.err(&mut c, "capture_live_start", json!({ "destinations": ["youtube"] }));
    let live = sb.ok(&mut c, "capture_live_start", json!({ "destinations": ["club"], "record": true }));
    assert_eq!((&live["pending"], &live["request"]["live"][0]["name"]), (&json!(true), &json!("Club")));
    assert!(!live.to_string().contains("sealed-key"));
    sb.ok(&mut c, "capture_live_start", json!({}));

    // A recording in progress, as the window's live file says (this
    // process stands in for the window).
    let live = sb.runtime_dir().join("lite/capture.live");
    std::fs::create_dir_all(live.parent().unwrap()).unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
    let v = json!({ "state": "recording", "elapsed_us": 3_000_000u64, "at_ms": now - 2000, "width": 1024, "height": 600, "fps": 15, "encoder": "CPU (x264)", "markers": 0, "pid": std::process::id() });
    std::fs::write(&live, v.to_string()).unwrap();
    let st = sb.ok(&mut c, "capture_status", json!({}));
    assert_eq!(st["state"], "recording");
    let secs = st["elapsed_s"].as_f64().unwrap();
    assert!((4.9..6.0).contains(&secs), "{secs}");
    sb.err(&mut c, "capture_record_start", json!({}));
    assert_eq!(sb.ok(&mut c, "capture_marker", json!({ "label": "demo" }))["label"], "demo");
    assert_eq!(sb.ok(&mut c, "capture_stop", json!({}))["stopping"], true);

    let msgs = win.messages();
    assert!(msgs.iter().any(|m| m == "ask window mic=1 window=Text\u{1f}Editor"), "{msgs:?}");
    assert!(msgs.iter().any(|m| m == "ask screen live=b2 record=1") && msgs.iter().any(|m| m == "ask screen live=a1 record=0"), "{msgs:?}");
    assert!(msgs.iter().any(|m| m == "marker demo"), "{msgs:?}");
    assert!(msgs.iter().any(|m| m == "stop"), "{msgs:?}");
}
