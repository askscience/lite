//! The local model: Qwen4-35B-A3B through Strata on an AMD RDNA1 Radeon
//! with 8 GB (LiteAura's `services/local_ai.rs`, the parts Lite can do on
//! every distro).
//!
//! LiteAura installs the engine as a Debian package and runs it as a systemd
//! user service; neither exists everywhere, and a portable engine is not
//! built yet. So Lite:
//!
//! - probes the hardware exactly as LiteAura does ([`hardware`]: the RDNA1
//!   cards in the KFD topology, their VRAM, the RAM, the free disk), and the
//!   page shows the card only where it can matter;
//! - adopts an engine and a converted model that are already there (LiteAura's
//!   package in `/usr/lib/liteaura-strata` and its model in
//!   `~/.local/share/liteaura/strata/qwen4`, or Lite's own folders), and runs
//!   the API server itself, as the user, started on demand like any local
//!   server ([`crate::launch`]) and stopped after the idle time;
//! - otherwise says that the portable engine is not available yet. It never
//!   downloads or converts the model, and never builds Strata.
//!
//! The server listens on `127.0.0.1:8092` (LiteAura's port), starts unloaded
//! (`--lazy`): the model loads with the first request and unloads after the
//! idle time.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::http;

pub const PORT: u16 = 8092;
pub const MODEL_NAME: &str = "qwen4-35b-a3b";
pub const PROFILE_NAME: &str = "Qwen4 · local (Strata)";

const SHARD2: &str = "Qwen4-35B-A3B-UD-Q4_K_M-00002-of-00002.gguf";
const SHARD2_SIZE: u64 = 11_520_258_240;
const TRUNK: &str = "qwen4-35b-a3b-trunk40.gguf";
const TRUNK_SIZE: u64 = 23_070_448_768;
const PACK: &str = "pack-trunk40";
const PROFILE: &str = "expert-profile.bin";
const CONFIG: &str = "strata-qwen4.json";
const FINAL_BYTES: u64 = 35_500_000_000;
const MIN_VRAM: u64 = 7_500_000_000;
const MIN_RAM: u64 = 23 * (1 << 30);

/// Paths, from the environment (tests build their own).
#[derive(Debug, Clone)]
pub struct Ctx {
    /// Folders an engine may be in (`bin/strata`, `terminal/serve/server.py`).
    pub engines: Vec<PathBuf>,
    pub python: PathBuf,
    /// Lite's own folder (config, pid, log; a model of its own in `qwen4/`).
    pub data: PathBuf,
    /// Folders a converted model may be in.
    pub models: Vec<PathBuf>,
    pub sys_root: PathBuf,
    /// Shard sizes the model check expects (tests use tiny ones).
    pub shard2_size: u64,
    pub trunk_size: u64,
}

impl Ctx {
    pub fn from_env() -> Ctx {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let data = env("LITE_STRATA_DATA").map(PathBuf::from).unwrap_or_else(|| crate::paths::data_dir("strata"));
        let mut engines: Vec<PathBuf> = env("LITE_STRATA_DIR").map(|v| vec![PathBuf::from(v)]).unwrap_or_default();
        engines.push(PathBuf::from("/usr/lib/liteaura-strata"));
        let mut models = vec![data.join("qwen4")];
        if let Some(m) = env("LITE_STRATA_MODEL") {
            models.insert(0, PathBuf::from(m));
        }
        models.push(crate::paths::xdg_data().join("liteaura/strata/qwen4"));
        let python = env("LITE_STRATA_PYTHON").map(PathBuf::from).or_else(|| crate::ollama::which("python3")).unwrap_or_else(|| PathBuf::from("/usr/bin/python3"));
        Ctx {
            engines,
            python,
            data,
            models,
            sys_root: env("LITE_SYS_ROOT").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/")),
            shard2_size: SHARD2_SIZE,
            trunk_size: TRUNK_SIZE,
        }
    }

    /// The first folder with a complete engine.
    pub fn engine(&self) -> Option<PathBuf> {
        self.engines.iter().find(|d| d.join("bin/strata").is_file() && d.join("terminal/serve/server.py").is_file()).cloned()
    }

    /// The first folder with a complete converted model (LiteAura's check).
    pub fn model(&self) -> Option<PathBuf> {
        self.models
            .iter()
            .find(|m| {
                file_len(&m.join(TRUNK)) == Some(self.trunk_size)
                    && m.join(PACK).join("index.txt").is_file()
                    && m.join(PROFILE).is_file()
                    && file_len(&m.join(SHARD2)) == Some(self.shard2_size)
            })
            .cloned()
    }

