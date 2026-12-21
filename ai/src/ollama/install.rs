//! Downloading the official Ollama release for this user.
//!
//! Ollama publishes one Linux archive per processor on GitHub
//! (`ollama-linux-<arch>.tar.zst`): `bin/ollama` and its libraries in
//! `lib/ollama/`. The version and each archive's SHA-256 (the digest GitHub
//! shows for the release asset) are pinned below; an archive that does not
//! match is thrown away before anything is unpacked. NVIDIA's libraries
//! (`lib/ollama/cuda_*`, most of the archive's size once unpacked) are left
//! out on a machine without NVIDIA's driver.
//!
//! The download runs on its own thread ([`Installer`]); the page reads its
//! progress and may cancel it. Nothing is installed system-wide and no model
//! is downloaded.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};

use super::{Layout, VERSION};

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

pub fn url(a: &Asset) -> String {
    format!("https://github.com/ollama/ollama/releases/download/v{VERSION}/ollama-linux-{}.tar.zst", a.arch)
}

/// Where an installation is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Idle,
    Download,
    Verify,
    Unpack,
    Done,
    Failed,
    Cancelled,
}

/// Why an installation failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Failure {
    Arch,
    Download,
    Checksum,
    Unpack,
    Io,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Job {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    pub failure: Option<Failure>,
    /// What went wrong, in English (for the log and a detail line).
    pub detail: String,
}

impl Job {
    pub fn running(&self) -> bool {
        matches!(self.phase, Phase::Download | Phase::Verify | Phase::Unpack)
    }

    /// 0..=1 while downloading.
    pub fn fraction(&self) -> f32 {
        if self.total == 0 {
            0.0
        } else {
            (self.done as f64 / self.total as f64).min(1.0) as f32
        }
    }
}

/// What to fetch (tests point it at a local server).
#[derive(Clone, Debug)]
pub struct Source {
    pub url: String,
    pub sha256: String,
    /// Keep `lib/ollama/cuda_*`.
    pub cuda: bool,
}

impl Source {
    /// This machine's official archive; `None` when there is none.
    pub fn official() -> Option<Source> {
        let a = asset()?;
        Some(Source { url: url(&a), sha256: a.sha256.into(), cuda: nvidia() })
    }
}

/// NVIDIA's kernel driver is loaded.
pub fn nvidia() -> bool {
    Path::new("/proc/driver/nvidia/version").exists()
}

/// A download running on its own thread.
#[derive(Clone, Default)]
pub struct Installer {
    job: Arc<Mutex<Job>>,
    cancel: Arc<AtomicBool>,
}

impl Installer {
    pub fn job(&self) -> Job {
        self.job.lock().map(|j| j.clone()).unwrap_or_default()
    }

    /// Starts the installation unless one runs; false when one did.
    pub fn start(&self, layout: Layout, source: Option<Source>) -> bool {
        {
            let Ok(mut j) = self.job.lock() else { return false };
            if j.running() {
                return false;
            }
            *j = Job { phase: Phase::Download, ..Job::default() };
        }
        self.cancel.store(false, Ordering::SeqCst);
        let (job, cancel) = (self.job.clone(), self.cancel.clone());
        let spawned = std::thread::Builder::new().name("ollama-install".into()).spawn(move || {
            let res = match source {
                Some(s) => install(&layout, &s, &job, &cancel),
                None => Err((Failure::Arch, std::env::consts::ARCH.to_string())),
            };
            if let Ok(mut j) = job.lock() {
                match res {
                    Ok(()) => j.phase = Phase::Done,
                    Err(_) if cancel.load(Ordering::SeqCst) => j.phase = Phase::Cancelled,
                    Err((f, detail)) => {
                        j.phase = Phase::Failed;
                        j.failure = Some(f);
                        j.detail = detail;
                    }
                }
            }
        });
        spawned.is_ok()
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }
}

type Fail = (Failure, String);

fn io(e: std::io::Error) -> Fail {
    (Failure::Io, e.to_string())
}

fn set(job: &Mutex<Job>, f: impl FnOnce(&mut Job)) {
    if let Ok(mut j) = job.lock() {
        f(&mut j);
    }
}

/// Download, verify and unpack `source` into `layout.dist()`. Blocks.
pub fn install(layout: &Layout, source: &Source, job: &Mutex<Job>, cancel: &AtomicBool) -> Result<(), Fail> {
    fs::create_dir_all(&layout.root).map_err(io)?;
    let part = layout.root.join("download.part");
    let res = download(&source.url, &part, job, cancel)
        .and_then(|_| {
            set(job, |j| j.phase = Phase::Verify);
            verify(&part, &source.sha256)
        })
        .and_then(|_| {
            set(job, |j| j.phase = Phase::Unpack);
            unpack(fs::File::open(&part).map_err(io)?, layout, source.cuda, cancel)
        });
    let _ = fs::remove_file(&part);
    res
}

fn download(url: &str, to: &Path, job: &Mutex<Job>, cancel: &AtomicBool) -> Result<(), Fail> {
    let err = |e: reqwest::Error| (Failure::Download, e.without_url().to_string());
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(6 * 3600))
        .user_agent(concat!("lite-ai/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(err)?;
    let mut resp = client.get(url).send().map_err(err)?;
    if !resp.status().is_success() {
        return Err((Failure::Download, format!("HTTP {}", resp.status())));
    }
    let total = resp.content_length().unwrap_or(0);
    set(job, |j| j.total = total);
    let mut out = fs::File::create(to).map_err(io)?;
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err((Failure::Download, "cancelled".into()));
        }
        let n = resp.read(&mut buf).map_err(|e| (Failure::Download, e.to_string()))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(io)?;
        done += n as u64;
        set(job, |j| j.done = done);
    }
    out.sync_all().map_err(io)?;
    Ok(())
}

