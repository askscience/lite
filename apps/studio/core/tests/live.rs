//! Live playback measured by numbers: the engine of the audio thread run by
//! hand, compared with the offline render and with what the notes say.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use lite_studio_core::audio::NoAudio;
use lite_studio_core::clip::{ClipPlayer, ClipSource};
use lite_studio_core::dj::Key;
use lite_studio_core::engine::{parse_arrangement, parse_config, pattern_arrangement, strike, Arrangement, AutomationLane, AutomationPoint, Strike};
use lite_studio_core::live::{Cmd, Deck, LiveEngine, Mixer, MixerSpec, Param, Preview, Trash};
use lite_studio_core::mix::{render_mix, MixOptions};
use lite_studio_core::ring::{ring, Consumer};
use lite_studio_core::strip::{Chain, Master};
use serde_json::json;

const SR: f64 = 44_100.0;

/// Counts what a thread allocates or frees while it is told to.
struct Watch;
thread_local!(static COUNT: Cell<Option<u32>> = const { Cell::new(None) });
fn note() {
    let _ = COUNT.try_with(|c| c.set(c.get().map(|n| n + 1)));
}
// SAFETY: every call goes to the system allocator as it came.
unsafe impl GlobalAlloc for Watch {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        note();
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        note();
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        note();
        System.realloc(p, l, n)
    }
}
#[global_allocator]
static WATCH: Watch = Watch;

fn allocations(f: impl FnOnce()) -> u32 {
    COUNT.with(|c| c.set(Some(0)));
    f();
    COUNT.with(|c| c.replace(None)).unwrap()
}

fn song() -> Arrangement {
    let mut a = parse_arrangement(&serde_json::from_str(include_str!("data/song.json")).unwrap()).unwrap();
    // Shorter, for a debug build: every kind of thing is in the first bars.
    a.length_beats = 12.0;
    a.clips.retain(|c| c.start < 12.0);
    for c in &mut a.clips {
        c.length_beats = Some(c.length_beats.unwrap_or(4.0).min(12.0 - c.start));
    }
    a
}

fn mixer(a: &Arrangement, beat: f64, looped: bool) -> Box<Mixer> {
    Box::new(Mixer::new(&MixerSpec { arr: a, sr: SR, beat, preroll: 3.0, looped, live: true, slots: None, stems: None, tracks: None, resolver: &NoAudio }).unwrap())
}

fn engine() -> (LiveEngine, Consumer<Trash>) {
    lite_studio_core::dsp::util::denormals_off();
    let (tx, rx) = ring(1024);
    (LiveEngine::new(SR, tx), rx)
}

/// Renders `n` frames in chunks of an odd size, as a device might ask.
fn run(e: &mut LiveEngine, n: usize) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
    for (a, b) in l.chunks_mut(231).zip(r.chunks_mut(231)) {
        e.render(a, b);
    }
    [l, r]
}

fn rms(x: &[f32]) -> f64 {
    (x.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / x.len().max(1) as f64).sqrt()
}

fn db(x: f64) -> f64 {
    20.0 * x.max(1e-12).log10()
}

/// The first frame louder than `at`.
fn onset(x: &[f32], at: f32) -> usize {
    x.iter().position(|v| v.abs() > at).expect("something sounds")
}

fn tone_level(x: &[f32], hz: f64) -> f64 {
    let (mut re, mut im) = (0.0, 0.0);
    for (n, s) in x.iter().enumerate() {
        let a = std::f64::consts::TAU * hz * n as f64 / SR;
        re += *s as f64 * a.cos();
        im += *s as f64 * a.sin();
    }
    2.0 * (re * re + im * im).sqrt() / x.len() as f64
}

