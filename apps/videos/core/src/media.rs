//! What a video file is: its extension and MIME type, what its name says
//! (a show's season and episode, a film's year), what ffprobe finds inside
//! (duration, size, codecs, subtitle streams) and a thumbnail.
//!
//! Lite's player decodes with ffmpeg, so every container and codec ffmpeg
//! reads plays as it is (docs/video.md). [`plan`] is kept from LiteAura,
//! whose browser engine needed a remux or a conversion for some files; it
//! only describes the file now.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// File extensions the library indexes.
pub const VIDEO_EXTS: &[&str] = &[
    "mp4", "m4v", "mov", "webm", "mkv", "avi", "wmv", "flv", "mpg", "mpeg", "ts", "m2ts", "mts", "ogv", "3gp",
];

/// Sidecar subtitle extensions found next to a video.
pub const SUB_EXTS: &[&str] = &["srt", "vtt"];

pub fn ext_of(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

pub fn is_video_path(path: &Path) -> bool {
    VIDEO_EXTS.contains(&ext_of(path).as_str())
}

/// The Content-Type a file is served with.
pub fn mime_for(ext: &str) -> &'static str {
    match ext {
        "mp4" | "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        "webm" => "video/webm",
        "mkv" => "video/x-matroska",
        "avi" => "video/x-msvideo",
        "wmv" => "video/x-ms-wmv",
        "flv" => "video/x-flv",
        "mpg" | "mpeg" => "video/mpeg",
        "ts" | "m2ts" | "mts" => "video/mp2t",
        "ogv" => "video/ogg",
        "3gp" => "video/3gpp",
        _ => "application/octet-stream",
    }
}

/* ── Names ───────────────────────────────────────────────────── */

/// What a file name says.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NameInfo {
    pub title: String,
    pub show: String,
    pub season: i64,
    pub episode: i64,
    pub year: i64,
}

/// Words that end a title in a release name ("Film.2019.1080p.BluRay.x264").
const NOISE: &[&str] = &[
    "1080p", "720p", "480p", "2160p", "4k", "uhd", "hdr", "bluray", "blu-ray", "bdrip", "brrip", "webrip", "web-dl",
    "webdl", "web", "hdtv", "dvdrip", "dvd", "x264", "x265", "h264", "h265", "hevc", "xvid", "divx", "aac", "ac3",
    "dts", "remux", "proper", "repack", "extended", "multi", "ita", "eng", "sub", "subs", "10bit", "hdrip",
];

fn tidy(words: &[&str]) -> String {
    let joined = words.join(" ");
    let t = joined.trim_matches(|c: char| c == '-' || c == '_' || c == ' ' || c == '.' || c == '[' || c == '(');
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `S01E02`, `s1e2`, `1x02`: (season, episode).
fn episode_tag(word: &str) -> Option<(i64, i64)> {
    let w = word.to_ascii_lowercase();
    if let Some(rest) = w.strip_prefix('s') {
        let (s, e) = rest.split_once('e')?;
        let e: String = e.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !s.is_empty() && s.len() <= 2 && s.chars().all(|c| c.is_ascii_digit()) && !e.is_empty() && e.len() <= 3 {
            return Some((s.parse().ok()?, e.parse().ok()?));
        }
    }
    let (s, e) = w.split_once('x')?;
    if !s.is_empty() && s.len() <= 2 && s.chars().all(|c| c.is_ascii_digit()) && (2..=3).contains(&e.len()) && e.chars().all(|c| c.is_ascii_digit()) {
        return Some((s.parse().ok()?, e.parse().ok()?));
    }
    None
}

fn year_of(word: &str) -> Option<i64> {
    let w = word.trim_matches(|c: char| c == '(' || c == ')' || c == '[' || c == ']');
    if w.len() == 4 && w.chars().all(|c| c.is_ascii_digit()) {
        let y: i64 = w.parse().ok()?;
        if (1880..=2100).contains(&y) {
            return Some(y);
        }
    }
    None
}

/// Read a show's season and episode, or a film's title and year, off a file
/// name; the folder name stands in for a show whose files only say `S01E02`.
pub fn parse_name(path: &Path) -> NameInfo {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let spaced: String = stem.chars().map(|c| if c == '.' || c == '_' { ' ' } else { c }).collect();
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let mut info = NameInfo::default();
    if let Some(i) = words.iter().position(|w| episode_tag(w).is_some()) {
        let (s, e) = episode_tag(words[i]).unwrap_or((0, 0));
        info.season = s;
        info.episode = e;
        let mut show = tidy(&words[..i]);
        if show.is_empty() {
            show = path
                .parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .map(|n| {
                    // "Show/Season 1/S01E02.mkv": the show is one folder up.
                    let lower = n.to_ascii_lowercase();
                    if lower.starts_with("season") || lower.starts_with("stagione") || lower.starts_with("staffel") {
                        path.parent().and_then(|p| p.parent()).and_then(|p| p.file_name()).and_then(|x| x.to_str()).unwrap_or(n).to_string()
                    } else {
                        n.to_string()
                    }
                })
                .unwrap_or_default();
        }
        info.show = show;
        let rest: Vec<&str> = words[i + 1..]
            .iter()
            .copied()
            .take_while(|w| !NOISE.contains(&w.to_ascii_lowercase().as_str()) && year_of(w).is_none())
            .collect();
        info.title = tidy(&rest);
        return info;
    }
    let mut title_words = Vec::new();
    for w in &words {
        if let Some(y) = year_of(w) {
            if !title_words.is_empty() {
                info.year = y;
                break;
            }
        }
        if NOISE.contains(&w.trim_matches(|c: char| c == '[' || c == ']' || c == '(' || c == ')').to_ascii_lowercase().as_str()) {
            break;
        }
        title_words.push(*w);
    }
    info.title = tidy(&title_words);
    if info.title.is_empty() {
        info.title = stem.to_string();
    }
    info
}

/* ── Probe ───────────────────────────────────────────────────── */

/// A text subtitle stream inside a file.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SubStream {
    /// The index among the file's subtitle streams (`0:s:N`).
    pub index: i64,
    pub codec: String,
    pub language: String,
    pub title: String,
}