    fn config(&self) -> PathBuf {
        self.data.join(CONFIG)
    }

    fn pid_file(&self) -> PathBuf {
        self.data.join("server.pid")
    }
}

fn file_len(p: &Path) -> Option<u64> {
    std::fs::metadata(p).ok().filter(|m| m.is_file()).map(|m| m.len())
}

/* ── hardware ─────────────────────────────────────────────────── */

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Gpu {
    pub name: String,
    /// `gfx1012` and the like.
    pub gfx: String,
    pub vram: u64,
    /// The GPU's number among ROCm's devices (`ROCR_VISIBLE_DEVICES`).
    pub index: usize,
    /// The override ROCm needs to run gfx1010 code on it.
    pub hsa_override: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct Hardware {
    pub gpu: Option<Gpu>,
    pub ram: u64,
    pub disk_free: u64,
    /// Every reason it cannot run here (empty: it can), in English as LiteAura's.
    pub problems: Vec<String>,
    /// Things that work but slower than on the reference machine.
    pub warnings: Vec<String>,
}

fn prop(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let mut it = l.split_whitespace();
        (it.next() == Some(key)).then(|| it.next()?.parse().ok()).flatten()
    })
}

fn gpu_name(device: u64) -> &'static str {
    match device {
        0x7340 | 0x7341 | 0x7343 | 0x7347 | 0x734f => "Radeon RX 5500 / Pro 5500M (Navi 14)",
        0x7310 | 0x7312 | 0x731f => "Radeon RX 5700 / Pro 5700 (Navi 10)",
        0x7360 | 0x7362 => "Radeon Pro 5600M (Navi 12)",
        _ => "AMD Radeon (RDNA1)",
    }
}

/// The AMD RDNA1 GPUs ROCm sees, from the KFD topology (the order ROCm
/// numbers them in), with their VRAM. Reads a few small sysfs files.
pub fn rdna1_gpus(sys_root: &Path) -> Vec<Gpu> {
    let nodes = sys_root.join("sys/class/kfd/kfd/topology/nodes");
    let mut list: Vec<(u32, String)> = std::fs::read_dir(&nodes)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let n: u32 = e.file_name().to_str()?.parse().ok()?;
            Some((n, std::fs::read_to_string(e.path().join("properties")).ok()?))
        })
        .collect();
    list.sort_by_key(|(n, _)| *n);
    let mut out = Vec::new();
    let mut index = 0;
    for (_, props) in list {
        let gfx = prop(&props, "gfx_target_version").unwrap_or(0);
        if gfx == 0 {
            continue;
        }
        let this = index;
        index += 1;
        if prop(&props, "vendor_id") != Some(0x1002) || !(100100..100200).contains(&gfx) {
            continue;
        }
        let minor = prop(&props, "drm_render_minor").unwrap_or(0);
        let vram = std::fs::read_to_string(sys_root.join(format!("sys/class/drm/renderD{minor}/device/mem_info_vram_total"))).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        let step = gfx % 100;
        out.push(Gpu {
            name: gpu_name(prop(&props, "device_id").unwrap_or(0)).into(),
            gfx: format!("gfx101{step}"),
            vram,
            index: this,
            hsa_override: (step != 0).then(|| "10.1.0".to_string()),
        });
    }
    out
}

/// Free bytes on the file system that holds `p` (or its nearest parent).
pub fn disk_free(p: &Path) -> u64 {
    let mut at = p.to_path_buf();
    while !at.exists() {
        if !at.pop() {
            return 0;
        }
    }
    let Ok(c) = std::ffi::CString::new(at.as_os_str().as_encoded_bytes()) else { return 0 };
    // SAFETY: a zeroed statvfs is a valid out-parameter; `c` is a valid C string.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return 0;
    }
    s.f_bavail as u64 * s.f_frsize as u64
}

