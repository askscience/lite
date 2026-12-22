//! A song through the real player, threads and all, into a sink that keeps
//! real time (nothing is heard): the share of a core each thread takes, the
//! audio load, the chunks that came late, the memory, and whether the system
//! granted real time priority.
//!
//! ```sh
//! studio-live SONG.json [SECONDS] [slow] [stems=DIR] [x=TIMES SLOWER]
//! ```

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use lite_audio::sink::Spec;
use lite_studio_core::engine::parse_arrangement;
use lite_studio_core::rt::{Player, Tuning};

fn threads() -> BTreeMap<String, u64> {
    let mut m = BTreeMap::new();
    for t in std::fs::read_dir("/proc/self/task").unwrap().flatten() {
        let Ok(s) = std::fs::read_to_string(t.path().join("stat")) else { continue };
        let name = s[s.find('(').unwrap() + 1..s.rfind(')').unwrap()].to_string();
        let f: Vec<&str> = s[s.rfind(')').unwrap() + 1..].split_whitespace().collect();
        *m.entry(name.clone()).or_default() += f[11].parse::<u64>().unwrap() + f[12].parse::<u64>().unwrap();
        if name == "studio-audio" {
            m.insert("(audio policy, 2 is real time)".into(), f[38].parse().unwrap());
        }
    }
    m
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let secs: f64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(15.0);
    let tuning = if args.iter().any(|a| a == "slow") { Tuning::slow() } else { Tuning::fast() };
    let mut a = parse_arrangement(&serde_json::from_str(&std::fs::read_to_string(&args[0]).unwrap()).unwrap()).unwrap();
    for (i, c) in a.clips.iter_mut().enumerate() {
        c.uid = i as u32 + 1;
    }
    let stems = args.iter().find_map(|a| a.strip_prefix("stems=")).map_or_else(|| std::env::temp_dir().join(format!("studio-live-{}", std::process::id())), Into::into);
    let mut p = Player::new(std::env::temp_dir(), stems, Spec::Null, tuning);
    if let Some(x) = args.iter().find_map(|a| a.strip_prefix("x=")).and_then(|x| x.parse().ok()) {
        p.pretend_slow(x);
    }
    let asked = Instant::now();
    p.play(&a, 0.0, true);
    while !p.shared.now().playing {
        std::thread::sleep(Duration::from_millis(2));
        p.poll();
    }
    println!("starts after {:.0} ms", asked.elapsed().as_secs_f64() * 1000.0);
    let (t, before) = (Instant::now(), threads());
    let (mut n, mut sum, mut max) = (0.0, 0.0f32, 0.0f32);
    while t.elapsed().as_secs_f64() < secs {
        std::thread::sleep(Duration::from_millis(33));
        p.poll();
        let l = p.shared.load();
        (n, sum, max) = (n + 1.0, sum + l, max.max(l));
    }
    let (dt, after) = (t.elapsed().as_secs_f64(), threads());
    println!("{} of {} clips from recordings, {} frames missed", p.shared.recorded(), a.clips.len(), p.shared.missed());
    println!("load mean {:.0}% max {:.0}%, late {} of {:.0} chunks", sum / n * 100.0, max * 100.0, p.shared.late(), dt * 44_100.0 / tuning.chunk as f64);
    for (k, v) in &after {
        if k.starts_with('(') {
            println!("{k} {v}");
        } else {
            println!("{k:14} {:5.1}% of a core", (v - before.get(k).unwrap_or(&0)) as f64 / dt);
        }
    }
    for l in std::fs::read_to_string("/proc/self/status").unwrap().lines().filter(|l| l.starts_with("VmHWM") || l.starts_with("VmRSS") || l.starts_with("RssAnon")) {
        println!("{l}");
    }
}
