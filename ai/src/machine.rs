//! Whether this computer can run a local model at all.
//!
//! Lite must stay weightless on the netbook class (an Atom with two cores and
//! 1 GB, no GPU): there the local options say why they are not offered
//! instead of offering a download that cannot run. The machine comes from
//! [lite-hw](../../hw/README.md), the probe lite-voice shares: [`slow`] is
//! its minimal tier (under 3 GiB of RAM, or two physical cores or fewer
//! without AVX), [`mem_total`] its memory reading, [`gpu_backend`] what a GPU
//! engine would load.

use std::path::Path;

use serde::Serialize;

/// Less than this, a useful local model does not fit beside the desktop.
pub const MIN_RAM: u64 = 7 << 30;

pub use lite_hw::{Backend, Tier};

/// Why local models are not offered here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Unfit {
    /// The netbook class ([`slow`]).
    Slow,
    /// Too little RAM (the bytes it has).
    Ram { bytes: u64 },
}

/// Total RAM from `<sys_root>/proc/meminfo`, in bytes (0 when unknown).
pub fn mem_total(sys_root: &Path) -> u64 {
    lite_hw::mem_total(sys_root)
}

/// This machine is of the netbook class: lite-hw's minimal tier (probed once
/// per process; `LITE_HW_TIER` forces it).
pub fn slow() -> bool {
    lite_hw::machine().is_minimal()
}

/// This machine's tier.
pub fn tier() -> Tier {
    lite_hw::machine().tier
}

/// What a GPU engine would load here (CUDA, ROCm or Vulkan), `None` without
/// a usable card.
pub fn gpu_backend() -> Option<Backend> {
    lite_hw::machine().gpu_backend()
}

/// An AMD RDNA1 card (Navi 10, 12, 14) is in the machine, whatever ROCm sees.
pub fn has_rdna1() -> bool {
    lite_hw::machine().gpus.iter().any(|g| g.rdna1)
}

/// RADV miscomputes integer dot products on some AMD cards: GGML's Vulkan
/// engines are told not to use them.
pub fn kind_to_amd(cmd: &mut std::process::Command) {
    const VAR: &str = "GGML_VK_DISABLE_INTEGER_DOT_PRODUCT";
    if std::env::var_os(VAR).is_none() && lite_hw::machine().gpus.iter().any(|g| g.vendor == lite_hw::Vendor::Amd) {
        cmd.env(VAR, "1");
    }
}

/// Memory free on the largest AMD card, `None` where the system does not say.
pub fn vram_free() -> Option<u64> {
    let read = |p: std::path::PathBuf| std::fs::read_to_string(p).ok()?.trim().parse::<u64>().ok();
    let cards = std::fs::read_dir("/sys/class/drm").ok()?;
    let all = cards.flatten().filter_map(|c| {
        let d = c.path().join("device");
        let total = read(d.join("mem_info_vram_total"))?;
        Some((total, total.saturating_sub(read(d.join("mem_info_vram_used"))?)))
    });
    all.max().map(|m| m.1)
}

/// Memory programs can still have, bytes.
pub fn mem_available() -> Option<u64> {
    let m = std::fs::read_to_string("/proc/meminfo").ok()?;
    let kb: u64 = m.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?.split_whitespace().next()?.parse().ok()?;
    Some(kb * 1024)
}

/// `None` when local models can run here, else why not.
pub fn unfit(slow: bool, ram: u64) -> Option<Unfit> {
    if slow {
        return Some(Unfit::Slow);
    }
    if ram > 0 && ram < MIN_RAM {
        return Some(Unfit::Ram { bytes: ram });
    }
    None
}

/// This machine, read now. `slow`: usually [`slow()`].
pub fn unfit_here(slow: bool) -> Option<Unfit> {
    unfit(slow, mem_total(Path::new("/")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_netbook_is_told_why() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("proc")).unwrap();
        std::fs::write(dir.path().join("proc/meminfo"), "MemTotal:        1013620 kB\nMemFree: 1 kB\n").unwrap();
        let ram = mem_total(dir.path());
        assert_eq!(ram, 1013620 * 1024);
        assert_eq!(unfit(true, ram), Some(Unfit::Slow));
        assert_eq!(unfit(false, ram), Some(Unfit::Ram { bytes: ram }));
        assert_eq!(unfit(false, 32 << 30), None);
    }
}
