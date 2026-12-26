//! Plug-ins as effects: found, in a mix, and a project whose plug-in is gone.

use std::path::PathBuf;
use std::sync::Once;
use std::time::Instant;

use lite_studio_core::audio::NoAudio;
use lite_studio_core::engine::{parse_arrangement, Arrangement};
use lite_studio_core::live::{Mixer, MixerSpec};
use lite_studio_core::plug;
use serde_json::{json, Value};

/// The host and the plug-in of its tests, found as Studio finds them.
fn ready() {
    static MADE: Once = Once::new();
    MADE.call_once(|| {
        let mut c = std::process::Command::new(env!("CARGO"));
        c.args(["build", "-q", "-p", "lite-studio-host", "--bins", "--examples"]);
        if !cfg!(debug_assertions) {
            c.arg("--release");
        }
        assert!(c.status().unwrap().success());
        // Programs land in target/, whatever folder the build itself uses.
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../target").join(if cfg!(debug_assertions) { "debug" } else { "release" });
        let dir = std::env::temp_dir().join(format!("lite-plug-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("clap")).unwrap();
        std::fs::copy(out.join("examples/libtest_plugin.so"), dir.join("clap/test.clap")).unwrap();
        std::env::set_var("LITE_STUDIO_HOST", out.join("lite-studio-host"));
        std::env::set_var("CLAP_PATH", dir.join("clap"));
        plug::use_cache(dir.join("found"));
        plug::find(|| {});
        assert!(plug::known("clap:good.gain").is_some());
        // The second time nothing is opened.
        let t = Instant::now();
        let mut n = 0;
        plug::find(|| n += 1);
        assert_eq!(n, 0);
        assert!(t.elapsed().as_millis() < 100);
    });
}

fn song(fx: Value) -> Arrangement {
    parse_arrangement(&json!({"title": "plug", "bpm": 120, "length_beats": 8, "fx": {"glue": 0.0},
        "tracks": [{"id": "k", "level": 0.9, "fx": fx}],
        "clips": [{"track": "k", "start": 0, "length_beats": 8, "pattern": {"voices": [{"kind": "kick", "rhythm": "e4,16"}]}}]}))
    .unwrap()
}

fn heard(a: &Arrangement) -> Vec<f32> {
    Mixer::new(&MixerSpec { arr: a, sr: 44_100.0, beat: 0.0, preroll: 0.0, looped: false, live: false, slots: None, stems: None, tracks: None, resolver: &NoAudio }).unwrap().render_offline(44_100).0
}

fn loud(a: &[f32]) -> f32 {
    a.iter().fold(0.0, |m, x| m.max(x.abs()))
}

#[test]
fn it_is_an_effect_like_the_others() {
    ready();
    let kind = "clap:good.gain";
    let d = lite_studio_core::fx::param_defs(kind);
    assert_eq!((d[0].key, d[0].label, d[0].max), ("p7", "Gain", 4.0));
    assert_eq!(lite_studio_core::fx::label(kind), "Gain");
    assert!(lite_studio_core::fx::listens(kind));
    let dry = loud(&heard(&song(json!([]))));
    let half = loud(&heard(&song(json!([{"kind": kind, "params": {"p7": 0.5}}]))));
    assert!((half / dry - 0.5).abs() < 0.01, "{half} of {dry}");
    // The same process again, without what the other chain had set.
    let plain = loud(&heard(&song(json!([{"kind": kind}]))));
    assert!((plain / dry - 1.0).abs() < 0.01, "{plain} of {dry}");
}

#[test]
fn a_plugin_that_is_gone_leaves_the_sound() {
    ready();
    let dry = heard(&song(json!([])));
    assert_eq!(heard(&song(json!([{"kind": "clap:not.here", "params": {"p1": 3.0}, "state": "00"}]))), dry);
    assert_eq!(lite_studio_core::fx::label("clap:not.here"), "not.here");
    // And one that dies while it plays.
    assert!(loud(&heard(&song(json!([{"kind": "clap:bad.play", "params": {"p7": 2.0}}])))) > 0.1);
    plug::tidy();
    assert_eq!(plug::stopped(), ["Bad to play"]);
}

#[test]
fn a_value_is_written_by_the_plugin_before_it_plays() {
    ready();
    let (tx, rx) = std::sync::mpsc::channel();
    let tx = std::sync::Mutex::new(tx);
    plug::when_ready(move || tx.lock().unwrap().send(()).unwrap_or(()));
    let write = || plug::text("clap:good.gain", "p7", 1.5);
    if write().is_none() {
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(write().is_some());
    }
}

/// Two tracks, a group and a send, with `fx` on the second and on the group.
fn routed(track: Value, group: Value) -> Arrangement {
    let clip = |t: &str, kind: &str| json!({"track": t, "start": 0, "length_beats": 8, "pattern": {"voices": [{"kind": kind, "rhythm": "e4,16"}]}});
    parse_arrangement(&json!({"title": "late", "bpm": 120, "length_beats": 8, "fx": {"glue": 0.0}, "tracks": [
        {"id": "k", "level": 0.9, "sends": {"reverb": 0.2, "delay": 0.1}, "to": [{"bus": "e", "level": 0.6}]},
        {"id": "b", "level": 0.7, "pan": 0.3, "out": "g", "to": [{"bus": "e", "level": 0.4, "pre": true}], "fx": track},
        {"id": "g", "kind": "bus", "level": 0.8, "fx": group},
        {"id": "e", "kind": "bus", "level": 1.0, "fx": [{"kind": "distortion", "params": {"drive": 8.0}}]}],
        "clips": [clip("k", "kick"), clip("b", "bass")]}))
    .unwrap()
}

#[test]
fn what_comes_late_is_waited_for() {
    use lite_studio_core::mix::{render_mix, MixOptions};
    ready();
    let far = |a: &[f32], b: &[f32]| a.iter().zip(b).fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
    let late = |mode: f64| json!([{"kind": "clap:good.late", "params": {"p9": mode}}]);
    let export = |a: &Arrangement| render_mix(a, &NoAudio, &MixOptions::export()).unwrap();
    let on = export(&routed(json!([]), json!([])));
    for (track, group) in [(late(0.0), json!([])), (json!([]), late(0.0)), (late(1.0), late(0.0))] {
        let x = export(&routed(track, group));
        assert_eq!(x.frames, on.frames);
        assert!(loud(&on.master.channels[0]) > 0.1);
        let d = far(&x.master.channels[0], &on.master.channels[0]);
        assert!(d < 2e-3, "{d}");
    }
    // And live: the same, all of it 300 frames later.
    let mixer = |a: &Arrangement| Mixer::new(&MixerSpec { arr: a, sr: 44_100.0, beat: 0.0, preroll: 0.0, looped: false, live: false, slots: None, stems: None, tracks: None, resolver: &NoAudio }).unwrap();
    let mut m = mixer(&routed(late(1.0), late(0.0)));
    assert_eq!(m.late(), 300);
    let x = m.render_offline(44_100).0;
    let plain = mixer(&routed(json!([]), json!([]))).render_offline(44_100).0;
    let d = far(&x[300..], &plain);
    assert!(d < 2e-3, "{d}");
}

/// Clips of one track played by the test instrument.
fn played(clips: Value) -> Arrangement {
    parse_arrangement(&json!({"title": "tone", "bpm": 120, "length_beats": 16, "fx": {"glue": 0.0}, "tracks": [{"id": "t", "level": 1.0}], "clips": clips})).unwrap()
}

fn tone(start: f64, beats: f64, voice: Value) -> Value {
    let mut v = json!({"kind": "clap:good.tone", "level": 1.0, "accent": 0.0, "rhythm": "x---------------"});
    v.as_object_mut().unwrap().extend(voice.as_object().unwrap().clone());
    json!({"track": "t", "start": start, "length_beats": beats, "pattern": {"voices": [v]}})
}

#[test]
fn an_instrument_plays_the_notes_of_its_clips() {
    use lite_studio_core::mix::{render_mix, MixOptions};
    ready();
    let kinds = |v: Vec<&'static plug::Known>| v.iter().map(|k| k.kind).collect::<Vec<_>>();
    assert_eq!(kinds(plug::instruments()), ["clap:good.tone"]);
    assert!(!kinds(plug::effects()).contains(&"clap:good.tone"));
    // Thirty clips, one after the other, every second one twice as loud.
    let clips: Vec<Value> = (0..30).map(|i| tone(i as f64 * 0.5, 0.5, json!({"synth": {"p7": 1.0 + (i % 2) as f64}}))).collect();
    let a = played(json!(clips));
    let mut m = Mixer::new(&MixerSpec { arr: &a, sr: 48_000.0, beat: 0.0, preroll: 0.0, looped: false, live: false, slots: None, stems: None, tracks: None, resolver: &NoAudio }).unwrap();
    assert!(plug::seated() <= 4, "{} processes", plug::seated());
    let x = m.render_offline(48_000 * 8).0;
    // Clips start every 12000 frames.
    let at = |i: usize| x[i * 12_000 + 3000];
    assert!(at(0) > 0.01, "{}", at(0));
    for i in 0..30 {
        let want = at(0) * (1 + i % 2) as f32;
        assert!((at(i) - want).abs() < want * 0.02, "clip {i}: {} for {want}", at(i));
    }
    drop(m);
    // The same in a file.
    let f = render_mix(&a, &NoAudio, &MixOptions::export()).unwrap();
    let c = &f.master.channels[0];
    let sr = c.len() as f64 / f.frames as f64;
    assert!(sr > 0.0 && loud(c) > 0.01);
}

#[test]
fn an_instrument_keeps_to_the_tuning_and_to_its_knobs() {
    ready();
    let play = |tuning: &str, degree: i32, line: Value| {
        let mut a = tone(0.0, 4.0, json!({"degree": degree}));
        a["pattern"]["tuning"] = json!(tuning);
        let mut a = serde_json::to_value(played(json!([a]))).unwrap();
        a["tracks"][0]["automation"] = json!({"lanes": line});
        heard(&parse_arrangement(&a).unwrap())
    };
    let flat = play("edo12", 0, json!([]));
    let up = play("edo24", 1, json!([]));
    // A quarter tone of a value that is the key itself.
    let step = flat[3000] / up[3000];
    assert!(step < 0.9999 && step > 0.985, "{step}");
    let line = play("edo12", 0, json!([{"param": "voice.0.p7", "points": [{"beat": 0.0, "value": 0.0}, {"beat": 0.5, "value": 2.0}]}]));
    assert!(line[2000] < line[4000]);
}
