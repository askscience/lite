//! `lite-files --share-daemon [wake]`: the owner of the Gokapi server.
//!
//! Lite has no main server, so public share links need a small supervisor
//! that outlives the Files window. It holds the share gate (the only port
//! Funnel or the user's reverse proxy reaches, `lite_files_core::share::gate`)
//! and starts Gokapi as its child **on demand**: when a recipient opens a link
//! (the gate asks before forwarding) or when the window needs the API (the
//! `wake` message). Gokapi stops again after [`idle`] with no connection to
//! it. While nobody uses a link, the daemon is two threads blocked in `recv`
//! and `accept`: no CPU, about 1 MB of memory, and Gokapi is not running.
//! The cost is the first request after a pause, which waits for Gokapi to
//! start (about a second; links keep working).
//!
//! It runs while sharing is enabled (`lite.json`): the session starts it
//! (`exec lite-files --share-daemon` in the sway config: it exits at once
//! when sharing is off) and the window starts it when needed. It listens on
//! `$XDG_RUNTIME_DIR/lite/lite-files-share.sock` for:
//!
//! - `wake`: start Gokapi now (the window is about to use the API);
//! - `restart`: stop Gokapi; the next use starts it with its new config;
//! - `quit`: stop everything and exit (sharing turned off or set up again);
//! - `ping`: nothing (the window checks that the daemon runs).
//!
//! It writes its state to `$XDG_RUNTIME_DIR/lite/lite-files-share.json`
//! (`{ "gokapi": bool, "error": string|null }`) for the window's settings.

use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use lite_files_core::share::gate::{Gate, Upstream};
use lite_files_core::share::server::{self, Instance};
use crate::tailscale::{self, Tailscale};
use lite_files_core::share::{install, log_path, theme};
use lite_ui::app;

/// Bus name of the daemon (its message socket).
pub const NAME: &str = "lite-files-share";
pub const FLAG: &str = "--share-daemon";
/// How long Gokapi may wait for its first answer after a start.
const START_TIMEOUT: Duration = Duration::from_secs(30);
/// Gokapi's log is cut when it grows past this at a start.
const LOG_MAX: u64 = 1024 * 1024;

/// How long Gokapi stays up with nothing connected (10 minutes;
/// `LITE_SHARE_IDLE_SECS` for the tests).
pub fn idle() -> Duration {
    std::env::var("LITE_SHARE_IDLE_SECS").ok().and_then(|s| s.parse().ok()).map(Duration::from_secs).unwrap_or(Duration::from_secs(600))
}

/// The daemon's state file.
pub fn status_path() -> PathBuf {
    app::socket_path(NAME).with_extension("json")
}

/// True when a daemon answers on the socket.
pub fn running() -> bool {
    app::send(NAME, "ping")
}

/// Send `msg` to the daemon, starting it (with `wake`) when it does not run.
/// Returns false when it could not be started.
pub fn send_or_start(msg: &str) -> bool {
    if app::send(NAME, msg) {
        return true;
    }
    if msg == "quit" || msg == "restart" {
        return true;
    }
    spawn()
}

