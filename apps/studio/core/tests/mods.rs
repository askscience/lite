//! Modulators and lines on every kind of knob, live and in the export.

use lite_studio_core::audio::NoAudio;
use lite_studio_core::edit::unhook;
use lite_studio_core::engine::{arrangement_sr, parse_arrangement, Arrangement};
use lite_studio_core::live::{Mixer, MixerSpec};
use lite_studio_core::mix::{render_mix, MixOptions};
use serde_json::{json, Value};

/// A held bass with `track` on top, and what other tracks there are.
fn song(track: Value, more: Value) -> Arrangement {
    let mut t = json!({"id": "b", "level": 0.8});
    t.as_object_mut().unwrap().extend(track.as_object().unwrap().clone());
    let mut tracks = vec![t];
    tracks.extend(more.as_array().unwrap().clone());
    let clip = |track: &str, kind: &str, rhythm: &str| json!({"track": track, "start": 0, "length_beats": 8, "pattern": {"voices": [{"kind": kind, "rhythm": rhythm}]}});
    let mut clips = vec![clip("b", "bass", "e8,16")];
    if tracks.iter().any(|t| t["id"] == "k") {
        clips.push(clip("k", "kick", "e2,16"));
    }
    parse_arrangement(&json!({"title": "mods", "bpm": 120, "length_beats": 8, "fx": {"glue": 0.0}, "tracks": tracks, "clips": clips})).unwrap()
}

fn live(a: &Arrangement) -> Vec<f32> {
    Mixer::new(&MixerSpec { arr: a, sr: arrangement_sr(a), beat: 0.0, preroll: 0.0, looped: false, live: false, slots: None, stems: None, tracks: None, resolver: &NoAudio }).unwrap().render_offline(44_100 * 3).0
}

fn apart(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).fold(0.0, |m, (a, b)| m.max((a - b).abs()))
}

fn power(x: &[f32]) -> f32 {
    x.iter().map(|v| v * v).sum()
}

/// The export is what is heard, whatever moves.
fn same(a: &Arrangement) {
    let sr = arrangement_sr(a);
    let (mut l, mut r) = Mixer::new(&MixerSpec { arr: a, sr, beat: 0.0, preroll: 0.0, looped: false, live: false, slots: None, stems: None, tracks: None, resolver: &NoAudio }).unwrap().render_offline((sr * 3.0) as usize);
    let mut master = lite_studio_core::strip::Master::new(a, sr).unwrap();
    for (b, (l, r)) in l.chunks_mut(64).zip(r.chunks_mut(64)).enumerate() {
        master.pre((b * 64) as u64, l, r);
    }
    assert!(l.iter().all(|x| x.abs() < 0.85), "below the limiter, or there is nothing to compare");
    let e = render_mix(a, &NoAudio, &MixOptions { stems: false, normalize: false }).unwrap();
    let far = apart(&l, &e.master.channels[0][..l.len()]);
    assert!(far < 1e-3, "{far}");
}

fn moves(kind: &str, params: Value, to: Value) -> Value {
    json!([{"kind": kind, "params": params, "to": to}])
}

#[test]
fn a_square_on_the_level_opens_and_shuts() {
    let still = song(json!({"level": 1.0}), json!([]));
    // One turn a bar: up half of the travel, then down to nothing.
    let a = song(json!({"level": 1.0, "mods": moves("lfo", json!({"wave": 3.0, "length": 7.0}), json!([{"param": "track.level", "amount": 0.5}]))}), json!([]));
    let (x, plain) = (live(&a), live(&still));
    let (up, down) = (4_000..40_000, 48_000..80_000);
    assert!((power(&x[up.clone()]) / power(&plain[up]) - 4.0).abs() < 0.1);
    assert!(power(&x[down.clone()]) < power(&plain[down]) * 1e-3);
}

