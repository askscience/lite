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
    plug::when_ready(move || drop(tx.lock().unwrap().send(())));
    let write = || plug::text("clap:good.gain", "p7", 1.5);
    if write().is_none() {
        rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert!(write().is_some());
    }
}
