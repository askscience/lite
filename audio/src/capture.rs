//! Recording: mono 16-bit samples at the rate the caller asks (16 kHz for
//! speech), from the microphone or from a file.
//!
//! | Source | When |
//! |---|---|
//! | `alsa` ([`crate::sink::alsa::AlsaCapture`]) | the kernel's capture device, no library (the Lite session) |
//! | `pipe` | a sound server's recorder writing raw PCM on stdout: `pw-record`, `parec`, or `arecord` |
//! | `file:<path>` | a sound file (WAV, FLAC, MP3...) read at the real pace, then silence; `file-fast:<path>` as fast as asked (tests) |
//! | `null` | silence at the real pace |
//!
//! [`SourceSpec::from_env`] reads `LITE_AUDIO_IN` (same forms as
//! `LITE_AUDIO`: `auto`, `alsa`, `alsa:hw:0,0`, `pipe`, `pipe:<command>`,
//! `file:<path>`, `null`), else `source = ...` in `~/.config/lite/audio.conf`,
//! else `auto`: a sound server's socket picks `pipe`, otherwise `alsa` on the
//! first capture device, and `pipe` (`arecord`) when that device is busy.
//!
//! Whatever the card gives (stereo, 48 kHz, 32-bit) is turned into mono at
//! the asked rate here: channels averaged, the rate lowered by averaging
//! each output period's input (an anti-aliasing box filter good enough for
//! speech) or raised linearly.

use std::io::{self, Read};
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use crate::decode::Decoder;
use crate::sink::alsa::{AlsaCapture, Device};
use crate::sink::OpenError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SourceSpec {
    Auto,
    Alsa(Option<Device>),
    Pipe(Option<String>),
    /// A sound file; `true`: as fast as read (no real-time pacing).
    File(PathBuf, bool),
    Null,
}

impl SourceSpec {
    pub fn parse(s: &str) -> SourceSpec {
        let s = s.trim();
        match s {
            "" | "auto" => SourceSpec::Auto,
            "alsa" | "hw" => SourceSpec::Alsa(None),
            "pipe" => SourceSpec::Pipe(None),
            "null" | "none" => SourceSpec::Null,
            _ => {
                if let Some(d) = s.strip_prefix("alsa:") {
                    SourceSpec::Alsa(Device::parse(d))
                } else if let Some(c) = s.strip_prefix("pipe:") {
                    SourceSpec::Pipe(Some(c.to_string()))
                } else if let Some(p) = s.strip_prefix("file-fast:") {
                    SourceSpec::File(PathBuf::from(p), true)
                } else if let Some(p) = s.strip_prefix("file:") {
                    SourceSpec::File(PathBuf::from(p), false)
                } else {
                    SourceSpec::Auto
                }
            }
        }
    }

    /// `LITE_AUDIO_IN`, else `source = ...` in `~/.config/lite/audio.conf`, else auto.
    pub fn from_env() -> SourceSpec {
        if let Ok(v) = std::env::var("LITE_AUDIO_IN") {
            return SourceSpec::parse(&v);
        }
        let conf = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|d| d.join("lite/audio.conf"));
        if let Some(text) = conf.and_then(|p| std::fs::read_to_string(p).ok()) {
            for line in text.lines() {
                if let Some((k, v)) = line.split_once('=') {
                    if k.trim() == "source" {
                        return SourceSpec::parse(v);
                    }
                }
            }
        }
        SourceSpec::Auto
    }
}

/// Where the samples come from, before conversion.
enum Raw {
    Alsa(AlsaCapture),
    Pipe { child: Child, out: ChildStdout, rate: u32 },
    File { dec: Decoder, buf: Vec<i16>, pos: usize, fast: bool, started: Option<Instant>, given: u64, ended: bool },
    Null { rate: u32, started: Option<Instant>, given: u64 },
}

/// An open source giving mono 16-bit samples at [`Capture::rate`].
pub struct Capture {
    raw: Raw,
    rate: u32,
    conv: Converter,
    tmp: Vec<i16>,
    name: String,
}

