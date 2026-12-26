//! Where the sound goes. The engine writes 16-bit interleaved stereo; a sink
//! plays it at its own pace (a write blocks while its buffer is full) and
//! says how much is still waiting to be heard (`delay`), which gives the
//! position the listener hears.
//!
//! | Sink | When |
//! |---|---|
//! | `alsa` ([`alsa`]) | the kernel's PCM device, no library (the Lite session: no sound server) |
//! | `pipe` ([`pipe`]) | a sound server's own player reading stdin: `pacat`, `pw-cat`, or `aplay` (alsa-lib, `default`) |
//! | `null` | nothing heard, played at the real pace (tests) |
//! | `file:<path>` | a WAV file, written at the real pace (tests), or as fast as decoded with `file-fast:<path>` |
//!
//! [`Spec::from_env`] reads `LITE_AUDIO` (`auto`, `alsa`, `alsa:hw:1,0`,
//! `pipe`, `pipe:<command>`, `null`, `file:<path>`), else
//! `~/.config/lite/audio.conf` (`sink = ...`), else `auto`: a sound server's
//! socket in `$XDG_RUNTIME_DIR` (`pulse/native`, `pipewire-0`) picks `pipe`,
//! otherwise `alsa` on the first card, and `pipe` (`aplay`) when that
//! device is busy.

pub mod alsa;
pub mod pipe;

use std::io::{self, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub rate: u32,
    pub channels: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    S16,
    S32,
}

#[derive(Debug)]
pub enum OpenError {
    /// Another program has the device.
    Busy,
    NoDevice,
    Other(String),
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            OpenError::Busy => write!(f, "the sound device is busy"),
            OpenError::NoDevice => write!(f, "no sound device"),
            OpenError::Other(s) => write!(f, "{s}"),
        }
    }
}

pub trait Sink: Send {
    /// What the sink plays: the rate may differ from the one asked.
    fn format(&self) -> Format;
    /// Interleaved stereo frames; blocks while the buffer is full.
    fn write(&mut self, samples: &[i16]) -> io::Result<()>;
    /// Frames written but not heard yet.
    fn delay(&mut self) -> u64;
    /// Pauses or resumes. `Ok(false)`: the sink cannot hold what it has
    /// buffered (it was dropped), so the engine goes back to the position heard.
    fn pause(&mut self, on: bool) -> io::Result<bool>;
    /// Drops what is buffered (a seek, a stop).
    fn flush(&mut self) -> io::Result<()>;
    /// Plays what is buffered to the end.
    fn drain(&mut self) -> io::Result<()>;
    fn name(&self) -> String;
}

/// Which sink to open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Spec {
    Auto,
    Alsa(Option<alsa::Device>),
    Pipe(Option<String>),
    Null,
    File(PathBuf, bool),
}

impl Spec {
    pub fn parse(s: &str) -> Spec {
        let s = s.trim();
        match s {
            "" | "auto" => Spec::Auto,
            "alsa" | "hw" => Spec::Alsa(None),
            "pipe" => Spec::Pipe(None),
            "null" | "none" => Spec::Null,
            _ => {
                if let Some(d) = s.strip_prefix("alsa:") {
                    Spec::Alsa(alsa::Device::parse(d))
                } else if let Some(c) = s.strip_prefix("pipe:") {
                    Spec::Pipe(Some(c.to_string()))
                } else if let Some(p) = s.strip_prefix("file-fast:") {
                    Spec::File(PathBuf::from(p), true)
                } else if let Some(p) = s.strip_prefix("file:") {
                    Spec::File(PathBuf::from(p), false)
                } else {
                    Spec::Auto
                }
            }
        }
    }

    /// `LITE_AUDIO`, else `sink = ...` in `~/.config/lite/audio.conf`, else auto.
    pub fn from_env() -> Spec {
        if let Ok(v) = std::env::var("LITE_AUDIO") {
            return Spec::parse(&v);
        }
        let conf = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|d| d.join("lite/audio.conf"));
        if let Some(text) = conf.and_then(|p| std::fs::read_to_string(p).ok()) {
            for line in text.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    if k.trim() == "sink" {
                        return Spec::parse(v);
                    }
                }
            }
        }
        Spec::Auto
    }
}

