//! lite-lock: the session's lock screen.
//!
//! ```sh
//! lite-lock            # locks now; returns once the session is locked (0) or could not be (1)
//! lite-lock --daemon   # started with the session: locks when idle and before sleep, turns the screens off
//! lite-lock --check    # reads a password on stdin: 0 when it is this user's
//! lite-lock --status   # 0 while the session is locked
//! ```
//!
//! `lite-lock` starts a supervisor ([`supervise`]) and that starts the screen
//! (`--screen`, screen.rs), which locks through `ext-session-lock-v1`. The
//! compositor keeps the session locked when the screen dies; the supervisor then
//! starts a new one, which takes the abandoned lock over. Only a right password
//! ends the lock. docs/lock.md has the whole story and the way back in.

mod auth;
mod daemon;
mod screen;

use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use lite_core::bus;
use lite_ui::i18n;

pub const APP: &str = bus::LOCK;

/// How the screen process ends. Any other status is a crash.
pub mod end {
    pub const UNLOCKED: i32 = 0;
    /// Another program holds the lock, or the compositor has none.
    pub const REFUSED: i32 = 4;
    /// The compositor went away.
    pub const GONE: i32 = 5;
}

fn dir() -> PathBuf {
    let d = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_else(|| "/tmp".into())).join("lite");
    let _ = std::fs::create_dir_all(&d);
    d
}

fn wayland_socket() -> Option<PathBuf> {
    let d = PathBuf::from(std::env::var_os("WAYLAND_DISPLAY")?);
    Some(if d.is_absolute() { d } else { PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR")?).join(d) })
}

/// Finds the session from another terminal (the way back in): the runtime folder
/// and the compositor's socket, when the environment does not name them.
fn find_session() {
    if std::env::var_os("XDG_RUNTIME_DIR").is_none() {
        // SAFETY: getuid never fails.
        let uid = unsafe { libc::getuid() };
        // `lite-session` adds letters when another user took the plain name.
        let more = std::fs::read_dir("/tmp").into_iter().flatten().flatten().filter_map(|e| e.path().into_os_string().into_string().ok()).filter(|p| p.starts_with(&format!("/tmp/xdg-{uid}-")));
        if let Some(d) = [format!("/run/user/{uid}"), format!("/tmp/xdg-{uid}")].into_iter().chain(more).find(|d| Path::new(d).symlink_metadata().is_ok_and(|m| m.is_dir() && m.uid() == uid)) {
            std::env::set_var("XDG_RUNTIME_DIR", d);
        }
    }
    let Some(run) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) else { return };
    let names = |prefix: &str| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(&run).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.starts_with(prefix) && !n.ends_with(".lock")).collect();
        v.sort();
        v
    };
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        if let Some(n) = names("wayland-").into_iter().find(|n| UnixStream::connect(run.join(n)).is_ok()) {
            std::env::set_var("WAYLAND_DISPLAY", n);
        }
    }
    if std::env::var_os("SWAYSOCK").is_none() {
        if let Some(n) = names("sway-ipc.").into_iter().find(|n| UnixStream::connect(run.join(n)).is_ok()) {
            std::env::set_var("SWAYSOCK", run.join(n));
        }
    }
}

/// Names this run of the compositor: a mark left by an earlier one says nothing.
fn session_mark() -> String {
    wayland_socket().and_then(|p| p.metadata().ok()).map(|m| format!("{} {}", m.ino(), m.ctime_nsec() ^ m.ctime())).unwrap_or_default()
}

fn mark_path() -> PathBuf {
    dir().join("locked")
}

/// Whether this session is locked by lite-lock (also while its screen restarts).
pub fn is_locked() -> bool {
    let m = session_mark();
    !m.is_empty() && std::fs::read_to_string(mark_path()).is_ok_and(|t| t == m)
}

