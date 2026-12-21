//! The private `tailscaled`: a child process the app supervises.
//!
//! It runs as the user with `--tun=userspace-networking` (no TUN device, no
//! root, no routes or DNS changes), its own `--statedir` and `--socket`, and
//! `--port=0` so it never fights a system daemon over UDP 41641. A crash is
//! followed by a restart with backoff; `stop` ends it with SIGTERM. On Linux
//! the child also gets `PR_SET_PDEATHSIG`, so it never outlives the app.
//!
//! The supervisor thread only blocks in `wait()`: no polling, no cost while
//! nothing happens.

use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::layout::Layout;
use crate::localapi;

const LOG_MAX: u64 = 1024 * 1024;

#[derive(Default)]
struct Shared {
    stop: AtomicBool,
    pid: Mutex<Option<u32>>,
    last_exit: Mutex<Option<String>>,
    running: AtomicBool,
}

/// Owns the supervisor thread. Cheap to clone.
#[derive(Clone, Default)]
pub struct Supervisor {
    shared: Arc<Mutex<Option<Arc<Shared>>>>,
}

impl Supervisor {
    /// Is a supervisor loop active (the daemon running or about to restart)?
    pub fn active(&self) -> bool {
        self.current().is_some_and(|s| s.running.load(Ordering::Relaxed))
    }

    /// How the daemon last exited, if it did.
    pub fn last_exit(&self) -> Option<String> {
        self.current()
            .and_then(|s| s.last_exit.lock().unwrap_or_else(|e| e.into_inner()).clone())
    }

    fn current(&self) -> Option<Arc<Shared>> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Start `daemon` under supervision unless it already runs. A daemon left
    /// from an earlier run of the app (same socket answers) is adopted.
    pub fn start(&self, layout: &Layout, daemon: &Path) -> std::io::Result<()> {
        if self.active() {
            return Ok(());
        }
        let socket = layout.socket();
        if localapi::alive(&socket) {
            return Ok(());
        }
        for dir in [layout.root().to_path_buf(), layout.state_dir(), layout.logs_dir()] {
            fs::create_dir_all(&dir)?;
            set_private(&dir);
        }
        if let Some(parent) = socket.parent() {
            fs::create_dir_all(parent)?;
        }
        let shared = Arc::new(Shared::default());
        shared.running.store(true, Ordering::Relaxed);
        *self.shared.lock().unwrap_or_else(|e| e.into_inner()) = Some(shared.clone());
        let layout = layout.clone();
        let daemon = daemon.to_path_buf();
        std::thread::Builder::new()
            .name("tsassist-tailscaled".into())
            .spawn(move || supervise(&layout, &daemon, &shared))?;
        Ok(())
    }

    /// Stop the daemon (SIGTERM, SIGKILL after 5 s) and wait for it. Also
    /// stops an adopted daemon found through the pid file.
    pub fn stop(&self, layout: &Layout) {
        let taken = self.shared.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(shared) = taken {
            shared.stop.store(true, Ordering::Relaxed);
            let pid = *shared.pid.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(pid) = pid {
                terminate(pid);
            }
            // Let the loop see the flag and leave.
            let deadline = Instant::now() + Duration::from_secs(6);
            while shared.running.load(Ordering::Relaxed) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(50));
            }
        } else if let Some(pid) = adopted_pid(layout) {
            terminate(pid);
        }
        let _ = fs::remove_file(layout.pid_file());
    }
}

/// The arguments the private daemon runs with.
pub fn daemon_args(layout: &Layout) -> Vec<String> {
    vec![
        "--tun=userspace-networking".into(),
        format!("--statedir={}", layout.state_dir().display()),
        format!("--socket={}", layout.socket().display()),
        "--port=0".into(),
    ]
}

