//! Recorded length against a clock: start and stop sessions on a static and a
//! moving screen, whole screen and region, and compare the file's length (the
//! sidecar and ffprobe) with the wall time between the first recorded frame
//! and `stop`, also paused, and with sound when `PULSE_SERVER` names a private
//! sound server (never the user's). Needs a compositor and ffmpeg: runs only with
//! `LITE_UI_WAYLAND_TESTS=1` inside a private headless sway
//! (`scripts/sway-headless.sh`), never in the live session.

use lite_capture_core::encoder::{self, Backend};
use lite_capture_core::session::{Plan, Session, SourceKind, State};
use lite_capture_core::Rect;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn enabled() -> bool {
    let on = std::env::var("LITE_UI_WAYLAND_TESTS").as_deref() == Ok("1");
    if !on {
        eprintln!("skipped: set LITE_UI_WAYLAND_TESTS=1 in a headless sway");
    }
    on
}

fn plan(dir: &Path, rect: Option<Rect>, backend: Backend) -> Plan {
    plan_with(dir, rect, backend, false)
}

fn plan_with(dir: &Path, rect: Option<Rect>, backend: Backend, sound: bool) -> Plan {
    Plan {
        source: if rect.is_some() { SourceKind::Region } else { SourceKind::Screen },
        rect,
        window_title: None,
        fps: 30,
        half: None,
        cursor: false,
        audio: if sound { vec![lite_capture_core::devices::microphone()] } else { Vec::new() },
        audio_names: if sound { vec!["mic"] } else { Vec::new() },
        camera: None,
        record_dir: Some(dir.to_path_buf()),
        live: Vec::new(),
        live_kbps: 0,
        quality: 23,
        backend,
        ffmpeg: PathBuf::from("ffmpeg"),
    }
}

fn ffprobe_duration(p: &Path) -> f64 {
    let o = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(p)
        .output()
        .expect("ffprobe");
    String::from_utf8_lossy(&o.stdout).trim().parse().unwrap_or(-1.0)
}

/// Repaints the whole output every 40 ms (sway's background colour) while on.
fn mover(on: Arc<AtomicBool>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let mut i = 0u32;
        while on.load(Ordering::Relaxed) {
            let c = format!("#{:02x}{:02x}40", (i * 37) % 256, (i * 11) % 256);
            let _ = std::process::Command::new("swaymsg").args(["output", "*", "bg", &c, "solid_color"]).output();
            i += 1;
            std::thread::sleep(Duration::from_millis(40));
        }
    })
}

/// One recording of `secs`; returns (wall, sidecar, file, stop latency) in seconds.
fn record(dir: &Path, rect: Option<Rect>, backend: Backend, secs: f64) -> (f64, f64, f64, f64) {
    record_with(dir, rect, backend, secs, false)
}

fn record_with(dir: &Path, rect: Option<Rect>, backend: Backend, secs: f64, sound: bool) -> (f64, f64, f64, f64) {
    let s = Session::start(plan_with(dir, rect, backend, sound), || {}, |_| {}).expect("start");
    // The clock starts with the first frame (the state turns Recording).
    let t0 = Instant::now();
    while s.status().state == State::Starting {
        assert!(t0.elapsed() < Duration::from_secs(10), "never started");
        std::thread::sleep(Duration::from_millis(2));
    }
    let start = Instant::now();
    std::thread::sleep(Duration::from_secs_f64(secs));
    let wall = start.elapsed().as_secs_f64();
    s.stop();
    let stopped = Instant::now();
    let mut s = s;
    s.join();
    let latency = stopped.elapsed().as_secs_f64();
    let st = s.status();
    assert_eq!(st.state, State::Done, "{:?}", st.error);
    let out = st.output.expect("a file");
    let side: serde_json::Value = serde_json::from_slice(&std::fs::read(lite_capture_core::library::sidecar(&out)).unwrap()).unwrap();
    let rec = side["duration_us"].as_u64().unwrap() as f64 / 1e6;
    let file = ffprobe_duration(&out);
    if std::env::var_os("LITE_CAPTURE_KEEP").is_some() {
        eprintln!("kept {}", out.display());
    } else {
        let _ = lite_capture_core::library::delete(&out);
    }
    (wall, rec, file, latency)
}

