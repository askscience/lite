//! Where a user's music lives and where the plugin keeps its cache.
//!
//! The home is the caller's real Linux home when the account is bound to one
//! (`x-shiny-os-home`, `ToolRequest::os_home`), otherwise the account's
//! virtual home under `~/.shiny/home/<id>`, the same rule the Files plugin
//! follows. The default library folders are `~/Music` and the XDG music
//! directory (`XDG_MUSIC_DIR` in `~/.config/user-dirs.dirs`).

use std::path::{Component, Path, PathBuf};

/// The OS home of the server process (`$HOME`).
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
        None => process_home()
            .join(".shiny")
            .join("home")
            .join(lite_compat::util::sanitize_user(user_id)),
    }
}

/// The per-user cache: extracted and downloaded covers.
pub fn cache_dir(home: &Path) -> PathBuf {
    home.join(".cache").join("lite").join("music")
}

pub fn covers_dir(home: &Path) -> PathBuf {
    cache_dir(home).join("covers")
}

/// `XDG_MUSIC_DIR` from a `user-dirs.dirs` text, resolved against `home`.
pub fn parse_xdg_music_dir(text: &str, home: &Path) -> Option<PathBuf> {
    for line in text.lines() {
        let line = line.trim();
        let Some(value) = line.strip_prefix("XDG_MUSIC_DIR=") else { continue };
        let value = value.trim().trim_matches('"');
        let path = if let Some(rest) = value.strip_prefix("$HOME") {
            home.join(rest.trim_start_matches('/'))
        } else {
            PathBuf::from(value)
        };
        // `XDG_MUSIC_DIR="$HOME/"` means "disabled" by convention.
        if path == home || !path.is_absolute() {
            return None;
        }
        return Some(path);
    }
    None
}

/// `~/Music` plus the XDG music directory, deduplicated, existing or not.
pub fn default_folders(home: &Path) -> Vec<PathBuf> {
    let mut out = vec![home.join("Music")];
    if let Ok(text) = std::fs::read_to_string(home.join(".config").join("user-dirs.dirs")) {
        if let Some(xdg) = parse_xdg_music_dir(&text, home) {
            if !out.contains(&xdg) {
                out.push(xdg);
            }
        }
    }
    out
}

/// Lexically normalise an absolute path (no `..` survives).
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

/// Resolve a folder the user typed: `~/x`, a path relative to the home, or an
/// absolute path. It must stay inside the home or under a removable-media
/// root (`/media`, `/run/media`, `/mnt`): on a shared server a user must not
/// index somebody else's files.
pub fn resolve_folder(home: &Path, raw: &str) -> Result<PathBuf, String> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains('\0') {
        return Err("empty folder".into());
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
    let path = normalise(&joined).ok_or_else(|| "invalid folder".to_string())?;
    if folder_allowed(home, &path) {
        Ok(path)
    } else {
        Err(format!("{} is outside your home and removable media", path.display()))
    }
}

pub fn folder_allowed(home: &Path, path: &Path) -> bool {
    let Some(home) = normalise(home) else { return false };
    path.starts_with(&home)
        || ["/media", "/run/media", "/mnt"].iter().any(|root| path.starts_with(root))
}

/// The folder as the window shows it: `~/Music` for one in the home.
pub fn display_folder(home: &Path, path: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => path.display().to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_music_dir_is_read_from_user_dirs() {
        let home = Path::new("/home/ann");
        let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_MUSIC_DIR=\"$HOME/Musica\"\n";
        assert_eq!(parse_xdg_music_dir(text, home), Some(PathBuf::from("/home/ann/Musica")));
        assert_eq!(parse_xdg_music_dir("XDG_MUSIC_DIR=\"/data/music\"", home), Some(PathBuf::from("/data/music")));
        assert_eq!(parse_xdg_music_dir("XDG_MUSIC_DIR=\"$HOME/\"", home), None);
        assert_eq!(parse_xdg_music_dir("", home), None);
    }

    #[test]
    fn folders_stay_in_the_home_or_on_media() {
        let home = Path::new("/home/ann");
        assert_eq!(resolve_folder(home, "~/Music").unwrap(), PathBuf::from("/home/ann/Music"));
        assert_eq!(resolve_folder(home, "Music/Jazz").unwrap(), PathBuf::from("/home/ann/Music/Jazz"));
        assert_eq!(resolve_folder(home, "/media/usb/songs").unwrap(), PathBuf::from("/media/usb/songs"));
        assert!(resolve_folder(home, "/etc").is_err());
        assert!(resolve_folder(home, "~/../bob/Music").is_err());
        assert!(resolve_folder(home, "/home/annex").is_err());
        assert!(resolve_folder(home, "").is_err());
        assert_eq!(display_folder(home, Path::new("/home/ann/Music")), "~/Music");
        assert_eq!(display_folder(home, Path::new("/mnt/x")), "/mnt/x");
    }
}
