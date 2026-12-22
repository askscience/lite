//! YuE2 through HOT-Step-CPP's `ace-server`, the engine LiteAura uses: on
//! this computer ([`Local`], one process per song, on a private loopback port
//! and gone when the song is done) or on a server of the user's own
//! ([`Yue2`]).
//!
//! The protocol: `GET /health`; `POST /yue2/synth` answers `{"id"}`;
//! `GET /job?id=N` tells `status` (`running`, `done`, `failed`, `cancelled`)
//! with `phase_step` of `phase_total`; `GET /job?id=N&result=1` is the WAV;
//! `POST /job?id=N&cancel=1` stops it.
//!
//! Nothing is downloaded here: the engine and its files are the user's to
//! install, [`Here`] says what is found and what is missing.

use std::net::TcpListener;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::*;
use crate::paths;

/// The language model by its name in the protocol, and its size in bytes.
pub const LANGUAGE_MODELS: [(&str, u64); 2] = [("Q4_K_M-imat", 2_429_623_904), ("q8_0", 3_916_164_544)];
/// What every song needs besides, under `<models>/yue2/`.
pub const SHARED: [(&str, u64); 7] = [
    ("yue2-vae-standard-f32.gguf", 530_348_768),
    ("nar_lora_joint_v9.safetensors", 140_560_592),
    ("tokenizer/vocab.json", 3_080_121),
    ("tokenizer/merges.txt", 1_823_241),
    ("tokenizer/special_tokens.json", 14_141),
    ("tokenizer/pretokenizer.json", 900),
    ("tokenizer/expected-ids-corpus.json", 24_681),
];
/// The engine's own archive, bytes.
pub const ENGINE_BYTES: u64 = 390_000_000;
/// Memory a song wants available, bytes.
pub const RAM_WANTED: u64 = 4 << 30;
/// Memory of the graphics card it wants free, bytes.
pub const VRAM_WANTED: u64 = 1 << 30;
/// The one measure there is: minutes of work for a minute of music, on a
/// Radeon with 8 GB (Navi 14; 75 s of music took 8 minutes).
pub const MINUTES_PER_MINUTE: f64 = 6.4;

/// The engine as found on this computer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Here {
    pub engine: Option<PathBuf>,
    pub models: Option<PathBuf>,
    /// Files still missing, with their sizes (all of them without a folder).
    pub missing: Vec<(String, u64)>,
}

impl Here {
    pub fn of(p: &MusicProfile) -> Here {
        let lm = lm(p.model());
        let models = find(&p.models, "YUE2_MODELS_DIR", &[paths::data_dir("yue2").join("models"), paths::home().join("shiny/data/yue2-models")], |d| d.join("yue2").is_dir());
        let engine = find(
            &p.path,
            "YUE2_ENGINE",
            &[
                paths::data_dir("yue2").join("engine/ace-server"),
                paths::home().join("shiny/build/hot-step/engine/ace-server"),
                paths::home().join("shiny/benchmarks/yue-v2/build/hot-step/engine/ace-server"),
            ],
            |f| f.is_file(),
        );
        let missing = SHARED
            .iter()
            .map(|(f, n)| (f.to_string(), *n))
            .chain([(format!("yue2-lm-{}.gguf", lm.0), lm.1)])
            .filter(|(f, _)| !models.as_ref().is_some_and(|d| d.join("yue2").join(f).is_file()))
            .collect();
        Here { engine, models, missing }
    }

    pub fn missing_bytes(&self) -> u64 {
        self.missing.iter().map(|m| m.1).sum::<u64>() + if self.engine.is_none() { ENGINE_BYTES } else { 0 }
    }
}

/// What the user wrote, and only that; else the environment, else the first
/// usual place that has it.
fn find(asked: &str, var: &str, places: &[PathBuf], good: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let asked = asked.trim();
    if !asked.is_empty() {
        let p = match asked.strip_prefix("~/") {
            Some(r) => paths::home().join(r),
            None => PathBuf::from(asked),
        };
        return Some(p).filter(|p| good(p));
    }
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from).into_iter().chain(places.iter().cloned()).find(|p| good(p))
}

fn lm(model: &str) -> (&'static str, u64) {
    LANGUAGE_MODELS.into_iter().find(|m| m.0 == model).unwrap_or(LANGUAGE_MODELS[0])
}

/// A server that speaks the protocol.
pub struct Yue2 {
    base: String,
    key: String,
    model: &'static str,
}

impl Yue2 {
    pub fn new(p: &MusicProfile) -> Yue2 {
        Yue2 { base: p.url.trim().trim_end_matches('/').to_string(), key: p.api_key.trim().to_string(), model: lm(p.model()).0 }
    }

    fn ask(&self, method: &str, path: &str, body: Option<&Value>, max: usize) -> Result<Response, Fail> {
        let url = format!("{}{path}", self.base);
        let bytes = body.map(|b| b.to_string());
        let mut c = Call { timeout: Duration::from_secs(60), max, ..Call::new(method, &url) };
        if !self.key.is_empty() {
            c = c.header("Authorization", &format!("Bearer {}", self.key));
        }
        c.body = bytes.as_ref().map(|b| ("application/json", b.as_bytes()));
        send(&c, &self.key)
    }
}

impl Service for Yue2 {
    fn test(&mut self) -> Result<Tested, Fail> {
        self.ask("GET", "/health", None, 1 << 20).map(|_| Tested::default())
    }