/// A sound server's socket in the runtime directory.
pub fn sound_server() -> bool {
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR") else { return false };
    let dir = PathBuf::from(dir);
    dir.join("pulse/native").exists() || dir.join("pipewire-0").exists()
}

/// Opens the sink for `rate` Hz stereo, with about `buffer_ms` of buffer.
pub fn open(spec: &Spec, rate: u32, buffer_ms: u32) -> Result<Box<dyn Sink>, String> {
    match spec {
        Spec::Null => Ok(Box::new(Clock::new(rate, buffer_ms, None))),
        Spec::File(p, fast) => {
            let w = WavWriter::create(p, rate).map_err(|e| format!("{}: {e}", p.display()))?;
            let mut c = Clock::new(rate, buffer_ms, Some(w));
            c.fast = *fast;
            Ok(Box::new(c))
        }
        Spec::Pipe(cmd) => pipe::Pipe::open(cmd.as_deref(), rate, buffer_ms).map(|p| Box::new(p) as Box<dyn Sink>),
        Spec::Alsa(dev) => {
            let dev = dev.or_else(alsa::Device::first).ok_or("no sound card")?;
            alsa::Alsa::open(dev, rate, buffer_ms).map(|a| Box::new(a) as Box<dyn Sink>).map_err(|e| e.to_string())
        }
        Spec::Auto => {
            if sound_server() {
                if let Ok(p) = pipe::Pipe::open(None, rate, buffer_ms) {
                    return Ok(Box::new(p));
                }
            }
            match alsa::Device::first().ok_or(OpenError::NoDevice).and_then(|d| alsa::Alsa::open(d, rate, buffer_ms)) {
                Ok(a) => Ok(Box::new(a)),
                // Busy (or odd): alsa-lib's own player goes through `default`.
                Err(e) => pipe::Pipe::open(None, rate, buffer_ms).map(|p| Box::new(p) as Box<dyn Sink>).map_err(|pe| format!("{e}; {pe}")),
            }
        }
    }
}

/// A sink with no device: frames are "heard" at the real pace, after a
/// buffer like a card's. Optionally writes what it gets to a WAV file.
pub struct Clock {
    fmt: Format,
    buffer: u64,
    started: Option<Instant>,
    /// Frames heard before `started` (pauses).
    base: u64,
    written: u64,
    paused: bool,
    pub fast: bool,
    wav: Option<WavWriter>,
}

impl Clock {
    pub fn new(rate: u32, buffer_ms: u32, wav: Option<WavWriter>) -> Clock {
        Clock { fmt: Format { rate, channels: 2 }, buffer: rate as u64 * buffer_ms as u64 / 1000, started: None, base: 0, written: 0, paused: false, fast: false, wav }
    }

    fn heard(&self) -> u64 {
        if self.fast {
            return self.written;
        }
        let run = self.started.map(|t| (t.elapsed().as_secs_f64() * self.fmt.rate as f64) as u64).unwrap_or(0);
        (self.base + run).min(self.written)
    }
}

impl Sink for Clock {
    fn format(&self) -> Format {
        self.fmt
    }

    fn write(&mut self, samples: &[i16]) -> io::Result<()> {
        if let Some(w) = &mut self.wav {
            w.write(samples)?;
        }
        if self.paused {
            self.pause(false)?;
        }
        self.written += (samples.len() / 2) as u64;
        if self.fast {
            return Ok(());
        }
        if self.started.is_none() {
            self.started = Some(Instant::now());
        }
        // Block while more than the buffer waits.
        let ahead = self.written.saturating_sub(self.heard());
        if ahead > self.buffer {
            std::thread::sleep(Duration::from_secs_f64((ahead - self.buffer) as f64 / self.fmt.rate as f64));
        }
        Ok(())
    }

    fn delay(&mut self) -> u64 {
        self.written - self.heard()
    }

    fn pause(&mut self, on: bool) -> io::Result<bool> {
        if on && !self.paused {
            self.base = self.heard();
            self.started = None;
        } else if !on && self.paused {
            self.started = Some(Instant::now());
        }
        self.paused = on;
        Ok(true)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.written = self.heard();
        self.base = self.written;
        self.started = None;
        self.paused = false;
        Ok(())
    }

    fn drain(&mut self) -> io::Result<()> {
        let left = self.delay();
        if !self.fast && left > 0 {
            std::thread::sleep(Duration::from_secs_f64(left as f64 / self.fmt.rate as f64));
        }
        if let Some(w) = &mut self.wav {
            w.finish()?;
        }
        Ok(())
    }

