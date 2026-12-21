//! lite-hw: what machine Lite runs on, and which local engines it can carry.
//!
//! One probe (`/proc`, `/sys`, no library, no root) gives the processor
//! ([`cpu`]), the memory and the graphics cards ([`gpu`]), and a [`Tier`]
//! every local engine is chosen by:
//!
//! | Tier | Typical machine | Rule |
//! |---|---|---|
//! | `minimal` | the Atom N2600 netbook, 1 GB | less than 3 GiB of RAM, or two cores or fewer without AVX |
//! | `mid` | an ordinary laptop | anything between |
//! | `strong` | a recent desktop or laptop | 4+ cores, AVX2 + FMA + F16C (x86-64-v3) or NEON with dot product, 8+ GiB |
//! | `gpu` | a card with its own memory | a discrete AMD, NVIDIA or Intel card, its driver loaded, 4+ GiB of VRAM (or NVIDIA with VRAM unknown), 8+ GiB of RAM |
//!
//! [`Machine::cpu_tier`] is the tier without the card (for engines that only
//! run on the processor). [`Machine::gpu_backend`] says what a GPU helper
//! would load at run time: CUDA, ROCm or Vulkan.
//!
//! [`machine`] probes once per process; [`Machine::probe_at`] reads a fake
//! root (tests).

pub mod cpu;
pub mod gpu;

use std::path::Path;
use std::sync::OnceLock;

use serde::Serialize;

pub use cpu::{Cpu, Flags};
pub use gpu::{Gpu, Vendor};

const GIB: u64 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    Minimal,
    Mid,
    Strong,
    Gpu,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Tier::Minimal => "minimal",
            Tier::Mid => "mid",
            Tier::Strong => "strong",
            Tier::Gpu => "gpu",
        }
    }

    pub fn parse(s: &str) -> Option<Tier> {
        match s.trim() {
            "minimal" => Some(Tier::Minimal),
            "mid" => Some(Tier::Mid),
            "strong" => Some(Tier::Strong),
            "gpu" => Some(Tier::Gpu),
            _ => None,
        }
    }
}

/// What a GPU engine would load at run time on this machine's best card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Backend {
    /// NVIDIA's proprietary driver.
    Cuda,
    /// AMD with the ROCm runtime installed.
    Rocm,
    /// Any card with a Vulkan driver (Mesa RADV, ANV, NVK, NVIDIA's own).
    Vulkan,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Machine {
    pub cpu: Cpu,
    /// Total RAM in bytes (0 unknown).
    pub ram: u64,
    pub gpus: Vec<Gpu>,
    pub tier: Tier,
}

/// This machine, probed once per process. `LITE_HW_TIER` forces the tier
/// (tests, or a user who knows better).
pub fn machine() -> &'static Machine {
    static M: OnceLock<Machine> = OnceLock::new();
    M.get_or_init(|| {
        let mut m = Machine::probe_at(Path::new("/"), true);
        if let Some(t) = std::env::var("LITE_HW_TIER").ok().and_then(|v| Tier::parse(&v)) {
            m.tier = t;
        }
        m
    })
}

/// Total RAM from `<root>/proc/meminfo`, in bytes (0 when unknown).
pub fn mem_total(root: &Path) -> u64 {
    std::fs::read_to_string(root.join("proc/meminfo"))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("MemTotal:").and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())))
        .map(|kib| kib * 1024)
        .unwrap_or(0)
}

/// Memory the kernel could give now (`MemAvailable`), in bytes.
pub fn mem_available(root: &Path) -> u64 {
    std::fs::read_to_string(root.join("proc/meminfo"))
        .ok()
        .and_then(|t| t.lines().find_map(|l| l.strip_prefix("MemAvailable:").and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())))
        .map(|kib| kib * 1024)
        .unwrap_or(0)
}

impl Machine {
    /// Reads the machine under `root`. `nvidia_smi`: ask `nvidia-smi` for
    /// NVIDIA VRAM.
    pub fn probe_at(root: &Path, nvidia_smi: bool) -> Machine {
        let cpu = cpu::probe(root);
        let ram = mem_total(root);
        let gpus = gpu::probe(root, nvidia_smi);
        let mut m = Machine { cpu, ram, gpus, tier: Tier::Mid };
        m.tier = m.classify();
        m
    }

    fn classify(&self) -> Tier {
        let cpu = self.cpu_tier();
        if cpu >= Tier::Mid && self.ram >= 8 * GIB && self.best_gpu().is_some() {
            return Tier::Gpu;
        }
        cpu
    }

