//! Public share links backed by a Lite-managed Gokapi server.
//!
//! Ported from LiteAura's `plugins/files/src/share`. Gokapi
//! (<https://github.com/Forceu/Gokapi>, AGPL-3) is never linked: Lite runs the
//! upstream release binaries as child processes, so nothing of its code ships
//! inside this GPL crate. Its web UI is never used either:
//!
//! * [`install`] downloads the pinned `gokapi` + `gokapi-cli` release assets
//!   and verifies their SHA-256 against the constants below.
//! * [`server`] bootstraps a headless instance (hand-written `config.json`,
//!   `--deployment-password` to create the super-admin, an API key inserted
//!   straight into Gokapi's SQLite) and publishes it through Tailscale Funnel
//!   on :8443 or a user-supplied public URL.
//! * [`gate`] is the only thing the public URL reaches: it forwards the
//!   download pages and nothing else.
//! * [`cli`] uploads through `gokapi-cli upload --json`.
//! * [`rest`] covers what the CLI cannot do: per-file metadata and delete.
//! * [`store`] records the shares in `files.db` (`file_shares`).
//! * [`theme`] writes the look of the public pages and the sender cards.
//! * [`e2e`] turns end-to-end encrypted links on, headlessly.
//!
//! Everything here is blocking: the window calls it from worker threads, the
//! share daemon (`lite-files --share-daemon`) from its own threads. LiteAura's
//! plugin runtime and routes became plain functions.

pub mod cli;
pub mod e2e;
pub mod gate;
pub mod install;
pub mod rest;
pub mod server;
pub mod store;
pub mod theme;

use std::path::{Path, PathBuf};

/// Gokapi server release the bootstrap format below was verified against
/// (`ConfigVersion` 22, `ApiKeys` schema). Bump only after re-checking
/// `server::config_json` and `server::insert_api_key` against the new tag.
pub const GOKAPI_VERSION: &str = "2.2.4";
/// CLI release published alongside [`GOKAPI_VERSION`].
pub const GOKAPI_CLI_VERSION: &str = "1.1.3";

/// A release asset: file name on the GitHub release and its SHA-256.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asset {
    pub name: &'static str,
    pub sha256: &'static str,
}

/// The server + CLI assets for this machine (LiteAura's pins), or `None` on an
/// architecture Lite does not install for (the user can still point
/// `GOKAPI_BIN` / `GOKAPI_CLI_BIN` at their own build).
pub fn assets_for_arch() -> Option<(Asset, Asset)> {
    match std::env::consts::ARCH {
        "x86_64" => Some((
            Asset { name: "gokapi-2.2.4_linux-amd64.zip", sha256: "51dbf724c94f8afa0b40fb1ef63a1fe418e7996e7b9536e1f0a5da695b8e18ef" },
            Asset { name: "gokapi-cli-1.1.3_linux-amd64.zip", sha256: "5bfa76c1dbfc9c9d4e4dcca535b7942db71672e3e06336bf6bdfebe654225f64" },
        )),
        "aarch64" => Some((
            Asset { name: "gokapi-2.2.4_linux-arm64.zip", sha256: "9f82cfb96fc48ac9bdfb94584dc6ba4648de1ac4fcd1276d2dd5a7e0f80398f7" },
            Asset { name: "gokapi-cli-1.1.3_linux-arm64.zip", sha256: "64cc187a55731bc3bde6d1a3b6c0c4517aa80437054f04e5abc3886f90344c86" },
        )),
        _ => None,
    }
}

/// Where the pinned release lives.
pub const RELEASE_URL: &str = "https://github.com/Forceu/Gokapi/releases/download/v2.2.4";

/// Download URL of a release asset under `base` (normally [`RELEASE_URL`]).
pub fn asset_url(base: &str, asset: &Asset) -> String {
    format!("{}/{}", base.trim_end_matches('/'), asset.name)
}

