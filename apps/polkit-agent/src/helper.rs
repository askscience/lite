//! The PAM conversation through polkit's helper.
//!
//! polkit checks passwords in its own small program, `polkit-agent-helper-1`,
//! never in the agent: the agent hands it the user name and the request's
//! cookie, relays PAM's prompts to the user and the answers back, and the
//! helper tells polkitd the outcome itself. Two ways to reach it:
//!
//! - `/run/polkit/agent-helper.socket` (polkit 127 and later, socket
//!   activated, no setuid bit): the user name and the cookie are written on
//!   the socket, one per line;
//! - the setuid program (`/usr/lib/polkit-1/`, `/usr/libexec/`, ...): the
//!   user name as its argument, the cookie on its standard input.
//!
//! Then the helper writes lines, escaped as `g_strescape` does:
//! `PAM_PROMPT_ECHO_OFF <prompt>`, `PAM_PROMPT_ECHO_ON <prompt>`,
//! `PAM_ERROR_MSG <text>`, `PAM_TEXT_INFO <text>`, and finally `SUCCESS` or
//! `FAILURE`. Each answer is one line on its input. Answers (passwords) are
//! never logged or kept: the buffer is overwritten once written.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};

pub const SOCKET: &str = "/run/polkit/agent-helper.socket";

/// Where distributions put the setuid helper.
const PATHS: [&str; 7] = [
    "/usr/lib/polkit-1/polkit-agent-helper-1",
    "/usr/libexec/polkit-agent-helper-1",
    "/usr/libexec/polkit-1/polkit-agent-helper-1",
    "/usr/lib/policykit-1/polkit-agent-helper-1",
    "/usr/lib/polkit/polkit-agent-helper-1",
    "/usr/lib64/polkit-1/polkit-agent-helper-1",
    "/lib/polkit-1/polkit-agent-helper-1",
];

/// One line from the helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Line {
    /// A question; `echo` when the answer may show (a user name, a code).
    Prompt { text: String, echo: bool },
    Error(String),
    Info(String),
    Success,
    Failure,
}

/// `g_strcompress`: `\n`, `\t`, `\\`, `\"`, octal `\NNN` (non-ASCII bytes).
pub fn compress(s: &str) -> String {
    let b = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'\\' || i + 1 >= b.len() {
            out.push(b[i]);
            i += 1;
            continue;
        }
        i += 1;
        let c = b[i];
        match c {
            b'0'..=b'7' => {
                let mut v: u32 = 0;
                let mut n = 0;
                while n < 3 && i < b.len() && (b'0'..=b'7').contains(&b[i]) {
                    v = v * 8 + (b[i] - b'0') as u32;
                    i += 1;
                    n += 1;
                }
                out.push(v as u8);
                continue;
            }
            b'b' => out.push(8),
            b'f' => out.push(12),
            b'n' => out.push(b'\n'),
            b'r' => out.push(b'\r'),
            b't' => out.push(b'\t'),
            b'v' => out.push(11),
            other => out.push(other),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A line of the helper, its terminator removed.
pub fn parse(raw: &str) -> Line {
    let s = compress(raw.trim_end_matches('\n'));
    let rest = |p: &str| s.strip_prefix(p).map(|r| r.trim().to_string());
    if let Some(t) = rest("PAM_PROMPT_ECHO_OFF") {
        Line::Prompt { text: t, echo: false }
    } else if let Some(t) = rest("PAM_PROMPT_ECHO_ON") {
        Line::Prompt { text: t, echo: true }
    } else if let Some(t) = rest("PAM_ERROR_MSG") {
        Line::Error(t)
    } else if let Some(t) = rest("PAM_TEXT_INFO") {
        Line::Info(t)
    } else if s.starts_with("SUCCESS") {
        Line::Success
    } else {
        // FAILURE, or anything unknown (polkit fails the session too).
        Line::Failure
    }
}

/// The setuid helper: `LITE_POLKIT_HELPER` (tests), else the first known
/// path that exists.
pub fn program() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("LITE_POLKIT_HELPER").filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(p));
    }
    PATHS.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// Whether polkit's helper can be reached at all.
pub fn available() -> bool {
    (std::env::var_os("LITE_POLKIT_HELPER").is_none() && std::path::Path::new(SOCKET).exists()) || program().is_some()
}

/// A running conversation.
pub struct Session {
    input: Box<dyn Write + Send>,
    child: Option<Child>,
    pub lines: Receiver<Line>,
    /// Readable when a line came (for the UI loop's poll).
    pub wake: UnixStream,
}

