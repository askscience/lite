//! A MIDI keyboard that is not there, played through the kernel's sequencer:
//! `keys 60:400 64:400 0:200 67:800` strikes each key for so many
//! milliseconds, one after the other; key 0 is a rest.

use std::time::Duration;

use lite_studio_core::keys::{Msg, Pretend};

fn main() -> std::io::Result<()> {
    let k = Pretend::new()?;
    // Whoever listens needs a moment to notice a new keyboard.
    std::thread::sleep(Duration::from_millis(400));
    for a in std::env::args().skip(1) {
        let (key, ms) = a.split_once(':').unwrap_or((&a, "300"));
        let (Ok(key), Ok(ms)) = (key.parse::<u8>(), ms.parse()) else { panic!("not KEY:MS: {a}") };
        if key > 0 {
            k.say(Msg::On { key, vel: 100 })?;
        }
        std::thread::sleep(Duration::from_millis(ms));
        if key > 0 {
            k.say(Msg::Off { key })?;
        }
    }
    Ok(())
}
