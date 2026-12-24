//! What the user chose: `~/.config/lite/sync.json` (0600). Only the service writes it;
//! everything is off until it says otherwise.

use std::collections::BTreeSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// How computers that are not on the same network find a way to each other.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Net {
    /// They do not: only the local network, nothing leaves it.
    #[default]
    Local,
    /// Through iroh's public relays.
    Public,
    /// Through a relay of the user's ([`Config::relay`]).
    Own,
}

impl Net {
    pub const ALL: [Net; 3] = [Net::Local, Net::Public, Net::Own];

    pub fn id(self) -> &'static str {
        match self {
            Net::Local => "local",
            Net::Public => "public",
            Net::Own => "own",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub on: bool,
    /// This computer's name for the others; empty: the host's.
    pub name: String,
    /// What this computer shares and takes ([`crate::items::ITEMS`]).
    pub items: BTreeSet<String>,
    pub net: Net,
    pub relay: String,
}

/// The longest name of a computer.
pub const NAME_MAX: usize = 40;

/// A name that is fit to be shown: one line, no control characters, not too long.
pub fn clean_name(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control() && !matches!(*c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}')).take(NAME_MAX).collect();
    s.trim().to_string()
}

/// A relay's address as it is kept: https, or http on one's own network for tests.
pub fn clean_relay(s: &str) -> Option<String> {
    let s = s.trim();
    let s = if s.contains("://") { s.to_string() } else { format!("https://{s}") };
    let host = s.strip_prefix("https://").or_else(|| s.strip_prefix("http://"))?;
    let good = !host.is_empty() && host.len() < 250 && !host.starts_with([':', '/']) && host.bytes().all(|b| b.is_ascii_alphanumeric() || b".-:/[]_".contains(&b));
    good.then_some(s)
}

impl Config {
    pub fn load(path: &Path) -> Config {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn text(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }

    /// The name shown to the others.
    pub fn shown_name(&self) -> String {
        let host = || std::fs::read_to_string("/proc/sys/kernel/hostname").map(|h| clean_name(&h)).unwrap_or_default();
        [clean_name(&self.name), host()].into_iter().find(|n| !n.is_empty()).unwrap_or_else(|| "Lite".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_off_at_first() {
        let c: Config = serde_json::from_str("{}").unwrap();
        assert!(!c.on && c.items.is_empty() && c.net == Net::Local);
        let c = Config { on: true, net: Net::Own, relay: "https://relay.example".into(), items: ["themes".to_string()].into(), ..c };
        assert_eq!(serde_json::from_str::<Config>(&c.text()).unwrap(), c);
    }

    #[test]
    fn names_and_addresses_are_cleaned() {
        assert_eq!(clean_name(" Net\nbook\u{202e}x "), "Netbookx");
        assert_eq!(clean_name(&"é".repeat(99)).chars().count(), NAME_MAX);
        assert_eq!(clean_relay(" relay.example ").as_deref(), Some("https://relay.example"));
        assert_eq!(clean_relay("http://127.0.0.1:3340").as_deref(), Some("http://127.0.0.1:3340"));
        for bad in ["", "ftp://x", "https://", "a b", "x\"y"] {
            assert_eq!(clean_relay(bad), None, "{bad}");
        }
    }
}
