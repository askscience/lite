//! SoundFonts through the engine, measured: a bank made here (one looped
//! sine, so nothing has to be shipped) and, where the system has it, a real
//! one (TimGM6mb, GPL, Debian's `timgm6mb-soundfont`).

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::path::PathBuf;

use lite_studio_core::audio::NoAudio;
use lite_studio_core::dsp::sampler;
use lite_studio_core::engine::{parse_arrangement, Arrangement};
use lite_studio_core::live::{Cmd, LiveEngine, Mixer, MixerSpec};
use lite_studio_core::mix::{render_mix, MixOptions};
use lite_studio_core::ring::ring;
use serde_json::json;

const SR: f64 = 44_100.0;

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
}
#[global_allocator]
static WATCH: Watch = Watch;

/// A SoundFont with one preset: a 441 Hz sine at 44.1 kHz, recorded as key 69
/// (four cents sharp of A4, which `correction` takes back).
fn bank() -> Vec<u8> {
    fn chunk(id: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut c = id.to_vec();
        c.extend((data.len() as u32).to_le_bytes());
        c.extend(data);
        if data.len() % 2 == 1 {
            c.push(0);
        }
        c
    }
    fn list(id: &[u8; 4], parts: &[Vec<u8>]) -> Vec<u8> {
        let mut d = id.to_vec();
        parts.iter().for_each(|p| d.extend(p));
        chunk(b"LIST", &d)
    }
    fn name(s: &str) -> [u8; 20] {
        let mut n = [0; 20];
        n[..s.len()].copy_from_slice(s.as_bytes());
        n
    }
    let w = |v: &[u16]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    let d = |v: &[u32]| v.iter().flat_map(|x| x.to_le_bytes()).collect::<Vec<u8>>();
    // Ten periods, then the silence the format asks for after a sample.
    let mut pcm: Vec<i16> = (0..1000).map(|i| ((i as f64 / 100.0 * std::f64::consts::TAU).sin() * 16_000.0) as i16).collect();
    pcm.extend([0; 46]);
    let smpl: Vec<u8> = pcm.iter().flat_map(|x| x.to_le_bytes()).collect();
    let phdr: Vec<u8> = [("Sine", 0u16), ("EOP", 1)].iter().flat_map(|(n, bag)| [name(n).to_vec(), w(&[0, 0, *bag]), d(&[0, 0, 0])].concat()).collect();
    let inst: Vec<u8> = [("Sine", 0u16), ("EOI", 1)].iter().flat_map(|(n, bag)| [name(n).to_vec(), w(&[*bag])].concat()).collect();
    let shdr: Vec<u8> = [
        [name("sine").to_vec(), d(&[0, 1000, 100, 900, 44_100]), vec![69, (-4i8) as u8], w(&[0, 1])].concat(),
        [name("EOS").to_vec(), vec![0; 26]].concat(),
    ]
    .concat();
    let pdta = list(
        b"pdta",
        &[
            chunk(b"phdr", &phdr),
            chunk(b"pbag", &w(&[0, 0, 1, 0])),
            chunk(b"pmod", &[0; 10]),
            // Instrument 0.
            chunk(b"pgen", &w(&[41, 0, 0, 0])),
            chunk(b"inst", &inst),
            chunk(b"ibag", &w(&[0, 0, 2, 0])),
            chunk(b"imod", &[0; 10]),
            // Loop for as long as the key is down; sample 0.
            chunk(b"igen", &w(&[54, 1, 53, 0, 0, 0])),
            chunk(b"shdr", &shdr),
        ],
    );
    let info = list(b"INFO", &[chunk(b"ifil", &w(&[2, 1])), chunk(b"isng", b"EMU8000\0"), chunk(b"INAM", b"OneSine\0")]);
    let sdta = list(b"sdta", &[chunk(b"smpl", &smpl)]);
    let mut body = b"sfbk".to_vec();
    [info, sdta, pdta].iter().for_each(|c| body.extend(c));
    chunk(b"RIFF", &body)
}

/// The folder of SoundFonts of this test program.
fn fonts() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = std::env::temp_dir().join(format!("lite-studio-fonts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sine.sf2"), bank()).unwrap();
        let real = PathBuf::from("/usr/share/sounds/sf2/TimGM6mb.sf2");
        if real.exists() {
            let _ = std::os::unix::fs::symlink(real, dir.join("TimGM6mb.sf2"));
        }
        sampler::set_dir(dir);
    });
}

fn song(font: &str, kind: &str, tuning: &str, notes: serde_json::Value) -> Arrangement {
    parse_arrangement(&json!({ "bpm": 120, "length_beats": 4, "master": 1.0, "tracks": [{ "id": "t", "level": 1.0 }],
        "clips": [{ "track": "t", "start": 0, "pattern": { "steps": 16, "tuning": tuning, "voices": [{ "kind": kind, "soundfont": font, "level": 1.0, "pan": 0.0, "notes": notes }] } }] }))
    .unwrap()
}