pub fn hardware(ctx: &Ctx) -> Hardware {
    let gpu = rdna1_gpus(&ctx.sys_root).into_iter().max_by_key(|g| g.vram);
    let ram = crate::machine::mem_total(&ctx.sys_root);
    let disk_free = disk_free(&ctx.data);
    let mut problems = Vec::new();
    let mut warnings = Vec::new();
    match &gpu {
        // The card is there but ROCm's kernel driver (KFD) does not list it.
        None if ctx.sys_root == Path::new("/") && crate::machine::has_rdna1() => {
            problems.push("the AMD RDNA1 graphics card is not visible to ROCm (the amdgpu kernel driver's compute interface, /sys/class/kfd, is missing)".into())
        }
        None => problems.push("no AMD RDNA1 graphics card (Radeon RX 5000 / Pro 5000M series) found".into()),
        Some(g) if g.vram < MIN_VRAM => problems.push(format!("the graphics card has {:.1} GB of memory; 8 GB are needed", g.vram as f64 / 1e9)),
        _ => {}
    }
    if ram < MIN_RAM {
        problems.push(format!("{:.0} GB of RAM; 24 GB are needed (32 GB recommended)", ram as f64 / (1u64 << 30) as f64));
    } else if ram < 30 * (1 << 30) {
        warnings.push("with less than 32 GB of RAM the model reads more from the disk and answers more slowly".into());
    }
    if ctx.model().is_none() && disk_free < FINAL_BYTES {
        problems.push(format!("{:.0} GB free on disk; the model needs about 36 GB", disk_free as f64 / 1e9));
    }
    Hardware { gpu, ram, disk_free, problems, warnings }
}

/* ── engine config ────────────────────────────────────────────── */

/// RAM left to the desktop: a third of it, between 6 and 16 GiB.
pub fn ram_keep_gib(ram: u64) -> u64 {
    ((ram as f64 / (1u64 << 30) as f64) * 0.32).round().clamp(6.0, 16.0) as u64
}

/// The engine config that runs well on an 8 GB RDNA1 card (LiteAura's,
/// without the expert learning). `--prefill 512` is on purpose: auto picks
/// 1536, 2.4x slower there, and **768 faults the GPU** until a reboot.
pub fn engine_config(engine: &Path, model: &Path, data: &Path, gpu: &Gpu, ram: u64, idle_minutes: u32) -> serde_json::Value {
    let s = |p: PathBuf| p.to_string_lossy().to_string();
    let mut env = serde_json::json!({ "ROCR_VISIBLE_DEVICES": gpu.index.to_string(), "STRATA_NO_ARENA_THP": "1" });
    if let Some(o) = &gpu.hsa_override {
        env["HSA_OVERRIDE_GFX_VERSION"] = o.clone().into();
    }
    serde_json::json!({
        "exe": s(engine.join("bin/strata")),
        "model_name": MODEL_NAME,
        "args": [
            "--pack", s(model.join(PACK)),
            "--native", s(model.join(TRUNK)),
            "--native-dense-gguf", s(model.join(TRUNK)),
            "--ple-gguf", s(model.join(SHARD2)),
            "--expert-profile", s(model.join(PROFILE)),
            "--expert-cache", "auto",
            "--prefill", "512",
            "--max-context", "32768",
            "--kv", "int8",
            "--spec", "2",
            "--vram-reserve-mib", "512",
            "--prompt-cache-root", "512",
            "--ram-keep-gib", ram_keep_gib(ram).to_string(),
        ],
        "gpu": [0],
        "tokenizer": s(model.join(PACK).join("tokenizer")),
        "env": env,
        "idle_unload_s": idle_minutes as u64 * 60,
        "log": s(data.join("engine.log")),
    })
}

/* ── the server ───────────────────────────────────────────────── */

pub fn base_url() -> String {
    format!("http://127.0.0.1:{PORT}/v1")
}

/// True for an endpoint URL that is this server.
pub fn is_local_endpoint(url: &str) -> bool {
    crate::url::local_key(url).is_some_and(|k| k == format!("127.0.0.1:{PORT}") || k == format!("localhost:{PORT}"))
}

/// `stopped`, `unloaded` (API up, model not in memory) or `loaded`.
pub fn server_state() -> &'static str {
    match http::get_json(&format!("http://127.0.0.1:{PORT}/health"), "", Duration::from_secs(2)) {
        Err(_) => "stopped",
        Ok(v) if v.get("loaded").and_then(|l| l.as_bool()) == Some(true) => "loaded",
        Ok(_) => "unloaded",
    }
}

fn answers() -> bool {
    server_state() != "stopped"
}

/// The pid in the pid file, when that process is still the server.
fn our_pid(ctx: &Ctx) -> Option<i32> {
    let pid: i32 = std::fs::read_to_string(ctx.pid_file()).ok()?.trim().parse().ok()?;
    let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let cmd = String::from_utf8_lossy(&cmd);
    (cmd.contains("serve.server") && cmd.contains(CONFIG)).then_some(pid)
}

