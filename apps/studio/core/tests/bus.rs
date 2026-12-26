//! Buses: groups and sends, in the export and live.

use lite_studio_core::audio::NoAudio;
use lite_studio_core::engine::{parse_arrangement, Arrangement};
use lite_studio_core::live::{Mixer, MixerSpec};
use lite_studio_core::mix::{render_mix, MixOptions};
use serde_json::{json, Value};

/// Two tracks that play, and `more` tracks; `edit` changes the first two.
fn song(first: Value, second: Value, more: Value) -> Arrangement {
    let mut tracks = vec![json!({"id": "k", "level": 0.9}), json!({"id": "b", "level": 0.7, "pan": 0.3})];
    for (t, e) in tracks.iter_mut().zip([first, second]) {
        t.as_object_mut().unwrap().extend(e.as_object().unwrap().clone());
    }
    tracks.extend(more.as_array().unwrap().clone());
    let clip = |track: &str, kind: &str| json!({"track": track, "start": 0, "length_beats": 8, "pattern": {"voices": [{"kind": kind, "rhythm": "e4,16"}]}});
    parse_arrangement(&json!({"title": "bus", "bpm": 120, "length_beats": 8, "fx": {"glue": 0.0}, "tracks": tracks, "clips": [clip("k", "kick"), clip("b", "bass")]})).unwrap()
}

fn mixer(a: &Arrangement) -> Mixer {
    Mixer::new(&MixerSpec { arr: a, sr: 44_100.0, beat: 0.0, preroll: 0.0, looped: false, live: false, slots: None, stems: None, tracks: None, resolver: &NoAudio }).unwrap()
}

/// The mix before the master.
fn live(a: &Arrangement) -> Vec<f32> {
    mixer(a).render_offline(44_100 * 3).0
}

fn apart(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).fold(0.0, |m, (a, b)| m.max((a - b).abs()))
}

fn loud(a: &[f32]) -> f32 {
    a.iter().fold(0.0, |m, x| m.max(x.abs()))
}

#[test]
fn a_plain_group_changes_nothing() {
    let direct = live(&song(json!({}), json!({}), json!([])));
    let grouped = live(&song(json!({"out": "g"}), json!({"out": "g"}), json!([{"id": "g", "kind": "bus", "level": 1.0}])));
    assert!(loud(&direct) > 0.1);
    assert!(apart(&direct, &grouped) < 1e-5, "{}", apart(&direct, &grouped));
}

#[test]
fn the_export_is_what_is_heard() {
    let a = song(
        json!({"out": "g", "to": [{"bus": "e", "level": 0.6}]}),
        json!({"out": "g", "sends": {"reverb": 0.2, "delay": 0.0}}),
        json!([
            {"id": "g", "kind": "bus", "level": 0.8, "pan": -0.2, "fx": [{"kind": "distortion", "params": {"drive": 8.0}}], "sends": {"reverb": 0.1, "delay": 0.1}},
            {"id": "e", "kind": "bus", "level": 1.0, "fx": [{"kind": "delay", "params": {"mix": 1.0}}], "out": "g"}
        ]),
    );
    let sr = lite_studio_core::engine::arrangement_sr(&a);
    let mut m = Mixer::new(&MixerSpec { arr: &a, sr, beat: 0.0, preroll: 0.0, looped: false, live: false, slots: None, stems: None, tracks: None, resolver: &NoAudio }).unwrap();
    let mut master = lite_studio_core::strip::Master::new(&a, sr).unwrap();
    let (mut l, mut r) = m.render_offline((sr * 3.0) as usize);
    for (b, (l, r)) in l.chunks_mut(64).zip(r.chunks_mut(64)).enumerate() {
        master.pre((b * 64) as u64, l, r);
    }
    // The export's limiter looks ahead and is lined up again: compared below it.
    let opts = MixOptions { stems: true, ..MixOptions::monitor() };
    let e = render_mix(&a, &NoAudio, &opts).unwrap();
    let export = &e.master.channels[0];
    let n = l.len().min(export.len()).min((sr * 2.0) as usize);
    let quiet: Vec<usize> = (0..n).filter(|i| l[*i].abs() < 0.2).collect();
    let far = quiet.iter().filter(|i| (l[**i] - export[**i]).abs() > 0.05).count();
    assert!(loud(export) > 0.1 && far * 50 < quiet.len(), "{far} of {}", quiet.len());
    let bus = e.tracks.iter().find(|t| t.track_id == "g").unwrap();
    assert!(bus.lufs > -40.0 && bus.peak > 0.05, "a bus has a loudness: {} {}", bus.lufs, bus.peak);
}

