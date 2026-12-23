//! The video editor: projects, media analysis, preview, export and HTML
//! graphics. Ported from LiteAura's `plugins/capture/src/editor`; the window
//! and the MCP server call it directly (LiteAura's HTTP routes are [`ops`]).

pub mod analyze;
pub mod compose;
pub mod edit;
pub mod export;
pub mod level;
pub mod media;
pub mod ops;
pub mod preview;
pub mod project;
pub mod render;
pub mod speech;
pub mod summary;
pub mod transcribe;
pub mod voice;

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use crate::encoder::{self, Backend};
use crate::Result;

/// The H.264 encoder of previews, proxies and exports, probed once (its
/// answer is kept on disk). `LITE_CAPTURE_ENCODER=x264` keeps the GPU out.
pub fn backend() -> &'static Backend {
    static B: OnceLock<Backend> = OnceLock::new();
    B.get_or_init(|| match std::env::var("LITE_CAPTURE_ENCODER").ok().as_deref() {
        Some("x264") => Backend::X264 { preset: "superfast".into() },
        _ => encoder::choose_cached(Path::new("ffmpeg"), "superfast", &media::cache_dir().join("encoder.cache")),
    })
}

/// What `backend` needs before the inputs, at the end of the filter chain,
/// and as encoder options, at constant quality `q` (lower is better). A
/// software encoder takes `preset`; OpenH264 only knows a bitrate, reckoned
/// from the picture's size.
pub(crate) fn h264(backend: &Backend, q: u32, preset: &str, (w, h, fps): (u32, u32, u32)) -> (Vec<String>, &'static str, Vec<String>) {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    match backend {
        Backend::Vaapi { device } => (
            vec!["-vaapi_device".into(), device.display().to_string()],
            "format=nv12,hwupload",
            s(&["-c:v", "h264_vaapi", "-rc_mode", "CQP", "-bf", "0", "-qp", &q.to_string()]),
        ),
        Backend::OpenH264 => {
            let bpp = 0.1 * 2f64.powf((22.0 - q as f64) / 4.5);
            let kbps = ((w * h) as f64 * fps as f64 * bpp / 1000.0).clamp(200.0, 40_000.0) as u32;
            (Vec::new(), "format=yuv420p", s(&["-c:v", "libopenh264", "-b:v", &format!("{kbps}k")]))
        }
        Backend::X264 { .. } => (Vec::new(), "format=yuv420p", s(&["-c:v", "libx264", "-preset", preset, "-crf", &q.to_string(), "-bf", "0"])),
    }
}

/// The programs the preview runs now, so closing the editor ends them.
static RUNNING: Mutex<Vec<u32>> = Mutex::new(Vec::new());

thread_local! {
    /// This thread works for the preview only (an export's programs go on
    /// when the editor closes).
    static PREVIEW: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn in_preview() {
    PREVIEW.set(true);
}

fn running() -> MutexGuard<'static, Vec<u32>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Starts a program, at low priority.
pub(crate) fn spawn_low(cmd: &mut Command) -> Result<Child> {
    use std::os::unix::process::CommandExt;
    // SAFETY: setpriority is async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            Ok(())
        });
    }
    let child = cmd.spawn()?;
    if PREVIEW.get() {
        running().push(child.id());
    }
    Ok(child)
}

/// Waits for a program of [`spawn_low`] that closed its output. Reaped under
/// the lock: a pid in the list is always our child's.
pub(crate) fn reap(child: &mut Child) -> Result<ExitStatus> {
    let mut r = running();
    let status = child.wait()?;
    r.retain(|p| *p != child.id());
    Ok(status)
}

/// Runs a background program (ffmpeg, the graphics renderer) at low priority
/// and waits for it; its standard output is thrown away.
pub(crate) fn run_low(cmd: &mut Command) -> Result<Output> {
    use std::io::Read;
    let mut child = spawn_low(cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()))?;
    let mut stderr = Vec::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = e.read_to_end(&mut stderr);
    }
    Ok(Output { status: reap(&mut child)?, stdout: Vec::new(), stderr })
}

/// Ends the background programs of the preview (never an export's).
pub(crate) fn stop_running() {
    for pid in running().iter() {
        // SAFETY: a signal to our own child, not yet reaped.
        unsafe { libc::kill(*pid as i32, libc::SIGTERM) };
    }
}

/// A folder of our own for one job's files, removed when dropped.
pub(crate) struct Work(pub PathBuf);

impl Work {
    pub fn new(what: &str) -> Result<Work> {
        let d = std::env::temp_dir().join(format!("lite-capture-{what}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&d)?;
        Ok(Work(d))
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
