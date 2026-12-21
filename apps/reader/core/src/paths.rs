//! Where a user's books live.
//!
//! The home is the caller's real Linux home when the account is bound to one
//! (`x-shiny-os-home`, `ToolRequest::os_home`), otherwise the account's
//! virtual home under `~/.shiny/home/<id>`, the rule the Files plugin
//! follows. The library folders are `~/Books` and `Books` inside the XDG
//! documents directory (`XDG_DOCUMENTS_DIR` in `~/.config/user-dirs.dirs`,
//! `~/Documents` by default). Imports are copied into `~/Books`.

use std::path::{Component, Path, PathBuf};

fn process_home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")))
}

/// The home directory a request operates on.
pub fn home_for(user_id: &str, os_home: Option<&str>) -> PathBuf {
    match os_home.map(str::trim).filter(|h| !h.is_empty()) {
        Some(home) => PathBuf::from(home),
        None => process_home().join(".shiny").join("home").join(lite_compat::util::sanitize_user(user_id)),
    }
}

/// `XDG_DOCUMENTS_DIR` from a `user-dirs.dirs` text, resolved against `home`.
pub fn parse_xdg_documents(text: &str, home: &Path) -> Option<PathBuf> {
    for line in text.lines() {
        let Some(value) = line.trim().strip_prefix("XDG_DOCUMENTS_DIR=") else { continue };
        let value = value.trim().trim_matches('"');
        let path = if let Some(rest) = value.strip_prefix("$HOME") { home.join(rest.trim_start_matches('/')) } else { PathBuf::from(value) };
        if path == home || !path.is_absolute() {
            return None;
        }
        return Some(path);
    }
    None
}

/// The folder imports go to.
pub fn books_dir(home: &Path) -> PathBuf {
    home.join("Books")
}

/// The library folders, existing or not, deduplicated.
pub fn library_folders(home: &Path) -> Vec<PathBuf> {
    let mut out = vec![books_dir(home)];
    let docs = std::fs::read_to_string(home.join(".config").join("user-dirs.dirs"))
        .ok()
        .and_then(|t| parse_xdg_documents(&t, home))
        .unwrap_or_else(|| home.join("Documents"));
    let in_docs = docs.join("Books");
    if !out.contains(&in_docs) {
        out.push(in_docs);
    }
    out
}

fn normalise(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::RootDir => out.push("/"),
            Component::Normal(seg) => out.push(seg),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Prefix(_) => return None,
        }
    }
    Some(out)
}

pub fn allowed(home: &Path, path: &Path) -> bool {
    let Some(home) = normalise(home) else { return false };
    path.starts_with(&home) || ["/media", "/run/media", "/mnt"].iter().any(|root| path.starts_with(root))
}

/// Resolve a file the user named: a path relative to the home (what Files
/// hands over), `~/x`, or an absolute path. It must stay inside the home or
/// on removable media.
pub fn resolve(home: &Path, raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains('\0') {
        return Err("empty path".into());
    }
    let joined = if raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else if Path::new(raw).is_absolute() {
        PathBuf::from(raw)
    } else {
        home.join(raw)
    };
    let path = normalise(&joined).ok_or_else(|| "invalid path".to_string())?;
    if allowed(home, &path) {
        Ok(path)
    } else {
        Err(format!("{} is outside your home and removable media", path.display()))
    }
}

/// The path as the window shows it: `~/Books/x.epub` inside the home.
pub fn display(home: &Path, path: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// The home-relative path (for Files), when the file is in the home.
pub fn home_relative(home: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(home).ok().map(|p| p.display().to_string())
}

/// A file name safe as one path component.
pub fn safe_name(name: &str) -> String {
    let base: String = name
        .chars()
        .map(|c| if c == '/' || c == '\\' || c.is_control() { '-' } else { c })
        .collect();
    let base = base.trim().trim_start_matches('.').to_string();
    if base.is_empty() { "book".into() } else { base.chars().take(180).collect() }
}

/// `dir/name`, or `dir/stem (2).ext` when that exists.
pub fn unique_in(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let p = Path::new(name);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("book");
    let ext = p.extension().and_then(|s| s.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
    (2..1000).map(|n| dir.join(format!("{stem} ({n}){ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_and_resolution() {
        let home = Path::new("/home/ann");
        assert_eq!(parse_xdg_documents("XDG_DOCUMENTS_DIR=\"$HOME/Documenti\"", home), Some(PathBuf::from("/home/ann/Documenti")));
        assert_eq!(parse_xdg_documents("XDG_DOCUMENTS_DIR=\"$HOME/\"", home), None);
        assert_eq!(resolve(home, "Books/a.epub").unwrap(), PathBuf::from("/home/ann/Books/a.epub"));
        assert_eq!(resolve(home, "~/x.txt").unwrap(), PathBuf::from("/home/ann/x.txt"));
        assert!(resolve(home, "../bob/a.epub").is_err());
        assert!(resolve(home, "/etc/passwd").is_err());
        assert_eq!(resolve(home, "/media/usb/b.epub").unwrap(), PathBuf::from("/media/usb/b.epub"));
        assert_eq!(display(home, Path::new("/home/ann/Books/a.epub")), "~/Books/a.epub");
        assert_eq!(safe_name("../evil/x.epub"), "-evil-x.epub");
    }

    #[test]
    fn unique_names() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.epub"), "x").unwrap();
        assert_eq!(unique_in(dir.path(), "a.epub"), dir.path().join("a (2).epub"));
        assert_eq!(unique_in(dir.path(), "b.epub"), dir.path().join("b.epub"));
    }
}
