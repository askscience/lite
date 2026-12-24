//! Installing the local model as LiteAura does (its `services/local_ai.rs`):
//! the engine is the `liteaura-strata-rdna1` package, on Debian; the model is
//! Unsloth's UD-Q4_K_M from Hugging Face (two files, pinned revision, SHA-256
//! checked, continued where it stopped), converted with Strata's own tools
//! (byte slices, nothing re-quantized). Files the user already has are linked
//! instead of downloaded again.
//!
//! The package needs the administrator (`pkexec` and the helper
//! `lite-strata-engine`); the model is the user's, downloaded by the process
//! of [`crate::downloads::jobs`], so closing Settings does not stop it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use crate::downloads::jobs::{After, Item, Job, Want};
use crate::strata::{Ctx, PACK, PROFILE, SHARD2, SHARD2_SIZE, TRUNK, TRUNK_SIZE};

/// The family of the download ([`crate::downloads::jobs::of`]).
pub const FAMILY: &str = "strata";

const HF_BASE: &str = "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/3260a77d6f04ad2a5b227b1915b6a1d148140fad/UD-Q4_K_M";
const SHARD1: &str = "Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf";
const SHARD1_SIZE: u64 = 23_664_328_800;
const SHARD1_SHA: &str = "d37d19099ff3c2eebc58c0bea9e0919fb4a1a4697d61e6081660762489b5f433";
const SHARD2_SHA: &str = "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4";

/* ── the engine ───────────────────────────────────────────────── */

/// The helper next to the running program: `<prefix>/libexec/lite/lite-strata-engine`.
fn helper() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let p = exe.parent()?.parent()?.join("libexec/lite/lite-strata-engine");
    p.is_file().then_some(p)
}

/// The package can be installed here: a Debian system on x86-64 with polkit.
pub fn installable() -> bool {
    cfg!(target_arch = "x86_64")
        && Path::new("/etc/debian_version").is_file()
        && Path::new("/usr/bin/apt-get").is_file()
        && Path::new("/usr/bin/pkexec").is_file()
        && helper().is_some()
}

/// Installs the package and waits. `Ok(false)`: the password was refused or
/// the dialog dismissed.
pub fn install_engine() -> Result<bool, String> {
    let helper = helper().ok_or("lite-strata-engine is missing")?;
    let out = Command::new("/usr/bin/pkexec").arg(helper).stdin(Stdio::null()).output().map_err(|e| e.to_string())?;
    match out.status.code() {
        Some(0) => Ok(true),
        // pkexec: 126 not authorized or dismissed, 127 authorization failed.
        Some(126) | Some(127) => Ok(false),
        _ => Err(String::from_utf8_lossy(&out.stderr).lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("the installation failed").to_string()),
    }
}

/* ── the model ────────────────────────────────────────────────── */

fn file_len(p: &Path) -> Option<u64> {
    std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len())
}

fn converted(dir: &Path, trunk_size: u64) -> bool {
    file_len(&dir.join(TRUNK)) == Some(trunk_size) && dir.join(PACK).join("index.txt").is_file() && dir.join(PROFILE).is_file()
}

fn item(ctx: &Ctx, dir: &Path, name: &str, size: u64, sha: &str) -> Item {
    Item {
        want: Want { url: format!("{HF_BASE}/{name}"), sha256: sha.into(), size, to: dir.join(name) },
        copies: ctx.imports.iter().map(|d| d.join(name)).collect(),
        ..Item::default()
    }
}

/// What has to be fetched and converted into `<data>/qwen4`, with the engine
/// that is there.
pub fn job(ctx: &Ctx) -> Result<Job, String> {
    let engine = ctx.engine().ok_or("the Strata engine is not installed")?;
    let dir = ctx.data.join("qwen4");
    let mut items = vec![item(ctx, &dir, SHARD2, SHARD2_SIZE, SHARD2_SHA)];
    if !converted(&dir, TRUNK_SIZE) {
        // Both files and the converted view are on the disk at once.
        // What is here already, whole or in part.
        let have: u64 = [(SHARD1, SHARD1_SIZE), (SHARD2, SHARD2_SIZE)].iter().map(|(n, s)| file_len(&dir.join(n)).or_else(|| file_len(&dir.join(format!("{n}.part")))).unwrap_or(0).min(*s)).sum();
        let need = (SHARD1_SIZE + SHARD2_SIZE + TRUNK_SIZE).saturating_sub(have);
        let free = crate::strata::disk_free(&ctx.data);
        if free < need {
            return Err(format!("not enough free disk: {:.0} GB more are needed while converting", (need - free) as f64 / 1e9));
        }
        let mut first = item(ctx, &dir, SHARD1, SHARD1_SIZE, SHARD1_SHA);
        first.after = After::Strata { python: ctx.python_for(&engine), engine };
        items.push(first);
    }
    Ok(Job { id: format!("{FAMILY}/qwen4"), title: "Qwen4 35B".into(), items, ..Job::default() })
}

/// Saves the setup `Qwen4 · local (Strata)` and puts it in use.
pub fn use_it() -> Result<(), String> {
    crate::config::update(|c| {
        crate::profiles::save_endpoint_and_apply(c, crate::strata::PROFILE_NAME, &crate::strata::base_url(), crate::strata::MODEL_NAME);
    })
    .map(|_| ())
    .map_err(|e| e.to_string())
}

