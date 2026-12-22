//! What kind of machine Lite runs on, for choices that trade smoothness for CPU
//! (the dots' frame cap, Monitor's refresh rate). Read once per process.

use std::sync::OnceLock;

/// Physical cores (hyper-threads not counted), read once.
pub fn physical_cores() -> usize {
    static CORES: OnceLock<usize> = OnceLock::new();
    *CORES.get_or_init(count_physical_cores)
}

/// Two physical cores or fewer: the netbook class (Atom N2600). Live views
/// refresh less often there and animations are capped at 30 fps.
pub fn is_slow() -> bool {
    physical_cores() <= 2
}

/// Cores without counting hyper-threads: the distinct sibling sets in sysfs, or
/// the threads the system offers when sysfs says nothing.
fn count_physical_cores() -> usize {
    match cores_in(std::path::Path::new("/sys/devices/system/cpu")) {
        0 => std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1),
        n => n,
    }
}

/// The distinct sibling sets of the processors in `dir`, 0 when it names none.
fn cores_in(dir: &std::path::Path) -> usize {
    let mut sets: Vec<String> = Vec::new();
    if let Ok(dir) = std::fs::read_dir(dir) {
        for e in dir.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            if !name.strip_prefix("cpu").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
                continue;
            }
            let topo = e.path().join("topology");
            let list = std::fs::read_to_string(topo.join("core_cpus_list")).or_else(|_| std::fs::read_to_string(topo.join("thread_siblings_list")));
            if let Ok(list) = list {
                let list = list.trim().to_string();
                if !sets.contains(&list) {
                    sets.push(list);
                }
            }
        }
    }
    sets.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two cores with two threads each, on a made up sysfs: the count does not
    /// depend on this machine nor on a CPU quota.
    #[test]
    fn counts_physical_cores() {
        let dir = std::env::temp_dir().join(format!("lite-cores-{}", std::process::id()));
        for (cpu, siblings) in [("cpu0", "0,2"), ("cpu1", "1,3"), ("cpu2", "0,2"), ("cpu3", "1,3")] {
            let topology = dir.join(cpu).join("topology");
            std::fs::create_dir_all(&topology).unwrap();
            std::fs::write(topology.join("thread_siblings_list"), format!("{siblings}\n")).unwrap();
        }
        // Not processors, and one that is off (no topology).
        std::fs::create_dir_all(dir.join("cpufreq")).unwrap();
        std::fs::create_dir_all(dir.join("cpu4")).unwrap();
        assert_eq!(cores_in(&dir), 2);
        assert_eq!(cores_in(&dir.join("none")), 0);
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(physical_cores() >= 1);
    }
}
