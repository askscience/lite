//! Where the vector tiles come from: OpenFreeMap (free, no key), kept on disk.
//!
//! LiteAura's server proxies the same tiles (`src/api/map_vector.rs`). The
//! cache is `~/.cache/lite/traveler/tiles/<z>/<x>/<y>.pbf`, unpacked; a tile
//! is asked for again after 30 days, and an old one is served when OpenFreeMap
//! cannot be reached. [`prune`] keeps the folder under a size.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const MAX_ZOOM: u8 = 14;
/// The data's credit, which the map must show.
pub const ATTRIBUTION: &str = "\u{a9} OpenStreetMap, OpenFreeMap";

const PLANET: &str = "https://tiles.openfreemap.org/planet";
const HOST: &str = "https://tiles.openfreemap.org/";
const DAY: Duration = Duration::from_secs(24 * 3600);
const FRESH: Duration = Duration::from_secs(30 * 24 * 3600);
const MAX_TILE: usize = 16 * 1024 * 1024;

/// A tile's address.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Key {
    pub z: u8,
    pub x: u32,
    pub y: u32,
}

impl Key {
    pub fn parent(self) -> Option<Key> {
        (self.z > 0).then(|| Key { z: self.z - 1, x: self.x / 2, y: self.y / 2 })
    }
}

/// `$XDG_CACHE_HOME/lite/traveler/tiles`, else under `~/.cache`.
pub fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
        .join("lite/traveler/tiles")
}

pub struct Source {
    dir: PathBuf,
    client: reqwest::Client,
    /// The tiles' address with `{z}`, `{x}` and `{y}`: it names the current
    /// build of the planet, so it is asked for once a day.
    template: Option<String>,
    /// No network lately: not asked again before this.
    offline_until: Option<SystemTime>,
}

fn age(p: &Path) -> Option<Duration> {
    let m = std::fs::metadata(p).ok()?.modified().ok()?;
    Some(SystemTime::now().duration_since(m).unwrap_or_default())
}

fn write(p: &Path, b: &[u8]) {
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = p.with_extension(format!("{}.part", std::process::id()));
    if std::fs::write(&tmp, b).is_ok() {
        let _ = std::fs::rename(&tmp, p);
    }
}

/// Undoes gzip when the server sent it (the tiles are stored gzipped).
fn unpack(b: Vec<u8>) -> Option<Vec<u8>> {
    if !b.starts_with(&[0x1f, 0x8b]) {
        return Some(b);
    }
    let mut out = Vec::with_capacity(b.len() * 2);
    flate2::read::MultiGzDecoder::new(&b[..]).take(MAX_TILE as u64).read_to_end(&mut out).ok()?;
    Some(out)
}

fn template_of(json: &[u8]) -> Option<String> {
    let v: serde_json::Value = serde_json::from_slice(json).ok()?;
    let t = v["tiles"][0].as_str()?;
    (t.starts_with(HOST) && ["{z}", "{x}", "{y}"].iter().all(|k| t.contains(k))).then(|| t.to_string())
}

