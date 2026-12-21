//! Locating and installing the `gokapi` / `gokapi-cli` binaries.
//!
//! Lookup order:
//! 1. the `GOKAPI_BIN` / `GOKAPI_CLI_BIN` overrides;
//! 2. copies downloaded into [`super::bin_dir`];
//! 3. `PATH`.
//!
//! The pinned copies win over `PATH` because the headless bootstrap depends on
//! Gokapi's internal formats for the exact release in [`super::GOKAPI_VERSION`].
//!
//! [`install`] fetches the release zips, checks their SHA-256 against the
//! constants in `share/mod.rs` before anything is written, and extracts the
//! single binary in each. It blocks: the window runs it on a worker thread and
//! shows the progress it reports.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::{asset_url, assets_for_arch, bin_dir, Asset, RELEASE_URL};

pub const SERVER_NAME: &str = "gokapi";
pub const CLI_NAME: &str = "gokapi-cli";
/// A release zip bigger than this is refused (the real ones are ~25 MB).
const MAX_ZIP: u64 = 200 * 1024 * 1024;

/// Resolve a binary: env override, downloaded, then `PATH`.
fn locate(env_key: &str, name: &str) -> Option<PathBuf> {
    if let Some(v) = std::env::var_os(env_key).filter(|v| !v.is_empty()) {
        let p = PathBuf::from(v);
        return p.is_file().then_some(p);
    }
    Some(bin_dir().join(name)).filter(|p| p.is_file()).or_else(|| which(name))
}

/// Search `PATH` for a bare binary name.
pub fn which(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths).map(|dir| dir.join(name)).find(|cand| cand.is_file())
}

pub fn server_bin() -> Option<PathBuf> {
    locate("GOKAPI_BIN", SERVER_NAME)
}

pub fn cli_bin() -> Option<PathBuf> {
    locate("GOKAPI_CLI_BIN", CLI_NAME)
}

/// Both binaries are there.
pub fn installed() -> bool {
    server_bin().is_some() && cli_bin().is_some()
}

/// Where an install is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Download,
    Verify,
}

/// One progress report of [`install`]: asset `index` of `count`, bytes so far.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Progress {
    pub index: usize,
    pub count: usize,
    pub phase: Phase,
    pub done: u64,
    /// 0 when the server sent no length.
    pub total: u64,
}

impl Progress {
    /// The whole install's progress, 0..=1.
    pub fn fraction(&self) -> f32 {
        let part = match self.phase {
            Phase::Verify => 1.0,
            Phase::Download if self.total > 0 => (self.done as f32 / self.total as f32).min(1.0),
            Phase::Download => 0.0,
        };
        ((self.index as f32 + part) / self.count.max(1) as f32).clamp(0.0, 1.0)
    }
}

/// Download, verify and install the pinned release for this machine into
/// [`super::bin_dir`]. Blocks until done.
pub fn install(progress: &mut dyn FnMut(Progress)) -> Result<(), String> {
    let Some((srv, cli)) = assets_for_arch() else {
        return Err(format!("no Gokapi build is installed automatically for {}; set GOKAPI_BIN and GOKAPI_CLI_BIN", std::env::consts::ARCH));
    };
    let base = std::env::var("LITE_GOKAPI_RELEASE_URL").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| RELEASE_URL.to_string());
    install_assets(&base, &[(srv, SERVER_NAME), (cli, CLI_NAME)], &bin_dir(), progress)
}

/// [`install`] with the release location, the assets and the folder given
/// (the tests serve a fixture release from loopback).
pub fn install_assets(base: &str, assets: &[(Asset, &str)], dir: &Path, progress: &mut dyn FnMut(Progress)) -> Result<(), String> {
    let count = assets.len();
    for (index, (asset, bin_name)) in assets.iter().enumerate() {
        let bytes = download(&asset_url(base, asset), asset.name, &mut |done, total| {
            progress(Progress { index, count, phase: Phase::Download, done, total });
        })?;
        progress(Progress { index, count, phase: Phase::Verify, done: 0, total: 0 });
        verify_and_extract(&bytes, asset, bin_name, &dir.join(bin_name))?;
    }
    Ok(())
}

fn download(url: &str, name: &str, progress: &mut dyn FnMut(u64, u64)) -> Result<Vec<u8>, String> {
    crate::actions::block_on(async {
        let client = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(20))
            .timeout(Duration::from_secs(1800))
            .user_agent("lite-files")
            .build()
            .map_err(|e| e.to_string())?;
        let mut resp = client.get(url).send().await.map_err(|e| format!("download {name}: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("download {name}: HTTP {}", resp.status()));
        }
        let total = resp.content_length().unwrap_or(0);
        if total > MAX_ZIP {
            return Err(format!("download {name}: too large ({total} bytes)"));
        }
        let mut bytes = Vec::with_capacity(total as usize);
        progress(0, total);
        while let Some(chunk) = resp.chunk().await.map_err(|e| format!("download {name}: {e}"))? {
            bytes.extend_from_slice(&chunk);
            if bytes.len() as u64 > MAX_ZIP {
                return Err(format!("download {name}: too large"));
            }
            progress(bytes.len() as u64, total);
        }
        Ok(bytes)
    })
}

