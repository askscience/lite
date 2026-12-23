//! Installed applications: freedesktop .desktop entries and their icons.
//!
//! A Lite app names its icon in the icon library with `X-Lite-Icon=apps/notes`
//! (LiteAura's `pluginIcon.js`: the `apps/<plugin>` glyph of the active set);
//! it is drawn from the library and follows the icon set. Other apps, and a
//! library without the name, use the `Icon=` file.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lite_ui::tiny_skia::Pixmap;

pub struct App {
    /// Desktop entry id: the file name without `.desktop`.
    pub id: String,
    pub name: String,
    pub exec: String,
    pub terminal: bool,
    pub wm_class: Option<String>,
    /// The icon library name (`X-Lite-Icon`), for Lite's own apps.
    pub lite_icon: Option<String>,
    /// The `Icon=` file, found once; read only when the library has no icon.
    icon_path: RefCell<Option<Option<PathBuf>>>,
    icon_name: String,
    /// The file's icon rendered at each size asked (dock, settings), once each.
    sized: RefCell<Vec<(u32, Option<Rc<Pixmap>>)>>,
}

impl App {
    /// The icon at `size` pixels: the library's glyph of the active set (in the
    /// text color when it is a line icon), else the `Icon=` file rendered at that
    /// size (sharp, and no scaling at every frame).
    pub fn icon_at(&self, size: u32) -> Option<Rc<Pixmap>> {
        if let Some(pm) = self.lite_icon.as_deref().and_then(|n| lite_ui::icon::pixmap(n, size, crate::theme::fg())) {
            return Some(pm);
        }
        let mut sized = self.sized.borrow_mut();
        if let Some((_, p)) = sized.iter().find(|(s, _)| *s == size) {
            return p.clone();
        }
        let path = self.icon_path.borrow_mut().get_or_insert_with(|| find_icon(&self.icon_name)).clone();
        let p = path.and_then(|path| load_icon(&path, size)).map(Rc::new);
        sized.push((size, p.clone()));
        p
    }

    /// Whether a window with this sway app_id belongs to the app.
    pub fn owns(&self, app_id: &str) -> bool {
        if app_id.is_empty() {
            return false;
        }
        let a = app_id.to_lowercase();
        let bin = self.exec.split_whitespace().next().unwrap_or("").rsplit('/').next().unwrap_or("").to_lowercase();
        self.id.to_lowercase() == a
            || self.wm_class.as_deref().is_some_and(|c| c.to_lowercase() == a)
            || bin == a
            || self.id.to_lowercase().rsplit('.').next() == Some(a.as_str())
    }
}

pub const ICON: u32 = 52;

/// Entries that are parts of another app rather than apps of their own.
const HIDDEN: &[&str] = &["foot-server.desktop", "footclient.desktop"];

fn app_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        dirs.push(PathBuf::from(home).join(".local/share/applications"));
    }
    let data = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for d in data.split(':').filter(|d| !d.is_empty()) {
        dirs.push(PathBuf::from(d).join("applications"));
    }
    dirs
}