/// The supervisor's file lock, held as long as it lives.
fn hold() -> Option<std::fs::File> {
    let f = std::fs::File::options().create(true).truncate(false).write(true).open(dir().join("lock.pid")).ok()?;
    // SAFETY: our own descriptor.
    (unsafe { libc::flock(f.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0).then_some(f)
}

/// Whether the session was left locked with nobody to unlock it.
pub fn abandoned() -> bool {
    is_locked() && hold().is_some()
}

fn exe() -> PathBuf {
    std::env::current_exe().ok().filter(|p| p.exists()).unwrap_or_else(|| APP.into())
}

/// Locks: starts the supervisor in a session of its own and waits for its word.
/// True once the session is locked.
pub fn lock_now() -> bool {
    let mut cmd = Command::new(exe());
    cmd.arg("--supervise").stdin(Stdio::null()).stdout(Stdio::piped());
    // SAFETY: setsid is async-signal-safe. The screen must not end with the
    // terminal, key binding or menu it was started from.
    unsafe {
        cmd.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let Ok(mut child) = cmd.spawn() else { return false };
    let Some(mut out) = child.stdout.take() else { return false };
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    let mut b = [0u8; 16];
    matches!(out.read(&mut b), Ok(n) if b[..n].starts_with(b"locked"))
}

fn say_locked() {
    let mut o = std::io::stdout();
    let _ = o.write_all(b"locked\n").and_then(|_| o.flush());
    // The one who asked may go on: nothing more is said.
    // SAFETY: descriptor 1 is replaced by /dev/null.
    unsafe {
        let null = libc::open(c"/dev/null".as_ptr(), libc::O_WRONLY);
        if null >= 0 {
            libc::dup2(null, 1);
            libc::close(null);
        }
    }
}

/// Keeps a lock screen up until a right password (or until the compositor is gone).
/// A screen that dies is started again at once, then with a pause; from the third
/// time without the user's theme and the extras (`--plain`), and from the sixth
/// swaylock takes the lock when it is installed.
fn supervise() -> i32 {
    let _held = match hold() {
        Some(f) => f,
        None => {
            // Someone is at it already: wait for the session to be locked.
            let until = Instant::now() + Duration::from_secs(10);
            while Instant::now() < until {
                if is_locked() {
                    say_locked();
                    return 0;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            return 1;
        }
    };
    // A session that is locked already gets its screen back whatever is broken.
    let ready = match auth::me() {
        _ if is_locked() => Ok(()),
        // The screen would lock and then end at its first word.
        _ if !lite_ui::Text::usable() => Err("there is no font to draw the lock screen with".into()),
        Some(me) => auth::ready(&me.name),
        None => Err("this user has no account".into()),
    };
    if let Err(why) = ready {
        eprintln!("{APP}: not locking, for it could not be opened again: {why}");
        i18n::load(APP, include_str!("../i18n/en.json"));
        let n = serde_json::json!({ "app": APP, "title": i18n::t("lite.lock.cannot"), "body": i18n::t("lite.lock.cannot.body"), "icon": "ui/lock", "urgency": "critical", "key": "cannot-lock" });
        bus::send(bus::NOTIFICATIONS, &format!("notify {n}"));
        return 1;
    }
    let mut was_locked = is_locked();
    let mut crashes = 0u32;
    let done = |code: i32| {
        let _ = std::fs::remove_file(mark_path());
        bus::send(APP, "unlocked");
        bus::send(bus::TOUCHBAR, "unlocked");
        code
    };
    loop {
        let started = Instant::now();
        let mut cmd = Command::new(exe());
        cmd.arg("--screen");
        if crashes >= 3 {
            cmd.arg("--plain");
        }
        let status = cmd.stdin(Stdio::null()).stdout(Stdio::piped()).spawn().and_then(|mut c| {
            let out = c.stdout.take();
            let mut line = String::new();
            if let Some(o) = out {
                let mut r = BufReader::new(o);
                while r.read_line(&mut line).is_ok_and(|n| n > 0) {
                    if line.trim() == "locked" {
                        if let Err(e) = std::fs::write(mark_path(), session_mark()) {
                            eprintln!("{APP}: {e}");
                        }
                        was_locked = true;
                        say_locked();
                        bus::send(APP, "locked");
                        bus::send(bus::TOUCHBAR, "locked");
                    }
                    line.clear();
                }
            }
            c.wait()
        });
        match status.as_ref().ok().and_then(std::process::ExitStatus::code) {
            Some(end::UNLOCKED) => return done(0),
            Some(end::REFUSED) if !was_locked => return 1,
            _ => {}
        }
        // The compositor itself is gone: nothing is left to lock.
        if wayland_socket().is_none_or(|p| UnixStream::connect(p).is_err()) {
            return done(1);
        }
        if started.elapsed() > Duration::from_secs(60) {
            crashes = 0;
        }
        crashes += 1;
        eprintln!("{APP}: the lock screen ended ({status:?}); starting it again");
        if !was_locked && crashes >= 4 {
            return 1;
        }
        if crashes >= 6 {
            if let Ok(s) = Command::new("swaylock").args(["-c", "141a2a"]).stdin(Stdio::null()).stdout(Stdio::null()).status() {
                if s.success() {
                    return done(0);
                }
            }
        }
        std::thread::sleep(Duration::from_millis(if crashes < 3 { 50 } else { 1500 }));
    }
}

/// `--check`: the password on stdin, one line. For the packages' tests, and to know
/// before trusting the lock that this machine can check one.
fn check() -> i32 {
    let mut pw = String::new();
    if std::io::stdin().read_line(&mut pw).is_err() {
        return 2;
    }
    let Some(me) = auth::me() else {
        eprintln!("{APP}: no account for this user");
        return 2;
    };
    match auth::check(&me.name, auth::Secret::new(pw.trim_end_matches('\n'))) {
        auth::Verdict::Right => 0,
        auth::Verdict::Wrong => 1,
        auth::Verdict::Failed => {
            eprintln!("{APP}: no program could check the password (unix_chkpwd, su)");
            2
        }
    }
}

fn main() {
    find_session();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.first().map(String::as_str) {
        None => {
            if lock_now() {
                0
            } else {
                1
            }
        }
        Some("--daemon") => daemon::run(),
        Some("--idle") => daemon::watch(),
        Some("--supervise") => supervise(),
        Some("--screen") => screen::run(args.iter().any(|a| a == "--plain")),
        Some("--check") => check(),
        Some("--status") => {
            if is_locked() {
                0
            } else {
                1
            }
        }
        _ => {
            eprintln!("usage: {APP} [--daemon|--check|--status]");
            2
        }
    };
    std::process::exit(code);
}
