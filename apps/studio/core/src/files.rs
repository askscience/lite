//! Sound and MIDI files under the home folder: exports into `Music/Studio/`, the library
//! under `Music/`, what a file holds. LiteAura's `routes_mix.rs` without the
//! server.

use std::path::Path;

use serde_json::{json, Value};

use crate::audio::{self, HomeResolver};
use crate::engine::{self, Arrangement, PlanarRender};
use crate::mix::{self, MixOptions};
use crate::sound::{self, Format};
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

/// Where exports go, relative to the home folder.
pub const EXPORTS: &str = "Music/Studio";

/// Writes a WAV file as `<folder>/<name>.wav`. See [`save_as`].
pub fn save_in(home: &Path, folder: &str, name: &str, wav: &[u8]) -> Result<String, String> {
    save_as(home, folder, &slug(name), "wav", wav)
}

/// Writes a file as `<folder>/<name>.<ext>`, `folder` relative to `home`
/// (`-2`, `-3`... when taken). The path, relative to `home`.
pub fn save_as(home: &Path, folder: &str, base: &str, ext: &str, bytes: &[u8]) -> Result<String, String> {
    let dir = home.join(folder);
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let file = free_name(&dir, base, ext);
    // Whole or not at all: a full disk leaves no half song behind.
    let part = dir.join(format!(".{file}.part"));
    std::fs::write(&part, bytes).and_then(|_| std::fs::rename(&part, dir.join(&file))).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("cannot write the export: {e}")
    })?;
    Ok(format!("{folder}/{file}"))
}

/// `<base>.<ext>` when `dir` has none, else `-2`, `-3`...
pub fn free_name(dir: &Path, base: &str, ext: &str) -> String {
    let name = |n: u32| if n < 2 { format!("{base}.{ext}") } else { format!("{base}-{n}.{ext}") };
    (1..).map(name).find(|f| !dir.join(f).exists()).unwrap_or_default()
}

/// A file chosen anywhere, as a path under `home` a project can keep: its own
/// when it is there already, else a copy in `Music/Studio/Imported/`.
pub fn bring_in(home: &Path, file: &Path) -> Result<String, String> {
    if let Ok(rel) = file.strip_prefix(home) {
        return Ok(rel.to_string_lossy().to_string());
    }
    let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let bytes = std::fs::read(file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let folder = format!("{EXPORTS}/Imported");
    // Brought in before: the same copy.
    let (base, ext) = (slug(sound::stem(&name)), sound::ext_of(&name));
    let there = home.join(&folder).join(format!("{base}.{ext}"));
    if std::fs::read(&there).is_ok_and(|b| b == bytes) {
        return Ok(format!("{folder}/{base}.{ext}"));
    }
    save_as(home, &folder, &base, &ext, &bytes)
}

/// Master an arrangement and write it under `Music/Studio/` in `home`, or its
/// notes as a MIDI file. Returns the export metadata (relative path; of a
/// sound its loudness, peak, duration).
pub fn export_to_home(a: &Arrangement, home: &Path, name: Option<&str>, bits: Option<u16>, format: Format) -> Result<Value, String> {
    let title = name.unwrap_or(&a.title);
    let of = |path: &str| path.rsplit('/').next().unwrap_or("").to_string();
    if format == Format::Midi {
        let path = save_as(home, EXPORTS, &slug(title), format.ext(), &crate::midi::write(a)?)?;
        return Ok(json!({ "file": of(&path), "path": path, "format": format.ext() }));
    }
    let m = mix::render_mix(a, &HomeResolver { home: home.to_path_buf() }, &MixOptions::export())?;
    export_render(&m.master, home, title, bits.unwrap_or_else(|| engine::arrangement_bits(a)), format)
}

/// Writes a finished render under `Music/Studio/`.
pub fn export_render(p: &PlanarRender, home: &Path, title: &str, bits: u16, format: Format) -> Result<Value, String> {
    let report = crate::dsp::loudness::measure(&p.channels, p.sample_rate as f64);
    let bytes = sound::encode(&p.channels, p.sample_rate, bits, format, title)?;
    let path = save_as(home, EXPORTS, &slug(title), format.ext(), &bytes)?;
    Ok(json!({
        "file": path.rsplit('/').next(),
        "path": path,
        "format": format.ext(),
        "lufs": report.integrated_lufs,
        "peak": report.peak,
        "duration_ms": p.duration_ms,
        "sample_rate": p.sample_rate,
        "bits": bits,
        "bytes": bytes.len(),
    }))
}

/// Master analysis and per-track loudness.
pub fn analyze_mix(a: &Arrangement, home: &Path) -> Result<Value, String> {
    let m = mix::render_mix(a, &HomeResolver { home: home.to_path_buf() }, &MixOptions::monitor())?;
    Ok(json!({ "master": engine::analyze_planar(&m.master), "trim_db": m.trim_db, "tracks": mix::track_reports(a, &m) }))
}

/// A sound or MIDI file of the library.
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

    /// Notes, not sound.
    pub fn midi(&self) -> bool {
        crate::midi::is_midi(&self.name)
    }

    pub fn json(&self) -> Value {
        json!({ "path": self.path, "name": self.name, "bytes": self.bytes, "modified": self.modified, "generated": self.generated() })
    }
}

/// Sound and MIDI files under `<home>/Music` (three levels deep), newest first.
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
            if !sound::reads(&name) && !crate::midi::is_midi(&name) {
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

/// What a sound file holds: for the arranger's drawing and the inspector.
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
    /// Where its sounds begin, in seconds, and how strong each is.
    pub attacks: Vec<(f64, f32)>,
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
        attacks: Vec::new(),
    }
}

pub fn audio_info(home: &Path, path: &str, buckets: usize) -> Result<AudioInfo, String> {
    let p = audio::safe_join(home, path)?;
    Ok(AudioInfo { attacks: audio::attacks(&p)?, ..info_of(&*audio::load(&p)?, buckets) })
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
        let v = export_to_home(&a, &home, None, Some(24), Format::Wav).unwrap();
        assert_eq!((v["path"].as_str(), v["bits"].as_u64()), (Some("Music/Studio/my-song.wav"), Some(24)));
        assert_eq!(export_to_home(&a, &home, None, None, Format::Wav).unwrap()["file"], "my-song-2.wav");
        let l = library(&home);
        assert_eq!(l.len(), 2);
        assert!(!l[0].generated());
        // The notes, and a file from elsewhere: copied once.
        assert_eq!(export_to_home(&a, &home, None, None, Format::Midi).unwrap()["path"], "Music/Studio/my-song.mid");
        assert!(library(&home).iter().any(|e| e.midi()));
        let out = std::env::temp_dir().join(format!("Studio out {}.wav", std::process::id()));
        std::fs::copy(home.join("Music/Studio/my-song.wav"), &out).unwrap();
        let there = bring_in(&home, &out).unwrap();
        assert!(there.starts_with("Music/Studio/Imported/studio-out-") && bring_in(&home, &out).unwrap() == there);
        assert_eq!(bring_in(&home, &home.join("Music/a.mp3")).unwrap(), "Music/a.mp3");
        std::fs::remove_file(out).unwrap();
        let i = audio_info(&home, "Music/Studio/my-song.wav", 100).unwrap();
        assert_eq!((i.sample_rate, i.channels, i.peaks.len()), (44_100, 2, 100));
        assert!(i.duration >= 2.0 && i.lufs > -40.0 && i.lufs < 0.0, "{i:?}");
        assert!(audio_info(&home, "../x.wav", 10).is_err());
        let _ = std::fs::remove_dir_all(home);
    }
}