#[test]
fn what_is_heard_is_what_is_exported() {
    let mut a = song();
    a.tracks[3].automation.lanes.push(AutomationLane { param: "voice.0.poly".into(), points: vec![AutomationPoint { beat: 0.0, value: 1.0 }, AutomationPoint { beat: 6.0, value: 6.0 }, AutomationPoint { beat: 10.0, value: 2.0 }], hidden: false, ..Default::default() });
    for normalize in [false, true] {
        heard_is_exported(&a, normalize);
    }
}

fn heard_is_exported(a: &Arrangement, normalize: bool) {
    let out = render_mix(a, &NoAudio, &MixOptions { stems: false, normalize }).unwrap();
    let (mut e, _t) = engine();
    let master = Master::new(a, SR).unwrap();
    let late = master.latency();
    e.command(Cmd::Master(Box::new(master)));
    run(&mut e, 2048); // the master section changes over
    e.command(Cmd::Trim(out.trim_db));
    e.command(Cmd::Play { mixer: mixer(a, 0.0, false), gen: 0, count: 0 });
    let n = out.master.frames.min((14.0 * SR * 60.0 / a.bpm) as usize);
    let live = run(&mut e, n + late);
    for (ch, want) in out.master.channels.iter().enumerate() {
        let worst = live[ch][late..].iter().zip(want).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        // The trim is a decibel figure on the way: a rounding of the last bit.
        let most = if normalize { 1e-5 } else { 0.0 };
        assert!(worst <= most, "normalize {normalize}, channel {ch}: differs by {worst}");
    }
    assert!(rms(&live[0]) > 0.02);
}

#[test]
fn the_audio_thread_never_allocates() {
    let mut a = song();
    a.tracks[2].automation.lanes.push(AutomationLane { param: "voice.0.unison".into(), points: vec![AutomationPoint { beat: 0.0, value: 1.0 }, AutomationPoint { beat: 12.0, value: 7.0 }], hidden: false, ..Default::default() });
    a.tracks[3].automation.lanes.push(AutomationLane { param: "voice.0.poly".into(), points: vec![AutomationPoint { beat: 0.0, value: 2.0 }, AutomationPoint { beat: 4.0, value: 24.0 }, AutomationPoint { beat: 12.0, value: 1.0 }], hidden: false, ..Default::default() });
    let (mut e, mut trash) = engine();
    let mut launcher = mixer(&Arrangement { tracks: a.tracks.clone(), ..Arrangement::default() }, 0.0, false);
    launcher.enable_dj();
    let mut boxes = vec![
        Cmd::Launcher(launcher),
        Cmd::Play { mixer: mixer(&a, 0.0, true), gen: 0, count: 0 },
        Cmd::MasterChain(Box::new(Chain::new(&a.master_fx, &[], SR).unwrap())),
        Cmd::Chain { track: 4, chain: Box::new(Chain::new(&a.tracks[4].fx, &a.tracks[4].automation.lanes, SR).unwrap()) },
        Cmd::Metronome(true),
    ];
    let pat = pattern_arrangement(&a.clips[0].pattern);
    boxes.push(Cmd::Preview { which: 0, preview: Box::new(Preview::new(&pat, true, 0.0, SR, &NoAudio).unwrap()), at: None });
    for t in 0..2 {
        let mut p = ClipPlayer::endless(&a.clips[t * 2].pattern, a.bpm, SR).unwrap();
        p.prepare(0, 0);
        boxes.push(Cmd::Launch { track: t as u8, scene: 0, player: Box::new(p) });
    }
    let (mut l, mut r) = (vec![0.0; 256], vec![0.0; 256]);
    let mut left = boxes.into_iter();
    let keys = ["cutoff", "level", "pan", "attack", "res"];
    let n = allocations(|| {
        // Two seconds, with everything arriving on the way.
        for i in 0..344usize {
            if let Some(c) = left.next() {
                e.command(c);
            }
            let k = keys[i % keys.len()];
            e.command(Cmd::Param(Deck::Arranger, Param::Voice { slot: (i % 6) as u16, voice: 0, key: k, v: 0.3 + (i % 7) as f64 * 0.1 }));
            e.command(Cmd::Param(Deck::Arranger, Param::Level { track: (i % 5) as u8, v: 0.5 }));
            e.command(Cmd::Param(Deck::Arranger, Param::TrackFx { track: 4, slot: 0, key: "cutoff", v: 500.0 + i as f64 }));
            e.command(Cmd::Param(Deck::Arranger, Param::Open { track: 1, on: i % 40 < 20 }));
            if i == 200 {
                e.command(Cmd::Stop { gen: 1 });
                e.command(Cmd::PreviewStop { which: 0 });
                e.command(Cmd::LaunchStop { track: 0, now: false });
            }
            // The live effects, every one of them, on and off.
            let v = if i % 80 < 40 { 0.8 } else { 0.0 };
            for key in [Key::Filter, Key::Echo, Key::Reverb, Key::Gate, Key::LowCut, Key::Repeat, Key::Reverse, Key::Freeze] {
                e.command(Cmd::Dj { track: (i % 2) as u8, key, v });
            }
            for key in [Key::MasterFilter, Key::TapeStop, Key::Riser, Key::Crossfade] {
                e.command(Cmd::Dj { track: 0, key, v });
            }
            e.command(Cmd::Quant(if i % 100 < 50 { 4.0 } else { 1.0 }));
            if i == 100 {
                e.command(Cmd::DjDrop);
            }
            e.render(&mut l, &mut r);
        }
    });
    drop(left);
    assert_eq!(n, 0, "allocations or frees while rendering");
    let mut out = 0;
    while trash.pop().is_some() {
        out += 1;
    }
    assert!(out >= 4, "what is done with comes back: {out}");
}

