//! Graphics cards: amdgpu and Intel (i915/xe) from sysfs, per-process use
//! from DRM `fdinfo`, NVIDIA through `nvidia-smi` when it is installed.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::sys::{read_trim, read_u64};

#[derive(Debug, Clone, Serialize, Default)]
pub struct Gpu {
    pub card: String,
    pub driver: String,
    pub name: String,
    /// PCI address (`0000:03:00.0`), the key DRM clients name their card by.
    #[serde(skip)]
    pub pdev: String,
    pub busy: Option<f64>,
    /// True when `busy` is summed from the processes' own counters (Intel):
    /// processes of other users are not visible, so it is a floor.
    pub busy_estimated: bool,
    pub vram_used: Option<u64>,
    pub vram_total: Option<u64>,
    pub temp: Option<f64>,
    pub freq_mhz: Option<f64>,
    pub power_w: Option<f64>,
}

const DRIVERS: &[&str] = &["amdgpu", "radeon", "i915", "xe", "nouveau", "nvidia"];

fn driver_of(device: &Path) -> Option<String> {
    fs::read_link(device.join("driver")).ok()?.file_name().map(|n| n.to_string_lossy().to_string())
}

fn hwmon_of(device: &Path) -> Option<PathBuf> {
    fs::read_dir(device.join("hwmon")).ok()?.flatten().map(|e| e.path()).next()
}

/// The current shader clock from amdgpu's `pp_dpm_sclk` (`1: 1450Mhz *`).
pub fn parse_dpm_current(text: &str) -> Option<f64> {
    let line = text.lines().find(|l| l.trim_end().ends_with('*'))?;
    let (_, rest) = line.split_once(':')?;
    let digits: String = rest.trim().chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse().ok()
}

fn vendor_name(driver: &str, device: &Path) -> String {
    if let Some(name) = read_trim(device.join("product_name")) {
        return name;
    }
    match driver {
        "amdgpu" | "radeon" => "AMD Radeon".into(),
        "i915" | "xe" => "Intel Graphics".into(),
        "nouveau" | "nvidia" => "NVIDIA".into(),
        other => other.into(),
    }
}

/// Cards from `/sys/class/drm`, without the per-process estimate.
pub fn read_cards() -> Vec<Gpu> {
    let mut out = Vec::new();
    let Ok(it) = fs::read_dir("/sys/class/drm") else { return out };
    let mut cards: Vec<PathBuf> = it
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let n = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            n.starts_with("card") && n[4..].chars().all(|c| c.is_ascii_digit()) && n.len() > 4
        })
        .collect();
    cards.sort();
    for card in cards {
        let device = card.join("device");
        let Some(driver) = driver_of(&device) else { continue };
        if !DRIVERS.contains(&driver.as_str()) || driver == "nvidia" {
            continue; // nvidia comes from nvidia-smi
        }
        let pdev = fs::canonicalize(&device)
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_default();
        let hw = hwmon_of(&device);
        let temp = hw.as_ref().and_then(|h| read_u64(h.join("temp1_input"))).map(|m| m as f64 / 1000.0).filter(|c| *c > 1.0);
        let power_w = hw
            .as_ref()
            .and_then(|h| read_u64(h.join("power1_average")).or_else(|| read_u64(h.join("power1_input"))))
            .map(|uw| uw as f64 / 1e6);
        let mut g = Gpu {
            card: card.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            name: vendor_name(&driver, &device),
            pdev,
            temp,
            power_w,
            ..Default::default()
        };
        match driver.as_str() {
            "amdgpu" | "radeon" => {
                g.busy = read_u64(device.join("gpu_busy_percent")).map(|v| v as f64);
                g.vram_used = read_u64(device.join("mem_info_vram_used"));
                g.vram_total = read_u64(device.join("mem_info_vram_total")).filter(|v| *v > 0);
                g.freq_mhz = fs::read_to_string(device.join("pp_dpm_sclk")).ok().and_then(|t| parse_dpm_current(&t));
            }
            _ => {
                g.freq_mhz = read_u64(card.join("gt_cur_freq_mhz"))
                    .or_else(|| read_u64(card.join("gt/gt0/rps_cur_freq_mhz")))
                    .or_else(|| read_u64(card.join("device/tile0/gt0/freq0/cur_freq")))
                    .map(|v| v as f64);
            }
        }
        g.driver = driver;
        out.push(g);
    }
    out
}

