//! Vosk models on disk: `~/.local/share/lite/voice/vosk/<name>/`, downloaded
//! on demand from alphacephei.com, checked against the pinned size and
//! SHA-256 while they arrive, unpacked, and only then moved into place (a
//! folder with `.complete` in it is a whole model).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::lang::VoskModel;

const COMPLETE: &str = ".complete";

pub fn dir_of(m: &VoskModel) -> PathBuf {
    crate::paths::vosk_dir().join(m.name)
}

pub fn installed(m: &VoskModel) -> bool {
    dir_of(m).join(COMPLETE).is_file()
}

/// Bytes free for the user on the filesystem holding `dir` (its nearest
/// existing parent).
pub fn free_space(dir: &Path) -> Option<u64> {
    let mut p = dir.to_path_buf();
    while !p.exists() {
        p = p.parent()?.to_path_buf();
    }
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: statvfs fills the zeroed structure we own.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return None;
    }
    Some(s.f_bavail as u64 * s.f_frsize as u64)
}

/// Space a download needs: the archive and the unpacked model side by side.
pub fn space_needed(m: &VoskModel) -> u64 {
    m.size * 5 / 2
}

/// Downloads, checks and unpacks `m`. `progress(done, total)` is called as
/// bytes arrive; `stop` cancels. The model's folder when done.
pub fn download(m: &VoskModel, stop: &AtomicBool, mut progress: impl FnMut(u64, u64)) -> Result<PathBuf, String> {
    let root = crate::paths::vosk_dir();
    std::fs::create_dir_all(&root).map_err(|e| format!("{}: {e}", root.display()))?;
    if installed(m) {
        return Ok(dir_of(m));
    }
    if let Some(free) = free_space(&root) {
        if free < space_needed(m) {
            return Err(format!("not enough space: {} MB needed, {} MB free", space_needed(m) >> 20, free >> 20));
        }
    }
    let zip = root.join(format!(".{}.zip.part", m.name));
    let result = fetch(&m.url(), m.size, m.sha256, &zip, stop, &mut progress).and_then(|_| unpack(&zip, &root, m.name, stop));
    let _ = std::fs::remove_file(&zip);
    result
}

/// Downloads `url` into `dest`, checking the size and SHA-256 while the
/// bytes arrive; `dest` is removed when anything is wrong.
pub fn fetch(url: &str, size: u64, sha256: &str, dest: &Path, stop: &AtomicBool, mut progress: impl FnMut(u64, u64)) -> Result<(), String> {
    let client = reqwest::blocking::Client::builder().connect_timeout(Duration::from_secs(15)).timeout(None).build().map_err(|e| e.to_string())?;
    let mut resp = client.get(url).send().map_err(|e| format!("download: {}", e.without_url()))?;
    if !resp.status().is_success() {
        return Err(format!("download: HTTP {}", resp.status().as_u16()));
    }
    let r = write_checked(&mut resp, size, sha256, dest, stop, &mut progress);
    if r.is_err() {
        let _ = std::fs::remove_file(dest);
    }
    r
}

/// Copies `src` into `dest`: exactly `size` bytes whose SHA-256 is `sha256`.
pub fn write_checked(src: &mut impl Read, size: u64, sha256: &str, dest: &Path, stop: &AtomicBool, progress: &mut impl FnMut(u64, u64)) -> Result<(), String> {
    let mut file = std::fs::File::create(dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    let mut hash = Sha256::new();
    let mut done = 0u64;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err("cancelled".to_string());
        }
        let n = src.read(&mut buf).map_err(|e| format!("download: {e}"))?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        file.write_all(&buf[..n]).map_err(|e| e.to_string())?;
        done += n as u64;
        if done > size {
            return Err("download: larger than expected".into());
        }
        progress(done, size);
    }
    file.flush().map_err(|e| e.to_string())?;
    if done != size {
        return Err(format!("download: {done} of {size} bytes"));
    }
    let sum: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if sum != sha256 {
        return Err("download: checksum mismatch".into());
    }
    Ok(())
}