    fn name(&self) -> String {
        match &self.wav {
            Some(w) => format!("file {}", w.path.display()),
            None => "null".into(),
        }
    }
}

/// A 16-bit WAV file, stereo unless said, its header fixed up as it grows.
pub struct WavWriter {
    file: std::io::BufWriter<std::fs::File>,
    path: PathBuf,
    rate: u32,
    channels: u16,
    bytes: u32,
}

impl WavWriter {
    pub fn create(path: &Path, rate: u32) -> io::Result<WavWriter> {
        WavWriter::with(path, rate, 2)
    }

    pub fn with(path: &Path, rate: u32, channels: u16) -> io::Result<WavWriter> {
        let file = std::fs::File::create(path)?;
        let mut w = WavWriter { file: std::io::BufWriter::new(file), path: path.to_path_buf(), rate, channels, bytes: 0 };
        w.header()?;
        Ok(w)
    }

    pub fn rate(&self) -> u32 {
        self.rate
    }

    fn header(&mut self) -> io::Result<()> {
        let (f, frame) = (&mut self.file, self.channels * 2);
        f.write_all(b"RIFF")?;
        f.write_all(&(36 + self.bytes).to_le_bytes())?;
        f.write_all(b"WAVEfmt ")?;
        f.write_all(&16u32.to_le_bytes())?;
        f.write_all(&1u16.to_le_bytes())?;
        f.write_all(&self.channels.to_le_bytes())?;
        f.write_all(&self.rate.to_le_bytes())?;
        f.write_all(&(self.rate * frame as u32).to_le_bytes())?;
        f.write_all(&frame.to_le_bytes())?;
        f.write_all(&16u16.to_le_bytes())?;
        f.write_all(b"data")?;
        f.write_all(&self.bytes.to_le_bytes())
    }

    pub fn write(&mut self, samples: &[i16]) -> io::Result<()> {
        let mut buf = Vec::with_capacity(samples.len() * 2);
        for s in samples {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        self.file.write_all(&buf)?;
        self.bytes = self.bytes.saturating_add(buf.len() as u32);
        Ok(())
    }

    pub fn finish(&mut self) -> io::Result<()> {
        self.file.seek(SeekFrom::Start(0))?;
        self.header()?;
        self.file.seek(SeekFrom::End(0))?;
        self.file.flush()
    }
}

impl Drop for WavWriter {
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs() {
        assert_eq!(Spec::parse("null"), Spec::Null);
        assert_eq!(Spec::parse("alsa:hw:1,3"), Spec::Alsa(Some(alsa::Device { card: 1, device: 3 })));
        assert_eq!(Spec::parse("pipe:cat"), Spec::Pipe(Some("cat".into())));
        assert_eq!(Spec::parse("file:/tmp/a.wav"), Spec::File("/tmp/a.wav".into(), false));
        assert_eq!(Spec::parse(""), Spec::Auto);
    }

    #[test]
    fn clock_paces_and_pauses() {
        let mut c = Clock::new(8000, 100, None);
        let block = vec![0i16; 2 * 800]; // 100 ms
        let t = Instant::now();
        for _ in 0..4 {
            c.write(&block).unwrap();
        }
        // 400 ms written, 100 ms of buffer: about 300 ms of waiting.
        let took = t.elapsed().as_millis();
        assert!((250..600).contains(&took), "{took}");
        assert!(c.delay() <= 900);
        c.pause(true).unwrap();
        let d = c.delay();
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(c.delay(), d);
        c.flush().unwrap();
        assert_eq!(c.delay(), 0);
    }

    #[test]
    fn wav_file_has_a_valid_header() {
        let dir = std::env::temp_dir().join(format!("lite-audio-wav-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.wav");
        {
            let mut w = WavWriter::create(&p, 44100).unwrap();
            w.write(&[1, 2, 3, 4]).unwrap();
            w.finish().unwrap();
        }
        let b = std::fs::read(&p).unwrap();
        assert_eq!(&b[0..4], b"RIFF");
        assert_eq!(u32::from_le_bytes(b[40..44].try_into().unwrap()), 8);
        assert_eq!(b.len(), 52);
        std::fs::remove_dir_all(dir).ok();
    }
}
