//! Protected content (DRM): the Widevine module that Netflix, Disney+, Prime
//! Video and Spotify's web player need.
//!
//! Google does not allow anyone to ship the module, so LiteAura fetches it
//! the way Firefox does: Mozilla's list (`widevinecdm.json`) names the
//! current version, Google's download URL and its SHA-512. The file is a
//! CRX3 (a header, then a zip) and is unpacked in Chrome's layout into
//! `$XDG_DATA_HOME/lite/browser/widevine/<version>/`, where lite-browser looks
//! before Qt WebEngine starts (Chromium reads `--widevine-path` once).
//!
//! On by default. The download runs in the background once the plugin
//! loads and retries every ten minutes while offline; once installed the list
//! is checked again once a day. Turning it off leaves an `off` marker that
//! the shell honours; the files stay so turning it back on is instant.

use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha512};

/// Mozilla's list of the Widevine module Firefox downloads.
const SOURCES_URL: &str = "https://raw.githubusercontent.com/mozilla-firefox/firefox/main/toolkit/content/gmp-sources/widevinecdm.json";
/// Mozilla's key for the Linux x86_64 build in that list.
const PLATFORM: &str = "Linux_x86_64-gcc3";
/// The library inside a version directory (Chrome's layout).
pub const LIBRARY: &str = "_platform_specific/linux_x64/libwidevinecdm.so";
/// Written last in a version directory: only a complete unpack has it.
const COMPLETE: &str = ".complete";
/// The marker that turns protected content off.
const OFF: &str = "off";
/// Largest download accepted (the module is about 22 MB).
const MAX_BYTES: usize = 64 << 20;

/// One downloadable build of the module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub urls: Vec<String>,
    /// Lowercase hex SHA-512 of the CRX3 file.
    pub sha512: String,
}

/// The last version Mozilla listed when this was written, used when the list
/// itself cannot be read (GitHub down) but Google's mirror can.
fn pinned() -> Release {
    Release {
        version: "4.10.3112.0".into(),
        urls: vec![
            "https://edgedl.me.gvt1.com/edgedl/release2/chrome_component/acqexsh26ysyu3zxeotqtsp63idq_4.10.3112.0/oimompecagnajdejgnnjijobebaeigek_4.10.3112.0_linux64_ad7kyx4q7wx7xknykmkbonbbmnwq.crx3".into(),
            "https://www.google.com/dl/release2/chrome_component/acqexsh26ysyu3zxeotqtsp63idq_4.10.3112.0/oimompecagnajdejgnnjijobebaeigek_4.10.3112.0_linux64_ad7kyx4q7wx7xknykmkbonbbmnwq.crx3".into(),
        ],
        sha512: "4bc44f7e2010ff1dec995ab496702467ec02f45db2f4d977822be89e40043ee0dd75f3d777539ecf243617029bbe5b41a1171d293b2fa615ffeacf5cd7112f29".into(),
    }
}

/// `$XDG_DATA_HOME/lite/browser/widevine` (default `~/.local/share/lite/browser/widevine`),
/// the same rule the shell uses. `WIDEVINE_DIR` overrides it.
pub fn base_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("WIDEVINE_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(data) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(data).join("lite").join("browser").join("widevine");
    }
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(home).join(".local/share/lite/browser/widevine");
    }
    PathBuf::from("data/widevine")
}

/// Whether protected content is on (no `off` marker).
pub fn enabled(base: &Path) -> bool {
    !base.join(OFF).exists()
}

/// Turn protected content on or off. Turning it on starts a download when
/// the module is missing.
pub fn set_enabled(base: &Path, on: bool) {
    let marker = base.join(OFF);
    if on {
        let _ = std::fs::remove_file(&marker);
        start(base.to_path_buf());
    } else {
        let _ = std::fs::create_dir_all(base);
        let _ = std::fs::write(&marker, b"");
    }
}

