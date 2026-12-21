//! What a file is (photo, video, HEIC), its content type, and the external
//! decoders the plugin may use: `ffmpeg`/`ffprobe` for video posters and
//! metadata, and a HEIF decoder (`heif-dec`/`heif-convert` from libheif,
//! else ffmpeg) for HEIC/HEIF/AVIF stills. Every tool runs with a timeout and
//! a capped output, so a hostile file can neither hang a request nor balloon
//! memory. `FFMPEG_BIN` / `FFPROBE_BIN` override the binaries, as in Files.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Kind of an indexed file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Photo,
    Video,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Photo => "photo",
            Kind::Video => "video",
        }
    }
}

pub fn ext_of(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

pub const PHOTO_EXTS: &[&str] = &[
    "jpg", "jpeg", "jpe", "png", "gif", "webp", "bmp", "tif", "tiff", "heic", "heif", "avif",
];
pub const VIDEO_EXTS: &[&str] = &["mp4", "m4v", "mov", "webm", "mkv", "avi", "3gp", "mts", "m2ts", "ogv"];

pub fn kind_of(path: &Path) -> Option<Kind> {
    let ext = ext_of(path);
    if PHOTO_EXTS.contains(&ext.as_str()) {
        Some(Kind::Photo)
    } else if VIDEO_EXTS.contains(&ext.as_str()) {
        Some(Kind::Video)
    } else {
        None
    }
}

/// HEIF-family stills: decoded by an external tool when one exists.
pub fn is_heif(ext: &str) -> bool {
    matches!(ext, "heic" | "heif" | "avif")
}

/// The image crate decodes these itself.
pub fn is_decodable(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "jpe" | "png" | "gif" | "webp" | "bmp" | "tif" | "tiff")
}

/// Formats every webview paints as-is in an `<img>`.
pub fn browser_paints(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "jpe" | "png" | "gif" | "webp" | "bmp")
}

/// Formats whose EXIF orientation can be rewritten in place.
pub fn is_jpeg(ext: &str) -> bool {
    matches!(ext, "jpg" | "jpeg" | "jpe")
}

pub fn mime_for(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" | "jpe" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "avif" => "image/avif",
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "3gp" => "video/3gpp",
        "mts" | "m2ts" => "video/mp2t",
        "ogv" => "video/ogg",
        _ => "application/octet-stream",
    }
}

/* ── External tools ─────────────────────────────────────────── */

fn tool(env_key: &str, default: &str) -> String {
    std::env::var(env_key)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .unwrap_or_else(|| default.to_string())
}

pub fn ffmpeg_bin() -> String {
    tool("FFMPEG_BIN", "ffmpeg")
}

pub fn ffprobe_bin() -> String {
    tool("FFPROBE_BIN", "ffprobe")
}

const TOOL_TIMEOUT: Duration = Duration::from_secs(25);
const TOOL_OUTPUT_CAP: u64 = 24 * 1024 * 1024;

/// Run a tool with a timeout and capped stdout: `Ok((success, stdout))`, or
/// `Err` when it could not start or timed out (then it is killed).
pub fn run_tool(cmd: &mut Command) -> std::io::Result<(bool, Vec<u8>)> {
    use std::io::Read;
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn()?;
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.by_ref().take(TOOL_OUTPUT_CAP).read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + TOOL_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(15)),
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        }
    };
    let out = reader.join().unwrap_or_default();
    match status {
        Some(s) => Ok((s.success(), out)),
        None => Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "tool timed out")),
    }
}

/// Whether a binary can be started (`<bin> -version` or `--version`).
fn available(bin: &str, arg: &str) -> bool {
    Command::new(bin)
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn has_ffmpeg() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| available(&ffmpeg_bin(), "-version"))
}

pub fn has_ffprobe() -> bool {
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| available(&ffprobe_bin(), "-version"))
}

/// libheif's command-line decoder, when installed.
fn heif_cli() -> Option<&'static str> {
    static BIN: std::sync::OnceLock<Option<&'static str>> = std::sync::OnceLock::new();
    *BIN.get_or_init(|| ["heif-dec", "heif-convert"].into_iter().find(|b| available(b, "--version")))
}

/// What a video says about itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VideoInfo {
    pub duration_ms: i64,
    pub width: i64,
    pub height: i64,
    /// `creation_time` (UTC) as `YYYY-MM-DD HH:MM:SS`.
    pub created: Option<String>,
    /// ISO 6709 location (`+41.8902+012.4923/`), as phones write it.
    pub location: Option<(f64, f64)>,
    pub make: String,
    pub model: String,
}

/// `+41.8902+012.4923+020.000/` → (lat, lon).
pub fn parse_iso6709(s: &str) -> Option<(f64, f64)> {
    let s = s.trim().trim_end_matches('/');
    let bytes = s.as_bytes();
    let mut cuts = Vec::new();
    for (i, b) in bytes.iter().enumerate() {
        if (*b == b'+' || *b == b'-') && i > 0 {
            cuts.push(i);
        }
    }
    let lat_end = *cuts.first()?;
    let lon_end = cuts.get(1).copied().unwrap_or(s.len());
    let lat: f64 = s[..lat_end].parse().ok()?;
    let lon: f64 = s[lat_end..lon_end].parse().ok()?;
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&lon) || (lat == 0.0 && lon == 0.0) {
        return None;
    }
    Some((lat, lon))
}

