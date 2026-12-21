//! A shell on a pseudo-terminal.
//!
//! LiteAura's sessions lived in its server, behind HTTP and SSE, on
//! portable-pty. Here the program that draws the terminal owns the PTY: the
//! master end is non-blocking and polled in the window's own loop (or the MCP
//! server's), so no thread waits on it and an idle shell costs nothing.
//! Opening it takes a few libc calls, so no PTY crate is needed.

use std::ffi::{CStr, OsString};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// What to start.
#[derive(Clone, Debug)]
pub struct Spawn {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// Variables to set on top of the inherited environment.
    pub env: Vec<(OsString, OsString)>,
    /// Variables to remove from it.
    pub env_remove: Vec<OsString>,
    pub cwd: Option<PathBuf>,
    pub cols: u16,
    pub rows: u16,
}

impl Spawn {
    /// The user's shell, set up as a terminal's shell is.
    pub fn shell(cols: u16, rows: u16) -> Spawn {
        let program = shell_path();
        Spawn {
            program,
            args: Vec::new(),
            env: vec![
                ("TERM".into(), "xterm-256color".into()),
                ("COLORTERM".into(), "truecolor".into()),
                ("TERM_PROGRAM".into(), "lite-terminal".into()),
                ("TERM_PROGRAM_VERSION".into(), env!("CARGO_PKG_VERSION").into()),
            ],
            env_remove: Vec::new(),
            cwd: None,
            cols,
            rows,
        }
    }
}

/// The user's login shell: `$SHELL` when it exists, else the passwd entry,
/// else `/bin/sh`.
pub fn shell_path() -> PathBuf {
    if let Some(s) = std::env::var_os("SHELL").map(PathBuf::from).filter(|p| p.is_file()) {
        return s;
    }
    // SAFETY: getpwuid returns a pointer to static storage or null.
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_shell.is_null() {
            let s = CStr::from_ptr((*pw).pw_shell).to_string_lossy().into_owned();
            if std::path::Path::new(&s).is_file() {
                return s.into();
            }
        }
    }
    "/bin/sh".into()
}

pub struct Pty {
    master: OwnedFd,
    child: Child,
    exit: Option<i32>,
}

fn check(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(r)
    }
}

fn winsize(cols: u16, rows: u16) -> libc::winsize {
    libc::winsize { ws_row: rows.max(1), ws_col: cols.max(1), ws_xpixel: 0, ws_ypixel: 0 }
}

impl Pty {
    pub fn spawn(s: &Spawn) -> io::Result<Pty> {
        // SAFETY: plain libc calls on descriptors this function owns.
        let (master, slave) = unsafe {
            let m = check(libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC))?;
            let master = OwnedFd::from_raw_fd(m);
            check(libc::grantpt(m))?;
            check(libc::unlockpt(m))?;
            let mut name = [0 as libc::c_char; 128];
            let r = libc::ptsname_r(m, name.as_mut_ptr(), name.len());
            if r != 0 {
                return Err(io::Error::from_raw_os_error(r));
            }
            let sl = check(libc::open(name.as_ptr(), libc::O_RDWR | libc::O_NOCTTY | libc::O_CLOEXEC))?;
            let slave = OwnedFd::from_raw_fd(sl);
            // UTF-8 input: in cooked mode Backspace erases a whole character.
            let mut tio: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(sl, &mut tio) == 0 {
                tio.c_iflag |= libc::IUTF8;
                libc::tcsetattr(sl, libc::TCSANOW, &tio);
            }
            let ws = winsize(s.cols, s.rows);
            libc::ioctl(m, libc::TIOCSWINSZ, &ws);
            (master, slave)
        };
        let mut cmd = Command::new(&s.program);
        cmd.args(&s.args);
        for k in &s.env_remove {
            cmd.env_remove(k);
        }
        for (k, v) in &s.env {
            cmd.env(k, v);
        }
        if let Some(dir) = s.cwd.as_ref().filter(|d| d.is_dir()) {
            cmd.current_dir(dir);
        }
        cmd.stdin(Stdio::from(slave.try_clone()?));
        cmd.stdout(Stdio::from(slave.try_clone()?));
        cmd.stderr(Stdio::from(slave));
        // SAFETY: only async-signal-safe calls between fork and exec.
        unsafe {
            cmd.pre_exec(|| {
                if libc::setsid() < 0 {
                    return Err(io::Error::last_os_error());
                }
                if libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(io::Error::last_os_error());
                }
                // Signals the window ignores are the shell's to handle.
                for sig in [libc::SIGPIPE, libc::SIGCHLD, libc::SIGINT, libc::SIGQUIT, libc::SIGTERM, libc::SIGHUP] {
                    libc::signal(sig, libc::SIG_DFL);
                }
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        // SAFETY: fcntl on our own descriptor.
        unsafe {
            let fd = master.as_raw_fd();
            let fl = libc::fcntl(fd, libc::F_GETFL);
            libc::fcntl(fd, libc::F_SETFL, fl | libc::O_NONBLOCK);
        }
        Ok(Pty { master, child, exit: None })
    }

    /// The master end, to poll.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.master.as_fd()
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Reads what the program wrote: `Ok(0)` when nothing is waiting, an error
    /// (EIO) once the program and everything it started have closed the
    /// terminal.
    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        // SAFETY: reading into a buffer we own.
        let n = unsafe { libc::read(self.master.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted {
                return Ok(0);
            }
            return Err(e);
        }
        if n == 0 {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
        }
        Ok(n as usize)
    }

    /// Writes as much of `data` as the terminal takes now; returns how much.
    pub fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // SAFETY: writing from a buffer we own.
        let n = unsafe { libc::write(self.master.as_raw_fd(), data.as_ptr().cast(), data.len()) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::WouldBlock || e.kind() == io::ErrorKind::Interrupted {
                return Ok(0);
            }
            return Err(e);
        }
        Ok(n as usize)
    }