/// The newest complete version installed, if any.
pub fn installed(base: &Path) -> Option<String> {
    let mut best: Option<String> = None;
    for entry in std::fs::read_dir(base).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let dir = entry.path();
        if parse_version(&name).is_none() || !dir.join(COMPLETE).is_file() || !dir.join(LIBRARY).is_file() {
            continue;
        }
        if best.as_deref().map_or(true, |b| newer(&name, b)) {
            best = Some(name);
        }
    }
    best
}

/// Numeric dotted version, e.g. `4.10.3112.0`.
fn parse_version(v: &str) -> Option<Vec<u64>> {
    let parts: Option<Vec<u64>> = v.split('.').map(|p| p.parse().ok()).collect();
    parts.filter(|p| !p.is_empty() && p.len() <= 6)
}

/// True when `a` is a higher version than `b`.
pub fn newer(a: &str, b: &str) -> bool {
    match (parse_version(a), parse_version(b)) {
        (Some(a), Some(b)) => a > b,
        (Some(_), None) => true,
        _ => false,
    }
}

/// Read Mozilla's list: the Linux x86_64 release, or `None` when the list
/// has no usable entry.
pub fn parse_sources(json: &serde_json::Value) -> Option<Release> {
    let vendor = json.get("vendors")?.get("gmp-widevinecdm")?;
    let version = vendor.get("version")?.as_str()?.to_string();
    parse_version(&version)?;
    let mut platform = vendor.get("platforms")?.get(PLATFORM)?;
    // An alias points at another platform's entry.
    if let Some(alias) = platform.get("alias").and_then(|a| a.as_str()) {
        platform = vendor.get("platforms")?.get(alias)?;
    }
    if platform.get("hashFunction").and_then(|h| h.as_str()).is_some_and(|h| h != "sha512")
        || json.get("hashFunction").and_then(|h| h.as_str()).is_some_and(|h| h != "sha512")
    {
        return None;
    }
    let sha512 = platform.get("hashValue")?.as_str()?.to_ascii_lowercase();
    if sha512.len() != 128 || !sha512.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut urls = vec![platform.get("fileUrl")?.as_str()?.to_string()];
    if let Some(mirrors) = platform.get("mirrorUrls").and_then(|m| m.as_array()) {
        urls.extend(mirrors.iter().filter_map(|m| m.as_str()).map(str::to_string));
    }
    // Only Google's own hosts, over HTTPS.
    urls.retain(|u| google_url(u));
    if urls.is_empty() {
        return None;
    }
    Some(Release { version, urls, sha512 })
}

fn google_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else { return false };
    url.scheme() == "https"
        && url.host_str().is_some_and(|h| {
            h == "dl.google.com" || h == "www.google.com" || h == "edgedl.me.gvt1.com" || h.ends_with(".gvt1.com")
        })
}

/// The zip inside a CRX3 file (`Cr24`, version 3, header length, header).
pub fn crx_payload(bytes: &[u8]) -> Result<&[u8], String> {
    if bytes.len() < 12 || &bytes[..4] != b"Cr24" {
        return Err("not a CRX file".into());
    }
    let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
    if version != 3 {
        return Err(format!("CRX version {version}"));
    }
    let header = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
    bytes.get(12 + header..).filter(|z| !z.is_empty()).ok_or_else(|| "truncated CRX".to_string())
}