#[test]
fn playing_from_the_middle_sounds_like_getting_there() {
    let a = song();
    let whole = render_mix(&a, &NoAudio, &MixOptions { stems: false, normalize: false }).unwrap();
    let (mut e, _t) = engine();
    let master = Master::new(&a, SR).unwrap();
    let late = master.latency();
    e.command(Cmd::Master(Box::new(master)));
    run(&mut e, 2048);
    let spb = SR * 60.0 / a.bpm;
    e.command(Cmd::Play { mixer: mixer(&a, 5.3, false), gen: 0, count: 0 });
    let n = (4.0 * spb) as usize;
    let live = run(&mut e, n + late);
    let from = (5.3 * spb).round() as usize;
    // The echoes and the notes held over the start point are there: beat by
    // beat the level is the same (oscillator phases are not).
    for b in 0..4 {
        let (s, t) = ((b as f64 * spb) as usize, ((b + 1) as f64 * spb) as usize);
        let (got, want) = (rms(&live[0][late + s..late + t]), rms(&whole.master.channels[0][from + s..from + t]));
        assert!((db(got) - db(want)).abs() < 1.0, "beat {b}: {:.2} dB, want {:.2} dB", db(got), db(want));
    }
}

/// One pattern on one plain track, no effects.
fn plain(bpm: f64, len: f64, clips: serde_json::Value) -> Arrangement {
    parse_arrangement(&json!({ "bpm": bpm, "length_beats": len, "master": 1.0, "tracks": [{ "id": "t", "level": 1.0 }], "clips": clips })).unwrap()
}

fn sine(notes: serde_json::Value) -> serde_json::Value {
    json!({ "steps": 16, "voices": [{ "kind": "synthme", "octave": 0, "level": 1.0, "pan": 0.0, "notes": notes,
        "synth": { "o1w": 0, "a_level": 1.0, "b_level": 0, "cutoff": 20000, "res": 0.7, "drive": 1, "keytrack": 0, "analog": 0, "attack": 0.001, "decay": 0.05, "sustain": 1.0, "release": 0.02, "vel_amp": 0, "vel_filter": 0 } }] })
}

