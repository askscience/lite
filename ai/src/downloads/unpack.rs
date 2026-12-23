//! A program out of its `.tar.gz`.

use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

/// Unpacks what is under `inside` into `to`, without the files whose name
/// starts as one of `leave`. A path or a link that leaves the folder is left
/// out.
pub fn tar(reader: impl Read, to: &Path, inside: &str, leave: &[String], stop: &dyn Fn() -> bool) -> std::io::Result<u32> {
    fs::create_dir_all(to)?;
    let mut a = tar::Archive::new(reader);
    a.set_preserve_permissions(true);
    let mut n = 0;
    for e in a.entries()? {
        if stop() {
            return Err(std::io::Error::other("cancelled"));
        }
        let mut e = e?;
        let path: PathBuf = e.path()?.components().filter(|c| !matches!(c, Component::CurDir)).collect();
        let Ok(rel) = path.strip_prefix(inside) else { continue };
        if rel.as_os_str().is_empty() || rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            continue;
        }
        if rel.file_name().and_then(|n| n.to_str()).is_some_and(|n| leave.iter().any(|l| n.starts_with(l.as_str()))) {
            continue;
        }
        let kind = e.header().entry_type();
        // Only a link to a neighbour (`libggml.so` to `libggml.so.1`).
        if kind.is_symlink() && !e.link_name()?.is_some_and(|l| l.components().count() == 1 && matches!(l.components().next(), Some(Component::Normal(_)))) {
            continue;
        }
        if !(kind.is_file() || kind.is_dir() || kind.is_symlink()) {
            continue;
        }
        let dest = to.join(rel);
        if let Some(d) = dest.parent() {
            fs::create_dir_all(d)?;
        }
        e.unpack(&dest)?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archives_stay_in_their_folder() {
        let mut t = tar::Builder::new(Vec::new());
        let mut add = |path: &str, data: &[u8]| {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(0o755);
            h.set_cksum();
            t.append_data(&mut h, path, data).unwrap();
        };
        add("engine/ace-server", b"bin");
        add("engine/libggml.so.1", b"lib");
        add("engine/libbig_cuda.so", b"big");
        add("other/readme", b"text");
        for (name, target) in [("engine/libggml.so", "libggml.so.1"), ("engine/evil", "../../../etc/passwd")] {
            let mut h = tar::Header::new_gnu();
            h.set_entry_type(tar::EntryType::Symlink);
            h.set_size(0);
            h.set_cksum();
            t.append_link(&mut h, name, target).unwrap();
        }
        let data = t.into_inner().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("a");
        assert_eq!(super::tar(&data[..], &to, "engine", &["libbig".into()], &|| false).unwrap(), 3);
        assert_eq!(fs::read(to.join("libggml.so")).unwrap(), b"lib");
        assert!(fs::symlink_metadata(to.join("evil")).is_err() && !to.join("libbig_cuda.so").exists());
        assert!(super::tar(&data[..], &dir.path().join("b"), "engine", &[], &|| true).is_err());
    }
}
