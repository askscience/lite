//! YouTube streams through yt-dlp.
//!
//! LiteAura played YouTube in YouTube's own embed player, inside its
//! browser. Lite has no browser under the player, so the stream addresses
//! come from yt-dlp (public domain, The Unlicense): `yt-dlp -J` prints the
//! chosen formats with their URLs and HTTP headers, and the engine's ffmpeg
//! reads them. Search, the home and the suggestions stay keyless scraping
//! ([`crate::discover::youtube`]); yt-dlp is only asked when a video plays.
//!
//! Where it comes from, in order: `LITE_YTDLP`, Lite's own copy in
//! `~/.local/share/lite/videos/bin/yt-dlp` (installed from the window and
//! updated by yt-dlp itself, `yt-dlp -U`: YouTube changes often and a
//! distribution's package lags behind), then the system's `yt-dlp` on PATH.
//!
//! Lite's own copy is yt-dlp's release asset for this machine: the zipapp
//! (`yt-dlp`, any libc, needs Python 3.9+) when `python3` is there, else the
//! standalone build for the C library (`yt-dlp_linux` on glibc,
//! `yt-dlp_musllinux` on musl, `_aarch64` on ARM). The download is checked
//! against the release's `SHA2-256SUMS`.
//!
//! Formats: H.264 (`avc1`) is preferred everywhere: the cheapest to decode
//! in software and the one every VA-API driver decodes. The height is capped
//! by the tier (480p on the netbook). Format 18 (360p, H.264 and AAC in one
//! MP4) is the last resort; it is also what YouTube still serves when
//! yt-dlp has no JavaScript runtime to solve its challenges. When the answer
//! fails or is that small, it is asked again with the system's Node.js or
//! QuickJS, if there is one (yt-dlp looks for Deno by itself), and Lite's own
//! copy is brought up to date first when it is older than a day.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

/// One stream of a chosen format.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stream {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

/// What `yt-dlp -J` resolved: the picture (with the sound, or apart).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Resolved {
    pub video: Stream,
    pub audio: Option<Stream>,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration: f64,
    pub title: String,
    pub channel: String,
    pub is_live: bool,
    /// Subtitles in WebVTT: language, name, URL (the uploader's first, then
    /// the automatic ones).
    pub subtitles: Vec<(String, String, String)>,
}

/// Lite's own copy.
pub fn own_path() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into())).join(".local/share"));
    base.join("lite/videos/bin/yt-dlp")
}

fn in_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|f| f.is_file()))
}

/// The yt-dlp to run, if any.
pub fn locate() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LITE_YTDLP").map(PathBuf::from).filter(|p| p.is_file()) {
        return Some(p);
    }
    let own = own_path();
    if own.is_file() {
        return Some(own);
    }
    in_path("yt-dlp")
}

/// Whether the copy in use is Lite's own (it can update itself).
pub fn is_own(p: &Path) -> bool {
    p == own_path()
}

/// The format choice for pictures at most `max_h` lines tall.
pub fn format_for(max_h: u32) -> String {
    let h = max_h.max(144);
    format!(
        "bv*[height<={h}][vcodec^=avc1]+ba[acodec^=mp4a]/b[height<={h}][vcodec^=avc1]/bv*[height<={h}]+ba/b[height<={h}]/18/b"
    )
}

/// The arguments for resolving `url`.
pub fn args(url: &str, max_h: u32, subs_lang: &str) -> Vec<String> {
    let mut a: Vec<String> = ["-J", "--no-playlist", "--no-warnings", "--no-progress", "--ignore-config", "-f"].iter().map(|s| s.to_string()).collect();
    a.push(format_for(max_h));
    if !subs_lang.is_empty() {
        a.extend(["--sub-langs".into(), format!("{subs_lang}.*,{subs_lang}")]);
    }
    a.push("--".into());
    a.push(url.to_string());
    a
}