#[test]
fn notes_have_their_pitch_level_and_time() {
    // A4, then E5, a beat each, at 120 BPM.
    let a = plain(120.0, 4.0, json!([{ "track": "t", "start": 1, "pattern": sine(json!([
        { "step": 0, "length": 4, "degree": 0, "octave": 0 }, { "step": 6, "length": 4, "degree": 7, "octave": 0 }])) }]));
    let (mut e, _t) = engine();
    e.command(Cmd::Param(Deck::Arranger, Param::Master { key: "master", v: 1.0 }));
    run(&mut e, 4096);
    e.command(Cmd::Play { mixer: mixer(&a, 0.0, false), gen: 0, count: 0 });
    let [l, _] = run(&mut e, (4.0 * SR) as usize);
    let late = Master::new(&a, SR).unwrap().latency();
    let beat = (SR / 2.0) as usize;
    let at = onset(&l, 0.005);
    assert!((beat + late..beat + late + 40).contains(&at), "the first note starts at {at}");
    // The second one 1.5 beats later, to the sample's neighbourhood.
    let gap = beat + late + beat * 5 / 4;
    assert!(l[gap..gap + 1000].iter().all(|x| x.abs() < 1e-4), "silent between the notes");
    let second = gap + onset(&l[gap..], 0.005);
    assert!((beat + late + beat * 3 / 2..beat + late + beat * 3 / 2 + 40).contains(&second), "the second note starts at {second}");
    let mid = |s: usize| s + 4410..s + 4410 + 8820;
    let (a4, e5) = (440.0, 440.0 * 2f64.powf(7.0 / 12.0));
    let (la, le) = (tone_level(&l[mid(at)], a4), tone_level(&l[mid(second)], e5));
    // Half amplitude per voice by design (synth.rs), nothing else but the tone.
    assert!((db(la) - db(0.5)).abs() < 0.3, "A4 at {:.2} dB", db(la));
    assert!((db(le) - db(la)).abs() < 0.1, "E5 at {:.2} dB", db(le));
    // The pitch, from the zero crossings of a fifth of a second.
    let x = &l[mid(at)];
    let zeros: Vec<f64> = (1..x.len()).filter(|&i| x[i - 1] < 0.0 && x[i] >= 0.0).map(|i| i as f64 - x[i] as f64 / (x[i] - x[i - 1]) as f64).collect();
    let hz = (zeros.len() - 1) as f64 * SR / (zeros[zeros.len() - 1] - zeros[0]);
    assert!((1200.0 * (hz / a4).log2()).abs() < 0.5, "A4 at {hz:.3} Hz");
    for hz in [a4 * 2.0, a4 * 3.0] {
        let x = tone_level(&l[mid(at)], hz);
        assert!(db(x) < db(la) - 30.0, "{hz:.0} Hz at {:.1} dB", db(x));
    }
}

#[test]
fn faders_pans_and_mutes_do_what_they_say() {
    let a = plain(120.0, 16.0, json!([{ "track": "t", "start": 0, "length_beats": 16, "pattern": sine(json!([{ "step": 0, "length": 16, "degree": 0, "octave": 0 }])) }]));
    let (mut e, _t) = engine();
    e.command(Cmd::Play { mixer: mixer(&a, 0.0, false), gen: 0, count: 0 });
    run(&mut e, 22_050);
    let level = |e: &mut LiveEngine, p: Option<Param>| {
        if let Some(p) = p {
            e.command(Cmd::Param(Deck::Arranger, p));
        }
        run(e, 4410);
        let [l, r] = run(e, 4410);
        (db(rms(&l)), db(rms(&r)))
    };
    let (l0, r0) = level(&mut e, None);
    assert!((l0 - r0).abs() < 1e-3);
    let (l, _) = level(&mut e, Some(Param::Level { track: 0, v: 0.5 }));
    assert!((l - l0 + 6.02).abs() < 0.05, "half is -6 dB: {:.2}", l - l0);
    let (l, r) = level(&mut e, Some(Param::Pan { track: 0, v: 1.0 }));
    assert!(l < -90.0 && r > l0 - 6.02, "all on the right: {l:.1} {r:.1}");
    let (l, r) = level(&mut e, Some(Param::Open { track: 0, on: false }));
    assert!(l < -90.0 && r < -90.0, "muted: {l:.1} {r:.1}");
    assert_eq!(e.take_peak(Deck::Arranger, 0) < 1.0, true);
    // Opened again in the middle of the note: it sounds.
    level(&mut e, Some(Param::Pan { track: 0, v: 0.0 }));
    let (l, _) = level(&mut e, Some(Param::Open { track: 0, on: true }));
    assert!((l - l0 + 6.02).abs() < 0.3, "back: {:.2}", l - l0);
}