    /// Writes all of `data`, waiting for room when the terminal is full.
    pub fn write_all(&mut self, mut data: &[u8]) -> io::Result<()> {
        while !data.is_empty() {
            let n = self.write(data)?;
            if n == 0 {
                let mut p = libc::pollfd { fd: self.master.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
                // SAFETY: one pollfd we own.
                unsafe { libc::poll(&mut p, 1, 1000) };
            }
            data = &data[n..];
        }
        Ok(())
    }

    /// Tells the program the terminal's new size (it gets SIGWINCH).
    pub fn resize(&self, cols: u16, rows: u16) {
        let ws = winsize(cols, rows);
        // SAFETY: TIOCSWINSZ with a winsize we own.
        unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &ws) };
    }

    /// The process group in the foreground: the shell itself while it waits
    /// at its prompt, a command while one runs.
    pub fn foreground(&self) -> Option<u32> {
        // SAFETY: tcgetpgrp on our descriptor.
        let g = unsafe { libc::tcgetpgrp(self.master.as_raw_fd()) };
        (g > 0).then_some(g as u32)
    }

    /// Whether a command (not the shell) has the terminal now.
    pub fn busy(&self) -> bool {
        self.foreground().is_some_and(|g| g != self.pid())
    }

    /// The name of the foreground program (`vim`, `htop`), from /proc.
    pub fn foreground_name(&self) -> Option<String> {
        let g = self.foreground()?;
        let s = std::fs::read_to_string(format!("/proc/{g}/comm")).ok()?;
        Some(s.trim().to_string()).filter(|s| !s.is_empty())
    }

    /// The shell's working directory, from /proc.
    pub fn cwd(&self) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{}/cwd", self.pid())).ok()
    }

    /// The exit status once the shell has ended (reaped here).
    pub fn try_exit(&mut self) -> Option<i32> {
        if self.exit.is_none() {
            if let Ok(Some(st)) = self.child.try_wait() {
                self.exit = Some(st.code().unwrap_or(-1));
            }
        }
        self.exit
    }

    /// Ends the shell: SIGHUP to its session, as closing a terminal does.
    pub fn hangup(&mut self) {
        if self.try_exit().is_some() {
            return;
        }
        let pid = self.pid() as libc::pid_t;
        // SAFETY: signals to the child's process group and the child.
        unsafe {
            libc::kill(-pid, libc::SIGHUP);
            libc::kill(pid, libc::SIGHUP);
        }
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.hangup();
        // Reap it if it went at once; otherwise init does when we exit.
        let _ = self.try_exit();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn read_until(p: &mut Pty, want: &str, secs: u64) -> String {
        let mut out = Vec::new();
        let end = Instant::now() + Duration::from_secs(secs);
        let mut buf = [0u8; 4096];
        while Instant::now() < end {
            let mut pfd = libc::pollfd { fd: p.fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
            unsafe { libc::poll(&mut pfd, 1, 100) };
            match p.read(&mut buf) {
                Ok(n) => out.extend_from_slice(&buf[..n]),
                Err(_) => break,
            }
            if String::from_utf8_lossy(&out).contains(want) {
                break;
            }
        }
        String::from_utf8_lossy(&out).into_owned()
    }

    #[test]
    fn runs_a_program_on_a_terminal() {
        let mut s = Spawn::shell(40, 10);
        s.program = "/bin/sh".into();
        s.args = vec!["-c".into(), "stty size; echo \"$TERM\"; tty -s && echo tty-ok".into()];
        let mut p = Pty::spawn(&s).expect("spawn");
        let out = read_until(&mut p, "tty-ok", 5);
        assert!(out.contains("10 40"), "{out:?}");
        assert!(out.contains("xterm-256color"), "{out:?}");
        assert!(out.contains("tty-ok"), "{out:?}");
    }

    #[test]
    fn resizes_and_echoes_input() {
        let mut s = Spawn::shell(80, 24);
        s.program = "/bin/sh".into();
        s.args = vec!["-c".into(), "read x; stty size; echo got-$x".into()];
        let mut p = Pty::spawn(&s).expect("spawn");
        p.resize(100, 30);
        p.write_all(b"hi\n").unwrap();
        let out = read_until(&mut p, "got-hi", 5);
        assert!(out.contains("30 100"), "{out:?}");
        assert!(out.contains("got-hi"), "{out:?}");
    }
}
