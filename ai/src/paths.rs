//! Where lite-ai keeps its files.
//!
//! - `$XDG_CONFIG_HOME/lite/ai.json` (`~/.config/lite/ai.json`), mode 0600:
//!   the assistant's setup and the saved setups, API keys included.
//! - `$XDG_DATA_HOME/lite/<what>` (`~/.local/share/lite/ollama`,
//!   `~/.local/share/lite/strata`): the private Ollama, the local model.
//! - `$XDG_RUNTIME_DIR/lite/<name>.sock`: the message sockets (the same place
//!   lite-ui's app runtime uses, so `lite_ui::app::send` reaches them too).

use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub fn home() -> PathBuf {
    std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"))
}

/// `$XDG_CONFIG_HOME/lite`, else `~/.config/lite`.
pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".config"))
        .join("lite")
}

/// The AI settings: `LITE_AI_CONFIG`, else `<config_dir>/ai.json`.
pub fn config_file() -> PathBuf {
    std::env::var_os("LITE_AI_CONFIG").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| config_dir().join("ai.json"))
}

/// The chat's own settings, which held the endpoint before lite-ai.
pub fn chat_conf() -> PathBuf {
    config_dir().join("chat.conf")
}

/// `$XDG_DATA_HOME/lite/<what>`, else `~/.local/share/lite/<what>`.
pub fn data_dir(what: &str) -> PathBuf {
    xdg_data().join("lite").join(what)
}

/// `$XDG_DATA_HOME`, else `~/.local/share`.
pub fn xdg_data() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".local/share"))
}

/// The message socket of `name` (`$XDG_RUNTIME_DIR/lite/<name>.sock`).
pub fn socket(name: &str) -> PathBuf {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(dir).join("lite").join(format!("{name}.sock"))
}

/// Writes `data` to `path` readable by its owner only (0600), through a
/// temporary file and a rename, so a crash never leaves half a file and the
/// data is never readable by others, not even for a moment.
pub fn write_private(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let res = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut f| {
            f.write_all(data)?;
            f.sync_all()
        })
        .and_then(|_| std::fs::rename(&tmp, path));
    if res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    res
}