#[test]
fn the_loop_comes_round_on_time() {
    let a = plain(120.0, 4.0, json!([{ "track": "t", "start": 0, "length_beats": 4, "pattern": sine(json!([
        { "step": 0, "length": 2, "degree": 0, "octave": 0 }, { "step": 12, "length": 4, "degree": 7, "octave": 0 }])) }]));
    let (mut e, _t) = engine();
    e.command(Cmd::Play { mixer: mixer(&a, 0.0, true), gen: 0, count: 0 });
    let pass = (2.0 * SR) as usize;
    let [l, _] = run(&mut e, pass * 3);
    let late = Master::new(&a, SR).unwrap().latency();
    for p in 0..3 {
        let s = p * pass + late;
        let got = tone_level(&l[s + 2000..s + 8000], 440.0);
        assert!((db(got) - db(tone_level(&l[late + 2000..late + 8000], 440.0))).abs() < 0.2, "pass {p}: {:.1} dB", db(got));
        // The note before the loop's end stops there: no E5 over the A4.
        assert!(db(tone_level(&l[s + 4410..s + 10_410], 440.0 * 2f64.powf(7.0 / 12.0))) < -40.0, "pass {p}");
    }
    assert_eq!(e.telemetry().loop_end, pass as u64);
}

#[test]
fn an_edited_clip_takes_over_without_a_seam() {
    let a = plain(120.0, 16.0, json!([{ "track": "t", "start": 0, "length_beats": 16, "pattern": { "steps": 16, "voices": [
        { "kind": "kick", "rhythm": "e4,0" }, { "kind": "bass", "rhythm": "x.x.x.x.x.x.x.x.", "octave": -2 }] } }]));
    let play = |swap: Option<Arrangement>| {
        let (mut e, _t) = engine();
        e.command(Cmd::Play { mixer: mixer(&a, 0.0, false), gen: 0, count: 0 });
        let mut out = run(&mut e, 231 * 200);
        if let Some(b) = swap {
            let at = e.telemetry().clock + 3000;
            let mut p = ClipPlayer::new(&ClipSource { clip: &b.clips[0], lanes: &[], audio: None }, 120.0, SR).unwrap();
            // Rendered from its beginning up to the point it takes over.
            p.prepare(at as i64, at as usize);
            e.command(Cmd::Clip { deck: Deck::Arranger, slot: 0, track: 0, player: Some(Box::new(p)), at, tag: 0 });
        }
        for (o, x) in out.iter_mut().zip(run(&mut e, 44_100)) {
            o.extend(x);
        }
        out
    };
    let (plain, same) = (play(None), play(Some(a.clone())));
    let worst = plain[0].iter().zip(&same[0]).map(|(x, y)| (x - y).abs()).fold(0.0f32, f32::max);
    assert!(worst < 1e-5, "the same clip again changes nothing: {worst}");
    let mut b = a.clone();
    b.clips[0].pattern.voices.truncate(1);
    let edited = play(Some(b));
    let cut = 231 * 200;
    assert!(plain[0][..cut] == edited[0][..cut]);
    // The bass is gone a crossfade after the swap, the kick is not.
    let hop = |x: &[f32]| x.windows(2).map(|w| (w[1] - w[0]).abs()).fold(0.0f32, f32::max);
    assert!(hop(&edited[0][cut..cut + 6000]) <= hop(&plain[0]) * 1.2, "no click");
    assert!(rms(&edited[0][cut + 10_000..]) < rms(&plain[0][cut + 10_000..]));
}

