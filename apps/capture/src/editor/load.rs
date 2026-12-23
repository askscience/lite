//! What the timeline draws on its clips: film strips and waveforms, made once
//! per file by the core and kept here. A thread runs only while something is
//! being read.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use lite_capture_core::editor::media::{self, Peaks};
use lite_ui::tiny_skia::Pixmap;

use super::player::decode;
use crate::wake::Waker;

/// Pictures in a film strip.
pub const STRIP: u32 = 12;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Want {
    Strip(PathBuf),
    /// The sound of a file: which of its streams.
    Peaks(PathBuf, u32),
}

pub enum Made {
    Strip(Pixmap),
    Peaks(Peaks),
}

#[derive(Default)]
struct Queue {
    next: Vec<Want>,
    done: Vec<(Want, Option<Made>)>,
    busy: bool,
}

pub struct Loader {
    q: Arc<Mutex<Queue>>,
    /// `None`: asked for, or cannot be read.
    kept: HashMap<Want, Option<Made>>,
    waker: Waker,
}

impl Loader {
    pub fn new(waker: Waker) -> Loader {
        Loader { q: Arc::default(), kept: HashMap::new(), waker }
    }

    pub fn get(&self, w: &Want) -> Option<&Made> {
        self.kept.get(w)?.as_ref()
    }

    /// Asks for what is not there yet.
    pub fn ask(&mut self, w: Want) {
        if self.kept.contains_key(&w) {
            return;
        }
        self.kept.insert(w.clone(), None);
        let mut q = self.q.lock().unwrap_or_else(PoisonError::into_inner);
        q.next.push(w);
        if !std::mem::replace(&mut q.busy, true) {
            let (q, waker) = (self.q.clone(), self.waker.clone());
            let _ = std::thread::Builder::new().name("capture-strips".into()).spawn(move || work(&q, &waker));
        }
    }

    /// Takes what is ready; true when there was something.
    pub fn take(&mut self) -> bool {
        let done = std::mem::take(&mut self.q.lock().unwrap_or_else(PoisonError::into_inner).done);
        let any = !done.is_empty();
        self.kept.extend(done);
        any
    }
}

fn work(q: &Mutex<Queue>, waker: &Waker) {
    loop {
        let w = {
            let mut q = q.lock().unwrap_or_else(PoisonError::into_inner);
            match q.next.pop() {
                Some(w) => w,
                None => {
                    q.busy = false;
                    return;
                }
            }
        };
        let made = match &w {
            Want::Strip(p) => media::strip(p, STRIP).map_err(|e| e.to_string()).and_then(|b| decode(&b)).map(Made::Strip),
            Want::Peaks(p, track) => media::peaks(p, Some(*track)).map(Made::Peaks).map_err(|e| e.to_string()),
        };
        if let Err(e) = &made {
            eprintln!("lite-capture: {w:?}: {e}");
        }
        q.lock().unwrap_or_else(PoisonError::into_inner).done.push((w, made.ok()));
        waker.wake();
    }
}
