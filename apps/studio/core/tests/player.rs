//! The player with its threads, into a WAV file at the real pace: nothing is
//! heard, everything is measured.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lite_audio::sink::Spec;
use lite_studio_core::engine::{parse_arrangement, parse_config, Arrangement, NoteOverride};
use lite_studio_core::rt::{Event, LaunchSet, Tuning, Player};
use lite_studio_core::wav::decode_wav;
use serde_json::json;

struct Tmp(PathBuf);
impl Tmp {
    fn new(name: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("lite-studio-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Small enough for a debug build on a busy machine to play in real time.
fn beep(degree: i32) -> Arrangement {
    let mut a = parse_arrangement(&json!({ "bpm": 120, "length_beats": 4, "master": 1.0, "tracks": [{ "id": "t", "level": 1.0 }],
        "clips": [{ "track": "t", "start": 0, "pattern": { "steps": 16, "voices": [{ "kind": "synthme", "level": 1.0, "notes": [{ "step": 0, "length": 14, "degree": degree, "octave": 0 }],
            "synth": { "o1w": 0, "a_level": 1, "b_level": 0, "cutoff": 20000, "analog": 0, "poly": 2, "attack": 0.002, "sustain": 1, "release": 0.02 } }] } }] })).unwrap();
    a.clips[0].uid = 1;
    a
}

fn wait(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < Duration::from_secs(secs), "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn level(x: &[f32], hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, s) in x.iter().enumerate() {
        let a = std::f64::consts::TAU * hz * n as f64 / 44_100.0;
        re += *s as f64 * a.cos();
        im += *s as f64 * a.sin();
    }
    2.0 * (re * re + im * im).sqrt() / x.len().max(1) as f64
}

fn left(p: &Path) -> Vec<f32> {
    decode_wav(&std::fs::read(p).unwrap()).unwrap().channels.remove(0)
}

/// The level of a pitch in the last tenth of a second written so far.
fn recent(p: &Path, hz: f64) -> f64 {
    let b = std::fs::read(p).unwrap_or_default();
    let x: Vec<f32> = b.get(44..).unwrap_or(&[]).chunks_exact(4).map(|f| i16::from_le_bytes([f[0], f[1]]) as f32 / 32768.0).collect();
    level(&x[x.len().saturating_sub(4410)..], hz)
}

/// Processor time this process has used, in clock ticks.
fn ticks() -> u64 {
    let s = std::fs::read_to_string("/proc/self/stat").unwrap();
    let f: Vec<&str> = s.rsplit_once(')').unwrap().1.split_whitespace().collect();
    f[11].parse::<u64>().unwrap() + f[12].parse::<u64>().unwrap()
}

#[test]
fn plays_follows_edits_and_sleeps() {
    let t = Tmp::new("play");
    let wav = t.0.join("out.wav");
    let mut p = Player::new(t.0.clone(), t.0.join("stems"), Spec::File(wav.clone(), false), Tuning { chunk: 512, buffer_ms: 60, ..Tuning::fast() });
    let a = beep(0);
    assert!(p.shared.now() == Default::default());
    p.play(&a, 0.0, true);
    wait("playback", 20, || p.shared.now().playing);
    wait("the event", 5, || p.events().contains(&Event::Started));
    // The place moves on at the pace of the music.
    wait("the first frames", 5, || p.shared.now().pos > 2000.0);
    let (t0, p0) = (Instant::now(), p.shared.now().pos);
    std::thread::sleep(Duration::from_millis(600));
    let (dt, dp) = (t0.elapsed().as_secs_f64(), p.shared.now().pos - p0);
    assert!((dp / 44_100.0 - dt).abs() < 0.12, "{:.3} s of music in {dt:.3} s", dp / 44_100.0);
    // Another note: the clip is rebuilt while it plays.
    let mut b = a.clone();
    b.clips[0].pattern.voices[0].notes[0] = NoteOverride { step: 0, length: 14, degree: 7, octave: 0, velocity: None, ..NoteOverride::default() };
    p.sync(&b);
    let e5 = 440.0 * 2f64.powf(7.0 / 12.0);
    wait("the edit", 30, || recent(&wav, e5) > 0.3);
    std::thread::sleep(Duration::from_millis(300));
    // And one that only turns a knob down.
    let mut c = b.clone();
    c.tracks[0].level = 0.1;
    p.sync(&c);
    // Three times in a row: a note that dies away passes there once.
    let mut seen = 0;
    wait("the knob", 20, || {
        std::thread::sleep(Duration::from_millis(100));
        seen = if (0.03..0.06).contains(&recent(&wav, e5)) { seen + 1 } else { 0 };
        seen == 3
    });
    assert!(p.shared.take_peak(lite_studio_core::live::Deck::Arranger, 0) > 0.0);
    p.stop();
    wait("the end", 5, || !p.shared.now().playing);
    assert!(!p.poll(), "a stop asked for is not an end");
    wait("sleep", 20, || p.shared.asleep.load(std::sync::atomic::Ordering::Relaxed));
    let before = ticks();
    std::thread::sleep(Duration::from_secs(1));
    assert!(ticks() - before <= 1, "asleep, yet {} ticks", ticks() - before);
    let late = p.shared.late();
    drop(p);
    let x = left(&wav);
    let first = &x[8820..17_640];
    assert!(level(first, 440.0) > 0.2 && level(first, e5) < 0.02, "A4 first");
    // The E5 is there at full level, then at a tenth of it.
    let hop = 4410;
    let e: Vec<f64> = x.chunks(hop).map(|w| level(w, e5)).collect();
    assert!(e.iter().any(|v| *v > 0.3), "the edit is heard: {e:.2?} ({late} late)");
    let from = e.iter().position(|v| *v > 0.3).unwrap();
    assert!(e[from..].iter().any(|v| (0.03..0.06).contains(v)), "then turned down: {e:.2?}");
}

#[test]
fn a_song_ends_by_itself_and_loops_start_together() {
    let t = Tmp::new("ends");
    let mut p = Player::new(t.0.clone(), t.0.join("stems"), Spec::Null, Tuning { chunk: 512, ..Tuning::fast() });
    p.play(&beep(0), 3.0, false);
    wait("the song to end", 30, || p.poll());
    assert!(!p.is_playing());
    let hat = parse_config(&json!({ "bpm": 120, "steps": 16, "voices": [{ "kind": "hat", "rhythm": "e4,0" }] })).unwrap();
    let set = LaunchSet { bpm: 120.0, tracks: beep(0).tracks.into_iter().cycle().take(2).collect(), loops: vec![Some((0, hat.clone())), Some((3, hat))] };
    p.launch(&set, &[0, 1]);
    wait("both loops", 20, || p.shared.launch_state(0).playing == Some(0) && p.shared.launch_state(1).playing == Some(3));
    p.launch_stop(1, false);
    wait("the stop to be taken", 5, || p.shared.launch_state(1).stopping || p.shared.launch_state(1).playing.is_none());
    wait("the bar", 5, || p.shared.launch_state(1).playing.is_none());
    p.launch_stop_all();
    wait("silence", 5, || !p.shared.now().launching);
}

#[test]
fn a_device_that_fails_says_so() {
    let t = Tmp::new("fails");
    let mut p = Player::new(t.0.clone(), t.0.join("stems"), Spec::File("/nowhere/at/all.wav".into(), false), Tuning::fast());
    p.play(&beep(0), 0.0, false);
    let mut seen = Vec::new();
    wait("the error", 20, || {
        seen.extend(p.events());
        seen.iter().any(|e| matches!(e, Event::NoSound(_)))
    });
    assert!(!p.is_playing());
    let mut a = beep(0);
    a.clips[0].audio = Some(serde_json::from_value(json!({ "src": "Music/none.wav" })).unwrap());
    p.play(&a, 0.0, false);
    wait("the missing file", 20, || {
        seen.extend(p.events());
        seen.iter().any(|e| matches!(e, Event::Failed(m) if m.contains("not found")))
    });
}
