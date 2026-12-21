//! Where the private (user-level) Tailscale lives, and the assistant's saved
//! choices. Every path is under one root the app picks, so two programs that
//! agree on the root (LiteAura's server and its Files plugin) find the same
//! daemon.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::types::Mode;

/// Unix socket paths are limited to 108 bytes (`sun_path`), less the NUL.
const SOCKET_PATH_MAX: usize = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layout {
    root: PathBuf,
}

impl Layout {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The downloaded `tailscale` and `tailscaled`, plus a `VERSION` file.
    pub fn bin_dir(&self) -> PathBuf {
        self.root.join("bin")
    }

    pub fn cli_bin(&self) -> PathBuf {
        self.bin_dir().join("tailscale")
    }

    pub fn daemon_bin(&self) -> PathBuf {
        self.bin_dir().join("tailscaled")
    }

    /// `tailscaled --statedir`: node key, prefs, certificates.
    pub fn state_dir(&self) -> PathBuf {
        self.root.join("state")
    }

    /// `TS_LOGS_DIR`: without it a user daemon picks `/var/lib/tailscale`
    /// when a system daemon created it, and cannot write there.
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// The daemon's stderr, rotated at 1 MB.
    pub fn log_file(&self) -> PathBuf {
        self.root.join("tailscaled.log")
    }

    pub fn pid_file(&self) -> PathBuf {
        self.root.join("tailscaled.pid")
    }

    pub fn settings_file(&self) -> PathBuf {
        self.root.join("assist.json")
    }

    /// The private daemon's socket: in the root when the path fits a unix
    /// socket address, otherwise a short name in `$XDG_RUNTIME_DIR` (or
    /// `/tmp`) derived from the root, so every reader computes the same one.
    pub fn socket(&self) -> PathBuf {
        let inside = self.root.join("tailscaled.sock");
        if inside.as_os_str().len() <= SOCKET_PATH_MAX {
            return inside;
        }
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|d| d.is_absolute())
            .unwrap_or_else(|| PathBuf::from("/tmp"));
        dir.join(format!("tsassist-{:016x}.sock", fnv1a(self.root.as_os_str().as_encoded_bytes())))
    }

    pub fn load_settings(&self) -> Settings {
        std::fs::read(self.settings_file())
            .ok()
            .and_then(|raw| serde_json::from_slice(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save_settings(&self, settings: &Settings) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.root)?;
        let tmp = self.root.join("assist.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(settings).unwrap_or_default())?;
        std::fs::rename(tmp, self.settings_file())
    }
}

/// The assistant's saved choices (`assist.json`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// `Some(User)` once the user chose the private daemon; `None` = use the
    /// system daemon when one runs, the private one otherwise.
    #[serde(default)]
    pub mode: Option<Mode>,
    /// Start the private daemon with the app.
    #[serde(default)]
    pub run: bool,
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_root_keeps_socket_inside() {
        let l = Layout::new("/home/u/.shiny/tailscale");
        assert_eq!(l.socket(), PathBuf::from("/home/u/.shiny/tailscale/tailscaled.sock"));
    }

    #[test]
    fn long_root_moves_socket_out() {
        let l = Layout::new(format!("/home/{}/x", "a".repeat(120)));
        let s = l.socket();
        assert!(s.as_os_str().len() <= SOCKET_PATH_MAX);
        assert_eq!(s, l.socket(), "stable");
        assert!(s.file_name().unwrap().to_str().unwrap().starts_with("tsassist-"));
    }

    #[test]
    fn settings_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let l = Layout::new(dir.path().join("ts"));
        assert_eq!(l.load_settings(), Settings::default());
        let s = Settings { mode: Some(Mode::User), run: true };
        l.save_settings(&s).unwrap();
        assert_eq!(l.load_settings(), s);
    }
}
