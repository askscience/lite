//! Recording through the real threads: a pretended keyboard and a microphone
//! read from a file, over a silent sound card that keeps time.

use std::time::{Duration, Instant};

use lite_audio::capture::SourceSpec;
use lite_audio::sink::Spec;
use lite_studio_core::edit::{self, Durations};
use lite_studio_core::engine::{Arrangement, TrackConfig};
use lite_studio_core::keys::{Msg, Pretend};
use lite_studio_core::rec::{put_notes, put_take, Keys, Mic};
use lite_studio_core::rt::{Player, Tuning};

struct Bench {
    home: std::path::PathBuf,
    p: Player,
    a: Arrangement,
    play: TrackConfig,
}

fn bench(name: &str) -> Bench {
    let home = std::env::temp_dir().join(format!("studio-rec-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    std::fs::create_dir_all(&home).unwrap();
    let play = TrackConfig { voices: vec![edit::voice("ep", "")], ..TrackConfig::default() };
    let mut a = Arrangement { bpm: 120.0, length_beats: 4.0, ..Arrangement::default() };
    edit::add_track(&mut a, "Keys", play.clone());
    a.clips.clear();
    let p = Player::new(home.clone(), home.join("stems"), Spec::Null, Tuning::fast());
    Bench { home, p, a, play }
}

fn until(what: &str, mut f: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !f() {
        assert!(Instant::now() < end, "waited in vain: {what}");
        std::thread::sleep(Duration::from_micros(200));
    }
}

/// One at a time: a keyboard one of them plugs in is heard by all who listen.
static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn keys_land_on_the_beat_they_were_heard_at() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let Ok(board) = Pretend::new() else { return };
    let mut b = bench("keys");
    b.p.arm(&b.a, Some((0, Some(&b.play))), None);
    let line = b.p.line();
    let keys = Keys::new(line.clone(), b.play.clone());
    until("the keyboard", || !keys.names().is_empty());
    // Its instrument is built away from the audio thread, then it is awake.
    until("the armed track", || !b.p.shared.asleep.load(std::sync::atomic::Ordering::Acquire));
    std::thread::sleep(Duration::from_millis(100));
    // Heard with nothing else playing.
    board.say(Msg::On { key: 57, vel: 100 }).unwrap();
    until("a sound", || b.p.shared.take_main()[2] > 0.01);
    board.say(Msg::Off { key: 57 }).unwrap();

    b.p.play_to_record(&b.a, 0.0, false, 4, None);
    keys.record(None);
    until("the count-in", || line.beat().is_some());
    assert!(line.beat().unwrap() < -3.0, "{:?}", line.beat());
    // Past the end of a song of one bar: a recording goes on.
    for (beat, key) in [(0.0, 60u8), (1.5, 64), (5.0, 67)] {
        until("the beat", || line.beat().is_some_and(|x| x >= beat));
        board.say(Msg::On { key, vel: 90 }).unwrap();
        until("a while", || line.beat().is_some_and(|x| x >= beat + 0.5));
        board.say(Msg::Off { key }).unwrap();
    }
    std::thread::sleep(Duration::from_millis(30));
    let notes = keys.finish();
    b.p.close();
    b.p.stop();
    assert_eq!(notes.iter().map(|n| n.key).collect::<Vec<_>>(), [60, 64, 67]);
    for (n, beat) in notes.iter().zip([0.0, 1.5, 5.0]) {
        // Ten milliseconds, on a machine busy with other tests.
        assert!((n.start - beat).abs() < 0.02 && (n.end - n.start - 0.5).abs() < 0.04, "{notes:?}");
    }
    put_notes(&mut b.a, 0, &notes, &b.play, &Durations::new());
    assert_eq!((b.a.clips.len(), b.a.length_beats), (1, 8.0));
    let _ = std::fs::remove_dir_all(b.home);
}

#[test]
fn the_microphone_lands_where_it_was_heard() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = bench("mic");
    let song = b.home.join("in.wav");
    lite_audio::tone::write_wav(&song, 440.0, 20.0, 48_000).unwrap();
    let line = b.p.line();
    let mic = Mic::open(line.clone(), SourceSpec::File(song, false), 44_100);
    let ready = mic.ready();
    b.p.arm(&b.a, Some((0, None)), Some(mic.monitor()));
    until("the microphone through the track", || b.p.shared.take_main()[2] > 0.01);
    assert!(mic.take_peak() > 0.05);
    mic.record(&b.home, "My Voice").unwrap();
    b.p.play_to_record(&b.a, 0.0, false, 2, Some(ready));
    until("three beats", || line.beat().is_some_and(|x| x >= 3.0));
    let (at, t) = (line.beat().unwrap(), mic.finish().unwrap());
    b.p.stop();
    assert_eq!(t.path, "Music/Studio/Recorded/my-voice.wav");
    let end = t.zero.unwrap() + t.seconds * 2.0;
    // A block of 5 ms may be on its way; 120 beats a minute.
    assert!((at - end).abs() < 0.04, "{at} {end}");
    let mut files = Durations::new();
    let i = put_take(&mut b.a, 0, &t, 0.0, &mut files).unwrap();
    assert_eq!(b.a.clips[i].start, 0.0);
    let d = lite_studio_core::audio::load(&b.home.join(&t.path)).unwrap();
    assert_eq!((d.sample_rate, d.channels.len()), (48_000, 1));
    assert!((d.frames() as f64 / 48_000.0 - t.seconds).abs() < 0.001);
    let _ = std::fs::remove_dir_all(b.home);
}

#[test]
fn the_keyboard_on_screen_is_a_keyboard() {
    let _alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut b = bench("screen");
    let line = b.p.line();
    b.p.arm(&b.a, Some((0, Some(&b.play))), None);
    let keys = Keys::new(line.clone(), b.play.clone());
    until("the armed track", || !b.p.shared.asleep.load(std::sync::atomic::Ordering::Acquire));
    b.p.play_to_record(&b.a, 0.0, false, 0, None);
    until("playback", || line.beat().is_some());
    keys.record(None);
    keys.play(Msg::On { key: 60, vel: 100 });
    keys.play(Msg::Control { number: 64, value: 127 });
    until("a while", || line.beat().is_some_and(|x| x >= 0.6));
    keys.play(Msg::Off { key: 60 });
    // The pedal keeps it.
    assert_eq!(keys.sounding(), 1 << 60);
    until("a while", || line.beat().is_some_and(|x| x >= 1.2));
    keys.play(Msg::Control { number: 64, value: 0 });
    assert_eq!(keys.sounding(), 0);
    let notes = keys.finish();
    b.p.stop();
    assert!(notes.len() == 1 && notes[0].key == 60 && notes[0].end > 1.1, "{notes:?}");
    let _ = std::fs::remove_dir_all(b.home);
}