    /// The tier counting the processor and memory only.
    pub fn cpu_tier(&self) -> Tier {
        let c = &self.cpu;
        let ram_known = self.ram > 0;
        if (ram_known && self.ram < 3 * GIB) || (c.physical_cores <= 2 && !c.flags.avx && !c.flags.neon) {
            return Tier::Minimal;
        }
        let fast_simd = c.flags.x86_64_v3() || (c.flags.neon && c.flags.dotprod);
        if c.physical_cores >= 4 && fast_simd && self.ram >= 8 * GIB {
            return Tier::Strong;
        }
        Tier::Mid
    }

    /// The netbook class: what `lite_ui::machine::is_slow` approximates.
    pub fn is_minimal(&self) -> bool {
        self.tier == Tier::Minimal
    }

    /// The card a GPU engine would use: discrete, driver loaded, 4+ GiB of
    /// VRAM (an NVIDIA card whose VRAM is unknown counts), the most VRAM first.
    pub fn best_gpu(&self) -> Option<&Gpu> {
        self.gpus
            .iter()
            .filter(|g| g.usable_for_ai())
            .filter(|g| match g.vram {
                Some(v) => v >= 4 * GIB,
                None => g.vendor == Vendor::Nvidia,
            })
            .max_by_key(|g| g.vram.unwrap_or(0))
    }

    /// What a GPU helper would load for [`Machine::best_gpu`]: CUDA with
    /// NVIDIA's driver, ROCm on AMD when its runtime is installed, else Vulkan.
    pub fn gpu_backend(&self) -> Option<Backend> {
        self.gpu_backend_at(Path::new("/"))
    }

    pub fn gpu_backend_at(&self, root: &Path) -> Option<Backend> {
        let g = self.best_gpu()?;
        Some(match (g.vendor, g.driver.as_str()) {
            (Vendor::Nvidia, "nvidia") => Backend::Cuda,
            (Vendor::Amd, _) if root.join("opt/rocm/lib").is_dir() => Backend::Rocm,
            _ => Backend::Vulkan,
        })
    }

