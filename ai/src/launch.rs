//! Local model servers that are off until a chat needs them (LiteAura's
//! `services/local_launch.rs`).
//!
//! An endpoint on this machine (`127.0.0.1`, `localhost`) is started on the
//! first request when Lite knows how: the private Ollama (its supervisor,
//! [`crate::ollama::daemon`]), the adopted Strata server
//! ([`crate::strata`]), or a saved setup with a start command (a script that
//! runs the server). It is stopped after it sits unused for the idle time of
//! Settings › Assistant, by its stop command or by Lite (the private Ollama
//! stops by itself). A stopped server holds no RAM or VRAM.
//!
//! One server can offer several models when its engine loads one at a time:
//! the start command names them in a placeholder,
//! `{model:qwen4-q4,qwen4-q3,qwen4-q2}`, replaced by the one a request asks
//! for; a request for another one waits for the requests in flight, stops
//! the server and starts it again with that model.
//!
//! The chat calls [`before_request`] on its worker thread before a turn,
//! holds the returned [`Busy`] while the turn runs, and calls [`reap`] when
//! [`next_stop`] says a server is due. Lite has no main server, so this state
//! lives in the chat's process; a server it did not start is never stopped.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::config::Config;
use crate::url::local_key;
use crate::{http, neutrino, ollama, profiles, strata};

/// The models a start command offers (`{model:a,b,c}`), in order.
pub fn placeholder_models(start: &str) -> Vec<String> {
    let Some(i) = start.find("{model:") else { return Vec::new() };
    let rest = &start[i + "{model:".len()..];
    let Some(end) = rest.find('}') else { return Vec::new() };
    rest[..end].split(',').map(|m| m.trim().to_string()).filter(|m| !m.is_empty()).collect()
}

/// The start command with its `{model:…}` (or `{model}`) placeholder
/// replaced by `model`.
pub fn with_model(start: &str, model: &str) -> String {
    if let Some(i) = start.find("{model") {
        if let Some(end) = start[i..].find('}') {
            return format!("{}{}{}", &start[..i], model, &start[i + end + 1..]);
        }
    }
    start.to_string()
}

/// How Lite starts and stops one local server.
#[derive(Clone, Debug, PartialEq)]
pub enum Way {
    /// Lite's private Ollama, through its supervisor.
    Ollama,
    /// The adopted Strata server.
    Strata,
    /// Neutrino-2's.
    Neutrino,
    /// A saved setup's commands (run with `sh -c`).
    Commands { start: String, stop: String },
}

/// How the local server at `base` can be started, if Lite knows.
pub fn way(cfg: &Config, base: &str) -> Option<Way> {
    let key = local_key(base)?;
    if let Some((start, stop, _)) = profiles::launch_commands(cfg, &key) {
        return Some(Way::Commands { start, stop });
    }
    if strata::is_local_endpoint(base) {
        let ctx = strata::Ctx::from_env();
        if ctx.engine().is_some() && ctx.model().is_some() {
            return Some(Way::Strata);
        }
    }
    if neutrino::is_local_endpoint(base) {
        let ctx = neutrino::Ctx::from_env();
        if ctx.engine().is_some() && ctx.model().is_some() {
            return Some(Way::Neutrino);
        }
    }
    if local_key(&cfg.ollama_v1()).as_deref() == Some(key.as_str()) && ollama::program(&ollama::Layout::here()).is_some() {
        return Some(Way::Ollama);
    }
    None
}

/// The models a local server can be started with (its start command's
/// placeholder, Strata's quantizations), for a model picker; empty when
/// it names none.
pub fn models(cfg: &Config, base: &str) -> Vec<String> {
    way(cfg, base).map(|w| choices(&w)).unwrap_or_default()
}

fn choices(way: &Way) -> Vec<String> {
    match way {
        Way::Commands { start, .. } => placeholder_models(start),
        Way::Strata => strata::Ctx::from_env().names(),
        Way::Ollama | Way::Neutrino => Vec::new(),
    }
}

#[derive(Default)]
struct Activity {
    last: Option<Instant>,
    busy: Arc<AtomicUsize>,
    /// Used through Lite since it last stopped (so the reaper stops it).
    started: bool,
    base: String,
}

