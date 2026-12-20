//! System readers: CPU, memory, temperatures, fans, disks, network and
//! battery, straight from `/proc` and `/sys`.
//!
//! Every parser takes the file's text so it can be tested without the real
//! files; the `read_*` functions wrap them with the paths. A file that is
//! missing (another kernel, another machine, a container) yields nothing
//! instead of an error: the window shows what the machine exposes.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::Serialize;

pub fn read(path: impl AsRef<Path>) -> Option<String> {
    fs::read_to_string(path).ok()
}

pub fn read_trim(path: impl AsRef<Path>) -> Option<String> {
    read(path).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

pub fn read_u64(path: impl AsRef<Path>) -> Option<u64> {
    read_trim(path)?.parse().ok()
}

pub fn read_i64(path: impl AsRef<Path>) -> Option<i64> {
    read_trim(path)?.parse().ok()
}

/* ── CPU ─────────────────────────────────────────────────────── */

/// Jiffies of one `cpu` line of `/proc/stat`: busy and total.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CpuTimes {
    pub busy: u64,
    pub total: u64,
}

impl CpuTimes {
    /// Busy share (0..=100) between two readings.
    pub fn usage_since(&self, prev: &CpuTimes) -> f64 {
        let total = self.total.saturating_sub(prev.total);
        if total == 0 {
            return 0.0;
        }
        let busy = self.busy.saturating_sub(prev.busy);
        (busy as f64 / total as f64 * 100.0).clamp(0.0, 100.0)
    }
}

/// `/proc/stat`: the aggregate line and one per core, in core order.
pub fn parse_proc_stat(text: &str) -> (CpuTimes, Vec<CpuTimes>) {
    let mut total = CpuTimes::default();
    let mut cores = Vec::new();
    for line in text.lines() {
        let mut parts = line.split_whitespace();
        let Some(name) = parts.next() else { continue };
        if !name.starts_with("cpu") {
            continue;
        }
        let nums: Vec<u64> = parts.filter_map(|p| p.parse().ok()).collect();
        if nums.len() < 4 {
            continue;
        }
        // user nice system idle iowait irq softirq steal (guest is inside user)
        let idle = nums[3] + nums.get(4).copied().unwrap_or(0);
        let sum: u64 = nums.iter().take(8).sum();
        let t = CpuTimes { busy: sum.saturating_sub(idle), total: sum };
        if name == "cpu" {
            total = t;
        } else {
            cores.push(t);
        }
    }
    (total, cores)
}

/// The processor's model name from `/proc/cpuinfo`.
pub fn parse_cpu_model(text: &str) -> Option<String> {
    text.lines()
        .find(|l| l.starts_with("model name") || l.starts_with("Model") || l.starts_with("Hardware"))
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|s| !s.is_empty())
}

/// `cpu MHz` values from `/proc/cpuinfo`, one per logical CPU.
pub fn parse_cpuinfo_mhz(text: &str) -> Vec<f64> {
    text.lines()
        .filter(|l| l.starts_with("cpu MHz"))
        .filter_map(|l| l.split_once(':')?.1.trim().parse().ok())
        .collect()
}

/// Current frequency of each core in MHz: cpufreq first, `/proc/cpuinfo`
/// for kernels without it.
pub fn read_core_mhz(cores: usize) -> Vec<Option<f64>> {
    let mut out: Vec<Option<f64>> = (0..cores)
        .map(|i| {
            read_u64(format!("/sys/devices/system/cpu/cpu{i}/cpufreq/scaling_cur_freq"))
                .map(|khz| khz as f64 / 1000.0)
        })
        .collect();
    if out.iter().all(|v| v.is_none()) {
        let mhz = read("/proc/cpuinfo").map(|t| parse_cpuinfo_mhz(&t)).unwrap_or_default();
        for (i, v) in mhz.into_iter().enumerate().take(cores) {
            out[i] = Some(v);
        }
    }
    out
}

pub fn read_max_mhz() -> Option<f64> {
    read_u64("/sys/devices/system/cpu/cpu0/cpufreq/cpuinfo_max_freq").map(|k| k as f64 / 1000.0)
}

pub fn parse_loadavg(text: &str) -> [f64; 3] {
    let v: Vec<f64> = text.split_whitespace().take(3).filter_map(|p| p.parse().ok()).collect();
    [v.first().copied().unwrap_or(0.0), v.get(1).copied().unwrap_or(0.0), v.get(2).copied().unwrap_or(0.0)]
}

