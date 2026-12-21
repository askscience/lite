//! The cover cache: one file per distinct image under
//! `~/.cache/lite/music/covers/<key>.<ext>`, where the key is the first
//! 32 hex digits of the image's SHA-256. Embedded covers, folder images
//! (`cover.jpg`, `folder.png`, ...) and Cover Art Archive downloads all land
//! here, so an album whose twelve tracks embed the same picture costs one
//! file, and the user's music files are never touched.

use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// Folder images, in the order they are preferred.
const FOLDER_IMAGES: &[&str] = &[
    "cover", "folder", "front", "album", "albumart", "albumartsmall", "artwork",
];

pub fn key_for(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))[..32].to_string()
}

pub fn valid_key(key: &str) -> bool {
    key.len() == 32 && key.chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

/// Store an image; returns its key. Writing is skipped when it is cached.
pub fn store(dir: &Path, data: &[u8], ext: &str) -> std::io::Result<String> {
    let key = key_for(data);
    if find(dir, &key).is_none() {
        std::fs::create_dir_all(dir)?;
        let tmp = dir.join(format!(".{key}.tmp"));
        std::fs::write(&tmp, data)?;
        std::fs::rename(&tmp, dir.join(format!("{key}.{ext}")))?;
    }
    Ok(key)
}

/// The cached file for a key, if any.
pub fn find(dir: &Path, key: &str) -> Option<PathBuf> {
    if !valid_key(key) {
        return None;
    }
    ["jpg", "png", "gif", "webp", "bmp"]
        .iter()
        .map(|ext| dir.join(format!("{key}.{ext}")))
        .find(|p| p.is_file())
}

pub fn content_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "bmp" => "image/bmp",
        _ => "image/jpeg",
    }
}

/// The picture a folder carries for its album, if any (`cover.jpg` and the
/// usual names, any case, JPEG/PNG/WebP).
pub fn folder_image(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut best: Option<(usize, PathBuf)> = None;
    for entry in entries.flatten() {
        let path = entry.path();
        let (Some(stem), Some(ext)) = (
            path.file_stem().and_then(|s| s.to_str()).map(str::to_ascii_lowercase),
            path.extension().and_then(|s| s.to_str()).map(str::to_ascii_lowercase),
        ) else {
            continue;
        };
        if !matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") {
            continue;
        }
        if let Some(rank) = FOLDER_IMAGES.iter().position(|n| *n == stem) {
            if best.as_ref().is_none_or(|(r, _)| rank < *r) {
                best = Some((rank, path));
            }
        }
    }
    best.map(|(_, p)| p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_images_share_one_file() {
        let dir = tempfile::tempdir().unwrap();
        let a = store(dir.path(), b"\xFF\xD8\xFFimage", "jpg").unwrap();
        let b = store(dir.path(), b"\xFF\xD8\xFFimage", "jpg").unwrap();
        assert_eq!(a, b);
        assert!(valid_key(&a));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        assert!(find(dir.path(), &a).is_some());
        assert!(find(dir.path(), "../../etc/passwd").is_none());
    }

    #[test]
    fn folder_images_follow_the_usual_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Back.jpg"), b"x").unwrap();
        assert_eq!(folder_image(dir.path()), None);
        std::fs::write(dir.path().join("Folder.JPG"), b"x").unwrap();
        std::fs::write(dir.path().join("cover.png"), b"x").unwrap();
        assert_eq!(folder_image(dir.path()).unwrap().file_name().unwrap(), "cover.png");
    }
}
