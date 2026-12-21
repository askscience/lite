//! The app's own data: the SQLite store LiteAura's tables moved into
//! (`~/.local/share/lite/reader/reader.db`), the home folder, the settings in
//! typed form. Shared by the window, the widget and the MCP server.

use std::path::PathBuf;

use lite_compat::Db;
use lite_reader_core::{store, MIGRATIONS};
use serde_json::Value;

/// The one user of a Lite desktop, where LiteAura's code takes a user id.
pub const USER: &str = "local";

pub fn db_path() -> PathBuf {
    lite_core::paths::data_dir("reader").join("reader.db")
}

/// The store, migrated.
pub fn open_db() -> Result<Db, String> {
    let path = db_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let db = Db::open_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Err(e) = db.migrate(MIGRATIONS) {
        eprintln!("lite-reader: migrations: {e}");
    }
    Ok(db)
}

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into()))
}

/// Where covers and other derived pictures are kept.
/// Where the core keeps its files: it reads LiteAura's variables and falls
/// back to paths under the working directory, so point them into the user's
/// cache and data folders. Call before any thread starts.
pub fn core_paths() {
    if std::env::var_os("SHINY_READER_REFLOW_DIR").is_none() {
        std::env::set_var("SHINY_READER_REFLOW_DIR", cache_dir().join("reflow"));
    }
    if std::env::var_os("SHINY_READER_KEY_FILE").is_none() {
        std::env::set_var("SHINY_READER_KEY_FILE", lite_core::paths::data_dir("reader").join("reader.key"));
    }
}

pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".cache"));
    base.join("lite").join("reader")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Theme {
    Auto,
    Light,
    Sepia,
    Dark,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Font {
    Book,
    Serif,
    Sans,
    Mono,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Margins {
    Narrow,
    Normal,
    Wide,
}

/// The reading settings (LiteAura's `reader_settings`, merged and clamped by the core).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    pub theme: Theme,
    pub font: Font,
    /// Percent, 70 to 200.
    pub size: u32,
    /// 1.0 to 2.4.
    pub line_height: f32,
    pub margins: Margins,
    pub paged: bool,
    pub justify: bool,
    pub publisher_styles: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings::from_json(&store::default_settings())
    }
}

impl Settings {
    pub fn from_json(v: &Value) -> Settings {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
        Settings {
            theme: match s("theme") {
                "light" => Theme::Light,
                "sepia" => Theme::Sepia,
                "dark" => Theme::Dark,
                _ => Theme::Auto,
            },
            font: match s("font") {
                "serif" => Font::Serif,
                "sans" => Font::Sans,
                "mono" => Font::Mono,
                _ => Font::Book,
            },
            size: v.get("size").and_then(Value::as_u64).unwrap_or(100).clamp(70, 200) as u32,
            line_height: v.get("line_height").and_then(Value::as_f64).unwrap_or(1.5).clamp(1.0, 2.4) as f32,
            margins: match s("margins") {
                "narrow" => Margins::Narrow,
                "wide" => Margins::Wide,
                _ => Margins::Normal,
            },
            paged: s("layout") != "scroll",
            justify: v.get("justify").and_then(Value::as_bool).unwrap_or(false),
            publisher_styles: v.get("publisher_styles").and_then(Value::as_bool).unwrap_or(true),
        }
    }

    pub fn load(db: &Db) -> Settings {
        store::settings(db, USER).map(|v| Settings::from_json(&v)).unwrap_or_default()
    }

    /// Saves a patch (LiteAura's keys and values) and returns the result.
    pub fn save(db: &Db, patch: &Value) -> Settings {
        match store::save_settings(db, USER, patch) {
            Ok(v) => Settings::from_json(&v),
            Err(e) => {
                eprintln!("lite-reader: settings: {e}");
                Settings::load(db)
            }
        }
    }
}

/// The window's messages (sent by the MCP server, the widget and the command line).
pub mod msg {
    /// Open a book by id, at its saved place or at `chapter:offset`.
    pub fn open(book_id: &str, location: Option<&str>) -> String {
        match location {
            Some(l) => format!("open {book_id} {l}"),
            None => format!("open {book_id}"),
        }
    }
}

/// Tell the widget that the store changed (the window changed it).
pub fn notify_widgets() {
    lite_core::bus::send(&lite_core::widgets::bus_name(crate::APP), "refresh");
}

/// Tell the window and the widget that the store changed.
pub fn notify() {
    lite_core::bus::send(crate::APP, "refresh");
    lite_core::bus::send(&lite_core::widgets::bus_name(crate::APP), "refresh");
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn settings_read_liteauras_json() {
        let s = Settings::from_json(&json!({"theme":"sepia","font":"serif","size":130,"line_height":1.8,"margins":"wide","layout":"scroll","justify":true,"publisher_styles":false}));
        assert_eq!((s.theme, s.font, s.size, s.margins, s.paged, s.justify, s.publisher_styles), (Theme::Sepia, Font::Serif, 130, Margins::Wide, false, true, false));
        assert!((s.line_height - 1.8).abs() < 1e-6);
        let d = Settings::default();
        assert_eq!((d.theme, d.font, d.size, d.paged), (Theme::Auto, Font::Book, 100, true));
    }
}
