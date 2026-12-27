//! Where AppStream data lives on a system, and how to open it.
//!
//! Every distribution puts its catalogue in one of a few places, found at run
//! time (`root` is `/` except in the tests):
//!
//! | Folder | Who writes it |
//! |---|---|
//! | `/usr/share/swcatalog/{xml,yaml}` | distribution packages (Fedora's `*-appstream-data`) |
//! | `/var/lib/swcatalog/yaml` | apt with the `appstream` package (Debian, Ubuntu): DEP-11 |
//! | `/var/cache/swcatalog/{xml,yaml}` | PackageKit/dnf, alpine-appstream-downloader |
//! | `/usr/share/app-info`, `/var/lib/app-info`, `/var/cache/app-info` | the same, before AppStream 1.0 |
//! | `/usr/share/metainfo`, `/usr/share/appdata` | one file per installed app |
//!
//! Icons of a catalogue sit beside it: `<base>/icons/<origin>/<W>x<H>/<name>`.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The catalogue folders, newest layout first.
pub const BASES: [&str; 6] = ["usr/share/swcatalog", "var/lib/swcatalog", "var/cache/swcatalog", "usr/share/app-info", "var/lib/app-info", "var/cache/app-info"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Xml,
    Yaml,
    /// A single app's metainfo file.
    Metainfo,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub path: PathBuf,
    pub format: Format,
    /// The catalogue folder (for its icons); empty for metainfo.
    pub base: PathBuf,
}

fn listed(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    v.sort();
    v
}

fn strip_compression(name: &str) -> &str {
    for ext in [".gz", ".zst", ".xz", ".bz2"] {
        if let Some(s) = name.strip_suffix(ext) {
            return s;
        }
    }
    name
}

/// Every catalogue and metainfo file under `root`. A catalogue reached
/// through two folders (a symlink) is listed once.
pub fn discover(root: &Path) -> Vec<Source> {
    let mut out: Vec<Source> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for b in BASES {
        let base = root.join(b);
        for (sub, format) in [("xml", Format::Xml), ("xmls", Format::Xml), ("yaml", Format::Yaml)] {
            for p in listed(&base.join(sub)) {
                let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                let plain = strip_compression(&name);
                let ok = match format {
                    Format::Yaml => plain.ends_with(".yml") || plain.ends_with(".yaml"),
                    _ => plain.ends_with(".xml"),
                };
                if !ok || !p.is_file() {
                    continue;
                }
                let key = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
                if seen.insert(key) {
                    out.push(Source { path: p, format, base: base.clone() });
                }
            }
        }
    }
    for d in ["usr/share/metainfo", "usr/share/appdata"] {
        for p in listed(&root.join(d)) {
            let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            if (name.ends_with(".metainfo.xml") || name.ends_with(".appdata.xml")) && seen.insert(p.clone()) {
                out.push(Source { path: p, format: Format::Metainfo, base: PathBuf::new() });
            }
        }
    }
    out
}

/// A stable number for the set of sources and their sizes and times: the
/// index is rebuilt when it changes.
pub fn fingerprint(sources: &[Source], extra: &[PathBuf]) -> u64 {
    let mut h = Vec::new();
    // The folders of cached icons too: they can come after the catalogue they belong to.
    let mut bases: Vec<&PathBuf> = sources.iter().map(|s| &s.base).filter(|b| !b.as_os_str().is_empty()).collect();
    bases.dedup();
    let icons: Vec<PathBuf> = bases.iter().flat_map(|b| listed(&b.join("icons"))).flat_map(|origin| listed(&origin)).filter(|p| p.is_dir()).collect();
    for p in sources.iter().map(|s| &s.path).chain(&icons).chain(extra) {
        h.extend_from_slice(p.to_string_lossy().as_bytes());
        if let Ok(m) = std::fs::metadata(p) {
            h.extend_from_slice(&m.len().to_le_bytes());
            let t = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs()).unwrap_or(0);
            h.extend_from_slice(&t.to_le_bytes());
        }
        h.push(0);
    }
    crate::fetch::fnv(&h)
}

/// A reader of `path`, decompressed by its extension: gzip here, zstd and xz
/// through the `zstd` and `xz` programs when the system has them.
pub fn open(path: &Path) -> std::io::Result<Box<dyn BufRead>> {
    let name = path.to_string_lossy();
    let file = std::fs::File::open(path)?;
    if name.ends_with(".gz") {
        return Ok(Box::new(BufReader::with_capacity(64 << 10, flate2::read::MultiGzDecoder::new(BufReader::new(file)))));
    }
    let tool = if name.ends_with(".zst") {
        Some("zstd")
    } else if name.ends_with(".xz") {
        Some("xz")
    } else if name.ends_with(".bz2") {
        Some("bzip2")
    } else {
        None
    };
    match tool {
        None => Ok(Box::new(BufReader::with_capacity(64 << 10, file))),
        Some(t) => {
            let mut child = Command::new(t).arg("-dc").stdin(file).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
            let out = child.stdout.take().ok_or_else(|| std::io::Error::other("no output"))?;
            Ok(Box::new(BufReader::with_capacity(64 << 10, ChildReader { out, _child: child })))
        }
    }
}

