//! Installing the local model, as LiteAura does: the engine is LiteAura's Debian package
//! (`liteaura-strata-rdna1`, from LiteAura's apt repository; polkit asks the password),
//! the model comes from Hugging Face (Unsloth's UD-Q4_K_M of Qwen4-35B-A3B, Apache-2.0, a
//! fixed revision) through [`crate::downloads::jobs`] and is converted with the engine's own
//! tools: byte slices, nothing is quantized again.
//!
//! Only on Debian 13: the engine is built against its ROCm libraries.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::downloads::jobs::{After, Item, Job, Want};
use crate::strata::{Ctx, PACK, PROFILE, SHARD2, SHARD2_SIZE, TRUNK};

pub const FAMILY: &str = "strata";
pub const PACKAGE: &str = "liteaura-strata-rdna1";
const HUB: &str = "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/3260a77d6f04ad2a5b227b1915b6a1d148140fad/UD-Q4_K_M";
const SHARD1: &str = "Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf";
const SHARD1_SIZE: u64 = 23_664_328_800;
const SHARD1_SHA: &str = "d37d19099ff3c2eebc58c0bea9e0919fb4a1a4697d61e6081660762489b5f433";
const SHARD2_SHA: &str = "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4";
/// What comes from the network.
pub const DOWNLOAD: u64 = SHARD1_SIZE + SHARD2_SIZE;
/// Room it needs while converting: both files and the converted one.
pub const PEAK: u64 = 59_000_000_000;

const KEY: &str = include_str!("../data/liteaura-archive.gpg.b64");
const REPOSITORY: &str = "https://askscience.github.io/liteaura/apt/";

/// Whether the engine's package fits this system: Debian 13 on a PC.
pub fn offered(root: &Path) -> bool {
    let text = std::fs::read_to_string(root.join("etc/os-release")).unwrap_or_default();
    let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('=')).map(|v| v.trim_matches('"').to_string());
    cfg!(target_arch = "x86_64") && field("ID").as_deref() == Some("debian") && field("VERSION_ID").as_deref() == Some("13")
}

/// What root runs: LiteAura's repository when apt does not know the package, then the package.
pub fn script() -> String {
    format!(
        "set -e
export DEBIAN_FRONTEND=noninteractive
if ! apt-cache show {PACKAGE} >/dev/null 2>&1; then
    echo {} | base64 -d > /usr/share/keyrings/liteaura-archive.gpg
    echo 'deb [arch=amd64 signed-by=/usr/share/keyrings/liteaura-archive.gpg] {REPOSITORY} liteaura main' > /etc/apt/sources.list.d/liteaura.list
    apt-get update -qq
fi
apt-get install -y -q --no-install-recommends {PACKAGE}
",
        KEY.trim()
    )
}

/// Installs the engine when none is there. The error is apt's last line.
pub fn package() -> Result<(), String> {
    if Ctx::from_env().engine().is_some() {
        return Ok(());
    }
    // SAFETY: a plain system call.
    let mut cmd = if unsafe { libc::geteuid() } == 0 { Command::new("/bin/sh") } else { Command::new("pkexec") };
    // SAFETY: as above.
    if unsafe { libc::geteuid() } != 0 {
        cmd.arg("/bin/sh");
    }
    let out = cmd.args(["-c", &script()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).output().map_err(|e| format!("pkexec: {e}"))?;
    if !out.status.success() {
        let text = String::from_utf8_lossy(&out.stderr);
        return Err(text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("the engine was not installed").to_string());
    }
    Ctx::from_env().engine().map(|_| ()).ok_or(format!("{PACKAGE} is installed but its files are missing"))
}

/// The first file of the model made into what the engine reads.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Convert {
    /// The model's folder.
    pub dir: PathBuf,
}

impl Convert {
    /// Runs the engine's tools, telling each step; the file they read goes at the end.
    pub fn run(&self, from: &Path, tell: &mut dyn FnMut(&str), stop: &dyn Fn() -> bool) -> Result<(), String> {
        let ctx = Ctx::from_env();
        let engine = ctx.engine().ok_or("the Strata engine is not installed")?;
        self.with(&ctx.python, &engine.join("terminal"), from, tell, stop)
    }