/// Starts the API server (unloaded), detached, as the user, unless it
/// answers; waits up to a minute for it.
pub fn start(ctx: &Ctx, idle_minutes: u32) -> Result<(), String> {
    if answers() {
        return Ok(());
    }
    let engine = ctx.engine().ok_or("the Strata engine is not installed")?;
    let model = ctx.model().ok_or("the local model is not there")?;
    let hw = hardware(ctx);
    let gpu = hw.gpu.clone().ok_or("no AMD RDNA1 graphics card found")?;
    std::fs::create_dir_all(&ctx.data).map_err(|e| e.to_string())?;
    let cfg = engine_config(&engine, &model, &ctx.data, &gpu, hw.ram, idle_minutes);
    crate::paths::write_private(&ctx.config(), cfg.to_string().as_bytes()).map_err(|e| e.to_string())?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(ctx.data.join("server.log")).map_err(|e| e.to_string())?;
    let log2 = log.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(&ctx.python);
    cmd.current_dir(engine.join("terminal"))
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .args(["-m", "serve.server", "--engine", "strata", "--config"])
        .arg(ctx.config())
        .args(["--host", "127.0.0.1", "--port", &PORT.to_string(), "--no-api-key", "--lazy"]);
    if idle_minutes > 0 {
        cmd.args(["--idle-unload", &(idle_minutes as u64 * 60).to_string()]);
    }
    cmd.stdin(Stdio::null()).stdout(log).stderr(log2);
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid and setpriority are async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            libc::setpriority(libc::PRIO_PROCESS, 0, 10);
            Ok(())
        });
    }
    let mut child = cmd.spawn().map_err(|e| format!("could not start the local model: {e}"))?;
    let _ = std::fs::write(ctx.pid_file(), child.id().to_string());
    let until = Instant::now() + Duration::from_secs(60);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(500));
        if answers() {
            std::thread::spawn(move || {
                let _ = child.wait();
            });
            return Ok(());
        }
        if let Ok(Some(st)) = child.try_wait() {
            return Err(format!("the local model's server ended ({st}); see {}", ctx.data.join("server.log").display()));
        }
    }
    Err("the local model's server did not come up in a minute".into())
}

/// Stops the server Lite started (a server started by someone else is left alone).
pub fn stop(ctx: &Ctx) {
    let Some(pid) = our_pid(ctx) else { return };
    // SAFETY: signals to a process we checked is our server.
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let until = Instant::now() + Duration::from_secs(10);
    while Instant::now() < until && Path::new(&format!("/proc/{pid}")).exists() {
        std::thread::sleep(Duration::from_millis(100));
    }
    if Path::new(&format!("/proc/{pid}")).exists() {
        unsafe {
            libc::kill(pid, libc::SIGKILL);
        }
    }
    let _ = std::fs::remove_file(ctx.pid_file());
}

/* ── status ───────────────────────────────────────────────────── */

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Status {
    pub hardware: Hardware,
    /// An engine was found (LiteAura's `package`).
    pub package: bool,
    pub engine_dir: Option<PathBuf>,
    pub model_ready: bool,
    pub model_dir: Option<PathBuf>,
    /// `stopped`, `unloaded` or `loaded`.
    pub server: &'static str,
    /// Lite started the server that answers.
    pub ours: bool,
    pub base_url: String,
    pub model: &'static str,
    /// Lite can download and convert the model itself (not yet).
    pub portable: bool,
}

impl Status {
    /// The card belongs on the page: such a card is there, or the engine or model is.
    pub fn relevant(&self) -> bool {
        self.hardware.gpu.is_some() || self.package || self.model_ready
    }

    /// Lite can run it now.
    pub fn ready(&self) -> bool {
        self.package && self.model_ready && self.hardware.gpu.is_some()
    }
}

/// Reads everything the card shows: sysfs, a few file sizes and a loopback
/// `/health` (milliseconds; nothing is started).
pub fn status(ctx: &Ctx) -> Status {
    let engine_dir = ctx.engine();
    let model_dir = ctx.model();
    let server = server_state();
    Status {
        hardware: hardware(ctx),
        package: engine_dir.is_some(),
        engine_dir,
        model_ready: model_dir.is_some(),
        model_dir,
        ours: server != "stopped" && our_pid(ctx).is_some(),
        server,
        base_url: base_url(),
        model: MODEL_NAME,
        portable: false,
    }
}

/// The card's first line: `Qwen4 35B · Strata · <card> · 8.0 GB · 32 GB RAM`.
pub fn head_line(hw: &Hardware) -> String {
    let mut parts = vec!["Qwen4 35B · Strata".to_string()];
    if let Some(g) = &hw.gpu {
        parts.push(format!("{} · {:.1} GB", g.name, g.vram as f64 / 1e9));
    }
    if hw.ram > 0 {
        parts.push(format!("{} GB RAM", (hw.ram as f64 / (1u64 << 30) as f64).round()));
    }
    parts.join(" · ")
}

