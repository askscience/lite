//! The other local model: Fermion's Neutrino-2, small enough to fit whole in 8 GB of graphics
//! memory.
//!
//! The engine is llama.cpp with the patches of `packaging/neutrino`, one archive for every
//! distribution; the model comes from Hugging Face ([`install`]). Lite runs the server itself,
//! as the user, on `127.0.0.1:8093`, started on demand ([`crate::launch`]) like Strata's
//! ([`crate::strata`]). Both want the whole card: starting one stops the other.
//!
//! The model has a licence of its own ([`LICENSE_URL`]): the page says so, links to it and
//! carries the line it asks for ([`CREDIT`]).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::http;
use crate::strata::{disk_free, Hardware};

#[cfg(feature = "net")]
pub mod convert;
pub mod install;

pub const PORT: u16 = 8093;
pub const MODEL_NAME: &str = "neutrino-2";
pub const PROFILE_NAME: &str = "Neutrino 2 · local";
pub const LICENSE_URL: &str = "https://huggingface.co/FermionResearch/Neutrino-2/blob/main/LICENSE.md";
/// The line the licence asks of a product the model is used in.
pub const CREDIT: &str = "Powered by Neutrino, Fermion Research";

pub(crate) const MODEL: &str = "neutrino-2-packed.gguf";
pub(crate) const MODEL_SIZE: u64 = 5_230_669_216;
pub(crate) const SERVER: &str = "neutrino-server";
const MIN_VRAM: u64 = 7_500_000_000;
const MIN_RAM: u64 = 7 << 30;
const FINAL_BYTES: u64 = 6_300_000_000;

/// Paths, from the environment (tests build their own).
#[derive(Debug, Clone)]
pub struct Ctx {
    /// Folders an engine may be in.
    pub engines: Vec<PathBuf>,
    /// Lite's own folder: the engine, the model, pid and log.
    pub data: PathBuf,
    pub model_size: u64,
}

impl Ctx {
    pub fn from_env() -> Ctx {
        let env = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty()).map(PathBuf::from);
        let data = env("LITE_NEUTRINO_DATA").unwrap_or_else(|| crate::paths::data_dir("neutrino"));
        let engines = env("LITE_NEUTRINO_DIR").into_iter().chain([data.join("engine")]).collect();
        Ctx { engines, data, model_size: MODEL_SIZE }
    }

    /// The first folder with an engine.
    pub fn engine(&self) -> Option<PathBuf> {
        self.engines.iter().find(|d| d.join(SERVER).is_file()).cloned()
    }

    /// The model, when it is whole.
    pub fn model(&self) -> Option<PathBuf> {
        Some(self.data.join(MODEL)).filter(|p| std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() == self.model_size))
    }

    fn pid_file(&self) -> PathBuf {
        self.data.join("server.pid")
    }
}

/* ── hardware ─────────────────────────────────────────────────── */

/// The card it would run on: a discrete one, the most memory first.
fn card(m: &lite_hw::Machine) -> Option<&lite_hw::Gpu> {
    m.gpus.iter().filter(|g| g.usable_for_ai() && g.vram.is_some()).max_by_key(|g| g.vram)
}

/// What it needs, against `m`; `disk` is free where the model goes, 0 when it is there already.
fn check(m: &lite_hw::Machine, disk: Option<u64>) -> Hardware {
    let gb = |b: u64| b as f64 / 1e9;
    let mut hw = Hardware { ram: m.ram, disk_free: disk.unwrap_or(0), ..Hardware::default() };
    match card(m) {
        None => hw.problems.push("no graphics card with memory of its own found".into()),
        Some(g) => {
            let vram = g.vram.unwrap_or(0);
            if vram < MIN_VRAM {
                hw.problems.push(format!("the graphics card has {:.1} GB of memory; 8 GB are needed", gb(vram)));
            }
            if g.vendor != lite_hw::Vendor::Amd {
                hw.warnings.push("tried only on AMD graphics cards so far".into());
            }
        }
    }
    if m.ram < MIN_RAM {
        hw.problems.push(format!("{:.0} GB of RAM; 8 GB are needed", m.ram as f64 / (1u64 << 30) as f64));
    }
    if let Some(d) = disk.filter(|d| *d < FINAL_BYTES) {
        hw.problems.push(format!("{:.0} GB free on disk; the model needs about 6 GB", gb(d)));
    }
    hw
}

