//! The camera service: one owner for the webcam, shared by the bubble on the
//! screen and the recording.
//!
//! The capture thread keeps the newest frame in a slot (`seq` tells readers
//! whether it changed). Nobody asking for frames for a few seconds closes the
//! camera, so its light goes off and USB idles.
//!
//! `LITE_CAPTURE_CAMERA=test` offers a drawn picture instead of the machine's
//! cameras, and `none` no camera at all: neither opens a device.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use crate::nv12::Nv12;
use crate::v4l2::{self, Camera, Device};
use crate::Result;

/// The camera closes after this long without a reader.
const IDLE: Duration = Duration::from_secs(6);
const TEST: &str = "test";

pub struct Latest {
    pub seq: AtomicU64,
    pub frame: Mutex<Nv12>,
    pub signal: Condvar,
    pub error: Mutex<Option<String>>,
    closed: AtomicBool,
}

impl Latest {
    /// No more frames will come.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

struct Running {
    device: PathBuf,
    mode: (u32, u32),
    stop: Arc<AtomicBool>,
    latest: Arc<Latest>,
    used: Arc<Mutex<Instant>>,
}

static SERVICE: Mutex<Option<Running>> = Mutex::new(None);

/// The cameras that can be used.
pub fn devices() -> Vec<Device> {
    match std::env::var("LITE_CAPTURE_CAMERA").as_deref() {
        Ok(TEST) => vec![Device { path: TEST.into(), name: "Test picture".into(), modes: vec![(1280, 720), (640, 480), (320, 240)], nv12: true }],
        Ok("none") => Vec::new(),
        _ => v4l2::devices(),
    }
}

/// Frames from `device` (the first camera when `None` or gone), at the smallest
/// mode that covers `need`. Starts the camera if needed; reuses it when it is
/// already open at a mode that covers `need`.
pub fn acquire(device: Option<&Path>, need: (u32, u32)) -> Result<Arc<Latest>> {
    let mut svc = SERVICE.lock().map_err(|_| "camera lock")?;
    if let Some(r) = svc.as_ref() {
        let covers = r.mode.0 >= need.0 && r.mode.1 >= need.1;
        if !r.stop.load(Ordering::Relaxed) && device.is_none_or(|d| d == r.device) && covers {
            *r.used.lock().unwrap() = Instant::now();
            return Ok(r.latest.clone());
        }
    }
    let list = devices();
    let dev = list.iter().find(|d| Some(d.path.as_path()) == device).or(list.first()).ok_or("no camera")?;
    let mode = crate::scale::pick_mode(&dev.modes, need).ok_or("camera has no modes")?;
    if let Some(r) = svc.as_ref() {
        if !r.stop.load(Ordering::Relaxed) && r.device == dev.path && r.mode == mode {
            *r.used.lock().unwrap() = Instant::now();
            return Ok(r.latest.clone());
        }
        r.stop.store(true, Ordering::Relaxed);
    }
    let latest = Arc::new(Latest { seq: AtomicU64::new(0), frame: Mutex::new(Nv12::new(2, 2)), signal: Condvar::new(), error: Mutex::new(None), closed: AtomicBool::new(false) });
    let stop = Arc::new(AtomicBool::new(false));
    let used = Arc::new(Mutex::new(Instant::now()));
    let (path, l2, s2, u2) = (dev.path.clone(), latest.clone(), stop.clone(), used.clone());
    std::thread::Builder::new().name("capture-camera".into()).spawn(move || {
        if let Err(e) = camera_loop(&path, mode, &s2, &l2, &u2) {
            *l2.error.lock().unwrap() = Some(e.to_string());
        }
        s2.store(true, Ordering::Relaxed);
        l2.closed.store(true, Ordering::Release);
        l2.signal.notify_all();
    })?;
    *svc = Some(Running { device: dev.path.clone(), mode, stop, latest: latest.clone(), used });
    Ok(latest)
}

/// The camera that is open now, if any. Readers ask every time instead of
/// keeping the handle `acquire` returned: when one of them needs a bigger mode
/// the camera reopens, and everyone follows.
pub fn current() -> Option<Arc<Latest>> {
    let svc = SERVICE.lock().ok()?;
    let r = svc.as_ref()?;
    (!r.stop.load(Ordering::Relaxed)).then(|| r.latest.clone())
}

/// Keep the camera open (call at least every few seconds while in use).
pub fn touch() {
    if let Ok(svc) = SERVICE.lock() {
        if let Some(r) = svc.as_ref() {
            *r.used.lock().unwrap() = Instant::now();
        }
    }
}

/// Close the camera now.
pub fn release() {
    if let Ok(mut svc) = SERVICE.lock() {
        if let Some(r) = svc.take() {
            r.stop.store(true, Ordering::Relaxed);
        }
    }
}

enum Source {
    Real(Camera),
    Test { at: Instant, n: u64 },
}

impl Source {
    fn open(path: &Path, mode: (u32, u32)) -> Result<(Source, usize, usize)> {
        if path == Path::new(TEST) {
            return Ok((Source::Test { at: Instant::now(), n: 0 }, mode.0 as usize, mode.1 as usize));
        }
        let c = Camera::open(path, mode.0, mode.1, 30)?;
        let (w, h) = (c.width, c.height);
        Ok((Source::Real(c), w, h))
    }