/// Recorded 1 s, paused 1 s, recorded 1 s: (wall recorded, sidecar, file, sound in the file).
fn record_paused(dir: &Path, backend: Backend, sound: bool) -> (f64, f64, f64, f64) {
    let s = Session::start(plan_with(dir, None, backend, sound), || {}, |_| {}).expect("start");
    while s.status().state == State::Starting {
        std::thread::sleep(Duration::from_millis(2));
    }
    let t = Instant::now();
    std::thread::sleep(Duration::from_secs(1));
    let mut wall = t.elapsed().as_secs_f64();
    s.set_paused(true);
    std::thread::sleep(Duration::from_secs(1));
    s.set_paused(false);
    while s.status().state != State::Recording {
        std::thread::sleep(Duration::from_millis(2));
    }
    let t = Instant::now();
    std::thread::sleep(Duration::from_secs(1));
    wall += t.elapsed().as_secs_f64();
    s.stop();
    let mut s = s;
    s.join();
    let st = s.status();
    assert_eq!(st.state, State::Done, "{:?}", st.error);
    let out = st.output.expect("a file");
    let side: serde_json::Value = serde_json::from_slice(&std::fs::read(lite_capture_core::library::sidecar(&out)).unwrap()).unwrap();
    let rec = side["duration_us"].as_u64().unwrap() as f64 / 1e6;
    let file = ffprobe_duration(&out);
    let o = std::process::Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a:0", "-show_entries", "stream=duration", "-of", "csv=p=0"])
        .arg(&out)
        .output()
        .unwrap();
    let sound = String::from_utf8_lossy(&o.stdout).trim().parse().unwrap_or(0.0);
    if std::env::var_os("LITE_CAPTURE_KEEP").is_some() {
        eprintln!("kept {}", out.display());
    } else {
        let _ = lite_capture_core::library::delete(&out);
    }
    (wall, rec, file, sound)
}

fn check(name: &str, r: (f64, f64, f64, f64)) {
    let (wall, rec, file, latency) = r;
    eprintln!("{name}: wall {wall:.3} s, recorded {rec:.3} s, file {file:.3} s, stop took {latency:.3} s");
    assert!((rec - wall).abs() < 0.25, "{name}: recorded {rec:.3} s for {wall:.3} s");
    assert!((file - rec).abs() < 0.25, "{name}: the file holds {file:.3} s of {rec:.3} s");
}

fn backends() -> Vec<(&'static str, Backend)> {
    let mut v = vec![("x264", Backend::X264 { preset: "superfast".into() })];
    if let Some(n) = encoder::probe_vaapi(Path::new("ffmpeg")).first() {
        v.push(("vaapi", Backend::Vaapi { device: n.path.clone() }));
    }
    v
}

#[test]
fn length_matches_the_clock() {
    if !enabled() {
        return;
    }
    let dir = std::env::temp_dir().join(format!("lite-capture-clock-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let region = Some(Rect::new(100, 100, 400, 300));
    for (bname, b) in backends() {
        for (aname, rect) in [("screen", None), ("region", region)] {
            // A static screen: one frame, then nothing until stop.
            for secs in [0.3, 1.0, 4.0] {
                check(&format!("{bname} {aname} static {secs} s"), record(&dir, rect, b.clone(), secs));
            }
            // A moving screen.
            let on = Arc::new(AtomicBool::new(true));
            let m = mover(on.clone());
            for secs in [0.3, 2.0] {
                check(&format!("{bname} {aname} moving {secs} s"), record(&dir, rect, b.clone(), secs));
            }
            if rect.is_none() {
                let (wall, rec, file, _) = record_paused(&dir, b.clone(), false);
                check(&format!("{bname} paused"), (wall, rec, file, 0.0));
            }
            on.store(false, Ordering::Relaxed);
            m.join().unwrap();
        }
    }
    // With sound (only against a private sound server: PULSE_SERVER set by
    // the test's caller), the file still ends with the recorded time.
    if std::env::var_os("PULSE_SERVER").is_some() {
        for (bname, b) in backends() {
            let (wall, rec, file, sound) = record_paused(&dir, b.clone(), true);
            eprintln!("{bname} paused with sound: wall {wall:.3} s, recorded {rec:.3} s, file {file:.3} s, sound {sound:.3} s");
            assert!((rec - wall).abs() < 0.25 && (file - rec).abs() < 0.25, "{bname} paused: {wall} {rec} {file}");
            // Each segment's sound starts once ffmpeg runs (a few tenths in).
            assert!(sound > rec - 1.0, "{bname} paused: only {sound:.3} s of sound in {rec:.3} s");
            for secs in [1.0, 3.0] {
                check(&format!("{bname} screen sound {secs} s"), record_with(&dir, None, b.clone(), secs, true));
            }
        }
    }
    if std::env::var_os("LITE_CAPTURE_KEEP").is_none() {
        let _ = std::fs::remove_dir_all(&dir);
    }
}
