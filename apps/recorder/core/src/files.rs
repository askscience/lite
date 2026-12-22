//! Where recordings live: the user's home, a home-relative folder
//! (`Recordings` by default), unique file names from titles and the Files
//! app's trash (`~/.Trash`), so a deleted recording can be restored there.

use std::path::{Component, Path, PathBuf};

use lite_compat::errors::AppError;

/// The Files app's trash folder, relative to home.
pub const TRASH_DIR: &str = ".Trash";
pub const DEFAULT_FOLDER: &str = "Recordings";
pub const DEFAULT_EXPORT_FOLDER: &str = "Music";

/// The caller's home: the OS home core bound them to, else `$HOME`.
pub fn home(os_home: Option<&str>) -> PathBuf {
    os_home
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// Check a home-relative folder typed by the user: no absolute path, no
/// `..`, not the trash. A leading `~/` is accepted. Empty = `fallback`.
pub fn clean_folder(raw: &str, fallback: &str) -> Result<String, AppError> {
    let s = raw.trim().trim_start_matches("~/").trim_matches('/');
    if s.is_empty() {
        return Ok(fallback.to_string());
    }
    if raw.trim().starts_with('/') {
        return Err(AppError::BadRequest("the folder must be inside your home (e.g. Recordings)".into()));
    }
    let mut parts = Vec::new();
    for c in Path::new(s).components() {
        match c {
            Component::Normal(p) => parts.push(p.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => return Err(AppError::BadRequest("the folder must be inside your home (e.g. Recordings)".into())),
        }
    }
    if parts.is_empty() {
        return Ok(fallback.to_string());
    }
    if parts[0] == TRASH_DIR {
        return Err(AppError::BadRequest("the trash cannot hold recordings".into()));
    }
    Ok(parts.join("/"))
}

/// `home/folder`, created when missing.
pub fn ensure_dir(home: &Path, folder: &str) -> Result<PathBuf, AppError> {
    let dir = home.join(folder);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// A file-name stem from a title: no path separators or control characters.
pub fn stem_for_title(title: &str) -> String {
    let s: String = title
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '-' } else { c })
        .collect();
    let s = s.trim().trim_matches('.').trim();
    let s: String = s.chars().take(100).collect();
    if s.is_empty() {
        "Recording".into()
    } else {
        s
    }
}

/// `dir/stem.ext`, or `dir/stem (2).ext`... when taken. `keep` is a path
/// that may be returned even though it exists (the file being renamed).
pub fn unique_path(dir: &Path, stem: &str, ext: &str, keep: Option<&Path>) -> PathBuf {
    let mut n = 1;
    loop {
        let name = if n == 1 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") };
        let p = dir.join(name);
        if !p.exists() || keep == Some(p.as_path()) {
            return p;
        }
        n += 1;
    }
}

/// The path relative to home, when it is inside it (for "Show in Files").
pub fn rel_to_home(home: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(home).ok().map(|p| p.to_string_lossy().into_owned())
}

/// Move a file into the Files trash; returns its home-relative new path.
pub fn move_to_trash(home: &Path, path: &Path) -> Result<String, AppError> {
    let trash = home.join(TRASH_DIR);
    std::fs::create_dir_all(&trash)?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "recording".into());
    let ext = path.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let dest = unique_path(&trash, &stem, &ext, None);
    move_file(path, &dest)?;
    Ok(rel_to_home(home, &dest).unwrap_or_else(|| dest.to_string_lossy().into_owned()))
}

/// Rename, or copy and remove across file systems.
pub fn move_file(from: &Path, to: &Path) -> Result<(), AppError> {
    match std::fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(_) => {
            std::fs::copy(from, to)?;
            std::fs::remove_file(from)?;
            Ok(())
        }
    }
}

/// The extension a MIME type is stored with.
pub fn ext_for_mime(mime: &str) -> &'static str {
    let m = mime.to_ascii_lowercase();
    if m.contains("flac") {
        "flac"
    } else if m.contains("ogg") {
        "ogg"
    } else if m.contains("wav") {
        "wav"
    } else if m.contains("mpeg") || m.contains("mp3") {
        "mp3"
    } else if m.contains("mp4") || m.contains("m4a") || m.contains("aac") {
        "m4a"
    } else {
        "webm"
    }
}

/// The MIME type a file is served with, from its extension.
pub fn mime_for_path(p: &Path) -> &'static str {
    match p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref() {
        Some("ogg" | "opus") => "audio/ogg",
        Some("wav") => "audio/wav",
        Some("mp3") => "audio/mpeg",
        Some("m4a" | "mp4" | "aac") => "audio/mp4",
        Some("flac") => "audio/flac",
        _ => "audio/webm",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_stay_in_home() {
        assert_eq!(clean_folder("", "Recordings").unwrap(), "Recordings");
        assert_eq!(clean_folder("~/Music/Memos/", "x").unwrap(), "Music/Memos");
        assert_eq!(clean_folder("./Memos", "x").unwrap(), "Memos");
        assert!(clean_folder("/etc", "x").is_err());
        assert!(clean_folder("../other", "x").is_err());
        assert!(clean_folder("Music/../../x", "x").is_err());
        assert!(clean_folder(".Trash/x", "x").is_err());
    }

    #[test]
    fn titles_become_safe_unique_names() {
        assert_eq!(stem_for_title("a/b: c?"), "a-b- c-");
        assert_eq!(stem_for_title("  ..  "), "Recording");
        let dir = std::env::temp_dir().join(format!("recorder-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let p1 = unique_path(&dir, "Memo", "webm", None);
        assert_eq!(p1.file_name().unwrap(), "Memo.webm");
        std::fs::write(&p1, b"x").unwrap();
        let p2 = unique_path(&dir, "Memo", "webm", None);
        assert_eq!(p2.file_name().unwrap(), "Memo (2).webm");
        assert_eq!(unique_path(&dir, "Memo", "webm", Some(&p1)), p1);
        // Trash keeps the file and reports where it went.
        let rel = move_to_trash(&dir, &p1).unwrap();
        assert_eq!(rel, ".Trash/Memo.webm");
        assert!(!p1.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn mime_and_extension_agree() {
        assert_eq!(ext_for_mime("audio/webm;codecs=opus"), "webm");
        assert_eq!(ext_for_mime("audio/ogg; codecs=opus"), "ogg");
        assert_eq!(ext_for_mime("audio/wav"), "wav");
        assert_eq!(mime_for_path(Path::new("a.M4A")), "audio/mp4");
        assert_eq!(mime_for_path(Path::new("a.webm")), "audio/webm");
    }
}