/// Deletes the model Lite downloaded (the engine and other folders stay).
pub fn remove(ctx: &Ctx) -> Result<(), String> {
    crate::strata::stop(ctx);
    match std::fs::remove_dir_all(ctx.data.join("qwen4")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Strata's tools make the trunk view, the pack and the expert profile from
/// the first file (`shard`), which is then deleted: it is in the trunk view.
/// `step` hears each tool's name; output goes to `convert.log`.
pub fn convert(shard: &Path, engine: &Path, python: &Path, step: &dyn Fn(&str), stop: &dyn Fn() -> bool) -> Result<(), String> {
    let dir = shard.parent().ok_or("no model folder")?;
    let log = dir.parent().unwrap_or(dir).join("convert.log");
    let s = |p: PathBuf| p.to_string_lossy().into_owned();
    let run = |name: &str, args: &[String]| -> Result<(), String> {
        step(name);
        let out = std::fs::OpenOptions::new().create(true).append(true).open(&log).map_err(|e| e.to_string())?;
        let mut child = Command::new(python)
            .args(args)
            .current_dir(engine.join("terminal"))
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .stdin(Stdio::null())
            .stdout(out.try_clone().map_err(|e| e.to_string())?)
            .stderr(out)
            .spawn()
            .map_err(|e| format!("could not start {}: {e}", python.display()))?;
        loop {
            match child.try_wait().map_err(|e| e.to_string())? {
                Some(st) if st.success() => return Ok(()),
                Some(_) => return Err(format!("converting the model failed at \"{name}\" (see {})", log.display())),
                None if stop() => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err("stopped".into());
                }
                None => std::thread::sleep(Duration::from_millis(200)),
            }
        }
    };
    let part = dir.join(format!("{TRUNK}.part"));
    run("trunk", &["tools/qwen4_split_gguf.py".into(), "--gguf".into(), s(shard.into()), "--out".into(), s(part.clone())])?;
    std::fs::rename(&part, dir.join(TRUNK)).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir_all(dir.join(PACK));
    run("pack", &["tools/iq_pack.py".into(), "--gguf".into(), s(dir.join(TRUNK)), "--out".into(), s(dir.join(PACK)), "--compat-bf16".into()])?;
    run("profile", &["tools/make_profile.py".into(), "--no-base".into(), "--n-layer".into(), "40".into(), "--n-expert".into(), "256".into(), "--out".into(), s(dir.join(PROFILE))])?;
    std::fs::remove_file(shard).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(d: &Path) -> Ctx {
        Ctx { engines: vec![d.join("engine")], python: "/bin/sh".into(), data: d.join("data"), models: vec![d.join("data/qwen4")], imports: vec![d.join("mine")], sys_root: d.join("sys"), shard2_size: SHARD2_SIZE, trunk_size: TRUNK_SIZE }
    }

    fn engine(d: &Path, tools: &str) {
        for p in ["engine/bin", "engine/terminal/serve", "engine/terminal/tools"] {
            std::fs::create_dir_all(d.join(p)).unwrap();
        }
        std::fs::write(d.join("engine/bin/strata"), "").unwrap();
        std::fs::write(d.join("engine/terminal/serve/server.py"), "").unwrap();
        for t in ["qwen4_split_gguf", "iq_pack", "make_profile"] {
            std::fs::write(d.join(format!("engine/terminal/tools/{t}.py")), tools).unwrap();
        }
    }

    #[test]
    fn no_engine_no_job() {
        let d = tempfile::tempdir().unwrap();
        assert!(job(&ctx(d.path())).is_err());
    }

    #[test]
    fn both_files_then_the_conversion() {
        let d = tempfile::tempdir().unwrap();
        engine(d.path(), "");
        // Needs the real sizes free; a small disk says so instead.
        match job(&ctx(d.path())) {
            Ok(j) => {
                assert_eq!(j.items.len(), 2);
                assert_eq!(j.items[0].want.to, d.path().join("data/qwen4").join(SHARD2));
                assert_eq!(j.items[0].copies, vec![d.path().join("mine").join(SHARD2)]);
                assert!(matches!(j.items[1].after, After::Strata { .. }));
                assert!(j.items.iter().all(|i| crate::downloads::fetch::allowed(&i.want.url, &i.want.url)));
            }
            Err(e) => assert!(e.contains("disk"), "{e}"),
        }
    }

    #[test]
    fn conversion_runs_the_tools_and_drops_the_first_file() {
        let d = tempfile::tempdir().unwrap();
        // The tools as shell scripts: each writes what follows --out.
        engine(d.path(), "while [ \"$1\" != --out ]; do shift; done; case \"$2\" in *pack*) mkdir -p \"$2\"; echo i > \"$2/index.txt\";; *) echo x > \"$2\";; esac\n");
        let dir = d.path().join("data/qwen4");
        std::fs::create_dir_all(&dir).unwrap();
        let shard = dir.join(SHARD1);
        std::fs::write(&shard, "g").unwrap();
        convert(&shard, &d.path().join("engine"), Path::new("/bin/sh"), &|_| {}, &|| false).unwrap();
        assert!(!shard.exists() && dir.join(TRUNK).is_file() && dir.join(PACK).join("index.txt").is_file() && dir.join(PROFILE).is_file());
    }
}
