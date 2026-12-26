//! Ollama, the same way on every distro.
//!
//! - **The machine's Ollama.** When something answers on the configured URL
//!   (`http://127.0.0.1:11434`) and it is not Lite's own supervisor, it is
//!   used as it is: models listed (`/api/tags`), deleted (`/api/delete`).
//! - **A private copy.** Otherwise Lite runs `ollama serve` itself, as the
//!   user, supervised by `lite-settings --ollama-daemon` ([`daemon`]): the
//!   official Linux release (pinned version, pinned SHA-256, [`install`])
//!   unpacked into `~/.local/share/lite/ollama` (`LITE_OLLAMA_DIR` moves
//!   it), or an `ollama` program already on `PATH` that no service runs. Its
//!   models stay in the same folder. It is started when a chat needs it and
//!   stops by itself once no model has been loaded for the idle time.
//!
//! No package manager and no init system is involved. Nothing here loads or
//! downloads a model: deleting one unloads it first only when Ollama says it
//! is loaded (`/api/ps`).

pub mod daemon;
#[cfg(feature = "net")]
pub mod install;

use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;

use crate::http;
use crate::machine::Unfit;
use crate::url::Url;

/// The pinned release of the private copy.
pub const VERSION: &str = "0.40.25";

/// One official archive: Go's name for the processor, its SHA-256 and size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Asset {
    pub arch: &'static str,
    pub sha256: &'static str,
    pub size: u64,
}

const ASSETS: [Asset; 2] = [
    Asset { arch: "amd64", sha256: "48dae470e2cf4a5d42d36dcf8a9364facef4bd277bf2a7a5e7518a9991d4ef99", size: 1_756_992_961 },
    Asset { arch: "arm64", sha256: "cdc2e8b70f6550fc42979eafc2dc1b8d1d2ed9343f430660696bb0a81027c373", size: 1_822_796_688 },
];

/// The archive for a Rust `target_arch` name.
pub fn asset_for(rust_arch: &str) -> Option<Asset> {
    let go = match rust_arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        _ => return None,
    };
    ASSETS.iter().copied().find(|a| a.arch == go)
}

/// This machine's archive.
pub fn asset() -> Option<Asset> {
    asset_for(std::env::consts::ARCH)
}

const T: Duration = Duration::from_secs(3);

/// The private copy's folder: `LITE_OLLAMA_DIR`, else `~/.local/share/lite/ollama`.
pub fn root() -> PathBuf {
    std::env::var_os("LITE_OLLAMA_DIR").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| crate::paths::data_dir("ollama"))
}

/// The private copy's files.
#[derive(Clone, Debug)]
pub struct Layout {
    pub root: PathBuf,
}

impl Layout {
    pub fn new(root: PathBuf) -> Layout {
        Layout { root }
    }

    pub fn here() -> Layout {
        Layout::new(root())
    }

    /// The unpacked release (`bin/ollama`, `lib/ollama/`).
    pub fn dist(&self) -> PathBuf {
        self.root.join("dist")
    }

    pub fn binary(&self) -> PathBuf {
        self.dist().join("bin/ollama")
    }

    pub fn models(&self) -> PathBuf {
        self.root.join("models")
    }

    pub fn log(&self) -> PathBuf {
        self.root.join("ollama.log")
    }

    /// The version of the downloaded copy, when there is one.
    pub fn installed_version(&self) -> Option<String> {
        if !self.binary().is_file() {
            return None;
        }
        let v = std::fs::read_to_string(self.dist().join("VERSION")).ok()?;
        Some(v.trim().to_string()).filter(|v| !v.is_empty())
    }
}

/// Search `PATH` for a program.
pub fn which(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).map(|d| d.join(name)).find(|p| p.is_file())
}

/// The program Lite would run: its downloaded copy, else an `ollama` on `PATH`.
pub fn program(layout: &Layout) -> Option<PathBuf> {
    Some(layout.binary()).filter(|p| p.is_file()).or_else(|| which("ollama"))
}

/// Why the official release cannot be downloaded for this machine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NoDownload {
    /// No release for this processor (only x86-64 and ARM64 have one).
    Arch,
    /// The release is linked against the GNU C library, which is missing (musl).
    Glibc,
}