/* ── DRM clients (fdinfo) ────────────────────────────────────── */

/// One open DRM client as `fdinfo` describes it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DrmClient {
    pub driver: String,
    pub pdev: String,
    pub client_id: u64,
    /// Busy time of every engine summed, in nanoseconds.
    pub engine_ns: u64,
    pub vram: u64,
}

fn kib(v: &str) -> u64 {
    let mut parts = v.split_whitespace();
    let n: u64 = parts.next().and_then(|n| n.parse().ok()).unwrap_or(0);
    match parts.next() {
        Some("KiB") => n * 1024,
        Some("MiB") => n * 1024 * 1024,
        Some("GiB") => n * 1024 * 1024 * 1024,
        _ => n,
    }
}

/// Parse one `fdinfo` file; `None` when it is not a DRM client.
pub fn parse_fdinfo(text: &str) -> Option<DrmClient> {
    let mut c = DrmClient::default();
    let mut is_drm = false;
    let mut total_vram = None;
    for line in text.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        match k.trim() {
            "drm-driver" => {
                is_drm = true;
                c.driver = v.to_string();
            }
            "drm-pdev" => c.pdev = v.to_string(),
            "drm-client-id" => c.client_id = v.parse().unwrap_or(0),
            "drm-memory-vram" => c.vram = kib(v),
            "drm-total-vram" | "drm-total-vram0" | "drm-total-local0" => total_vram = Some(kib(v)),
            key if key.starts_with("drm-engine-") && !key.starts_with("drm-engine-capacity") => {
                c.engine_ns += v.split_whitespace().next().and_then(|n| n.parse::<u64>().ok()).unwrap_or(0);
            }
            _ => {}
        }
    }
    if c.vram == 0 {
        c.vram = total_vram.unwrap_or(0);
    }
    is_drm.then_some(c)
}

/// The DRM clients a process has open, one per (card, client id): the same
/// client is often reachable through several file descriptors.
pub fn process_clients(pid: i32) -> Vec<DrmClient> {
    let mut out: Vec<DrmClient> = Vec::new();
    let Ok(fds) = fs::read_dir(format!("/proc/{pid}/fd")) else { return out };
    for fd in fds.flatten() {
        let Ok(target) = fs::read_link(fd.path()) else { continue };
        if !target.starts_with("/dev/dri/") {
            continue;
        }
        let Ok(text) = fs::read_to_string(format!("/proc/{pid}/fdinfo/{}", fd.file_name().to_string_lossy())) else {
            continue;
        };
        let Some(c) = parse_fdinfo(&text) else { continue };
        if out.iter().any(|o| o.pdev == c.pdev && o.client_id == c.client_id) {
            continue;
        }
        out.push(c);
    }
    out
}

/* ── NVIDIA ──────────────────────────────────────────────────── */

fn nvidia_smi() -> Option<&'static PathBuf> {
    static PATH: OnceLock<Option<PathBuf>> = OnceLock::new();
    PATH.get_or_init(|| {
        let path = std::env::var_os("PATH")?;
        std::env::split_paths(&path).map(|d| d.join("nvidia-smi")).find(|p| p.is_file())
    })
    .as_ref()
}

/// Run a command for at most two seconds and return its stdout.
fn run_bounded(cmd: &Path, args: &[&str]) -> Option<String> {
    let mut child = Command::new(cmd).args(args).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let mut out = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut out).ok()?;
    Some(out)
}

