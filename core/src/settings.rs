//! Shell settings, kept in ~/.config/lite/settings.conf as `key=value` lines.

use std::path::PathBuf;

#[derive(Clone, PartialEq)]
pub struct Settings {
    pub dock: bool,
    pub intellihide: bool,
    /// Dock icon size: 0 small, 1 medium, 2 large.
    pub dock_size: usize,
    /// A preset, or a picture's number ([`crate::wallpaper`]).
    pub wallpaper: usize,
    /// A wallpaper that can move (a GIF) does.
    pub wallpaper_moves: bool,
    /// Desktop entry ids (file names without .desktop), in dock order.
    pub pinned: Vec<String>,
    /// Minutes without input after which the session locks (0: never), and after
    /// which the screens turn off (0: never).
    pub lock_after: u32,
    pub screen_off_after: u32,
    /// Lock before the machine sleeps.
    pub lock_on_suspend: bool,
    /// What the lock screen shows of the session: the music's controls, how many
    /// notifications wait (never their text).
    pub lock_music: bool,
    pub lock_notifications: bool,
    /// The clipboard's history (lite-clipboard), whether it outlives the session on
    /// the disk, and the most memory it takes, in MB.
    pub clipboard: bool,
    pub clipboard_keep: bool,
    pub clipboard_mb: u32,
    /// Lite's windows share the screen as tiles, instead of floating.
    pub tiling: bool,
    /// The space between tiles in pixels; `None`: as the sway config says.
    pub gap: Option<u32>,
    /// How the top bar shows the focused window's menus.
    pub window_menu: WindowMenu,
}

/// The choices of [`Settings::clipboard_mb`].
pub const CLIPBOARD_MB: [u32; 3] = [4, 16, 64];

/// LiteAura's `window_menu`: a row of menus after the window's name, everything
/// under the name, or nothing.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum WindowMenu {
    #[default]
    Menubar,
    Single,
    Off,
}

impl WindowMenu {
    pub const ALL: [WindowMenu; 3] = [WindowMenu::Menubar, WindowMenu::Single, WindowMenu::Off];

    pub fn id(self) -> &'static str {
        match self {
            WindowMenu::Menubar => "menubar",
            WindowMenu::Single => "single",
            WindowMenu::Off => "off",
        }
    }
}

/// The widest gap between tiles, and the one of Lite's sway config.
pub const GAP_MAX: u32 = 40;
pub const GAP_DEFAULT: u32 = 4;

/// The choices of [`Settings::lock_after`] and [`Settings::screen_off_after`], in minutes.
pub const IDLE_MINUTES: [u32; 8] = [0, 1, 2, 5, 10, 15, 30, 60];

pub const DOCK_SIZES: [f32; 3] = [36.0, 44.0, 52.0];

impl Default for Settings {
    fn default() -> Self {
        Settings {
            dock: true,
            intellihide: true,
            dock_size: 1,
            wallpaper: 0,
            wallpaper_moves: true,
            pinned: vec!["ai.storyteller.artcraft-launcher".into(), "lite-settings".into(), "lite-terminal".into()],
            // LiteAura's lock screen comes after five minutes; here the screen goes
            // off a little later.
            lock_after: 5,
            screen_off_after: 10,
            lock_on_suspend: true,
            lock_music: true,
            lock_notifications: true,
            clipboard: true,
            clipboard_keep: false,
            clipboard_mb: 16,
            tiling: false,
            gap: None,
            window_menu: WindowMenu::Menubar,
        }
    }
}

/// Lite's configuration folder, `~/.config/lite`.
pub fn config_dir() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into())).join(".config"));
    base.join("lite")
}

fn path() -> PathBuf {
    config_dir().join("settings.conf")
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
                "wallpaper" => s.wallpaper = v.parse().ok().filter(|w| crate::wallpaper::is_picture(*w) || *w < crate::wallpaper::PRESETS.len()).unwrap_or(0),
                "wallpaper_moves" => s.wallpaper_moves = v == "1",
                "pinned" => s.pinned = v.split(',').map(str::trim).filter(|x| !x.is_empty()).map(String::from).collect(),
                "lock_after" => s.lock_after = v.parse().unwrap_or(s.lock_after),
                "screen_off_after" => s.screen_off_after = v.parse().unwrap_or(s.screen_off_after),
                "lock_on_suspend" => s.lock_on_suspend = v == "1",
                "lock_music" => s.lock_music = v == "1",
                "lock_notifications" => s.lock_notifications = v == "1",
                "clipboard" => s.clipboard = v == "1",
                "clipboard_keep" => s.clipboard_keep = v == "1",
                "clipboard_mb" => s.clipboard_mb = v.parse().unwrap_or(s.clipboard_mb).clamp(1, 256),
                "windows" => s.tiling = v == "tiling",
                "gap" => s.gap = v.parse().ok().map(|g: u32| g.min(GAP_MAX)),
                "window_menu" => s.window_menu = WindowMenu::ALL.into_iter().find(|m| m.id() == v).unwrap_or_default(),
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
            "dock={}\nintellihide={}\ndock_size={}\nwallpaper={}\nwallpaper_moves={}\npinned={}\n\
             lock_after={}\nscreen_off_after={}\nlock_on_suspend={}\nlock_music={}\nlock_notifications={}\n\
             clipboard={}\nclipboard_keep={}\nclipboard_mb={}\n\
             windows={}\nwindow_menu={}\n{}",
            self.dock as u8,
            self.intellihide as u8,
            self.dock_size,
            self.wallpaper,
            self.wallpaper_moves as u8,
            self.pinned.join(","),
            self.lock_after,
            self.screen_off_after,
            self.lock_on_suspend as u8,
            self.lock_music as u8,
            self.lock_notifications as u8,
            self.clipboard as u8,
            self.clipboard_keep as u8,
            self.clipboard_mb,
            if self.tiling { "tiling" } else { "windows" },
            self.window_menu.id(),
            self.gap.map(|g| format!("gap={g}\n")).unwrap_or_default(),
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
