//! lite-polkit-agent: the session's polkit authentication agent.
//!
//! When an app asks for something only an administrator may do (installing
//! software through PackageKit or apk-polkit-rs, adding a repository), polkit
//! asks the session's agent to check who is at the keyboard. Lite starts this
//! one with the session (`session/sway-config`). It registers on the system
//! bus and sleeps; each request opens a small window (`--dialog`) that asks
//! the password and hands it to polkit's own helper, never logging or keeping
//! it. See `agent.rs` (D-Bus), `dialog.rs` (the window), `helper.rs` (the PAM
//! conversation) and docs/store.md.
//!
//! ```sh
//! lite-polkit-agent            # started by the session: runs --agent, restarts it if it dies
//! lite-polkit-agent --agent    # the agent itself
//! lite-polkit-agent --dialog   # the window, started by the agent (request on stdin)
//! ```

mod agent;
mod dialog;
mod helper;
mod users;

use serde::{Deserialize, Serialize};

pub const APP: &str = "lite-polkit-agent";

/// A request as the agent hands it to the dialog (JSON on its stdin).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub action: String,
    /// polkit's message, already in the session's language.
    pub message: String,
    pub icon: String,
    pub cookie: String,
    /// The program that asks, when polkit says (pkexec).
    #[serde(default)]
    pub program: String,
    pub users: Vec<UserRec>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct UserRec {
    pub uid: u32,
    pub name: String,
    pub display: String,
}

impl From<users::User> for UserRec {
    fn from(u: users::User) -> UserRec {
        UserRec { uid: u.uid, name: u.name, display: u.display }
    }
}

fn main() {
    let code = match std::env::args().nth(1).as_deref() {
        Some("--dialog") => dialog::run(),
        Some("--help" | "-h") => {
            println!("usage: lite-polkit-agent [--agent|--dialog]");
            0
        }
        Some("--agent") => {
            if !helper::available() {
                eprintln!("{APP}: polkit-agent-helper-1 not found; password prompts will fail (install polkit)");
            }
            agent::run()
        }
        _ => supervise(),
    };
    std::process::exit(code);
}

/// The session starts this: it runs the agent (`--agent`) and starts it
/// again when it dies (a crash, the system bus restarting), waiting 2 s,
/// then longer after quick repeated failures, up to a minute. An agent that
/// ends with status 0 had nothing to do (no polkit, another agent already
/// registered): then this ends too. When the session's compositor goes away
/// (its Wayland socket hangs up) both end, so no agent outlives its session.
/// The supervisor sleeps in `poll` and costs nothing while the agent runs.
fn supervise() -> i32 {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};
    let exe = std::env::current_exe().unwrap_or_else(|_| APP.into());
    // A plain connection to the compositor, never spoken on: it hangs up
    // when the compositor exits.
    let wayland = std::env::var_os("WAYLAND_DISPLAY").and_then(|d| {
        let p = std::path::PathBuf::from(&d);
        let p = if p.is_absolute() { p } else { std::path::PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(p) };
        std::os::unix::net::UnixStream::connect(p).ok()
    });
    let mut pause = Duration::from_secs(2);
    loop {
        let started = Instant::now();
        let mut cmd = std::process::Command::new(&exe);
        cmd.arg("--agent");
        // SAFETY: prctl is async-signal-safe; the agent ends with this process.
        unsafe {
            cmd.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
                Ok(())
            });
        }
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                eprintln!("{APP}: cannot start the agent: {e}");
                return 1;
            }
        };
        // SAFETY: pidfd_open on our own child; the fd is closed below.
        let pidfd = unsafe { libc::syscall(libc::SYS_pidfd_open, child.id() as libc::c_int, 0) } as libc::c_int;
        let status = loop {
            let mut fds = [
                libc::pollfd { fd: pidfd, events: libc::POLLIN, revents: 0 },
                libc::pollfd { fd: wayland.as_ref().map_or(-1, |w| w.as_raw_fd()), events: 0, revents: 0 },
            ];
            // Without pidfd (Linux older than 5.3) look at the child every 5 s.
            let timeout = if pidfd >= 0 { -1 } else { 5000 };
            // SAFETY: two valid pollfd entries (negative fds are ignored).
            unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
            if fds[1].revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                let _ = child.kill();
                let _ = child.wait();
                lite_store_core::agent::unmark(Some(child.id()));
                return 0;
            }
            if let Ok(Some(s)) = child.try_wait() {
                break s;
            }
        };
        if pidfd >= 0 {
            // SAFETY: our fd.
            unsafe { libc::close(pidfd) };
        }
        lite_store_core::agent::unmark(Some(child.id()));
        if status.success() {
            return 0;
        }
        // Ran for a while: a new failure starts the backoff over.
        if started.elapsed() > Duration::from_secs(300) {
            pause = Duration::from_secs(2);
        }
        eprintln!("{APP}: the agent ended ({status}); starting it again in {} s", pause.as_secs());
        std::thread::sleep(pause);
        pause = (pause * 2).min(Duration::from_secs(60));
    }
}
