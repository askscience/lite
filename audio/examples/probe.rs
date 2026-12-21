//! Opens an ALSA device through the kernel interface and writes one second
//! of silence (zeros: nothing is heard), printing the negotiated setup and
//! the delay as it plays: `cargo run --example probe -- hw:1,3 44100`.

use lite_audio::sink::{alsa, Sink};
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let dev = args.next().and_then(|d| alsa::Device::parse(&d)).or_else(alsa::Device::first).expect("no device");
    let rate: u32 = args.next().and_then(|r| r.parse().ok()).unwrap_or(44_100);
    let mut a = match alsa::Alsa::open(dev, rate, 500) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{}: {e}", dev.path());
            std::process::exit(1);
        }
    };
    println!("{}: {}", dev.path(), a.name());
    let fr = a.format().rate as usize;
    let block = vec![0i16; 2 * fr / 10];
    let t = Instant::now();
    for i in 0..10 {
        a.write(&block).unwrap();
        println!("{:>5} ms: wrote {} ms, delay {} frames", t.elapsed().as_millis(), (i + 1) * 100, a.delay());
    }
    a.pause(true).ok();
    let d = a.delay();
    std::thread::sleep(std::time::Duration::from_millis(200));
    println!("paused: delay {d} -> {}", a.delay());
    a.pause(false).ok();
    a.drain().unwrap();
    println!("drained at {} ms", t.elapsed().as_millis());
}
