//! WAV files under the home folder: exports into `Music/Studio/`, the library
//! under `Music/`, what a file holds. LiteAura's `routes_mix.rs` without the
//! server.

use std::path::Path;

use serde_json::{json, Value};

use crate::audio::{self, HomeResolver};
use crate::engine::{self, Arrangement};
use crate::mix::{self, MixOptions};
use crate::wav::Decoded;

/// File-name slug: lowercase ASCII words joined by `-`.
pub fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        let c = c.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
        if out.len() >= 60 {
            break;
        }
    }
    let out = out.trim_matches('-').to_string();
    if out.is_empty() {
        "studio-mix".into()
    } else {
        out
    }
}

/// Writes a render as `Music/Studio/<name>.wav` (`-2`, `-3`... when taken).
/// The path, relative to `home`.
pub fn save_wav(home: &Path, name: &str, wav: &[u8]) -> Result<String, String> {
    save_in(home, "Music/Studio", name, wav)
}

/// Writes a WAV file as `<folder>/<name>.wav`, `folder` relative to `home`
/// (`-2`, `-3`... when taken). The path, relative to `home`.
pub fn save_in(home: &Path, folder: &str, name: &str, wav: &[u8]) -> Result<String, String> {
    let dir = home.join(folder);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let base = slug(name);
    let mut file = format!("{base}.wav");
    let mut n = 2;
    while dir.join(&file).exists() {
        file = format!("{base}-{n}.wav");
        n += 1;
    }
    // Whole or not at all: a full disk leaves no half song behind.
    let part = dir.join(format!(".{file}.part"));
    std::fs::write(&part, wav).and_then(|_| std::fs::rename(&part, dir.join(&file))).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("cannot write the export: {e}")
    })?;
    Ok(format!("{folder}/{file}"))
}

/// Master an arrangement and write it under `Music/Studio/` in `home`.
/// Returns the export metadata (relative path, loudness, peak, duration).
pub fn export_to_home(a: &Arrangement, home: &Path, name: Option<&str>, bits: Option<u16>) -> Result<Value, String> {
    let m = mix::render_mix(a, &HomeResolver { home: home.to_path_buf() }, &MixOptions::export())?;
    let r = engine::encode_rendered(&m.master, bits.unwrap_or_else(|| engine::arrangement_bits(a)));
    let path = save_wav(home, name.unwrap_or(&a.title), &r.wav)?;
    Ok(json!({
        "path": path,
        "file": path.rsplit('/').next(),
        "lufs": r.lufs,
        "peak": r.peak,
        "duration_ms": r.duration_ms,
        "sample_rate": r.sample_rate,
        "bits": r.bits,
        "bytes": r.wav.len(),
    }))
}

/// Master analysis and per-track loudness.
pub fn analyze_mix(a: &Arrangement, home: &Path) -> Result<Value, String> {
    let m = mix::render_mix(a, &HomeResolver { home: home.to_path_buf() }, &MixOptions::monitor())?;
    Ok(json!({ "master": engine::analyze_planar(&m.master), "trim_db": m.trim_db, "tracks": mix::track_reports(a, &m) }))
}

/// A WAV file of the library.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Relative to the home folder.
    pub path: String,
    pub name: String,
    pub bytes: u64,
    /// Seconds since 1970.
    pub modified: u64,
}

impl Entry {
    /// An AI song.
    pub fn generated(&self) -> bool {
        self.path.starts_with("Music/Generated/")
    }

    pub fn json(&self) -> Value {
        json!({ "path": self.path, "name": self.name, "bytes": self.bytes, "modified": self.modified, "generated": self.generated() })
    }
}

/// WAV files under `<home>/Music` (three levels deep), newest first.
pub fn library(home: &Path) -> Vec<Entry> {
    let mut out = Vec::new();
    let mut stack = vec![(home.join("Music"), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(meta) = e.metadata() else { continue };
            if name.starts_with('.') {
                continue;
            }
            if meta.is_dir() {
                if depth < 3 {
                    stack.push((p, depth + 1));
                }
                continue;
            }
            if !name.to_ascii_lowercase().ends_with(".wav") {
                continue;
            }
            let modified = meta.modified().ok().and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            let path = p.strip_prefix(home).map(|r| r.to_string_lossy().to_string()).unwrap_or_default();
            out.push(Entry { path, name, bytes: meta.len(), modified });
        }
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.path.cmp(&b.path)));
    out.truncate(500);
    out
}

/// What a WAV file holds: for the arranger's drawing and the inspector.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioInfo {
    pub sample_rate: u32,
    pub channels: usize,
    /// Seconds.
    pub duration: f64,
    pub bpm: Option<f64>,
    pub lufs: f64,
    pub peak: f32,
    pub peaks: Vec<(f32, f32)>,
}

pub fn info_of(d: &Decoded, buckets: usize) -> AudioInfo {
    let report = crate::dsp::loudness::measure(&d.channels, d.sample_rate as f64);
    AudioInfo {
        sample_rate: d.sample_rate,
        channels: d.channels.len(),
        duration: d.frames() as f64 / d.sample_rate as f64,
        bpm: audio::estimate_bpm(d),
        lufs: report.integrated_lufs,
        peak: report.peak,
        peaks: audio::peaks(d, buckets),
    }
}

pub fn audio_info(home: &Path, path: &str, buckets: usize) -> Result<AudioInfo, String> {
    let p = audio::safe_join(home, path)?;
    Ok(info_of(&*audio::load(&p)?, buckets))
}

impl AudioInfo {
    /// Without the waveform.
    pub fn json(&self, path: &str) -> Value {
        json!({
            "path": path,
            "sample_rate": self.sample_rate,
            "channels": self.channels,
            "duration": self.duration,
            "bpm": self.bpm,
            "lufs": self.lufs,
            "peak": self.peak,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slug_is_file_safe() {
        assert_eq!(slug("Night Drive (v2)!"), "night-drive-v2");
        assert_eq!(slug("…"), "studio-mix");
    }

    #[test]
    fn exports_land_in_music_and_are_listed() {
        let home = std::env::temp_dir().join(format!("studio-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        assert!(library(&home).is_empty());
        let a = engine::parse_arrangement(&json!({ "title": "My Song", "bpm": 120, "length_beats": 4, "tracks": [{ "id": "t" }],
            "clips": [{ "track": "t", "pattern": { "voices": [{ "kind": "kick", "rhythm": "e4,0" }] } }] })).unwrap();
        let v = export_to_home(&a, &home, None, Some(24)).unwrap();
        assert_eq!((v["path"].as_str(), v["bits"].as_u64()), (Some("Music/Studio/my-song.wav"), Some(24)));
        assert_eq!(export_to_home(&a, &home, None, None).unwrap()["file"], "my-song-2.wav");
        let l = library(&home);
        assert_eq!(l.len(), 2);
        assert!(!l[0].generated());
        let i = audio_info(&home, "Music/Studio/my-song.wav", 100).unwrap();
        assert_eq!((i.sample_rate, i.channels, i.peaks.len()), (44_100, 2, 100));
        assert!(i.duration >= 2.0 && i.lufs > -40.0 && i.lufs < 0.0, "{i:?}");
        assert!(audio_info(&home, "../x.wav", 10).is_err());
        let _ = std::fs::remove_dir_all(home);
    }
}
