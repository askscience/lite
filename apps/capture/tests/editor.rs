//! The video editor's tools through the real stdio server, in a private home:
//! real ffmpeg on made-up pictures and tones, services of our own on loopback.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use lite_mcp::client::Client;
use lite_mcp::testing::Sandbox;
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_lite-capture");

/// Speaks tones and hears two words, in OpenAI's audio protocol.
fn service() -> String {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/v1", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            let (mut raw, mut buf) = (Vec::new(), [0u8; 65536]);
            let head = loop {
                let n = c.read(&mut buf).unwrap_or(0);
                raw.extend_from_slice(&buf[..n]);
                let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") else {
                    if n == 0 {
                        break String::new();
                    }
                    continue;
                };
                let head = String::from_utf8_lossy(&raw[..i]).to_string();
                let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length: ").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or(0);
                if n == 0 || raw.len() >= i + 4 + len {
                    break head;
                }
            };
            let reply = if head.contains("/audio/voices") {
                br#"{"voices":["ann","bob"]}"#.to_vec()
            } else if head.contains("/audio/speech") {
                tone(1.0)
            } else {
                br#"{"words":[{"word":"hello","start":0.5,"end":0.9},{"word":"world","start":1.0,"end":1.5}]}"#.to_vec()
            };
            let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", reply.len());
            let _ = c.write_all(&reply);
        }
    });
    url
}

/// A WAV file of a tone.
fn tone(secs: f32) -> Vec<u8> {
    let pcm: Vec<u8> = (0..(24_000.0 * secs) as u32).flat_map(|i| (((i as f32 * 0.08).sin() * 9000.0) as i16).to_le_bytes()).collect();
    let mut f = b"RIFF".to_vec();
    f.extend((36 + pcm.len() as u32).to_le_bytes());
    f.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    f.extend(24_000u32.to_le_bytes());
    f.extend(48_000u32.to_le_bytes());
    f.extend(b"\x02\0\x10\0data");
    f.extend((pcm.len() as u32).to_le_bytes());
    f.extend(pcm);
    f
}

/// Four seconds of moving picture with a tone; false without ffmpeg.
fn film(file: &Path) -> bool {
    let done = Command::new("ffmpeg")
        .args("-hide_banner -loglevel error -y -f lavfi -i testsrc=s=320x180:r=15:d=4 -f lavfi -i sine=f=300:d=4 -c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac -shortest".split(' '))
        .arg(file)
        .status();
    done.is_ok_and(|s| s.success())
}