/// Unpack the module's zip into `dir`: the library, the manifest and the
/// licence only, and only plain relative paths.
pub fn unpack(zip_bytes: &[u8], dir: &Path) -> Result<(), String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).map_err(|e| e.to_string())?;
    let mut found = false;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i).map_err(|e| e.to_string())?;
        let name = file.name().to_string();
        if !matches!(name.as_str(), LIBRARY | "manifest.json" | "LICENSE") {
            continue;
        }
        let target = dir.join(&name);
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut data = Vec::new();
        file.by_ref().take(MAX_BYTES as u64).read_to_end(&mut data).map_err(|e| e.to_string())?;
        std::fs::write(&target, &data).map_err(|e| e.to_string())?;
        found |= name == LIBRARY;
    }
    if found {
        Ok(())
    } else {
        Err("the archive has no Widevine library".into())
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

async fn fetch_release(client: &reqwest::Client) -> Option<Release> {
    let res = client.get(SOURCES_URL).send().await.ok()?.error_for_status().ok()?;
    let json: serde_json::Value = res.json().await.ok()?;
    parse_sources(&json)
}

async fn download(client: &reqwest::Client, release: &Release) -> Result<Vec<u8>, String> {
    let mut last = String::from("no URL");
    for url in &release.urls {
        match client.get(url).send().await.and_then(|r| r.error_for_status()) {
            Ok(res) => {
                if res.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
                    return Err("download too large".into());
                }
                match res.bytes().await {
                    Ok(bytes) if bytes.len() <= MAX_BYTES => {
                        let digest = hex(&Sha512::digest(&bytes));
                        if digest == release.sha512 {
                            return Ok(bytes.to_vec());
                        }
                        last = "checksum mismatch".into();
                    }
                    Ok(_) => last = "download too large".into(),
                    Err(e) => last = e.to_string(),
                }
            }
            Err(e) => last = e.to_string(),
        }
    }
    Err(last)
}