    fn submit(&mut self, r: &Request) -> Result<Submitted, Fail> {
        let mut body = json!({
            "style": r.style,
            "lyrics": if r.instrumental { "" } else { r.lyrics.as_str() },
            "cot": "full",
            // A whole song in one piece hangs 8 GB cards.
            "nar_chunk_frames": 512,
            "ode_steps": 16,
            // 25 frames a second.
            "preview_max_frames": r.seconds.clamp(30, 300) * 25,
            "lm_type": self.model,
            "vae_variant": "standard",
        });
        if let Some(s) = r.seed {
            body["seed"] = json!(s);
        }
        let v = self.ask("POST", "/yue2/synth", Some(&body), 1 << 20)?.json().unwrap_or_default();
        Ok(Submitted::Waiting(Ticket { id: id_of(&v["id"]).ok_or_else(|| Fail::Other("no job in the answer".into()))?, queue: String::new() }))
    }

    fn progress(&mut self, t: &Ticket) -> Result<Progress, Fail> {
        let v = self.ask("GET", &format!("/job?id={}", escape(&t.id)), None, 1 << 20)?.json().unwrap_or_default();
        match v["status"].as_str().unwrap_or("") {
            "done" => Ok(Progress::Ready),
            "failed" => Err(Fail::Other(clean(v["error"].as_str().or(v["message"].as_str()).unwrap_or("the engine could not write it"), &self.key))),
            "cancelled" => Err(Fail::Cancelled),
            "queued" | "pending" => Ok(Progress::Queued),
            // The steps are of the phase, not of the song: no fraction.
            _ => Ok(Progress::Running(None)),
        }
    }

    fn fetch(&mut self, t: &Ticket) -> Result<Audio, Fail> {
        Audio::new(self.ask("GET", &format!("/job?id={}&result=1", escape(&t.id)), None, MAX_AUDIO)?.body, String::new())
    }

    fn cancel(&mut self, t: &Ticket) -> Result<(), Fail> {
        self.ask("POST", &format!("/job?id={}&cancel=1", escape(&t.id)), None, 1 << 20).map(|_| ())
    }

    fn pace(&self) -> Duration {
        Duration::from_secs(2)
    }
}

/// An id, written as text or as a number.
pub(super) fn id_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Percent-encodes all but letters, digits and `-_.~`.
pub(super) fn escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The engine on this computer, started for one song. Dropping it stops it.
pub struct Local {
    engine: PathBuf,
    models: PathBuf,
    model: &'static str,
    run: Option<(Child, Yue2)>,
}

impl Local {
    pub fn new(p: &MusicProfile) -> Result<Local, Fail> {
        let here = Here::of(p);
        match (here.engine, here.models) {
            (Some(engine), Some(models)) => Ok(Local { engine, models, model: lm(p.model()).0, run: None }),
            _ => Err(Fail::Other("the engine or its files are not installed".into())),
        }
    }

    fn start(&mut self) -> Result<(), Fail> {
        let port = TcpListener::bind("127.0.0.1:0").and_then(|l| l.local_addr()).map_err(|e| Fail::Other(e.to_string()))?.port();
        let mut cmd = Command::new(&self.engine);
        cmd.arg("--models").arg(&self.models).args(["--host", "127.0.0.1", "--port", &port.to_string()]);
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        // RADV miscomputes integer dot products on some AMD cards.
        if std::env::var_os("GGML_VK_DISABLE_INTEGER_DOT_PRODUCT").is_none() && lite_hw::machine().gpus.iter().any(|g| g.vendor == lite_hw::Vendor::Amd) {
            cmd.env("GGML_VK_DISABLE_INTEGER_DOT_PRODUCT", "1");
        }
        // SAFETY: both are async-signal-safe system calls. The engine goes
        // when its owner does, and lets the desktop go first.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                libc::setpriority(libc::PRIO_PROCESS, 0, 10);
                Ok(())
            });
        }
        let child = cmd.spawn().map_err(|e| Fail::Other(format!("the engine did not start: {e}")))?;
        let server = Yue2 { base: format!("http://127.0.0.1:{port}"), key: String::new(), model: self.model };
        self.run = Some((child, server));
        let end = Instant::now() + Duration::from_secs(60);
        loop {
            let s = self.server()?;
            if s.test().is_ok() {
                return Ok(());
            }
            if Instant::now() > end {
                return Err(Fail::Other("the engine does not answer".into()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// The running engine, or why there is none.
    fn server(&mut self) -> Result<&mut Yue2, Fail> {
        let (child, s) = self.run.as_mut().ok_or_else(|| Fail::Other("the engine is not running any more".into()))?;
        match child.try_wait() {
            Ok(None) => Ok(s),
            Ok(Some(st)) => Err(Fail::Other(format!("the engine stopped ({st}): not enough memory, or no Vulkan driver"))),
            Err(e) => Err(Fail::Other(e.to_string())),
        }
    }
}

impl Drop for Local {
    fn drop(&mut self) {
        if let Some((mut c, _)) = self.run.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Service for Local {
    /// The files are there; starting the engine would load gigabytes.
    fn test(&mut self) -> Result<Tested, Fail> {
        Ok(Tested::default())
    }

    fn submit(&mut self, r: &Request) -> Result<Submitted, Fail> {
        self.start()?;
        self.server()?.submit(r)
    }

    fn progress(&mut self, t: &Ticket) -> Result<Progress, Fail> {
        self.server()?.progress(t)
    }

    fn fetch(&mut self, t: &Ticket) -> Result<Audio, Fail> {
        self.server()?.fetch(t)
    }

    fn cancel(&mut self, t: &Ticket) -> Result<(), Fail> {
        self.server()?.cancel(t)
    }

    fn pace(&self) -> Duration {
        Duration::from_secs(2)
    }
}
