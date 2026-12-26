//! HTTPS through the `curl` program, for the chat, which has no TLS of its own.
//! The headers, the key among them, go in a file only the user can read, gone
//! when the request ends: never on a command line.

use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use crate::http::{Call, Response};

struct Gone(PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn headers(c: &Call) -> std::io::Result<Gone> {
    static SEQ: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let path = dir.join(format!("lite-ai-{}-{}.hdr", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
    let gone = Gone(path);
    for (n, v) in &c.headers {
        writeln!(f, "{n}: {v}")?;
    }
    if let Some((mime, _)) = c.body {
        writeln!(f, "Content-Type: {mime}")?;
    }
    // No waiting for a "100 Continue" before a large body.
    writeln!(f, "Expect:")?;
    Ok(gone)
}

/// One request. Redirects are not followed: they could take the key elsewhere.
pub(crate) fn call(c: &Call) -> Result<Response, String> {
    let file = headers(c).map_err(|e| e.to_string())?;
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "--connect-timeout", "20", "--max-time", &c.timeout.as_secs().max(1).to_string(), "--max-filesize", &c.max.to_string()]);
    cmd.args(["-X", c.method, "-w", "%{stderr}\nHTTP %{http_code} %{content_type}\n"]);
    cmd.arg("-H").arg(format!("@{}", file.0.display()));
    if c.body.is_some() {
        cmd.args(["--data-binary", "@-"]);
    }
    cmd.arg("--").arg(c.url);
    cmd.stdin(if c.body.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("curl: {e}"))?;
    let (mut out, mut err) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let max = c.max as u64;
    let result = std::thread::scope(|s| {
        if let (Some((_, body)), Some(mut stdin)) = (c.body, child.stdin.take()) {
            s.spawn(move || {
                let _ = stdin.write_all(body);
            });
        }
        let body = s.spawn(move || {
            let mut b = Vec::new();
            let _ = out.by_ref().take(max + 1).read_to_end(&mut b);
            b
        });
        let said = s.spawn(move || {
            let mut b = String::new();
            let _ = err.read_to_string(&mut b);
            b
        });
        let stopped = loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => break false,
                Ok(None) if c.stop.is_some_and(|s| s.load(Ordering::Relaxed)) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break true;
                }
                // The answer that is too long blocks curl on a full pipe.
                Ok(None) if body.is_finished() => {
                    let _ = child.wait();
                    break false;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            }
        };
        (stopped, body.join().unwrap_or_default(), said.join().unwrap_or_default())
    });
    let (stopped, body, said) = result;
    if stopped {
        return Err("stopped".into());
    }
    if body.len() > c.max {
        return Err("the answer is too long".into());
    }
    let last = said.lines().rev().find_map(|l| l.strip_prefix("HTTP ")).unwrap_or("");
    let (code, mime) = last.split_once(' ').unwrap_or((last, ""));
    let status: u16 = code.parse().unwrap_or(0);
    if status == 0 {
        let why = said.lines().find(|l| l.starts_with("curl:")).unwrap_or("no answer");
        return Err(why.to_string());
    }
    Ok(Response { status, body, mime: mime.trim().to_string() })
}
