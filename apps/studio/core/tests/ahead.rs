//! Playback from recordings rendered ahead, measured by numbers: the same
//! samples as the export, on machines made slow on purpose.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use lite_audio::sink::Spec;
use lite_studio_core::audio::NoAudio;
use lite_studio_core::clip::{clip_seed, ClipPlayer};
use lite_studio_core::engine::{parse_arrangement, Arrangement};
use lite_studio_core::live::{Cmd, Deck, LiveEngine, Mixer, MixerSpec};
use lite_studio_core::mix::{render_mix, MixOptions};
use lite_studio_core::ring::ring;
use lite_studio_core::rt::{LaunchSet, Player, Tuning};
use lite_studio_core::stem::{ClipRecipe, Pool, Recipe, TrackRecipe, Stem, Store, Want};
use lite_studio_core::strip::Master;
use lite_studio_core::wav::decode_wav;

const SR: f64 = 44_100.0;

/// One test at a time: each of them is about having the processor's time.
static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());

struct Tmp(PathBuf, #[allow(dead_code)] std::sync::MutexGuard<'static, ()>);
impl Tmp {
    fn new(name: &str) -> Tmp {
        let alone = ALONE.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("lite-studio-ahead-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d, alone)
    }
}
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs `f` until the machine gave it the time it is about. `false`: the
/// renderers were starved by other programs (a clip fell back to live, or ran
/// dry), which says nothing about the sound.
fn undisturbed(mut f: impl FnMut() -> bool) {
    assert!((0..8).any(|_| f()), "this machine is too busy to tell");
}

fn wait(what: &str, secs: u64, mut f: impl FnMut() -> bool) {
    // Longer where many programs share the processors.
    let most = Duration::from_secs(secs).mul_f64(lite_studio_core::ahead::free_share().powi(-2).min(10.0));
    let t = Instant::now();
    while !f() {
        assert!(t.elapsed() < most, "waited too long: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn song(beats: f64) -> Arrangement {
    let mut a = parse_arrangement(&serde_json::from_str(include_str!("data/song.json")).unwrap()).unwrap();
    a.length_beats = beats;
    a.clips.retain(|c| c.start < beats);
    for (i, c) in a.clips.iter_mut().enumerate() {
        c.uid = i as u32 + 1;
        c.length_beats = Some(c.length_beats.unwrap_or(4.0).min(beats - c.start));
    }
    a
}

fn recipe(a: &Arrangement, i: usize) -> Arc<Recipe> {
    let c = &a.clips[i];
    let t = a.tracks.iter().find(|t| t.id == c.track).unwrap();
    Arc::new(Recipe::Clip(ClipRecipe::of_clip(c, &t.automation.lanes, a.bpm, clip_seed(&c.track), SR).unwrap()))
}

fn render(e: &mut LiveEngine, n: usize) -> [Vec<f32>; 2] {
    let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
    for (a, b) in l.chunks_mut(231).zip(r.chunks_mut(231)) {
        e.render(a, b);
    }
    [l, r]
}

#[test]
fn recordings_sound_like_the_export_to_the_last_bit() {
    let t = Tmp::new("bits");
    let a = song(12.0);
    let pool = Pool::new(Store::new(t.0.clone(), Some(200_000_000)));
    pool.want((0..a.clips.len()).map(|i| Want { recipe: recipe(&a, i), due: i as f64 }).collect());
    wait("the stems", 300, || !pool.is_busy());
    let stems: Vec<Arc<Stem>> = (0..a.clips.len()).map(|i| pool.store().get(recipe(&a, i).key()).expect("rendered")).collect();
    let out = render_mix(&a, &NoAudio, &MixOptions { stems: false, normalize: false }).unwrap();
    // An export that takes the clips from there is the same one (longer by a
    // beat, so that nothing of the first is found again).
    let mut b = a.clone();
    b.length_beats += 1.0;
    let plain = render_mix(&b, &NoAudio, &MixOptions { stems: false, normalize: false }).unwrap();
    lite_studio_core::mix::use_recordings(t.0.clone());
    b.length_beats += 1.0;
    let quick = render_mix(&b, &NoAudio, &MixOptions { stems: false, normalize: false }).unwrap();
    assert!(plain.master.channels[0].iter().zip(&quick.master.channels[0]).all(|(x, y)| x == y));
    let n = out.master.frames;
    let late = Master::new(&a, SR).unwrap().latency();
    let tracks: Vec<Arc<Recipe>> = a
        .tracks
        .iter()
        .map(|t| {
            let clips = (0..a.clips.len()).filter(|i| a.clips[*i].track == t.id).map(|i| (a.clips[i].clone(), Some(recipe(&a, i).key()))).collect();
            Arc::new(Recipe::Track(TrackRecipe::new(t, clips, a.bpm, SR, Arc::new(NoAudio))))
        })
        .collect();
    pool.want(tracks.iter().map(|t| Want { recipe: t.clone(), due: 0.0 }).collect());
    wait("the tracks", 300, || !pool.is_busy());
    let whole: Vec<Arc<Stem>> = tracks.iter().map(|t| pool.store().get(t.key()).expect("rendered")).collect();
    // From recordings all along; live, moving to them on the way; half and
    // half; whole tracks with their inserts; and moving to those.
    for plan in 0..5 {
        lite_studio_core::dsp::util::denormals_off();
        let (tx, _trash) = ring(1024);
        let mut e = LiveEngine::new(SR, tx);
        e.command(Cmd::Master(Box::new(Master::new(&a, SR).unwrap())));
        render(&mut e, 2048);
        let of = |i: usize| (plan == 0 || plan == 2 && i % 2 == 0).then(|| stems[i].clone());
        let track = |i: usize| (plan == 3).then(|| whole[i].clone());
        let m = Mixer::new(&MixerSpec { arr: &a, sr: SR, beat: 0.0, preroll: 3.0, looped: false, live: true, slots: None, stems: Some(&of), tracks: Some(&track), resolver: &NoAudio }).unwrap();
        e.command(Cmd::Play { mixer: Box::new(m), gen: 0, count: 0 });
        let mut got = render(&mut e, 0);
        while got[0].len() < n + late {
            if plan > 0 && got[0].len() < 230_000 {
                let i = got[0].len() / 23_000;
                if let Some(s) = stems.get(i) {
                    let at = e.telemetry().clock + 1000;
                    let mut p = ClipPlayer::recorded(s.clone(), &a.clips[i], a.bpm, SR);
                    p.prepare(at as i64, 0);
                    let track = a.tracks.iter().position(|t| t.id == a.clips[i].track).unwrap() as u8;
                    e.command(Cmd::Clip { deck: Deck::Arranger, slot: i as u16, track, player: Some(Box::new(p)), at, tag: 0 });
                }
            }
            if plan == 4 && got[0].len() < 230_000 {
                let i = got[0].len() / 23_000;
                if let Some(s) = whole.get(i) {
                    let at = e.telemetry().clock + 1700;
                    let mut p = ClipPlayer::recorded(s.clone(), &Default::default(), a.bpm, SR);
                    p.prepare(at as i64, 0);
                    e.command(Cmd::Track { track: i as u8, player: Some(Box::new(p)), chain: None, at, tag: 0 });
                }
            }
            let more = render(&mut e, 23_000.min(n + late - got[0].len()));
            for (g, m) in got.iter_mut().zip(more) {
                g.extend(m);
            }
        }
        for ch in 0..2 {
            let worst = got[ch][late..].iter().zip(&out.master.channels[ch]).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
            assert_eq!(worst, 0.0, "plan {plan}, channel {ch}");
        }
        assert_eq!(e.telemetry().missed, 0);
    }
}

fn wav(p: &Path) -> Vec<Vec<f32>> {
    decode_wav(&std::fs::read(p).unwrap()).unwrap().channels
}

/// The export as a card would get it.
fn as_16_bits(x: &[f32]) -> Vec<f32> {
    x.iter().map(|x| (x * 32767.0).round().clamp(-32768.0, 32767.0) / 32768.0).collect()
}

/// How far what was played (`got`, somewhere after some silence) is from the
/// export, at the most.
fn distance(got: &[f32], want: &[f32]) -> f32 {
    let at = want.iter().position(|x| x.abs() > 0.01).unwrap();
    let from = got.iter().position(|x| x.abs() > 0.009).unwrap() as i64 - at as i64;
    (from - 300..from + 300)
        .filter(|s| *s >= 0 && *s as usize + want.len() <= got.len())
        .map(|s| got[s as usize..].iter().zip(want).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max))
        .fold(f32::MAX, f32::min)
}

/// A song small enough for a debug build.
fn small() -> Arrangement {
    let v = serde_json::json!({ "bpm": 120, "length_beats": 16, "master": 0.8, "fx": { "glue": 0.3 },
        "tracks": [{ "id": "a", "level": 0.8, "sends": { "reverb": 0, "delay": 0.2 } }, { "id": "b", "level": 0.7, "pan": 0.2 }],
        "clips": [
            { "track": "a", "start": 0, "length_beats": 16, "pattern": { "steps": 16, "voices": [{ "kind": "synthme", "notes": [{ "step": 0, "length": 3, "degree": 0 }, { "step": 6, "length": 4, "degree": 3 }], "synth": { "noise": 0.05, "poly": 2 } }] } },
            { "track": "b", "start": 0, "length_beats": 8, "pattern": { "steps": 16, "voices": [{ "kind": "kick", "rhythm": "e4,0" }] } },
            { "track": "b", "start": 8, "length_beats": 8, "pattern": { "steps": 16, "voices": [{ "kind": "kick", "rhythm": "e4,0" }] } }] });
    let mut a = parse_arrangement(&v).unwrap();
    for (i, c) in a.clips.iter_mut().enumerate() {
        c.uid = i as u32 + 1;
    }
    a
}

#[test]
fn a_slow_machine_plays_the_export_from_recordings() {
    undisturbed(|| {
        let t = Tmp::new("slow");
        let out = t.0.join("out.wav");
        let a = small();
        // The first guess says a slow machine: the song is rendered ahead.
        let mut p = Player::new(t.0.clone(), t.0.join("stems"), Spec::File(out.clone(), false), Tuning { speed: 40.0, ..Tuning::slow() });
        p.play(&a, 0.0, false);
        wait("playback", 120, || p.shared.now().playing);
        let mut least = p.shared.recorded();
        wait("the end", 60, || {
            least = least.min(p.shared.recorded());
            p.poll()
        });
        wait("sleep", 20, || p.shared.asleep.load(std::sync::atomic::Ordering::Relaxed));
        let missed = p.shared.missed();
        drop(p);
        if least < 3 || missed > 0 {
            return false;
        }
        let want = render_mix(&a, &NoAudio, &MixOptions { stems: false, normalize: false }).unwrap();
        let got = wav(&out);
        for ch in 0..2 {
            let d = distance(&got[ch], &as_16_bits(&want.master.channels[ch][..(8.0 * SR) as usize]));
            assert_eq!(d, 0.0, "channel {ch}");
        }
        true
    });
}

#[test]
fn a_machine_that_gets_hot_goes_over_to_recordings_and_a_cool_one_renders_none() {
    let t = Tmp::new("hot");
    let stems = t.0.join("stems");
    let files = || std::fs::read_dir(&stems).map(|d| d.count()).unwrap_or(0);
    let a = small();
    let mut p = Player::new(t.0.clone(), stems.clone(), Spec::Null, Tuning { speed: 0.01, chunk: 512, ..Tuning::fast() });
    p.play(&a, 0.0, true);
    wait("playback", 60, || p.shared.now().playing);
    let load = {
        std::thread::sleep(Duration::from_millis(2500));
        p.shared.load()
    };
    // Only a machine with headroom can tell: a debug build on a busy one may
    // have none.
    if load < 0.3 {
        assert_eq!((files(), p.shared.recorded()), (0, 0), "at {load:.2} nothing is rendered ahead");
    }
    // Everything takes longer now, until the load would be about 1.1.
    p.pretend_slow((1.1 / load.max(0.01)) as f64);
    wait("the recordings", 90, || {
        p.poll();
        p.shared.recorded() >= 1
    });
    wait("a lighter load", 30, || {
        p.poll();
        p.shared.load() < 0.8
    });
    // Cool again: what is recorded stays in use, nothing goes back and forth.
    p.pretend_slow(1.0);
    let kept = p.shared.recorded();
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(100));
        p.poll();
        assert!(p.shared.recorded() >= kept);
    }
    p.stop();
    wait("sleep", 20, || p.shared.asleep.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
fn an_edit_too_heavy_to_play_live_takes_over_when_it_is_rendered() {
    undisturbed(edited);
}

fn edited() -> bool {
    let t = Tmp::new("edit");
    let out = t.0.join("out.wav");
    let a = small();
    let mut p = Player::new(t.0.clone(), t.0.join("stems"), Spec::File(out.clone(), false), Tuning { speed: 40.0, ..Tuning::slow() });
    p.play(&a, 0.0, true);
    wait("playback", 120, || p.shared.now().playing);
    let mut b = a.clone();
    b.clips[0].pattern.voices[0].notes.iter_mut().for_each(|n| n.degree += 12);
    p.sync(&b);
    // The new notes are heard, from a recording of them or live.
    std::thread::sleep(Duration::from_millis(500));
    let c = b.clone();
    let new = recipe(&c, 0).key();
    let file = t.0.join("stems").join(format!("{new:032x}.stem"));
    wait("the new recording", 120, || {
        p.poll();
        file.exists()
    });
    std::thread::sleep(Duration::from_millis(3000));
    let missed = p.shared.missed();
    p.stop();
    wait("sleep", 20, || p.shared.asleep.load(std::sync::atomic::Ordering::Relaxed));
    drop(p);
    if missed > 0 {
        return false;
    }
    let x = &wav(&out)[0];
    let level = |x: &[f32], hz: f64| {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, s) in x.iter().enumerate() {
            let w = std::f64::consts::TAU * hz * n as f64 / SR;
            re += *s as f64 * w.cos();
            im += *s as f64 * w.sin();
        }
        2.0 * (re * re + im * im).sqrt() / x.len().max(1) as f64
    };
    let tail = &x[x.len().saturating_sub(6 * 44_100)..];
    let most = |hz: f64| tail.chunks(4410).map(|w| level(w, hz)).fold(0.0, f64::max);
    assert!(most(880.0) > 0.03, "an octave up: {:.3}, the old note {:.3}", most(880.0), most(440.0));
    true
}

#[test]
fn heavy_inserts_are_recorded_with_their_track_and_let_go_for_an_edit() {
    let t = Tmp::new("inserts");
    let mut a = small();
    let fx = serde_json::json!([{ "kind": "reverb", "params": { "mix": 0.3 } }, { "kind": "distortion" }]);
    a.tracks[1].fx = serde_json::from_value(fx).unwrap();
    let out = t.0.join("out.wav");
    let mut p = Player::new(t.0.clone(), t.0.join("stems"), Spec::File(out.clone(), false), Tuning { speed: 4.0, ..Tuning::slow() });
    // Slow enough for the inserts to weigh, whatever this machine is.
    p.pretend_slow(6.0);
    p.play(&a, 0.0, true);
    wait("playback", 120, || p.shared.now().playing);
    let files = || std::fs::read_dir(t.0.join("stems")).unwrap().flatten().filter(|e| e.path().extension().is_some_and(|x| x == "stem")).count();
    // The two patterns, the track.
    wait("the recordings", 120, || {
        p.poll();
        files() >= 3
    });
    std::thread::sleep(Duration::from_millis(700));
    // The insert changes: heard, whether live or from a new recording.
    a.tracks[1].fx[1].params.insert("out".into(), 0.0);
    a.tracks[1].fx[1].params.insert("mix".into(), 1.0);
    p.sync(&a);
    p.shared.take_peak(Deck::Arranger, 1);
    wait("the new sound", 120, || {
        p.poll();
        std::thread::sleep(Duration::from_millis(600));
        p.shared.take_peak(Deck::Arranger, 1) < 1e-3
    });
    assert_eq!(p.shared.missed(), 0);
    p.stop();
    wait("sleep", 20, || p.shared.asleep.load(std::sync::atomic::Ordering::Relaxed));
}

#[test]
fn loops_too_heavy_to_play_live_launch_from_recordings() {
    let t = Tmp::new("launch");
    let a = small();
    let mut p = Player::new(t.0.clone(), t.0.join("stems"), Spec::Null, Tuning { speed: 40.0, ..Tuning::slow() });
    let set = LaunchSet { bpm: 120.0, tracks: a.tracks.clone(), loops: vec![Some((0, a.clips[0].pattern.clone())), Some((0, a.clips[1].pattern.clone()))] };
    p.launch(&set, &[0, 1]);
    wait("the loops", 120, || p.shared.launch_state(0).playing == Some(0) && p.shared.launch_state(1).playing == Some(0));
    std::thread::sleep(Duration::from_millis(500));
    assert!(p.shared.take_peak(Deck::Launcher, 0) > 0.01 && p.shared.take_peak(Deck::Launcher, 1) > 0.01);
    assert_eq!(p.shared.missed(), 0);
    assert!(std::fs::read_dir(t.0.join("stems")).unwrap().count() >= 1);
    p.launch_stop_all();
    wait("silence", 10, || !p.shared.now().launching);
}