fn stream_of(f: &Value) -> Option<Stream> {
    let url = f["url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("http://"))?;
    let headers = f["http_headers"]
        .as_object()
        .map(|h| h.iter().filter_map(|(k, v)| v.as_str().map(|v| (k.clone(), v.to_string()))).filter(|(k, _)| !k.eq_ignore_ascii_case("accept-encoding")).collect())
        .unwrap_or_default();
    Some(Stream { url: url.to_string(), headers })
}

fn has(f: &Value, key: &str) -> bool {
    f[key].as_str().is_some_and(|c| c != "none")
}

fn subtitle_tracks(v: &Value, key: &str, auto: bool, out: &mut Vec<(String, String, String)>) {
    let Some(map) = v[key].as_object() else { return };
    for (lang, list) in map {
        if lang == "live_chat" {
            continue;
        }
        let Some(list) = list.as_array() else { continue };
        let Some(vtt) = list.iter().find(|s| s["ext"].as_str() == Some("vtt")) else { continue };
        let Some(url) = vtt["url"].as_str() else { continue };
        if out.iter().any(|(l, _, _)| l == lang) {
            continue;
        }
        let mut name = vtt["name"].as_str().unwrap_or(lang).to_string();
        if auto {
            name.push_str(" (auto)");
        }
        out.push((lang.clone(), name, url.to_string()));
    }
}

/// Reads `yt-dlp -J`'s answer.
pub fn parse(v: &Value) -> Option<Resolved> {
    let mut r = Resolved {
        duration: v["duration"].as_f64().unwrap_or(0.0),
        title: v["title"].as_str().unwrap_or("").to_string(),
        channel: v["channel"].as_str().or(v["uploader"].as_str()).unwrap_or("").to_string(),
        is_live: v["is_live"].as_bool().unwrap_or(false),
        ..Resolved::default()
    };
    let size = |r: &mut Resolved, f: &Value| {
        r.width = f["width"].as_u64().unwrap_or(0) as u32;
        r.height = f["height"].as_u64().unwrap_or(0) as u32;
        r.fps = f["fps"].as_f64().unwrap_or(0.0);
    };
    match v["requested_formats"].as_array() {
        Some(list) if !list.is_empty() => {
            for f in list {
                if has(f, "vcodec") && r.video.url.is_empty() {
                    r.video = stream_of(f)?;
                    size(&mut r, f);
                    if has(f, "acodec") {
                        continue;
                    }
                } else if has(f, "acodec") && r.audio.is_none() {
                    r.audio = stream_of(f);
                }
            }
            if r.video.url.is_empty() {
                // Sound only.
                r.video = r.audio.take()?;
            }
        }
        _ => {
            r.video = stream_of(v)?;
            size(&mut r, v);
        }
    }
    subtitle_tracks(v, "subtitles", false, &mut r.subtitles);
    subtitle_tracks(v, "automatic_captions", true, &mut r.subtitles);
    Some(r)
}

/// Runs yt-dlp for `url` (blocking, at most 60 s a try), again with more help
/// when the first answer is an error or a poor picture (see the module's notes)
/// or its addresses were refused (`again`).
pub fn resolve(url: &str, max_h: u32, subs_lang: &str, again: bool) -> Result<Resolved, String> {
    let first = resolve_with(&[], url, max_h, subs_lang);
    if !again && first.as_ref().is_ok_and(|r| !poor(r, max_h)) {
        return first;
    }
    let fresh = first.is_err() && refresh();
    let js = js_runtime();
    if !fresh && js.is_none() {
        return first;
    }
    let extra: Vec<String> = js.map(|j| vec!["--js-runtimes".to_string(), j]).unwrap_or_default();
    resolve_with(&extra, url, max_h, subs_lang).or(first)
}

/// Whether the picture is smaller than what was asked because YouTube held
/// the better formats back (360p is all it gives then).
fn poor(r: &Resolved, max_h: u32) -> bool {
    r.audio.is_none() && r.height > 0 && r.height <= 360 && max_h > 360
}

/// A JavaScript runtime yt-dlp does not use unless told: `node:/usr/bin/node`.
fn js_runtime() -> Option<String> {
    if in_path("deno").is_some() {
        return None;
    }
    if let Some(p) = in_path("node") {
        let v = Command::new(&p).arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok();
        if v.is_some_and(|o| node_will_do(&String::from_utf8_lossy(&o.stdout))) {
            return Some(format!("node:{}", p.display()));
        }
    }
    in_path("qjs").map(|p| format!("quickjs:{}", p.display()))
}

/// yt-dlp needs Node.js 22 or newer.
fn node_will_do(version: &str) -> bool {
    version.trim().trim_start_matches('v').split('.').next().and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n >= 22)
}