/// Asks for the project until `f` finds what it waits for.
fn until<T>(sb: &Sandbox, c: &mut Client, id: &str, what: &str, f: impl Fn(&Value) -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let p = sb.ok(c, "capture_project_get", json!({ "project": id }));
        if let Some(t) = f(&p) {
            return t;
        }
        assert!(Instant::now() < end, "{what} never came: {p}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn a_film_from_a_recording_to_the_exported_file() {
    let sb = Sandbox::new("capture-film");
    let dir = sb.home().join("Videos/Screen recordings");
    std::fs::create_dir_all(&dir).unwrap();
    if !film(&dir.join("take.mp4")) {
        return eprintln!("skipped: no ffmpeg");
    }
    let win = sb.listen("lite-capture");
    let mut c = sb.start(BIN);
    assert_eq!(sb.ok(&mut c, "capture_projects", json!({}))["projects"], json!([]));

    let made = sb.ok(&mut c, "capture_project_create", json!({ "title": "Demo", "media": ["take.mp4"] }));
    let id = made["project"].as_str().unwrap().to_string();
    assert_eq!(made["summary"]["canvas"], json!([320, 180, 15]));
    let p = sb.ok(&mut c, "capture_project_get", json!({ "project": id }));
    let clips = p["clips"].as_array().unwrap();
    assert_eq!(clips.len(), 2, "the picture and its sound: {p}");
    let clip = clips.iter().find(|c| c["track"] == "v1").unwrap()["id"].clone();
    let duration = |p: &Value| p["duration"].as_f64().unwrap();
    assert!((duration(&p) - 4.0).abs() < 0.2);

    // One second goes away, on every track.
    let e = sb.ok(&mut c, "capture_edit", json!({ "project": id, "ops": [{ "op": "cut_ranges", "ranges": [[1, 2]] }] }));
    assert!((duration(&e) - 3.0).abs() < 0.2, "{e}");
    // All or nothing.
    sb.err(&mut c, "capture_edit", json!({ "project": id, "ops": [{ "op": "add_marker", "t": 1, "label": "x" }, { "op": "delete_clip", "clip": "none" }] }));
    sb.err(&mut c, "capture_edit", json!({ "project": id, "ops": [{ "op": "set_style_user", "user": "mine" }] }));
    assert_eq!(sb.ok(&mut c, "capture_project_get", json!({ "project": id }))["markers"], json!([]));

    // A proposal shows ghosts until the user decides.
    let ops = json!([{ "op": "add_overlay", "html": "<b>hi</b>", "at": 0, "dur": 1, "name": "Title" }, { "op": "set_clip", "clip": clip, "volume": 0.5 }]);
    let pr = sb.ok(&mut c, "capture_propose", json!({ "project": id, "summary": "A title", "ops": ops }));
    let p = sb.ok(&mut c, "capture_project_get", json!({ "project": id }));
    assert_eq!((&p["overlays"][0]["ghost"], &p["proposals"][0]["summary"]), (&json!(true), &json!("A title")));
    sb.err(&mut c, "capture_proposal", json!({ "project": id, "proposal": "none", "accept": true }));
    sb.ok(&mut c, "capture_proposal", json!({ "project": id, "proposal": pr["proposal"], "accept": true }));
    let p = sb.ok(&mut c, "capture_project_get", json!({ "project": id }));
    assert_eq!((&p["overlays"][0]["ghost"], &p["proposals"]), (&json!(false), &json!([])));

    // Graphics, the style, and back.
    let g = sb.ok(&mut c, "capture_graphic", json!({ "project": id, "html": "<i>low</i>", "at": 1, "dur": 1, "propose": true }));
    sb.ok(&mut c, "capture_proposal", json!({ "project": id, "proposal": g["proposal"], "accept": false }));
    let g = sb.ok(&mut c, "capture_graphic", json!({ "project": id, "html": "<i>low</i>", "at": 1, "dur": 1 }));
    sb.ok(&mut c, "capture_graphic", json!({ "project": id, "id": g["graphic"], "html": "<i>lower</i>", "at": 1, "dur": 1 }));
    sb.err(&mut c, "capture_graphic", json!({ "project": id, "at": 1, "dur": 1 }));
    let s = sb.ok(&mut c, "capture_style", json!({ "project": id, "css": "--accent: #2f6bff;", "guide": "calm" }));
    assert_eq!(s["style"]["guide"], "calm");
    sb.ok(&mut c, "capture_undo", json!({ "project": id }));
    let p = sb.ok(&mut c, "capture_project_get", json!({ "project": id }));
    assert_eq!((p["overlays"].as_array().unwrap().len(), &p["style"]["guide"]), (2, &json!("")));

    // Nobody listens or speaks until the user chose who.
    // The user's choice of nobody is respected (with no file the desktop's voice serves).
    let speech = sb.data_dir("capture").join("speech.json");
    std::fs::create_dir_all(speech.parent().unwrap()).unwrap();
    std::fs::write(&speech, "{}").unwrap();
    assert!(sb.err(&mut c, "capture_transcribe", json!({ "project": id })).contains("chosen"));
    assert!(sb.err(&mut c, "capture_voice", json!({ "project": id, "lines": ["one"] })).contains("chosen"));
    let one = json!({ "id": "server", "url": service() });
    std::fs::create_dir_all(sb.data_dir("capture")).unwrap();
    std::fs::write(sb.data_dir("capture").join("speech.json"), json!({ "transcribe": one, "speak": one }).to_string()).unwrap();
    sb.ok(&mut c, "capture_transcribe", json!({ "project": id, "lang": "en" }));
    let said = until(&sb, &mut c, &id, "the transcript", |p| p["media"][0]["transcript"][0][3].as_str().map(String::from));
    assert_eq!(said, "hello world");

    assert_eq!(sb.ok(&mut c, "capture_voices", json!({}))["voices"], json!(["ann", "bob"]));
    let v = sb.ok(&mut c, "capture_voice", json!({ "project": id, "at": 0.5, "captions": true, "lines": [{ "speaker": "A", "text": "One.", "pause": 0.5 }, { "speaker": "B", "text": "Two." }] }));
    assert_eq!((&v["lines"][0]["voice"], &v["lines"][1]["voice"], &v["at"]), (&json!("ann"), &json!("bob"), &json!(0.5)));
    assert!((v["lines"][1]["at"].as_f64().unwrap() - 2.0).abs() < 0.1, "{v}");
    assert_eq!(sb.ok(&mut c, "capture_project_get", json!({ "project": id }))["captions"], 2);

    // The export goes on in a process of its own: this server may end.
    let ops: Vec<Value> = sb.ok(&mut c, "capture_project_get", json!({ "project": id }))["overlays"].as_array().unwrap().iter().map(|o| json!({ "op": "delete_overlay", "id": o["id"] })).collect();
    sb.ok(&mut c, "capture_edit", json!({ "project": id, "ops": ops }));
    sb.ok(&mut c, "capture_export", json!({ "project": id, "preset": "gif" }));
    drop(c);
    let mut c = sb.start(BIN);
    let file = until(&sb, &mut c, &id, "the exported file", |p| {
        assert_ne!(p["export"]["state"], "failed", "{p}");
        (p["export"]["state"] == "done").then(|| p["export"]["output"].as_str().unwrap().to_string())
    });
    assert!(file.ends_with(".gif") && Path::new(&file).starts_with(dir.join("Exports")), "{file}");
    assert!(std::fs::read(&file).unwrap().starts_with(b"GIF8"));

    let msgs = win.messages();
    assert!(msgs.iter().filter(|m| **m == format!("project {id}")).count() > 5, "{msgs:?}");
}