    /// One line for logs: `mid · 4 cores/8 threads AVX2 · 15.5 GiB · AMD Radeon RX 6600 8 GiB`.
    pub fn summary(&self) -> String {
        let c = &self.cpu;
        let simd = if c.flags.avx512f {
            "AVX-512"
        } else if c.flags.avx2 {
            "AVX2"
        } else if c.flags.avx {
            "AVX"
        } else if c.flags.sse4_1 {
            "SSE4.1"
        } else if c.flags.neon {
            "NEON"
        } else {
            "SSSE3 or less"
        };
        let mut s = format!("{} · {} cores/{} threads {simd} · {:.1} GiB", self.tier.name(), c.physical_cores, c.threads, self.ram as f64 / GIB as f64);
        for g in &self.gpus {
            s.push_str(" · ");
            s.push_str(&g.model);
            match g.vram {
                Some(v) => s.push_str(&format!(" {:.0} GiB", v as f64 / GIB as f64)),
                None if g.integrated => s.push_str(" (integrated)"),
                None => {}
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    struct Fake(tempfile::TempDir);

    impl Fake {
        fn new(cores: usize, threads_per_core: usize, flags: &str, ram_kib: u64) -> Fake {
            let d = tempfile::tempdir().unwrap();
            let root = d.path();
            fs::create_dir_all(root.join("proc")).unwrap();
            let mut info = String::new();
            for t in 0..cores * threads_per_core {
                info += &format!("processor\t: {t}\nmodel name\t: Test CPU\nflags\t\t: {flags}\ncpu MHz\t\t: 1600.000\n\n");
                let topo = root.join(format!("sys/devices/system/cpu/cpu{t}/topology"));
                fs::create_dir_all(&topo).unwrap();
                let core = t % cores;
                let sib: Vec<String> = (0..threads_per_core).map(|k| (core + k * cores).to_string()).collect();
                fs::write(topo.join("core_cpus_list"), sib.join(",")).unwrap();
            }
            fs::write(root.join("proc/cpuinfo"), info).unwrap();
            fs::write(root.join("proc/meminfo"), format!("MemTotal:       {ram_kib} kB\nMemAvailable:   {} kB\n", ram_kib / 2)).unwrap();
            Fake(d)
        }

        fn gpu(&self, pci: &str, vendor: &str, device: &str, driver: &str, vram: Option<u64>) -> &Fake {
            let dev = self.0.path().join("sys/bus/pci/devices").join(pci);
            fs::create_dir_all(&dev).unwrap();
            fs::write(dev.join("class"), "0x030000\n").unwrap();
            fs::write(dev.join("vendor"), format!("{vendor}\n")).unwrap();
            fs::write(dev.join("device"), format!("{device}\n")).unwrap();
            if !driver.is_empty() {
                let drv = self.0.path().join("sys/bus/pci/drivers").join(driver);
                fs::create_dir_all(&drv).unwrap();
                std::os::unix::fs::symlink(&drv, dev.join("driver")).unwrap();
            }
            if let Some(v) = vram {
                fs::write(dev.join("mem_info_vram_total"), v.to_string()).unwrap();
            }
            self
        }

        fn root(&self) -> PathBuf {
            self.0.path().to_path_buf()
        }
    }

    const ATOM: &str = "fpu sse sse2 pni ssse3 cx16 movbe lahf_lm";
    const V3: &str = "sse sse2 pni ssse3 sse4_1 sse4_2 avx avx2 fma f16c";

    #[test]
    fn the_netbook_is_minimal() {
        let f = Fake::new(2, 2, ATOM, 1013620);
        let m = Machine::probe_at(&f.root(), false);
        assert_eq!(m.cpu.physical_cores, 2);
        assert_eq!(m.cpu.threads, 4);
        assert!(!m.cpu.flags.sse4_1);
        assert_eq!(m.tier, Tier::Minimal);
        assert!(m.is_minimal());
        assert_eq!(m.cpu.max_mhz, 1600);
    }

    #[test]
    fn a_dual_core_with_avx2_and_8_gib_is_mid() {
        let f = Fake::new(2, 2, V3, 8 << 20);
        assert_eq!(Machine::probe_at(&f.root(), false).tier, Tier::Mid);
    }

    #[test]
    fn little_ram_is_minimal_whatever_the_cpu() {
        let f = Fake::new(8, 2, V3, 2 << 20);
        assert_eq!(Machine::probe_at(&f.root(), false).tier, Tier::Minimal);
    }

    #[test]
    fn eight_cores_avx2_32_gib_is_strong_and_an_igpu_changes_nothing() {
        let f = Fake::new(8, 2, V3, 32 << 20);
        f.gpu("0000:00:02.0", "0x8086", "0x3e9b", "i915", None);
        let m = Machine::probe_at(&f.root(), false);
        assert_eq!(m.tier, Tier::Strong);
        assert!(m.gpus[0].integrated);
        assert_eq!(m.best_gpu(), None);
    }

    #[test]
    fn a_discrete_card_with_vram_is_the_gpu_tier() {
        let f = Fake::new(8, 2, V3, 32 << 20);
        f.gpu("0000:00:02.0", "0x8086", "0x3e9b", "i915", None).gpu("0000:03:00.0", "0x1002", "0x7340", "amdgpu", Some(8 << 30));
        let m = Machine::probe_at(&f.root(), false);
        assert_eq!(m.tier, Tier::Gpu);
        assert_eq!(m.cpu_tier(), Tier::Strong);
        let g = m.best_gpu().unwrap();
        assert!(g.rdna1 && !g.integrated && g.vendor == Vendor::Amd);
        assert_eq!(m.gpu_backend_at(&f.root()), Some(Backend::Vulkan));
        assert!(m.summary().starts_with("gpu · 8 cores/16 threads AVX2"), "{}", m.summary());
    }

    #[test]
    fn an_apu_and_a_small_card_are_not_the_gpu_tier() {
        let f = Fake::new(8, 2, V3, 16 << 20);
        f.gpu("0000:04:00.0", "0x1002", "0x15bf", "amdgpu", Some(512 << 20)).gpu("0000:01:00.0", "0x1002", "0x6987", "amdgpu", Some(2 << 30));
        let m = Machine::probe_at(&f.root(), false);
        assert!(m.gpus.iter().all(|g| g.integrated));
        assert_eq!(m.tier, Tier::Strong);
    }

    #[test]
    fn nvidia_with_its_driver_is_cuda_even_without_vram() {
        let f = Fake::new(6, 2, V3, 16 << 20);
        f.gpu("0000:01:00.0", "0x10de", "0x2489", "nvidia", None);
        let m = Machine::probe_at(&f.root(), false);
        assert_eq!(m.tier, Tier::Gpu);
        assert_eq!(m.gpu_backend_at(&f.root()), Some(Backend::Cuda));
        // nouveau: the card is there, Vulkan through NVK.
        let f = Fake::new(6, 2, V3, 16 << 20);
        f.gpu("0000:01:00.0", "0x10de", "0x2489", "nouveau", None);
        assert_eq!(Machine::probe_at(&f.root(), false).gpu_backend_at(&f.root()), Some(Backend::Vulkan));
    }

    #[test]
    fn a_weak_cpu_with_a_card_stays_minimal() {
        let f = Fake::new(2, 1, ATOM, 1 << 20);
        f.gpu("0000:01:00.0", "0x10de", "0x2489", "nvidia", Some(8 << 30));
        assert_eq!(Machine::probe_at(&f.root(), false).tier, Tier::Minimal);
    }

    #[test]
    fn this_machine_probes() {
        let m = machine();
        assert!(m.cpu.threads >= 1);
        assert!(!m.summary().is_empty());
    }
}
