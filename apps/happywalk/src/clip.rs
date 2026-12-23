//! The C key: starts and stops lite-capture on the game's window, where it is
//! installed. LiteAura's page kept the last seconds with the browser's recorder.
//!
//! lite-capture says in `$XDG_RUNTIME_DIR/lite/capture.live` whether it records;
//! it is looked at when the key is pressed and, while a recording begins or
//! runs, with the rest of the game's polls.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use lite_core::bus;

pub const CAPTURE: &str = "lite-capture";
pub const STORE: &str = "lite-store";
/// A recording that has not begun by then will not (lite-capture says why).
const BEGINS_WITHIN: Duration = Duration::from_secs(15);

static PRESSED: AtomicBool = AtomicBool::new(false);

/// The key was pressed: the game's systems run on any thread, the answer is the
/// panels' ([`Clip::poll`]).
pub fn press() {
    PRESSED.store(true, Ordering::Relaxed);
}

pub fn installed(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// What the player is told.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Say {
    /// It begins, and how to end it.
    Begins,
    /// It runs: nothing covers the picture any more.
    Runs,
    Ended,
    /// There is no lite-capture.
    Missing,
}

#[derive(Default, Clone, Copy)]
enum State {
    #[default]
    Idle,
    Begins(Instant),
    Runs,
}

#[derive(Default)]
pub struct Clip(State);

fn live() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|d| PathBuf::from(d).join("lite/capture.live"))
}

impl Clip {
    pub fn poll(&mut self) -> Option<Say> {
        let pressed = PRESSED.swap(false, Ordering::Relaxed);
        if !pressed && matches!(self.0, State::Idle) {
            return None;
        }
        let runs = live().is_some_and(|p| p.is_file());
        if pressed {
            if runs && bus::send(CAPTURE, "stop") {
                // Also one begun elsewhere: there is one recorder.
                self.0 = State::Runs;
                return None;
            }
            if !matches!(self.0, State::Idle) {
                return None;
            }
            if !installed(CAPTURE) {
                return Some(Say::Missing);
            }
            bus::send_or_start(CAPTURE, &format!("record window {}", crate::APP));
            self.0 = State::Begins(Instant::now());
            return Some(Say::Begins);
        }
        match self.0 {
            State::Begins(_) if runs => {
                self.0 = State::Runs;
                Some(Say::Runs)
            }
            State::Begins(since) if since.elapsed() > BEGINS_WITHIN => {
                self.0 = State::Idle;
                Some(Say::Runs)
            }
            State::Runs if !runs => {
                self.0 = State::Idle;
                Some(Say::Ended)
            }
            _ => None,
        }
    }
}
