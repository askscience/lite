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

/// A sound input the user can choose.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioSource {
    pub name: String,
    pub description: String,
    /// The monitor of an output (what the speakers play).
    pub monitor: bool,
}

/// What `pactl -f json list sources` says.
pub fn parse_sources(json: &str) -> Vec<AudioSource> {
    let v: serde_json::Value = serde_json::from_str(json).unwrap_or_default();
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let name = s.get("name")?.as_str()?.to_string();
            let description = s.get("description").and_then(|d| d.as_str()).filter(|d| !d.is_empty()).unwrap_or(&name).to_string();
            let monitor = name.ends_with(".monitor");
            Some(AudioSource { name, description, monitor })
        })
        .collect()
}

/// The inputs to choose from; none without a sound server.
pub fn audio_sources() -> Vec<AudioSource> {
    if !has_sound_server() {
        return Vec::new();
    }
    pactl(&["-f", "json", "list", "sources"]).map(|j| parse_sources(&j)).unwrap_or_default()
}

/// The input to record: the chosen one, or the default of its kind when `name`
/// is empty or was unplugged.
pub fn chosen(name: &str, monitor: bool) -> Option<AudioIn> {
    if !name.is_empty() && audio_sources().iter().any(|s| s.name == name && s.monitor == monitor) {
        return Some(AudioIn { format: "pulse", device: name.to_string() });
    }
    if monitor {
        desktop()
    } else {
        Some(microphone())
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sources_are_read_with_their_names() {
        let l = parse_sources(r#"[{"name":"alsa_input.usb","description":"USB mic"},{"name":"out.monitor","description":""},{"index":3}]"#);
        assert_eq!(l.len(), 2);
        assert_eq!((l[0].description.as_str(), l[0].monitor), ("USB mic", false));
        assert_eq!((l[1].description.as_str(), l[1].monitor), ("out.monitor", true));
        assert!(parse_sources("no server").is_empty());
    }
}