impl Session {
    /// Starts the helper for `user` with the request's `cookie`: the socket
    /// when polkit offers one, else the setuid program.
    pub fn start(user: &str, cookie: &str) -> std::io::Result<Session> {
        let use_socket = std::env::var_os("LITE_POLKIT_HELPER").is_none() && std::path::Path::new(SOCKET).exists();
        if use_socket {
            if let Ok(s) = UnixStream::connect(SOCKET) {
                return Session::over(s, user, cookie);
            }
        }
        let prog = program().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "polkit-agent-helper-1 not found"))?;
        Session::spawn(&prog, user, cookie)
    }

    /// Through polkit's helper socket.
    pub fn over(s: UnixStream, user: &str, cookie: &str) -> std::io::Result<Session> {
        let mut w = s.try_clone()?;
        w.write_all(format!("{user}\n").as_bytes())?;
        Session::begin(Box::new(w), Box::new(s), None, cookie)
    }

    /// With the helper program `prog`.
    pub fn spawn(prog: &std::path::Path, user: &str, cookie: &str) -> std::io::Result<Session> {
        let mut child = Command::new(prog).arg(user).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let i = child.stdin.take().ok_or_else(|| std::io::Error::other("no stdin"))?;
        let o = child.stdout.take().ok_or_else(|| std::io::Error::other("no stdout"))?;
        Session::begin(Box::new(i), Box::new(o), Some(child), cookie)
    }

    fn begin(mut input: Box<dyn Write + Send>, output: Box<dyn std::io::Read + Send>, child: Option<Child>, cookie: &str) -> std::io::Result<Session> {
        let (wake, wake_tx) = UnixStream::pair()?;
        wake.set_nonblocking(true)?;
        input.write_all(format!("{cookie}\n").as_bytes())?;
        input.flush()?;
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            let mut r = BufReader::new(output);
            let mut wake_tx = wake_tx;
            let mut line = String::new();
            loop {
                line.clear();
                let got = match r.read_line(&mut line) {
                    Ok(0) | Err(_) => Line::Failure,
                    Ok(_) => parse(&line),
                };
                let last = matches!(got, Line::Success | Line::Failure);
                if tx.send(got).is_err() {
                    break;
                }
                let _ = wake_tx.write_all(b"x");
                if last {
                    break;
                }
            }
        });
        Ok(Session { input, child, lines, wake })
    }

    /// Answers the current prompt; the answer's bytes are overwritten after.
    pub fn answer(&mut self, mut text: String) -> std::io::Result<()> {
        // A line break would end the answer early: PAM would see a part.
        let r = if text.contains('\n') {
            Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "line break in the answer"))
        } else {
            text.push('\n');
            self.input.write_all(text.as_bytes()).and_then(|_| self.input.flush())
        };
        // SAFETY: zeroes are valid UTF-8.
        unsafe { text.as_bytes_mut().fill(0) };
        r
    }

    /// Drains the wake socket.
    pub fn drain_wake(&self) {
        use std::io::Read;
        let mut buf = [0u8; 64];
        while matches!((&self.wake).read(&mut buf), Ok(n) if n > 0) {}
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(c) = self.child.as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talks_to_a_helper() {
        let dir = std::env::temp_dir().join(format!("lite-polkit-helper-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let prog = dir.join("helper");
        // polkit-agent-helper-1's protocol; the password is "secret".
        std::fs::write(&prog, "#!/bin/sh\nread -r cookie\n[ \"$1\" = ann ] && [ \"$cookie\" = c1 ] || { echo FAILURE; exit 1; }\necho 'PAM_PROMPT_ECHO_OFF Password: '\nread -r pw\nif [ \"$pw\" = secret ]; then echo SUCCESS; else echo 'PAM_ERROR_MSG Authentication failure'; echo FAILURE; fi\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&prog, std::fs::Permissions::from_mode(0o755)).unwrap();
        let next = |s: &Session| s.lines.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        for (pw, ok) in [("secret", true), ("nope", false)] {
            let mut s = Session::spawn(&prog, "ann", "c1").unwrap();
            assert_eq!(next(&s), Line::Prompt { text: "Password:".into(), echo: false });
            s.answer(pw.to_string()).unwrap();
            if ok {
                assert_eq!(next(&s), Line::Success);
            } else {
                assert_eq!(next(&s), Line::Error("Authentication failure".into()));
                assert_eq!(next(&s), Line::Failure);
            }
        }
        let s = Session::spawn(&prog, "bob", "c1").unwrap();
        assert_eq!(next(&s), Line::Failure);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_lines() {
        assert_eq!(compress(r"a\tb\\c\303\250"), "a\tb\\cè");
        assert_eq!(parse("PAM_PROMPT_ECHO_OFF Password: \n"), Line::Prompt { text: "Password:".into(), echo: false });
        assert_eq!(parse("PAM_PROMPT_ECHO_ON Login:"), Line::Prompt { text: "Login:".into(), echo: true });
        assert_eq!(parse(r"PAM_ERROR_MSG Authentication failure\n"), Line::Error("Authentication failure".into()));
        assert_eq!(parse("PAM_TEXT_INFO Touch the key"), Line::Info("Touch the key".into()));
        assert_eq!(parse("SUCCESS"), Line::Success);
        assert_eq!(parse("FAILURE"), Line::Failure);
        assert_eq!(parse("garbage"), Line::Failure);
    }
}
