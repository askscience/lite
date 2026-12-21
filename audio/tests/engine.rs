//! The engine with test signals only: WAV tones written here, MP3 and FLAC
//! made from a tone by ffmpeg when it is installed, and a local HTTP server
//! for streams. Nothing is heard: the sinks are `null` and WAV files.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lite_audio::{tone, Engine, Event, Item, Spec, State};

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lite-audio-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// Waits for an event matching `f`, collecting the others.
fn wait_for(e: &Engine, secs: u64, mut f: impl FnMut(&Event) -> bool) -> Vec<Event> {
    let end = Instant::now() + Duration::from_secs(secs);
    let mut seen = Vec::new();
    while Instant::now() < end {
        for ev in e.events() {
            let hit = f(&ev);
            seen.push(ev);
            if hit {
                return seen;
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("timed out; saw {seen:?}");
}

fn wav_frames(p: &Path) -> u64 {
    let b = std::fs::read(p).unwrap();
    u32::from_le_bytes(b[40..44].try_into().unwrap()) as u64 / 4
}

fn ffmpeg(out: &Path, args: &[&str]) -> bool {
    std::process::Command::new("ffmpeg")
        .args(["-v", "quiet", "-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=3:sample_rate=44100", "-ac", "2"])
        .args(args)
        .arg(out)
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn a_wav_plays_to_the_end() {
    let d = dir("wav");
    let a = d.join("a.wav");
    tone::write_wav(&a, 440.0, 1.0, 44_100).unwrap();
    let out = d.join("out.wav");
    let e = Engine::start(Spec::File(out.clone(), true));
    e.play(Item::file("a", &a), 0.0, false);
    let seen = wait_for(&e, 10, |ev| matches!(ev, Event::Ended { .. }));
    assert!(seen.iter().any(|ev| matches!(ev, Event::Started { key, .. } if key == "a")));
    drop(e);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(wav_frames(&out), 44_100);
}

#[test]
fn two_tracks_run_on_without_a_gap() {
    let d = dir("gapless");
    let (a, b) = (d.join("a.wav"), d.join("b.wav"));
    tone::write_wav(&a, 440.0, 0.5, 44_100).unwrap();
    tone::write_wav(&b, 660.0, 0.5, 44_100).unwrap();
    let out = d.join("out.wav");
    let e = Engine::start(Spec::File(out.clone(), true));
    e.play(Item::file("a", &a), 0.0, false);
    e.set_next(Some(Item::file("b", &b)));
    let seen = wait_for(&e, 10, |ev| matches!(ev, Event::Ended { .. }));
    let started: Vec<_> = seen.iter().filter_map(|ev| if let Event::Started { key, .. } = ev { Some(key.as_str()) } else { None }).collect();
    assert_eq!(started, ["a", "b"]);
    drop(e);
    std::thread::sleep(Duration::from_millis(50));
    // One file, both tones, nothing between them.
    assert_eq!(wav_frames(&out), 44_100);
}

#[test]
fn seek_pause_and_volume_at_the_real_pace() {
    let d = dir("seek");
    let a = d.join("a.wav");
    tone::write_wav(&a, 440.0, 6.0, 22_050).unwrap();
    let e = Engine::start(Spec::Null);
    e.play(Item::file("a", &a), 0.0, false);
    wait_for(&e, 5, |ev| matches!(ev, Event::Started { .. }));
    std::thread::sleep(Duration::from_millis(400));
    let s = e.status();
    assert_eq!(s.state, State::Playing);
    assert_eq!(s.duration.map(|d| d.round()), Some(6.0));
    e.seek(3.0);
    std::thread::sleep(Duration::from_millis(300));
    let p = e.status().position;
    assert!((2.9..3.6).contains(&p), "after seek: {p}");
    e.pause();
    std::thread::sleep(Duration::from_millis(300));
    let p1 = e.status().position;
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(e.status().state, State::Paused);
    assert!((e.status().position - p1).abs() < 0.01);
    e.resume();
    std::thread::sleep(Duration::from_millis(400));
    assert!(e.status().position > p1 + 0.2);
    e.set_volume(0.5);
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(e.status().volume, 0.5);
    e.stop();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(e.status().state, State::Idle);
}

#[test]
fn a_missing_file_is_an_error() {
    let e = Engine::start(Spec::Null);
    e.play(Item::file("x", "/nonexistent/x.mp3"), 0.0, false);
    let seen = wait_for(&e, 5, |ev| matches!(ev, Event::Error { .. }));
    assert!(matches!(seen.last(), Some(Event::Error { key, .. }) if key == "x"));
}

#[test]
fn mp3_flac_ogg_and_m4a_decode() {
    let d = dir("codecs");
    for (name, args) in [("t.mp3", &["-b:a", "320k"][..]), ("t.flac", &[][..]), ("t.ogg", &["-c:a", "libvorbis"][..]), ("t.m4a", &["-c:a", "aac"][..])] {
        let p = d.join(name);
        if !ffmpeg(&p, args) {
            eprintln!("no ffmpeg (or no encoder for {name}): skipped");
            continue;
        }
        let out = d.join(format!("{name}.wav"));
        let e = Engine::start(Spec::File(out.clone(), true));
        e.play(Item::file(name, &p), 0.0, false);
        wait_for(&e, 20, |ev| matches!(ev, Event::Ended { .. }));
        drop(e);
        std::thread::sleep(Duration::from_millis(50));
        let frames = wav_frames(&out);
        // Three seconds, give or take the encoder's padding.
        assert!((130_000..=135_000).contains(&frames), "{name}: {frames}");
    }
}

/// A local "station": an endless MP3-like stream with ICY titles every
/// 8000 bytes, cut once to test the reconnect.
#[test]
fn a_station_streams_with_titles_and_reconnects() {
    let d = dir("radio");
    let mp3 = d.join("s.mp3");
    if !ffmpeg(&mp3, &["-b:a", "128k"]) {
        eprintln!("no ffmpeg: skipped");
        return;
    }
    let audio = std::fs::read(&mp3).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for (n, conn) in listener.incoming().enumerate() {
            let Ok(mut c) = conn else { continue };
            let audio = audio.clone();
            std::thread::spawn(move || {
                let mut req = [0u8; 2048];
                let _ = c.read(&mut req);
                let _ = c.write_all(b"ICY 200 OK\r\nicy-name: Test FM\r\nicy-metaint: 8000\r\ncontent-type: audio/mpeg\r\n\r\n");
                let mut since = 0usize;
                let mut sent = 0usize;
                let title = format!("StreamTitle='Artist - Song {n}';");
                let mut block = vec![(title.len().div_ceil(16)) as u8];
                block.extend_from_slice(title.as_bytes());
                block.resize(1 + 16 * block[0] as usize, 0);
                // About 4 s of audio a connection, the first one cut early.
                let limit = if n == 0 { 40_000 } else { usize::MAX };
                loop {
                    for chunk in audio.chunks(1000) {
                        let room = 8000 - since;
                        let (x, y) = chunk.split_at(chunk.len().min(room));
                        if c.write_all(x).is_err() {
                            return;
                        }
                        since += x.len();
                        if since == 8000 {
                            if c.write_all(&block).is_err() {
                                return;
                            }
                            since = 0;
                        }
                        if c.write_all(y).is_err() {
                            return;
                        }
                        since += y.len();
                        sent += chunk.len();
                        if sent >= limit {
                            return;
                        }
                        std::thread::sleep(Duration::from_millis(30));
                    }
                }
            });
        }
    });
    let e = Engine::start(Spec::Null);
    e.play(Item::url("st", format!("http://127.0.0.1:{port}/live")), 0.0, false);
    let seen = wait_for(&e, 15, |ev| matches!(ev, Event::Title { title, .. } if title == "Artist - Song 0"));
    assert!(seen.iter().any(|ev| matches!(ev, Event::Started { key, duration: None } if key == "st")));
    let s = e.status();
    assert!(s.live);
    assert_eq!(s.station.as_deref(), Some("Test FM"));
    // The first connection ends after 40 kB: the stream comes back.
    wait_for(&e, 20, |ev| matches!(ev, Event::Title { title, .. } if title == "Artist - Song 1"));
    assert_eq!(e.status().state, State::Playing);
    e.stop();
}