impl Drop for Capture {
    fn drop(&mut self) {
        if let Raw::Pipe { child, .. } = &mut self.raw {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// The recorders tried for `pipe`, in order: raw s16le mono at `{rate}` on stdout.
const RECORDERS: [(&str, &str); 3] = [
    ("pw-record", "pw-record --rate {rate} --channels 1 --format s16 -"),
    ("parec", "parec --raw --rate={rate} --channels=1 --format=s16le"),
    ("arecord", "arecord -q -t raw -f S16_LE -r {rate} -c 1"),
];

/// The same with little kept back, to be heard or played along with.
const RECORDERS_AT_ONCE: [(&str, &str); 3] = [
    ("pw-record", "pw-record --latency 10ms --rate {rate} --channels 1 --format s16 -"),
    ("parec", "parec --raw --latency-msec=10 --rate={rate} --channels=1 --format=s16le"),
    ("arecord", "arecord -q -t raw -f S16_LE -r {rate} -c 1 --buffer-time=80000 --period-time=5000"),
];

fn on_path(cmd: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(cmd).is_file()))
}

/// Opens `spec` for mono samples at `rate` Hz.
pub fn open(spec: &SourceSpec, rate: u32) -> Result<Capture, String> {
    open_raw(spec, rate, &RECORDERS).map(|raw| Capture::new(raw, Some(rate)))
}

/// The same for music: samples as the card gives them, at its own rate when it
/// does not take `rate` ([`Capture::rate`] says), and as soon as they come.
pub fn open_music(spec: &SourceSpec, rate: u32) -> Result<Capture, String> {
    open_raw(spec, rate, &RECORDERS_AT_ONCE).map(|raw| Capture::new(raw, None))
}

fn open_raw(spec: &SourceSpec, rate: u32, recorders: &[(&str, &str); 3]) -> Result<Raw, String> {
    let raw = match spec {
        SourceSpec::Null => Raw::Null { rate, started: None, given: 0 },
        SourceSpec::File(p, fast) => Raw::File { dec: Decoder::open_file(p)?, buf: Vec::new(), pos: 0, fast: *fast, started: None, given: 0, ended: false },
        SourceSpec::Pipe(cmd) => pipe(cmd.as_deref(), rate, recorders)?,
        SourceSpec::Alsa(dev) => {
            let dev = dev.or_else(Device::first_capture).ok_or("no microphone")?;
            Raw::Alsa(AlsaCapture::open(dev, rate, 200).map_err(|e| e.to_string())?)
        }
        SourceSpec::Auto => {
            if crate::sink::sound_server() {
                if let Ok(p) = pipe(None, rate, recorders) {
                    return Ok(p);
                }
            }
            match Device::first_capture().ok_or(OpenError::NoDevice).and_then(|d| AlsaCapture::open(d, rate, 200)) {
                Ok(a) => Raw::Alsa(a),
                Err(e) => pipe(None, rate, recorders).map_err(|pe| format!("{e}; {pe}"))?,
            }
        }
    };
    Ok(raw)
}

fn pipe(cmd: Option<&str>, rate: u32, recorders: &[(&str, &str); 3]) -> Result<Raw, String> {
    let line = match cmd {
        Some(c) => c.replace("{rate}", &rate.to_string()),
        None => {
            let (_, c) = recorders.iter().find(|(bin, _)| on_path(bin)).ok_or("no recorder (pw-record, parec or arecord)")?;
            c.replace("{rate}", &rate.to_string())
        }
    };
    let mut child = Command::new("sh").arg("-c").arg(format!("exec {line}")).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|e| format!("{line}: {e}"))?;
    let out = child.stdout.take().ok_or("no stdout")?;
    Ok(Raw::Pipe { child, out, rate })
}

