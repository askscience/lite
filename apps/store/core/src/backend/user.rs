//! The last resort: no package service on the system bus. Lite's apps are
//! static programs, so they can live in the user's home without root: the
//! store downloads the app's `.apk` from Lite's repository (it is a gzip'd
//! tar, the simplest of the three formats to unpack), checks its SHA-256
//! against the repository's `SHA256SUMS` (fetched over HTTPS) and unpacks
//! `usr/` into `~/.local/share/lite/apps/`. The desktop entry goes to
//! `~/.local/share/applications/` with `Exec` pointing there; a manifest
//! lists every file for removal. Other software cannot be installed this way.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Component as PathPart, Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::{Backend, Kind, OnProgress, OpError, OpResult, Package, Progress, Stage, Update};
use crate::fetch;

/// Biggest package accepted (lite-voice with its engines is ~25 MB).
const MAX_PACKAGE: usize = 96 << 20;

pub struct User {
    home: PathBuf,
    data: PathBuf,
    cache: PathBuf,
    repo: String,
    sums: Option<Vec<Entry>>,
}

/// One `.apk` of the repository.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub version: String,
    pub file: String,
    pub sha256: String,
}

/// Name and version of `lite-notes-0.1.3-r1.apk`.
pub fn split_apk(file: &str) -> Option<(String, String)> {
    let stem = file.strip_suffix(".apk")?;
    let mut parts = stem.rsplitn(3, '-');
    let rel = parts.next()?;
    let ver = parts.next()?;
    let name = parts.next()?;
    (rel.starts_with('r') && !name.is_empty() && ver.chars().next().is_some_and(|c| c.is_ascii_digit())).then(|| (name.to_string(), format!("{ver}-{rel}")))
}