fn acts() -> &'static Mutex<HashMap<String, Activity>> {
    static A: std::sync::OnceLock<Mutex<HashMap<String, Activity>>> = std::sync::OnceLock::new();
    A.get_or_init(Default::default)
}

/// One start or switch at a time.
fn starting() -> &'static Mutex<()> {
    static S: std::sync::OnceLock<Mutex<()>> = std::sync::OnceLock::new();
    S.get_or_init(Default::default)
}

const T: Duration = Duration::from_secs(2);

/// The server answers its model list (any 2xx), or Strata its `/health`.
pub fn answers(base: &str) -> bool {
    if strata::is_local_endpoint(base) {
        return strata::server_state() != "stopped";
    }
    if neutrino::is_local_endpoint(base) {
        // While it loads it refuses requests.
        return matches!(neutrino::server_state(), "loaded" | "asleep");
    }
    http::request("GET", &format!("{}/models", base.trim_end_matches('/')), "", None, T).is_ok_and(|r| r.ok())
}

/// Anything listens there (a server that wants a key still answers 401).
fn reachable(base: &str) -> bool {
    http::answers(&format!("{}/models", base.trim_end_matches('/')), T)
}

/// The models a running server says it serves.
fn served(base: &str) -> Vec<String> {
    http::get_json(&format!("{}/models", base.trim_end_matches('/')), "", Duration::from_secs(3))
        .ok()
        .and_then(|v| v["data"].as_array().map(|a| a.iter().filter_map(|m| m["id"].as_str().map(str::to_string)).collect()))
        .unwrap_or_default()
}

/// Held for the length of one request: the server is not stopped under it.
pub struct Busy(Arc<AtomicUsize>, String);

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
        if let Some(a) = acts().lock().ok().as_mut().and_then(|m| m.get_mut(&self.1)) {
            a.last = Some(Instant::now());
        }
    }
}

/// Before a request to `base` for `model`: starts the server when Lite knows
/// how and it is down, or starts it again with `model` when it offers
/// several and another is loaded, and marks it busy until the returned guard
/// drops. A remote endpoint is none of this: `Ok(None)`. Blocks (up to the
/// server's start time).
pub fn before_request(cfg: &Config, base: &str, model: &str) -> Result<Option<Busy>, String> {
    let Some(key) = local_key(base) else { return Ok(None) };
    let Some(how) = way(cfg, base) else {
        if !reachable(base) {
            return Err(format!(
                "the local server {key} does not answer and has no start command: start it, or add its start and stop commands in Settings › Assistant"
            ));
        }
        return Ok(None);
    };
    let choices = choices(&how);
    let wanted = choices.iter().find(|m| m.as_str() == model.trim()).cloned().or_else(|| choices.first().cloned());
    {
        let _g = starting().lock().map_err(|_| "busy".to_string())?;
        if !answers(base) {
            launch(cfg, &how, base, wanted.as_deref())?;
        } else if (how != Way::Strata || strata::ours(&strata::Ctx::from_env())) && choices.iter().any(|m| m.as_str() == model.trim()) && !served(base).iter().any(|m| m == model.trim()) {
            wait_idle(&key);
            stop_with(&how);
            for _ in 0..120 {
                if !answers(base) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(500));
            }
            launch(cfg, &how, base, Some(model.trim()))?;
        }
    }
    let mut map = acts().lock().map_err(|_| "busy".to_string())?;
    let a = map.entry(key.clone()).or_default();
    a.last = Some(Instant::now());
    a.started = how != Way::Ollama;
    a.base = base.to_string();
    a.busy.fetch_add(1, Ordering::SeqCst);
    Ok(Some(Busy(a.busy.clone(), key)))
}

