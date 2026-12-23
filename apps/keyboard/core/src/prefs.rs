//! The keyboard's settings: `~/.config/lite/keyboard.json` (LiteAura's
//! `keyboard.settings` preference and its saved layout).

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::layouts;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// On: it runs with the session, has its button in the bar and opens when a
    /// text field takes the focus. Not chosen yet (`null`): on where there is a
    /// touch screen.
    pub enabled: Option<bool>,
    /// The layouts the language key goes through; empty: the defaults.
    pub layouts: Vec<String>,
    /// The layout typed with.
    pub layout: String,
    pub suggestions: bool,
    /// Space corrects a clear slip.
    pub autocorrect: bool,
    /// Languages whose dictionary was fetched without asking (once each: one
    /// the user deletes stays deleted).
    pub auto_downloaded: Vec<String>,
}

impl Default for Prefs {
    fn default() -> Prefs {
        Prefs { enabled: None, layouts: Vec::new(), layout: String::new(), suggestions: true, autocorrect: true, auto_downloaded: Vec::new() }
    }
}

pub fn path() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/tmp".into())).join(".config"));
    base.join("lite").join("keyboard.json")
}

impl Prefs {
    pub fn load() -> Prefs {
        std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        if let Ok(text) = serde_json::to_string_pretty(self) {
            if let Err(e) = crate::write_private(&path(), text.as_bytes()) {
                eprintln!("lite-keyboard: cannot save the settings: {e}");
            }
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled.unwrap_or_else(|| touch_screen("/proc/bus/input/devices"))
    }

    /// The layouts in use, never empty.
    pub fn enabled_layouts(&self, locale: &str) -> Vec<String> {
        layouts::clean(&self.layouts, locale)
    }

    /// The layout to type with: the saved one while it is in use, else the first.
    pub fn current(&self, locale: &str) -> &'static layouts::Layout {
        let list = self.enabled_layouts(locale);
        let code = list.iter().find(|c| **c == self.layout).unwrap_or(&list[0]);
        layouts::find(code).unwrap_or(&layouts::LAYOUTS[0])
    }

    /// Goes to the next layout in use.
    pub fn next_layout(&mut self, locale: &str) {
        let list = self.enabled_layouts(locale);
        let i = list.iter().position(|c| c == self.current(locale).code).unwrap_or(0);
        self.layout = list[(i + 1) % list.len()].clone();
    }

    /// Turns layout `code` on or off; one always stays.
    pub fn use_layout(&mut self, code: &str, on: bool, locale: &str) {
        let mut list = self.enabled_layouts(locale);
        if on && layouts::find(code).is_some() && !list.iter().any(|c| c == code) {
            list.push(code.to_string());
        } else if !on && list.len() > 1 {
            list.retain(|c| c != code);
        }
        self.layouts = list;
    }
}

/// Whether the kernel lists a touch screen: an input device touched directly
/// (`INPUT_PROP_DIRECT`, bit 1 of `PROP`) with absolute axes. Not a MacBook's
/// Touch Bar: it reports the same, but shows keys and no windows.
fn touch_screen(devices: &str) -> bool {
    std::fs::read_to_string(devices).is_ok_and(|t| has_touch_screen(&t))
}

fn has_touch_screen(devices: &str) -> bool {
    devices.split("\n\n").any(|d| {
        let bits = |tag: &str| {
            d.lines()
                .find_map(|l| l.strip_prefix("B: ")?.strip_prefix(tag))
                .and_then(|v| v.split_whitespace().last())
                .and_then(|v| u64::from_str_radix(v, 16).ok())
                .unwrap_or(0)
        };
        !d.contains("Touch Bar") && bits("PROP=") & 0b10 != 0 && bits("ABS=") & 0b11 == 0b11
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_and_unknown_settings_read_as_defaults() {
        assert_eq!(serde_json::from_str::<Prefs>("{}").unwrap(), Prefs::default());
        let p: Prefs = serde_json::from_str(r#"{"autocorrect":false,"later":1}"#).unwrap();
        assert!(!p.autocorrect && p.suggestions && p.enabled.is_none());
    }

    #[test]
    fn the_language_key_goes_round() {
        let mut p = Prefs::default();
        assert_eq!(p.current("it").code, "it");
        p.next_layout("it");
        assert_eq!(p.current("it").code, "en");
        p.next_layout("it");
        assert_eq!(p.current("it").code, "it");
        p.use_layout("fr", true, "it");
        assert_eq!(p.layouts, ["it", "en", "fr"]);
        p.use_layout("it", false, "it");
        assert_eq!(p.current("it").code, "en", "the layout in use was turned off");
        p.use_layout("en", false, "it");
        p.use_layout("fr", false, "it");
        assert_eq!(p.layouts, ["fr"], "one layout always stays");
    }

    #[test]
    fn finds_touch_screens() {
        let pad = "N: Name=\"SynPS/2 Synaptics TouchPad\"\nB: PROP=5\nB: EV=b\nB: ABS=660800011000003\n";
        let screen = "N: Name=\"ELAN Touchscreen\"\nB: PROP=2\nB: EV=b\nB: ABS=2608000 3\n";
        assert!(!has_touch_screen(pad));
        assert!(has_touch_screen(&format!("{pad}\n{screen}")));
        assert!(!has_touch_screen(""));
        let bar = "N: Name=\"Apple Inc. Touch Bar Display Touchpad\"\nB: PROP=2\nB: EV=b\nB: ABS=a60800000000003\n";
        assert!(!has_touch_screen(bar));
        assert!(has_touch_screen(&format!("{bar}\n{screen}")));
    }
}