/// Start a detached daemon that wakes Gokapi at once.
pub fn spawn() -> bool {
    let Ok(exe) = std::env::current_exe() else { return false };
    let mut cmd = Command::new(exe);
    cmd.arg(FLAG).arg("wake").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Its own session: closing the window (or its terminal) leaves it running.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        // Reaped by a thread so it never stays a zombie of the window.
        Ok(mut child) => {
            let _ = std::thread::Builder::new().name("share-spawn".into()).spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// Ask a running daemon to quit and wait until it is gone (5 s at most).
pub fn quit_and_wait() {
    if !app::send(NAME, "quit") {
        return;
    }
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until && running() {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// What the daemon knows about Gokapi.
struct State {
    pid: Option<u32>,
    /// Pids being stopped on purpose (no error when they exit).
    stopping: Vec<u32>,
    last_used: Instant,
    error: Option<String>,
}

struct Sup {
    inst: Instance,
    st: Mutex<State>,
    cv: Condvar,
    /// Requests the gate is forwarding now.
    active: AtomicUsize,
}

impl Sup {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write_status(&self, st: &State) {
        let v = serde_json::json!({ "gokapi": st.pid.is_some(), "error": st.error, "pid": std::process::id() });
        let _ = std::fs::write(status_path(), v.to_string());
    }

    /// Start Gokapi when it is not running. Called with the lock held.
    fn spawn_gokapi(self: &Arc<Self>, st: &mut State) -> Result<(), String> {
        if st.pid.is_some() {
            return Ok(());
        }
        let bin = install::server_bin().ok_or("Gokapi is not installed")?;
        // Gokapi reads custom/ and its config only at start: the look first. A
        // failure only costs the look, never the links.
        if let Err(e) = theme::write_theme() {
            eprintln!("{NAME}: could not write the share theme: {e}");
        }
        let _ = server::set_public_name(server::PUBLIC_NAME);
        let log = log_path();
        if std::fs::metadata(&log).is_ok_and(|m| m.len() > LOG_MAX) {
            let _ = std::fs::rename(&log, log.with_extension("log.old"));
        }
        let out = std::fs::OpenOptions::new().create(true).append(true).open(&log).map_err(|e| format!("open gokapi.log: {e}"))?;
        let err = out.try_clone().map_err(|e| e.to_string())?;
        let mut cmd = server::gokapi_command(&bin);
        cmd.stdout(Stdio::from(out)).stderr(Stdio::from(err));
        // If the daemon dies, the server goes with it rather than holding the port.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        // The death signal follows the thread that forked, not the process: a
        // short-lived thread would take Gokapi with it. So the thread that
        // waits for Gokapi also starts it, and lives exactly as long.
        let (tx, rx) = std::sync::mpsc::channel();
        let me = self.clone();
        std::thread::Builder::new()
            .name("gokapi-wait".into())
            .stack_size(64 * 1024)
            .spawn(move || {
                let mut child = match cmd.spawn() {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = tx.send(Err(format!("start gokapi: {e}")));
                        return;
                    }
                };
                let pid = child.id();
                let _ = tx.send(Ok(pid));
                let status = child.wait();
                let mut st = me.lock();
                if st.pid == Some(pid) {
                    st.pid = None;
                }
                if let Some(i) = st.stopping.iter().position(|p| *p == pid) {
                    st.stopping.remove(i);
                } else {
                    st.error = Some(match status {
                        Ok(s) => format!("gokapi exited ({s}); see {}", log_path().display()),
                        Err(e) => format!("gokapi wait failed: {e}"),
                    });
                }
                me.write_status(&st);
                me.cv.notify_all();
            })
            .map_err(|e| e.to_string())?;
        let pid = rx.recv().map_err(|_| "start gokapi: the thread failed".to_string())??;
        st.pid = Some(pid);
        st.error = None;
        st.last_used = Instant::now();
        self.write_status(st);
        self.cv.notify_all();
        Ok(())
    }

    /// Start Gokapi if needed and wait until it accepts connections.
    fn wake(self: &Arc<Self>) -> bool {
        {
            let mut st = self.lock();
            st.last_used = Instant::now();
            if let Err(e) = self.spawn_gokapi(&mut st) {
                st.error = Some(e);
                self.write_status(&st);
                return false;
            }
        }
        let until = Instant::now() + START_TIMEOUT;
        loop {
            if server::is_listening(self.inst.port) {
                return true;
            }
            if self.lock().pid.is_none() || Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Stop Gokapi (SIGTERM, then SIGKILL after 5 s).
    fn stop_gokapi(&self) {
        let pid = {
            let mut st = self.lock();
            let Some(pid) = st.pid.take() else { return };
            st.stopping.push(pid);
            self.write_status(&st);
            pid
        };
        unsafe { libc::kill(pid as i32, libc::SIGTERM) };
        let until = Instant::now() + Duration::from_secs(5);
        let mut st = self.lock();
        while st.stopping.contains(&pid) && Instant::now() < until {
            st = self.cv.wait_timeout(st, Duration::from_millis(200)).map(|(g, _)| g).unwrap_or_else(|e| e.into_inner().0);
        }
        if st.stopping.contains(&pid) {
            unsafe { libc::kill(pid as i32, libc::SIGKILL) };
        }
    }

    /// Stops Gokapi once nothing used it for [`idle`]. Sleeps while Gokapi is
    /// not running, and wakes once per idle period while it is.
    fn idle_loop(self: Arc<Self>) {
        let idle = idle();
        loop {
            let mut st = self.lock();
            while st.pid.is_none() {
                st = self.cv.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            let due = st.last_used + idle;
            let now = Instant::now();
            if now < due {
                drop(self.cv.wait_timeout(st, due - now));
                continue;
            }
            if self.active.load(Ordering::SeqCst) > 0 || connections(self.inst.port) > 0 {
                // An upload or a download is going on: look again later.
                st.last_used = now;
                continue;
            }
            drop(st);
            self.stop_gokapi();
        }
    }
}

/// The gate's view of the supervisor.
struct Hook(Arc<Sup>);

impl Upstream for Hook {
    fn ensure(&self) -> bool {
        self.0.wake()
    }

    fn begin(&self) {
        self.0.active.fetch_add(1, Ordering::SeqCst);
        self.0.lock().last_used = Instant::now();
    }

    fn end(&self) {
        self.0.active.fetch_sub(1, Ordering::SeqCst);
        self.0.lock().last_used = Instant::now();
    }
}

/// Established TCP connections to local port `port` (`/proc/net/tcp*`).
pub fn connections(port: u16) -> usize {
    ["/proc/net/tcp", "/proc/net/tcp6"].iter().filter_map(|p| std::fs::read_to_string(p).ok()).map(|s| count_established(&s, port)).sum()
}

/// Lines of a `/proc/net/tcp` table in state ESTABLISHED (01) whose local
/// address has `port`.
pub fn count_established(table: &str, port: u16) -> usize {
    let want = format!("{port:04X}");
    table
        .lines()
        .skip(1)
        .filter(|l| {
            let mut f = l.split_whitespace();
            let local = f.nth(1).unwrap_or("");
            let state = f.nth(1).unwrap_or("");
            state == "01" && local.rsplit(':').next() == Some(want.as_str())
        })
        .count()
}

/// The daemon's main. Exits 0 when sharing is off or another daemon runs.
pub fn run(args: &[String]) -> i32 {
    let wake = args.iter().any(|a| a == "wake");
    if running() {
        if wake {
            app::send(NAME, "wake");
        }
        return 0;
    }
    let Some(inst) = server::load_instance().filter(|i| i.enabled) else { return 0 };
    if install::server_bin().is_none() {
        eprintln!("{NAME}: Gokapi is not installed");
        return 1;
    }
    let path = app::socket_path(NAME);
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
    let sup = Arc::new(Sup { inst: inst.clone(), st: Mutex::new(State { pid: None, stopping: Vec::new(), last_used: Instant::now(), error: None }), cv: Condvar::new(), active: AtomicUsize::new(0) });
    sup.write_status(&sup.lock());
    let gate = match Gate::start(inst.gate_port, inst.port, Arc::new(Hook(sup.clone()))) {
        Ok(g) => g,
        Err(e) => {
            let mut st = sup.lock();
            st.error = Some(e.clone());
            sup.write_status(&st);
            eprintln!("{NAME}: {e}");
            let _ = std::fs::remove_file(&path);
            return 1;
        }
    };
    {
        let s = sup.clone();
        let _ = std::thread::Builder::new().name("share-idle".into()).stack_size(64 * 1024).spawn(move || s.idle_loop());
    }
    if inst.mode == "funnel" {
        // Point the Funnel at the gate again (tailscaled keeps it, but the
        // gate's port may have moved); never blocks the daemon.
        let s = sup.clone();
        let port = inst.gate_port;
        let _ = std::thread::Builder::new().name("share-funnel".into()).spawn(move || {
            let r = match tailscale::status() {
                Tailscale::Ready(_) => tailscale::funnel(port, true),
                _ => Err("Tailscale is not running: the links are not reachable from outside".into()),
            };
            if let Err(e) = r {
                let mut st = s.lock();
                st.error = Some(e);
                s.write_status(&st);
            }
        });
    }
    if wake {
        let s = sup.clone();
        let _ = std::thread::Builder::new().name("share-wake".into()).spawn(move || {
            s.wake();
        });
    }
    let mut buf = [0u8; 256];
    loop {
        let Ok(n) = sock.recv(&mut buf) else { continue };
        match std::str::from_utf8(&buf[..n]).unwrap_or("").trim() {
            "wake" => {
                let s = sup.clone();
                let _ = std::thread::Builder::new().name("share-wake".into()).spawn(move || {
                    s.wake();
                });
            }
            "restart" => sup.stop_gokapi(),
            "quit" => break,
            _ => {}
        }
    }
    sup.stop_gokapi();
    gate.stop();
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(status_path());
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_established_connections_on_a_port() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:1092 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 1 1\n\
   1: 0100007F:1092 0100007F:D3A4 01 00000000:00000000 00:00000000 00000000  1000        0 2 1\n\
   2: 0100007F:D3A4 0100007F:1092 01 00000000:00000000 00:00000000 00000000  1000        0 3 1\n\
   3: 0100007F:1092 0100007F:D3A6 06 00000000:00000000 00:00000000 00000000  1000        0 4 1\n";
        // 0x1092 = 4242: one established (line 1); the listener, the client
        // side and a TIME_WAIT do not count.
        assert_eq!(count_established(table, 4242), 1);
        assert_eq!(count_established(table, 4243), 0);
    }
}