#[test]
fn a_send_before_the_fader_is_heard_with_the_track_down() {
    let bus = json!([{"id": "e", "kind": "bus", "level": 1.0}]);
    let with = |pre: bool| live(&song(json!({"level": 0.0, "to": [{"bus": "e", "level": 0.5, "pre": pre}]}), json!({"mute": true}), bus.clone()));
    assert_eq!(loud(&with(false)), 0.0);
    assert!(loud(&with(true)) > 0.05);
}

#[test]
fn a_soloed_group_is_heard_with_what_is_in_it() {
    let a = |solo: &str| {
        let s = |id: &str| json!({"solo": id == solo});
        let mut first = s("k");
        first["out"] = json!("g");
        song(first, s("b"), json!([{"id": "g", "kind": "bus", "level": 1.0, "solo": solo == "g"}]))
    };
    let kick = live(&song(json!({}), json!({"mute": true}), json!([])));
    assert!(loud(&kick) > 0.1);
    for solo in ["g", "k"] {
        assert!(apart(&kick, &live(&a(solo))) < 1e-5, "{solo}");
    }
}

#[test]
fn a_bass_that_listens_to_the_kick_ducks() {
    let ear = |side: Value| json!({"fx": [{"kind": "compressor", "side": side, "params": {"threshold": -40.0, "ratio": 20.0, "attack": 1.0, "release": 60.0}}]});
    let with = |kick: Value, bass: Value| song(kick, bass, json!([]));
    let (deaf, lone) = (with(json!({"mute": true}), json!({})), with(json!({"mute": true}), ear(json!("k"))));
    let (free, ducked) = (live(&deaf), live(&lone));
    // Right after each kick (every half beat) the muted kick still pushes the
    // bass down; without anyone to listen to it is left as it was.
    let level = |x: &[f32]| (0..10).map(|k| k * 11_025 + 1_000).map(|at| x[at..at + 1_500].iter().map(|v| v * v).sum::<f32>()).sum::<f32>();
    assert!(level(&free) > 0.0 && level(&ducked) < level(&free) * 0.3, "{} {}", level(&ducked), level(&free));
    let lost = live(&with(json!({"mute": true}), json!({"fx": [{"kind": "compressor", "side": "gone", "params": {"threshold": 0.0}}]})));
    assert!(loud(&lost) > 0.05);

    // The export ducks the same.
    let (a, sr) = (&lone, lite_studio_core::engine::arrangement_sr(&lone));
    let mut m = Mixer::new(&MixerSpec { arr: a, sr, beat: 0.0, preroll: 0.0, looped: false, live: false, slots: None, stems: None, tracks: None, resolver: &NoAudio }).unwrap();
    let mut master = lite_studio_core::strip::Master::new(a, sr).unwrap();
    let (mut l, mut r) = m.render_offline((sr * 2.0) as usize);
    for (b, (l, r)) in l.chunks_mut(64).zip(r.chunks_mut(64)).enumerate() {
        master.pre((b * 64) as u64, l, r);
    }
    let e = render_mix(a, &NoAudio, &MixOptions { stems: false, normalize: false }).unwrap();
    assert!(loud(&l) < 0.8 && apart(&l, &e.master.channels[0][..l.len()]) < 1e-3, "{}", apart(&l, &e.master.channels[0][..l.len()]));
}
