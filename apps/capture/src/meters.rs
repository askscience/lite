//! The level meters under the microphone and the desktop sound: each listens
//! while its switch is on and the window shows it, on a process and a thread of
//! the engine ([`lite_capture_core::meter`]).

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use lite_capture_core::{devices, meter};
use lite_ui::fader;

use crate::wake::Waker;

/// The microphone and the desktop sound.
pub const MIC: usize = 0;
pub const DESKTOP: usize = 1;

#[derive(Default)]
struct Slot {
    /// The input it should listen to (empty: the default one).
    want: Option<String>,
    meter: Option<meter::Meter>,
}

#[derive(Default)]
pub struct Meters {
    slots: [Arc<Mutex<Slot>>; 2],
    pub levels: [fader::Meter; 2],
}

impl Meters {
    /// What each should listen to now; `None`: nothing.
    pub fn listen(&mut self, want: [Option<&str>; 2], waker: &Waker) {
        for (i, want) in want.into_iter().enumerate() {
            let slot = &self.slots[i];
            let mut s = slot.lock().unwrap();
            if s.want.as_deref() == want {
                continue;
            }
            s.want = want.map(str::to_string);
            s.meter = None;
            self.levels[i].rest();
            let Some(name) = s.want.clone() else { continue };
            drop(s);
            // The sound server is asked for the input on a thread of its own.
            let (slot, waker) = (slot.clone(), waker.clone());
            std::thread::spawn(move || {
                let Some(input) = devices::chosen(&name, i == DESKTOP) else { return };
                let m = meter::Meter::start(input, Path::new("ffmpeg"), move || waker.wake());
                let mut s = slot.lock().unwrap();
                if s.want.as_deref() == Some(&name) && s.meter.is_none() {
                    s.meter = m;
                }
            });
        }
    }

    pub fn stop(&mut self) {
        for (s, l) in self.slots.iter().zip(&mut self.levels) {
            let mut s = s.lock().unwrap();
            (s.want, s.meter) = (None, None);
            l.rest();
        }
    }

    /// Takes the new peaks; which meters look different.
    pub fn update(&mut self, now: Instant) -> [bool; 2] {
        std::array::from_fn(|i| {
            let peak = self.slots[i].lock().unwrap().meter.as_ref().map(meter::Meter::take);
            match peak {
                Some(p) => self.levels[i].update(p, now),
                None => self.levels[i].rest(),
            }
            self.levels[i].moved()
        })
    }

    pub fn on(&self) -> bool {
        self.slots.iter().any(|s| s.lock().unwrap().want.is_some())
    }

    /// Something still falls.
    pub fn moving(&self) -> bool {
        self.levels.iter().any(fader::Meter::is_up)
    }
}