pub fn parse_uptime(text: &str) -> f64 {
    text.split_whitespace().next().and_then(|v| v.parse().ok()).unwrap_or(0.0)
}

/* ── Memory ──────────────────────────────────────────────────── */

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct Memory {
    pub total: u64,
    pub used: u64,
    pub available: u64,
    pub cached: u64,
    pub swap_total: u64,
    pub swap_used: u64,
}

impl Memory {
    pub fn percent(&self) -> f64 {
        if self.total == 0 { 0.0 } else { self.used as f64 / self.total as f64 * 100.0 }
    }
    pub fn swap_percent(&self) -> f64 {
        if self.swap_total == 0 { 0.0 } else { self.swap_used as f64 / self.swap_total as f64 * 100.0 }
    }
}

/// `/proc/meminfo` in bytes. "Used" is total minus available, the number
/// that matches what the user feels (cache can be given back).
pub fn parse_meminfo(text: &str) -> Memory {
    let mut kv: HashMap<&str, u64> = HashMap::new();
    for line in text.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if let Some(n) = v.split_whitespace().next().and_then(|n| n.parse::<u64>().ok()) {
                kv.insert(k.trim(), n * 1024);
            }
        }
    }
    let total = kv.get("MemTotal").copied().unwrap_or(0);
    let available = kv.get("MemAvailable").copied().unwrap_or_else(|| {
        kv.get("MemFree").copied().unwrap_or(0)
            + kv.get("Buffers").copied().unwrap_or(0)
            + kv.get("Cached").copied().unwrap_or(0)
    });
    let swap_total = kv.get("SwapTotal").copied().unwrap_or(0);
    let swap_free = kv.get("SwapFree").copied().unwrap_or(0);
    Memory {
        total,
        used: total.saturating_sub(available),
        available,
        cached: kv.get("Cached").copied().unwrap_or(0) + kv.get("Buffers").copied().unwrap_or(0),
        swap_total,
        swap_used: swap_total.saturating_sub(swap_free),
    }
}

/* ── Temperatures and fans ───────────────────────────────────── */

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Temp {
    pub chip: String,
    pub label: String,
    /// cpu, gpu, storage, battery, skin, board or other.
    pub category: &'static str,
    pub celsius: f64,
    /// The one sensor that stands for its category (CPU package, GPU edge,
    /// NVMe composite...), shown first.
    pub primary: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Fan {
    pub chip: String,
    pub label: String,
    pub rpm: u64,
}

/// What a sensor measures, from its chip (`hwmon/name`) and label.
pub fn classify_temp(chip: &str, label: &str) -> (&'static str, bool) {
    let l = label.to_ascii_lowercase();
    match chip {
        "coretemp" => ("cpu", l.starts_with("package")),
        "k10temp" | "zenpower" => ("cpu", l == "tctl" || l == "tdie" || l.is_empty()),
        "cpu_thermal" | "x86_pkg_temp" | "soc_thermal" => ("cpu", true),
        "amdgpu" | "radeon" | "nouveau" | "i915" | "xe" => ("gpu", l == "edge" || l.is_empty() || l == "temp1"),
        "nvme" => ("storage", l == "composite" || l.is_empty()),
        "drivetemp" => ("storage", true),
        _ => {
            let cat = if l.contains("battery") || chip.contains("battery") || chip.starts_with("bat") {
                "battery"
            } else if l.contains("gpu") {
                "gpu"
            } else if l.contains("cpu") || l.contains("peci") || l.starts_with("package") {
                "cpu"
            } else if l.contains("ssd") || l.contains("drive") || l.contains("nvme") {
                "storage"
            } else if l.contains("skin") || l.contains("palm") || l.contains("touchpad") {
                "skin"
            } else if chip == "acpitz" || chip.starts_with("pch") || l.contains("pch") {
                "board"
            } else {
                "other"
            };
            (cat, false)
        }
    }
}

/// A plausible temperature: sensors also report trends, synthetic fan
/// numbers and zeros for absent parts.
pub fn plausible_celsius(c: f64) -> bool {
    (10.0..=130.0).contains(&c)
}

fn hwmon_dirs() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir("/sys/class/hwmon")
        .map(|it| it.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    dirs.sort();
    dirs
}

fn indexed_inputs(dir: &Path, prefix: &str) -> Vec<(u32, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(it) = fs::read_dir(dir) {
        for e in it.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(rest) = name.strip_prefix(prefix).and_then(|r| r.strip_suffix("_input")) {
                if let Ok(i) = rest.parse::<u32>() {
                    out.push((i, e.path()));
                }
            }
        }
    }
    out.sort_by_key(|(i, _)| *i);
    out
}