impl Capture {
    /// `rate`: what it gives; `None`: as it comes.
    fn new(raw: Raw, rate: Option<u32>) -> Capture {
        let (from, channels, name) = match &raw {
            Raw::Alsa(a) => (a.rate(), a.channels(), format!("alsa {} Hz {} ch", a.rate(), a.channels())),
            Raw::Pipe { rate, .. } => (*rate, 1, "pipe".to_string()),
            Raw::File { dec, .. } => (dec.rate, 2, "file".to_string()),
            Raw::Null { rate, .. } => (*rate, 1, "null".to_string()),
        };
        let rate = rate.unwrap_or(from);
        Capture { raw, rate, conv: Converter::new(from, rate, channels), tmp: Vec::new(), name }
    }

    /// The rate of what [`Capture::read`] gives.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Reads about `out.len()` samples' worth of sound and appends the mono
    /// samples to `out`; blocks until there are some. `Ok(0)` at the end of
    /// a file source.
    pub fn read(&mut self, want: usize, out: &mut Vec<i16>) -> io::Result<usize> {
        let before = out.len();
        let ch = self.conv.channels as usize;
        let src_want = ((want as u64 * self.conv.from as u64 / self.rate as u64) as usize).max(1) * ch;
        self.tmp.resize(src_want, 0);
        let got = match &mut self.raw {
            Raw::Alsa(a) => a.read(&mut self.tmp)?,
            Raw::Pipe { out, .. } => {
                let bytes = bytemuck_i16(&mut self.tmp);
                let n = out.read(bytes)?;
                if n == 0 {
                    return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the recorder stopped"));
                }
                // An odd byte would split a sample: read the other half.
                if n % 2 == 1 {
                    out.read_exact(&mut bytes[n..n + 1])?;
                }
                n.div_ceil(2)
            }
            Raw::File { dec, buf, pos, fast, started, given, ended } => {
                let mut n = 0;
                while n < src_want {
                    if *pos >= buf.len() {
                        buf.clear();
                        *pos = 0;
                        if *ended || !dec.next(buf, 1.0).map_err(io::Error::other)? {
                            *ended = true;
                            break;
                        }
                    }
                    let take = (buf.len() - *pos).min(src_want - n);
                    self.tmp[n..n + take].copy_from_slice(&buf[*pos..*pos + take]);
                    *pos += take;
                    n += take;
                }
                if !*fast {
                    pace(started, given, (n / 2) as u64, dec.rate);
                }
                if n == 0 {
                    return Ok(0);
                }
                n
            }
            Raw::Null { rate, started, given } => {
                self.tmp.fill(0);
                pace(started, given, src_want as u64, *rate);
                src_want
            }
        };
        self.conv.process(&self.tmp[..got - got % ch], out);
        Ok(out.len() - before)
    }
}

/// Sleeps so that `given` frames at `rate` are not ahead of the clock.
fn pace(started: &mut Option<Instant>, given: &mut u64, frames: u64, rate: u32) {
    let t0 = *started.get_or_insert_with(Instant::now);
    *given += frames;
    let due = Duration::from_secs_f64(*given as f64 / rate as f64);
    if let Some(wait) = due.checked_sub(t0.elapsed()) {
        std::thread::sleep(wait);
    }
}

fn bytemuck_i16(s: &mut [i16]) -> &mut [u8] {
    // SAFETY: i16 has no padding and u8 has alignment 1; the length doubles.
    unsafe { std::slice::from_raw_parts_mut(s.as_mut_ptr() as *mut u8, s.len() * 2) }
}

/// Interleaved `channels` at `from` Hz into mono at `to` Hz, streaming.
pub struct Converter {
    from: u32,
    to: u32,
    channels: u16,
    /// Downsampling: the input position (in output periods) and the running sum.
    acc: f64,
    weight: f64,
    phase: f64,
    /// Upsampling: the previous sample.
    prev: f32,
}

impl Converter {
    pub fn new(from: u32, to: u32, channels: u16) -> Converter {
        Converter { from, to, channels: channels.max(1), acc: 0.0, weight: 0.0, phase: 0.0, prev: 0.0 }
    }