/// The GNU C library's loader for this processor is there (also through
/// musl's gcompat).
pub fn has_glibc() -> bool {
    let loader = match std::env::consts::ARCH {
        "x86_64" => "/lib64/ld-linux-x86-64.so.2",
        "aarch64" => "/lib/ld-linux-aarch64.so.1",
        _ => return false,
    };
    std::path::Path::new(loader).exists()
}

/// `None` when the official release runs here.
pub fn no_download() -> Option<NoDownload> {
    if !matches!(std::env::consts::ARCH, "x86_64" | "aarch64") {
        return Some(NoDownload::Arch);
    }
    if !has_glibc() {
        return Some(NoDownload::Glibc);
    }
    None
}

/// What Settings shows of Ollama.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Status {
    pub url: String,
    /// Something answers on the URL.
    pub answering: bool,
    /// The version it says.
    pub version: Option<String>,
    /// Lite's supervisor runs (the server answering is Lite's own).
    pub ours: bool,
    /// The URL is this machine (Lite can start Ollama there).
    pub local: bool,
    /// What Lite would run: the downloaded copy or an `ollama` on `PATH`.
    pub program: Option<PathBuf>,
    /// The downloaded copy's version.
    pub private_version: Option<String>,
    /// Why the release cannot be downloaded here.
    pub no_download: Option<NoDownload>,
    /// Why local models are not offered on this machine at all.
    pub unfit: Option<Unfit>,
}

impl Status {
    /// Lite may offer to download the release.
    pub fn can_install(&self) -> bool {
        self.local && !self.answering && self.program.is_none() && self.no_download.is_none() && self.unfit.is_none()
    }

    /// Lite may start the server (it has a program and nothing answers).
    pub fn can_start(&self) -> bool {
        self.local && !self.answering && self.program.is_some() && self.unfit.is_none()
    }
}

/// Reads the state of Ollama at `url` (blocks for a loopback probe, a few
/// milliseconds; up to 3 s for a host that does not answer).
pub fn status(url: &str, layout: &Layout, unfit: Option<Unfit>) -> Status {
    let base = url.trim().trim_end_matches('/').to_string();
    let version = version(&base);
    let local = Url::parse(&base).is_some_and(|u| u.is_loopback());
    Status {
        answering: version.is_some() || http::answers(&format!("{base}/api/tags"), T),
        version,
        ours: local && daemon::running(),
        local,
        program: program(layout),
        private_version: layout.installed_version(),
        no_download: no_download(),
        unfit,
        url: base,
    }
}

/// `GET /api/version`.
pub fn version(base: &str) -> Option<String> {
    let v = http::get_json(&format!("{base}/api/version"), "", T).ok()?;
    v.get("version").and_then(|v| v.as_str()).map(str::to_string)
}

/// The models Ollama has (`/api/tags`), by name.
pub fn models(base: &str) -> Result<Vec<String>, String> {
    let v = http::get_json(&format!("{}/api/tags", base.trim_end_matches('/')), "", T)?;
    Ok(v.get("models").and_then(|m| m.as_array()).map(|a| a.iter().filter_map(|m| m.get("name").and_then(|n| n.as_str()).map(str::to_string)).collect()).unwrap_or_default())
}

/// The models loaded in memory now (`/api/ps`).
pub fn loaded(base: &str) -> Vec<String> {
    http::get_json(&format!("{}/api/ps", base.trim_end_matches('/')), "", T)
        .ok()
        .and_then(|v| v.get("models").and_then(|m| m.as_array()).map(|a| a.iter().filter_map(|m| m.get("name").and_then(|n| n.as_str()).map(str::to_string)).collect()))
        .unwrap_or_default()
}

/// A model name Ollama could have.
pub fn valid_name(name: &str) -> bool {
    let n = name.trim();
    !n.is_empty() && n.len() <= 200 && !n.chars().any(|c| c.is_control())
}

/// Takes a loaded model out of memory (one that is not loaded would be loaded first).
pub fn unload(base: &str, name: &str) {
    let _ = http::post_json(&format!("{}/api/generate", base.trim_end_matches('/')), "", &serde_json::json!({ "model": name, "keep_alive": 0 }), Duration::from_secs(60));
}

