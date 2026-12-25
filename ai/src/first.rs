//! What a new account starts with: the installer asks it, the first sign-in does it.
//!
//! The installer has no place to download gigabytes to (the live session is in memory), so
//! it leaves the choices in the new account's `~/.config/lite/first-ai.json`. The session
//! runs `lite-settings first-ai` when that file is there: it sets the choices, waits for the
//! internet, starts the downloads and takes away what was started. What did not start is
//! still in the file at the next sign-in.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// The file, in `~/.config/lite`.
pub const FILE: &str = "first-ai.json";
/// The word of `lite-settings` for it.
pub const COMMAND: &str = "first-ai";

/// Who answers in the chat.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Assistant {
    /// Not chosen: Settings has it.
    #[default]
    Later,
    /// No AI at all.
    Off,
    /// A service on the internet: Settings opens on it, for the key.
    Online,
    /// Ollama, on this computer.
    Ollama,
    /// Qwen4 on the Strata engine, on this computer ([`crate::strata_install`]).
    Strata,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct First {
    pub assistant: Assistant,
    /// Speech recognition without the internet, in the account's language.
    pub listen: bool,
    /// Qwen3-TTS.
    pub speak: bool,
    /// YuE2 writes songs for Studio.
    pub songs: bool,
}

impl First {
    /// Whether the first sign-in has something to do.
    pub fn waits(&self) -> bool {
        matches!(self.assistant, Assistant::Online | Assistant::Ollama | Assistant::Strata) || self.listen || self.speak || self.songs
    }
}

pub fn path() -> PathBuf {
    crate::paths::config_dir().join(FILE)
}

pub fn load() -> Option<First> {
    serde_json::from_slice(&std::fs::read(path()).ok()?).ok()
}

/// Keeps what is still to do; no file when nothing is.
pub fn save(first: &First) -> std::io::Result<()> {
    if first.waits() {
        std::fs::write(path(), serde_json::to_vec(first)?)
    } else {
        std::fs::remove_file(path())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_older_or_newer_file_is_read() {
        let f: First = serde_json::from_str(r#"{"assistant":"ollama","speak":true,"new":1}"#).unwrap();
        assert_eq!(f, First { assistant: Assistant::Ollama, speak: true, ..First::default() });
        assert!(f.waits());
        assert!(!First::default().waits() && !First { assistant: Assistant::Off, ..First::default() }.waits());
    }
}