fn supervise(layout: &Layout, daemon: &Path, shared: &Shared) {
    let mut backoff = 1u64;
    while !shared.stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        match spawn(layout, daemon) {
            Ok(mut child) => {
                *shared.pid.lock().unwrap_or_else(|e| e.into_inner()) = Some(child.id());
                let _ = fs::write(layout.pid_file(), child.id().to_string());
                let log = child.stderr.take().map(|s| {
                    let path = layout.log_file();
                    std::thread::spawn(move || copy_log(s, &path))
                });
                let status = child.wait();
                *shared.pid.lock().unwrap_or_else(|e| e.into_inner()) = None;
                if let Some(log) = log {
                    let _ = log.join();
                }
                if shared.stop.load(Ordering::Relaxed) {
                    break;
                }
                *shared.last_exit.lock().unwrap_or_else(|e| e.into_inner()) = Some(match status {
                    Ok(s) => format!("tailscaled exited ({s}); see {}", layout.log_file().display()),
                    Err(e) => format!("tailscaled: {e}"),
                });
            }
            Err(e) => {
                *shared.last_exit.lock().unwrap_or_else(|e| e.into_inner()) =
                    Some(format!("could not start {}: {e}", daemon.display()));
            }
        }
        // 1 s after a crash, doubling up to a minute; reset after a good run.
        if started.elapsed() > Duration::from_secs(60) {
            backoff = 1;
        }
        // Sleep in small slices so `stop` is quick.
        let until = Instant::now() + Duration::from_secs(backoff);
        backoff = (backoff * 2).min(60);
        while Instant::now() < until && !shared.stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    shared.running.store(false, Ordering::Relaxed);
}

fn spawn(layout: &Layout, daemon: &Path) -> std::io::Result<std::process::Child> {
    let mut cmd = Command::new(daemon);
    cmd.args(daemon_args(layout))
        .env("TS_LOGS_DIR", layout.logs_dir())
        .current_dir(layout.root())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: prctl is async-signal-safe; nothing else runs in the child.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
    }
    cmd.spawn()
}

/// Append the daemon's stderr to the log, keeping one rotated copy.
fn copy_log(stream: impl std::io::Read, path: &Path) {
    let old = path.with_extension("log.old");
    let open = |path: &PathBuf| fs::OpenOptions::new().create(true).append(true).open(path);
    let Ok(mut out) = open(&path.to_path_buf()) else { return };
    let mut written = out.metadata().map(|m| m.len()).unwrap_or(0);
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        if written > LOG_MAX {
            let _ = fs::rename(path, &old);
            match open(&path.to_path_buf()) {
                Ok(f) => out = f,
                Err(_) => return,
            }
            written = 0;
        }
        if writeln!(out, "{line}").is_ok() {
            written += line.len() as u64 + 1;
        }
    }
}

fn set_private(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
}

/// The pid in the pid file, if that process is our daemon (its command line
/// names our socket).
fn adopted_pid(layout: &Layout) -> Option<u32> {
    let pid: u32 = fs::read_to_string(layout.pid_file()).ok()?.trim().parse().ok()?;
    let cmdline = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let needle = format!("--socket={}", layout.socket().display());
    String::from_utf8_lossy(&cmdline)
        .split('\0')
        .any(|arg| arg == needle)
        .then_some(pid)
}

fn terminate(pid: u32) {
    let Ok(pid) = i32::try_from(pid) else { return };
    // SAFETY: plain signal delivery to a pid we started.
    unsafe {
        libc::kill(pid, libc::SIGTERM);
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        // Signal 0 probes existence; the supervisor thread reaps the child.
        if unsafe { libc::kill(pid, 0) } != 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    unsafe {
        libc::kill(pid, libc::SIGKILL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn userspace_args() {
        let l = Layout::new("/r");
        let a = daemon_args(&l);
        assert_eq!(a[0], "--tun=userspace-networking");
        assert!(a.contains(&"--statedir=/r/state".to_string()));
        assert!(a.contains(&"--socket=/r/tailscaled.sock".to_string()));
        assert!(a.contains(&"--port=0".to_string()));
    }

    #[test]
    fn restarts_after_crash_and_stops() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path().join("ts"));
        // A fake daemon that counts its starts and exits at once.
        let fake = dir.path().join("fake-daemon");
        let count = dir.path().join("count");
        fs::write(&fake, format!("#!/bin/sh\necho start >> {}\necho log line >&2\nexit 1\n", count.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
        let sup = Supervisor::default();
        sup.start(&layout, &fake).unwrap();
        assert!(sup.active());
        std::thread::sleep(Duration::from_millis(1600));
        let starts = fs::read_to_string(&count).unwrap_or_default().lines().count();
        assert!(starts >= 2, "restarted after exit ({starts})");
        assert!(sup.last_exit().unwrap().contains("exited"));
        assert!(fs::read_to_string(layout.log_file()).unwrap().contains("log line"));
        sup.stop(&layout);
        assert!(!sup.active());
    }
}
