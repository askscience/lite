//! Where lite-voice keeps things.

use std::path::PathBuf;

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

/// `$XDG_CONFIG_HOME/lite`, else `~/.config/lite`.
pub fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("lite")
}

/// `~/.local/share/lite/voice` (`LITE_VOICE_DIR` moves it): the models.
pub fn data_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("LITE_VOICE_DIR") {
        return PathBuf::from(p);
    }
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("lite/voice")
}

/// `<data_dir>/vosk`: one folder per model.
pub fn vosk_dir() -> PathBuf {
    data_dir().join("vosk")
}

/// `$XDG_RUNTIME_DIR/lite` (the message sockets and state files).
pub fn runtime_dir() -> PathBuf {
    PathBuf::from(std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into())).join("lite")
}

/// The message socket of app `name` (the rule of `lite_ui::app::socket_path`).
pub fn socket(name: &str) -> PathBuf {
    runtime_dir().join(format!("{name}.sock"))
}

/// eSpeak NG's data: `LITE_VOICE_ESPEAK_DATA`, else
/// `<prefix>/share/lite/voice/espeak-ng-data` next to the binary's `bin/`,
/// the usual prefixes, the user's data folder, and in a development build
/// the native archive it was linked with.
pub fn espeak_data() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LITE_VOICE_ESPEAK_DATA") {
        return Some(PathBuf::from(p));
    }
    let mut c: Vec<PathBuf> = Vec::new();
    if let Some(prefix) = std::env::current_exe().ok().and_then(|e| e.parent()?.parent().map(|p| p.to_path_buf())) {
        c.push(prefix.join("share/lite/voice/espeak-ng-data"));
    }
    c.push(PathBuf::from("/usr/share/lite/voice/espeak-ng-data"));
    c.push(PathBuf::from("/usr/local/share/lite/voice/espeak-ng-data"));
    c.push(data_dir().join("espeak-ng-data"));
    if let Some(d) = option_env!("LITE_VOICE_NATIVE_DIR") {
        c.push(PathBuf::from(d).join("share/espeak-ng-data"));
    }
    c.into_iter().find(|p| p.join("phontab").is_file())
}