struct ChildReader {
    out: std::process::ChildStdout,
    _child: std::process::Child,
}

impl Read for ChildReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.out.read(buf)
    }
}

impl Drop for ChildReader {
    fn drop(&mut self) {
        let _ = self._child.kill();
        let _ = self._child.wait();
    }
}

/// The file of a cached icon: `<base>/icons/<origin>/<W>x<H>/<name>` (also
/// the HiDPI `@2` folders). The larger files first, whatever size the catalogue names:
/// an app's icon is drawn up to 72 px wide, twice that on a HiDPI screen.
pub fn cached_icon(bases: &[PathBuf], origin: &str, name: &str, width: u32) -> Option<PathBuf> {
    let sizes = [128, width, 64, 48];
    for b in bases {
        for s in &sizes {
            for dir in [format!("{s}x{s}@2"), format!("{s}x{s}")] {
                let p = b.join("icons").join(origin).join(&dir).join(name);
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    None
}

/// A theme icon by name: hicolor's scalable and bitmap folders, then
/// `pixmaps`.
pub fn stock_icon(root: &Path, name: &str) -> Option<PathBuf> {
    if name.starts_with('/') {
        let p = PathBuf::from(name);
        return p.is_file().then_some(p);
    }
    let dirs = ["scalable", "256x256", "128x128", "96x96", "64x64", "48x48"];
    let roots: Vec<PathBuf> = {
        let mut v = Vec::new();
        if root == Path::new("/") {
            if let Ok(h) = std::env::var("HOME") {
                v.push(PathBuf::from(h).join(".local/share/icons"));
            }
            v.push(PathBuf::from("/var/lib/flatpak/exports/share/icons"));
        }
        v.push(root.join("usr/share/icons"));
        v.push(root.join("usr/local/share/icons"));
        v
    };
    for r in &roots {
        for d in dirs {
            for ext in ["svg", "png"] {
                if d == "scalable" && ext == "png" {
                    continue;
                }
                let p = r.join("hicolor").join(d).join("apps").join(format!("{name}.{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
    }
    for ext in ["svg", "png"] {
        let p = root.join("usr/share/pixmaps").join(format!("{name}.{ext}"));
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_catalogues_and_icons() {
        let root = std::env::temp_dir().join(format!("lite-store-src-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("var/lib/swcatalog/yaml")).unwrap();
        std::fs::create_dir_all(root.join("usr/share/swcatalog/xml")).unwrap();
        std::fs::create_dir_all(root.join("usr/share/metainfo")).unwrap();
        std::fs::create_dir_all(root.join("var/lib/swcatalog/icons/debian-main/64x64")).unwrap();
        std::fs::write(root.join("var/lib/swcatalog/yaml/debian_Components-amd64.yml.gz"), b"").unwrap();
        std::fs::write(root.join("var/lib/swcatalog/yaml/readme.txt"), b"").unwrap();
        std::fs::write(root.join("usr/share/swcatalog/xml/fedora.xml.zst"), b"").unwrap();
        std::fs::write(root.join("usr/share/metainfo/org.gimp.GIMP.metainfo.xml"), b"").unwrap();
        std::fs::write(root.join("var/lib/swcatalog/icons/debian-main/64x64/gimp_gimp.png"), b"").unwrap();
        let v = discover(&root);
        assert_eq!(v.len(), 3);
        assert_eq!(v[0].format, Format::Xml);
        assert_eq!(v[1].format, Format::Yaml);
        assert_eq!(v[2].format, Format::Metainfo);
        let fp = fingerprint(&v, &[]);
        assert_eq!(fp, fingerprint(&v, &[]));
        let bases: Vec<PathBuf> = BASES.iter().map(|b| root.join(b)).collect();
        assert!(cached_icon(&bases, "debian-main", "gimp_gimp.png", 64).is_some());
        assert!(cached_icon(&bases, "debian-main", "nope.png", 64).is_none());
        std::fs::create_dir_all(root.join("var/lib/swcatalog/icons/debian-main/128x128")).unwrap();
        assert_ne!(fp, fingerprint(&v, &[]), "icons that came later");
        std::fs::write(root.join("var/lib/swcatalog/icons/debian-main/128x128/gimp_gimp.png"), b"").unwrap();
        assert!(cached_icon(&bases, "debian-main", "gimp_gimp.png", 64).unwrap().to_string_lossy().contains("128x128"), "the sharper one");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
