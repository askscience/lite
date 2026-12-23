//! The window's choices, kept in `~/.local/share/lite/capture/settings.json`
//! (the names are LiteAura's).

use std::path::PathBuf;

use lite_capture_core::session::SourceKind;
use serde_json::{json, Value};

/// Quality presets: x264 CRF or VA-API QP (LiteAura's values).
pub const QUALITIES: [(&str, u32); 3] = [("high", 18), ("balanced", 22), ("small", 27)];

/// The bubble's sizes on the screen: what the slider offers and what a drag on
/// its corner reaches.
pub const SIZES: (f32, f32) = (120.0, 520.0);
pub const DRAG_SIZES: (f32, f32) = (96.0, 560.0);

/// The bubble's shapes, by the roundness of its corners.
pub const SHAPES: [f32; 3] = [0.0, 0.35, 1.0];

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub source: SourceKind,
    pub mic: bool,
    pub desktop: bool,
    /// The chosen sound inputs; empty: the default ones.
    pub mic_device: String,
    pub desktop_device: String,
    pub cursor: bool,
    pub quality: &'static str,
    /// Frames a second; 0: what suits the computer.
    pub fps: u32,
    pub camera: bool,
    /// The camera's device; empty: the first.
    pub camera_device: String,
    /// The bubble: its side in logical pixels, its corners, whether it is a
    /// mirror, its border, and where it was left (its output's logical pixels).
    pub size: f32,
    pub roundness: f32,
    pub mirror: bool,
    pub border: bool,
    pub at: Option<(f32, f32)>,
    /// A live stream is also recorded.
    pub also_record: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Prefs {
            source: SourceKind::Screen,
            mic: false,
            desktop: false,
            mic_device: String::new(),
            desktop_device: String::new(),
            cursor: true,
            quality: "balanced",
            fps: 0,
            camera: false,
            camera_device: String::new(),
            size: 240.0,
            roundness: 1.0,
            mirror: true,
            border: false,
            at: None,
            also_record: true,
        }
    }
}

fn path() -> PathBuf {
    lite_core::paths::data_dir("capture").join("settings.json")
}

impl Prefs {
    pub fn load() -> Prefs {
        Prefs::read(&std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null))
    }

    pub fn read(v: &Value) -> Prefs {
        let d = Prefs::default();
        let on = |k: &str, def: bool| v.get(k).and_then(Value::as_bool).unwrap_or(def);
        let text = |k: &str| v.get(k).and_then(Value::as_str).filter(|s| *s != "default").unwrap_or("").to_string();
        let b = v.get("bubble").unwrap_or(&Value::Null);
        let num = |k: &str| b.get(k).and_then(Value::as_f64).map(|n| n as f32).filter(|n| n.is_finite());
        Prefs {
            source: v.get("source").and_then(Value::as_str).map(SourceKind::parse).unwrap_or(d.source),
            mic: on("mic", d.mic),
            desktop: on("desktop", d.desktop),
            mic_device: text("micDevice"),
            desktop_device: text("desktopDevice"),
            cursor: on("cursor", d.cursor),
            quality: v.get("quality").and_then(Value::as_str).and_then(|q| QUALITIES.iter().find(|(n, _)| *n == q)).map(|(n, _)| *n).unwrap_or(d.quality),
            fps: v.get("fps").and_then(Value::as_u64).filter(|n| [15, 30, 60].contains(n)).unwrap_or(0) as u32,
            camera: on("camera", d.camera),
            camera_device: text("cameraDevice"),
            size: num("size").unwrap_or(d.size).clamp(DRAG_SIZES.0, DRAG_SIZES.1),
            roundness: num("roundness").unwrap_or(d.roundness).clamp(0.0, 1.0),
            mirror: b.get("mirror").and_then(Value::as_bool).unwrap_or(d.mirror),
            border: num("border").unwrap_or(0.0) > 0.0,
            at: num("x").zip(num("y")),
            also_record: on("record", d.also_record),
        }
    }

    fn json(&self) -> Value {
        json!({
            "source": self.source.name(),
            "mic": self.mic,
            "desktop": self.desktop,
            "micDevice": self.mic_device,
            "desktopDevice": self.desktop_device,
            "cursor": self.cursor,
            "quality": self.quality,
            "fps": self.fps,
            "camera": self.camera,
            "cameraDevice": self.camera_device,
            "record": self.also_record,
            "bubble": {
                "size": self.size,
                "roundness": self.roundness,
                "mirror": self.mirror,
                "border": if self.border { BORDER } else { 0.0 },
                "x": self.at.map(|p| p.0),
                "y": self.at.map(|p| p.1),
            },
        })
    }

    pub fn save(&self) {
        let p = path();
        if let Some(d) = p.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(p, self.json().to_string());
    }

    pub fn qp(&self) -> u32 {
        QUALITIES.iter().find(|(n, _)| *n == self.quality).map(|(_, q)| *q).unwrap_or(22)
    }

    /// Which of [`SHAPES`] the corners are.
    pub fn shape(&self) -> usize {
        match self.roundness {
            r if r <= 0.0 => 0,
            r if r >= 1.0 => 2,
            _ => 1,
        }
    }
}

/// The accent border's width, in logical pixels.
pub const BORDER: f32 = 4.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choices_come_back_as_they_were_saved() {
        let p = Prefs {
            source: SourceKind::Region,
            mic: true,
            mic_device: "usb".into(),
            quality: "small",
            fps: 60,
            camera: true,
            size: 300.0,
            roundness: 0.5,
            mirror: false,
            border: true,
            at: Some((12.0, 40.0)),
            also_record: false,
            ..Prefs::default()
        };
        assert_eq!(Prefs::read(&p.json()), p);
        assert_eq!(p.shape(), 1);
        assert_eq!(Prefs::read(&Value::Null), Prefs::default());
        // Older files know nothing of the webcam; odd values are put right.
        let old = Prefs::read(&json!({ "source": "window", "fps": 7, "bubble": { "size": 9000, "roundness": -3 } }));
        assert_eq!((old.source, old.fps, old.size, old.roundness), (SourceKind::Window, 0, DRAG_SIZES.1, 0.0));
    }
}
