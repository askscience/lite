//! Audio that follows the project's tempo: its beats fall on the project's,
//! the same in the export and while playing.

use lite_studio_core::audio::HomeResolver;
use lite_studio_core::edit;
use lite_studio_core::mix::render_mix;
use lite_studio_core::onset;
use lite_studio_core::wav::encode_wav_bits;

const SR: usize = 48_000;

#[test]
fn a_loop_goes_at_the_projects_tempo() {
    let home = std::env::temp_dir().join(format!("studio-tempo-{}", std::process::id()));
    std::fs::create_dir_all(home.join("Music")).unwrap();
    // 16 beats at 100, a hit on each.
    let gap = SR * 60 / 100;
    let mut x = vec![0.0f32; gap * 16];
    for b in 0..16 {
        for k in 0..8000 {
            let t = k as f32 / SR as f32;
            x[b * gap + k] = (-t * 40.0).exp() * (t * std::f32::consts::TAU * 180.0).cos() * 0.6;
        }
    }
    std::fs::write(home.join("Music/loop.wav"), encode_wav_bits(&[x.clone(), x], SR as u32, 16)).unwrap();
    let mut a = edit::blank("t");
    a.bpm = 130.0;
    let i = edit::add_audio(&mut a, "Music/loop.wav", "loop", 0.0, Some(100.0));
    edit::follow_tempo(&mut a, i, Some(100.0));
    let files = [("Music/loop.wav".to_string(), 9.6)].into_iter().collect();
    assert!((edit::clip_beats(&a.clips[i], a.bpm, &files) - 16.0).abs() < 1e-9);
    // Cut in the middle, the second half goes on where the first ends.
    assert!(edit::split(&mut a, i, 8.0, &files));
    a.length_beats = 16.0;
    let mix = render_mix(&a, &HomeResolver { home: home.clone() }, &lite_studio_core::mix::MixOptions { stems: false, normalize: false }).unwrap();
    let sr = mix.master.sample_rate as f64;
    let found = onset::find(&mix.master.channels, sr);
    assert_eq!(found.len(), 16, "{found:?}");
    for (b, o) in found.iter().enumerate() {
        let want = b as f64 * sr * 60.0 / 130.0;
        assert!((o.at as f64 - want).abs() < sr * 0.003, "beat {b}: {} for {want}", o.at);
    }
    let _ = std::fs::remove_dir_all(&home);
}
