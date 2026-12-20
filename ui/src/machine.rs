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
    let mut sets: Vec<String> = Vec::new();
    if let Ok(dir) = std::fs::read_dir("/sys/devices/system/cpu") {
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
    if sets.is_empty() {
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
    } else {
        sets.len()
    }
}