/// Install `release` into `base/<version>`, then drop older versions (a
/// running shell keeps its mapped copy).
fn install(base: &Path, release: &Release, crx: &[u8]) -> Result<(), String> {
    let zip = crx_payload(crx)?;
    std::fs::create_dir_all(base).map_err(|e| e.to_string())?;
    let partial = base.join(format!(".{}.partial", release.version));
    let _ = std::fs::remove_dir_all(&partial);
    unpack(zip, &partial)?;
    std::fs::write(partial.join(COMPLETE), release.version.as_bytes()).map_err(|e| e.to_string())?;
    let target = base.join(&release.version);
    let _ = std::fs::remove_dir_all(&target);
    std::fs::rename(&partial, &target).map_err(|e| e.to_string())?;
    for entry in std::fs::read_dir(base).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name != release.version && parse_version(&name).is_some() {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
    Ok(())
}

/// One check: install the listed version when it is missing or newer.
/// `Ok(true)` when something was installed.
async fn check(base: &Path, client: &reqwest::Client) -> Result<bool, String> {
    let current = installed(base);
    let release = match fetch_release(client).await {
        Some(r) => r,
        // The list is unreachable: with a module in place there is nothing to
        // do; without one, try the pinned build.
        None if current.is_some() => return Ok(false),
        None => pinned(),
    };
    if current.as_deref().is_some_and(|c| !newer(&release.version, c)) {
        return Ok(false);
    }
    let crx = download(client, &release).await?;
    let base = base.to_path_buf();
    let rel = release.clone();
    tokio::task::spawn_blocking(move || install(&base, &rel, &crx))
        .await
        .map_err(|e| e.to_string())??;
    tracing::info!("browser: Widevine {} installed; protected content works from the next start of the shell", release.version);
    Ok(true)
}

static RUNNING: AtomicBool = AtomicBool::new(false);

/// Start the background keeper once: check now, retry every ten minutes
/// while it fails (offline), and once a day after a success.
pub fn start(base: PathBuf) {
    if !enabled(&base) || RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    tokio::spawn(async move {
        let client = match reqwest::Client::builder()
            .timeout(Duration::from_secs(300))
            .connect_timeout(Duration::from_secs(20))
            .build()
        {
            Ok(c) => c,
            Err(_) => {
                RUNNING.store(false, Ordering::SeqCst);
                return;
            }
        };
        while enabled(&base) {
            let wait = match check(&base, &client).await {
                Ok(_) => Duration::from_secs(24 * 3600),
                Err(err) => {
                    tracing::debug!("browser: Widevine download failed, retrying later: {err}");
                    Duration::from_secs(600)
                }
            };
            tokio::time::sleep(wait).await;
        }
        RUNNING.store(false, Ordering::SeqCst);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn sources() -> serde_json::Value {
        serde_json::json!({
            "hashFunction": "sha512",
            "name": "Widevine-4.10.3112.0",
            "vendors": { "gmp-widevinecdm": {
                "version": "4.10.3112.0",
                "platforms": {
                    "Linux_x86_64-gcc3": {
                        "fileUrl": "https://edgedl.me.gvt1.com/edgedl/release2/x.crx3",
                        "mirrorUrls": ["https://www.google.com/dl/release2/x.crx3", "https://evil.example/x.crx3"],
                        "hashValue": "AB".repeat(64),
                    },
                    "Linux_x86_64-gcc3-asan": { "alias": "Linux_x86_64-gcc3" },
                },
            } },
        })
    }

    #[test]
    fn the_list_gives_the_linux_build_from_google_only() {
        let r = parse_sources(&sources()).unwrap();
        assert_eq!(r.version, "4.10.3112.0");
        assert_eq!(r.urls.len(), 2);
        assert!(r.urls.iter().all(|u| !u.contains("evil")));
        assert_eq!(r.sha512, "ab".repeat(64));
    }

    #[test]
    fn a_list_without_a_good_hash_is_refused() {
        let mut s = sources();
        s["vendors"]["gmp-widevinecdm"]["platforms"]["Linux_x86_64-gcc3"]["hashValue"] = "123".into();
        assert!(parse_sources(&s).is_none());
        let mut s = sources();
        s["hashFunction"] = "md5".into();
        assert!(parse_sources(&s).is_none());
    }

    #[test]
    fn versions_compare_by_number() {
        assert!(newer("4.10.3112.0", "4.10.2830.0"));
        assert!(!newer("4.10.999.0", "4.10.2830.0"));
        assert!(!newer("4.10.2830.0", "4.10.2830.0"));
    }

    fn crx_with(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip_bytes = Vec::new();
        {
            let mut w = zip::ZipWriter::new(Cursor::new(&mut zip_bytes));
            for (name, data) in files {
                w.start_file(*name, zip::write::FileOptions::default()).unwrap();
                w.write_all(data).unwrap();
            }
            w.finish().unwrap();
        }
        let mut crx = b"Cr24".to_vec();
        crx.extend(3u32.to_le_bytes());
        crx.extend(4u32.to_le_bytes());
        crx.extend([0u8; 4]);
        crx.extend(zip_bytes);
        crx
    }

    #[test]
    fn a_crx_unpacks_in_chrome_layout_and_marks_itself_complete() {
        let base = std::env::temp_dir().join(format!("wv-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let crx = crx_with(&[(LIBRARY, b"elf"), ("manifest.json", b"{}"), ("../escape", b"x"), ("_metadata/x.json", b"{}")]);
        let rel = Release { version: "4.10.1.0".into(), urls: vec![], sha512: String::new() };
        install(&base, &rel, &crx).unwrap();
        assert_eq!(installed(&base).as_deref(), Some("4.10.1.0"));
        assert_eq!(std::fs::read(base.join("4.10.1.0").join(LIBRARY)).unwrap(), b"elf");
        assert!(!base.join("escape").exists() && !base.join("4.10.1.0/_metadata").exists());
        // A newer version replaces the old one.
        let rel2 = Release { version: "4.10.2.0".into(), ..rel };
        install(&base, &rel2, &crx).unwrap();
        assert_eq!(installed(&base).as_deref(), Some("4.10.2.0"));
        assert!(!base.join("4.10.1.0").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn something_that_is_not_a_crx_is_refused() {
        assert!(crx_payload(b"PK\x03\x04").is_err());
        let mut v2 = b"Cr24".to_vec();
        v2.extend(2u32.to_le_bytes());
        v2.extend(0u32.to_le_bytes());
        assert!(crx_payload(&v2).is_err());
    }

    #[test]
    fn the_off_marker_turns_it_off() {
        let base = std::env::temp_dir().join(format!("wv-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        assert!(enabled(&base));
        set_enabled(&base, false);
        assert!(!enabled(&base));
        let _ = std::fs::remove_file(base.join(OFF));
        assert!(enabled(&base));
        let _ = std::fs::remove_dir_all(&base);
    }
}