    fn with(&self, python: &Path, tools: &Path, from: &Path, tell: &mut dyn FnMut(&str), stop: &dyn Fn() -> bool) -> Result<(), String> {
        let io = |e: std::io::Error| e.to_string();
        let s = |p: PathBuf| p.to_string_lossy().into_owned();
        let (trunk, part, pack, profile) = (self.dir.join(TRUNK), self.dir.join(format!("{TRUNK}.part")), self.dir.join(PACK), self.dir.join(PROFILE));
        let _ = std::fs::remove_dir_all(&pack);
        let log = self.dir.join("convert.log");
        let mut tool = |step: &str, args: &[&str]| -> Result<(), String> {
            tell(step);
            let out = std::fs::OpenOptions::new().create(true).append(true).open(&log).map_err(io)?;
            let mut child = Command::new(python)
                .args(args)
                .current_dir(tools)
                .env("PYTHONDONTWRITEBYTECODE", "1")
                .stdin(Stdio::null())
                .stdout(out.try_clone().map_err(io)?)
                .stderr(out)
                .spawn()
                .map_err(|e| format!("{}: {e}", python.display()))?;
            loop {
                if let Some(status) = child.try_wait().map_err(io)? {
                    return if status.success() { Ok(()) } else { Err(format!("converting the model failed at \"{step}\" ({})", log.display())) };
                }
                if stop() {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(String::new());
                }
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
        };
        tool("trunk", &["tools/qwen4_split_gguf.py", "--gguf", &from.to_string_lossy(), "--out", &s(part.clone())])?;
        std::fs::rename(&part, &trunk).map_err(io)?;
        tool("pack", &["tools/iq_pack.py", "--gguf", &s(trunk), "--out", &s(pack), "--compat-bf16"])?;
        tool("profile", &["tools/make_profile.py", "--no-base", "--n-layer", "40", "--n-expert", "256", "--out", &s(profile)])?;
        std::fs::remove_file(from).map_err(io)
    }

    /// Deletes what it made.
    pub fn undo(&self) {
        for f in [TRUNK.to_string(), format!("{TRUNK}.part"), PROFILE.into(), "convert.log".into()] {
            let _ = std::fs::remove_file(self.dir.join(f));
        }
        let _ = std::fs::remove_dir_all(self.dir.join(PACK));
    }
}

/// The engine and the model, whatever of them is missing.
pub fn job() -> Job {
    let dir = Ctx::from_env().data.join("qwen4");
    let home = crate::paths::home();
    let places = [home.join("strata/models/qwen4"), home.join("Downloads"), home.join("models")];
    let item = |name: &str, size: u64, sha: &str, after: After| Item {
        want: Want { url: format!("{HUB}/{name}"), sha256: sha.into(), size, to: dir.join(name) },
        copies: places.iter().map(|d| d.join(name)).collect(),
        after,
        ..Item::default()
    };
    Job {
        id: format!("{FAMILY}/qwen4"),
        title: "Qwen4 35B · Strata".into(),
        items: vec![item(SHARD2, SHARD2_SIZE, SHARD2_SHA, After::Keep), item(SHARD1, SHARD1_SIZE, SHARD1_SHA, After::Convert(Convert { dir: dir.clone() }))],
        engine: true,
        ..Job::default()
    }
}

/// The model is there: the chat uses it.
pub fn done() -> Result<(), String> {
    let name = Ctx::from_env().names().into_iter().next().ok_or("the converted model is incomplete")?;
    crate::config::update(|c| crate::profiles::save_endpoint_and_apply(c, crate::strata::PROFILE_NAME, &crate::strata::base_url(), &name)).map(|_| ()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_debian_13_is_offered_the_package() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("etc")).unwrap();
        let mut is = |text: &str| {
            std::fs::write(d.path().join("etc/os-release"), text).unwrap();
            offered(d.path())
        };
        assert!(is("ID=debian\nVERSION_ID=\"13\"\n"));
        assert!(!is("ID=fedora\nVERSION_ID=45\n") && !is("ID=debian\nVERSION_ID=\"12\"\n"));
    }

    #[test]
    fn the_first_file_becomes_the_engines() {
        let d = tempfile::tempdir().unwrap();
        let (tools, dir) = (d.path().join("terminal/tools"), d.path().join("m"));
        std::fs::create_dir_all(&tools).unwrap();
        std::fs::create_dir_all(&dir).unwrap();
        // A stand-in for each of the engine's tools, in shell: it writes what comes after --out.
        for (name, does) in [("qwen4_split_gguf.py", "echo t > \"$o\""), ("iq_pack.py", "mkdir \"$o\"; echo i > \"$o/index.txt\""), ("make_profile.py", "echo p > \"$o\"")] {
            std::fs::write(tools.join(name), format!("while [ $# -gt 0 ]; do [ \"$1\" = --out ] && o=$2; shift; done\n{does}\n")).unwrap();
        }
        let from = dir.join(SHARD1);
        std::fs::write(&from, "x").unwrap();
        let c = Convert { dir: dir.clone() };
        let mut steps = Vec::new();
        c.with(Path::new("/bin/sh"), &d.path().join("terminal"), &from, &mut |s| steps.push(s.to_string()), &|| false).unwrap();
        assert_eq!(steps, ["trunk", "pack", "profile"]);
        assert!(!from.exists() && dir.join(TRUNK).is_file() && dir.join(PACK).join("index.txt").is_file() && dir.join(PROFILE).is_file());
        c.undo();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        // Stopped: an empty reason, the file it reads stays.
        std::fs::write(&from, "x").unwrap();
        std::fs::write(tools.join("qwen4_split_gguf.py"), "exec sleep 5").unwrap();
        assert_eq!(c.with(Path::new("/bin/sh"), &d.path().join("terminal"), &from, &mut |_| {}, &|| true), Err(String::new()));
        assert!(from.exists());
    }

    #[test]
    fn root_adds_the_repository_only_when_it_is_missing() {
        let s = script();
        assert!(s.starts_with("set -e") && s.contains("if ! apt-cache show liteaura-strata-rdna1"));
        // Nothing in the key ends the word it is.
        assert!(KEY.trim().chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)));
    }
}
