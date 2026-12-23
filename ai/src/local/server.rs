//! `lite-settings --llama-daemon MODEL`: llama.cpp's server for the chat, one
//! model at a time, on `127.0.0.1:8093`.
//!
//! The chat starts it with its first question ([`crate::launch`]) and starts
//! it again when it asks for another model. After the idle time of the
//! settings llama.cpp lets the model go and this process ends with it, so
//! nothing of it stays in memory. It answers on this computer only, and
//! downloads nothing.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{engine, fit, library};
use crate::config::Config;
use crate::http;

/// Bus name of the process (its message socket).
pub const NAME: &str = "lite-llama";
/// The flag of the program that runs it.
pub const FLAG: &str = "--llama-daemon";
const LOG_MAX: u64 = 1 << 20;

/// 8093, or `LITE_LLAMA_PORT`.
pub fn port() -> u16 {
    std::env::var("LITE_LLAMA_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(8093)
}

fn root() -> String {
    format!("http://127.0.0.1:{}", port())
}

pub fn base_url() -> String {
    format!("{}/v1", root())
}

/// True for an endpoint URL that is this server.
pub fn is_local_endpoint(url: &str) -> bool {
    crate::url::local_key(url).is_some_and(|k| k == format!("127.0.0.1:{}", port()) || k == format!("localhost:{}", port()))
}

pub fn running() -> bool {
    crate::daemon::send(NAME, "ping")
}

/// What the process says of itself, beside its socket.
#[derive(Default, Serialize, Deserialize)]
struct Note {
    model: String,
    /// Why it ended, when it was not asked to.
    error: String,
}

fn note() -> PathBuf {
    crate::paths::socket(NAME).with_extension("json")
}

fn read_note() -> Note {
    std::fs::read(note()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn write_note(model: &str, error: &str) {
    if let Ok(b) = serde_json::to_vec(&Note { model: model.into(), error: error.into() }) {
        let _ = crate::paths::write_private(&note(), &b);
    }
}

/// The model it runs.
pub fn model() -> Option<String> {
    running().then(|| read_note().model).filter(|m| !m.is_empty())
}

fn ready() -> bool {
    http::request("GET", &format!("{}/v1/models", root()), "", None, Duration::from_secs(2)).is_ok_and(|r| r.ok())
}

/// Starts the server with `id` and waits until the model is loaded.
pub fn start(id: &str) -> Result<(), String> {
    if model().as_deref() != Some(id) {
        stop();
        let _ = std::fs::remove_file(note());
        if !crate::daemon::spawn(FLAG, &[id]) {
            return Err("could not start the local model".into());
        }
    }
    // Gigabytes from a slow disk take minutes; a server that gave up is told at once.
    let begun = Instant::now();
    loop {
        std::thread::sleep(Duration::from_millis(250));
        if running() {
            if ready() {
                return Ok(());
            }
        } else {
            let e = read_note().error;
            if !e.is_empty() || begun.elapsed() > Duration::from_secs(10) {
                return Err(format!("the local model did not start: {}", if e.is_empty() { "no answer" } else { &e }));
            }
        }
        if begun.elapsed() > Duration::from_secs(600) {
            return Err("the local model did not load in 10 minutes".into());
        }
    }
}

/// Stops the server and frees its memory.
pub fn stop() {
    if !crate::daemon::send(NAME, "quit") {
        return;
    }
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until && running() {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The server's arguments for a model. `cache`: MiB of memory for the
/// conversations it remembers.
fn args(path: &Path, id: &str, context: u32, cache: u64, idle_minutes: u32) -> Vec<String> {
    let mut v: Vec<String> = ["--host", "127.0.0.1", "--offline", "--no-ui", "-np", "1"].map(String::from).into();
    v.extend(["--port".into(), port().to_string(), "-m".into(), path.display().to_string(), "--alias".into(), id.into(), "-c".into(), context.to_string(), "--cache-ram".into(), cache.to_string()]);
    if idle_minutes > 0 {
        v.extend(["--sleep-idle-seconds".into(), (idle_minutes as u64 * 60).to_string()]);
    }
    v
}

fn log_file() -> PathBuf {
    engine::root().join("server.log")
}

/// The last line that says something went wrong.
fn reason(log: &str) -> String {
    let bad = |l: &&str| ["error", "failed", "unknown", "cannot"].iter().any(|w| l.to_ascii_lowercase().contains(w));
    let line = log.lines().rev().take(60).find(bad).or_else(|| log.lines().rev().find(|l| !l.trim().is_empty())).unwrap_or("");
    line.trim().chars().take(300).collect()
}

fn poll_every() -> Duration {
    let ms = std::env::var("LITE_LLAMA_POLL_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(5000);
    Duration::from_millis(ms)
}

fn sleeping() -> bool {
    http::get_json(&format!("{}/props", root()), "", Duration::from_secs(2)).is_ok_and(|v| v["is_sleeping"].as_bool() == Some(true))
}

/// The process's main: returns the exit code.
pub fn run(id: &str) -> i32 {
    if running() {
        return 0;
    }
    let fail = |e: String| {
        eprintln!("{NAME}: {e}");
        write_note(id, &e);
        1
    };
    let Some(found) = library::files(&library::places()).into_iter().find(|f| f.id == id) else { return fail(format!("{id} is not on this computer")) };
    let Some(engine) = engine::find() else { return fail("the engine (llama.cpp) is not installed".into()) };
    let Some(sock) = crate::daemon::bind(NAME) else { return fail("no socket".into()) };
    write_note(id, "");
    let room = fit::Room::here(engine.card, &found.files[0]);
    let cache = (room.ram / (16 << 20)).min(2048);
    let mut cmd = engine::command(&engine.path);
    cmd.args(args(&found.files[0], id, room.context(found.size, &found.header), cache, Config::load().idle_minutes));
    let code = match spawn(&mut cmd) {
        Err(e) => fail(format!("{}: {e}", engine.path.display())),
        Ok(mut child) => {
            let _ = sock.set_read_timeout(Some(poll_every()));
            let mut buf = [0u8; 64];
            let mut looked = Instant::now();
            let code = loop {
                if sock.recv(&mut buf).is_ok_and(|n| &buf[..n] == b"quit") {
                    break 0;
                }
                if let Ok(Some(_)) = child.try_wait() {
                    break fail(reason(&std::fs::read_to_string(log_file()).unwrap_or_default()));
                }
                // By the clock, not by the silence: an open page asks often.
                if looked.elapsed() >= poll_every() {
                    if sleeping() {
                        break 0;
                    }
                    looked = Instant::now();
                }
            };
            crate::daemon::end(&mut child);
            code
        }
    };
    let _ = std::fs::remove_file(crate::paths::socket(NAME));
    if code == 0 {
        let _ = std::fs::remove_file(note());
    }
    code
}

fn spawn(cmd: &mut Command) -> std::io::Result<std::process::Child> {
    let log = log_file();
    if let Some(d) = log.parent() {
        std::fs::create_dir_all(d)?;
    }
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > LOG_MAX) {
        let _ = std::fs::remove_file(&log);
    }
    let out = std::fs::OpenOptions::new().create(true).append(true).open(&log)?;
    let err = out.try_clone()?;
    cmd.stdin(Stdio::null()).stdout(out).stderr(err);
    engine::kind_to_amd(cmd);
    use std::os::unix::process::CommandExt;
    // SAFETY: prctl and setpriority are async-signal-safe.
    unsafe {
        cmd.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            libc::setpriority(libc::PRIO_PROCESS, 0, 5);
            Ok(())
        });
    }
    cmd.spawn()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_server_stays_on_this_computer() {
        let a = args(Path::new("/m/a.gguf"), "a", 8192, 512, 10);
        let has = |w: &[&str]| a.windows(w.len()).any(|x| x == w);
        assert!(has(&["--host", "127.0.0.1"]) && has(&["--offline"]) && has(&["-m", "/m/a.gguf"]) && has(&["--alias", "a"]) && has(&["-c", "8192"]) && has(&["--sleep-idle-seconds", "600"]));
        assert!(!args(Path::new("/m"), "a", 1, 1, 0).iter().any(|x| x == "--sleep-idle-seconds"));
        assert!(is_local_endpoint(&base_url()) && !is_local_endpoint("http://127.0.0.1:8080/v1") && !is_local_endpoint("https://example.org/v1"));
    }

    #[test]
    fn the_log_says_why() {
        assert_eq!(reason("load\nerror: failed to load model\nmain: exiting\n"), "error: failed to load model");
        assert_eq!(reason("one\ntwo\n\n"), "two");
        assert_eq!(reason(""), "");
    }

    /// A stand-in for llama-server: it "loads" for a moment, answers, and
    /// sleeps once a file says so. No model, no real server.
    const FAKE: &str = r#"#!/usr/bin/env python3
import http.server, json, os, sys, time
if "--help" in sys.argv:
    print("--sleep-idle-seconds --fit --cache-ram"); sys.exit(0)
arg = lambda n: sys.argv[sys.argv.index(n) + 1]
if "Bad" in arg("--alias"):
    print("error: failed to load model"); sys.exit(1)
begun = time.time()
class H(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a): pass
    def do_GET(self):
        body, code = {}, 200
        if self.path == "/props": body = {"is_sleeping": os.path.exists(os.environ["FAKE_SLEEP"])}
        elif time.time() - begun < 0.4: code = 503
        else: body = {"data": [{"id": arg("--alias")}]}
        b = json.dumps(body).encode()
        self.send_response(code); self.send_header("Content-Length", str(len(b))); self.end_headers(); self.wfile.write(b)
http.server.HTTPServer(("127.0.0.1", int(arg("--port"))), H).serve_forever()
"#;

    /// Through the daemon and [`crate::launch`], in a process with its own
    /// environment: on demand, another model, a broken one, idle.
    #[test]
    fn a_model_comes_changes_and_goes() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        std::fs::create_dir_all(d.join("models")).unwrap();
        std::fs::create_dir_all(d.join("run")).unwrap();
        for m in ["A-Q4_K_M", "B-Q8_0", "Bad-Q4_0"] {
            std::fs::write(d.join(format!("models/{m}.gguf")), super::super::gguf::fake_chat(m, 100)).unwrap();
        }
        let exe = std::env::current_exe().unwrap();
        for (name, text) in [
            ("llama-server", FAKE.to_string()),
            ("supervisor", format!("#!/bin/sh\nLITE_RUN_DAEMON=\"$2\" exec {} --exact local::server::tests::child_main --ignored --nocapture\n", exe.display())),
        ] {
            std::fs::write(d.join(name), text).unwrap();
            std::fs::set_permissions(d.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let out = Command::new(&exe)
            .args(["--exact", "local::server::tests::child_chat", "--ignored", "--nocapture"])
            .env("LITE_RUN_CHAT", d)
            .env("HOME", d)
            .env_remove("XDG_DATA_HOME")
            .env_remove("XDG_CONFIG_HOME")
            .env("XDG_RUNTIME_DIR", d.join("run"))
            .env("LITE_LLAMA_DIR", d.join("llama"))
            .env("LITE_LLAMA_SERVER", d.join("llama-server"))
            .env("LITE_LLAMA_PORT", free.to_string())
            .env("LITE_LLAMA_POLL_MS", "100")
            .env("LITE_AI_SUPERVISOR", d.join("supervisor"))
            .env("FAKE_SLEEP", d.join("sleep"))
            .output()
            .unwrap();
        assert!(out.status.success(), "{}\n{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    }

    #[test]
    #[ignore]
    fn child_main() {
        if let Ok(id) = std::env::var("LITE_RUN_DAEMON") {
            run(&id);
        }
    }

    #[test]
    #[ignore]
    fn child_chat() {
        let Some(d) = std::env::var_os("LITE_RUN_CHAT").map(PathBuf::from) else { return };
        let cfg = Config { provider: "openai".into(), openai_base_url: base_url(), ..Config::default() };
        let list = crate::models::list(&cfg);
        assert_eq!((list.models, list.available), (vec!["A-Q4_K_M".into(), "B-Q8_0".into(), "Bad-Q4_0".into()], false));
        assert!(!running(), "looking at the list starts nothing");
        let ask = |m: &str| crate::launch::before_request(&cfg, &base_url(), m).map(|_| ());
        ask("A-Q4_K_M").unwrap();
        assert_eq!(model().as_deref(), Some("A-Q4_K_M"));
        // The picker still offers the others; one of them takes its place.
        assert_eq!(crate::models::list(&cfg).models.len(), 3);
        ask("B-Q8_0").unwrap();
        assert_eq!(model().as_deref(), Some("B-Q8_0"));
        assert!(ask("Bad-Q4_0").unwrap_err().contains("failed to load model"));
        assert!(ask("Gone").unwrap_err().contains("Gone"));
        ask("A-Q4_K_M").unwrap();
        // The idle time is over: the process goes by itself, however often it is asked.
        std::fs::write(d.join("sleep"), "").unwrap();
        let gone = (0..1000).any(|_| {
            std::thread::sleep(Duration::from_millis(10));
            !running() && !ready() && !note().exists()
        });
        assert!(gone);
    }
}