/// Every hwmon temperature and fan, plus thermal zones the hwmon chips do
/// not already cover (a one-off reading; [`Sensors`] keeps the names between
/// readings).
pub fn read_sensors() -> (Vec<Temp>, Vec<Fan>) {
    Sensors::default().read()
}

/// How often [`Sensors`] looks for sensors again (a plugged-in drive, say).
const SENSORS_REFRESH: Duration = Duration::from_secs(30);

/// One sensor found by [`Sensors`]: where its value is and what it is called.
#[derive(Debug, Clone)]
struct Sensor {
    input: PathBuf,
    chip: String,
    label: String,
    /// `None` for a fan.
    category: Option<(&'static str, bool)>,
    /// A GPU card's fan: 0 rpm means the platform drives it (not shown).
    gpu_fan: bool,
}

/// The sensors, found once and then only read: a reading opens each value
/// file, not the chip names and labels (on a Mac with an SMC that is about a
/// third of the work).
#[derive(Debug, Default)]
pub struct Sensors {
    list: Vec<Sensor>,
    found: Option<Instant>,
}

impl Sensors {
    fn discover(&mut self) {
        self.list.clear();
        let mut chips_seen = Vec::new();
        for dir in hwmon_dirs() {
            let chip = read_trim(dir.join("name")).unwrap_or_else(|| "hwmon".into());
            chips_seen.push(chip.clone());
            for (i, input) in indexed_inputs(&dir, "temp") {
                let label = read_trim(dir.join(format!("temp{i}_label"))).unwrap_or_default();
                if label.to_ascii_lowercase().starts_with("fan") {
                    continue; // Apple's synthetic fan "temperature" is a fan setting
                }
                let category = classify_temp(&chip, &label);
                let label = if label.is_empty() { format!("temp{i}") } else { label };
                self.list.push(Sensor { input, chip: chip.clone(), label, category: Some(category), gpu_fan: false });
            }
            for (i, input) in indexed_inputs(&dir, "fan") {
                let gpu_fan = matches!(chip.as_str(), "amdgpu" | "radeon" | "nouveau");
                let label = read_trim(dir.join(format!("fan{i}_label")))
                    .unwrap_or_else(|| if gpu_fan { "GPU".to_string() } else { format!("Fan {i}") });
                self.list.push(Sensor { input, chip: chip.clone(), label, category: None, gpu_fan });
            }
        }
        if let Ok(it) = fs::read_dir("/sys/class/thermal") {
            let mut zones: Vec<PathBuf> = it
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.file_name().map(|n| n.to_string_lossy().starts_with("thermal_zone")).unwrap_or(false))
                .collect();
            zones.sort();
            for z in zones {
                let Some(kind) = read_trim(z.join("type")) else { continue };
                if chips_seen.iter().any(|c| c == &kind) {
                    continue;
                }
                let category = classify_temp(&kind, &kind);
                self.list.push(Sensor { input: z.join("temp"), chip: kind.clone(), label: kind, category: Some(category), gpu_fan: false });
            }
        }
        self.found = Some(Instant::now());
    }

    /// Reads every temperature and fan.
    pub fn read(&mut self) -> (Vec<Temp>, Vec<Fan>) {
        if self.found.is_none_or(|t| t.elapsed() >= SENSORS_REFRESH) {
            self.discover();
        }
        let mut temps = Vec::new();
        let mut fans = Vec::new();
        for s in &self.list {
            match s.category {
                Some((category, primary)) => {
                    let Some(milli) = read_i64(&s.input) else { continue };
                    let c = milli as f64 / 1000.0;
                    if plausible_celsius(c) {
                        temps.push(Temp { chip: s.chip.clone(), label: s.label.clone(), category, celsius: c, primary });
                    }
                }
                None => {
                    let Some(rpm) = read_u64(&s.input) else { continue };
                    if !(s.gpu_fan && rpm == 0) {
                        fans.push(Fan { chip: s.chip.clone(), label: s.label.clone(), rpm });
                    }
                }
            }
        }
        mark_primaries(&mut temps);
        (temps, fans)
    }
}

