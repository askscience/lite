//! Installing the local model, on any distribution: the engine is one archive
//! (`packaging/strata`) with the Radeon libraries, the Python and the C library it needs, so
//! nothing of the system is used or changed and no password is asked; the model comes from
//! Hugging Face (Unsloth's UD-Q4_K_M of Qwen4-35B-A3B, Apache-2.0, a fixed revision) through
//! [`crate::downloads::jobs`] and is converted with the engine's own tools: byte slices,
//! nothing is quantized again.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::downloads::jobs::{After, Item, Job, Program, Want};
use crate::strata::{Ctx, PACK, PROFILE, SHARD2, SHARD2_SIZE, TRUNK};

pub const FAMILY: &str = "strata";
const HUB: &str = "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/3260a77d6f04ad2a5b227b1915b6a1d148140fad/UD-Q4_K_M";
const SHARD1: &str = "Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf";
const SHARD1_SIZE: u64 = 23_664_328_800;
const SHARD1_SHA: &str = "d37d19099ff3c2eebc58c0bea9e0919fb4a1a4697d61e6081660762489b5f433";
const SHARD2_SHA: &str = "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4";
/// What comes from the network.
pub const DOWNLOAD: u64 = SHARD1_SIZE + SHARD2_SIZE + ENGINE_SIZE;

/// The engine for these cards, made by `packaging/strata`.
const ENGINE: &str = "https://github.com/askscience/lite/releases/download/strata-rdna1-1/strata-rdna1-x86_64.tar.gz";
const ENGINE_SIZE: u64 = 318_726_365;
const ENGINE_SHA: &str = "82132fd06fba34b6103290f2c75341b6cbf950b9560695fd4f927b16c4d63d59";

/// Whether there is an engine for this computer's processor.
pub fn offered() -> bool {
    cfg!(target_arch = "x86_64")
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
        self.with(&ctx.python_of(&engine), &engine.join("terminal"), from, tell, stop)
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
    let ctx = Ctx::from_env();
    let dir = ctx.data.join("qwen4");
    let home = crate::paths::home();
    let places = [home.join("strata/models/qwen4"), home.join("Downloads"), home.join("models")];
    let item = |name: &str, size: u64, sha: &str, after: After| Item {
        want: Want { url: format!("{HUB}/{name}"), sha256: sha.into(), size, to: dir.join(name) },
        copies: places.iter().map(|d| d.join(name)).collect(),
        after,
        ..Item::default()
    };
    let mut items = Vec::new();
    if ctx.engine().is_none() {
        // Tried with its Python: without a card the engine itself may crash as it ends.
        let program = Program { to: ctx.data.join("engine"), inside: "engine".into(), leave: Vec::new(), exe: ".venv-tools/bin/python".into() };
        items.push(Item {
            want: Want { url: ENGINE.into(), sha256: ENGINE_SHA.into(), size: ENGINE_SIZE, to: ctx.data.join("engine.tar.gz") },
            after: After::Unpack(program),
            ..Item::default()
        });
    }
    items.extend([item(SHARD2, SHARD2_SIZE, SHARD2_SHA, After::Keep), item(SHARD1, SHARD1_SIZE, SHARD1_SHA, After::Convert(Convert { dir: dir.clone() }))]);
    Job {
        id: format!("{FAMILY}/qwen4"),
        title: "Qwen4 35B · Strata".into(),
        items,
        chat: true,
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
}