/// Updates Lite's own copy when it is older than a day, at most once a run.
fn refresh() -> bool {
    static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    let own = own_path();
    let old = locate().as_deref() == Some(own.as_path()) && std::fs::metadata(&own).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(24 * 3600));
    old && !DONE.swap(true, std::sync::atomic::Ordering::Relaxed) && update().is_ok()
}

fn resolve_with(extra: &[String], url: &str, max_h: u32, subs_lang: &str) -> Result<Resolved, String> {
    let bin = locate().ok_or("yt-dlp is not installed")?;
    let mut child = Command::new(&bin).args(extra).args(args(url, max_h, subs_lang)).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("{}: {e}", bin.display()))?;
    let mut out = child.stdout.take().ok_or("no output")?;
    let mut err = child.stderr.take().ok_or("no output")?;
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = std::io::Read::read_to_end(&mut out, &mut b);
        b
    });
    let err_reader = std::thread::spawn(move || {
        let mut b = String::new();
        let _ = std::io::Read::read_to_string(&mut err, &mut b);
        b
    });
    let start = std::time::Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if start.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("yt-dlp took too long".into());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let body = reader.join().unwrap_or_default();
    let errs = err_reader.join().unwrap_or_default();
    if !status.success() {
        let line = errs.lines().rev().find(|l| l.contains("ERROR")).or(errs.lines().last()).unwrap_or("yt-dlp failed");
        return Err(line.trim().trim_start_matches("ERROR:").trim().to_string());
    }
    let v: Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    parse(&v).ok_or_else(|| "no playable format".into())
}

/// The release asset for this machine (see the module's notes).
pub fn asset_name(python: bool, musl: bool, arm: bool) -> &'static str {
    match (python, musl, arm) {
        (true, _, _) => "yt-dlp",
        (false, false, false) => "yt-dlp_linux",
        (false, false, true) => "yt-dlp_linux_aarch64",
        (false, true, false) => "yt-dlp_musllinux",
        (false, true, true) => "yt-dlp_musllinux_aarch64",
    }
}

/// Whether this system's C library is musl (Alpine): its loader is there.
pub fn musl_system() -> bool {
    std::fs::read_dir("/lib").map(|d| d.flatten().any(|e| e.file_name().to_string_lossy().starts_with("ld-musl-"))).unwrap_or(false)
}

/// The asset for this machine.
pub fn this_asset() -> &'static str {
    let python = in_path("python3").is_some_and(|p| Command::new(p).args(["-c", "import sys; sys.exit(0 if sys.version_info >= (3, 9) else 1)"]).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()));
    asset_name(python, musl_system(), cfg!(target_arch = "aarch64"))
}

/// The SHA-256 of `asset` in a release's `SHA2-256SUMS`.
pub fn sum_for(sums: &str, asset: &str) -> Option<String> {
    sums.lines().find_map(|l| {
        let (hash, name) = l.split_once(char::is_whitespace)?;
        (name.trim().trim_start_matches('*') == asset && hash.len() == 64).then(|| hash.to_ascii_lowercase())
    })
}

const RELEASES: &str = "https://github.com/yt-dlp/yt-dlp/releases/latest/download/";

/// Downloads yt-dlp's latest release for this machine into [`own_path`],
/// checked against its `SHA2-256SUMS`.
pub async fn install() -> Result<PathBuf, String> {
    let asset = this_asset();
    let client = crate::discover::http();
    let sums = client.get(format!("{RELEASES}SHA2-256SUMS")).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?.text().await.map_err(|e| e.to_string())?;
    let want = sum_for(&sums, asset).ok_or("the release lists no checksum for this machine")?;
    let body = client.get(format!("{RELEASES}{asset}")).timeout(Duration::from_secs(300)).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?.bytes().await.map_err(|e| e.to_string())?;
    let got: String = Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect();
    if got != want {
        return Err("the download does not match its checksum".into());
    }
    let path = own_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("part");
    std::fs::write(&tmp, &body).map_err(|e| e.to_string())?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    Ok(path)
}

/// Gets yt-dlp when there is none (blocking); a second caller waits for the first.
pub fn ensure() -> Result<(), String> {
    static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if locate().is_some() {
        return Ok(());
    }
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    rt.block_on(install()).map(|_| ())
}

