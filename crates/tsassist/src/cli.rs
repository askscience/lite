//! Running the `tailscale` CLI: one-shot commands with a hard timeout, and
//! long ones (`up`, `funnel`) whose output is watched line by line for the
//! URL the user must open.

use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::types::{Problem, ProblemCode};

/// A `tailscale` CLI bound to one daemon socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cli {
    pub program: PathBuf,
    /// Passed as `--socket`; `None` uses the CLI's built-in default.
    pub socket: Option<PathBuf>,
}

impl Cli {
    /// Full argument list: the socket flag first, then `rest`.
    pub fn args(&self, rest: &[&str]) -> Vec<OsString> {
        let mut out: Vec<OsString> = Vec::with_capacity(rest.len() + 1);
        if let Some(socket) = &self.socket {
            let mut flag = OsString::from("--socket=");
            flag.push(socket.as_os_str());
            out.push(flag);
        }
        out.extend(rest.iter().map(OsString::from));
        out
    }

    /// A ready `Command` (stdin closed), for callers with their own runner.
    pub fn command(&self, rest: &[&str]) -> Command {
        let mut cmd = Command::new(&self.program);
        cmd.args(self.args(rest)).stdin(Stdio::null());
        cmd
    }

    /// Run to completion within `timeout`; stdout+stderr on success.
    pub fn run(&self, rest: &[&str], timeout: Duration) -> Result<String, Problem> {
        let never = AtomicBool::new(false);
        self.watch(rest, timeout, &never, |_| {})
    }

    /// Run, calling `on_line` for every output line as it appears; stop early
    /// when `cancel` is set (the child is killed). Returns the whole output.
    pub fn watch(
        &self,
        rest: &[&str],
        timeout: Duration,
        cancel: &AtomicBool,
        mut on_line: impl FnMut(&str),
    ) -> Result<String, Problem> {
        let mut child = self
            .command(rest)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Problem::new(ProblemCode::Command, format!("{}: {e}", self.program.display())))?;
        let (tx, rx) = mpsc::channel::<String>();
        let readers = [
            child.stdout.take().map(|s| pump(s, tx.clone())),
            child.stderr.take().map(|s| pump(s, tx.clone())),
        ];
        drop(tx);

        let deadline = Instant::now() + timeout;
        let mut output = String::new();
        let mut take = |line: String, output: &mut String| {
            on_line(&line);
            output.push_str(&line);
            output.push('\n');
        };
        let status = loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(line) => {
                    take(line, &mut output);
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {}
            }
            if cancel.load(Ordering::Relaxed) {
                kill(&mut child);
                return Err(Problem::new(ProblemCode::Command, "cancelled"));
            }
            if Instant::now() >= deadline {
                kill(&mut child);
                return Err(Problem::new(ProblemCode::Timeout, output.trim().to_string()));
            }
            match child.try_wait() {
                Ok(Some(status)) => break status,
                Ok(None) => {}
                Err(e) => return Err(Problem::new(ProblemCode::Command, e.to_string())),
            }
        };
        for reader in readers.into_iter().flatten() {
            let _ = reader.join();
        }
        while let Ok(line) = rx.try_recv() {
            take(line, &mut output);
        }
        let output = output.trim().to_string();
        if status.success() {
            Ok(output)
        } else {
            Err(classify(output))
        }
    }

    /// `tailscale version` (first line), or `None` when it does not run.
    pub fn version(&self) -> Option<String> {
        let out = Command::new(&self.program)
            .arg("version")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
    }
}

fn pump(stream: impl Read + Send + 'static, tx: mpsc::Sender<String>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            if tx.send(line).is_err() {
                break;
            }
        }
    })
}

fn kill(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

/// A failed command's problem: access denials are told apart because the UI
/// answers them with the operator step, not with the raw text.
pub fn classify(output: String) -> Problem {
    let lower = output.to_ascii_lowercase();
    if lower.contains("access denied") || lower.contains("--operator")
        || (lower.contains("permission denied") && lower.contains("tailscaled.sock")) {
        Problem::new(ProblemCode::AccessDenied, output)
    } else {
        Problem::new(ProblemCode::Command, output)
    }
}

/// Every `https://` URL in `text`, punctuation trimmed.
pub fn urls(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|t| t.trim_matches(|c: char| matches!(c, '(' | ')' | ',' | '.' | '"' | '\'' | '<' | '>' | '|' | '…')))
        .filter(|t| t.len() > "https://".len() && t.starts_with("https://"))
        .map(str::to_string)
        .collect()
}

