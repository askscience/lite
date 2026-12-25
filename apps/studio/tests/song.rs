//! The process that writes an AI song, whole, against a fake YuE2 server on
//! the loopback: no service is ever called. A private home, no sound, no
//! window (so the song goes right into the saved project).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lite_mcp::testing::Sandbox;
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_lite-studio");
const KEY: &str = "sk-not-to-be-seen";

struct Fake {
    url: String,
    seen: Arc<Mutex<Vec<String>>>,
    /// The song is ready.
    ready: Arc<AtomicBool>,
}

fn wav() -> Vec<u8> {
    let n = 44_100u32 * 2 * 4;
    let mut w = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
    w.extend_from_slice(&44_100u32.to_le_bytes());
    w.extend_from_slice(&176_400u32.to_le_bytes());
    w.extend_from_slice(&[4, 0, 16, 0]);
    w.extend_from_slice(b"data");
    w.extend_from_slice(&n.to_le_bytes());
    for i in 0..n / 4 {
        let s = ((i as f32 * 0.05).sin() * 9000.0) as i16;
        w.extend_from_slice(&s.to_le_bytes());
        w.extend_from_slice(&s.to_le_bytes());
    }
    w
}

/// The whole request: closing with a part of it unread resets the connection, and the
/// answer is lost with it.
fn request(c: &mut std::net::TcpStream) -> String {
    let (mut raw, mut part) = (Vec::new(), [0u8; 4096]);
    loop {
        let text = String::from_utf8_lossy(&raw);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let long = head.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case("content-length"));
            if body.len() >= long.and_then(|(_, v)| v.trim().parse().ok()).unwrap_or(0) {
                return text.into_owned();
            }
        }
        match c.read(&mut part) {
            Ok(n) if n > 0 => raw.extend_from_slice(&part[..n]),
            _ => return String::from_utf8_lossy(&raw).into_owned(),
        }
    }
}

fn fake() -> Fake {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let (seen, ready) = (Arc::new(Mutex::new(Vec::new())), Arc::new(AtomicBool::new(false)));
    let (s, r) = (seen.clone(), ready.clone());
    std::thread::spawn(move || {
        for mut c in l.incoming().flatten() {
            let (s, r) = (s.clone(), r.clone());
            // Each on its own: a connection that says nothing holds up no other.
            std::thread::spawn(move || {
                let head = request(&mut c);
                let line = head.lines().next().unwrap_or("").to_string();
                assert!(head.contains(&format!("Authorization: Bearer {KEY}")), "{line}");
                s.lock().unwrap().push(line.clone());
                let body = if line.contains("result=1") {
                    wav()
                } else if line.starts_with("POST /yue2/synth") {
                    br#"{"id":"5"}"#.to_vec()
                } else if r.load(Ordering::SeqCst) {
                    br#"{"status":"done"}"#.to_vec()
                } else {
                    br#"{"status":"running"}"#.to_vec()
                };
                let mut answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()).into_bytes();
                answer.extend_from_slice(&body);
                let _ = c.write_all(&answer);
            });
        }
    });
    Fake { url, seen, ready }
}

fn run(sb: &Sandbox, args: &[&str]) -> Command {
    let h = sb.home();
    let mut c = sb.command(BIN);
    c.args(args).env("PATH", h.join("bin")).env("LITE_AI_CONFIG", h.join("ai.json")).env("LITE_AUDIO", "null").stdin(Stdio::null());
    c
}