/// Removes a model from Ollama to free the disk. When it is loaded it is
/// unloaded first (`keep_alive: 0`); a model that is not loaded is never
/// touched by that request, so nothing is loaded by a delete.
pub fn delete(base: &str, name: &str) -> Result<(), String> {
    let name = name.trim();
    if !valid_name(name) {
        return Err("invalid model name".into());
    }
    let base = base.trim_end_matches('/');
    if loaded(base).iter().any(|m| m == name) {
        unload(base, name);
    }
    let body = serde_json::json!({ "model": name }).to_string();
    let r = http::request("DELETE", &format!("{base}/api/delete"), "", Some(body.as_bytes()), Duration::from_secs(60)).map_err(|e| format!("Ollama did not answer: {e}"))?;
    match r.status {
        s if (200..300).contains(&s) => Ok(()),
        404 => Err("model not found".into()),
        s => Err(format!("Ollama refused the delete ({s})")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Server;

    #[test]
    fn lists_and_deletes_without_loading() {
        let s = Server::start(vec![
            ("GET /api/version", 200, r#"{"version":"0.40.25"}"#.into()),
            ("GET /api/tags", 200, r#"{"models":[{"name":"llama3.2:latest"},{"name":"qwen3:8b"}]}"#.into()),
            ("GET /api/ps", 200, r#"{"models":[{"name":"qwen3:8b"}]}"#.into()),
            ("POST /api/generate", 200, "{}".into()),
            ("DELETE /api/delete", 200, "".into()),
        ]);
        assert_eq!(version(&s.url()).as_deref(), Some("0.40.25"));
        assert_eq!(models(&s.url()).unwrap(), ["llama3.2:latest", "qwen3:8b"]);
        // Not loaded: deleted, never sent to /api/generate.
        delete(&s.url(), "llama3.2:latest").unwrap();
        assert!(!s.requests().iter().any(|(r, _)| r == "POST /api/generate"));
        // Loaded: unloaded with keep_alive 0, then deleted.
        delete(&s.url(), "qwen3:8b").unwrap();
        let reqs = s.requests();
        let gen = reqs.iter().find(|(r, _)| r == "POST /api/generate").unwrap();
        assert!(gen.1.contains("\"keep_alive\":0") && !gen.1.contains("prompt"));
        s.set("DELETE /api/delete", 404, "{}");
        assert_eq!(delete(&s.url(), "gone").unwrap_err(), "model not found");
        assert!(delete(&s.url(), "a\nb").is_err());
    }

    #[test]
    fn status_of_a_machine_ollama() {
        let s = Server::start(vec![("GET /api/version", 200, r#"{"version":"0.40.21"}"#.into())]);
        let dir = tempfile::tempdir().unwrap();
        let st = status(&s.url(), &Layout::new(dir.path().into()), None);
        assert!(st.answering && st.local && !st.ours && !st.can_install() && !st.can_start());
        assert_eq!(st.version.as_deref(), Some("0.40.21"));
        // Nobody answers here and Lite has a program: it may start it, not download.
        std::fs::create_dir_all(dir.path().join("dist/bin")).unwrap();
        std::fs::write(dir.path().join("dist/bin/ollama"), "").unwrap();
        let st = status("http://127.0.0.1:1", &Layout::new(dir.path().into()), None);
        assert!(st.local && !st.answering && st.can_start() && !st.can_install());
        let st = status("http://127.0.0.1:1", &Layout::new(dir.path().into()), Some(crate::machine::Unfit::Slow));
        assert!(!st.can_start());
    }

    #[test]
    fn the_downloaded_copy_says_its_version() {
        let dir = tempfile::tempdir().unwrap();
        let l = Layout::new(dir.path().into());
        assert_eq!(l.installed_version(), None);
        std::fs::create_dir_all(l.binary().parent().unwrap()).unwrap();
        std::fs::write(l.binary(), "#!/bin/sh\n").unwrap();
        std::fs::write(l.dist().join("VERSION"), "0.40.25\n").unwrap();
        assert_eq!(l.installed_version().as_deref(), Some("0.40.25"));
        assert_eq!(program(&l), Some(l.binary()));
    }
}
