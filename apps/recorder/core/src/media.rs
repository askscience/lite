//! ffmpeg/ffprobe, when installed: tidy a finished recording (a remux that
//! writes the duration and seek index MediaRecorder leaves out), trim,
//! convert and decode to the 16 kHz PCM Whisper eats. Every function blocks;
//! callers run them off the window's thread.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// Formats a recording can be converted or exported to.
pub const FORMATS: &[&str] = &["flac", "webm", "ogg", "mp3", "wav", "m4a"];

fn found(cmd: &str) -> bool {
    Command::new(cmd)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Is ffmpeg installed? Asked once per process.
pub fn has_ffmpeg() -> bool {
    static F: OnceLock<bool> = OnceLock::new();
    *F.get_or_init(|| found("ffmpeg"))
}

fn has_ffprobe() -> bool {
    static F: OnceLock<bool> = OnceLock::new();
    *F.get_or_init(|| found("ffprobe"))
}

/// The ffmpeg codec arguments for an output extension.
pub fn codec_args(ext: &str) -> Vec<&'static str> {
    match ext {
        "mp3" => vec!["-c:a", "libmp3lame", "-q:a", "4"],
        "wav" => vec!["-c:a", "pcm_s16le"],
        "flac" => vec!["-c:a", "flac"],
        "m4a" => vec!["-c:a", "aac", "-b:a", "128k"],
        // webm and ogg: Opus, a voice-friendly bit rate.
        _ => vec!["-c:a", "libopus", "-b:a", "64k"],
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(format!("ffmpeg failed: {}", err.lines().last().unwrap_or("").trim()))
    }
}

fn tmp_beside(p: &Path, ext: &str) -> PathBuf {
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    p.with_file_name(format!(".{name}.tmp.{ext}"))
}

fn ext_of(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_else(|| "webm".into())
}

/// Rewrite the container in place (no re-encoding) so it carries its
/// duration and a seek index. Leaves the file alone on failure.
pub fn remux(p: &Path) -> Result<(), String> {
    if !has_ffmpeg() {
        return Err("ffmpeg is not installed".into());
    }
    let ext = ext_of(p);
    let tmp = tmp_beside(p, &ext);
    let r = run(&[
        "-i".into(),
        p.to_string_lossy().into_owned(),
        "-c".into(),
        "copy".into(),
        tmp.to_string_lossy().into_owned(),
    ]);
    match r {
        Ok(()) if std::fs::metadata(&tmp).map(|m| m.len() > 0).unwrap_or(false) => {
            std::fs::rename(&tmp, p).map_err(|e| e.to_string())
        }
        Ok(()) => {
            let _ = std::fs::remove_file(&tmp);
            Err("ffmpeg wrote nothing".into())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// The duration in seconds, from ffprobe.
pub fn probe_duration(p: &Path) -> Option<f64> {
    if !has_ffprobe() {
        return None;
    }
    let out = Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "default=nw=1:nk=1"])
        .arg(p)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse::<f64>().ok().filter(|d| d.is_finite() && *d > 0.0)
}

/// Keep `[start, end]` of `src`, written to `dst` (re-encoded in the
/// format of `dst`'s extension, so the cut is exact).
pub fn trim(src: &Path, dst: &Path, start: f64, end: f64) -> Result<(), String> {
    if !has_ffmpeg() {
        return Err("ffmpeg is not installed".into());
    }
    let mut args: Vec<String> = vec![
        "-ss".into(),
        format!("{start:.3}"),
        "-i".into(),
        src.to_string_lossy().into_owned(),
        "-t".into(),
        format!("{:.3}", (end - start).max(0.05)),
        "-vn".into(),
    ];
    args.extend(codec_args(&ext_of(dst)).into_iter().map(String::from));
    args.push(dst.to_string_lossy().into_owned());
    run(&args)
}

/// Convert `src` to `dst` (format from `dst`'s extension).
pub fn convert(src: &Path, dst: &Path) -> Result<(), String> {
    if !has_ffmpeg() {
        return Err("ffmpeg is not installed".into());
    }
    let mut args: Vec<String> = vec!["-i".into(), src.to_string_lossy().into_owned(), "-vn".into()];
    args.extend(codec_args(&ext_of(dst)).into_iter().map(String::from));
    args.push(dst.to_string_lossy().into_owned());
    run(&args)
}

/// Decode to 16 kHz mono s16le, what Whisper eats.
pub fn decode_pcm16k(p: &Path) -> Result<Vec<u8>, String> {
    if !has_ffmpeg() {
        return Err("ffmpeg is not installed".into());
    }
    let mut child = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-i"])
        .arg(p)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-f", "s16le", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    let mut pcm = Vec::new();
    child.stdout.take().ok_or("no audio")?.read_to_end(&mut pcm).map_err(|e| e.to_string())?;
    let _ = child.wait();
    if pcm.is_empty() {
        return Err("the recording holds no audio".into());
    }
    Ok(pcm)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_format_has_a_codec() {
        for f in FORMATS {
            assert!(!codec_args(f).is_empty());
        }
        assert_eq!(codec_args("wav")[1], "pcm_s16le");
        assert_eq!(codec_args("webm")[1], "libopus");
    }

    #[test]
    fn temp_files_are_hidden_siblings() {
        let t = tmp_beside(Path::new("/a/b/Memo.webm"), "webm");
        assert_eq!(t, Path::new("/a/b/.Memo.webm.tmp.webm"));
    }
}
