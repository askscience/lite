//! A stream against a real receiver: ffmpeg listening on 127.0.0.1, never a
//! platform. The receiver goes away and comes back once.

use lite_capture_core::encoder::{AudioIn, Backend, Encoder, Live, Settings};
use lite_capture_core::live::{LinkState, Relay};
use lite_capture_core::rtmp::Address;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

fn receiver(port: u16, out: &Path) -> Option<Child> {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y", "-listen", "1", "-i", &format!("rtmp://127.0.0.1:{port}/live/test-key"), "-c", "copy"])
        .arg(out)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

fn until(what: &str, f: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(25);
    while !f() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Frames, and the kinds of the streams.
fn frames(p: &Path) -> (u32, String) {
    let o = Command::new("ffprobe").args(["-v", "error", "-count_packets", "-show_entries", "stream=codec_name,nb_read_packets", "-of", "csv=p=0"]).arg(p).output().expect("ffprobe");
    let t = String::from_utf8_lossy(&o.stdout).into_owned();
    let n = t.lines().find(|l| l.starts_with("h264")).and_then(|l| l.split(',').nth(1)?.parse().ok()).unwrap_or(0);
    (n, t.lines().filter_map(|l| l.split(',').next()).collect::<Vec<_>>().join(" "))
}

fn can_encode() -> bool {
    let encoders = Command::new("ffmpeg").args(["-hide_banner", "-encoders"]).output();
    encoders.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).contains("libx264"))
}

/// The real command line, with no sound, with one and with two that are mixed:
/// the stream always has one sound, the file each on its own.
#[test]
fn a_stream_has_one_sound_whatever_is_recorded() {
    if !can_encode() {
        return eprintln!("skipped: no ffmpeg with libx264");
    }
    let dir = std::env::temp_dir().join(format!("lite-live-sounds-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for n in 0..3 {
        let (file, flv) = (dir.join(format!("{n}.mkv")), dir.join(format!("{n}.flv")));
        let s = Settings {
            width: 320,
            height: 240,
            fps: 30,
            backend: Backend::X264 { preset: "ultrafast".into() },
            quality: 23,
            keyint_s: 1,
            threads: None,
            tune: Some("zerolatency".into()),
            out: Some(file.clone()),
            audio: vec![AudioIn { format: "lavfi", device: "sine=frequency=440:sample_rate=48000:duration=1".into() }; n],
            live: Some(Live { kbps: 600, fd: 0 }),
            ts_base_us: 0,
        };
        let mut e = Encoder::spawn(Path::new("ffmpeg"), &s).unwrap();
        let mut from = e.stream().unwrap();
        let mut to = std::fs::File::create(&flv).unwrap();
        let reader = std::thread::spawn(move || std::io::copy(&mut from, &mut to));
        let frame = vec![128u8; 320 * 240 * 3 / 2];
        for i in 0..30u64 {
            e.wait_drained();
            e.write(i * 33_333, &frame).unwrap_or_else(|x| panic!("{n} sounds: {x}"));
            std::thread::sleep(Duration::from_millis(10));
        }
        e.finish().unwrap();
        reader.join().unwrap().unwrap();
        let ((pictures, kinds), (_, tracks)) = (frames(&flv), frames(&file));
        assert!(pictures > 20 && kinds == "h264 aac", "{n} sounds: {pictures} {kinds}");
        assert_eq!(tracks, ["h264", "aac", "aac"][..=n].join(" "));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_encoder_that_stops_says_why() {
    if !can_encode() {
        return eprintln!("skipped: no ffmpeg with libx264");
    }
    let s = Settings {
        width: 320,
        height: 240,
        fps: 30,
        backend: Backend::X264 { preset: "ultrafast".into() },
        quality: 23,
        keyint_s: 1,
        threads: None,
        tune: None,
        out: Some("/nowhere/at/all.mkv".into()),
        audio: Vec::new(),
        live: None,
        ts_base_us: 0,
    };
    let said = match Encoder::spawn(Path::new("ffmpeg"), &s) {
        Ok(mut e) => {
            let frame = vec![128u8; 320 * 240 * 3 / 2];
            let end = Instant::now() + Duration::from_secs(10);
            let mut i = 0;
            loop {
                assert!(Instant::now() < end, "it still runs");
                i += 1;
                if let Err(x) = e.write(i * 33_333, &frame) {
                    break x.to_string();
                }
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        // It was gone before the header.
        Err(x) => return eprintln!("skipped: {x}"),
    };
    assert!(said.contains("No such file"), "{said}");
}

#[test]
fn a_receiver_that_comes_back_gets_the_stream_again() {
    if !can_encode() {
        return eprintln!("skipped: no ffmpeg with libx264");
    }
    let dir = std::env::temp_dir().join(format!("lite-live-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    // A free port: ffmpeg cannot choose one.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let mut source = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-re", "-f", "lavfi", "-i", "testsrc=s=320x240:r=30", "-re", "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "40"])
        .args(["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-pix_fmt", "yuv420p", "-g", "30", "-b:v", "500k", "-c:a", "aac", "-flags", "+global_header"])
        .args(["-flvflags", "no_duration_filesize", "-flush_packets", "1", "-f", "flv", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let to = |port| Address::parse(&format!("rtmp://127.0.0.1:{port}/live/test-key")).unwrap();
    let mut first = receiver(port, &dir.join("a.mkv")).unwrap();
    // The other one never answers: it must not hold the first back.
    let deaf = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let relay = Relay::start(&[("One".into(), to(port)), ("Deaf".into(), to(deaf.local_addr().unwrap().port()))], 600);
    relay.feed(source.stdout.take().unwrap());
    let one = || relay.links().swap_remove(0);
    until("the first connection", || one().state == LinkState::Live && one().sent > 100_000);

    first.kill().unwrap();
    first.wait().unwrap();
    until("the loss is noticed", || one().state != LinkState::Live && one().error.is_some());
    assert!(!format!("{:?}", relay.links()).contains("test-key"));
    let mut second = receiver(port, &dir.join("b.mkv")).unwrap();
    let before = one().sent;
    until("it comes back", || one().state == LinkState::Live && one().sent > before + 150_000);
    let deaf = relay.links().swap_remove(1);
    assert!(deaf.state != LinkState::Live && deaf.sent == 0);
    source.kill().unwrap();
    source.wait().unwrap();
    relay.stop();
    // The goodbye ends the receiver, which finishes its file.
    until("the receiver ends", || std::fs::metadata(dir.join("b.mkv")).is_ok_and(|m| m.len() > 100_000));
    let end = Instant::now() + Duration::from_secs(10);
    while second.try_wait().unwrap().is_none() {
        if Instant::now() > end {
            let _ = second.kill();
            panic!("the receiver still waits");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let (n, kinds) = frames(&dir.join("b.mkv"));
    assert!(n > 30 && kinds == "h264 aac", "{n} {kinds}");
    let _ = std::fs::remove_dir_all(&dir);
}
