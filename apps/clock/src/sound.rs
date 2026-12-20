//! Ring tones: the five sounds of LiteAura's `web/sounds.js` synthesized into
//! small WAV files (written once to the runtime directory) and played by the
//! system's player (`pw-play`, `paplay` or `aplay`, the first one found). The app
//! keeps no audio stream open: a ringing alarm starts the player again each time
//! the file ends, for at most a minute. Without a player the clock is silent.

use std::f32::consts::PI;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const RATE: u32 = 22_050;
const PLAYERS: [&str; 3] = ["pw-play", "paplay", "aplay"];
/// How long an alarm keeps sounding (the ring itself stays on screen).
const MAX_RING: Duration = Duration::from_secs(60);
/// About this many seconds of sound per file while ringing.
const LOOP_SECS: f32 = 4.0;

#[derive(Clone, Copy)]
enum Wave {
    Sine,
    Square,
}

/// One note: (frequency, start, duration, wave, gain, attack).
type Note = (f32, f32, f32, Wave, f32, f32);

/// A sound: one phrase and how often it repeats.
fn phrase(sound: &str) -> (f32, Vec<Note>) {
    use Wave::{Sine, Square};
    match sound {
        "digital" => (0.9, (0..2).map(|i| (2093.0, i as f32 * 0.18, 0.1, Square, 0.08, 0.01)).collect()),
        "chime" => (2.0, [1318.5, 1046.5, 784.0].iter().enumerate().map(|(i, &f)| (f, i as f32 * 0.28, 1.1, Sine, 0.25, 0.01)).collect()),
        "gentle" => (2.4, [523.25, 659.25, 784.0, 1046.5].iter().enumerate().map(|(i, &f)| (f, i as f32 * 0.22, 0.9, Sine, 0.18, 0.08)).collect()),
        "bell" => {
            let mut notes = Vec::new();
            for (freq, start, gain) in [(659.25, 0.0, 0.25), (523.25, 0.6, 0.2)] {
                for (ratio, g, dur) in [(1.0, 1.0, 2.2), (2.76, 0.45, 1.4), (5.4, 0.25, 0.8), (8.93, 0.12, 0.5)] {
                    notes.push((freq * ratio, start, dur, Sine, gain * g, 0.004));
                }
            }
            (2.6, notes)
        }
        _ => (1.0, (0..4).map(|i| (880.0, i as f32 * 0.12, 0.08, Square, 0.12, 0.01)).collect()),
    }
}

/// The samples of `repeat` phrases of `sound`, 16 bit mono.
fn synth(sound: &str, repeat: usize) -> Vec<i16> {
    let (period, notes) = phrase(sound);
    let tail = notes.iter().map(|n| n.1 + n.2).fold(0.0f32, f32::max);
    let len = ((period * (repeat.max(1) - 1) as f32 + tail + 0.05) * RATE as f32) as usize;
    let mut buf = vec![0f32; len];
    for k in 0..repeat.max(1) {
        for &(freq, start, dur, wave, gain, attack) in &notes {
            let t0 = start + k as f32 * period;
            let first = (t0 * RATE as f32) as usize;
            let n = (dur * RATE as f32) as usize;
            let decay = (0.0001f32 / gain).ln();
            for i in 0..n {
                let Some(slot) = buf.get_mut(first + i) else { break };
                let t = i as f32 / RATE as f32;
                let env = if t < attack { gain * t / attack } else { gain * (decay * (t - attack) / (dur - attack).max(1e-3)).exp() };
                let ph = (freq * t).fract();
                let v = match wave {
                    Wave::Sine => (2.0 * PI * ph).sin(),
                    Wave::Square => {
                        if ph < 0.5 {
                            0.6
                        } else {
                            -0.6
                        }
                    }
                };
                *slot += v * env;
            }
        }
    }
    buf.iter().map(|v| (v.clamp(-1.0, 1.0) * 30_000.0) as i16).collect()
}

