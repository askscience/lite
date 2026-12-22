//! The microphone while recording: a thread reads lite-audio's capture
//! (the same one the voice bar uses: ALSA, a sound server's recorder, or a
//! file for tests), writes FLAC as it goes and measures the level and the
//! waveform peaks. The window reads [`Live`] a few times a second.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use lite_audio::capture::{self, SourceSpec};
use lite_recorder_core::flac::Writer;
use lite_recorder_core::pcm::PEAK_RATE;

/// Voice at 24 kHz: clear speech, half the bytes and CPU of 48 kHz.
pub const RATE: u32 = 24_000;
/// One read: 100 ms.
const READ: usize = RATE as usize / 10;

/// What the window shows while recording.
#[derive(Clone, Debug, Default)]
pub struct Live {
    /// Seconds kept (pauses not counted).
    pub elapsed: f64,
    /// The last read's level for the meter (0..=1).
    pub level: f32,
    /// Peak buckets, [`PEAK_RATE`] a second.
    pub min: Vec<i8>,
    pub max: Vec<i8>,
    /// The microphone is open and sound comes in.
    pub started: bool,
    /// Where the sound comes from ("alsa hw:0,0", "pw-record").
    pub source: String,
    /// The end: the length kept, or why it stopped.
    pub done: Option<Result<f64, String>>,
}

pub struct Session {
    pub live: Arc<Mutex<Live>>,
    stop: Arc<AtomicBool>,
    pause: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Session {
    /// Starts recording into `path` (created or truncated).
    pub fn start(path: PathBuf) -> Session {
        let live = Arc::new(Mutex::new(Live::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let pause = Arc::new(AtomicBool::new(false));
        let (l, s, p) = (live.clone(), stop.clone(), pause.clone());
        let thread = std::thread::Builder::new()
            .name("recorder".into())
            .spawn(move || {
                let r = record(&path, &l, &s, &p);
                l.lock().unwrap_or_else(|e| e.into_inner()).done = Some(r);
            })
            .ok();
        Session { live, stop, pause, thread }
    }

    pub fn set_paused(&self, on: bool) {
        self.pause.store(on, Ordering::Relaxed);
    }

    pub fn paused(&self) -> bool {
        self.pause.load(Ordering::Relaxed)
    }

    /// Asks the thread to finish the file; [`Live::done`] says when it has.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> Live {
        self.live.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Waits for the thread (after [`Session::stop`]).
    pub fn join(&mut self) {
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop();
        self.join();
    }
}

fn record(path: &std::path::Path, live: &Mutex<Live>, stop: &AtomicBool, pause: &AtomicBool) -> Result<f64, String> {
    let mut cap = capture::open(&SourceSpec::from_env(), RATE)?;
    let mut w = Writer::create(path, RATE)?;
    {
        let mut l = live.lock().unwrap_or_else(|e| e.into_inner());
        l.source = cap.name().to_string();
    }
    let per = RATE as usize / PEAK_RATE;
    let (mut lo, mut hi, mut filled) = (0i16, 0i16, 0usize);
    let mut buf: Vec<i16> = Vec::with_capacity(READ * 2);
    while !stop.load(Ordering::Relaxed) {
        buf.clear();
        match cap.read(READ, &mut buf) {
            Ok(0) => {
                // The end of a file source: what was read is kept.
                break;
            }
            Ok(_) => {}
            Err(e) => {
                // The device went away: keep what was written.
                let secs = w.finish()?;
                return if secs > 0.0 { Ok(secs) } else { Err(e.to_string()) };
            }
        }
        if pause.load(Ordering::Relaxed) {
            let mut l = live.lock().unwrap_or_else(|e| e.into_inner());
            l.level = 0.0;
            l.started = true;
            continue;
        }
        w.push(&buf)?;
        let mut new_min = Vec::new();
        let mut new_max = Vec::new();
        for &s in &buf {
            lo = lo.min(s);
            hi = hi.max(s);
            filled += 1;
            if filled == per {
                new_min.push((lo as i32 * 127 / 32768) as i8);
                new_max.push((hi as i32 * 127 / 32767) as i8);
                (lo, hi, filled) = (0, 0, 0);
            }
        }
        let level = lite_ui::waveform::level_of(&buf);
        let mut l = live.lock().unwrap_or_else(|e| e.into_inner());
        l.started = true;
        l.level = level;
        l.elapsed = w.seconds();
        l.min.extend(new_min);
        l.max.extend(new_max);
    }
    w.finish()
}