/// Root of all Gokapi state: binaries, config, data, logs.
///
/// `$XDG_DATA_HOME/lite/gokapi` (else `~/.local/share/lite/gokapi`);
/// `LITE_GOKAPI_DIR` overrides it.
pub fn state_dir() -> PathBuf {
    if let Some(p) = std::env::var_os("LITE_GOKAPI_DIR").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("XDG_DATA_HOME")
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::fs_util::os_home().join(".local/share"));
    base.join("lite").join("gokapi")
}

pub fn bin_dir() -> PathBuf {
    state_dir().join("bin")
}
pub fn config_dir() -> PathBuf {
    state_dir().join("config")
}
pub fn data_dir() -> PathBuf {
    state_dir().join("data")
}
pub fn tmp_dir() -> PathBuf {
    state_dir().join("tmp")
}
pub fn gokapi_config_path() -> PathBuf {
    config_dir().join("config.json")
}
pub fn gokapi_db_path() -> PathBuf {
    data_dir().join("gokapi.sqlite")
}
pub fn cli_config_path() -> PathBuf {
    state_dir().join("gokapi-cli.json")
}
/// Lite's own record of the instance (port, API key, public URL).
pub fn lite_state_path() -> PathBuf {
    state_dir().join("lite.json")
}
pub fn log_path() -> PathBuf {
    state_dir().join("gokapi.log")
}

/// `len` random characters from `[A-Za-z0-9]`, from the OS CSPRNG.
///
/// Rejection sampling keeps the distribution uniform (248 = 4 × 62).
pub fn random_alnum(len: usize) -> String {
    const CHARSET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut out = String::with_capacity(len);
    let mut buf = [0u8; 64];
    while out.len() < len {
        getrandom::getrandom(&mut buf).expect("OS random source unavailable");
        for b in buf {
            if out.len() == len {
                break;
            }
            if b < 248 {
                out.push(CHARSET[(b % 62) as usize] as char);
            }
        }
    }
    out
}

/// Write `contents` to `path` readable only by the owner (API keys and the
/// admin password live in these files).
pub fn write_private(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    f.write_all(contents)?;
    Ok(())
}

/// Read a JSON file, apply `edit`, write it back owner-only.
pub fn edit_json(path: &Path, edit: impl FnOnce(&mut serde_json::Value)) -> Result<(), String> {
    let raw = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    let mut v: serde_json::Value = serde_json::from_slice(&raw).map_err(|e| format!("parse {}: {e}", path.display()))?;
    edit(&mut v);
    write_private(path, &serde_json::to_vec_pretty(&v).unwrap_or_default()).map_err(|e| format!("write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn random_alnum_has_requested_length_and_charset() {
        let s = random_alnum(35);
        assert_eq!(s.len(), 35);
        assert!(s.chars().all(|c| c.is_ascii_alphanumeric()));
        assert_ne!(random_alnum(30), random_alnum(30));
    }

    #[test]
    fn asset_url_points_at_pinned_release() {
        let a = Asset { name: "x.zip", sha256: "" };
        assert_eq!(asset_url(RELEASE_URL, &a), "https://github.com/Forceu/Gokapi/releases/download/v2.2.4/x.zip");
        assert_eq!(asset_url("http://127.0.0.1:9/r/", &a), "http://127.0.0.1:9/r/x.zip");
    }

    /// The pins are LiteAura's (`packaging/gokapi.sh` there): same versions,
    /// same hashes.
    #[test]
    fn pins_match_liteaura() {
        assert!(RELEASE_URL.ends_with(&format!("/v{GOKAPI_VERSION}")));
        if std::env::consts::ARCH == "x86_64" {
            let (srv, cli) = assets_for_arch().unwrap();
            assert_eq!(srv.name, format!("gokapi-{GOKAPI_VERSION}_linux-amd64.zip"));
            assert_eq!(cli.name, format!("gokapi-cli-{GOKAPI_CLI_VERSION}_linux-amd64.zip"));
            assert_eq!(srv.sha256, "51dbf724c94f8afa0b40fb1ef63a1fe418e7996e7b9536e1f0a5da695b8e18ef");
            assert_eq!(cli.sha256, "5bfa76c1dbfc9c9d4e4dcca535b7942db71672e3e06336bf6bdfebe654225f64");
        }
    }
}