/// One primary per category at most; a category with none gets its hottest
/// sensor for cpu/gpu/storage (Apple SMC labels everything its own way).
pub fn mark_primaries(temps: &mut [Temp]) {
    for cat in ["cpu", "gpu", "storage", "battery"] {
        let mut seen = false;
        for t in temps.iter_mut().filter(|t| t.category == cat) {
            if t.primary {
                if seen {
                    t.primary = false;
                }
                seen = true;
            }
        }
        if !seen {
            if let Some(best) = temps
                .iter_mut()
                .filter(|t| t.category == cat)
                .max_by(|a, b| a.celsius.partial_cmp(&b.celsius).unwrap_or(std::cmp::Ordering::Equal))
            {
                best.primary = true;
            }
        }
    }
}

/* ── Disks ───────────────────────────────────────────────────── */

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Mount {
    pub device: String,
    pub mount: String,
    pub fs: String,
    pub total: u64,
    pub used: u64,
    pub free: u64,
}

const SKIP_FS: &[&str] = &["squashfs", "overlay", "tmpfs", "devtmpfs", "ramfs", "iso9660", "udf", "fuse.portal"];

/// Real filesystems from `/proc/mounts`: one entry per device (its first
/// mount point), no loop devices or snaps.
pub fn parse_mounts(text: &str) -> Vec<(String, String, String)> {
    let mut seen = Vec::<String>::new();
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 3 {
            continue;
        }
        let (dev, mnt, fs) = (f[0], unescape_mount(f[1]), f[2]);
        if !dev.starts_with("/dev/") || dev.starts_with("/dev/loop") || SKIP_FS.contains(&fs) {
            continue;
        }
        if mnt.starts_with("/snap/") || seen.iter().any(|d| d == dev) {
            continue;
        }
        seen.push(dev.to_string());
        out.push((dev.to_string(), mnt, fs.to_string()));
    }
    out
}

fn unescape_mount(s: &str) -> String {
    s.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\")
}

pub fn statvfs(path: &str) -> Option<(u64, u64, u64)> {
    let c = std::ffi::CString::new(path).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: a valid C string and a zeroed out-struct of the right type.
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frsize = if st.f_frsize > 0 { st.f_frsize } else { st.f_bsize } as u64;
    let total = st.f_blocks as u64 * frsize;
    let free = st.f_bavail as u64 * frsize;
    let used = total.saturating_sub(st.f_bfree as u64 * frsize);
    Some((total, used, free))
}

pub fn read_mounts() -> Vec<Mount> {
    let text = read("/proc/mounts").unwrap_or_default();
    parse_mounts(&text)
        .into_iter()
        .filter_map(|(device, mount, fs)| {
            let (total, used, free) = statvfs(&mount)?;
            (total > 0).then_some(Mount { device, mount, fs, total, used, free })
        })
        .collect()
}

/// Bytes read and written so far per whole disk (`/proc/diskstats`).
pub fn parse_diskstats(text: &str, is_disk: impl Fn(&str) -> bool) -> Vec<(String, u64, u64)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        if f.len() < 10 {
            continue;
        }
        let name = f[2];
        if !is_disk(name) {
            continue;
        }
        let rd: u64 = f[5].parse().unwrap_or(0);
        let wr: u64 = f[9].parse().unwrap_or(0);
        out.push((name.to_string(), rd * 512, wr * 512));
    }
    out
}

/// A whole physical disk: listed in `/sys/block`, not a loop, RAM or zram
/// device.
pub fn is_physical_disk(name: &str) -> bool {
    if name.starts_with("loop") || name.starts_with("ram") || name.starts_with("zram") || name.starts_with("dm-") || name.starts_with("sr") {
        return false;
    }
    Path::new("/sys/block").join(name).exists()
}

pub fn read_diskstats() -> Vec<(String, u64, u64)> {
    parse_diskstats(&read("/proc/diskstats").unwrap_or_default(), is_physical_disk)
}

/* ── Network ─────────────────────────────────────────────────── */