/// A test machine: `root` gets a fake `/sys` and `/proc`.
#[cfg(test)]
pub fn fake_sys(root: &Path, vram: u64, ram_kib: u64) {
    let write = |p: PathBuf, s: &str| {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    };
    let n = root.join("sys/class/kfd/kfd/topology/nodes");
    write(n.join("0/properties"), "simd_count 0\ngfx_target_version 0\nvendor_id 0\n");
    write(n.join("1/properties"), "simd_count 48\ngfx_target_version 100102\nvendor_id 4098\ndevice_id 29504\ndrm_render_minor 129\n");
    write(root.join("sys/class/drm/renderD129/device/mem_info_vram_total"), &vram.to_string());
    write(root.join("proc/meminfo"), &format!("MemTotal:       {ram_kib} kB\n"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(dir: &Path) -> Ctx {
        Ctx {
            engines: vec![dir.join("engine")],
            python: "/bin/false".into(),
            data: dir.join("data"),
            models: vec![dir.join("data/qwen4"), dir.join("liteaura/qwen4")],
            sys_root: dir.join("root"),
            shard2_size: 4,
            trunk_size: 3,
        }
    }

    #[test]
    fn the_5500m_is_found_with_its_override() {
        let dir = tempfile::tempdir().unwrap();
        fake_sys(&dir.path().join("root"), 8_573_157_376, 32 * 1024 * 1024);
        let c = ctx(dir.path());
        let hw = hardware(&c);
        let g = hw.gpu.clone().unwrap();
        assert_eq!((g.gfx.as_str(), g.index, g.hsa_override.as_deref()), ("gfx1012", 0, Some("10.1.0")));
        assert_eq!(g.name, "Radeon RX 5500 / Pro 5500M (Navi 14)");
        assert!(hw.problems.iter().all(|p| p.contains("disk")), "{:?}", hw.problems);
        assert_eq!(head_line(&hw), "Qwen4 35B · Strata · Radeon RX 5500 / Pro 5500M (Navi 14) · 8.6 GB · 32 GB RAM");
        assert_eq!(ram_keep_gib(32 << 30), 10);
    }

    #[test]
    fn small_cards_and_little_ram_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        fake_sys(&dir.path().join("root"), 4_000_000_000, 16 * 1024 * 1024);
        let hw = hardware(&ctx(dir.path()));
        assert!(hw.problems.iter().any(|p| p.contains("8 GB are needed")));
        assert!(hw.problems.iter().any(|p| p.contains("24 GB are needed")));
        // No such card at all: the page leaves the card out.
        let none = tempfile::tempdir().unwrap();
        let st = status(&ctx(none.path()));
        assert!(!st.relevant() && !st.ready());
    }

    #[test]
    fn an_engine_and_a_model_already_there_are_adopted() {
        let dir = tempfile::tempdir().unwrap();
        fake_sys(&dir.path().join("root"), 8_573_157_376, 32 * 1024 * 1024);
        let c = ctx(dir.path());
        let w = |p: PathBuf, s: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, s).unwrap();
        };
        w(dir.path().join("engine/bin/strata"), "x");
        w(dir.path().join("engine/terminal/serve/server.py"), "x");
        let m = dir.path().join("liteaura/qwen4");
        w(m.join(TRUNK), "abc");
        w(m.join(PACK).join("index.txt"), "x");
        w(m.join(PROFILE), "x");
        w(m.join(SHARD2), "abcd");
        let st = status(&c);
        assert!(st.relevant() && st.ready() && !st.portable);
        assert_eq!(st.model_dir, Some(m.clone()));
        let cfg = engine_config(&st.engine_dir.unwrap(), &m, &c.data, st.hardware.gpu.as_ref().unwrap(), 32 << 30, 10);
        let args: Vec<&str> = cfg["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap()).collect();
        assert!(args.windows(2).any(|w| w == ["--prefill", "512"]));
        assert!(args.windows(2).any(|w| w == ["--ram-keep-gib", "10"]));
        assert_eq!(cfg["env"]["HSA_OVERRIDE_GFX_VERSION"], "10.1.0");
        assert_eq!(cfg["idle_unload_s"], 600);
        // A half-converted model is not taken.
        std::fs::remove_file(m.join(PROFILE)).unwrap();
        assert!(c.model().is_none());
    }

    #[test]
    fn the_endpoint() {
        assert!(is_local_endpoint("http://127.0.0.1:8092/v1"));
        assert!(is_local_endpoint("http://localhost:8092/v1/"));
        assert!(!is_local_endpoint("http://127.0.0.1:8090/v1"));
    }
}