#[test]
fn an_instrument_an_effect_and_a_send_move_the_same_in_the_export() {
    let fx = json!([{"kind": "distortion", "bypass": true}, {"kind": "filter", "params": {"cutoff": 600.0}}]);
    let plain = song(json!({"level": 0.4, "fx": fx}), json!([]));
    for (param, kind, params) in [
        ("voice.0.cutoff", "lfo", json!({"length": 4.0})),
        ("voice.0.cutoff", "envelope", json!({"decay": 0.2})),
        ("fx.1.cutoff", "steps", json!({"length": 2.0, "glide": 0.3})),
        ("fx.1.cutoff", "envelope", json!({"decay": 0.1})),
        ("fx.1.cutoff", "follower", json!({"gain": 6.0})),
        ("track.pan", "lfo", json!({"wave": 1.0})),
        ("track.level", "follower", json!({"gain": 0.0})),
    ] {
        let mut m = moves(kind, params, json!([{"param": param, "amount": 0.4}]));
        m[0]["steps"] = json!([0.0, 1.0, 0.5]);
        let a = song(json!({"level": 0.4, "fx": fx, "mods": m}), json!([]));
        assert!(apart(&live(&a), &live(&plain)) > 1e-3, "{kind} moves {param}");
        same(&a);
    }
    let bus = json!([{"id": "e", "kind": "bus", "level": 1.0}]);
    let sent = |mods: Value| song(json!({"level": 0.3, "to": [{"bus": "e", "level": 0.0}], "mods": mods}), bus.clone());
    let a = sent(moves("steps", json!({"length": 4.0}), json!([{"param": "to.e", "amount": 1.0}])));
    assert_eq!(apart(&live(&a), &live(&sent(json!([])))), 0.0, "with no steps nothing moves");
    let mut a = a;
    a.tracks[0].mods[0].steps = vec![1.0, 0.0];
    assert!(apart(&live(&a), &live(&sent(json!([])))) > 0.01);
    same(&a);
}

#[test]
fn a_follower_hears_another_track() {
    let kick = json!([{"id": "k", "mute": true}]);
    let mut m = moves("follower", json!({"gain": 12.0, "attack": 0.001, "release": 0.05}), json!([{"param": "track.level", "amount": -0.5}]));
    m[0]["side"] = json!("k");
    let (a, plain) = (song(json!({"level": 0.8, "mods": m}), kick.clone()), song(json!({"level": 0.8}), kick));
    let (x, y) = (live(&a), live(&plain));
    // Down on the muted kick, back between two of them.
    let (hit, gap) = (1_000..4_000, 36_000..42_000);
    assert!(power(&x[hit.clone()]) < power(&y[hit]) * 0.2 && power(&x[gap.clone()]) > power(&y[gap]) * 0.8);
    same(&a);
}

#[test]
fn a_bypassed_effect_does_not_shift_the_lines_of_the_others() {
    let voice = |off: bool| {
        let mut a = song(json!({"automation": {"lanes": [{"param": "voice.0.fx.1.cutoff", "points": [{"beat": 0, "value": 150.0}]}]}}), json!([]));
        a.clips[0].pattern.voices[0].fx = serde_json::from_value(json!([{"kind": "phaser", "bypass": true}, {"kind": "filter", "params": {"cutoff": 9000.0}, "bypass": off}])).unwrap();
        live(&a)
    };
    assert!(power(&voice(false)) < power(&voice(true)) * 0.9, "the filter is the one that closes");
}

#[test]
fn lines_and_modulators_follow_their_effect() {
    let mut a = song(json!({
        "automation": {"lanes": [{"param": "fx.0.mix"}, {"param": "fx.1.cutoff"}, {"param": "voice.0.fx.1.mix"}]},
        "mods": moves("lfo", json!({}), json!([{"param": "fx.2.mix", "amount": 0.1}, {"param": "fx.0.mix", "amount": 0.1}])),
    }), json!([]));
    unhook(&mut a.tracks[0], "fx.", 0);
    let t = &a.tracks[0];
    assert_eq!(t.automation.lanes.iter().map(|l| l.param.as_str()).collect::<Vec<_>>(), ["fx.0.cutoff", "voice.0.fx.1.mix"]);
    assert_eq!(t.mods[0].to.iter().map(|x| x.param.as_str()).collect::<Vec<_>>(), ["fx.1.mix"]);
}