fn export(a: &Arrangement) -> Vec<f32> {
    render_mix(a, &NoAudio, &MixOptions { stems: false, normalize: false }).unwrap().master.channels.remove(0)
}

fn pitch(x: &[f32]) -> f64 {
    let zeros: Vec<f64> = (1..x.len()).filter(|&i| x[i - 1] < 0.0 && x[i] >= 0.0).map(|i| i as f64 - x[i] as f64 / (x[i] - x[i - 1]) as f64).collect();
    (zeros.len() - 1) as f64 * SR / (zeros[zeros.len() - 1] - zeros[0])
}

#[test]
fn a_bank_plays_in_tune_in_every_tuning() {
    fonts();
    for (tuning, degree, want) in [("edo12", 0, 440.0), ("edo12", 7, 440.0 * 2f64.powf(7.0 / 12.0)), ("edo19", 11, 440.0 * 2f64.powf(11.0 / 19.0)), ("edo24", 1, 440.0 * 2f64.powf(1.0 / 24.0))] {
        let x = export(&song("sine.sf2", "sampler", tuning, json!([{ "step": 0, "length": 12, "degree": degree }])));
        let got = pitch(&x[8820..40_000]);
        assert!((1200.0 * (got / want).log2()).abs() < 2.0, "{tuning} {degree}: {got:.2} Hz, want {want:.2}");
    }
    // Two notes between the keys at once do not bend each other.
    let x = export(&song("sine.sf2", "sampler", "edo24", json!([{ "step": 0, "length": 12, "degree": 1 }, { "step": 0, "length": 12, "degree": 15 }])));
    let level = |hz: f64| {
        let (mut re, mut im) = (0.0, 0.0);
        for (n, s) in x[8820..52_920].iter().enumerate() {
            let a = std::f64::consts::TAU * hz * n as f64 / SR;
            re += *s as f64 * a.cos();
            im += *s as f64 * a.sin();
        }
        (re * re + im * im).sqrt() / 22_050.0
    };
    let (a, b) = (level(440.0 * 2f64.powf(1.0 / 24.0)), level(440.0 * 2f64.powf(15.0 / 24.0)));
    assert!(a > 0.03 && b > 0.03, "{a:.3} {b:.3}");
}

#[test]
fn live_is_the_export_and_allocates_nothing() {
    fonts();
    let mut songs = vec![song("sine.sf2", "sampler", "edo19", json!([{ "step": 0, "length": 3, "degree": 0 }, { "step": 4, "length": 8, "degree": 4 }, { "step": 4, "length": 8, "degree": 9 }]))];
    if std::path::Path::new("/usr/share/sounds/sf2/TimGM6mb.sf2").exists() {
        songs.push(song("TimGM6mb.sf2", "sampler", "edo12", json!([{ "step": 0, "length": 6, "degree": 0 }, { "step": 8, "length": 6, "degree": 7 }])));
        songs.push(song("TimGM6mb.sf2", "sfkit", "edo12", json!([{ "step": 0, "length": 1, "degree": 0 }, { "step": 4, "length": 1, "degree": 2 }, { "step": 8, "length": 1, "degree": 6 }])));
    }
    for (i, a) in songs.iter().enumerate() {
        lite_studio_core::dsp::util::denormals_off();
        let want = export(a);
        assert!(want.iter().fold(0.0f32, |m, x| m.max(x.abs())) > 0.02, "song {i} sounds");
        let (tx, _trash) = ring(64);
        let mut e = LiveEngine::new(SR, tx);
        let master = lite_studio_core::strip::Master::new(a, SR).unwrap();
        let late = master.latency();
        e.command(Cmd::Master(Box::new(master)));
        let (mut l, mut r) = (vec![0.0; 2048], vec![0.0; 2048]);
        e.render(&mut l, &mut r);
        let m = Mixer::new(&MixerSpec { arr: a, sr: SR, beat: 0.0, preroll: 0.0, looped: false, live: true, slots: None, stems: None, tracks: None, resolver: &NoAudio }).unwrap();
        e.command(Cmd::Play { mixer: Box::new(m), gen: 0, count: 0 });
        let n = want.len().min(88_200);
        let (mut l, mut r) = (vec![0.0; n + late], vec![0.0; n + late]);
        COUNT.with(|c| c.set(Some(0)));
        for (a, b) in l.chunks_mut(256).zip(r.chunks_mut(256)) {
            e.render(a, b);
        }
        assert_eq!(COUNT.with(|c| c.replace(None)).unwrap(), 0, "song {i}: allocations while playing");
        let worst = l[late..].iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0.0f32, f32::max);
        assert_eq!(worst, 0.0, "song {i}");
    }
}