fn wav(samples: &[i16]) -> Vec<u8> {
    let data = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&RATE.to_le_bytes());
    out.extend_from_slice(&(RATE * 2).to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

/// The WAV file for `sound` (`looped`: a few seconds of it, else one phrase),
/// written the first time; with its length.
fn file(sound: &str, looped: bool) -> Option<(PathBuf, Duration)> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("lite");
    let name = format!("clock-{sound}{}.wav", if looped { "-loop" } else { "" });
    let path = dir.join(name);
    let (period, _) = phrase(sound);
    let repeat = if looped { (LOOP_SECS / period).ceil() as usize } else { 1 };
    let samples_len;
    if let Ok(meta) = std::fs::metadata(&path) {
        samples_len = (meta.len().saturating_sub(44) / 2) as usize;
    } else {
        let samples = synth(sound, repeat);
        samples_len = samples.len();
        std::fs::create_dir_all(&dir).ok()?;
        lite_core::paths::write_atomic(&path, &wav(&samples)).ok()?;
    }
    // Ring again one period after the last phrase starts, not after its tail.
    let len = if looped { Duration::from_secs_f32(period * repeat as f32) } else { Duration::from_secs_f32(samples_len as f32 / RATE as f32) };
    Some((path, len))
}

#[derive(Default)]
pub struct Ringer {
    child: Option<Child>,
    /// The sound ringing now, when ringing.
    ringing: Option<String>,
    started: Option<Instant>,
    /// When the file playing now ends.
    next: Option<Instant>,
    /// Which of [`PLAYERS`] works; `Some(None)` when none does.
    player: Option<Option<usize>>,
}

impl Ringer {
    fn spawn(&mut self, path: &std::path::Path) -> bool {
        self.kill();
        let order: Vec<usize> = match self.player {
            Some(None) => return false,
            Some(Some(i)) => vec![i],
            None => (0..PLAYERS.len()).collect(),
        };
        for i in order {
            let mut cmd = Command::new(PLAYERS[i]);
            if PLAYERS[i] == "aplay" {
                cmd.arg("-q");
            }
            if let Ok(child) = cmd.arg(path).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
                self.player = Some(Some(i));
                self.child = Some(child);
                return true;
            }
        }
        self.player = Some(None);
        false
    }

    fn kill(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    /// Plays one phrase of `sound` (the editors' preview).
    pub fn preview(&mut self, sound: &str) {
        self.ringing = None;
        self.next = None;
        if self.player == Some(None) {
            return;
        }
        if let Some((path, _)) = file(sound, false) {
            self.spawn(&path);
        }
    }

    /// Rings `sound` until [`Ringer::stop`]; a call while it already rings that
    /// sound changes nothing.
    pub fn ring(&mut self, sound: &str) {
        if self.ringing.as_deref() == Some(sound) {
            return;
        }
        self.ringing = Some(sound.to_string());
        self.started = Some(Instant::now());
        self.next = None;
        self.poll(Instant::now());
    }

    pub fn stop(&mut self) {
        if self.ringing.take().is_some() {
            self.kill();
        }
        self.next = None;
    }

    /// Starts the file again when it ended, while ringing.
    pub fn poll(&mut self, now: Instant) {
        // Reap a finished preview or loop.
        if let Some(c) = self.child.as_mut() {
            if matches!(c.try_wait(), Ok(Some(_))) {
                self.child = None;
            }
        }
        let Some(sound) = self.ringing.clone() else { return };
        if self.started.is_some_and(|s| now.duration_since(s) > MAX_RING) {
            self.stop();
            return;
        }
        if self.next.is_some_and(|t| now < t) {
            return;
        }
        if self.player == Some(None) {
            // No player: nothing to synthesize.
            self.ringing = None;
            return;
        }
        match file(&sound, true) {
            Some((path, len)) if self.spawn(&path) => self.next = Some(now + len),
            _ => self.ringing = None,
        }
    }

    /// When [`Ringer::poll`] has something to do.
    pub fn deadline(&self) -> Option<Instant> {
        self.ringing.as_ref().and(self.next)
    }
}

impl Drop for Ringer {
    fn drop(&mut self) {
        self.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tones_have_sound_and_length() {
        for s in lite_clock_core::store::SOUNDS {
            let one = synth(s, 1);
            assert!(one.len() > RATE as usize / 4, "{s}");
            assert!(one.iter().any(|v| v.unsigned_abs() > 1000), "{s} is silent");
            let w = wav(&one);
            assert_eq!(&w[..4], b"RIFF");
            assert_eq!(w.len(), 44 + one.len() * 2);
        }
    }
}