#[test]
fn a_late_or_misplaced_clip_comes_back() {
    let a = song();
    let (mut e, mut trash) = engine();
    e.command(Cmd::Play { mixer: mixer(&a, 0.0, false), gen: 0, count: 0 });
    run(&mut e, 5000);
    let mut p = ClipPlayer::new(&ClipSource { clip: &a.clips[0], lanes: &[], audio: None }, a.bpm, SR).unwrap();
    p.prepare(100, 0);
    e.command(Cmd::Clip { deck: Deck::Arranger, slot: 0, track: 0, player: Some(Box::new(p)), at: 100, tag: 3 });
    assert!(matches!(trash.pop(), Some(Trash::LateClip { slot: 0, tag: 3, .. })));
}

#[test]
fn loops_launch_on_the_bar_and_stop_on_it() {
    let hit = parse_config(&json!({ "bpm": 120, "steps": 16, "voices": [{ "kind": "rim", "rhythm": "x..............." }] })).unwrap();
    let deck = parse_arrangement(&json!({ "bpm": 120, "tracks": [{ "id": "a", "level": 1.0 }, { "id": "b", "level": 1.0 }], "clips": [] })).unwrap();
    let (mut e, _t) = engine();
    let player = || {
        let mut p = ClipPlayer::endless(&hit, 120.0, SR).unwrap();
        p.prepare(0, 0);
        Box::new(p)
    };
    e.command(Cmd::Launcher(mixer(&deck, 0.0, false)));
    e.command(Cmd::Launch { track: 0, scene: 2, player: player() });
    let bar = (2.0 * SR) as usize;
    let first = run(&mut e, 30_000);
    assert!(onset(&first[0], 0.01) < 300, "the first launch starts at once");
    assert_eq!(e.launch_state(0), (3, 0, false));
    e.command(Cmd::Launch { track: 1, scene: 0, player: player() });
    assert_eq!(e.launch_state(1), (0, 1, true));
    e.command(Cmd::LaunchStop { track: 0, now: false });
    let next = run(&mut e, 2 * bar);
    let quiet = bar - 30_000;
    assert!(next[0][..quiet - 10].iter().all(|x| x.abs() < 0.01), "nothing before the bar");
    let at = onset(&next[0], 0.01);
    assert!((quiet..quiet + 300).contains(&at), "the bar is at {quiet}, the sound at {at}");
    assert_eq!((e.launch_state(0), e.launch_state(1)), ((0, 0, false), (1, 0, false)));
    e.command(Cmd::LaunchStopAll);
    run(&mut e, bar);
    assert!(!e.telemetry().launcher && e.is_idle());
}

#[test]
fn the_metronome_marks_the_beats() {
    let a = plain(120.0, 8.0, json!([]));
    let (mut e, _t) = engine();
    e.command(Cmd::Metronome(true));
    e.command(Cmd::Play { mixer: mixer(&a, 0.0, true), gen: 0, count: 0 });
    let [l, _] = run(&mut e, (4.0 * SR) as usize);
    let late = Master::new(&a, SR).unwrap().latency();
    for b in 0..8 {
        let s = b * 22_050 + late;
        let hz = if b % 4 == 0 { 1760.0 } else { 880.0 };
        let on = tone_level(&l[s..s + 1500], hz);
        assert!(db(on) > -30.0, "beat {b} at {:.1} dB", db(on));
        assert!(rms(&l[s + 6000..s + 20_000]) < 1e-3, "silent after beat {b}");
    }
}

