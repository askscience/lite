//! The sampler: reads the machine on request and turns counters into
//! rates by comparing with the previous reading.
//!
//! Nothing runs in the background. A reading happens when the window asks
//! (it polls about once a second while it is open and visible) or when a
//! tool asks; calls closer together than [`MIN_INTERVAL`] share the last
//! reading. After a pause longer than [`STALE_AFTER`] the history restarts
//! and the first reading takes a short baseline, so rates are never
//! averaged over minutes of not looking.
//!
//! Lite: [`Sampler::read`] never sleeps. It reads only what its [`Scope`] asks
//! for (the desktop widget needs neither the processes nor the sensors), and a
//! baseline is a reading of its own: `read` answers `None` and the caller asks
//! again [`BASELINE`] later. The guard's verdict and the executable path of a
//! process are kept between readings, and processes are not scanned for GPU
//! clients on a machine with no card the monitor can read.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::gpu::{self, Gpu};
use crate::guard;
use crate::procs::{self, ProcInfo};
use crate::sys::{self, Battery, CpuTimes, Fan, Memory, Mount, Temp};

pub const MIN_INTERVAL: Duration = Duration::from_millis(800);
pub const STALE_AFTER: Duration = Duration::from_secs(10);
pub const BASELINE: Duration = Duration::from_millis(300);
/// DRM clients and nvidia-smi cost more than the rest: read them at most
/// this often.
const GPU_PROC_EVERY: Duration = Duration::from_millis(2500);
pub const HISTORY_LEN: usize = 90;
/// A process holding this much video memory is listed as a heavy GPU user.
pub const HEAVY_VRAM: u64 = 256 * 1024 * 1024;

/// What a reading covers. CPU and memory are always read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Scope {
    /// Every process, with its CPU share, GPU use and guard verdict.
    pub processes: bool,
    /// Sensors, fans, GPUs, mounts, disk and network rates, batteries.
    pub details: bool,
}

impl Scope {
    /// Everything (the overview).
    pub const ALL: Scope = Scope { processes: true, details: true };
    /// CPU and memory only (the small desktop widget).
    pub const LIGHT: Scope = Scope { processes: false, details: false };

