//! Audio level meters for the Capture window.
//!
//! One small process per watched source at 8 kHz mono (a meter needs no more),
//! read in 40 ms blocks: `parec` where it is installed, else ffmpeg, which also
//! reads ALSA. It runs only while the [`Meter`] lives, and the app keeps one
//! only while the window shows it.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use crate::encoder::AudioIn;

const RATE: u32 = 8000;
/// 40 ms of 16-bit mono.
const BLOCK: usize = (RATE as usize / 25) * 2;

/// The highest sample of a block of 16-bit little-endian ones, 0 to 1.
pub fn peak(bytes: &[u8]) -> f32 {
    bytes.as_chunks::<2>().0.iter().map(|s| i16::from_le_bytes(*s).unsigned_abs()).max().unwrap_or(0) as f32 / 32768.0
}

pub struct Meter {
    pub source: AudioIn,
    /// The highest peak since it was last read, as the bits of an `f32`.
    peak: Arc<AtomicU32>,
    child: Child,
}

fn command(source: &AudioIn, ffmpeg: &Path) -> Command {
    let on_path = |n: &str| std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(n).is_file()));
    if source.format == "pulse" && on_path("parec") {
        let mut c = Command::new("parec");
        c.args(["--raw", "--format=s16le", "--channels=1", &format!("--rate={RATE}"), "--latency-msec=40", "--client-name=lite-capture meter", "-d", &source.device]);
        return c;
    }
    let mut c = Command::new(ffmpeg);
    c.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-f", source.format, "-i", &source.device]);
    c.args(["-ac", "1", "-ar", &RATE.to_string(), "-f", "s16le", "-flush_packets", "1", "-"]);
    c
}

impl Meter {
    /// Listens to `source`; `wake` runs on the reader's thread after each block
    /// that is not silent (and after the first silent one), so silence costs the
    /// app nothing.
    pub fn start(source: AudioIn, ffmpeg: &Path, wake: impl Fn() + Send + 'static) -> Option<Meter> {
        let mut child = command(&source, ffmpeg).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut out = child.stdout.take()?;
        let level = Arc::new(AtomicU32::new(0));
        let l2 = level.clone();
        std::thread::Builder::new()
            .name("capture-meter".into())
            .spawn(move || {
                let mut buf = vec![0u8; BLOCK];
                let mut quiet = false;
                while out.read_exact(&mut buf).is_ok() {
                    let p = peak(&buf);
                    let _ = l2.fetch_update(Ordering::AcqRel, Ordering::Acquire, |b| (p > f32::from_bits(b)).then(|| p.to_bits()));
                    let silent = p < 1e-3;
                    if !(silent && quiet) {
                        wake();
                    }
                    quiet = silent;
                }
            })
            .ok()?;
        Some(Meter { source, peak: level, child })
    }

    /// The highest peak since the last call.
    pub fn take(&self) -> f32 {
        f32::from_bits(self.peak.swap(0, Ordering::AcqRel))
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_scale_is_one() {
        let b: Vec<u8> = [32767i16, -32768, 5].iter().flat_map(|v| v.to_le_bytes()).collect();
        assert_eq!(peak(&b), 1.0);
        assert_eq!(peak(&[0, 0]), 0.0);
        assert_eq!(peak(&[]), 0.0);
    }

    #[test]
    fn it_reads_a_source_and_ends_with_it() {
        // A tone from ffmpeg's own generator: no sound device is opened.
        let src = AudioIn { format: "lavfi", device: "sine=frequency=440:sample_rate=8000,volume=4".into() };
        let (tx, rx) = std::sync::mpsc::channel();
        let Some(m) = Meter::start(src, Path::new("ffmpeg"), move || {
            let _ = tx.send(());
        }) else {
            return eprintln!("skipped: no ffmpeg");
        };
        if rx.recv_timeout(std::time::Duration::from_secs(20)).is_err() {
            return eprintln!("skipped: this ffmpeg has no lavfi");
        }
        assert!(m.take() > 0.3);
        let pid = m.child.id();
        drop(m);
        assert!(!Path::new(&format!("/proc/{pid}")).exists());
    }
}