#[test]
fn an_unplugged_engine_goes_quiet() {
    let (mut e, _t) = engine();
    let p = parse_config(&json!({ "bpm": 240, "steps": 4, "voices": [{ "kind": "hat", "rhythm": "x..." }] })).unwrap();
    e.command(Cmd::Preview { which: 1, preview: Box::new(Preview::new(&pattern_arrangement(&p), false, 0.0, SR, &NoAudio).unwrap()), at: None });
    assert!(!e.is_idle());
    run(&mut e, (6.0 * SR) as usize);
    assert!(e.is_idle(), "a preview ends by itself");
    assert!(run(&mut e, 1000)[0].iter().all(|x| *x == 0.0));
}

#[test]
fn a_launched_loop_has_its_own_master_section() {
    let pattern = |fx: serde_json::Value| parse_config(&json!({ "bpm": 120, "steps": 16, "fx": fx, "voices": [{ "kind": "rim", "rhythm": "x...x...x...x..." }] })).unwrap();
    let play = |fx: serde_json::Value| {
        let deck = parse_arrangement(&json!({ "bpm": 120, "tracks": [{ "id": "a", "level": 1.0 }], "clips": [] })).unwrap();
        let (mut e, _t) = engine();
        e.command(Cmd::Launcher(mixer(&deck, 0.0, false)));
        let mut p = ClipPlayer::endless(&pattern(fx), 120.0, SR).unwrap();
        p.prepare(0, 0);
        e.command(Cmd::Launch { track: 0, scene: 0, player: Box::new(p) });
        run(&mut e, (6.0 * SR) as usize)
    };
    let plain = play(json!({}));
    let quiet = play(json!({ "master_gain": 0.5 }));
    // Half as loud, and on the same frames: the limiter's look-ahead is made
    // up for.
    let (a, b) = (rms(&plain[0]), rms(&quiet[0]));
    assert!((db(b / a) + 6.02).abs() < 0.1, "{:.2} dB", db(b / a));
    assert!((onset(&plain[0], 0.01) as i64 - onset(&quiet[0], 0.005) as i64).abs() <= 1);
    // Beat for beat to the end, over the loop's seams.
    let beat = (SR / 2.0) as usize;
    for k in 0..11 {
        let (s, t) = (k * beat + 100, (k + 1) * beat);
        assert!((db(rms(&quiet[0][s..t]) / rms(&plain[0][s..t])) + 6.02).abs() < 0.6, "beat {k}");
    }
    // A loudness target.
    let loud = play(json!({ "loudness": -20.0 }));
    let ch: Vec<&[f32]> = loud.iter().map(|x| &x[88_200..]).collect();
    let lufs = lite_studio_core::dsp::loudness::measure(&ch, SR).integrated_lufs;
    assert!((lufs + 20.0).abs() < 1.5, "{lufs:.1} LUFS");
}

/* ── note effects ── */

/// A chord held for three beats, arpeggiated with an echo.
fn arpeggio() -> serde_json::Value {
    let mut p = sine(json!([{ "step": 0, "length": 12, "degree": 0 }, { "step": 0, "length": 12, "degree": 4 }, { "step": 0, "length": 12, "degree": 7 }]));
    p["swing"] = json!(0.5);
    p["voices"][0]["midi"] = json!([{ "kind": "arp", "params": { "rate": 14, "octaves": 2, "mode": 5 } }, { "kind": "echo", "params": { "count": 4, "time": 10 } }]);
    p
}

#[test]
fn an_arpeggio_is_heard_as_it_is_exported() {
    let a = plain(130.0, 12.0, json!([{ "track": "t", "start": 1, "length_beats": 10, "pattern": arpeggio() }]));
    heard_is_exported(&a, false);
}

