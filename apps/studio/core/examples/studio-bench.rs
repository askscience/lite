//! What live playback costs: the share of one core each instrument, effect
//! and part of the desk takes, by thread CPU time (nothing is heard).
//!
//! ```sh
//! cargo run --release -p lite-studio-core --example studio-bench
//! ```

use lite_studio_core::audio::NoAudio;
use lite_studio_core::engine::{parse_arrangement, Arrangement};
use lite_studio_core::fx::EFFECT_KINDS;
use lite_studio_core::live::{Cmd, LiveEngine, Mixer, MixerSpec};
use lite_studio_core::ring::ring;
use lite_studio_core::voices::KINDS;
use serde_json::{json, Value};

const SR: f64 = 44_100.0;

fn cpu() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: fills the struct given.
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.tv_sec as f64 + t.tv_nsec as f64 / 1e9
}

/// Percent of a core for `secs` of playback.
fn cost(a: Arrangement, secs: f64) -> f64 {
    let (tx, _rx) = ring(64);
    let mut e = LiveEngine::new(SR, tx);
    let m = Mixer::new(&MixerSpec { arr: &a, sr: SR, beat: 0.0, preroll: 0.0, looped: true, live: true, slots: None, stems: None, tracks: None, resolver: &NoAudio }).unwrap();
    e.command(Cmd::Play { mixer: Box::new(m), gen: 0, count: 0 });
    let (mut l, mut r) = (vec![0.0; 512], vec![0.0; 512]);
    let n = (secs * SR / 512.0) as usize;
    let t = cpu();
    for _ in 0..n {
        e.render(&mut l, &mut r);
    }
    (cpu() - t) / (n as f64 * 512.0 / SR) * 100.0
}

fn one(voice: Value, extra: Value) -> Arrangement {
    let mut t = json!({ "id": "t", "level": 0.8 });
    for (k, v) in extra.as_object().unwrap() {
        t[k] = v.clone();
    }
    parse_arrangement(&json!({ "bpm": 120, "length_beats": 16, "tracks": [t], "clips": [{ "track": "t", "start": 0, "length_beats": 16, "pattern": { "steps": 16, "voices": [voice] } }] })).unwrap()
}

fn main() {
    lite_studio_core::dsp::util::denormals_off();
    let chord: Vec<Value> = (0..4).flat_map(|b| [0, 4, 7].map(|d| json!({ "step": b * 4, "length": 4, "degree": d, "octave": -1 }))).collect();
    println!("percent of one core, 8 s of playback, a chord a beat (drums: a hit a beat)");
    let empty = one(json!({ "kind": "kick", "rhythm": "" }), json!({}));
    // One part over and over, for a profiler: `studio-bench only pad`.
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "only") {
        let a = match args[1].as_str() {
            "desk" => {
                let mut a = parse_arrangement(&serde_json::from_str(include_str!("../tests/data/song.json")).unwrap()).unwrap();
                a.clips.truncate(1);
                a.clips[0].pattern.voices.truncate(1);
                a
            }
            k if EFFECT_KINDS.contains(&k) => one(json!({ "kind": "kick", "rhythm": "e4,0" }), json!({ "fx": [{ "kind": k }] })),
            k => one(json!({ "kind": k, "rhythm": "e4,0", "notes": chord }), json!({})),
        };
        println!("{:.2}", cost(a, 60.0));
        return;
    }
    let base = cost(empty.clone(), 8.0);
    println!("{:12} {base:6.2}", "desk alone");
    for k in KINDS {
        if matches!(*k, "grid" | "sampler" | "sfkit") {
            continue;
        }
        let v = json!({ "kind": k, "rhythm": "e4,0", "notes": if *k == "drumkit" { json!([]) } else { json!(chord) } });
        println!("{k:12} {:6.2}", cost(one(v, json!({})), 8.0) - base);
    }
    let kick = json!({ "kind": "kick", "rhythm": "e4,0" });
    let dry = cost(one(kick.clone(), json!({})), 8.0);
    for k in EFFECT_KINDS {
        println!("+{k:11} {:6.2}", cost(one(kick.clone(), json!({ "fx": [{ "kind": k }] })), 8.0) - dry);
    }
    println!("{:12} {:6.2}", "reverb send", cost(one(kick.clone(), json!({ "sends": { "reverb": 0.3, "delay": 0 } })), 8.0) - dry);
    println!("{:12} {:6.2}", "delay send", cost(one(kick, json!({ "sends": { "reverb": 0, "delay": 0.3 } })), 8.0) - dry);
    let song = parse_arrangement(&serde_json::from_str(include_str!("../tests/data/song.json")).unwrap()).unwrap();
    println!("{:12} {:6.2}", "song.json", cost(song.clone(), 15.0));
    for t in &song.tracks {
        let mut a = song.clone();
        a.clips.retain(|c| c.track == t.id);
        println!("  {:10} {:6.2}", t.id, cost(a, 15.0));
    }
    let mut a = song;
    a.clips.clear();
    println!("  {:10} {:6.2}", "no clips", cost(a, 15.0));
}
