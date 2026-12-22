//! The core of keyboard: the plugin's logic without the LiteAura host, used by
//! the lite-keyboard app. Detached from LiteAura's plugins/keyboard by
//! scripts/port-plugin.py; this copy is now Lite's own.
//!
//! `languages`, `prepare`, `store` and `suggest` come from the plugin.
//! `layouts` and `typist` are LiteAura's `web/js/keyboardLayouts.js`,
//! `keyboardSuggest.js` and the editing half of `keyboard.js`; `learned` and
//! `prefs` keep in files what LiteAura keeps in its database.

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub mod languages;
pub mod layouts;
pub mod learned;
pub mod prefs;
pub mod prepare;
pub mod store;
pub mod suggest;
pub mod typist;

/// `$XDG_DATA_HOME/lite/keyboard`, else `~/.local/share/lite/keyboard`.
pub fn data_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("lite")
        .join("keyboard")
}

/// Writes a file only the user can read, through a temporary file and a rename.
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let _ = std::fs::remove_file(&tmp);
    std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?.write_all(data)?;
    std::fs::rename(tmp, path)
}