/// The number the engine gives the card with `vram` bytes, from its `--list-devices`
/// (`  Vulkan1: AMD … (8192 MiB, 8168 MiB free)`): the one closest in memory. An integrated
/// card says it has the computer's RAM.
fn device(list: &str, vram: u64) -> Option<String> {
    list.lines()
        .filter_map(|l| {
            let (name, rest) = l.trim().split_once(": ")?;
            let mib: u64 = rest.rsplit_once(" (")?.1.split_once(" MiB")?.0.parse().ok()?;
            name.starts_with("Vulkan").then(|| ((mib << 20).abs_diff(vram), name.to_string()))
        })
        .min()
        .map(|d| d.1)
}

/* ── the server ───────────────────────────────────────────────── */

pub fn base_url() -> String {
    format!("http://127.0.0.1:{PORT}/v1")
}

/// True for an endpoint URL that is this server.
pub fn is_local_endpoint(url: &str) -> bool {
    crate::url::local_key(url).is_some_and(|k| k == format!("127.0.0.1:{PORT}") || k == format!("localhost:{PORT}"))
}

/// `stopped`, `loading` (it answers, the model is not in yet), `loaded` or `asleep` (the
/// memory is free, the next question loads it again).
pub fn server_state() -> &'static str {
    let get = |path: &str| http::request("GET", &format!("http://127.0.0.1:{PORT}/{path}"), "", None, Duration::from_secs(2));
    match get("health") {
        Err(_) => "stopped",
        Ok(r) if r.ok() => match get("props").and_then(|r| r.json()) {
            Ok(v) if v["is_sleeping"] == true => "asleep",
            _ => "loaded",
        },
        Ok(_) => "loading",
    }
}

/// The pid in the pid file, when that process is still the server.
fn our_pid(ctx: &Ctx) -> Option<i32> {
    let pid: i32 = std::fs::read_to_string(ctx.pid_file()).ok()?.trim().parse().ok()?;
    let cmd = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let cmd = String::from_utf8_lossy(&cmd);
    (cmd.contains("llama-server") && cmd.contains(MODEL)).then_some(pid)
}

/// The settings it was measured with on a Radeon with 8 GB: a context of 32K, prompts read 256
/// tokens at a time, points to resume from close to each other (the thoughts of a turn are
/// taken out of the next prompt), no draft model (slower outside code).
fn args(model: &Path, device: &str, idle_minutes: u32) -> Vec<String> {
    let port = PORT.to_string();
    let mut a: Vec<String> = [
        "-dev", device, "-ngl", "99", "-c", "32768", "-np", "1", "-ub", "256", "-cms", "256", "--temp", "0.6", "--top-p", "0.95", "--reasoning-budget", "4096",
        "--chat-template-kwargs", r#"{"add_generation_prompt":false}"#, "-a", MODEL_NAME, "--host", "127.0.0.1", "--port", &port, "--no-ui", "--offline",
    ]
    .map(String::from)
    .into();
    a.extend(["-m".into(), model.to_string_lossy().into_owned()]);
    if idle_minutes > 0 {
        a.extend(["--sleep-idle-seconds".into(), (idle_minutes as u64 * 60).to_string()]);
    }
    a
}

/// Starts the server, detached, as the user, unless it answers; waits until the model is in
/// the card's memory. Strata's server, when Lite started it, stops first.
pub fn start(ctx: &Ctx, idle_minutes: u32) -> Result<(), String> {
    let log_file = ctx.data.join("server.log");
    let mut child = match server_state() {
        "loaded" | "asleep" => return Ok(()),
        "loading" => None,
        _ => {
            let engine = ctx.engine().ok_or("the Neutrino engine is not installed")?;
            let model = ctx.model().ok_or("the local model is not there")?;
            let vram = card(lite_hw::machine()).and_then(|g| g.vram).ok_or("no graphics card with memory of its own found")?;
            crate::strata::stop(&crate::strata::Ctx::from_env());
            let server = engine.join(SERVER);
            let list = Command::new(&server).arg("--list-devices").stdin(Stdio::null()).output().map_err(|e| format!("could not start the local model: {e}"))?;
            let dev = device(&String::from_utf8_lossy(&list.stdout), vram).ok_or("the graphics card is not visible to Vulkan: its driver (Mesa, or the maker's) is missing")?;
            let log = std::fs::File::create(&log_file).map_err(|e| e.to_string())?;
            let mut cmd = Command::new(server);
            cmd.args(args(&model, &dev, idle_minutes)).stdin(Stdio::null()).stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log);
            use std::os::unix::process::CommandExt;
            // SAFETY: setsid and setpriority are async-signal-safe.
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                    Ok(())
                });
            }
            let child = cmd.spawn().map_err(|e| format!("could not start the local model: {e}"))?;
            let _ = std::fs::write(ctx.pid_file(), child.id().to_string());
            Some(child)
        }
    };
    let until = Instant::now() + Duration::from_secs(180);
    while Instant::now() < until {
        std::thread::sleep(Duration::from_millis(250));
        if server_state() == "loaded" {
            if let Some(mut c) = child {
                std::thread::spawn(move || {
                    let _ = c.wait();
                });
            }
            return Ok(());
        }
        if let Some(Ok(Some(st))) = child.as_mut().map(|c| c.try_wait()) {
            return Err(format!("the local model's server ended ({st}); see {}", log_file.display()));
        }
    }
    Err("the local model's server did not come up in three minutes".into())
}