    pub fn process(&mut self, input: &[i16], out: &mut Vec<i16>) {
        let ch = self.channels as usize;
        let mono = input.chunks_exact(ch).map(|f| f.iter().map(|&s| s as f32).sum::<f32>() / ch as f32);
        if self.from == self.to {
            out.extend(mono.map(|s| s as i16));
            return;
        }
        // One input sample spans `step` output periods.
        let step = self.to as f64 / self.from as f64;
        if step < 1.0 {
            // Area averaging: each output sample is the mean of the input
            // falling in its period (fractional edges weighted).
            for s in mono {
                let s = s as f64;
                let mut left = step;
                while self.phase + left >= 1.0 {
                    let part = 1.0 - self.phase;
                    self.acc += s * part;
                    self.weight += part;
                    out.push((self.acc / self.weight).round().clamp(-32768.0, 32767.0) as i16);
                    left -= part;
                    self.acc = 0.0;
                    self.weight = 0.0;
                    self.phase = 0.0;
                }
                self.acc += s * left;
                self.weight += left;
                self.phase += left;
            }
        } else {
            // Linear interpolation between the previous sample and this one.
            for s in mono {
                while self.phase < 1.0 {
                    out.push((self.prev + (s - self.prev) * self.phase as f32).round() as i16);
                    self.phase += 1.0 / step;
                }
                self.phase -= 1.0;
                self.prev = s;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs() {
        assert_eq!(SourceSpec::parse("alsa:hw:0,1"), SourceSpec::Alsa(Some(Device { card: 0, device: 1 })));
        assert_eq!(SourceSpec::parse("file-fast:/a.wav"), SourceSpec::File("/a.wav".into(), true));
        assert_eq!(SourceSpec::parse("pipe:cat x"), SourceSpec::Pipe(Some("cat x".into())));
        assert_eq!(SourceSpec::parse("null"), SourceSpec::Null);
        assert_eq!(SourceSpec::parse(""), SourceSpec::Auto);
    }

    #[test]
    fn stereo_48k_becomes_mono_16k() {
        let mut c = Converter::new(48_000, 16_000, 2);
        let input: Vec<i16> = (0..4800).flat_map(|_| [1000i16, 3000]).collect();
        let mut out = Vec::new();
        c.process(&input, &mut out);
        assert!((1599..=1600).contains(&out.len()), "{}", out.len());
        assert!(out.iter().all(|&s| s == 2000));
    }

    #[test]
    fn rates_44100_and_8000_keep_the_length() {
        let mut c = Converter::new(44_100, 16_000, 1);
        let mut out = Vec::new();
        for _ in 0..10 {
            c.process(&[500i16; 4410], &mut out);
        }
        assert!((15_999..=16_001).contains(&out.len()), "{}", out.len());
        let mut c = Converter::new(8_000, 16_000, 1);
        let mut out = Vec::new();
        c.process(&[100i16; 800], &mut out);
        assert!((1599..=1601).contains(&out.len()), "{}", out.len());
    }

    #[test]
    fn a_tone_file_reads_at_16k_mono() {
        let dir = tempfile_dir();
        let p = dir.join("t.wav");
        crate::tone::write_wav(&p, 440.0, 1.0, 44_100).unwrap();
        let mut cap = open(&SourceSpec::File(p, true), 16_000).unwrap();
        let mut all = Vec::new();
        while cap.read(1600, &mut all).unwrap() > 0 {}
        assert!((15_900..=16_100).contains(&all.len()), "{}", all.len());
        std::fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn a_pipe_source_reads_raw_samples() {
        let mut cap = open(&SourceSpec::Pipe(Some("head -c 3200 /dev/zero".into())), 16_000).unwrap();
        let mut all = Vec::new();
        while let Ok(n) = cap.read(800, &mut all) {
            if n == 0 {
                break;
            }
        }
        assert_eq!(all.len(), 1600);
    }

    fn tempfile_dir() -> PathBuf {
        let d = std::env::temp_dir().join(format!("lite-audio-cap-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }
}
