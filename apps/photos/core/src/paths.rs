//! Where a user's photos live and where the plugin keeps its cache.
//!
//! The home is the caller's real Linux home when the account is bound to one
//! (`x-shiny-os-home`, `ToolRequest::os_home`), otherwise the account's
//! virtual home under `~/.shiny/home/<id>`: the same rule Files and Music
//! follow, so the Pictures folder Files shows is the one indexed here.
//!
//! The default library is the XDG pictures directory (`XDG_PICTURES_DIR`
//! in `~/.config/user-dirs.dirs`, which a localized desktop sets to
//! `~/Immagini`, `~/Bilder`, ...) plus `~/Pictures`, plus the `DCIM` folder
//! of every removable drive that is mounted (`/media/<user>/*`,
//! `/run/media/<user>/*`, `/mnt/*`).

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

/// The per-user cache: thumbnails, posters and rendered previews.
pub fn cache_dir(home: &Path) -> PathBuf {
    home.join(".cache").join("liteaura-photos")
}

pub fn thumbs_dir(home: &Path) -> PathBuf {
    cache_dir(home).join("thumbs")
}

/// The Files plugin's trash (`<home>/.Trash`): a photo deleted here shows
/// up there too, and Files can empty it.
pub fn trash_dir(home: &Path) -> PathBuf {
    home.join(".Trash")
}

/// `XDG_PICTURES_DIR` from a `user-dirs.dirs` text, resolved against `home`.
pub fn parse_xdg_pictures_dir(text: &str, home: &Path) -> Option<PathBuf> {
    for line in text.lines() {
        let line = line.trim();
        let Some(value) = line.strip_prefix("XDG_PICTURES_DIR=") else { continue };
        let value = value.trim().trim_matches('"');
        let path = if let Some(rest) = value.strip_prefix("$HOME") {
            home.join(rest.trim_start_matches('/'))
        } else {
            PathBuf::from(value)
        };
        // `XDG_PICTURES_DIR="$HOME/"` means "disabled" by convention.
        if path == home || !path.is_absolute() {
            return None;
        }
        return Some(path);
    }
    None
}

/// The XDG pictures directory, `~/Pictures` and `~/Immagini`, deduplicated,
/// existing or not (the caller keeps those that exist).
pub fn default_folders(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(text) = std::fs::read_to_string(home.join(".config").join("user-dirs.dirs")) {
        if let Some(xdg) = parse_xdg_pictures_dir(&text, home) {
            out.push(xdg);
        }
    }
    for name in ["Pictures", "Immagini"] {
        let p = home.join(name);
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

/// The roots removable drives are mounted under, for the user that owns
/// `home` (the last path component, which is the login on a real home).
fn media_roots(home: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    let user = home
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .or_else(|| std::env::var("USER").ok())
        .unwrap_or_default();
    if !user.is_empty() {
        roots.push(PathBuf::from("/media").join(&user));
        roots.push(PathBuf::from("/run/media").join(&user));
    }
    if let Ok(env_user) = std::env::var("USER") {
        if env_user != user && !env_user.is_empty() {
            roots.push(PathBuf::from("/media").join(&env_user));
            roots.push(PathBuf::from("/run/media").join(&env_user));
        }
    }
    roots.push(PathBuf::from("/mnt"));
    roots
}

/// The `DCIM` folder of every mounted removable drive.
pub fn removable_dcim(home: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in media_roots(home) {
        let Ok(entries) = std::fs::read_dir(&root) else { continue };
        for entry in entries.flatten() {
            let drive = entry.path();
            for name in ["DCIM", "dcim"] {
                let dcim = drive.join(name);
                if dcim.is_dir() && !out.contains(&dcim) {
                    out.push(dcim);
                    break;
                }
            }
        }
    }
    out.sort();
    out
}

/// Whether a path lies on a removable-media root.
pub fn is_removable(path: &Path) -> bool {
    ["/media", "/run/media", "/mnt"].iter().any(|root| path.starts_with(root))
}

/// Lexically normalise an absolute path (no `..` survives).
pub fn normalise(path: &Path) -> Option<PathBuf> {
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
/// root: on a shared server a user must not index somebody else's photos.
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
    path.starts_with(&home) || is_removable(path)
}

/// A path as the user reads it: `~/Pictures/x` inside the home.
pub fn display(home: &Path, path: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rel) if rel.as_os_str().is_empty() => "~".into(),
        Ok(rel) => format!("~/{}", rel.to_string_lossy()),
        Err(_) => path.to_string_lossy().into_owned(),
    }
}

/// The home-relative path Files and the Image editor open (`Pictures/x.jpg`),
/// or `None` for a photo outside the home (a drive).
pub fn home_relative(home: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(home)
        .ok()
        .filter(|r| !r.as_os_str().is_empty())
        .map(|r| r.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_pictures_dir_is_read() {
        let home = Path::new("/home/u");
        let text = "# comment\nXDG_MUSIC_DIR=\"$HOME/Musica\"\nXDG_PICTURES_DIR=\"$HOME/Immagini\"\n";
        assert_eq!(parse_xdg_pictures_dir(text, home), Some(PathBuf::from("/home/u/Immagini")));
        assert_eq!(parse_xdg_pictures_dir("XDG_PICTURES_DIR=\"$HOME/\"", home), None);
        assert_eq!(parse_xdg_pictures_dir("XDG_PICTURES_DIR=\"/data/foto\"", home), Some(PathBuf::from("/data/foto")));
        assert_eq!(parse_xdg_pictures_dir("", home), None);
    }

    #[test]
    fn folders_stay_home_or_on_drives() {
        let home = Path::new("/home/u");
        assert_eq!(resolve_folder(home, "~/Foto").unwrap(), PathBuf::from("/home/u/Foto"));
        assert_eq!(resolve_folder(home, "Foto/2024").unwrap(), PathBuf::from("/home/u/Foto/2024"));
        assert_eq!(resolve_folder(home, "/media/u/SD/DCIM").unwrap(), PathBuf::from("/media/u/SD/DCIM"));
        assert!(resolve_folder(home, "/etc").is_err());
        assert!(resolve_folder(home, "~/../other").is_err());
        assert!(resolve_folder(home, "").is_err());
    }

    #[test]
    fn display_and_home_relative() {
        let home = Path::new("/home/u");
        assert_eq!(display(home, Path::new("/home/u/Pictures/a.jpg")), "~/Pictures/a.jpg");
        assert_eq!(display(home, Path::new("/media/u/SD/a.jpg")), "/media/u/SD/a.jpg");
        assert_eq!(home_relative(home, Path::new("/home/u/Pictures/a.jpg")).as_deref(), Some("Pictures/a.jpg"));
        assert_eq!(home_relative(home, Path::new("/media/u/a.jpg")), None);
    }
}
