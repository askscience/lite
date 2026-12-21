//! Raw PCM into another program's stdin: the sound server's own player
//! (`pacat` for PulseAudio or pipewire-pulse, `pw-cat` for PipeWire) or
//! `aplay`, which goes through alsa-lib's `default` device (dmix, the
//! user's `.asoundrc`). Used when a sound server owns the card, or when the
//! card is busy.
//!
//! The pipe gives no position, so what is heard is counted from the time
//! the first frame went in (`delay` = written minus elapsed). A pause stops
//! the program (what it buffered is lost) and the engine starts again from
//! the position heard.

use std::io::{self, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::Instant;

use super::{Format, Sink};

pub struct Pipe {
    cmd: String,
    child: Child,
    stdin: Option<ChildStdin>,
    fmt: Format,
    started: Option<Instant>,
    written: u64,
    bytes: Vec<u8>,
    buffer_ms: u32,
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
}

/// The player for this machine: a sound server's when it runs, else aplay.
pub fn default_command(rate: u32, buffer_ms: u32) -> Option<String> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from);
    let pulse = runtime.as_ref().is_some_and(|d| d.join("pulse/native").exists());
    let pipewire = runtime.as_ref().is_some_and(|d| d.join("pipewire-0").exists());
    if pulse && on_path("pacat") {
        return Some(format!("pacat --raw --format=s16le --rate={rate} --channels=2 --latency-msec={buffer_ms} --client-name=Lite --stream-name=Music"));
    }
    if pipewire && on_path("pw-cat") {
        return Some(format!("pw-cat --playback --raw --format=s16 --rate={rate} --channels=2 --latency={buffer_ms}ms --media-role=Music -"));
    }
    if on_path("aplay") {
        return Some(format!("aplay -q -t raw -f S16_LE -r {rate} -c 2 --buffer-time={} -", buffer_ms * 1000));
    }
    None
}

impl Pipe {
    /// `cmd`: a shell command reading raw S16LE stereo at `rate` from stdin
    /// (`{rate}` in it is replaced); none: [`default_command`].
    pub fn open(cmd: Option<&str>, rate: u32, buffer_ms: u32) -> Result<Pipe, String> {
        let cmd = match cmd {
            Some(c) => c.replace("{rate}", &rate.to_string()),
            None => default_command(rate, buffer_ms).ok_or("no pacat, pw-cat or aplay")?,
        };
        let mut child = Command::new("sh")
            .arg("-c")
            .arg(format!("exec {cmd}"))
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{cmd}: {e}"))?;
        let stdin = child.stdin.take();
        Ok(Pipe { cmd, child, stdin, fmt: Format { rate, channels: 2 }, started: None, written: 0, bytes: Vec::new(), buffer_ms })
    }

    fn heard(&self) -> u64 {
        let run = self.started.map(|t| (t.elapsed().as_secs_f64() * self.fmt.rate as f64) as u64).unwrap_or(0);
        run.min(self.written)
    }

    fn restart(&mut self) -> io::Result<()> {
        self.stop();
        let mut p = Pipe::open(Some(&self.cmd), self.fmt.rate, self.buffer_ms).map_err(io::Error::other)?;
        std::mem::swap(&mut self.child, &mut p.child);
        self.stdin = p.stdin.take();
        self.started = None;
        self.written = 0;
        Ok(())
    }

    fn stop(&mut self) {
        self.stdin = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Sink for Pipe {
    fn format(&self) -> Format {
        self.fmt
    }

    fn write(&mut self, samples: &[i16]) -> io::Result<()> {
        if self.stdin.is_none() {
            self.restart()?;
        }
        self.bytes.clear();
        for s in samples {
            self.bytes.extend_from_slice(&s.to_le_bytes());
        }
        if self.started.is_none() {
            self.started = Some(Instant::now());
        }
        let Some(stdin) = self.stdin.as_mut() else { return Err(io::Error::other("no player")) };
        stdin.write_all(&self.bytes)?;
        self.written += (samples.len() / 2) as u64;
        Ok(())
    }

    fn delay(&mut self) -> u64 {
        self.written - self.heard()
    }

    fn pause(&mut self, on: bool) -> io::Result<bool> {
        if on {
            self.stop();
        }
        Ok(false)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stop();
        self.started = None;
        self.written = 0;
        Ok(())
    }

    fn drain(&mut self) -> io::Result<()> {
        // Closing stdin lets the player finish what it has.
        self.stdin = None;
        let _ = self.child.wait();
        self.started = None;
        self.written = 0;
        Ok(())
    }

    fn name(&self) -> String {
        format!("pipe `{}`", self.cmd)
    }
}
