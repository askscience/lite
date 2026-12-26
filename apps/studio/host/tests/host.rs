//! A plug-in in its own process: found, played, set, and gone without harm.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use lite_studio_host::*;

const PATIENCE: Duration = Duration::from_millis(500);

fn program() -> PathBuf {
    env!("CARGO_BIN_EXE_lite-studio-host").into()
}

/// The plug-in of the tests; cargo does not build it by itself for them.
fn file() -> PathBuf {
    static MADE: std::sync::Once = std::sync::Once::new();
    MADE.call_once(|| {
        let mut c = std::process::Command::new(env!("CARGO"));
        c.args(["build", "-q", "-p", "lite-studio-host", "--examples"]);
        if !cfg!(debug_assertions) {
            c.arg("--release");
        }
        assert!(c.status().unwrap().success());
    });
    program().parent().unwrap().join("examples/libtest_plugin.so")
}

fn gain(id: &str) -> Guest {
    Guest::start(&program(), &file(), id, 48_000.0).unwrap()
}

fn turn(id: u32, value: f64) -> Event {
    Event { what: PARAM, id, value, ..Default::default() }
}

#[test]
fn a_bad_plugin_does_not_hide_the_others() {
    let v = scan(&program(), &file(), Duration::from_secs(5));
    assert_eq!(v.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Gain", "Bad to play", "Late", "Tone"]);
    let g = &v[0];
    assert_eq!((g.ins, g.outs, g.side, g.notes, g.window), (2, 2, true, false, false));
    assert_eq!((g.params[0].id, g.params[0].max, g.params[0].automatable, g.params[0].module.as_str()), (7, 4.0, true, "Main"));
    assert_eq!(g.params[1].choices, ["Own", "Other"]);
}

#[test]
fn it_plays_and_keeps_its_state() {
    let g = gain("good.gain");
    assert_eq!(g.latency(), 0);
    let mut p = g.player();
    let (mut l, mut r) = ([0.25f32; 64], [0.5f32; 64]);
    assert!(p.process(&mut l, &mut r, None, Place::default(), PATIENCE));
    assert_eq!((l[63], r[0]), (0.25, 0.5));
    p.send(turn(7, 3.0));
    p.send(turn(7, 2.0));
    assert!(p.process(&mut l, &mut r, None, Place::default(), PATIENCE));
    assert_eq!((l[63], r[0]), (0.5, 1.0));
    let s = g.state().unwrap();
    let h = gain("good.gain");
    h.set_state(&s).unwrap();
    assert_eq!(h.values(), [(7, 2.0), (9, 0.0)]);
    assert_eq!(h.text(7, 1.5).as_deref(), Some("1.5 x"));
    // Another track, and a block shorter than the others.
    p.send(turn(9, 1.0));
    let k = [0.1f32; 64];
    assert!(p.process(&mut l[..10], &mut r[..10], Some((&k, &k)), Place::default(), PATIENCE));
    assert_eq!((l[9], l[10]), (0.2, 0.5));
}

#[test]
fn how_late_it_is_follows_its_knobs() {
    let g = gain("good.late");
    assert_eq!(g.latency(), 100);
    let mut p = g.player();
    p.send(turn(g.about.params[1].id, 1.0));
    g.settle(&mut p);
    assert_eq!(g.latency(), 200);
    let mut heard = Vec::new();
    for _ in 0..4 {
        let (mut l, mut r) = ([0.5f32; 64], [0.5f32; 64]);
        assert!(p.process(&mut l, &mut r, None, Place::default(), PATIENCE));
        heard.extend(l);
    }
    assert_eq!((heard[199], heard[200]), (0.0, 0.5));
}

#[test]
fn a_crash_is_heard_as_the_plain_sound() {
    let g = gain("bad.play");
    let mut p = g.player();
    let (mut l, mut r) = ([0.25f32; 64], [0.5f32; 64]);
    assert!(p.process(&mut l, &mut r, None, Place::default(), PATIENCE));
    p.send(turn(7, 2.0));
    assert!(!p.process(&mut l, &mut r, None, Place::default(), Duration::from_millis(30)));
    assert_eq!((l[0], r[0]), (0.25, 0.5));
    // And nothing waits for it again.
    let t = Instant::now();
    for _ in 0..1000 {
        assert!(!p.process(&mut l, &mut r, None, Place::default(), PATIENCE));
    }
    assert!(t.elapsed() < Duration::from_millis(50));
    assert!(!g.is_alive());
    assert!(g.state().is_none());
}

/// What a turn costs, and real plug-ins where there are some:
/// `CLAP_PATH=... cargo test --release -p lite-studio-host real -- --ignored --nocapture`
#[test]
fn a_vst3_plays_like_the_others() {
    // As a folder, the way they are installed.
    let dir = std::env::temp_dir().join(format!("lite-vst-{}", std::process::id()));
    let inside = dir.join(format!("Test.vst3/Contents/{}-linux", std::env::consts::ARCH));
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::copy(file().with_file_name("libtest_vst.so"), inside.join("Test.so")).unwrap();
    let f = files(std::slice::from_ref(&dir));
    assert_eq!(f.len(), 1);
    let v = scan(&program(), &f[0], Duration::from_secs(5));
    assert_eq!(v.len(), 1);
    let x = &v[0];
    assert_eq!((x.name.as_str(), x.vendor.as_str(), x.ins, x.outs, x.notes), ("Test", "Lite", 2, 2, true));
    assert_eq!(x.features, ["instrument", "synth"]);
    assert_eq!(x.params.iter().map(|p| (p.id, p.max, p.default)).collect::<Vec<_>>(), [(7, 1.0, 0.5), (9, 2.0, 0.0)]);
    assert_eq!(x.params[1].choices, ["Low", "Mid", "High"]);
    let g = Guest::start(&program(), &f[0], &x.id, 48_000.0).unwrap();
    assert_eq!(g.latency(), 33);
    assert_eq!((g.text(7, 0.25).as_deref(), g.text(9, 1.0).as_deref()), (Some("25 %"), Some("Mid")));
    let mut p = g.player();
    let mut play = |p: &mut Player| {
        let (mut l, mut r) = ([0.2f32; 64], [0.4f32; 64]);
        assert!(p.process(&mut l, &mut r, None, Place::default(), PATIENCE));
        (l[63], r[0])
    };
    p.send(turn(7, 1.0));
    p.send(turn(9, 2.0));
    assert_eq!(play(&mut p), (0.2, 0.4));
    assert_eq!(g.values(), [(7, 1.0), (9, 2.0)]);
    // A key a quarter tone up, then playback jumps: nothing hangs.
    p.send(Event { what: NOTE_ON, id: 3, key: 60, value: 1.0, ..Default::default() });
    p.send(Event { what: TUNE, id: 3, key: 60, value: 0.5, ..Default::default() });
    assert!((play(&mut p).0 - 0.2605).abs() < 1e-5);
    p.send(Event { what: RESET, ..Default::default() });
    assert_eq!(play(&mut p), (0.2, 0.4));
    let s = g.state().unwrap();
    let h = Guest::start(&program(), &f[0], &x.id, 48_000.0).unwrap();
    h.set_state(&s).unwrap();
    assert_eq!(play(&mut h.player()), (0.2, 0.4));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
#[ignore]
fn real_ones() {
    let g = gain("good.gain");
    let mut p = g.player();
    let (mut l, mut r) = ([0.25f32; 64], [0.5f32; 64]);
    let (mut worst, mut all) = (0.0f64, 0.0);
    for _ in 0..20_000 {
        let t = Instant::now();
        p.process(&mut l, &mut r, None, Place::default(), PATIENCE);
        let s = t.elapsed().as_secs_f64() * 1e6;
        (worst, all) = (worst.max(s), all + s);
    }
    println!("a turn: {:.1} us, the worst {worst:.0}", all / 20_000.0);
    for f in files(&folders()) {
        let t = Instant::now();
        let v = scan(&program(), &f, Duration::from_secs(10));
        println!("{}: {} plug-ins in {:?}", f.display(), v.len(), t.elapsed());
        for x in v.iter().take(400) {
            let t = Instant::now();
            let g = match Guest::start(&program(), &f, &x.id, 48_000.0) {
                Ok(g) => g,
                Err(e) => {
                    println!("  {}: {e}", x.name);
                    continue;
                }
            };
            let start = t.elapsed();
            let mut p = g.player();
            let mut peak = 0.0f32;
            let t = Instant::now();
            if x.notes {
                p.send(Event { what: NOTE_ON, id: 1, key: 48, value: 0.8, ..Default::default() });
            }
            for b in 0..750 {
                for k in 0..64 {
                    let v = ((b * 64 + k) as f32 * 0.05).sin() * 0.3;
                    (l[k], r[k]) = (v, v);
                }
                if !p.process(&mut l, &mut r, None, Place { playing: true, tempo: 120.0, beat: b as f64 * 64.0 / 24_000.0 }, PATIENCE) {
                    println!("  {}: too slow or gone, alive: {}", x.name, g.is_alive());
                    break;
                }
                peak = l.iter().chain(&r).fold(peak, |m, v| m.max(v.abs()));
            }
            println!("  {} [{}] {}>{} {} knobs, window {}, late {}, start {start:?}, {:.1} % of a core, peak {peak:.2}, state {:?}", x.name, x.features.join(" "), x.ins, x.outs, x.params.len(), x.window, g.latency(), t.elapsed().as_secs_f64() * 100.0, g.state().map(|s| s.len() / 2));
        }
    }
}