/// Hex SHA-256 of a file.
pub fn sha256_file(path: &Path) -> std::io::Result<String> {
    let mut f = fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

fn verify(path: &Path, expected: &str) -> Result<(), Fail> {
    let got = sha256_file(path).map_err(io)?;
    if got.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err((Failure::Checksum, format!("expected {expected}, got {got}")))
    }
}

/// Unpacks `bin/` and `lib/` of the archive into a staging folder, then
/// moves it into place in one rename. Paths that leave the archive's root
/// are refused.
pub fn unpack(reader: impl Read, layout: &Layout, cuda: bool, cancel: &AtomicBool) -> Result<(), Fail> {
    let staging = layout.root.join("dist.new");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(io)?;
    let bad = |e: std::io::Error| (Failure::Unpack, e.to_string());
    let dec = zstd::stream::read::Decoder::new(reader).map_err(bad)?;
    let mut archive = tar::Archive::new(dec);
    archive.set_preserve_permissions(true);
    let mut found = false;
    for entry in archive.entries().map_err(bad)? {
        if cancel.load(Ordering::SeqCst) {
            let _ = fs::remove_dir_all(&staging);
            return Err((Failure::Unpack, "cancelled".into()));
        }
        let mut entry = entry.map_err(bad)?;
        let path = entry.path().map_err(bad)?.into_owned();
        let rel: std::path::PathBuf = path.components().filter(|c| !matches!(c, std::path::Component::CurDir)).collect();
        if rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
            continue;
        }
        let first = rel.components().next().and_then(|c| c.as_os_str().to_str()).unwrap_or("");
        if first != "bin" && first != "lib" {
            continue;
        }
        if !cuda && rel.components().nth(2).and_then(|c| c.as_os_str().to_str()).is_some_and(|n| n.starts_with("cuda_")) {
            continue;
        }
        if rel == Path::new("bin/ollama") {
            found = true;
        }
        entry.unpack_in(&staging).map_err(bad)?;
    }
    if !found {
        let _ = fs::remove_dir_all(&staging);
        return Err((Failure::Unpack, "bin/ollama is missing from the archive".into()));
    }
    fs::write(staging.join("VERSION"), VERSION).map_err(io)?;
    let _ = fs::remove_dir_all(layout.dist());
    fs::rename(&staging, layout.dist()).map_err(io)?;
    fs::create_dir_all(layout.models()).map_err(io)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Server;

    /// A small archive shaped like Ollama's.
    fn archive() -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (path, data, mode) in [
            ("bin/ollama", &b"#!/bin/sh\necho fake\n"[..], 0o755),
            ("lib/ollama/libggml-cpu-x64.so", &b"cpu"[..], 0o644),
            ("lib/ollama/cuda_v12/libggml-cuda.so", &b"cuda"[..], 0o644),
            ("README", &b"not ours"[..], 0o644),
        ] {
            let mut h = tar::Header::new_gnu();
            h.set_size(data.len() as u64);
            h.set_mode(mode);
            h.set_cksum();
            tar.append_data(&mut h, path, data).unwrap();
        }
        zstd::stream::encode_all(&tar.into_inner().unwrap()[..], 3).unwrap()
    }

    #[test]
    fn the_pinned_assets() {
        assert_eq!(asset_for("x86_64").unwrap().arch, "amd64");
        assert!(asset_for("x86").is_none());
        assert_eq!(url(&asset_for("aarch64").unwrap()), format!("https://github.com/ollama/ollama/releases/download/v{VERSION}/ollama-linux-arm64.tar.zst"));
        for a in ASSETS {
            assert_eq!(a.sha256.len(), 64);
        }
    }

    #[test]
    fn downloads_checks_and_unpacks() {
        let data = archive();
        let sha: String = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect();
        let s = Server::start(vec![("GET /ollama.tar.zst", 200, data)]);
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path().join("ollama"));
        let inst = Installer::default();
        assert!(inst.start(layout.clone(), Some(Source { url: format!("{}/ollama.tar.zst", s.url()), sha256: sha.clone(), cuda: false })));
        let job = wait(&inst);
        assert_eq!(job.phase, Phase::Done, "{job:?}");
        assert_eq!(layout.installed_version().as_deref(), Some(VERSION));
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(layout.binary()).unwrap().permissions().mode() & 0o111, 0o111);
        assert!(layout.dist().join("lib/ollama/libggml-cpu-x64.so").is_file());
        assert!(!layout.dist().join("lib/ollama/cuda_v12").exists());
        assert!(!layout.dist().join("README").exists());
        assert!(layout.models().is_dir());
        assert!(!layout.root.join("download.part").exists());

        // A wrong checksum: nothing changes, the download is thrown away.
        fs::remove_dir_all(layout.dist()).unwrap();
        assert!(inst.start(layout.clone(), Some(Source { url: format!("{}/ollama.tar.zst", s.url()), sha256: "0".repeat(64), cuda: false })));
        let job = wait(&inst);
        assert_eq!((job.phase, job.failure), (Phase::Failed, Some(Failure::Checksum)));
        assert!(!layout.dist().exists() && !layout.root.join("download.part").exists());

        // A missing file.
        assert!(inst.start(layout.clone(), Some(Source { url: format!("{}/nope", s.url()), sha256: sha, cuda: false })));
        assert_eq!(wait(&inst).failure, Some(Failure::Download));
    }

    fn wait(inst: &Installer) -> Job {
        for _ in 0..200 {
            let j = inst.job();
            if !j.running() {
                return j;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("the installation did not end");
    }
}
