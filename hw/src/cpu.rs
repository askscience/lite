//! The processor: model, physical cores, threads, clock and the vector
//! extensions local engines care about, read from `/proc/cpuinfo` and
//! `/sys/devices/system/cpu`.

use std::path::Path;

use serde::Serialize;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Cpu {
    /// `model name` (x86) or the first non-empty of `Hardware`, `Model`.
    pub model: String,
    /// Cores without hyper-threads (distinct sibling sets in sysfs).
    pub physical_cores: usize,
    /// Logical processors the kernel shows.
    pub threads: usize,
    /// Highest clock in MHz (cpufreq's maximum, else `cpu MHz`), 0 unknown.
    pub max_mhz: u32,
    pub arch: String,
    pub flags: Flags,
}

/// The extensions that decide which kernels and builds can run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Flags {
    pub sse4_1: bool,
    pub sse4_2: bool,
    pub avx: bool,
    pub avx2: bool,
    pub fma: bool,
    pub f16c: bool,
    pub avx512f: bool,
    pub avx512_vnni: bool,
    pub avx_vnni: bool,
    /// aarch64 Advanced SIMD.
    pub neon: bool,
    /// aarch64 dot product.
    pub dotprod: bool,
}

impl Flags {
    /// From the `flags` (x86) or `Features` (arm) words of `/proc/cpuinfo`.
    pub fn parse(words: &str) -> Flags {
        let mut f = Flags::default();
        for w in words.split_whitespace() {
            match w {
                "sse4_1" => f.sse4_1 = true,
                "sse4_2" => f.sse4_2 = true,
                "avx" => f.avx = true,
                "avx2" => f.avx2 = true,
                "fma" => f.fma = true,
                "f16c" => f.f16c = true,
                "avx512f" => f.avx512f = true,
                "avx512_vnni" => f.avx512_vnni = true,
                "avx_vnni" => f.avx_vnni = true,
                "asimd" | "neon" => f.neon = true,
                "asimddp" => f.dotprod = true,
                _ => {}
            }
        }
        f
    }

    /// The x86-64-v3 level (AVX2, FMA, F16C): what llama.cpp, whisper.cpp and
    /// ONNX Runtime run well on.
    pub fn x86_64_v3(&self) -> bool {
        self.avx2 && self.fma && self.f16c
    }
}

/// Reads the processor under `root` (`/` for this machine).
pub fn probe(root: &Path) -> Cpu {
    let info = std::fs::read_to_string(root.join("proc/cpuinfo")).unwrap_or_default();
    let mut cpu = Cpu { arch: std::env::consts::ARCH.to_string(), ..Default::default() };
    let mut threads = 0;
    let mut mhz = 0f64;
    for line in info.lines() {
        let Some((k, v)) = line.split_once(':') else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "processor" => threads += 1,
            "model name" | "Hardware" | "Model" if cpu.model.is_empty() => cpu.model = v.to_string(),
            "flags" | "Features" if cpu.flags == Flags::default() => cpu.flags = Flags::parse(v),
            "cpu MHz" => mhz = mhz.max(v.parse().unwrap_or(0.0)),
            _ => {}
        }
    }
    let sys = root.join("sys/devices/system/cpu");
    let max_khz = std::fs::read_to_string(sys.join("cpu0/cpufreq/cpuinfo_max_freq")).ok().and_then(|t| t.trim().parse::<u64>().ok()).unwrap_or(0);
    cpu.max_mhz = if max_khz > 0 { (max_khz / 1000) as u32 } else { mhz as u32 };
    let (cores, sys_threads) = cores(&sys);
    cpu.threads = threads.max(sys_threads).max(1);
    cpu.physical_cores = if cores > 0 { cores } else { cpu.threads };
    cpu
}

/// Distinct sibling sets (physical cores) and logical processors in sysfs.
fn cores(sys: &Path) -> (usize, usize) {
    let mut sets: Vec<String> = Vec::new();
    let mut threads = 0;
    let Ok(dir) = std::fs::read_dir(sys) else { return (0, 0) };
    for e in dir.flatten() {
        let name = e.file_name();
        let name = name.to_string_lossy();
        if !name.strip_prefix("cpu").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            continue;
        }
        threads += 1;
        let topo = e.path().join("topology");
        let list = std::fs::read_to_string(topo.join("core_cpus_list")).or_else(|_| std::fs::read_to_string(topo.join("thread_siblings_list")));
        if let Ok(list) = list {
            let list = list.trim().to_string();
            if !sets.contains(&list) {
                sets.push(list);
            }
        }
    }
    (sets.len(), threads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_of_the_netbook_and_a_laptop() {
        // Atom N2600 (Cedarview): SSSE3, no SSE4.1.
        let atom = Flags::parse("fpu vme de pse tsc msr pae mce cx8 apic sep mtrr pge mca cmov pat clflush dts acpi mmx fxsr sse sse2 ss ht tm pbe syscall nx lm constant_tsc arch_perfmon pebs bts nopl nonstop_tsc cpuid aperfmperf pni dtes64 monitor ds_cpl est tm2 ssse3 cx16 xtpr pdcm movbe lahf_lm dtherm");
        assert!(!atom.sse4_1 && !atom.avx && !atom.x86_64_v3());
        let i9 = Flags::parse("sse4_1 sse4_2 avx avx2 fma f16c");
        assert!(i9.x86_64_v3() && !i9.avx512f);
        let arm = Flags::parse("fp asimd evtstrm aes pmull sha1 sha2 crc32 atomics fphp asimdhp cpuid asimdrdm lrcpc dcpop asimddp");
        assert!(arm.neon && arm.dotprod);
    }
}