/// A URL the user has to open (sign-in, approval, enabling a feature): any
/// `https://` link that is not one of the tailnet's own `*.ts.net` names or a
/// generic documentation link.
pub fn action_url(line: &str) -> Option<String> {
    urls(line).into_iter().find(|u| {
        let host = u["https://".len()..]
            .split(['/', ':', '?'])
            .next()
            .unwrap_or("");
        !host.ends_with(".ts.net") && host != "tailscale.com" && host != "www.tailscale.com"
    })
}

/// First executable named `name` on `PATH`, then in the sbin directories a
/// desktop user's `PATH` often lacks (`tailscaled` lives in /usr/sbin).
pub fn find_program(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    for extra in ["/usr/local/sbin", "/usr/sbin", "/sbin", "/usr/local/bin", "/usr/bin", "/bin"] {
        let extra = PathBuf::from(extra);
        if !dirs.contains(&extra) {
            dirs.push(extra);
        }
    }
    dirs.into_iter()
        .map(|d| d.join(name))
        .find(|p| is_executable(p))
}

pub fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_flag_comes_first() {
        let cli = Cli { program: "tailscale".into(), socket: Some("/tmp/x.sock".into()) };
        assert_eq!(cli.args(&["status", "--json"]), vec![
            OsString::from("--socket=/tmp/x.sock"),
            OsString::from("status"),
            OsString::from("--json"),
        ]);
        let plain = Cli { program: "tailscale".into(), socket: None };
        assert_eq!(plain.args(&["up"]), vec![OsString::from("up")]);
    }

    #[test]
    fn finds_action_urls() {
        let up = "\nTo authenticate, visit:\n\n\thttps://login.tailscale.com/a/1a2b3c\n";
        assert_eq!(action_url(up).as_deref(), Some("https://login.tailscale.com/a/1a2b3c"));
        let enable = "Funnel is not enabled on your tailnet.\n         https://login.tailscale.com/f/funnel?node=nABC\n";
        assert_eq!(action_url(enable).as_deref(), Some("https://login.tailscale.com/f/funnel?node=nABC"));
        let done = "Available on the internet:\n\nhttps://box.tail1.ts.net/\n|-- proxy http://127.0.0.1:8080";
        assert_eq!(action_url(done), None);
        assert_eq!(action_url("See https://tailscale.com/s/https."), None);
    }

    #[test]
    fn classifies_access_denied() {
        let p = classify("Access denied: prefs write access denied\n\nUse 'sudo tailscale up' or 'tailscale up --operator=$USER'".into());
        assert_eq!(p.code, ProblemCode::AccessDenied);
        assert_eq!(classify("boom".into()).code, ProblemCode::Command);
    }

    #[test]
    fn run_times_out_and_cancels() {
        let sh = Cli { program: "/bin/sh".into(), socket: None };
        let out = sh.run(&["-c", "echo hi; echo err >&2"], Duration::from_secs(5)).unwrap();
        assert!(out.contains("hi") && out.contains("err"));
        let slow = sh.run(&["-c", "sleep 5"], Duration::from_millis(300));
        assert_eq!(slow.unwrap_err().code, ProblemCode::Timeout);
        let fail = sh.run(&["-c", "echo nope; exit 3"], Duration::from_secs(5));
        assert_eq!(fail.unwrap_err().detail, "nope");
        let cancel = AtomicBool::new(true);
        let r = sh.watch(&["-c", "sleep 5"], Duration::from_secs(10), &cancel, |_| {});
        assert_eq!(r.unwrap_err().detail, "cancelled");
        let mut seen = Vec::new();
        let never = AtomicBool::new(false);
        sh.watch(&["-c", "echo a; echo b"], Duration::from_secs(5), &never, |l| seen.push(l.to_string())).unwrap();
        assert_eq!(seen, vec!["a", "b"]);
    }
}
