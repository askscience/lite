//! Installing Tailscale's official static binaries for the user.
//!
//! The tarballs at pkgs.tailscale.com/stable are statically linked Go
//! programs that run on any Linux (glibc or musl, any init system), so this is
//! the one installer for every distro. The version and each tarball's SHA-256
//! are pinned below (copied from the `.sha256` files Tailscale publishes next
//! to each tarball); a download that does not match is thrown away.

use std::fs;
use std::io::{Read, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::layout::Layout;
use crate::types::{Problem, ProblemCode};

/// The pinned Tailscale release.
pub const VERSION: &str = "1.106.6";

/// One official tarball: Go architecture name and published SHA-256.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tarball {
    pub arch: &'static str,
    pub sha256: &'static str,
}

const TARBALLS: [Tarball; 5] = [
    Tarball { arch: "amd64", sha256: "c5913f5e0ffe507759df6bdc318c6668b808dd798dd48ccdb085403c3b702eb7" },
    Tarball { arch: "arm64", sha256: "76acc25127c51ea02241030e996e986144d8b9e1097140bba84bd37853ed0c28" },
    Tarball { arch: "386", sha256: "5d720941e1c418a5514bb1a135171de4abb7816c56ef4b36daa6cc74853e3b54" },
    Tarball { arch: "arm", sha256: "ea9d0c86cc5018233ad4a0669e0ddda5de9b38c97d86782ff59cbfee04d620fc" },
    Tarball { arch: "riscv64", sha256: "7412ded7d6a69540fd677395d421c843413c5d1d498005ff07a6608c2057e61a" },
];

/// The tarball for a Rust `target_arch` name.
pub fn tarball_for(rust_arch: &str) -> Option<Tarball> {
    let go = match rust_arch {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        "x86" => "386",
        "arm" => "arm",
        "riscv64" => "riscv64",
        _ => return None,
    };
    TARBALLS.iter().copied().find(|t| t.arch == go)
}

/// This machine's tarball.
pub fn tarball() -> Option<Tarball> {
    tarball_for(std::env::consts::ARCH)
}

pub fn url(t: &Tarball) -> String {
    format!(
        "https://pkgs.tailscale.com/stable/tailscale_{VERSION}_{}.tgz",
        t.arch
    )
}