/// What ffprobe found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Probe {
    pub duration_ms: i64,
    pub width: i64,
    pub height: i64,
    pub container: String,
    pub vcodec: String,
    pub acodec: String,
    pub subs: Vec<SubStream>,
}

/// Subtitle codecs ffmpeg can turn into WebVTT (bitmap ones cannot).
const TEXT_SUBS: &[&str] = &["subrip", "srt", "ass", "ssa", "webvtt", "mov_text", "text"];

/// Parse `ffprobe -show_format -show_streams -of json`.
pub fn parse_probe(v: &Json) -> Probe {
    let mut p = Probe::default();
    let dur = v.pointer("/format/duration").and_then(|d| d.as_str()).and_then(|d| d.parse::<f64>().ok()).unwrap_or(0.0);
    p.duration_ms = (dur * 1000.0) as i64;
    p.container = v.pointer("/format/format_name").and_then(|d| d.as_str()).unwrap_or("").to_string();
    let mut sub_index = 0;
    for s in v.get("streams").and_then(|s| s.as_array()).into_iter().flatten() {
        let codec = s.get("codec_name").and_then(|c| c.as_str()).unwrap_or("").to_string();
        let attached = s.pointer("/disposition/attached_pic").and_then(|a| a.as_i64()) == Some(1);
        match s.get("codec_type").and_then(|c| c.as_str()) {
            Some("video") if p.vcodec.is_empty() && !attached => {
                p.vcodec = codec;
                p.width = s.get("width").and_then(|w| w.as_i64()).unwrap_or(0);
                p.height = s.get("height").and_then(|h| h.as_i64()).unwrap_or(0);
            }
            Some("audio") if p.acodec.is_empty() => p.acodec = codec,
            Some("subtitle") => {
                if TEXT_SUBS.contains(&codec.as_str()) {
                    p.subs.push(SubStream {
                        index: sub_index,
                        codec,
                        language: s.pointer("/tags/language").and_then(|l| l.as_str()).unwrap_or("").to_string(),
                        title: s.pointer("/tags/title").and_then(|l| l.as_str()).unwrap_or("").chars().take(80).collect(),
                    });
                }
                sub_index += 1;
            }
            _ => {}
        }
    }
    p
}

/// Run a command with a time limit; its stdout when it succeeded.
async fn run(cmd: &str, args: &[&str], limit: Duration) -> Option<Vec<u8>> {
    let child = tokio::process::Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let out = tokio::time::timeout(limit, child.wait_with_output()).await.ok()?.ok()?;
    out.status.success().then_some(out.stdout)
}

/// Whether ffmpeg and ffprobe are installed (thumbnails, durations and
/// conversions need them; without them only playable files play).
pub async fn have_ffmpeg() -> bool {
    run("ffprobe", &["-version"], Duration::from_secs(5)).await.is_some()
}

pub async fn probe(path: &Path) -> Option<Probe> {
    let p = path.to_str()?;
    let out = run(
        "ffprobe",
        &["-v", "error", "-show_format", "-show_streams", "-of", "json", "--", p],
        Duration::from_secs(30),
    )
    .await?;
    let v: Json = serde_json::from_slice(&out).ok()?;
    Some(parse_probe(&v))
}

/// A JPEG frame from `at_s` seconds in, 480 pixels wide, written to `out`.
pub async fn thumbnail(path: &Path, at_s: f64, out: &Path) -> bool {
    let (Some(p), Some(o)) = (path.to_str(), out.to_str()) else { return false };
    if let Some(dir) = out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let at = format!("{:.2}", at_s.max(0.0));
    run(
        "ffmpeg",
        &["-v", "error", "-y", "-ss", &at, "-i", p, "-frames:v", "1", "-vf", "scale=480:-2", "-q:v", "4", "--", o],
        Duration::from_secs(40),
    )
    .await
    .is_some()
        && out.is_file()
}

/* ── Playability ─────────────────────────────────────────────── */

