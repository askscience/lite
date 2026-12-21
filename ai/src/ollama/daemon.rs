//! `lite-settings --ollama-daemon`: the supervisor of Lite's private
//! `ollama serve`.
//!
//! Lite has no main server, so the private Ollama gets a small process of its
//! own, as the private Tailscale does. It is started on demand: by a chat
//! request to the Ollama endpoint when nothing answers there
//! ([`crate::launch::before_request`]), or by Start in Settings › Assistant.
//! It runs `ollama serve` as its child (the child dies with it) with the
//! models in Lite's folder and Ollama's own unload time set to the idle time
//! of Settings, and listens on `$XDG_RUNTIME_DIR/lite/lite-ollama.sock` for:
//!
//! - `quit`: stop Ollama and exit (Stop);
//! - `ping`: nothing (to see that it runs).
//!
//! Every 30 seconds it asks Ollama which models are loaded (`/api/ps`, a
//! loopback request); once none has been for the idle time, it stops Ollama
//! and exits, so nothing of it stays in memory. "Never" keeps it running
//! until Stop. While it waits it is one thread blocked in `recv`.

use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::Layout;
use crate::config::Config;
use crate::url::Url;

/// Bus name of the supervisor (its message socket).
pub const NAME: &str = "lite-ollama";
/// The flag of the program that runs it.
pub const FLAG: &str = "--ollama-daemon";
/// The program that serves [`FLAG`].
pub const PROGRAM: &str = "lite-settings";
/// Ollama's log is cut when it grows past this at a start.
const LOG_MAX: u64 = 1 << 20;

fn send(msg: &str) -> bool {
    UnixDatagram::unbound().and_then(|s| s.send_to(msg.as_bytes(), crate::paths::socket(NAME))).is_ok()
}

/// True when a supervisor answers on its socket.
pub fn running() -> bool {
    send("ping")
}

/// The program to start: `LITE_OLLAMA_SUPERVISOR`, this one when it is
/// lite-settings, else the lite-settings next to it, else the one on `PATH`.
fn program() -> PathBuf {
    if let Some(p) = std::env::var_os("LITE_OLLAMA_SUPERVISOR").filter(|v| !v.is_empty()) {
        return PathBuf::from(p);
    }
    let exe = std::env::current_exe().ok();
    if let Some(exe) = &exe {
        if exe.file_name().is_some_and(|n| n == PROGRAM) {
            return exe.clone();
        }
        if let Some(sibling) = exe.parent().map(|d| d.join(PROGRAM)).filter(|p| p.is_file()) {
            return sibling;
        }
    }
    PathBuf::from(PROGRAM)
}

