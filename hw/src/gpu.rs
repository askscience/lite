//! Graphics cards from `/sys/bus/pci/devices` (class 0x03): vendor, model,
//! driver, VRAM, integrated or discrete. LiteAura's installer probe
//! (`detect_gpus`) and Monitor's sysfs reader, without `lspci`.
//!
//! VRAM comes from amdgpu's `mem_info_vram_total`, Intel's discrete
//! `lmem_total_bytes`, and for NVIDIA from `nvidia-smi` when the driver
//! installed it (the proprietary driver has no sysfs file for it).

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Vendor {
    Amd,
    Nvidia,
    Intel,
    Other,
}

impl Vendor {
    pub fn from_pci(id: &str) -> Vendor {
        match id.trim().to_ascii_lowercase().as_str() {
            "0x1002" => Vendor::Amd,
            "0x10de" => Vendor::Nvidia,
            "0x8086" => Vendor::Intel,
            _ => Vendor::Other,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Vendor::Amd => "AMD",
            Vendor::Nvidia => "NVIDIA",
            Vendor::Intel => "Intel",
            Vendor::Other => "Other",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Gpu {
    pub vendor: Vendor,
    pub model: String,
    /// PCI address, `0000:03:00.0`.
    pub pci: String,
    /// PCI device id, `0x7340`.
    pub device: String,
    /// The kernel driver bound to it (`amdgpu`, `i915`, `xe`, `nvidia`,
    /// `nouveau`...), empty when none.
    pub driver: String,
    /// Dedicated memory in bytes, when known.
    pub vram: Option<u64>,
    /// Shares the system's memory (an iGPU or an APU).
    pub integrated: bool,
    /// AMD Navi 10/12/14 (RDNA1, gfx1010-1012): the cards LiteAura's Strata
    /// engine runs the local model on.
    pub rdna1: bool,
}

impl Gpu {
    /// A card that can run GPU models: discrete, its driver loaded.
    pub fn usable_for_ai(&self) -> bool {
        !self.integrated && !self.driver.is_empty() && self.driver != "vfio-pci"
    }
}

/// AMD Navi 10, 12 and 14 PCI device ids (LiteAura's `rdna1_device`).
pub fn rdna1_device(device: &str) -> bool {
    matches!(
        device.trim().to_ascii_lowercase().as_str(),
        "0x7310" | "0x7312" | "0x7318" | "0x7319" | "0x731a" | "0x731b" | "0x731e" | "0x731f" | "0x7340" | "0x7341" | "0x7343" | "0x7347" | "0x734f" | "0x7360" | "0x7362"
    )
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn read_u64(p: &Path) -> Option<u64> {
    read(p).parse().ok()
}

/// Every display controller under `root` (`/` for this machine), in PCI order.
/// `nvidia_smi`: ask `nvidia-smi` for NVIDIA VRAM (off in tests).
pub fn probe(root: &Path, nvidia_smi: bool) -> Vec<Gpu> {
    let Ok(dir) = std::fs::read_dir(root.join("sys/bus/pci/devices")) else { return Vec::new() };
    let mut paths: Vec<PathBuf> = dir.flatten().map(|e| e.path()).collect();
    paths.sort();
    let mut out = Vec::new();
    for dev in paths {
        let class = read(&dev.join("class"));
        if !class.starts_with("0x03") {
            continue;
        }
        let vendor = Vendor::from_pci(&read(&dev.join("vendor")));
        let device = read(&dev.join("device")).to_ascii_lowercase();
        let pci = dev.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let driver = std::fs::read_link(dev.join("driver")).ok().and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
        let mut g = Gpu { vendor, model: String::new(), pci: pci.clone(), device: device.clone(), driver, vram: None, integrated: false, rdna1: vendor == Vendor::Amd && rdna1_device(&device) };
        match vendor {
            Vendor::Amd => {
                g.vram = read_u64(&dev.join("mem_info_vram_total")).filter(|v| *v > 0);
                g.model = read(&dev.join("product_name"));
                // An APU's carve-out is small; a card has its own gigabytes.
                g.integrated = g.vram.is_some_and(|v| v <= 2 << 30) || (g.vram.is_none() && pci.starts_with("0000:00:"));
            }
            Vendor::Intel => {
                g.vram = intel_lmem(&dev);
                g.integrated = g.vram.is_none();
            }
            Vendor::Nvidia => {
                g.model = nvidia_model(root, &pci);
                if nvidia_smi && g.driver == "nvidia" {
                    g.vram = nvidia_smi_vram(&pci);
                }
            }
            Vendor::Other => g.integrated = true,
        }
        if g.model.is_empty() {
            g.model = pci_ids_name(root, &read(&dev.join("vendor")), &device).map(|n| format!("{} {n}", vendor.name())).unwrap_or_else(|| format!("{} {}", vendor.name(), device));
        }
        out.push(g);
    }
    out
}

/// i915 and xe discrete cards: local memory under the card's DRM node.
fn intel_lmem(dev: &Path) -> Option<u64> {
    let drm = std::fs::read_dir(dev.join("drm")).ok()?;
    for e in drm.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if !n.starts_with("card") {
            continue;
        }
        if let Some(v) = read_u64(&e.path().join("lmem_total_bytes")).filter(|v| *v > 0) {
            return Some(v);
        }
    }
    // xe: one VRAM region per tile.
    read_u64(&dev.join("tile0/vram0/size")).filter(|v| *v > 0)
}

fn nvidia_model(root: &Path, pci: &str) -> String {
    let info = read(&root.join(format!("proc/driver/nvidia/gpus/{pci}/information")));
    info.lines().find_map(|l| l.strip_prefix("Model:").map(|m| m.trim().to_string())).unwrap_or_default()
}

fn nvidia_smi_vram(pci: &str) -> Option<u64> {
    let out = Command::new("nvidia-smi").args(["--query-gpu=pci.bus_id,memory.total", "--format=csv,noheader,nounits"]).output().ok()?;
    parse_nvidia_smi(&String::from_utf8_lossy(&out.stdout), pci)
}

/// `00000000:01:00.0, 8192` lines: MiB of the card at `pci`.
pub fn parse_nvidia_smi(text: &str, pci: &str) -> Option<u64> {
    let want = pci.to_ascii_lowercase();
    let want = want.split_once(':').map(|(_, r)| r).unwrap_or(&want);
    text.lines().find_map(|l| {
        let (bus, mib) = l.split_once(',')?;
        let bus = bus.trim().to_ascii_lowercase();
        let bus = bus.split_once(':').map(|(_, r)| r.to_string()).unwrap_or(bus);
        (bus == want).then(|| mib.trim().parse::<u64>().ok().map(|m| m << 20))?
    })
}

/// The product in a `pci.ids` file when the system has one (hwdata, pciutils).
fn pci_ids_name(root: &Path, vendor: &str, device: &str) -> Option<String> {
    let v = vendor.trim().trim_start_matches("0x").to_ascii_lowercase();
    let d = device.trim().trim_start_matches("0x").to_ascii_lowercase();
    for p in ["usr/share/hwdata/pci.ids", "usr/share/misc/pci.ids", "usr/share/pci.ids"] {
        let Ok(text) = std::fs::read_to_string(root.join(p)) else { continue };
        let mut in_vendor = false;
        for line in text.lines() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            if !line.starts_with('\t') {
                if in_vendor {
                    break;
                }
                if line.len() > 6 && line[..4].eq_ignore_ascii_case(&v) {
                    in_vendor = true;
                }
            } else if in_vendor && !line.starts_with("\t\t") {
                let l = line.trim_start();
                if l.len() > 6 && l[..4].eq_ignore_ascii_case(&d) {
                    let name = l[4..].trim();
                    // `Navi 14 [Radeon RX 5500/5500M / Pro 5500M]`: the bracket is the product.
                    let name = name.rsplit_once('[').and_then(|(_, b)| b.strip_suffix(']')).unwrap_or(name);
                    return Some(name.to_string());
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nvidia_smi_lines() {
        let t = "00000000:01:00.0, 8192\n00000000:02:00.0, 24576\n";
        assert_eq!(parse_nvidia_smi(t, "0000:02:00.0"), Some(24576 << 20));
        assert_eq!(parse_nvidia_smi(t, "0000:03:00.0"), None);
    }

    #[test]
    fn rdna1_ids() {
        assert!(rdna1_device("0x7340"));
        assert!(!rdna1_device("0x73bf"));
    }
}
