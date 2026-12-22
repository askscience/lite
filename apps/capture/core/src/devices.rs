//! What can be recorded: the sound inputs. With a sound server (PulseAudio
//! or PipeWire's pulse server) ffmpeg's `pulse` input records the
//! microphone and the desktop's sound (the monitor of the default output);
//! without one, ALSA records the microphone and there is no desktop sound.

use std::path::PathBuf;
use std::process::Command;

use crate::encoder::AudioIn;

fn pactl(args: &[&str]) -> Option<String> {
    let out = Command::new("pactl").args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A pulse server's socket in the runtime directory (PulseAudio's own or
/// PipeWire's): checked without starting anything.
pub fn has_sound_server() -> bool {
    if std::env::var_os("PULSE_SERVER").is_some() {
        return true;
    }
    let Some(run) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else { return false };
    run.join("pulse/native").exists()
}

pub fn default_source() -> Option<String> {
    pactl(&["get-default-source"]).filter(|s| !s.is_empty())
}

/// The monitor of the default output: the desktop's sound.
pub fn default_monitor() -> Option<String> {
    pactl(&["get-default-sink"]).filter(|s| !s.is_empty()).map(|s| format!("{s}.monitor"))
}

/// The microphone: the sound server's default source, else ALSA's
/// `default` device (or `LITE_CAPTURE_MIC`, e.g. `alsa:hw:0,0`).
pub fn microphone() -> AudioIn {
    if let Ok(v) = std::env::var("LITE_CAPTURE_MIC") {
        if let Some((format, device)) = v.split_once(':') {
            if matches!(format, "pulse" | "alsa") {
                return AudioIn { format: if format == "pulse" { "pulse" } else { "alsa" }, device: device.to_string() };
            }
        }
    }
    if has_sound_server() {
        AudioIn { format: "pulse", device: default_source().unwrap_or_else(|| "default".into()) }
    } else {
        AudioIn { format: "alsa", device: "default".into() }
    }
}

/// The desktop's sound, only with a sound server.
pub fn desktop() -> Option<AudioIn> {
    if !has_sound_server() {
        return None;
    }
    default_monitor().map(|device| AudioIn { format: "pulse", device })
}