/// Removes the field codes (%f, %U, ...) an Exec line may carry.
fn clean_exec(exec: &str) -> String {
    let mut out = String::new();
    let mut it = exec.chars().peekable();
    while let Some(c) = it.next() {
        if c == '%' {
            if it.next() == Some('%') {
                out.push('%');
            }
        } else {
            out.push(c);
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What a desktop entry says about an app.
struct Entry {
    name: String,
    exec: String,
    terminal: bool,
    icon: String,
    wm_class: Option<String>,
    lite_icon: Option<String>,
}

fn parse(path: &Path, lang: &str) -> Option<Entry> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut in_entry = false;
    let (mut name, mut name_l10n, mut exec, mut icon) = (None, None, None, String::new());
    let mut terminal = false;
    let mut wm_class = None;
    let mut lite_icon = None;
    let l10n_key = format!("Name[{lang}]=");
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry {
            continue;
        }
        if let Some(v) = line.strip_prefix("Name=") {
            name = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix(&l10n_key) {
            name_l10n = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("Exec=") {
            exec = Some(clean_exec(v));
        } else if let Some(v) = line.strip_prefix("Icon=") {
            icon = v.to_string();
        } else if let Some(v) = line.strip_prefix("X-Lite-Icon=") {
            lite_icon = Some(v.trim().to_string()).filter(|v| !v.is_empty());
        } else if let Some(v) = line.strip_prefix("StartupWMClass=") {
            wm_class = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("Terminal=") {
            terminal = v == "true";
        } else if line == "NoDisplay=true" || line == "Hidden=true" {
            return None;
        } else if let Some(v) = line.strip_prefix("Type=") {
            if v != "Application" {
                return None;
            }
        } else if let Some(v) = line.strip_prefix("OnlyShowIn=") {
            if !v.split(';').any(|d| d == "Lite" || d == "sway" || d == "wlroots") {
                return None;
            }
        }
    }
    Some(Entry { name: name_l10n.or(name)?, exec: exec?, terminal, icon, wm_class, lite_icon })
}

fn find_icon(name: &str) -> Option<PathBuf> {
    if name.is_empty() {
        return None;
    }
    if name.starts_with('/') {
        return Path::new(name).exists().then(|| PathBuf::from(name));
    }
    let mut bases = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        bases.push(PathBuf::from(home).join(".local/share/icons"));
    }
    // XDG_DATA_DIRS also carries the Flatpak exports, where Flatpak apps keep their icons.
    let data = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    for d in data.split(':').filter(|d| !d.is_empty()) {
        let p = PathBuf::from(d).join("icons");
        if !bases.contains(&p) {
            bases.push(p);
        }
    }
    let themes = ["hicolor", "Adwaita", "AdwaitaLegacy"];
    let sizes = ["scalable", "256x256", "128x128", "96x96", "64x64", "48x48", "32x32"];
    for base in &bases {
        for theme in themes {
            for size in sizes {
                for ext in ["svg", "png"] {
                    let p = base.join(theme).join(size).join("apps").join(format!("{name}.{ext}"));
                    if p.exists() {
                        return Some(p);
                    }
                }
            }
        }
    }
    for ext in ["svg", "png"] {
        let p = PathBuf::from(format!("/usr/share/pixmaps/{name}.{ext}"));
        if p.exists() {
            return Some(p);
        }
    }
    None
}

/// Loads an icon at `size` pixels (SVG through resvg, PNG scaled with bicubic filtering).
pub fn load_icon(path: &Path, size: u32) -> Option<Pixmap> {
    lite_ui::image::load_icon(path, size)
}

/// The icon library name of app `id` (`lite-notes`): its entry's `X-Lite-Icon`,
/// else `ui/puzzle` (LiteAura's fallback for a plugin without an icon).
pub fn library_icon(id: &str) -> String {
    let file = format!("{id}.desktop");
    app_dirs()
        .into_iter()
        .map(|d| d.join(&file))
        .find(|p| p.is_file())
        .and_then(|p| parse(&p, "").and_then(|e| e.lite_icon))
        .unwrap_or_else(|| "ui/puzzle".to_string())
}

pub fn load(lang: &str) -> Vec<App> {
    let mut seen = std::collections::HashSet::new();
    let mut apps = Vec::new();
    for dir in app_dirs() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = rd.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            if path.extension().is_none_or(|e| e != "desktop") {
                continue;
            }
            let id = path.file_name().unwrap().to_string_lossy().to_string();
            if !seen.insert(id.clone()) {
                continue; // a user entry hides the system one with the same id
            }
            if HIDDEN.contains(&id.as_str()) {
                continue;
            }
            if let Some(e) = parse(&path, lang) {
                let id = id.trim_end_matches(".desktop").to_string();
                // Icons are found and drawn when first shown, not here.
                apps.push(App {
                    id,
                    name: e.name,
                    exec: e.exec,
                    terminal: e.terminal,
                    wm_class: e.wm_class,
                    lite_icon: e.lite_icon,
                    icon_path: RefCell::new(None),
                    icon_name: e.icon,
                    sized: RefCell::new(Vec::new()),
                });
            }
        }
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

/// The entry whose file is `<app_id>.desktop`, read alone: what a window's app
/// id names for most apps (Lite's, Flatpak's, foot). `None` when there is no
/// such file; [`load`] and [`App::owns`] then find it by `StartupWMClass` or
/// command.
pub fn find(app_id: &str, lang: &str) -> Option<App> {
    if app_id.is_empty() || app_id.contains('/') {
        return None;
    }
    let file = format!("{app_id}.desktop");
    if HIDDEN.contains(&file.as_str()) {
        return None;
    }
    let path = app_dirs().into_iter().map(|d| d.join(&file)).find(|p| p.is_file())?;
    let e = parse(&path, lang)?;
    Some(App {
        id: app_id.to_string(),
        name: e.name,
        exec: e.exec,
        terminal: e.terminal,
        wm_class: e.wm_class,
        lite_icon: e.lite_icon,
        icon_path: RefCell::new(None),
        icon_name: e.icon,
        sized: RefCell::new(Vec::new()),
    })
}

pub fn launch(app: &App) {
    // Lite's terminal when installed, foot otherwise (both take `-e`).
    let cmd = if app.terminal {
        format!("$(command -v lite-terminal || echo foot) -e {}", app.exec)
    } else {
        app.exec.clone()
    };
    // The shell backgrounds the app and exits at once: nothing is left to reap here.
    let _ = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("setsid {cmd} >/dev/null 2>&1 &"))
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_library_icon() {
        let dir = std::env::temp_dir().join(format!("lite-apps-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("lite-notes.desktop");
        std::fs::write(&f, "[Desktop Entry]\nType=Application\nName=Notes\nExec=lite-notes %U\nIcon=lite-notes\nX-Lite-Icon=apps/notes\n").unwrap();
        let e = parse(&f, "it").unwrap();
        assert_eq!((e.name.as_str(), e.exec.as_str(), e.icon.as_str()), ("Notes", "lite-notes", "lite-notes"));
        assert_eq!(e.lite_icon.as_deref(), Some("apps/notes"));
        std::fs::write(&f, "[Desktop Entry]\nType=Application\nName=Foot\nExec=foot\nIcon=foot\n").unwrap();
        assert_eq!(parse(&f, "it").unwrap().lite_icon, None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