/// How a file reaches the player.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Plan {
    /// Served as it is.
    Direct,
    /// Video copied, box (and audio if needed) rewritten: quick.
    Remux,
    /// Video converted to H.264: as long as the film, CPU heavy.
    Convert,
}

pub fn video_ok(vcodec: &str) -> bool {
    matches!(vcodec, "h264" | "vp8" | "vp9" | "av1")
}

/// Audio the browser plays inside MP4 as it is.
pub fn audio_ok_in_mp4(acodec: &str) -> bool {
    matches!(acodec, "" | "aac" | "mp3" | "opus" | "flac")
}

fn audio_ok_in_webm(acodec: &str) -> bool {
    matches!(acodec, "" | "opus" | "vorbis")
}

/// What has to happen before `ext` with these codecs plays. A file not
/// probed (no ffprobe) plays directly when its extension is MP4 or WebM.
pub fn plan(ext: &str, container: &str, vcodec: &str, acodec: &str) -> Plan {
    if vcodec.is_empty() {
        return if matches!(ext, "mp4" | "m4v" | "webm") { Plan::Direct } else { Plan::Remux };
    }
    if !video_ok(vcodec) {
        return Plan::Convert;
    }
    let is_webm = ext == "webm" || (container.contains("webm") && ext != "mkv");
    let is_mp4 = matches!(ext, "mp4" | "m4v" | "mov") && container.contains("mp4");
    if is_webm && matches!(vcodec, "vp8" | "vp9" | "av1") && audio_ok_in_webm(acodec) {
        return Plan::Direct;
    }
    if is_mp4 && audio_ok_in_mp4(acodec) {
        return Plan::Direct;
    }
    Plan::Remux
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    #[test]
    fn show_names_give_season_and_episode() {
        let i = parse_name(Path::new("/v/The.Office.S02E05.Halloween.720p.WEB.mkv"));
        assert_eq!((i.show.as_str(), i.season, i.episode, i.title.as_str()), ("The Office", 2, 5, "Halloween"));
        let i = parse_name(Path::new("/v/Dark/Season 1/S01E03.mkv"));
        assert_eq!((i.show.as_str(), i.season, i.episode), ("Dark", 1, 3));
        let i = parse_name(Path::new("/v/Doctor Who 1x02 The End.avi"));
        assert_eq!((i.show.as_str(), i.season, i.episode), ("Doctor Who", 1, 2));
    }

    #[test]
    fn film_names_give_title_and_year() {
        let i = parse_name(Path::new("/v/Night.of.the.Living.Dead.1968.1080p.BluRay.x264.mp4"));
        assert_eq!((i.title.as_str(), i.year, i.show.as_str()), ("Night of the Living Dead", 1968, ""));
        let i = parse_name(Path::new("/v/Holiday trip (2023).mp4"));
        assert_eq!((i.title.as_str(), i.year), ("Holiday trip", 2023));
        let i = parse_name(&PathBuf::from("/v/2001 A Space Odyssey.mkv"));
        assert_eq!(i.title, "2001 A Space Odyssey");
        assert_eq!(parse_name(Path::new("/v/VID_20240101.mp4")).title, "VID 20240101");
    }

    #[test]
    fn probe_output_is_read() {
        let v = json!({
            "format": { "duration": "5400.250", "format_name": "matroska,webm" },
            "streams": [
                { "codec_type": "video", "codec_name": "hevc", "width": 1920, "height": 1080 },
                { "codec_type": "audio", "codec_name": "ac3" },
                { "codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle" },
                { "codec_type": "subtitle", "codec_name": "subrip", "tags": { "language": "ita", "title": "Italiano" } },
                { "codec_type": "video", "codec_name": "mjpeg", "disposition": { "attached_pic": 1 } }
            ]
        });
        let p = parse_probe(&v);
        assert_eq!(p.duration_ms, 5_400_250);
        assert_eq!((p.width, p.height), (1920, 1080));
        assert_eq!((p.vcodec.as_str(), p.acodec.as_str()), ("hevc", "ac3"));
        assert_eq!(p.subs, vec![SubStream { index: 1, codec: "subrip".into(), language: "ita".into(), title: "Italiano".into() }]);
    }

    #[test]
    fn plans_follow_what_the_engine_decodes() {
        assert_eq!(plan("mp4", "mov,mp4,m4a,3gp,3g2,mj2", "h264", "aac"), Plan::Direct);
        assert_eq!(plan("webm", "matroska,webm", "vp9", "opus"), Plan::Direct);
        assert_eq!(plan("mkv", "matroska,webm", "h264", "aac"), Plan::Remux);
        assert_eq!(plan("mp4", "mov,mp4,m4a,3gp,3g2,mj2", "h264", "ac3"), Plan::Remux);
        assert_eq!(plan("mkv", "matroska,webm", "hevc", "aac"), Plan::Convert);
        assert_eq!(plan("avi", "avi", "mpeg4", "mp3"), Plan::Convert);
        assert_eq!(plan("mp4", "", "", ""), Plan::Direct);
        assert_eq!(plan("mkv", "", "", ""), Plan::Remux);
    }
}
