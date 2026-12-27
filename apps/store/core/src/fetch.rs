//! Downloads: Lite's catalogue, screenshots, remote icons and, without a
//! package manager, Lite's own packages. `file://` URLs read local files (the
//! tests, a mirror on disk). Everything is size-limited and has timeouts.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

/// Where Lite's packages and catalogue are published. `LITE_STORE_REPO`
/// overrides it (a mirror, a `file://` folder in the tests).
pub const REPO: &str = "https://askscience.github.io/lite-packages";

pub fn repo_base() -> String {
    std::env::var("LITE_STORE_REPO").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| REPO.to_string()).trim_end_matches('/').to_string()
}

/// Why a download did not come.
#[derive(Clone, Debug, PartialEq)]
pub enum Miss {
    /// The server says it is not there (404, 410), or it is nothing usable: no use asking
    /// again.
    Gone(String),
    /// The network, or a server in trouble: maybe later.
    Failed(String),
}

impl Miss {
    pub fn text(self) -> String {
        match self {
            Miss::Gone(s) | Miss::Failed(s) => s,
        }
    }
}

/// The client of every download: its connections stay open between two, so the pictures
/// of a page cost one handshake. Made at the first and dropped by [`rest`].
static CLIENT: Mutex<Option<reqwest::blocking::Client>> = Mutex::new(None);

fn client() -> Result<reqwest::blocking::Client, String> {
    let mut c = CLIENT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(c) = &*c {
        return Ok(c.clone());
    }
    let new = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(120))
        .user_agent(concat!("lite-store/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| e.to_string())?;
    Ok(c.insert(new).clone())
}

/// Closes the connections and ends the client's thread, until the next download.
pub fn rest() {
    let old = CLIENT.lock().unwrap_or_else(|e| e.into_inner()).take();
    drop(old);
}

/// The bytes at `url`, at most `max` of them.
pub fn get(url: &str, max: usize) -> Result<Vec<u8>, String> {
    fetch(url, max, false).map_err(Miss::text)
}

/// [`get`], saying whether it is worth asking again. `same_host`: an answer another server
/// or scheme gave after a redirect counts as none.
pub fn fetch(url: &str, max: usize, same_host: bool) -> Result<Vec<u8>, Miss> {
    let big = || Miss::Gone(format!("{url}: too big"));
    if let Some(path) = url.strip_prefix("file://") {
        let gone = |e: std::io::Error| Miss::Gone(format!("{path}: {e}"));
        if std::fs::metadata(path).map_err(gone)?.len() as usize > max {
            return Err(big());
        }
        return std::fs::read(path).map_err(gone);
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(Miss::Gone(format!("not a web address: {url}")));
    }
    if std::env::var_os("LITE_STORE_OFFLINE").is_some() {
        return Err(Miss::Failed("offline".into()));
    }
    let failed = |e: String| Miss::Failed(format!("{url}: {e}"));
    let resp = client().map_err(failed)?.get(url).send().map_err(|e| failed(e.to_string()))?;
    let status = resp.status();
    if !status.is_success() {
        let text = format!("{url}: HTTP {}", status.as_u16());
        return Err(if matches!(status.as_u16(), 404 | 410) { Miss::Gone(text) } else { Miss::Failed(text) });
    }
    if same_host && !reqwest::Url::parse(url).is_ok_and(|u| u.origin() == resp.url().origin()) {
        return Err(Miss::Gone(format!("{url}: answered by another server")));
    }
    let mut out = Vec::new();
    resp.take(max as u64 + 1).read_to_end(&mut out).map_err(|e| failed(e.to_string()))?;
    if out.len() > max {
        return Err(big());
    }
    Ok(out)
}

/// The cache file of `url` under `dir`: a stable hash of the URL and its
/// extension.
pub fn cache_path(dir: &Path, url: &str) -> PathBuf {
    let ext = url.rsplit('/').next().and_then(|n| n.rsplit_once('.')).map(|(_, e)| e).filter(|e| e.len() <= 4 && e.chars().all(|c| c.is_ascii_alphanumeric())).unwrap_or("bin");
    dir.join(format!("{:016x}.{ext}", fnv(url.as_bytes())))
}

/// The file for `url` in `dir`, downloaded when missing or older than
/// `max_age` (a stale copy is kept when the download fails).
pub fn cached(dir: &Path, url: &str, max: usize, max_age: Option<Duration>) -> Result<PathBuf, String> {
    let path = cache_path(dir, url);
    let fresh = std::fs::metadata(&path).ok().and_then(|m| m.modified().ok()).is_some_and(|t| match max_age {
        None => true,
        Some(a) => SystemTime::now().duration_since(t).map(|d| d < a).unwrap_or(true),
    });
    if fresh {
        return Ok(path);
    }
    match get(url, max) {
        Ok(bytes) => {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            let tmp = path.with_extension("part");
            std::fs::write(&tmp, &bytes).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
            Ok(path)
        }
        Err(_) if path.exists() => Ok(path),
        Err(e) => Err(e),
    }
}

/// FNV-1a, 64 bits: cache names and fingerprints (not security).
pub fn fnv(b: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for &x in b {
        h ^= x as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

/// Removes the oldest files of `dir` until it holds at most `budget` bytes.
pub fn trim_dir(dir: &Path, budget: u64) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            m.is_file().then(|| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), e.path()))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    if total <= budget {
        return;
    }
    files.sort();
    for (_, len, p) in files {
        if total <= budget {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_files_and_caches() {
        let dir = std::env::temp_dir().join(format!("lite-store-fetch-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("a.txt");
        std::fs::write(&src, b"hello").unwrap();
        let url = format!("file://{}", src.display());
        assert_eq!(get(&url, 10).unwrap(), b"hello");
        assert!(get(&url, 2).is_err());
        let cache = dir.join("cache");
        let p = cached(&cache, &url, 100, None).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"hello");
        assert!(p.to_string_lossy().ends_with(".txt"));
        assert!(get("ftp://x", 10).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