    fn next_into(&mut self, out: &mut Nv12) -> Result<bool> {
        match self {
            Source::Real(c) => c.next_into(out, 500),
            Source::Test { at, n } => {
                *n += 1;
                let due = *at + Duration::from_millis(*n * 1000 / 30);
                std::thread::sleep(due.saturating_duration_since(Instant::now()));
                test_picture(out, *n);
                Ok(true)
            }
        }
    }
}

/// The drawn camera: a grey ramp, a red patch at the left and a green one at the
/// right (so a mirrored picture shows), and a light bar that moves.
pub fn test_picture(f: &mut Nv12, n: u64) {
    let (w, h) = (f.w, f.h);
    let (y, uv) = f.planes_mut();
    let bar = (n as usize * 8) % w;
    for (r, row) in y.chunks_exact_mut(w).enumerate() {
        row.fill((60 + r * 100 / h) as u8);
        for v in &mut row[bar..(bar + w / 40).min(w)] {
            *v = 230;
        }
    }
    for row in uv.chunks_exact_mut(w) {
        for (x, c) in row.as_chunks_mut::<2>().0.iter_mut().enumerate() {
            *c = match x * 2 * 4 / w {
                0 | 1 => [100, 220],
                _ => [60, 50],
            };
        }
    }
}

fn camera_loop(path: &Path, mode: (u32, u32), stop: &AtomicBool, latest: &Latest, used: &Mutex<Instant>) -> Result<()> {
    let (mut cam, w, h) = Source::open(path, mode)?;
    let mut buf = Nv12::new(w, h);
    while !stop.load(Ordering::Relaxed) {
        if used.lock().unwrap().elapsed() > IDLE {
            break;
        }
        if !cam.next_into(&mut buf)? {
            continue;
        }
        std::mem::swap(&mut *latest.frame.lock().unwrap(), &mut buf);
        if (buf.w, buf.h) != (w, h) {
            buf = Nv12::new(w, h);
        }
        latest.seq.fetch_add(1, Ordering::Release);
        latest.signal.notify_all();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_picture_moves_and_has_two_sides() {
        let (mut a, mut b) = (Nv12::new(320, 240), Nv12::new(320, 240));
        test_picture(&mut a, 1);
        test_picture(&mut b, 9);
        assert_ne!(a.data, b.data);
        let (_, uv) = a.planes();
        assert_ne!(uv[..2], uv[318..320]);
    }
}