fn wait_idle(key: &str) {
    let busy = acts().lock().ok().and_then(|m| m.get(key).map(|a| a.busy.clone()));
    if let Some(busy) = busy {
        for _ in 0..1800 {
            if busy.load(Ordering::SeqCst) == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

fn sh(command: &str) -> std::io::Result<std::process::ExitStatus> {
    // No pipes: a command that leaves the server running in the background
    // (`… &`) would hold them open and never "finish".
    std::process::Command::new("sh")
        .args(["-c", command])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
}

/// Starts the server and waits for it to answer.
fn launch(cfg: &Config, how: &Way, base: &str, model: Option<&str>) -> Result<(), String> {
    match how {
        Way::Ollama => {
            if !ollama::daemon::start() {
                return Err("could not start Ollama".into());
            }
            if !ollama::daemon::wait_answers(&cfg.ollama_base(), Duration::from_secs(60)) {
                return Err("Ollama did not come up in a minute".into());
            }
            Ok(())
        }
        // One of the two at a time: starting one stops the other, once its requests are done.
        Way::Strata => {
            wait_idle(&format!("127.0.0.1:{}", neutrino::PORT));
            strata::start(&strata::Ctx::from_env(), cfg.idle_minutes, model.unwrap_or(""))
        }
        Way::Neutrino => {
            wait_idle(&format!("127.0.0.1:{}", strata::PORT));
            neutrino::start(&neutrino::Ctx::from_env(), cfg.idle_minutes)
        }
        Way::Commands { start, .. } => {
            let command = match model {
                Some(m) => with_model(start, m),
                None => start.clone(),
            };
            let status = sh(&command).map_err(|e| format!("could not start the local model: {e}"))?;
            if !status.success() {
                return Err(format!("could not start the local model: the start command failed ({status})"));
            }
            // A large model reads its weights before the API answers.
            let limit = std::env::var("LITE_AI_START_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(300u64);
            let until = Instant::now() + Duration::from_secs(limit);
            while Instant::now() < until {
                std::thread::sleep(Duration::from_millis(250));
                if answers(base) {
                    return Ok(());
                }
            }
            Err(format!("the local model's server did not come up in {} minutes", limit / 60))
        }
    }
}

fn stop_with(how: &Way) {
    match how {
        Way::Ollama => ollama::daemon::stop(),
        Way::Strata => strata::stop(&strata::Ctx::from_env()),
        Way::Neutrino => neutrino::stop(&neutrino::Ctx::from_env()),
        Way::Commands { stop, .. } => {
            if !stop.is_empty() {
                let _ = sh(stop);
            }
        }
    }
}

/// Stops a local server now, however it is started (Settings' Stop).
pub fn stop_now(cfg: &Config, base: &str) {
    if let Some(how) = way(cfg, base) {
        if let Some(key) = local_key(base) {
            wait_idle(&key);
            if let Some(a) = acts().lock().ok().as_mut().and_then(|m| m.get_mut(&key)) {
                a.started = false;
                a.last = None;
            }
        }
        stop_with(&how);
    }
}

/// Frees the memory local chat models hold, so something else can use the card: Ollama
/// unloads its models, the server at `base` stops if Lite can start it again. Each comes back
/// with its next request. Nothing of the caller may be under way there. Waits until `enough`,
/// for a while.
pub fn make_room(cfg: &Config, base: &str, enough: &dyn Fn() -> bool) {
    if enough() {
        return;
    }
    let ollama = cfg.ollama_url.trim_end_matches('/');
    for m in ollama::loaded(ollama) {
        ollama::unload(ollama, &m);
    }
    if !base.starts_with(ollama) {
        stop_now(cfg, base);
    }
    for _ in 0..60 {
        if enough() {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn idle(cfg: &Config) -> Option<Duration> {
    (cfg.idle_minutes > 0).then(|| Duration::from_secs(cfg.idle_minutes as u64 * 60))
}

/// When the next server Lite started becomes due for its idle stop.
pub fn next_stop(cfg: &Config) -> Option<Instant> {
    let idle = idle(cfg)?;
    let map = acts().lock().ok()?;
    map.values().filter(|a| a.started && a.busy.load(Ordering::SeqCst) == 0).filter_map(|a| a.last.map(|t| t + idle)).min()
}

/// Stops the servers Lite started that sat idle past the idle time. Blocks
/// while their stop commands run: call it from a worker thread. Returns the
/// servers stopped.
pub fn reap(cfg: &Config) -> Vec<String> {
    let Some(idle) = idle(cfg) else { return Vec::new() };
    let due: Vec<(String, String)> = match acts().lock() {
        Ok(map) => map
            .iter()
            .filter(|(_, a)| a.started && a.busy.load(Ordering::SeqCst) == 0 && a.last.is_some_and(|t| t.elapsed() >= idle))
            .map(|(k, a)| (k.clone(), a.base.clone()))
            .collect(),
        Err(_) => return Vec::new(),
    };
    let mut stopped = Vec::new();
    for (key, base) in due {
        // Two setups may share one server (two models of one engine on two
        // ports): starting one stops the other. Stop only what still answers.
        if answers(&base) {
            if let Some(how) = way(cfg, &base) {
                stop_with(&how);
                stopped.push(key.clone());
            }
        }
        if let Some(a) = acts().lock().ok().as_mut().and_then(|m| m.get_mut(&key)) {
            a.started = false;
            a.last = None;
        }
    }
    stopped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Profile;

    #[test]
    fn a_start_command_names_the_models_it_can_load() {
        let cmd = "~/strata/terminal/start-5500m.sh strata-{model:qwen4-q4, qwen4-q3,qwen4-q2}-5500m.json";
        assert_eq!(placeholder_models(cmd), ["qwen4-q4", "qwen4-q3", "qwen4-q2"]);
        assert_eq!(with_model(cmd, "qwen4-q3"), "~/strata/terminal/start-5500m.sh strata-qwen4-q3-5500m.json");
        assert_eq!(with_model("run {model} now", "m"), "run m now");
        assert!(placeholder_models("~/strata/terminal/start-5500m.sh").is_empty());
        assert_eq!(with_model("plain", "m"), "plain");
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    #[test]
    fn a_silent_server_without_a_start_command_says_what_to_do() {
        let cfg = Config { ollama_url: "http://127.0.0.1:1".into(), ..Config::default() };
        let err = before_request(&cfg, &format!("http://127.0.0.1:{}/v1", free_port()), "").err().unwrap();
        assert!(err.contains("start command"), "{err}");
        // A remote endpoint is none of this module's business.
        assert!(before_request(&cfg, "https://api.deepseek.com/v1", "").unwrap().is_none());
    }

    /// A server started through its start command answers, is stopped once
    /// idle, and the next request brings it back. The "server" is Python's
    /// file server answering `/v1/models` from a file.
    #[test]
    fn started_on_demand_and_stopped_when_idle() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("v1")).unwrap();
        std::fs::write(dir.path().join("v1/models"), r#"{"data":[]}"#).unwrap();
        let port = free_port();
        let base = format!("http://127.0.0.1:{port}/v1");
        let d = dir.path().display();
        let start = format!("cd {d} && (python3 -m http.server {port} --bind 127.0.0.1 >/dev/null 2>&1 & echo $! > {d}/pid)");
        let stop = format!("kill $(cat {d}/pid)");
        let mut cfg = Config { idle_minutes: 1, ..Config::default() };
        cfg.profiles.push(Profile { id: "p".into(), name: "local".into(), provider: "openai".into(), base_url: base.clone(), start_command: start, stop_command: stop, ..Profile::default() });
        assert!(matches!(way(&cfg, &base), Some(Way::Commands { .. })));

        let busy = before_request(&cfg, &base, "").unwrap();
        assert!(answers(&base));
        // Busy: never due.
        assert!(next_stop(&cfg).is_none());
        drop(busy);
        let due = next_stop(&cfg).unwrap();
        assert!(due > Instant::now() + Duration::from_secs(50));
        // Pretend the minute passed.
        if let Some(a) = acts().lock().unwrap().get_mut(&format!("127.0.0.1:{port}")) {
            a.last = Some(Instant::now() - Duration::from_secs(61));
        }
        assert_eq!(reap(&cfg), vec![format!("127.0.0.1:{port}")]);
        let mut down = false;
        for _ in 0..40 {
            if !answers(&base) {
                down = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(down, "the server still answers");
        assert!(next_stop(&cfg).is_none());
        drop(before_request(&cfg, &base, "").unwrap());
        assert!(answers(&base));
        stop_now(&cfg, &base);
        for _ in 0..40 {
            if !answers(&base) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!answers(&base));
    }
}
