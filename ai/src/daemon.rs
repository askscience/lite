//! The small processes behind the assistant: one program, `lite-settings`,
//! with a flag for each ([`crate::ollama::daemon`], [`crate::local::jobs`],
//! [`crate::local::server`]). Each has a message socket in
//! `$XDG_RUNTIME_DIR/lite`, exists only while it has work, and outlives the
//! window that asked for it.

use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// The program that serves the flags.
pub const PROGRAM: &str = "lite-settings";

/// Sends `msg` to the process called `name`; false when there is none.
pub fn send(name: &str, msg: &str) -> bool {
    UnixDatagram::unbound().and_then(|s| s.send_to(msg.as_bytes(), crate::paths::socket(name))).is_ok()
}

/// The program to start: `LITE_AI_SUPERVISOR` (`LITE_OLLAMA_SUPERVISOR`), this
/// one when it is lite-settings, else the lite-settings next to it, else the
/// one on `PATH`.
fn program() -> PathBuf {
    for var in ["LITE_AI_SUPERVISOR", "LITE_OLLAMA_SUPERVISOR"] {
        if let Some(p) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            return PathBuf::from(p);
        }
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

/// Starts `lite-settings FLAG ARGS` in a session of its own.
pub fn spawn(flag: &str, args: &[&str]) -> bool {
    let mut cmd = Command::new(program());
    cmd.arg(flag).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: setsid is async-signal-safe; nothing else runs in the child.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    match cmd.spawn() {
        Ok(mut child) => {
            let _ = std::thread::Builder::new().name("ai-spawn".into()).stack_size(64 * 1024).spawn(move || {
                let _ = child.wait();
            });
            true
        }
        Err(_) => false,
    }
}

/// The socket of the process called `name`, made anew.
pub fn bind(name: &str) -> Option<UnixDatagram> {
    let path = crate::paths::socket(name);
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::remove_file(&path);
    UnixDatagram::bind(&path).map_err(|e| eprintln!("{name}: {}: {e}", path.display())).ok()
}

/// Ends a child: asked first, then made to after 5 seconds.
pub fn end(child: &mut Child) {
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