/// The newest `.apk` of each package in a `SHA256SUMS` text.
pub fn parse_sums(text: &str) -> Vec<Entry> {
    let mut best: HashMap<String, Entry> = HashMap::new();
    for line in text.lines() {
        let mut it = line.split_whitespace();
        let (Some(sha), Some(file)) = (it.next(), it.next()) else { continue };
        let file = file.trim_start_matches('*').rsplit('/').next().unwrap_or(file);
        let Some((name, version)) = split_apk(file) else { continue };
        if sha.len() != 64 || !sha.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        let e = Entry { name: name.clone(), version, file: file.to_string(), sha256: sha.to_ascii_lowercase() };
        match best.get(&name) {
            Some(b) if crate::appstream::version_cmp(&b.version, &e.version) != std::cmp::Ordering::Less => {}
            _ => {
                best.insert(name, e);
            }
        }
    }
    let mut v: Vec<Entry> = best.into_values().collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// Where a file of the package lands: `usr/<rest>` under `home`; anything
/// else (the package's own control files, paths that climb) is skipped.
pub fn target_of(home: &Path, path: &Path) -> Option<PathBuf> {
    let rest = path.strip_prefix("usr").ok()?;
    if rest.components().any(|c| !matches!(c, PathPart::Normal(_))) || rest.as_os_str().is_empty() {
        return None;
    }
    Some(home.join(rest))
}

impl User {
    /// `~/.local/share/lite/apps` (or under `XDG_DATA_HOME`).
    pub fn default_home() -> PathBuf {
        data_home().join("lite/apps")
    }

    pub fn new(home: PathBuf) -> User {
        let data = home.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(data_home);
        let cache = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".cache")).join("lite/store");
        User { home, data, cache, repo: fetch::repo_base(), sums: None }
    }

    /// For the tests: everything under explicit folders.
    pub fn with(home: PathBuf, data: PathBuf, cache: PathBuf, repo: String) -> User {
        User { home, data, cache, repo, sums: None }
    }

    fn load_sums(&mut self, max_age: Option<Duration>) -> OpResult<&Vec<Entry>> {
        if self.sums.is_none() || max_age == Some(Duration::ZERO) {
            let url = format!("{}/SHA256SUMS", self.repo);
            let path = fetch::cached(&self.cache, &url, 4 << 20, max_age.or(Some(Duration::from_secs(6 * 3600)))).map_err(OpError::new)?;
            let text = std::fs::read_to_string(path).map_err(|e| OpError::new(e.to_string()))?;
            self.sums = Some(parse_sums(&text));
        }
        Ok(self.sums.as_ref().unwrap())
    }

    fn manifest(&self, name: &str) -> PathBuf {
        self.home.join(format!("{name}.manifest"))
    }

    fn install_one(&mut self, e: &Entry, progress: &mut dyn FnMut(&Progress) -> bool) -> OpResult<()> {
        if !progress(&Progress { stage: Stage::Downloading, can_cancel: true, item: e.name.clone(), ..Default::default() }) {
            return Err(OpError::cancelled());
        }
        let url = format!("{}/apk/{}/{}", self.repo, std::env::consts::ARCH, e.file);
        let bytes = fetch::get(&url, MAX_PACKAGE).map_err(OpError::new)?;
        let sum = format!("{:x}", Sha256::digest(&bytes));
        if sum != e.sha256 {
            return Err(OpError::new(format!("{}: checksum mismatch", e.file)));
        }
        if !progress(&Progress { stage: Stage::Installing, percent: Some(50), can_cancel: true, item: e.name.clone() }) {
            return Err(OpError::cancelled());
        }
        // Remove the old version's files first.
        let _ = self.remove_one(&e.name);
        let mut written: Vec<PathBuf> = Vec::new();
        let gz = flate2::read::MultiGzDecoder::new(&bytes[..]);
        let mut ar = tar::Archive::new(gz);
        ar.set_ignore_zeros(true);
        let bin = self.home.join("bin");
        for entry in ar.entries().map_err(|x| OpError::new(x.to_string()))? {
            let mut entry = entry.map_err(|x| OpError::new(x.to_string()))?;
            if !entry.header().entry_type().is_file() {
                continue;
            }
            let path = entry.path().map_err(|x| OpError::new(x.to_string()))?.into_owned();
            let Some(dst) = target_of(&self.home, &path) else { continue };
            let mut data = Vec::new();
            entry.read_to_end(&mut data).map_err(|x| OpError::new(x.to_string()))?;
            if let Some(d) = dst.parent() {
                std::fs::create_dir_all(d).map_err(|x| OpError::new(x.to_string()))?;
            }
            write_atomic(&dst, &data, dst.starts_with(&bin))?;
            written.push(dst.clone());
            // The desktop entry and the icon where the launcher and dock look.
            let rel = path.strip_prefix("usr").unwrap_or(&path);
            if rel.starts_with("share/applications") && dst.extension().is_some_and(|x| x == "desktop") {
                let text = String::from_utf8_lossy(&data).replace("Exec=lite-", &format!("Exec={}/lite-", bin.display()));
                let out = self.data.join("applications").join(dst.file_name().unwrap());
                std::fs::create_dir_all(out.parent().unwrap()).map_err(|x| OpError::new(x.to_string()))?;
                write_atomic(&out, text.as_bytes(), false)?;
                written.push(out);
            } else if rel.starts_with("share/icons") {
                let out = self.data.join(rel);
                std::fs::create_dir_all(out.parent().unwrap()).map_err(|x| OpError::new(x.to_string()))?;
                write_atomic(&out, &data, false)?;
                written.push(out);
            }
        }
        if !written.iter().any(|p| p.starts_with(&bin)) {
            for p in &written {
                let _ = std::fs::remove_file(p);
            }
            return Err(OpError::new(format!("{}: no program in the package", e.file)));
        }
        let mut text = format!("version {}\n", e.version);
        for p in &written {
            text.push_str(&p.to_string_lossy());
            text.push('\n');
        }
        std::fs::create_dir_all(&self.home).map_err(|x| OpError::new(x.to_string()))?;
        write_atomic(&self.manifest(&e.name), text.as_bytes(), false)?;
        progress(&Progress { stage: Stage::Finishing, percent: Some(100), can_cancel: false, item: e.name.clone() });
        Ok(())
    }

    fn remove_one(&self, name: &str) -> OpResult<()> {
        let m = self.manifest(name);
        let text = std::fs::read_to_string(&m).map_err(|_| OpError::new(format!("{name} is not installed")))?;
        for line in text.lines().skip(1) {
            let p = Path::new(line);
            // Only files this store wrote, inside the folders it writes to.
            if p.starts_with(&self.home) || p.starts_with(&self.data) {
                let _ = std::fs::remove_file(p);
            }
        }
        std::fs::remove_file(&m).map_err(|e| OpError::new(e.to_string()))
    }
}

fn data_home() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/share"))
}

fn write_atomic(path: &Path, data: &[u8], exec: bool) -> OpResult<()> {
    use std::os::unix::fs::PermissionsExt;
    let tmp = path.with_extension("lite-part");
    std::fs::write(&tmp, data).map_err(|e| OpError::new(e.to_string()))?;
    let mode = if exec { 0o755 } else { 0o644 };
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode)).map_err(|e| OpError::new(e.to_string()))?;
    std::fs::rename(&tmp, path).map_err(|e| OpError::new(e.to_string()))
}