fn setup(name: &str, url: &str) -> (Sandbox, String) {
    let sb = Sandbox::new(name);
    let h = sb.home();
    std::fs::create_dir_all(h.join("bin")).unwrap();
    std::fs::create_dir_all(sb.data_dir("studio").join("songs")).unwrap();
    std::fs::write(h.join("bin/notify-send"), "#!/bin/sh\necho \"$*\" >> \"$HOME/notified\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(h.join("bin/notify-send"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(h.join("ai.json"), json!({"music":{"active":"p","profiles":[{"id":"p","name":"Mine","kind":"server","url":url,"api_key":KEY}]}}).to_string()).unwrap();
    let mut c = sb.start(BIN);
    let made = sb.ok(&mut c, "studio_arrangement_save", json!({ "title": "Night", "bpm": 100, "tracks": [], "clips": [] }));
    let id = made["id"].as_str().unwrap().to_string();
    (sb, id)
}

fn job(sb: &Sandbox, arrangement: &str, more: Value) -> std::path::PathBuf {
    let mut j = json!({"id":"j1","state":"queued","profile":"p","who":"YuE2 server","arrangement":arrangement,"request":{"title":"Blue","style":"slow blues","lyrics":"[Verse]\nla","seconds":30}});
    for (k, v) in more.as_object().unwrap() {
        j[k] = v.clone();
    }
    let p = sb.data_dir("studio").join("songs/j1.json");
    std::fs::write(&p, j.to_string()).unwrap();
    p
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(40);
    while !f() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits for the service's ticket in the job's file; else says how far it got.
fn ticket(file: &std::path::Path, f: &Fake) {
    let end = Instant::now() + Duration::from_secs(40);
    loop {
        let text = std::fs::read_to_string(file).unwrap();
        if text.contains("\"ticket\": {") {
            return;
        }
        assert!(Instant::now() < end, "no ticket; the server heard {:?}; the job: {text}", f.seen.lock().unwrap());
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn done(mut p: Child) -> i32 {
    until("the process ends", || p.try_wait().unwrap().is_some());
    p.wait().unwrap().code().unwrap_or(-1)
}

#[test]
fn a_song_is_written_with_the_window_closed() {
    let f = fake();
    let (d, id) = setup("song-closed", &f.url);
    let file = job(&d, &id, json!({}));
    let p = run(&d, &["--song-job", "j1"]).spawn().unwrap();
    ticket(&file, &f);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(!text.contains(KEY));
    // Started twice, it is still written once.
    assert_eq!(done(run(&d, &["--song-job", "j1"]).spawn().unwrap()), 0);
    f.ready.store(true, Ordering::SeqCst);
    assert_eq!(done(p), 0);
    assert!(!file.exists(), "on its track: nothing is left to do");
    let a = d.ok(&mut d.start(BIN), "studio_arrangement_get", json!({ "id": id })).to_string();
    for s in ["Music/Generated/blue.wav", "slow blues", "YuE2 server"] {
        assert!(a.contains(s), "{s}: {a}");
    }
    assert!(d.home().join("Music/Generated/blue.wav").is_file());
    assert!(std::fs::read_to_string(d.home().join("notified")).unwrap().contains("Blue"));
    assert_eq!(f.seen.lock().unwrap().iter().filter(|l| l.contains("/yue2/synth")).count(), 1);
}

#[test]
fn a_job_with_a_ticket_goes_on_and_a_lost_project_keeps_the_song() {
    let f = fake();
    f.ready.store(true, Ordering::SeqCst);
    let (d, _) = setup("song-ticket", &f.url);
    let file = job(&d, "gone", json!({"ticket":{"id":"5","queue":""}}));
    assert_eq!(done(run(&d, &["--song-job", "j1"]).spawn().unwrap()), 0);
    assert!(!f.seen.lock().unwrap().iter().any(|l| l.contains("/yue2/synth")), "it is not asked, nor paid, twice");
    let j: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!((j["state"].as_str(), j["path"].as_str(), j["seconds"].as_f64()), (Some("done"), Some("Music/Generated/blue.wav"), Some(2.0)));
}

#[test]
fn a_stop_reaches_the_server() {
    let f = fake();
    let (d, id) = setup("song-stop", &f.url);
    let file = job(&d, &id, json!({}));
    let p = run(&d, &["--song-job", "j1"]).spawn().unwrap();
    ticket(&file, &f);
    // SAFETY: a signal to the child started above.
    unsafe { libc::kill(p.id() as i32, libc::SIGTERM) };
    assert_eq!(done(p), 0);
    assert!(f.seen.lock().unwrap().iter().any(|l| l.contains("cancel=1")));
    assert!(!file.exists() && !d.home().join("Music").exists());
}
