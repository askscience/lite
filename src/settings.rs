//! Shell settings, kept in ~/.config/aura-lite/settings.conf as `key=value` lines.

use std::path::PathBuf;

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub dock: bool,
    pub intellihide: bool,
    /// Dock icon size: 0 small, 1 medium, 2 large.
    pub dock_size: usize,
    pub wallpaper: usize,
    /// Desktop entry ids (file names without .desktop), in dock order.
    pub pinned: Vec<String>,
}

pub const DOCK_SIZES: [f32; 3] = [36.0, 44.0, 52.0];

impl Default for Settings {
    fn default() -> Self {
        Settings {
            dock: true,
            intellihide: true,
            dock_size: 1,
            wallpaper: 0,
            pinned: vec!["ai.storyteller.artcraft-launcher".into(), "aura-settings".into(), "foot".into()],
        }
    }
}

fn path() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".config"));
    base.join("aura-lite").join("settings.conf")
}

impl Settings {
    pub fn load() -> Settings {
        let mut s = Settings::default();
        let Ok(text) = std::fs::read_to_string(path()) else { return s };
        for line in text.lines() {
            let Some((k, v)) = line.split_once('=') else { continue };
            let v = v.trim();
            match k.trim() {
                "dock" => s.dock = v == "1",
                "intellihide" => s.intellihide = v == "1",
                "dock_size" => s.dock_size = v.parse().unwrap_or(1).min(2),
                "wallpaper" => s.wallpaper = v.parse().unwrap_or(0).min(2),
                "pinned" => s.pinned = v.split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect(),
                _ => {}
            }
        }
        s
    }

    pub fn save(&self) {
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let text = format!(
            "dock={}\nintellihide={}\ndock_size={}\nwallpaper={}\npinned={}\n",
            self.dock as u8,
            self.intellihide as u8,
            self.dock_size,
            self.wallpaper,
            self.pinned.join(",")
        );
        let tmp = p.with_extension("tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(tmp, p);
        }
    }

    pub fn toggle_pin(&mut self, id: &str) {
        if let Some(i) = self.pinned.iter().position(|p| p == id) {
            self.pinned.remove(i);
        } else {
            self.pinned.push(id.to_string());
        }
    }
}
