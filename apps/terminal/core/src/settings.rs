//! The Terminal's settings: font size, colour palette and scrollback length.
//!
//! LiteAura kept font size and palette per user in its database
//! (`terminal_settings`); Lite keeps them in a JSON file the window and the
//! MCP server share (`~/.local/share/lite/terminal/settings.json`). A broken
//! file falls back to the defaults and never stops a shell from opening.

use std::path::Path;

use serde::{Deserialize, Serialize};

pub const DEFAULT_FONT_SIZE: i64 = 13;
pub const MIN_FONT_SIZE: i64 = 8;
pub const MAX_FONT_SIZE: i64 = 32;
pub const DEFAULT_SCROLLBACK: usize = crate::term::DEFAULT_HISTORY;
pub const MAX_SCROLLBACK: usize = 100_000;

/// `theme` follows the desktop theme's `terminal.*` keys; the rest are fixed
/// palettes ([`crate::palette`]).
pub const PALETTES: [&str; 8] = ["theme", "classic-dark", "classic-light", "solarized-dark", "solarized-light", "dracula", "gruvbox", "nord"];
pub const DEFAULT_PALETTE: &str = "theme";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub font_size: i64,
    pub palette: String,
    /// Lines of scrollback per shell.
    pub scrollback: usize,
}

impl Default for Settings {
    fn default() -> Self {
        Self { font_size: DEFAULT_FONT_SIZE, palette: DEFAULT_PALETTE.into(), scrollback: DEFAULT_SCROLLBACK }
    }
}

impl Settings {
    /// Read from `path`; anything missing or wrong takes its default.
    pub fn load(path: &Path) -> Settings {
        let mut s: Settings = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        s.font_size = clamp_font(s.font_size);
        s.palette = palette_name(&s.palette).unwrap_or(DEFAULT_PALETTE).to_string();
        s.scrollback = s.scrollback.min(MAX_SCROLLBACK);
        s
    }

    /// Written atomically (a temporary file renamed over the old one).
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default())?;
        std::fs::rename(&tmp, path)
    }

    /// Updates the given fields (re-reading the file first, as another
    /// process may have changed it) and saves; returns the result.
    pub fn update(path: &Path, font_size: Option<i64>, palette: Option<&str>) -> Settings {
        let mut next = Settings::load(path);
        if let Some(size) = font_size {
            next.font_size = clamp_font(size);
        }
        if let Some(name) = palette.and_then(palette_name) {
            next.palette = name.to_string();
        }
        let _ = next.save(path);
        next
    }
}

pub fn clamp_font(size: i64) -> i64 {
    size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
}

/// A palette name, normalized (`Solarized Dark` -> `solarized-dark`), or None.
pub fn palette_name(raw: &str) -> Option<&'static str> {
    let key = raw.trim().to_ascii_lowercase().replace([' ', '_'], "-");
    let key = match key.as_str() {
        "desktop" | "system" | "default" | "auto" => "theme",
        "dark" => "classic-dark",
        "light" => "classic-light",
        other => other,
    }
    .to_string();
    PALETTES.iter().copied().find(|p| *p == key)
}

/// Resolve a font-size request (`"in"`, `"out"`, `"reset"` or a number of pixels).
pub fn resolve_font(current: i64, request: &serde_json::Value) -> Option<i64> {
    if let Some(n) = request.as_f64() {
        return Some(clamp_font(n.round() as i64));
    }
    match request.as_str()?.trim().to_ascii_lowercase().as_str() {
        "in" | "+" | "bigger" | "larger" => Some(clamp_font(current + 1)),
        "out" | "-" | "smaller" => Some(clamp_font(current - 1)),
        "reset" | "default" | "normal" => Some(DEFAULT_FONT_SIZE),
        other => other.trim_end_matches("px").trim().parse::<f64>().ok().map(|n| clamp_font(n.round() as i64)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn palette_names_normalize() {
        assert_eq!(palette_name("Solarized Dark"), Some("solarized-dark"));
        assert_eq!(palette_name("theme"), Some("theme"));
        assert_eq!(palette_name("system"), Some("theme"));
        assert_eq!(palette_name("dark"), Some("classic-dark"));
        assert_eq!(palette_name("neon"), None);
    }

    #[test]
    fn font_requests_resolve() {
        assert_eq!(resolve_font(13, &json!("in")), Some(14));
        assert_eq!(resolve_font(13, &json!("out")), Some(12));
        assert_eq!(resolve_font(20, &json!("reset")), Some(13));
        assert_eq!(resolve_font(13, &json!(18)), Some(18));
        assert_eq!(resolve_font(13, &json!("16px")), Some(16));
        assert_eq!(resolve_font(13, &json!(99)), Some(MAX_FONT_SIZE));
        assert_eq!(resolve_font(8, &json!("out")), Some(MIN_FONT_SIZE));
        assert_eq!(resolve_font(13, &json!("huge")), None);
    }

    #[test]
    fn settings_round_trip_and_repair() {
        let dir = std::env::temp_dir().join(format!("lite-terminal-settings-{}", std::process::id()));
        let path = dir.join("settings.json");
        assert_eq!(Settings::load(&path), Settings::default());
        let s = Settings::update(&path, Some(40), Some("Nord"));
        assert_eq!(s.font_size, MAX_FONT_SIZE);
        assert_eq!(s.palette, "nord");
        assert_eq!(Settings::load(&path), s);
        std::fs::write(&path, r#"{"font_size": 2, "palette": "neon"}"#).unwrap();
        let s = Settings::load(&path);
        assert_eq!((s.font_size, s.palette.as_str(), s.scrollback), (MIN_FONT_SIZE, "theme", DEFAULT_SCROLLBACK));
        let _ = std::fs::remove_dir_all(dir);
    }
}
