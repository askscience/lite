//! A clip cut in slices sounds as it did, and goes at another tempo with its
//! hits whole.

use lite_studio_core::audio::{attacks, HomeResolver};
use lite_studio_core::dsp::sample;
use lite_studio_core::edit;
use lite_studio_core::mix::{render_mix, MixOptions};
use lite_studio_core::onset;
use lite_studio_core::wav::encode_wav_bits;

const SR: usize = 48_000;

#[test]
fn a_clip_becomes_slices() {
    let home = std::env::temp_dir().join(format!("studio-sample-{}", std::process::id()));
    std::fs::create_dir_all(home.join("Music")).unwrap();
    sample::set_home(home.clone());
    // 20 beats at 120, a hit on each and one between the second and the third.
    let gap = SR / 2;
    let mut x = vec![0.0f32; gap * 20];
    let hits: Vec<f64> = (0..20).map(f64::from).chain([1.75]).collect();
    for (n, b) in hits.iter().enumerate() {
        for k in 0..10_000 {
            let t = k as f32 / SR as f32;
            x[(b * gap as f64) as usize + k] += (-t * 40.0).exp() * (t * std::f32::consts::TAU * (180.0 + 25.0 * n as f32)).cos() * 0.6;
        }
    }
    let file = home.join("Music/loop.wav");
    std::fs::write(&file, encode_wav_bits(&[x.clone(), x], SR as u32, 16)).unwrap();
    let files = [("Music/loop.wav".to_string(), 10.0)].into_iter().collect();
    let mut a = edit::blank("t");
    a.bpm = 120.0;
    a.length_beats = 20.0;
    let i = edit::add_audio(&mut a, "Music/loop.wav", "loop", 0.0, None);
    let render = |a: &_| render_mix(a, &HomeResolver { home: home.clone() }, &MixOptions { stems: false, normalize: false }).unwrap().master;
    let before = render(&a);
    // With another clip on its track, the slices get one of their own.
    let mut two = a.clone();
    two.clips.push(two.clips[i].clone());
    assert!(edit::slice(&mut two, i, 10.0, &attacks(&file).unwrap(), &files).is_some());
    assert_eq!((two.clips.len(), two.tracks.len()), (3, 2));
    let first = edit::slice(&mut a, i, 10.0, &attacks(&file).unwrap(), &files).unwrap();
    // Two patterns in its place, on its own track.
    assert_eq!((first, a.clips.len(), a.tracks.len()), (0, 2, 1));
    assert_eq!(a.clips.iter().map(|c| c.pattern.voices[0].notes.len()).sum::<usize>(), 21);
    let after = render(&a);
    let sr = after.sample_rate as f64;
    let (one, two) = (onset::find(&before.channels, sr), onset::find(&after.channels, sr));
    assert_eq!((one.len(), two.len()), (21, 21));
    for (x, y) in one.iter().zip(&two) {
        assert!((x.at as f64 - y.at as f64).abs() < sr * 0.003, "{} for {}", y.at, x.at);
    }
    let loud = |m: &[Vec<f32>]| m[0].iter().map(|v| (v * v) as f64).sum::<f64>();
    let ratio = loud(&after.channels) / loud(&before.channels);
    assert!((0.5..2.0).contains(&ratio), "as loud as it was: {ratio}");
    // Faster: every hit on its beat.
    a.bpm = 150.0;
    let mut want: Vec<f64> = hits.iter().map(|b| b * 60.0 / 150.0).collect();
    want.sort_by(f64::total_cmp);
    let fast = onset::find(&render(&a).channels, sr);
    assert_eq!(fast.len(), 21);
    for (o, w) in fast.iter().zip(&want) {
        assert!((o.at as f64 / sr - w).abs() < 0.004, "{} for {w}", o.at as f64 / sr);
    }
    // A file that is gone is said, no file yet is silence.
    std::fs::remove_file(&file).unwrap();
    a.clips[0].pattern.voices[0].sample.as_mut().unwrap().src = "Music/none.wav".into();
    assert!(lite_studio_core::engine::render_planar_track(&a.clips[0].pattern).is_err());
    a.clips[0].pattern.voices[0].sample = None;
    assert!(lite_studio_core::engine::render_planar_track(&a.clips[0].pattern).is_ok());
    let _ = std::fs::remove_dir_all(&home);
}