/// Starts a detached supervisor unless one runs. False when it could not be started.
pub fn start() -> bool {
    if running() {
        return true;
    }
    let mut cmd = Command::new(program());
    cmd.arg(FLAG).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Its own session: closing Settings or the chat leaves it running.
    // SAFETY: setsid is async-signal-safe; nothing else runs in the child.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(mut child) => {
            let _ = std::thread::Builder::new().name("ollama-spawn".into()).stack_size(64 * 1024).spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// Asks a running supervisor to quit and waits until it is gone (8 s at most).
pub fn stop() {
    if !send("quit") {
        return;
    }
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until && running() {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Waits until Ollama answers at `base` (true) or `limit` passes.
pub fn wait_answers(base: &str, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    loop {
        if super::version(base).is_some() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn idle_limit(cfg: &Config) -> Option<Duration> {
    if let Some(s) = std::env::var("LITE_OLLAMA_IDLE_SECS").ok().and_then(|v| v.parse::<u64>().ok()) {
        return Some(Duration::from_secs(s));
    }
    (cfg.idle_minutes > 0).then(|| Duration::from_secs(cfg.idle_minutes as u64 * 60))
}

fn poll_every() -> Duration {
    std::env::var("LITE_OLLAMA_POLL_MS").ok().and_then(|v| v.parse().ok()).map(Duration::from_millis).unwrap_or(Duration::from_secs(30))
}

/// `ollama serve` with Lite's folder, as a child that dies with this process.
fn spawn(program: &PathBuf, layout: &Layout, host: &str, keep_alive: &str) -> std::io::Result<Child> {
    let _ = std::fs::create_dir_all(layout.models());
    let log = layout.log();
    if std::fs::metadata(&log).is_ok_and(|m| m.len() > LOG_MAX) {
        let _ = std::fs::remove_file(&log);
    }
    let out = std::fs::OpenOptions::new().create(true).append(true).open(&log)?;
    let err = out.try_clone()?;
    let mut cmd = Command::new(program);
    cmd.arg("serve")
        .env("OLLAMA_HOST", host)
        .env("OLLAMA_MODELS", layout.models())
        .env("OLLAMA_KEEP_ALIVE", keep_alive)
        .stdin(Stdio::null())
        .stdout(out)
        .stderr(err);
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

fn end(child: &mut Child) {
    // SAFETY: a plain signal to our own child.
    unsafe {
        libc::kill(child.id() as i32, libc::SIGTERM);
    }
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if matches!(child.try_wait(), Ok(Some(_))) {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The supervisor's main: returns the exit code.
pub fn run() -> i32 {
    if running() {
        return 0;
    }
    let cfg = Config::load();
    let base = cfg.ollama_base();
    let Some(u) = Url::parse(&base).filter(|u| u.is_loopback()) else {
        eprintln!("{NAME}: {base} is not on this machine");
        return 1;
    };
    if super::version(&base).is_some() {
        // The machine's Ollama answers there: nothing to run.
        return 0;
    }
    let layout = Layout::here();
    let Some(program) = super::program(&layout) else {
        eprintln!("{NAME}: Ollama is not installed");
        return 1;
    };
    let path = crate::paths::socket(NAME);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(&path);
    let sock = match UnixDatagram::bind(&path) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("{NAME}: {}: {e}", path.display());
            return 1;
        }
    };
    let idle = idle_limit(&cfg);
    let keep_alive = match cfg.idle_minutes {
        0 => "-1".to_string(),
        m => format!("{m}m"),
    };
    let mut child = match spawn(&program, &layout, &u.authority(), &keep_alive) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{NAME}: {}: {e}", program.display());
            let _ = std::fs::remove_file(&path);
            return 1;
        }
    };
    let _ = sock.set_read_timeout(Some(poll_every()));
    let mut idle_since = Instant::now();
    let mut buf = [0u8; 64];
    let code = loop {
        match sock.recv(&mut buf) {
            Ok(n) if std::str::from_utf8(&buf[..n]).unwrap_or("").trim() == "quit" => break 0,
            Ok(_) => {}
            Err(_) => {}
        }
        if let Ok(Some(st)) = child.try_wait() {
            eprintln!("{NAME}: ollama ended ({st})");
            break 1;
        }
        if let Some(limit) = idle {
            if super::loaded(&base).is_empty() {
                if idle_since.elapsed() >= limit {
                    break 0;
                }
            } else {
                idle_since = Instant::now();
            }
        }
    };
    end(&mut child);
    let _ = std::fs::remove_file(&path);
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Server;

    #[test]
    fn the_supervisor_runs_a_fake_ollama_until_it_sits_idle() {
        // No HTTP server here: the supervisor only needs its program to stay
        // up; the fake "ollama" records its environment and sleeps.
        let dir = tempfile::tempdir().unwrap();
        let rt = dir.path().join("run");
        std::fs::create_dir_all(&rt).unwrap();
        let root = dir.path().join("ollama");
        let layout = Layout::new(root.clone());
        std::fs::create_dir_all(layout.binary().parent().unwrap()).unwrap();
        let fake = layout.binary();
        std::fs::write(&fake, format!("#!/bin/sh\necho \"$1 $OLLAMA_HOST $OLLAMA_KEEP_ALIVE $OLLAMA_MODELS\" > {}/args\nexec sleep 30\n", root.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A port where nothing answers, so the machine has no Ollama there.
        let free = Server::start(vec![]);
        let port = free.port();
        drop(free);
        let cfg = Config { ollama_url: format!("http://127.0.0.1:{port}"), idle_minutes: 5, ..Config::default() };
        cfg.save_to(&dir.path().join("ai.json")).unwrap();
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "ollama::daemon::tests::child_main", "--ignored", "--nocapture"])
            .env("LITE_RUN_DAEMON", "1")
            .env("XDG_RUNTIME_DIR", &rt)
            .env("LITE_AI_CONFIG", dir.path().join("ai.json"))
            .env("LITE_OLLAMA_DIR", &root)
            .env("LITE_OLLAMA_IDLE_SECS", "1")
            .env("LITE_OLLAMA_POLL_MS", "100")
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
        let args = std::fs::read_to_string(root.join("args")).unwrap();
        assert_eq!(args.trim(), format!("serve 127.0.0.1:{port} 5m {}", layout.models().display()));
        assert!(!rt.join("lite/lite-ollama.sock").exists());
    }

    /// Runs the supervisor in a separate test process (it binds sockets and
    /// spawns children; the environment above points it at a temp folder).
    #[test]
    #[ignore]
    fn child_main() {
        if std::env::var("LITE_RUN_DAEMON").is_err() {
            return;
        }
        let t = Instant::now();
        assert_eq!(run(), 0);
        // Idle after a second, noticed at the next poll.
        assert!(t.elapsed() < Duration::from_secs(5));
    }
}
