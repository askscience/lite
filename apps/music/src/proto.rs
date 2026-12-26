//! The player's side of the bus, shared by the window, the widgets, the MCP
//! server and other apps: the commands sent to `lite-music-player`, the
//! state it publishes (`player <json>`), and the files it keeps.
//!
//! The messages are listed in `docs/messages.md` (lite-music-player).

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The player's bus name.
pub const PLAYER: &str = "lite-music-player";
/// Apps the player always tells about a change.
pub const LISTENERS: [&str; 4] = ["lite-music", "lite-music-widgets", "lite-dock", "lite-touchbar"];
/// A datagram is at most 8 KB: a longer payload goes through a file.
const INLINE_MAX: usize = 7000;

/// Sends `cmd` to the player, starting it (`lite-music --player <cmd>`)
/// when it is not running.
pub fn send(cmd: &str) {
    if lite_ui::app::send(PLAYER, cmd) {
        return;
    }
    let exe = std::env::current_exe().ok().filter(|p| p.file_name().is_some_and(|n| n == "lite-music")).map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| "lite-music".into());
    let _ = std::process::Command::new("sh").arg("-c").arg(r#"setsid "$0" --player "$1" >/dev/null 2>&1 &"#).arg(exe).arg(cmd).status();
}

/// `verb <json>`, or `verb @<file>` when the JSON is too long for a datagram.
pub fn send_json(verb: &str, v: &Value) {
    let text = v.to_string();
    if text.len() <= INLINE_MAX {
        return send(&format!("{verb} {text}"));
    }
    let dir = runtime_dir();
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("music-{}-{}.json", std::process::id(), now_ms()));
    if std::fs::write(&path, text).is_ok() {
        send(&format!("{verb} @{}", path.display()));
    }
}

/// The argument of `verb <json>` or `verb @<file>` (the file is removed).
pub fn json_arg(arg: &str) -> Option<Value> {
    let arg = arg.trim();
    if let Some(p) = arg.strip_prefix('@') {
        let path = PathBuf::from(p);
        // Only our own hand-off files.
        if !path.starts_with(runtime_dir()) {
            return None;
        }
        let text = std::fs::read_to_string(&path).ok();
        let _ = std::fs::remove_file(&path);
        return serde_json::from_str(&text?).ok();
    }
    serde_json::from_str(arg).ok()
}

pub fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("lite")
}

/// The state as last published, for one-off readers.
pub fn state_path() -> PathBuf {
    runtime_dir().join("music-player.json")
}

/// The queue (items only; written when it changes).
pub fn queue_path() -> PathBuf {
    lite_core::paths::data_dir("music").join("queue.json")
}

/// Where in the queue, volume, modes (written on changes and every 30 s).
pub fn session_path() -> PathBuf {
    lite_core::paths::data_dir("music").join("player.json")
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// What the player publishes on every change.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlayerState {
    /// `playing`, `paused`, `loading` or `stopped`.
    pub state: String,
    /// `track` (the library or Discover), `stream` (a URL: a podcast) or `station`.
    pub kind: String,
    pub track_id: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub station: String,
    pub stationuuid: String,
    /// A station's in-stream title (artist - song).
    pub stream_title: String,
    /// A local file (`/...`) or an `https://` URL.
    pub cover: String,
    pub position: f64,
    pub duration: f64,
    /// When `position` was taken (ms since the epoch): a listener moves the
    /// bar on its own while playing.
    pub at: u64,
    pub live: bool,
    /// 0 to 100.
    pub volume: u32,
    pub muted: bool,
    pub shuffle: bool,
    /// `off`, `all` or `one`.
    pub repeat: String,
    pub index: usize,
    pub length: usize,
    /// Moves when the queue's items change (read `queue.json` again).
    pub queue_gen: u64,
    pub favorite: bool,
    pub error: String,
}

impl PlayerState {
    pub fn parse(text: &str) -> Option<PlayerState> {
        serde_json::from_str(text).ok()
    }

    /// The last state published, if the player ran this session.
    pub fn read() -> Option<PlayerState> {
        PlayerState::parse(&std::fs::read_to_string(state_path()).ok()?)
    }

    pub fn playing(&self) -> bool {
        self.state == "playing"
    }

    pub fn active(&self) -> bool {
        matches!(self.state.as_str(), "playing" | "paused" | "loading")
    }

    /// The position now, moved on from `at` while playing.
    pub fn position_now(&self) -> f64 {
        let mut p = self.position;
        if self.playing() {
            p += now_ms().saturating_sub(self.at) as f64 / 1000.0;
        }
        if self.duration > 0.0 {
            p = p.min(self.duration);
        }
        p.max(0.0)
    }

    /// The line under the title: the artist, or for a station its song.
    pub fn subtitle(&self) -> String {
        if self.kind == "station" {
            if self.stream_title.is_empty() {
                self.station.clone()
            } else {
                self.stream_title.clone()
            }
        } else {
            self.artist.clone()
        }
    }
}

/// One entry of the queue.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Unique in the queue (the same track may be there twice).
    pub u: u64,
    /// A track of the store (a file or a stored Discover row).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// Or a URL with what to show for it (a podcast episode).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub artist: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub album: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cover: String,
}

/// `queue.json`: the entries in play order.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct QueueFile {
    pub gen: u64,
    pub items: Vec<Entry>,
    /// The order before shuffle was turned on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unshuffled: Option<Vec<u64>>,
}

impl QueueFile {
    pub fn read() -> QueueFile {
        std::fs::read_to_string(queue_path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn position_moves_only_while_playing() {
        let mut s = PlayerState { state: "playing".into(), position: 10.0, duration: 200.0, at: now_ms() - 2000, ..Default::default() };
        assert!((s.position_now() - 12.0).abs() < 0.2);
        s.state = "paused".into();
        assert_eq!(s.position_now(), 10.0);
        s.state = "playing".into();
        s.at = now_ms() - 1_000_000;
        assert_eq!(s.position_now(), 200.0);
    }

    #[test]
    fn json_args_inline_and_files() {
        assert_eq!(json_arg(r#"{"a":1}"#).unwrap()["a"], 1);
        assert!(json_arg("@/etc/passwd").is_none());
        let dir = runtime_dir();
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(format!("music-test-{}.json", std::process::id()));
        std::fs::write(&p, r#"{"b":2}"#).unwrap();
        assert_eq!(json_arg(&format!("@{}", p.display())).unwrap()["b"], 2);
        assert!(!p.exists());
    }
}
