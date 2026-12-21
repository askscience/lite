//! Plays a file or a URL for some seconds and prints the CPU the process
//! used (user + system, all threads) as a share of one core:
//! `cpu FILE_OR_URL [SINK] [SECONDS] [VOLUME]`. With `alsa:...` and volume 0
//! the whole path runs and only zeros reach the card.

use lite_audio::{Engine, Item, Spec};
use std::time::{Duration, Instant};

fn cpu_secs() -> f64 {
    // SAFETY: getrusage fills the struct.
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut ru) };
    let t = |tv: libc::timeval| tv.tv_sec as f64 + tv.tv_usec as f64 / 1e6;
    t(ru.ru_utime) + t(ru.ru_stime)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let what = args.next().expect("file or url");
    let spec = args.next().map(|s| Spec::parse(&s)).unwrap_or(Spec::Null);
    let secs: f64 = args.next().and_then(|s| s.parse().ok()).unwrap_or(20.0);
    let vol: f32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(0.0);
    let e = Engine::start(spec);
    e.set_volume(vol);
    let item = if what.starts_with("http") { Item::url("x", what.clone()) } else { Item::file("x", what.clone()) };
    e.play(item, 0.0, false);
    // Skip the start (opening, the first buffer).
    std::thread::sleep(Duration::from_secs(2));
    let (c0, t0) = (cpu_secs(), Instant::now());
    std::thread::sleep(Duration::from_secs_f64(secs));
    let (c1, t1) = (cpu_secs(), t0.elapsed().as_secs_f64());
    let s = e.status();
    println!("{what}: {:.2} % of a core over {t1:.0} s ({} {} Hz, {}; position {:.1} s, state {:?})", (c1 - c0) / t1 * 100.0, s.codec, s.rate, s.sink, s.position, s.state);
    for ev in e.events() {
        if let lite_audio::Event::Error { message, .. } = ev {
            println!("error: {message}");
        }
    }
}
