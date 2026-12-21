//! Whether this computer can run a local model at all.
//!
//! Lite must stay weightless on the netbook class (an Atom with two cores and
//! 1 GB, no GPU): there the local options say why they are not offered
//! instead of offering a download that cannot run. The caller says whether
//! the machine is slow (`lite_ui::machine::is_slow`, two physical cores or
//! fewer); the RAM is read here.

use std::path::Path;

use serde::Serialize;

/// Less than this, a useful local model does not fit beside the desktop.
pub const MIN_RAM: u64 = 7 << 30;

/// Why local models are not offered here.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum Unfit {
    /// Two physical cores or fewer.
    Slow,
    /// Too little RAM (the bytes it has).
    Ram { bytes: u64 },
}

/// Total RAM from `<sys_root>/proc/meminfo`, in bytes (0 when unknown).
pub fn mem_total(sys_root: &Path) -> u64 {
    std::fs::read_to_string(sys_root.join("proc/meminfo"))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("MemTotal:").and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())))
        .map(|kib| kib * 1024)
        .unwrap_or(0)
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

/// This machine, read now.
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