/// Lets Lite's own copy update itself (`yt-dlp -U`); the line it printed last.
pub fn update() -> Result<String, String> {
    let bin = own_path();
    if !bin.is_file() {
        return Err("yt-dlp is not installed".into());
    }
    let out = Command::new(&bin).arg("-U").stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    let text = String::from_utf8_lossy(&out.stdout);
    let last = text.lines().last().unwrap_or("").trim().to_string();
    if out.status.success() {
        Ok(last)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("yt-dlp -U failed").to_string())
    }
}

/// `yt-dlp --version`.
pub fn version() -> Option<String> {
    let bin = locate()?;
    let out = Command::new(bin).arg("--version").stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn format_prefers_h264_under_the_cap() {
        let f = format_for(480);
        assert!(f.starts_with("bv*[height<=480][vcodec^=avc1]+ba[acodec^=mp4a]/"));
        assert!(f.ends_with("/18/b"));
        let a = args("https://www.youtube.com/watch?v=abc", 1080, "it");
        assert_eq!(a[0], "-J");
        assert!(a.contains(&"--sub-langs".to_string()));
        assert_eq!(a.last().unwrap(), "https://www.youtube.com/watch?v=abc");
        assert_eq!(a[a.len() - 2], "--");
    }

    #[test]
    fn more_help_only_for_a_poor_answer() {
        let r = |height, audio: bool| Resolved { height, audio: audio.then(Stream::default), ..Resolved::default() };
        assert!(poor(&r(360, false), 1080));
        assert!(!poor(&r(1080, true), 1080));
        assert!(!poor(&r(360, true), 1080), "a small video in two streams is all there is");
        assert!(!poor(&r(360, false), 360));
        assert!(node_will_do("v24.21.0\n") && !node_will_do("v18.19.0") && !node_will_do(""));
    }

    #[test]
    fn split_formats_give_picture_and_sound() {
        let v = json!({
            "title": "T", "channel": "C", "duration": 61.5,
            "requested_formats": [
                {"url": "https://v.example/v", "vcodec": "avc1.4d401e", "acodec": "none", "width": 854, "height": 480, "fps": 30, "http_headers": {"User-Agent": "UA", "Accept-Encoding": "gzip"}},
                {"url": "https://v.example/a", "vcodec": "none", "acodec": "mp4a.40.2", "http_headers": {}}
            ],
            "subtitles": {"en": [{"ext": "json3", "url": "x"}, {"ext": "vtt", "url": "https://s.example/en.vtt", "name": "English"}]},
            "automatic_captions": {"en": [{"ext": "vtt", "url": "https://s.example/auto.vtt"}], "it": [{"ext": "vtt", "url": "https://s.example/it.vtt"}]}
        });
        let r = parse(&v).unwrap();
        assert_eq!(r.video.url, "https://v.example/v");
        assert_eq!(r.video.headers, vec![("User-Agent".to_string(), "UA".to_string())]);
        assert_eq!(r.audio.unwrap().url, "https://v.example/a");
        assert_eq!((r.width, r.height, r.fps), (854, 480, 30.0));
        assert_eq!(r.duration, 61.5);
        assert_eq!(r.subtitles.len(), 2);
        assert_eq!(r.subtitles[0], ("en".to_string(), "English".to_string(), "https://s.example/en.vtt".to_string()));
        assert_eq!(r.subtitles[1].1, "it (auto)");
    }

    #[test]
    fn one_format_with_both_streams() {
        let v = json!({"url": "https://v.example/18", "vcodec": "avc1", "acodec": "mp4a", "width": 640, "height": 360, "is_live": false});
        let r = parse(&v).unwrap();
        assert_eq!(r.video.url, "https://v.example/18");
        assert!(r.audio.is_none());
        assert_eq!(r.height, 360);
        assert!(parse(&json!({"url": "file:///etc/passwd"})).is_none());
    }

    #[test]
    fn assets_and_sums() {
        assert_eq!(asset_name(true, true, false), "yt-dlp");
        assert_eq!(asset_name(false, true, false), "yt-dlp_musllinux");
        assert_eq!(asset_name(false, false, true), "yt-dlp_linux_aarch64");
        let h = "a".repeat(64);
        let sums = format!("{h}  yt-dlp\n{}  yt-dlp_linux\n", "b".repeat(64));
        assert_eq!(sum_for(&sums, "yt-dlp_linux"), Some("b".repeat(64)));
        assert_eq!(sum_for(&sums, "yt-dlp"), Some(h));
        assert_eq!(sum_for(&sums, "yt-dlp_musllinux"), None);
    }
}