/// Unzips `zip` into `root/<name>` through a temporary folder.
pub fn unpack(zip: &Path, root: &Path, name: &str, stop: &AtomicBool) -> Result<PathBuf, String> {
    let tmp = root.join(format!(".{name}.unpack"));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let r = (|| {
        let f = std::fs::File::open(zip).map_err(|e| e.to_string())?;
        let mut a = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| format!("unzip: {e}"))?;
        for i in 0..a.len() {
            if stop.load(Ordering::Relaxed) {
                return Err("cancelled".to_string());
            }
            let mut e = a.by_index(i).map_err(|e| format!("unzip: {e}"))?;
            // Entries that would leave the folder are refused.
            let Some(rel) = e.enclosed_name().map(|p| p.to_path_buf()) else { continue };
            let out = tmp.join(&rel);
            if e.is_dir() {
                std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;
                continue;
            }
            if let Some(d) = out.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            let mut w = std::fs::File::create(&out).map_err(|e| e.to_string())?;
            std::io::copy(&mut e, &mut w).map_err(|e| format!("unzip: {e}"))?;
        }
        // The archive holds one folder (the model's name); take what is inside it.
        let entries: Vec<PathBuf> = std::fs::read_dir(&tmp).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).collect();
        let src = if entries.len() == 1 && entries[0].is_dir() { entries[0].clone() } else { tmp.clone() };
        let dest = root.join(name);
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::rename(&src, &dest).map_err(|e| e.to_string())?;
        std::fs::write(dest.join(COMPLETE), b"").map_err(|e| e.to_string())?;
        Ok(dest)
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    r
}

/// Removes an installed model.
pub fn remove(m: &VoskModel) -> std::io::Result<()> {
    let d = dir_of(m);
    if d.exists() {
        std::fs::remove_dir_all(d)?;
    }
    Ok(())
}

/// Bytes a folder takes on disk.
pub fn disk_usage(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else { return 0 };
    rd.flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => disk_usage(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_zip_unpacks_into_the_model_folder() {
        let dir = tempfile::tempdir().unwrap();
        let zip_path = dir.path().join("m.zip");
        {
            let f = std::fs::File::create(&zip_path).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let o = zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            z.add_directory("vosk-model-x/", o).unwrap();
            z.start_file("vosk-model-x/am/final.mdl", o).unwrap();
            z.write_all(b"model").unwrap();
            z.start_file("../evil", o).unwrap();
            z.write_all(b"no").unwrap();
            z.finish().unwrap();
        }
        let stop = AtomicBool::new(false);
        let out = unpack(&zip_path, dir.path(), "vosk-model-x", &stop).unwrap();
        assert_eq!(std::fs::read(out.join("am/final.mdl")).unwrap(), b"model");
        assert!(out.join(COMPLETE).is_file());
        assert!(!dir.path().join("evil").exists());
        assert!(!dir.path().join(".vosk-model-x.unpack").exists());
        assert!(disk_usage(&out) >= 5);
        assert!(free_space(&dir.path().join("not/yet")).unwrap() > 0);
    }

    #[test]
    fn downloads_are_checked() {
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("f");
        let stop = AtomicBool::new(false);
        let sha = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"; // "hello"
        write_checked(&mut &b"hello"[..], 5, sha, &dest, &stop, &mut |_, _| {}).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"hello");
        assert!(write_checked(&mut &b"hellO"[..], 5, sha, &dest, &stop, &mut |_, _| {}).unwrap_err().contains("checksum"));
        assert!(write_checked(&mut &b"hello!"[..], 5, sha, &dest, &stop, &mut |_, _| {}).unwrap_err().contains("larger"));
        assert!(write_checked(&mut &b"hell"[..], 5, sha, &dest, &stop, &mut |_, _| {}).is_err());
    }
}