impl Backend for User {
    fn kind(&self) -> Kind {
        Kind::User
    }

    fn describe(&mut self) -> String {
        format!("{}", self.home.display())
    }

    fn installed(&mut self) -> OpResult<HashMap<String, String>> {
        let mut map = HashMap::new();
        let Ok(rd) = std::fs::read_dir(&self.home) else { return Ok(map) };
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if let Some(name) = n.strip_suffix(".manifest") {
                let v = std::fs::read_to_string(e.path()).ok().and_then(|t| t.lines().next().and_then(|l| l.strip_prefix("version ")).map(String::from)).unwrap_or_default();
                map.insert(name.to_string(), v);
            }
        }
        Ok(map)
    }

    fn updates(&mut self) -> OpResult<Vec<Update>> {
        let installed = self.installed()?;
        if installed.is_empty() {
            return Ok(Vec::new());
        }
        let sums = self.load_sums(None)?.clone();
        Ok(sums
            .into_iter()
            .filter_map(|e| {
                let have = installed.get(&e.name)?;
                (crate::appstream::version_cmp(have, &e.version) == std::cmp::Ordering::Less).then(|| Update { name: e.name, from: have.clone(), to: e.version, size: 0 })
            })
            .collect())
    }

    fn search(&mut self, _terms: &str) -> OpResult<Vec<Package>> {
        Ok(Vec::new())
    }

    fn details(&mut self, names: &[String]) -> OpResult<Vec<Package>> {
        let installed = self.installed()?;
        let sums = self.load_sums(None)?;
        Ok(sums.iter().filter(|e| names.contains(&e.name)).map(|e| Package { name: e.name.clone(), version: e.version.clone(), installed: installed.contains_key(&e.name), ..Default::default() }).collect())
    }

    fn install(&mut self, names: &[String], progress: OnProgress) -> OpResult<()> {
        if let Some(n) = names.iter().find(|n| !n.starts_with("lite-")) {
            return Err(OpError::new(format!("{n}: only Lite's apps install without a package manager")));
        }
        let sums = self.load_sums(None)?.clone();
        for n in names {
            let e = sums.iter().find(|e| &e.name == n).ok_or_else(|| OpError::new(format!("{n}: not in Lite's repository")))?;
            self.install_one(e, progress)?;
        }
        Ok(())
    }

    fn remove(&mut self, names: &[String], progress: OnProgress) -> OpResult<()> {
        for n in names {
            progress(&Progress { stage: Stage::Removing, can_cancel: false, item: n.clone(), ..Default::default() });
            self.remove_one(n)?;
        }
        Ok(())
    }

    fn update(&mut self, names: &[String], progress: OnProgress) -> OpResult<()> {
        let todo: Vec<String> = self.updates()?.into_iter().map(|u| u.name).filter(|n| names.is_empty() || names.contains(n)).collect();
        if todo.is_empty() {
            return Ok(());
        }
        self.install(&todo, progress)
    }

    fn refresh(&mut self, progress: OnProgress) -> OpResult<()> {
        progress(&Progress { stage: Stage::Refreshing, can_cancel: false, ..Default::default() });
        self.load_sums(Some(Duration::ZERO)).map(|_| ())
    }

    fn system_wide(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_sums() {
        assert_eq!(split_apk("lite-notes-0.1.3-r1.apk"), Some(("lite-notes".into(), "0.1.3-r1".into())));
        assert_eq!(split_apk("lite-polkit-agent-0.1.0-r1.apk"), Some(("lite-polkit-agent".into(), "0.1.0-r1".into())));
        assert_eq!(split_apk("lite-notes_0.1.3-1_amd64.deb"), None);
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let text = format!("{a}  lite-notes-0.1.2-r1.apk\n{b}  lite-notes-0.1.10-r1.apk\n{a}  lite-notes_0.1.10-1_amd64.deb\n");
        let v = parse_sums(&text);
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].version, "0.1.10-r1");
        assert_eq!(v[0].sha256, b);
    }

    #[test]
    fn targets_stay_inside() {
        let h = Path::new("/home/u/.local/share/lite/apps");
        assert_eq!(target_of(h, Path::new("usr/bin/lite-notes")), Some(h.join("bin/lite-notes")));
        assert_eq!(target_of(h, Path::new("usr/../etc/passwd")), None);
        assert_eq!(target_of(h, Path::new(".PKGINFO")), None);
        assert_eq!(target_of(h, Path::new("etc/x")), None);
    }
}