#[test]
fn an_endless_loop_keeps_its_echoes_from_the_second_pass_on() {
    let mut p = sine(json!([{ "step": 14, "length": 1, "degree": 0 }]));
    p["voices"][0]["midi"] = json!([{ "kind": "echo", "params": { "count": 1, "time": 6 } }]);
    let mut c = ClipPlayer::endless(&parse_config(&p).unwrap(), 120.0, SR).unwrap();
    c.prepare(0, 0);
    let n = (2.0 * SR) as usize * 3;
    let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
    c.pull(i64::MAX, &mut l, &mut r);
    // The echo falls on the second eighth of the pass after.
    let sixteenth = (SR / 8.0) as usize;
    let level = |pass: usize, step: usize| rms(&l[pass * 16 * sixteenth + step * sixteenth..][..sixteenth]);
    assert!(level(0, 2) < 1e-6 && level(0, 14) > 0.05);
    for pass in [1, 2] {
        assert!(level(pass, 2) > 0.05 && level(pass, 6) < 1e-4, "pass {pass}");
    }
}

#[test]
fn a_chord_held_by_hand_arpeggiates_with_the_song() {
    let mut a = plain(120.0, 64.0, json!([{ "track": "t", "start": 0, "length_beats": 1, "pattern": sine(json!([])) }]));
    a.tracks[0].level = 1.0;
    let play = parse_config(&{
        let mut p = sine(json!([]));
        p["voices"][0]["midi"] = json!([{ "kind": "arp", "params": { "rate": 9, "restart": 1, "gate": 0.5 } }]);
        p
    })
    .unwrap();
    let (mut e, mut trash) = engine();
    let hand = |play| Cmd::Hand(Some((Box::new(Mixer::hand(&a, 0, Some(play), None, SR, &NoAudio).unwrap()), 0)));
    e.command(hand(&play));
    let late = Master::new(&a, SR).unwrap().latency();
    e.command(Cmd::Play { mixer: mixer(&a, 0.0, false), gen: 0, count: 0 });
    // A little after the first beat.
    run(&mut e, 10_000);
    let mut again = Some(hand(&play));
    let keys = [69, 73, 76].map(|k| strike(&play.voices[0], "edo12", 440.0, k, 0.8));
    let eighth = (SR / 4.0) as usize;
    let mut out = Vec::new();
    let (mut l, mut r) = (vec![0.0; 256], vec![0.0; 256]);
    out.reserve(eighth * 12);
    let n = allocations(|| {
        for k in keys {
            e.command(Cmd::Strike(k));
        }
        while out.len() < eighth * 10 {
            // Its instrument is built again meanwhile: the keys stay down.
            if out.len() > eighth * 5 {
                again.take().into_iter().for_each(|c| e.command(c));
            }
            e.render(&mut l, &mut r);
            out.extend_from_slice(&l);
        }
    });
    assert_eq!(n, 0, "allocations or frees while playing");
    // From the next eighth of the song on, one note of the chord on each.
    let first = eighth + late - 10_000;
    assert!(rms(&out[..first - 64]) < 1e-5);
    for i in 0..9 {
        let from = first + i * eighth;
        assert!(rms(&out[from + 500..from + eighth / 2 - 500]) > 0.05, "note {i}");
        assert!(rms(&out[from + eighth / 2 + 2500..from + eighth - 500]) < 1e-3, "after note {i}");
    }
    let hz = |i: usize| [440.0, 440.0 * 2f64.powf(4.0 / 12.0), 440.0 * 2f64.powf(7.0 / 12.0)].map(|hz| (tone_level(&out[first + i * eighth + 500..first + i * eighth + 5000], hz) * 100.0) as i32);
    assert!((0..3).all(|i| hz(i).iter().max() == hz(i).get((i + 1) % 3)), "{:?}", [hz(0), hz(1), hz(2)]);
    for k in keys {
        e.command(Cmd::Strike(Strike { on: false, ..k }));
    }
    run(&mut e, eighth);
    assert!(rms(&run(&mut e, eighth * 2)[0]) < 1e-5);
    while trash.pop().is_some() {}
}