/// Check the zip's SHA-256, then extract `bin_name` atomically to `dest`.
pub fn verify_and_extract(bytes: &[u8], asset: &Asset, bin_name: &str, dest: &Path) -> Result<(), String> {
    let digest = sha256_hex(bytes);
    if digest != asset.sha256 {
        return Err(format!("checksum mismatch for {}: expected {}, got {digest}", asset.name, asset.sha256));
    }
    let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|e| format!("{}: not a zip: {e}", asset.name))?;
    let mut entry = archive.by_name(bin_name).map_err(|_| format!("{} does not contain {bin_name}", asset.name))?;
    let mut data = Vec::with_capacity(entry.size() as usize);
    entry.read_to_end(&mut data).map_err(|e| format!("extract {bin_name}: {e}"))?;

    let dir = dest.parent().ok_or("invalid install path")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = dest.with_extension("partial");
    std::fs::write(&tmp, &data).map_err(|e| format!("{}: {e}", tmp.display()))?;
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).map_err(|e| format!("chmod {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, dest).map_err(|e| format!("{}: {e}", dest.display()))?;
    Ok(())
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn sha256_hex_matches_known_vector() {
        assert_eq!(sha256_hex(b"abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn checksum_mismatch_is_rejected_before_extracting() {
        let asset = Asset { name: "x.zip", sha256: "00" };
        let dest = std::env::temp_dir().join("lite-gokapi-never-written");
        let err = verify_and_extract(b"not a zip", &asset, "gokapi", &dest).unwrap_err();
        assert!(err.contains("checksum mismatch"), "{err}");
        assert!(!dest.exists());
    }

    fn fake_zip(name: &str, body: &[u8]) -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        {
            let mut w = zip::ZipWriter::new(&mut buf);
            w.start_file(name, zip::write::FileOptions::default()).unwrap();
            w.write_all(body).unwrap();
            w.finish().unwrap();
        }
        buf.into_inner()
    }

    fn leak(s: String) -> &'static str {
        Box::leak(s.into_boxed_str())
    }

    /// Serves `files` (name, bytes) over HTTP/1.1 on loopback, one request
    /// per connection, until dropped with the test.
    fn serve(files: Vec<(String, Vec<u8>)>) -> String {
        use std::io::BufRead;
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for conn in l.incoming() {
                let Ok(mut c) = conn else { continue };
                let mut line = String::new();
                let mut r = std::io::BufReader::new(c.try_clone().unwrap());
                if r.read_line(&mut line).is_err() {
                    continue;
                }
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                        break;
                    }
                }
                let path = line.split(' ').nth(1).unwrap_or("").to_string();
                match files.iter().find(|(n, _)| path.ends_with(&format!("/{n}"))) {
                    Some((_, body)) => {
                        let _ = write!(c, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                        let _ = c.write_all(body);
                    }
                    None => {
                        let _ = c.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    }
                }
            }
        });
        format!("http://127.0.0.1:{port}/releases/v2.2.4")
    }

    /// The install path against a fixture release: right layout and hashes
    /// install both binaries with progress; a wrong hash writes nothing.
    #[test]
    fn installs_fixture_release_and_rejects_mismatch() {
        let srv = fake_zip("gokapi", b"#!/bin/sh\necho server\n");
        let cli = fake_zip("gokapi-cli", b"#!/bin/sh\necho cli\n");
        let srv_asset = Asset { name: "gokapi-test_linux-amd64.zip", sha256: leak(sha256_hex(&srv)) };
        let cli_asset = Asset { name: "gokapi-cli-test_linux-amd64.zip", sha256: leak(sha256_hex(&cli)) };
        let base = serve(vec![(srv_asset.name.to_string(), srv.clone()), (cli_asset.name.to_string(), cli.clone())]);
        let dir = std::env::temp_dir().join(format!("lite-gokapi-install-{}", super::super::random_alnum(8)));

        let mut seen = Vec::new();
        install_assets(&base, &[(srv_asset, SERVER_NAME), (cli_asset, CLI_NAME)], &dir, &mut |p| seen.push(p)).unwrap();
        assert_eq!(std::fs::read(dir.join("gokapi")).unwrap(), b"#!/bin/sh\necho server\n");
        assert_eq!(std::fs::read(dir.join("gokapi-cli")).unwrap(), b"#!/bin/sh\necho cli\n");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(dir.join("gokapi")).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(seen.iter().any(|p| p.phase == Phase::Verify && p.index == 1));
        assert_eq!(seen.last().unwrap().fraction(), 1.0);
        assert!(seen.windows(2).all(|w| w[0].fraction() <= w[1].fraction()));

        // A tampered release: the hash does not match, nothing is written.
        let other = dir.join("other");
        let bad = Asset { name: srv_asset.name, sha256: "51dbf724c94f8afa0b40fb1ef63a1fe418e7996e7b9536e1f0a5da695b8e18ef" };
        let err = install_assets(&base, &[(bad, SERVER_NAME)], &other, &mut |_| {}).unwrap_err();
        assert!(err.contains("checksum mismatch"), "{err}");
        assert!(!other.join("gokapi").exists());

        // A zip without the binary is refused too.
        let wrong = fake_zip("README", b"x");
        let wrong_asset = Asset { name: "wrong.zip", sha256: leak(sha256_hex(&wrong)) };
        let base2 = serve(vec![("wrong.zip".into(), wrong)]);
        let err = install_assets(&base2, &[(wrong_asset, SERVER_NAME)], &other, &mut |_| {}).unwrap_err();
        assert!(err.contains("does not contain gokapi"), "{err}");

        // A missing asset is an HTTP error.
        let err = install_assets(&base2, &[(srv_asset, SERVER_NAME)], &other, &mut |_| {}).unwrap_err();
        assert!(err.contains("HTTP 404"), "{err}");
        let _ = std::fs::remove_dir_all(dir);
    }
}