impl Source {
    pub fn new(dir: PathBuf) -> Source {
        let client = reqwest::Client::builder()
            .user_agent(concat!("Lite-Traveler/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(8))
            .timeout(Duration::from_secs(25))
            .build()
            .unwrap_or_default();
        Source { dir, client, template: None, offline_until: None }
    }

    fn path(&self, k: Key) -> PathBuf {
        self.dir.join(k.z.to_string()).join(k.x.to_string()).join(format!("{}.pbf", k.y))
    }

    /// The tile on disk and whether it is still fresh.
    pub fn cached(&self, k: Key) -> Option<(Vec<u8>, bool)> {
        let p = self.path(k);
        let b = std::fs::read(&p).ok()?;
        Some((b, age(&p).is_some_and(|a| a < FRESH)))
    }

    /// Gets ready to download: finds the tiles' address. False without network.
    pub async fn prepare(&mut self) -> bool {
        if self.offline_until.is_some_and(|t| SystemTime::now() < t) {
            return false;
        }
        if self.template.is_some() {
            return true;
        }
        let p = self.dir.join("planet.json");
        let on_disk = std::fs::read(&p).ok().as_deref().and_then(template_of);
        if on_disk.is_some() && age(&p).is_some_and(|a| a < DAY) {
            self.template = on_disk;
            return true;
        }
        match self.get(PLANET).await.as_deref().and_then(|b| template_of(b).inspect(|_| write(&p, b))) {
            Some(t) => self.template = Some(t),
            // An address of the last days most likely still answers.
            None if on_disk.is_some() => self.template = on_disk,
            None => self.failed(),
        }
        self.template.is_some()
    }

    /// The network did not answer: leave it alone for a little.
    pub fn failed(&mut self) {
        self.offline_until = Some(SystemTime::now() + Duration::from_secs(20));
    }

    async fn get(&self, url: &str) -> Option<Vec<u8>> {
        let r = self.client.get(url).send().await.ok()?;
        // Nothing there (the open sea at some zooms) is an empty tile.
        if r.status() == reqwest::StatusCode::NO_CONTENT {
            return Some(Vec::new());
        }
        if !r.status().is_success() || r.content_length().is_some_and(|n| n as usize > MAX_TILE) {
            return None;
        }
        unpack(r.bytes().await.ok()?.to_vec())
    }

    /// Downloads a tile and keeps it.
    pub async fn fetch(&self, k: Key) -> Option<Vec<u8>> {
        let url = self.template.as_ref()?.replace("{z}", &k.z.to_string()).replace("{x}", &k.x.to_string()).replace("{y}", &k.y.to_string());
        let b = self.get(&url).await?;
        write(&self.path(k), &b);
        Some(b)
    }
}

/// Deletes the oldest tiles until `dir` holds at most `max` bytes. Returns the
/// bytes freed.
pub fn prune(dir: &Path, max: u64) -> u64 {
    fn walk(d: &Path, out: &mut Vec<(SystemTime, u64, PathBuf)>) {
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let Ok(m) = e.metadata() else { continue };
            if m.is_dir() {
                walk(&e.path(), out);
            } else if e.path().extension().is_some_and(|x| x != "json") {
                out.push((m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), e.path()));
            }
        }
    }
    let mut files = Vec::new();
    walk(dir, &mut files);
    let total: u64 = files.iter().map(|f| f.1).sum();
    if total <= max {
        return 0;
    }
    files.sort();
    let mut freed = 0;
    for (_, n, p) in files {
        // Down to four fifths, so the next start has nothing to do.
        if total - freed <= max / 5 * 4 {
            break;
        }
        if std::fs::remove_file(&p).is_ok() {
            freed += n;
        }
    }
    freed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_openfreemaps_own_address_is_taken() {
        assert!(template_of(br#"{"tiles":["https://tiles.openfreemap.org/planet/2026_pt/{z}/{x}/{y}.pbf"]}"#).is_some());
        assert!(template_of(br#"{"tiles":["https://example.org/{z}/{x}/{y}.pbf"]}"#).is_none());
        assert!(template_of(b"<html>").is_none());
    }

    #[test]
    fn the_cache_is_kept_small_oldest_first() {
        let dir = std::env::temp_dir().join(format!("lite-tiles-{}", std::process::id()));
        let s = Source::new(dir.clone());
        for y in 0..10 {
            let k = Key { z: 5, x: 1, y };
            write(&s.path(k), &[0u8; 1000]);
            let t = SystemTime::now() - Duration::from_secs(1000 - y as u64);
            std::fs::File::options().write(true).open(s.path(k)).unwrap().set_modified(t).unwrap();
        }
        assert_eq!(prune(&dir, 20_000), 0);
        assert_eq!(prune(&dir, 5_000), 6_000);
        assert!(s.cached(Key { z: 5, x: 1, y: 0 }).is_none());
        assert!(s.cached(Key { z: 5, x: 1, y: 9 }).is_some_and(|(b, fresh)| b.len() == 1000 && fresh));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn gzip_is_undone() {
        use std::io::Write;
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(b"tile").unwrap();
        assert_eq!(unpack(e.finish().unwrap()).unwrap(), b"tile");
        assert_eq!(unpack(b"plain".to_vec()).unwrap(), b"plain");
    }
}