/// ffprobe metadata (`None` when ffprobe is missing or the file is unreadable).
pub fn video_info(path: &Path) -> Option<VideoInfo> {
    if !has_ffprobe() {
        return None;
    }
    let mut cmd = Command::new(ffprobe_bin());
    cmd.args(["-v", "error", "-show_format", "-show_streams", "-of", "json"]).arg(path);
    let (ok, out) = run_tool(&mut cmd).ok()?;
    if !ok {
        return None;
    }
    let v: serde_json::Value = serde_json::from_slice(&out).ok()?;
    let mut info = VideoInfo::default();
    let format = &v["format"];
    if let Some(d) = format["duration"].as_str().and_then(|d| d.parse::<f64>().ok()).filter(|d| d.is_finite()) {
        info.duration_ms = (d * 1000.0).round() as i64;
    }
    let tags = &format["tags"];
    let tag = |k: &str| -> Option<String> {
        tags.as_object()?
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(k))
            .and_then(|(_, v)| v.as_str())
            .map(str::to_string)
    };
    if let Some(ct) = tag("creation_time") {
        // 2024-07-15T10:20:30.000000Z
        let ct = ct.replace('T', " ");
        if ct.len() >= 19 && !ct.starts_with("1970") && !ct.starts_with("1904") {
            info.created = Some(ct[..19].to_string());
        }
    }
    info.location = tag("location").or_else(|| tag("com.apple.quicktime.location.ISO6709")).and_then(|l| parse_iso6709(&l));
    info.make = tag("com.apple.quicktime.make").or_else(|| tag("make")).unwrap_or_default();
    info.model = tag("com.apple.quicktime.model").or_else(|| tag("model")).unwrap_or_default();
    for s in v["streams"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        if s["codec_type"].as_str() == Some("video") {
            info.width = s["width"].as_i64().unwrap_or(0);
            info.height = s["height"].as_i64().unwrap_or(0);
            // Phones store portrait video as landscape plus a rotation.
            let rotate = s["tags"]["rotate"].as_str().and_then(|r| r.parse::<i64>().ok()).or_else(|| {
                s["side_data_list"].as_array()?.iter().find_map(|d| d["rotation"].as_i64())
            });
            if matches!(rotate.map(|r| r.rem_euclid(180)), Some(90)) {
                std::mem::swap(&mut info.width, &mut info.height);
            }
            break;
        }
    }
    Some(info)
}

/// One frame as JPEG, `max` px on its long edge, at `at` seconds.
fn ffmpeg_frame(path: &Path, at: Option<f64>, max: u32) -> Option<Vec<u8>> {
    let mut cmd = Command::new(ffmpeg_bin());
    cmd.args(["-hide_banner", "-loglevel", "error", "-an", "-sn"]);
    if let Some(t) = at {
        cmd.args(["-ss", &format!("{t:.3}")]);
    }
    cmd.arg("-i").arg(path).args([
        "-frames:v",
        "1",
        "-vf",
        &format!("scale='min(iw,{max})':'min(ih,{max})':force_original_aspect_ratio=decrease"),
        "-f",
        "image2pipe",
        "-vcodec",
        "mjpeg",
        "-q:v",
        "4",
        "pipe:1",
    ]);
    match run_tool(&mut cmd) {
        Ok((true, out)) if !out.is_empty() => Some(out),
        _ => None,
    }
}

/// A poster frame for a video: near 10% of it (at most 3 s in), else the
/// first frame.
pub fn video_poster(path: &Path, duration_ms: i64, max: u32) -> Option<Vec<u8>> {
    if !has_ffmpeg() {
        return None;
    }
    let at = (duration_ms > 600).then(|| ((duration_ms as f64 / 1000.0) * 0.1).min(3.0));
    ffmpeg_frame(path, at, max).or_else(|| ffmpeg_frame(path, None, max))
}

/// A HEIF/AVIF still decoded to JPEG bytes (full size), or `None` when no
/// decoder is installed or it failed.
pub fn decode_heif(path: &Path) -> Option<Vec<u8>> {
    if let Some(bin) = heif_cli() {
        let out = std::env::temp_dir().join(format!(
            "liteaura-photos-{}-{}.jpg",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        ));
        let mut cmd = Command::new(bin);
        cmd.arg(path).arg(&out);
        let ok = matches!(run_tool(&mut cmd), Ok((true, _)));
        let bytes = if ok { std::fs::read(&out).ok() } else { None };
        let _ = std::fs::remove_file(&out);
        if let Some(b) = bytes.filter(|b| !b.is_empty()) {
            return Some(b);
        }
    }
    if has_ffmpeg() {
        return ffmpeg_frame(path, None, 4096);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_extension() {
        assert_eq!(kind_of(Path::new("/a/IMG_1.JPG")), Some(Kind::Photo));
        assert_eq!(kind_of(Path::new("/a/clip.MOV")), Some(Kind::Video));
        assert_eq!(kind_of(Path::new("/a/x.heic")), Some(Kind::Photo));
        assert_eq!(kind_of(Path::new("/a/notes.txt")), None);
        assert!(is_heif("heic") && !is_heif("jpg"));
        assert_eq!(mime_for("jpeg"), "image/jpeg");
    }

    #[test]
    fn iso6709_locations() {
        assert_eq!(parse_iso6709("+41.8902+012.4923/"), Some((41.8902, 12.4923)));
        assert_eq!(parse_iso6709("-33.8688+151.2093+010.000/"), Some((-33.8688, 151.2093)));
        assert_eq!(parse_iso6709("+00.0000+000.0000/"), None);
        assert_eq!(parse_iso6709("garbage"), None);
    }
}