/// Stops the server Lite started (a server started by someone else is left alone).
pub fn stop(ctx: &Ctx) {
    let Some(pid) = our_pid(ctx) else { return };
    crate::strata::end(pid);
    let _ = std::fs::remove_file(ctx.pid_file());
}

/* ── status ───────────────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq)]
pub struct Status {
    pub hardware: Hardware,
    /// The card's name and memory.
    pub card: Option<(String, u64)>,
    pub engine: bool,
    pub model: bool,
    /// As [`server_state`] says.
    pub server: &'static str,
}

impl Status {
    /// The card belongs on the page: a graphics card that can hold it, or it is there.
    pub fn relevant(&self) -> bool {
        self.card.as_ref().is_some_and(|c| c.1 >= MIN_VRAM) || (self.engine && self.model)
    }

    pub fn ready(&self) -> bool {
        self.engine && self.model && self.card.is_some()
    }

    /// The first line: `Neutrino 2 · llama.cpp · <card> · 8.6 GB · 32 GB RAM`.
    pub fn head_line(&self) -> String {
        let mut parts = vec!["Neutrino 2 · llama.cpp".to_string()];
        if let Some((name, vram)) = &self.card {
            parts.push(format!("{name} · {:.1} GB", *vram as f64 / 1e9));
        }
        if self.hardware.ram > 0 {
            parts.push(format!("{} GB RAM", (self.hardware.ram as f64 / (1u64 << 30) as f64).round()));
        }
        parts.join(" · ")
    }
}

/// Reads what the page shows (nothing is started).
pub fn status(ctx: &Ctx) -> Status {
    let m = lite_hw::machine();
    let model = ctx.model().is_some();
    Status {
        hardware: check(m, (!model).then(|| disk_free(&ctx.data))),
        card: card(m).map(|g| (g.model.clone(), g.vram.unwrap_or(0))),
        engine: ctx.engine().is_some(),
        model,
        server: server_state(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn machine(vendor: lite_hw::Vendor, vram: u64, ram: u64) -> lite_hw::Machine {
        let gpu = lite_hw::Gpu { vendor, model: "Card".into(), pci: "0000:03:00.0".into(), device: "0x7340".into(), driver: "amdgpu".into(), vram: Some(vram), integrated: false, rdna1: false };
        let igpu = lite_hw::Gpu { integrated: true, vram: None, ..gpu.clone() };
        lite_hw::Machine { ram, gpus: vec![igpu, gpu], ..lite_hw::machine().clone() }
    }

    #[test]
    fn what_it_needs() {
        use lite_hw::Vendor::{Amd, Nvidia};
        let hw = check(&machine(Amd, 8_573_157_376, 32 << 30), Some(50_000_000_000));
        assert!(hw.problems.is_empty() && hw.warnings.is_empty(), "{hw:?}");
        assert_eq!(check(&machine(Nvidia, 8_573_157_376, 32 << 30), None).warnings.len(), 1);
        // Too small a card, too little RAM, a full disk.
        assert_eq!(check(&machine(Amd, 4_000_000_000, 4 << 30), Some(1_000_000_000)).problems.len(), 3);
        assert_eq!(check(&lite_hw::Machine { gpus: Vec::new(), ..machine(Amd, 0, 32 << 30) }, None).problems.len(), 1);
    }

    #[test]
    fn the_integrated_card_is_not_the_one() {
        let list = "Available devices:\n  Vulkan0: Intel(R) UHD Graphics 630 (CFL GT2) (15994 MiB, 14395 MiB free)\n  Vulkan1: AMD Radeon Graphics (RADV NAVI14) (8192 MiB, 8168 MiB free)\n";
        assert_eq!(device(list, 8_573_157_376).as_deref(), Some("Vulkan1"));
        assert_eq!(device("Available devices:\n  (none)\n", 8_573_157_376), None);
    }

    #[test]
    fn half_a_model_is_none() {
        let d = tempfile::tempdir().unwrap();
        let ctx = Ctx { engines: vec![d.path().join("engine")], data: d.path().into(), model_size: 4 };
        assert!(ctx.engine().is_none() && ctx.model().is_none());
        std::fs::create_dir(d.path().join("engine")).unwrap();
        std::fs::write(d.path().join("engine").join(SERVER), "").unwrap();
        std::fs::write(d.path().join(MODEL), "abc").unwrap();
        assert!(ctx.engine().is_some() && ctx.model().is_none());
        std::fs::write(d.path().join(MODEL), "abcd").unwrap();
        assert!(ctx.model().is_some());
        // A pid file of a process that is something else is not ours.
        std::fs::write(ctx.pid_file(), std::process::id().to_string()).unwrap();
        assert_eq!(our_pid(&ctx), None);
    }

    /// The real engine and model (`LITE_NEUTRINO_DIR`, `LITE_NEUTRINO_DATA`): it starts on the
    /// right card, answers with and without thoughts, and is gone when stopped.
    #[test]
    #[ignore = "needs the engine, the model and a card with 8 GB"]
    fn the_real_server() {
        let ctx = Ctx::from_env();
        let t = Instant::now();
        start(&ctx, 1).unwrap();
        println!("loaded in {:?}", t.elapsed());
        assert!(our_pid(&ctx).is_some());
        for thinking in [true, false] {
            let body = serde_json::json!({
                "model": MODEL_NAME, "messages": [{ "role": "user", "content": "Quanto fa 17 per 23? Rispondi con una frase." }],
                "max_tokens": 600, "chat_template_kwargs": { "enable_thinking": thinking },
            });
            let v = http::post_json(&format!("{}/chat/completions", base_url()), "", &body, Duration::from_secs(120)).unwrap();
            println!("thinking {thinking}: {} {}", v["choices"][0]["message"], v["timings"]);
            assert!(v["choices"][0]["message"]["content"].as_str().unwrap().contains("391"));
        }
        // Asleep, it holds nothing of the card and wakes with a question.
        if std::env::var_os("NEUTRINO_SLEEP").is_some() {
            println!("in use {:?}", crate::machine::vram_free());
            std::thread::sleep(Duration::from_secs(75));
            println!("asleep {:?}", crate::machine::vram_free());
            assert_eq!(server_state(), "asleep");
        }
        stop(&ctx);
        assert_eq!((server_state(), our_pid(&ctx)), ("stopped", None));
    }

    /// With both engines and models there: one of the two at a time.
    #[test]
    #[ignore = "needs both engines, both models and an RDNA1 card with 8 GB"]
    fn one_of_the_two_at_a_time() {
        use crate::strata;
        let (n, q) = (Ctx::from_env(), strata::Ctx::from_env());
        let states = || (server_state(), strata::server_state());
        assert_eq!(states(), ("stopped", "stopped"), "one is running already");
        strata::start(&q, 1, "").unwrap();
        assert_eq!(states(), ("stopped", "unloaded"));
        start(&n, 1).unwrap();
        assert_eq!(states(), ("loaded", "stopped"));
        strata::start(&q, 1, "").unwrap();
        assert_eq!(states(), ("stopped", "unloaded"));
        strata::stop(&q);
        assert_eq!(states(), ("stopped", "stopped"));
    }

    #[test]
    fn it_sleeps_only_when_asked_to() {
        let has = |m: u32| args(Path::new("/m"), "Vulkan1", m).iter().any(|a| a == "--sleep-idle-seconds");
        assert!(has(10) && !has(0));
        assert!(is_local_endpoint(&base_url()) && !is_local_endpoint(&crate::strata::base_url()));
    }
}
