//! `lite-settings --tailscale-daemon`: the supervisor of the private
//! `tailscaled`.
//!
//! Lite has no main server, and the Settings panel is not the place to keep a
//! network daemon alive, so the private Tailscale gets its own small process.
//! It runs while the user wants it ([`crate::wanted`]: they chose the private
//! copy and pressed Start): the session starts it (`exec lite-settings
//! --tailscale-daemon` in the sway config; it quits at once when Tailscale is
//! not wanted) and the Settings page starts it on Start. It owns
//! `tailscaled --tun=userspace-networking` as a child (restarted with backoff
//! after a crash; the child dies with it), and listens on
//! `$XDG_RUNTIME_DIR/lite/lite-tailscale.sock` for:
//!
//! - `quit`: stop the daemon and exit (Stop, or a switch to the system daemon);
//! - `ping`: nothing (the page checks that it runs).
//!
//! While idle it is two threads blocked in `recv` and `wait`: no CPU, no
//! polling. The machine's own (system) Tailscale is never touched here.

use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use lite_ui::app;

/// Bus name of the supervisor (its message socket).
pub const NAME: &str = "lite-tailscale";
/// The flag of the program that runs it.
pub const FLAG: &str = "--tailscale-daemon";
/// The program that serves [`FLAG`].
pub const PROGRAM: &str = "lite-settings";

/// True when a supervisor answers on its socket.
pub fn running() -> bool {
    app::send(NAME, "ping")
}

/// The program to start: this one when it is lite-settings, else the
/// lite-settings next to it, else the one on `PATH`.
fn program() -> PathBuf {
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

/// Start a detached supervisor unless one runs. False when it could not be
/// started (it may still quit at once when Tailscale is not wanted).
pub fn start() -> bool {
    if running() {
        return true;
    }
    let mut cmd = Command::new(program());
    cmd.arg(FLAG).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Its own session: closing Settings leaves it running.
    // SAFETY: setsid is async-signal-safe; nothing else runs in the child.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        // Reaped by a thread so it never stays a zombie of the caller.
        Ok(mut child) => {
            let _ = std::thread::Builder::new().name("ts-spawn".into()).stack_size(64 * 1024).spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// Ask a running supervisor to quit and wait until it is gone (8 s at most;
/// stopping `tailscaled` takes up to 5).
pub fn stop() {
    if !app::send(NAME, "quit") {
        return;
    }
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until && running() {
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The supervisor's main: returns the exit code.
pub fn run() -> i32 {
    if running() || !crate::wanted() {
        return 0;
    }
    let assistant = crate::assistant(None);
    if !assistant.refresh().installed {
        eprintln!("{NAME}: Tailscale is not installed");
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
    assistant.resume();
    let mut buf = [0u8; 64];
    loop {
        let Ok(n) = sock.recv(&mut buf) else { continue };
        // `ping` and anything else: nothing to do.
        if std::str::from_utf8(&buf[..n]).unwrap_or("").trim() == "quit" {
            break;
        }
    }
    // The daemon goes first: `stop()` waits for the socket to go, and then
    // nothing of the private Tailscale runs any more.
    assistant.shutdown();
    let _ = std::fs::remove_file(&path);
    0
}