/// `nvidia-smi --query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu,clocks.gr,power.draw`
pub fn parse_nvidia_gpus(text: &str) -> Vec<Gpu> {
    text.lines()
        .enumerate()
        .filter_map(|(i, l)| {
            let f: Vec<&str> = l.split(',').map(str::trim).collect();
            if f.len() < 5 {
                return None;
            }
            let num = |s: &str| s.parse::<f64>().ok();
            Some(Gpu {
                card: format!("nvidia{i}"),
                driver: "nvidia".into(),
                name: f[0].to_string(),
                busy: num(f[1]),
                vram_used: num(f[2]).map(|m| (m * 1024.0 * 1024.0) as u64),
                vram_total: num(f[3]).map(|m| (m * 1024.0 * 1024.0) as u64),
                temp: num(f[4]),
                freq_mhz: f.get(5).and_then(|s| num(s)),
                power_w: f.get(6).and_then(|s| num(s)),
                ..Default::default()
            })
        })
        .collect()
}

/// `nvidia-smi --query-compute-apps=pid,used_memory`: pid → bytes.
pub fn parse_nvidia_apps(text: &str) -> HashMap<i32, u64> {
    let mut out = HashMap::new();
    for l in text.lines() {
        let f: Vec<&str> = l.split(',').map(str::trim).collect();
        if let (Some(pid), Some(mib)) = (f.first().and_then(|p| p.parse().ok()), f.get(1).and_then(|m| m.parse::<u64>().ok())) {
            *out.entry(pid).or_insert(0) += mib * 1024 * 1024;
        }
    }
    out
}

/// Whether `nvidia-smi` is installed (looked up once).
pub fn has_nvidia() -> bool {
    nvidia_smi().is_some()
}

pub fn read_nvidia() -> (Vec<Gpu>, HashMap<i32, u64>) {
    let Some(smi) = nvidia_smi() else { return (Vec::new(), HashMap::new()) };
    let gpus = run_bounded(
        smi,
        &["--query-gpu=name,utilization.gpu,memory.used,memory.total,temperature.gpu,clocks.gr,power.draw", "--format=csv,noheader,nounits"],
    )
    .map(|t| parse_nvidia_gpus(&t))
    .unwrap_or_default();
    let apps = if gpus.is_empty() {
        HashMap::new()
    } else {
        run_bounded(smi, &["--query-compute-apps=pid,used_memory", "--format=csv,noheader,nounits"])
            .map(|t| parse_nvidia_apps(&t))
            .unwrap_or_default()
    };
    (gpus, apps)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amdgpu_fdinfo() {
        let c = parse_fdinfo("pos:\t0\ndrm-driver:\tamdgpu\ndrm-client-id:\t41\ndrm-pdev:\t0000:03:00.0\ndrm-total-vram:\t1729336 KiB\ndrm-memory-vram:\t1729336 KiB\ndrm-memory-gtt: \t3132 KiB\ndrm-engine-gfx:\t5364922 ns\ndrm-engine-compute:\t240700 ns\n").unwrap();
        assert_eq!(c.driver, "amdgpu");
        assert_eq!(c.client_id, 41);
        assert_eq!(c.pdev, "0000:03:00.0");
        assert_eq!(c.vram, 1729336 * 1024);
        assert_eq!(c.engine_ns, 5364922 + 240700);
        assert!(parse_fdinfo("pos: 0\nflags: 02\n").is_none());
    }

    #[test]
    fn i915_fdinfo() {
        let c = parse_fdinfo("drm-driver:\ti915\ndrm-pdev:\t0000:00:02.0\ndrm-client-id:\t7\ndrm-engine-render:\t1000 ns\ndrm-engine-video:\t500 ns\ndrm-engine-capacity-video:\t2\n").unwrap();
        assert_eq!(c.engine_ns, 1500);
        assert_eq!(c.vram, 0);
    }

    #[test]
    fn dpm_and_nvidia() {
        assert_eq!(parse_dpm_current("0: 300Mhz\n1: 1450Mhz *\n"), Some(1450.0));
        assert_eq!(parse_dpm_current("S: 0Mhz *\n1: 300Mhz\n"), Some(0.0));
        let g = parse_nvidia_gpus("NVIDIA GeForce RTX 3060, 37, 2048, 12288, 61, 1800, 95.5\n");
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].busy, Some(37.0));
        assert_eq!(g[0].vram_total, Some(12288 * 1024 * 1024));
        let a = parse_nvidia_apps("4242, 3000\n4242, 100\n");
        assert_eq!(a.get(&4242), Some(&(3100 * 1024 * 1024)));
    }
}