    /// Whether a reading of `self` holds all a reading of `other` would.
    pub fn covers(self, other: Scope) -> bool {
        (self.processes || !other.processes) && (self.details || !other.details)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Core {
    pub usage: f64,
    pub mhz: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Cpu {
    pub model: Option<String>,
    pub usage: f64,
    pub cores: Vec<Core>,
    pub mhz: Option<f64>,
    pub max_mhz: Option<f64>,
    pub load: [f64; 3],
    pub uptime: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Rate {
    pub name: String,
    /// read / received, bytes per second
    pub rx: f64,
    /// written / sent, bytes per second
    pub tx: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub up: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct History {
    pub cpu: VecDeque<f64>,
    pub mem: VecDeque<f64>,
    pub gpu: VecDeque<f64>,
    pub cpu_temp: VecDeque<f64>,
    pub net_rx: VecDeque<f64>,
    pub net_tx: VecDeque<f64>,
    pub disk_read: VecDeque<f64>,
    pub disk_write: VecDeque<f64>,
}

impl History {
    fn push(q: &mut VecDeque<f64>, v: f64) {
        if q.len() >= HISTORY_LEN {
            q.pop_front();
        }
        q.push_back((v * 10.0).round() / 10.0);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    /// Unix milliseconds of the reading.
    pub at: u64,
    pub interval_ms: u64,
    pub cpu: Cpu,
    pub memory: Memory,
    pub temps: Vec<Temp>,
    pub fans: Vec<Fan>,
    pub gpus: Vec<Gpu>,
    pub mounts: Vec<Mount>,
    pub disks: Vec<Rate>,
    pub net: Vec<Rate>,
    pub batteries: Vec<Battery>,
    pub history: History,
    pub processes: Vec<ProcInfo>,
}

impl Snapshot {
    pub fn temp(&self, category: &str) -> Option<f64> {
        self.temps.iter().find(|t| t.primary && t.category == category).map(|t| t.celsius)
    }
}

/// Raw counters of one reading.
struct Counters {
    at: Instant,
    cpu: CpuTimes,
    cores: Vec<CpuTimes>,
    disks: Vec<(String, u64, u64)>,
    net: Vec<(String, u64, u64)>,
    procs: HashMap<(i32, u64), u64>,
    /// What these counters cover.
    scope: Scope,
}

/// What the guard said about a process, kept while its command line stays.
struct Verdict {
    cmd: String,
    exe: Option<String>,
    protected: Option<&'static str>,
    /// The reading that last saw it (entries not seen are dropped).
    seen: u64,
}

fn read_counters(procs: &[ProcInfo], details: bool) -> Counters {
    let (cpu, cores) = sys::parse_proc_stat(&sys::read("/proc/stat").unwrap_or_default());
    Counters {
        at: Instant::now(),
        cpu,
        cores,
        disks: if details { sys::read_diskstats() } else { Vec::new() },
        net: if details { sys::read_net_dev() } else { Vec::new() },
        procs: procs.iter().map(|p| ((p.pid, p.start), p.cpu_ticks)).collect(),
        scope: Scope { processes: !procs.is_empty(), details },
    }
}

#[derive(Default)]
struct GpuProcs {
    at: Option<Instant>,
    /// (pid, pdev, client id) → engine ns at `at`.
    engine: HashMap<(i32, String, u64), u64>,
    /// pid → (vram bytes, busy %), from the last scan.
    per_pid: HashMap<i32, (u64, Option<f64>)>,
    /// pdev → summed busy % (Intel has no device-wide counter).
    per_dev: HashMap<String, f64>,
    nvidia: Vec<Gpu>,
}

#[derive(Default)]
pub struct Sampler {
    prev: Option<Counters>,
    last: Option<Arc<Snapshot>>,
    /// The scope of `last`.
    last_scope: Scope,
    history: History,
    gpu: GpuProcs,
    model: Option<String>,
    /// Guard verdicts by (pid, start).
    verdicts: HashMap<(i32, u64), Verdict>,
    readings: u64,
    /// Whether a DRM card the monitor reads (or nvidia-smi) exists; looked up once.
    has_gpu: Option<bool>,
    /// The sensors, found once (their names are not read again every time).
    sensors: sys::Sensors,
    /// Processes' fixed parts, kept between readings.
    scanner: procs::Scanner,
}

fn rates(now: &[(String, u64, u64)], prev: &[(String, u64, u64)], secs: f64) -> Vec<Rate> {
    now.iter()
        .map(|(name, rx, tx)| {
            let (prx, ptx) = prev.iter().find(|p| &p.0 == name).map(|p| (p.1, p.2)).unwrap_or((*rx, *tx));
            Rate {
                name: name.clone(),
                rx: rx.saturating_sub(prx) as f64 / secs,
                tx: tx.saturating_sub(ptx) as f64 / secs,
                up: None,
            }
        })
        .collect()
}

impl Sampler {
    fn scan_gpu_procs(&mut self, procs: &[ProcInfo]) {
        let now = Instant::now();
        if self.gpu.at.map(|a| now.duration_since(a) < GPU_PROC_EVERY).unwrap_or(false) {
            return;
        }
        let elapsed_ns = self.gpu.at.map(|a| now.duration_since(a).as_nanos() as f64);
        let mut engine = HashMap::new();
        let mut per_pid = HashMap::new();
        let mut per_dev: HashMap<String, f64> = HashMap::new();
        for p in procs {
            if p.cmd.is_empty() {
                continue; // kernel threads hold no DRM clients
            }
            let clients = gpu::process_clients(p.pid);
            if clients.is_empty() {
                continue;
            }
            let mut vram = 0;
            let mut busy: Option<f64> = None;
            for c in clients {
                vram += c.vram;
                let key = (p.pid, c.pdev.clone(), c.client_id);
                if let (Some(el), Some(prev)) = (elapsed_ns, self.gpu.engine.get(&key)) {
                    let pct = (c.engine_ns.saturating_sub(*prev) as f64 / el * 100.0).min(100.0);
                    *busy.get_or_insert(0.0) += pct;
                    *per_dev.entry(c.pdev.clone()).or_insert(0.0) += pct;
                }
                engine.insert(key, c.engine_ns);
            }
            per_pid.insert(p.pid, (vram, busy.map(|b| b.min(100.0))));
        }
        let (nvidia, apps) = gpu::read_nvidia();
        for (pid, bytes) in apps {
            let e = per_pid.entry(pid).or_insert((0, None));
            e.0 = e.0.max(bytes);
        }
        self.gpu = GpuProcs { at: Some(now), engine, per_pid, per_dev, nvidia };
    }

    /// A fresh reading, or the last one if it is recent enough. Blocks for the
    /// baseline when one is needed (tests and tools; the app uses [`Sampler::read`]).
    pub fn refresh(&mut self) -> Arc<Snapshot> {
        loop {
            if let Some(snap) = self.read(Scope::ALL) {
                return snap;
            }
            std::thread::sleep(BASELINE);
        }
    }

    /// Whether this machine has a GPU the monitor can read.
    fn has_gpu(&mut self) -> bool {
        *self.has_gpu.get_or_insert_with(|| !gpu::read_cards().is_empty() || gpu::has_nvidia())
    }

    /// A reading covering `scope`, or the last one if it is recent enough and
    /// covers it. `None` when a baseline was just taken (the first reading, one
    /// after a long pause, or the first with processes): ask again [`BASELINE`]
    /// later. Never sleeps.
    pub fn read(&mut self, scope: Scope) -> Option<Arc<Snapshot>> {
        if let (Some(last), Some(prev)) = (&self.last, &self.prev) {
            if prev.at.elapsed() < MIN_INTERVAL && self.last_scope.covers(scope) {
                return Some(last.clone());
            }
        }
        let memory = sys::parse_meminfo(&sys::read("/proc/meminfo").unwrap_or_default());
        let stale = self.prev.as_ref().map(|p| p.at.elapsed() > STALE_AFTER).unwrap_or(true);
        let narrow = self.prev.as_ref().is_some_and(|p| !p.scope.covers(Scope { processes: scope.processes, details: false }));
        if stale || narrow {
            if stale {
                self.history = History::default();
                self.gpu = GpuProcs::default();
            }
            let procs = if scope.processes { self.scanner.scan(memory.total) } else { Vec::new() };
            if scope.processes && self.has_gpu() {
                self.scan_gpu_procs(&procs);
            }
            self.prev = Some(read_counters(&procs, scope.details));
            self.last = None;
            return None;
        }
        self.readings += 1;
        let mut processes = if scope.processes { self.scanner.scan(memory.total) } else { Vec::new() };
        let now = read_counters(&processes, scope.details);
        let prev = self.prev.take().unwrap_or_else(|| read_counters(&processes, scope.details));
        let secs = now.at.duration_since(prev.at).as_secs_f64().max(0.05);

        // CPU
        let mhz = sys::read_core_mhz(now.cores.len());
        let cores: Vec<Core> = now
            .cores
            .iter()
            .enumerate()
            .map(|(i, c)| Core {
                usage: prev.cores.get(i).map(|p| c.usage_since(p)).unwrap_or(0.0),
                mhz: mhz.get(i).copied().flatten(),
            })
            .collect();
        let known: Vec<f64> = mhz.iter().flatten().copied().collect();
        if self.model.is_none() {
            self.model = sys::read("/proc/cpuinfo").and_then(|t| sys::parse_cpu_model(&t));
        }
        let cpu = Cpu {
            model: self.model.clone(),
            usage: now.cpu.usage_since(&prev.cpu),
            mhz: (!known.is_empty()).then(|| known.iter().sum::<f64>() / known.len() as f64),
            max_mhz: sys::read_max_mhz(),
            load: sys::parse_loadavg(&sys::read("/proc/loadavg").unwrap_or_default()),
            uptime: sys::parse_uptime(&sys::read("/proc/uptime").unwrap_or_default()),
            cores,
        };

        // Processes: CPU share, GPU use, protection.
        let has_gpu = (scope.processes || scope.details) && self.has_gpu();
        if scope.processes {
            let ticks = procs::clock_ticks() as f64;
            if has_gpu {
                self.scan_gpu_procs(&processes);
            }
            let gctx = guard::live_ctx(None);
            let reading = self.readings;
            for p in &mut processes {
                if let Some(before) = prev.procs.get(&(p.pid, p.start)) {
                    p.cpu = ((p.cpu_ticks.saturating_sub(*before)) as f64 / ticks / secs * 100.0 * 10.0).round() / 10.0;
                }
                if let Some((vram, busy)) = self.gpu.per_pid.get(&p.pid) {
                    p.gpu_mem = (*vram > 0).then_some(*vram);
                    p.gpu_busy = *busy;
                }
                // The guard reads the executable: once per process and command line.
                let v = self.verdicts.entry((p.pid, p.start)).or_insert_with(|| Verdict { cmd: String::new(), exe: None, protected: None, seen: 0 });
                if v.seen == 0 || v.cmd != p.cmd {
                    let exe = procs::read_exe(p.pid);
                    let target = guard::Target { pid: p.pid, ppid: p.ppid, name: p.name.clone(), cmd: p.cmd.clone(), exe: exe.clone(), uid: p.uid };
                    v.protected = guard::check(&target, &gctx).err();
                    v.exe = exe;
                    v.cmd.clone_from(&p.cmd);
                }
                v.seen = reading;
                p.exe.clone_from(&v.exe);
                p.protected = v.protected;
            }
            self.verdicts.retain(|_, v| v.seen == reading);
        }

        // GPUs
        let mut gpus = Vec::new();
        if scope.details && has_gpu {
            gpus = gpu::read_cards();
            for g in &mut gpus {
                if g.busy.is_none() {
                    if let Some(b) = self.gpu.per_dev.get(&g.pdev) {
                        g.busy = Some(b.min(100.0));
                        g.busy_estimated = true;
                    } else if self.gpu.at.is_some() && matches!(g.driver.as_str(), "i915" | "xe") {
                        g.busy = Some(0.0);
                        g.busy_estimated = true;
                    }
                }
            }
            if !scope.processes {
                // nvidia-smi is read with the processes; without them, read it here.
                self.gpu.nvidia = gpu::read_nvidia().0;
            }
            gpus.extend(self.gpu.nvidia.iter().cloned());
        }

        // Disks, network, sensors
        let (mut disks, mut net, mut temps, mut fans) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
        if scope.details {
            disks = rates(&now.disks, &prev.disks, secs);
            net = rates(&now.net, &prev.net, secs);
            for n in &mut net {
                n.up = Some(sys::iface_up(&n.name));
            }
            (temps, fans) = self.sensors.read();
        }

        // History
        let h = &mut self.history;
        History::push(&mut h.cpu, cpu.usage);
        History::push(&mut h.mem, memory.percent());
        if let Some(b) = gpus.iter().filter_map(|g| g.busy).reduce(f64::max) {
            History::push(&mut h.gpu, b);
        }
        if let Some(t) = temps.iter().find(|t| t.primary && t.category == "cpu") {
            History::push(&mut h.cpu_temp, t.celsius);
        }
        if scope.details {
            History::push(&mut h.net_rx, net.iter().map(|n| n.rx).sum());
            History::push(&mut h.net_tx, net.iter().map(|n| n.tx).sum());
            History::push(&mut h.disk_read, disks.iter().map(|d| d.rx).sum());
            History::push(&mut h.disk_write, disks.iter().map(|d| d.tx).sum());
        }

        let snap = Arc::new(Snapshot {
            at: SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
            interval_ms: (secs * 1000.0) as u64,
            cpu,
            memory,
            temps,
            fans,
            gpus,
            mounts: if scope.details { sys::read_mounts() } else { Vec::new() },
            disks,
            net,
            batteries: if scope.details { sys::read_batteries() } else { Vec::new() },
            history: self.history.clone(),
            processes,
        });
        self.prev = Some(now);
        self.last = Some(snap.clone());
        self.last_scope = scope;
        Some(snap)
    }
}

/* ── Views shared by routes and tools ────────────────────────── */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Cpu,
    Mem,
    Gpu,
    Name,
    Pid,
    User,
}

impl SortKey {
    pub fn parse(s: &str) -> SortKey {
        match s.to_ascii_lowercase().as_str() {
            "mem" | "memory" | "ram" => SortKey::Mem,
            "gpu" | "vram" => SortKey::Gpu,
            "name" => SortKey::Name,
            "pid" => SortKey::Pid,
            "user" => SortKey::User,
            _ => SortKey::Cpu,
        }
    }
}

/// Filter by a case-insensitive term (name, command, user or PID) and sort;
/// numeric keys descend, text keys ascend.
pub fn select(procs: &[ProcInfo], query: &str, sort: SortKey, limit: usize) -> Vec<ProcInfo> {
    let q = query.trim().to_lowercase();
    let mut v: Vec<ProcInfo> = procs
        .iter()
        .filter(|p| {
            q.is_empty()
                || p.name.to_lowercase().contains(&q)
                || p.cmd.to_lowercase().contains(&q)
                || p.user.to_lowercase() == q
                || p.pid.to_string() == q
        })
        .cloned()
        .collect();
    let by_f = |a: f64, b: f64| b.partial_cmp(&a).unwrap_or(std::cmp::Ordering::Equal);
    v.sort_by(|a, b| match sort {
        SortKey::Cpu => by_f(a.cpu, b.cpu).then(b.mem.cmp(&a.mem)),
        SortKey::Mem => b.mem.cmp(&a.mem),
        SortKey::Gpu => b.gpu_mem.unwrap_or(0).cmp(&a.gpu_mem.unwrap_or(0)).then(by_f(a.gpu_busy.unwrap_or(0.0), b.gpu_busy.unwrap_or(0.0))),
        SortKey::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
        SortKey::Pid => a.pid.cmp(&b.pid),
        SortKey::User => a.user.cmp(&b.user).then(a.name.cmp(&b.name)),
    });
    v.truncate(limit);
    v
}

/// Local AI runtimes and every process holding a lot of video memory.
pub fn heavy_gpu(procs: &[ProcInfo]) -> Vec<ProcInfo> {
    let mut v: Vec<ProcInfo> = procs
        .iter()
        .filter(|p| p.ai.is_some() || p.gpu_mem.unwrap_or(0) >= HEAVY_VRAM)
        .cloned()
        .collect();
    v.sort_by(|a, b| b.gpu_mem.unwrap_or(0).cmp(&a.gpu_mem.unwrap_or(0)).then(b.mem.cmp(&a.mem)));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(pid: i32, name: &str, cpu: f64, mem: u64) -> ProcInfo {
        ProcInfo {
            pid, ppid: 1, name: name.into(), cmd: name.into(), user: "eev".into(), uid: 1000, state: "running".into(),
            cpu, mem, mem_pct: 0.0, threads: 1, start: 1, ai: None, gpu_mem: None, gpu_busy: None, protected: None,
            session: 0, exe: None, cpu_ticks: 0,
        }
    }

    #[test]
    fn select_filters_and_sorts() {
        let list = vec![p(10, "firefox", 5.0, 900), p(11, "Code", 50.0, 300), p(12, "bash", 0.0, 10)];
        let top = select(&list, "", SortKey::Cpu, 2);
        assert_eq!(top.iter().map(|p| p.pid).collect::<Vec<_>>(), vec![11, 10]);
        assert_eq!(select(&list, "", SortKey::Mem, 1)[0].pid, 10);
        assert_eq!(select(&list, "", SortKey::Name, 3)[0].name, "bash");
        assert_eq!(select(&list, "FIRE", SortKey::Cpu, 10).len(), 1);
        assert_eq!(select(&list, "12", SortKey::Cpu, 10)[0].name, "bash");
        assert_eq!(SortKey::parse("memory"), SortKey::Mem);
    }

    #[test]
    fn heavy_gpu_lists_ai_and_vram_holders() {
        let mut a = p(1, "ollama", 0.0, 0);
        a.ai = Some("ollama");
        let mut b = p(2, "game", 0.0, 0);
        b.gpu_mem = Some(HEAVY_VRAM * 2);
        let c = p(3, "bash", 0.0, 0);
        let v = heavy_gpu(&[a, b, c]);
        assert_eq!(v.iter().map(|p| p.pid).collect::<Vec<_>>(), vec![2, 1]);
    }

    #[test]
    fn live_reading_works_on_this_machine() {
        let mut s = Sampler::default();
        let snap = s.refresh();
        assert!(snap.memory.total > 0);
        assert!(!snap.cpu.cores.is_empty());
        assert!(snap.processes.iter().any(|p| p.pid == std::process::id() as i32));
        assert!((0.0..=100.0).contains(&snap.cpu.usage));
        // The test process itself is protected (it is "the monitor").
        let me = snap.processes.iter().find(|p| p.pid == std::process::id() as i32).unwrap();
        assert_eq!(me.protected, Some("liteaura"));
        // A second call within MIN_INTERVAL shares the reading.
        let again = s.refresh();
        assert_eq!(again.at, snap.at);
    }
}