/// Download, verify and unpack this machine's tarball into `layout.bin_dir()`.
/// `progress(done, total)` is called as bytes arrive.
pub fn install(layout: &Layout, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<(), Problem> {
    let t = tarball().ok_or_else(|| {
        Problem::new(ProblemCode::UnsupportedArch, std::env::consts::ARCH)
    })?;
    let dl_dir = layout.root().join("download");
    fs::create_dir_all(&dl_dir).map_err(io)?;
    let part = dl_dir.join(format!("tailscale_{VERSION}_{}.tgz.part", t.arch));
    let result = download(&url(&t), &part, progress)
        .and_then(|_| verify(&part, t.sha256))
        .and_then(|_| {
            let file = fs::File::open(&part).map_err(io)?;
            unpack(file, layout)
        });
    let _ = fs::remove_dir_all(&dl_dir);
    result
}

fn io(e: std::io::Error) -> Problem {
    Problem::new(ProblemCode::Io, e.to_string())
}

fn download(url: &str, to: &Path, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<(), Problem> {
    let err = |e: reqwest::Error| Problem::new(ProblemCode::Download, e.to_string());
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(std::time::Duration::from_secs(20))
        .timeout(std::time::Duration::from_secs(30 * 60))
        .user_agent(concat!("tsassist/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(err)?;
    let mut resp = client.get(url).send().map_err(err)?;
    if !resp.status().is_success() {
        return Err(Problem::new(ProblemCode::Download, format!("HTTP {} for {url}", resp.status())));
    }
    let total = resp.content_length();
    let mut out = fs::File::create(to).map_err(io)?;
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    progress(0, total);
    loop {
        let n = resp
            .read(&mut buf)
            .map_err(|e| Problem::new(ProblemCode::Download, e.to_string()))?;
        if n == 0 {
            break;
        }
        out.write_all(&buf[..n]).map_err(io)?;
        done += n as u64;
        progress(done, total);
    }
    out.sync_all().map_err(io)?;
    Ok(())
}

/// Hex SHA-256 of a file.
pub fn sha256_file(path: &Path) -> Result<String, Problem> {
    let mut file = fs::File::open(path).map_err(io)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(io)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

pub fn verify(path: &Path, expected: &str) -> Result<(), Problem> {
    let got = sha256_file(path)?;
    if got.eq_ignore_ascii_case(expected) {
        Ok(())
    } else {
        Err(Problem::new(
            ProblemCode::Checksum,
            format!("expected {expected}, got {got}"),
        ))
    }
}

/// Take `tailscale` and `tailscaled` out of the tarball (they sit in a
/// `tailscale_<version>_<arch>/` folder) and move them into place together.
pub fn unpack(reader: impl Read, layout: &Layout) -> Result<(), Problem> {
    let bin = layout.bin_dir();
    let staging = layout.root().join("bin.new");
    let _ = fs::remove_dir_all(&staging);
    fs::create_dir_all(&staging).map_err(io)?;
    let unpack_err = |e: std::io::Error| Problem::new(ProblemCode::Unpack, e.to_string());
    let mut archive = tar::Archive::new(flate2::read::GzDecoder::new(reader));
    let mut found = [false, false];
    for entry in archive.entries().map_err(unpack_err)? {
        let mut entry = entry.map_err(unpack_err)?;
        if !entry.header().entry_type().is_file() {
            continue;
        }
        let path = entry.path().map_err(unpack_err)?.into_owned();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue };
        let slot = match name {
            "tailscale" => 0,
            "tailscaled" => 1,
            _ => continue,
        };
        let dest = staging.join(name);
        let mut out = fs::File::create(&dest).map_err(io)?;
        std::io::copy(&mut entry, &mut out).map_err(unpack_err)?;
        set_mode(&dest, 0o755)?;
        found[slot] = true;
    }
    if found != [true, true] {
        let _ = fs::remove_dir_all(&staging);
        return Err(Problem::new(ProblemCode::Unpack, "tailscale or tailscaled missing from the tarball"));
    }
    fs::write(staging.join("VERSION"), VERSION).map_err(io)?;
    let _ = fs::remove_dir_all(&bin);
    fs::rename(&staging, &bin).map_err(io)?;
    Ok(())
}

fn set_mode(path: &Path, mode: u32) -> Result<(), Problem> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).map_err(io)
}

/// The version of the installed private binaries, if any.
pub fn installed_version(layout: &Layout) -> Option<String> {
    let v = fs::read_to_string(layout.bin_dir().join("VERSION")).ok()?;
    let v = v.trim();
    (!v.is_empty()).then(|| v.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tarball_bytes(names: &[&str]) -> Vec<u8> {
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        {
            let mut tar = tar::Builder::new(&mut gz);
            for name in names {
                let data = format!("#!/bin/sh\necho {name}\n");
                let mut header = tar::Header::new_gnu();
                header.set_size(data.len() as u64);
                header.set_mode(0o644);
                header.set_cksum();
                tar.append_data(&mut header, format!("tailscale_{VERSION}_amd64/{name}"), data.as_bytes())
                    .unwrap();
            }
            tar.finish().unwrap();
        }
        gz.finish().unwrap()
    }

    #[test]
    fn maps_architectures() {
        assert_eq!(tarball_for("x86_64").unwrap().arch, "amd64");
        assert_eq!(tarball_for("aarch64").unwrap().arch, "arm64");
        assert!(tarball_for("powerpc64").is_none());
        assert!(url(&tarball_for("x86_64").unwrap()).ends_with("tailscale_1.106.6_amd64.tgz"));
        for t in TARBALLS {
            assert_eq!(t.sha256.len(), 64);
        }
    }

    #[test]
    fn unpacks_both_binaries_executable() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path());
        let bytes = tarball_bytes(&["tailscale", "tailscaled", "README"]);
        unpack(&bytes[..], &layout).unwrap();
        assert!(crate::cli::is_executable(&layout.cli_bin()));
        assert!(crate::cli::is_executable(&layout.daemon_bin()));
        assert!(!layout.bin_dir().join("README").exists());
        assert_eq!(installed_version(&layout).as_deref(), Some(VERSION));
    }

    #[test]
    fn refuses_incomplete_tarball() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path());
        let bytes = tarball_bytes(&["tailscale"]);
        assert_eq!(unpack(&bytes[..], &layout).unwrap_err().code, ProblemCode::Unpack);
        assert!(!layout.bin_dir().exists());
    }

    #[test]
    fn verifies_checksums() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("x");
        fs::write(&f, b"abc").unwrap();
        let abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        verify(&f, abc).unwrap();
        assert_eq!(verify(&f, &"0".repeat(64)).unwrap_err().code, ProblemCode::Checksum);
    }
}