/// Bytes received and sent per interface (`/proc/net/dev`), no loopback.
pub fn parse_net_dev(text: &str) -> Vec<(String, u64, u64)> {
    let mut out = Vec::new();
    for line in text.lines().skip(2) {
        let Some((name, rest)) = line.split_once(':') else { continue };
        let name = name.trim();
        if name == "lo" {
            continue;
        }
        let f: Vec<u64> = rest.split_whitespace().filter_map(|p| p.parse().ok()).collect();
        if f.len() < 9 {
            continue;
        }
        out.push((name.to_string(), f[0], f[8]));
    }
    out
}

pub fn read_net_dev() -> Vec<(String, u64, u64)> {
    parse_net_dev(&read("/proc/net/dev").unwrap_or_default())
}

pub fn iface_up(name: &str) -> bool {
    read_trim(format!("/sys/class/net/{name}/operstate")).map(|s| s == "up").unwrap_or(false)
}

/* ── Battery ─────────────────────────────────────────────────── */

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Battery {
    pub name: String,
    pub percent: f64,
    pub status: String,
    pub watts: Option<f64>,
    /// Minutes to empty while discharging, to full while charging.
    pub minutes_left: Option<f64>,
    pub health: Option<f64>,
}

pub fn read_batteries() -> Vec<Battery> {
    let mut out = Vec::new();
    let Ok(it) = fs::read_dir("/sys/class/power_supply") else { return out };
    let mut dirs: Vec<PathBuf> = it.flatten().map(|e| e.path()).collect();
    dirs.sort();
    for d in dirs {
        if read_trim(d.join("type")).as_deref() != Some("Battery") {
            continue;
        }
        if read_trim(d.join("scope")).as_deref() == Some("Device") {
            continue; // a mouse or headset
        }
        let Some(percent) = read_u64(d.join("capacity")) else { continue };
        let status = read_trim(d.join("status")).unwrap_or_else(|| "Unknown".into());
        let volt = read_u64(d.join("voltage_now")).map(|v| v as f64 / 1e6);
        let watts = read_u64(d.join("power_now"))
            .map(|p| p as f64 / 1e6)
            .or_else(|| Some(read_u64(d.join("current_now"))? as f64 / 1e6 * volt?))
            .filter(|w| *w > 0.05);
        let (now, full, design) = match (read_u64(d.join("energy_now")), read_u64(d.join("energy_full"))) {
            (Some(n), Some(f)) => (Some(n as f64 / 1e6), Some(f as f64 / 1e6), read_u64(d.join("energy_full_design")).map(|v| v as f64 / 1e6)),
            _ => {
                let v = volt.unwrap_or(0.0);
                (
                    read_u64(d.join("charge_now")).map(|c| c as f64 / 1e6 * v),
                    read_u64(d.join("charge_full")).map(|c| c as f64 / 1e6 * v),
                    read_u64(d.join("charge_full_design")).map(|c| c as f64 / 1e6 * v),
                )
            }
        };
        let minutes_left = match (watts, now, full, status.as_str()) {
            (Some(w), Some(n), _, "Discharging") if n > 0.0 => Some(n / w * 60.0),
            (Some(w), Some(n), Some(f), "Charging") if f > n => Some((f - n) / w * 60.0),
            _ => None,
        };
        let health = match (full, design) {
            (Some(f), Some(d)) if d > 0.0 => Some((f / d * 100.0).min(100.0)),
            _ => None,
        };
        out.push(Battery {
            name: d.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            percent: percent as f64,
            status,
            watts,
            minutes_left,
            health,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_stat_totals_and_cores() {
        let (t, cores) = parse_proc_stat(
            "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 50 0 25 400 25 0 0 0 0 0\ncpu1 50 0 25 400 25 0 0 0 0 0\nintr 1 2 3\n",
        );
        assert_eq!(t, CpuTimes { busy: 150, total: 1000 });
        assert_eq!(cores.len(), 2);
        let later = CpuTimes { busy: 250, total: 1200 };
        assert!((later.usage_since(&t) - 50.0).abs() < 1e-9);
        assert_eq!(t.usage_since(&t), 0.0);
    }

    #[test]
    fn meminfo_used_is_total_minus_available() {
        let m = parse_meminfo("MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\nBuffers: 10 kB\nCached: 200 kB\nSwapTotal: 500 kB\nSwapFree: 400 kB\n");
        assert_eq!(m.total, 1000 * 1024);
        assert_eq!(m.used, 600 * 1024);
        assert_eq!(m.swap_used, 100 * 1024);
        assert!((m.percent() - 60.0).abs() < 1e-9);
    }

    #[test]
    fn cpuinfo_model_and_mhz() {
        let t = "processor\t: 0\nmodel name\t: Intel(R) Core(TM)  i9-9880H CPU @ 2.30GHz\ncpu MHz\t\t: 2300.000\nprocessor\t: 1\ncpu MHz\t\t: 4100.5\n";
        assert_eq!(parse_cpu_model(t).as_deref(), Some("Intel(R) Core(TM) i9-9880H CPU @ 2.30GHz"));
        assert_eq!(parse_cpuinfo_mhz(t), vec![2300.0, 4100.5]);
    }

    #[test]
    fn temps_are_classified() {
        assert_eq!(classify_temp("coretemp", "Package id 0"), ("cpu", true));
        assert_eq!(classify_temp("coretemp", "Core 3"), ("cpu", false));
        assert_eq!(classify_temp("amdgpu", "edge"), ("gpu", true));
        assert_eq!(classify_temp("amdgpu", "junction"), ("gpu", false));
        assert_eq!(classify_temp("nvme", "Composite"), ("storage", true));
        assert_eq!(classify_temp("macsmc_hwmon", "GPU AMD Die Digital Temperature (TGDD)").0, "gpu");
        assert_eq!(classify_temp("macsmc_hwmon", "Palm Rest Temperature (Ts0P)").0, "skin");
        assert_eq!(classify_temp("macsmc_battery", "Battery").0, "battery");
        assert!(!plausible_celsius(0.0));
        assert!(!plausible_celsius(-0.136));
        assert!(plausible_celsius(74.0));
    }

    #[test]
    fn one_primary_per_category() {
        let t = |chip: &str, label: &str, c: f64| {
            let (category, primary) = classify_temp(chip, label);
            Temp { chip: chip.into(), label: label.into(), category, celsius: c, primary }
        };
        let mut temps = vec![
            t("macsmc_hwmon", "GPU Die", 70.0),
            t("macsmc_hwmon", "GPU VR", 60.0),
            t("coretemp", "Package id 0", 72.0),
            t("x86_pkg_temp", "x86_pkg_temp", 72.0),
        ];
        mark_primaries(&mut temps);
        assert!(temps[0].primary && !temps[1].primary);
        assert!(temps[2].primary && !temps[3].primary);
    }

    #[test]
    fn mounts_keep_real_filesystems_once() {
        let text = "proc /proc proc rw 0 0\n/dev/nvme0n1p2 / ext4 rw 0 0\n/dev/nvme0n1p2 /home/x/bind ext4 rw 0 0\n/dev/loop3 /snap/core squashfs ro 0 0\ntmpfs /run tmpfs rw 0 0\n/dev/sda1 /media/My\\040Disk vfat rw 0 0\n";
        let m = parse_mounts(text);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].1, "/");
        assert_eq!(m[1].1, "/media/My Disk");
    }

    #[test]
    fn diskstats_and_net_dev() {
        let d = parse_diskstats(
            " 259 0 nvme0n1 326830 86173 58393488 65085 51933 107412 2520032 73881 0 1 2\n 259 1 nvme0n1p1 129 0 7552 19 1 0 8 0 0 16 19\n",
            |n| n == "nvme0n1",
        );
        assert_eq!(d, vec![("nvme0n1".to_string(), 58393488 * 512, 2520032 * 512)]);
        let n = parse_net_dev("h1\nh2\n    lo: 1 2 0 0 0 0 0 0 3 4 0 0 0 0 0 0\n  wlan0: 1000 5 0 0 0 0 0 0 2000 6 0 0 0 0 0 0\n");
        assert_eq!(n, vec![("wlan0".to_string(), 1000, 2000)]);
    }

    #[test]
    fn loadavg_and_uptime() {
        assert_eq!(parse_loadavg("1.50 0.75 0.25 2/900 1234"), [1.5, 0.75, 0.25]);
        assert_eq!(parse_uptime("12345.67 99999.00"), 12345.67);
    }
}
