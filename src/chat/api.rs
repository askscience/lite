//! OpenAI-compatible requests through curl: no TLS stack in this binary, and the
//! answer streams in over a pipe that the main loop polls.
//!
//! The API key never appears on a command line: it goes to curl in a header file
//! (mode 0600 in XDG_RUNTIME_DIR) that is removed when the request ends.

use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{json, Value};

use crate::conf::{Conf, Msg, Role};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Chat,
    Models,
}

pub enum Ev {
    /// A piece of the answer.
    Delta(String),
    /// The model list (Kind::Models).
    Models(Vec<String>),
    /// The request ended; Err carries a message for the user.
    Done(Result<(), String>),
}

pub struct Job {
    pub kind: Kind,
    child: Child,
    pub out: ChildStdout,
    buf: Vec<u8>,
    hdr: PathBuf,
    got_content: bool,
    /// Body lines that are not server-sent events (an error answer, or the model list).
    raw: String,
    status: u32,
    finished: bool,
}

/// Marks the HTTP status line that curl appends after the body (`-w`).
const STATUS_MARK: &str = "\u{1f}HTTP ";

static SEQ: AtomicU32 = AtomicU32::new(0);

fn header_file(conf: &Conf) -> std::io::Result<PathBuf> {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let path = PathBuf::from(dir).join(format!("aura-chat-{}-{n}.hdr", std::process::id()));
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path)?;
    let key = conf.api_key.trim();
    if !key.is_empty() {
        writeln!(f, "Authorization: Bearer {key}")?;
    }
    writeln!(f, "Content-Type: application/json")?;
    writeln!(f, "Accept: application/json, text/event-stream")?;
    Ok(path)
}

/// The conversation in the API's format: errors are left out.
pub fn chat_body(conf: &Conf, msgs: &[Msg]) -> String {
    let messages: Vec<Value> = msgs
        .iter()
        .filter(|m| m.role != Role::Error && !m.content.is_empty())
        .map(|m| json!({ "role": if m.role == Role::User { "user" } else { "assistant" }, "content": m.content }))
        .collect();
    json!({ "model": conf.model.trim(), "messages": messages, "stream": true }).to_string()
}

impl Job {
    pub fn start(conf: &Conf, kind: Kind, body: Option<String>) -> Result<Job, String> {
        let hdr = header_file(conf).map_err(|e| format!("header file: {e}"))?;
        let base = conf.base();
        let mut cmd = Command::new("curl");
        cmd.args(["-sS", "-N", "--connect-timeout", "15"])
            .arg("-H")
            .arg(format!("@{}", hdr.display()))
            .args(["-w", &format!("\n{STATUS_MARK}%{{http_code}}\n")]);
        match kind {
            Kind::Chat => {
                cmd.args(["-X", "POST", "--data-binary", "@-"]).arg(format!("{base}/chat/completions"));
            }
            Kind::Models => {
                cmd.args(["--max-time", "30"]).arg(format!("{base}/models"));
            }
        }
        cmd.stdin(if body.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = std::fs::remove_file(&hdr);
                return Err(format!("curl: {e}"));
            }
        };
        if let (Some(body), Some(mut stdin)) = (body, child.stdin.take()) {
            // A long conversation can fill the pipe: write it from a thread.
            std::thread::spawn(move || {
                let _ = stdin.write_all(body.as_bytes());
            });
        }
        let out = child.stdout.take().expect("stdout");
        rustix::io::ioctl_fionbio(&out, true).ok();
        Ok(Job { kind, child, out, buf: Vec::new(), hdr, got_content: false, raw: String::new(), status: 0, finished: false })
    }

    /// Reads what curl has written so far.
    pub fn read(&mut self) -> Vec<Ev> {
        let mut evs = Vec::new();
        let mut chunk = [0u8; 8192];
        let mut eof = false;
        loop {
            match self.out.read(&mut chunk) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => {
                    eof = true;
                    break;
                }
            }
        }
        while let Some(pos) = self.buf.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']).to_string();
            self.line(&line, &mut evs);
        }
        if eof && !self.finished {
            if !self.buf.is_empty() {
                let rest = String::from_utf8_lossy(&std::mem::take(&mut self.buf)).to_string();
                self.line(&rest, &mut evs);
            }
            self.finished = true;
            evs.extend(self.finish());
        }
        evs
    }

    fn line(&mut self, line: &str, evs: &mut Vec<Ev>) {
        if let Some(code) = line.strip_prefix(STATUS_MARK) {
            self.status = code.trim().parse().unwrap_or(0);
            return;
        }
        if self.kind == Kind::Chat {
            if let Some(data) = line.strip_prefix("data:") {
                let data = data.trim();
                if data == "[DONE]" || data.is_empty() {
                    return;
                }
                if let Ok(v) = serde_json::from_str::<Value>(data) {
                    if let Some(c) = v.pointer("/choices/0/delta/content").and_then(Value::as_str) {
                        if !c.is_empty() {
                            self.got_content = true;
                            evs.push(Ev::Delta(c.to_string()));
                        }
                    } else if v.get("error").is_some() {
                        self.raw.push_str(data);
                    }
                }
                return;
            }
            if line.is_empty() || line.starts_with(':') || line.starts_with("event:") || line.starts_with("id:") {
                return;
            }
        }
        self.raw.push_str(line);
        self.raw.push('\n');
    }

    fn finish(&mut self) -> Vec<Ev> {
        let status = self.child.wait().ok();
        let _ = std::fs::remove_file(&self.hdr);
        let mut err_text = String::new();
        if let Some(e) = self.child.stderr.as_mut() {
            let _ = e.read_to_string(&mut err_text);
        }
        let curl_ok = status.is_some_and(|s| s.success());
        if !curl_ok && self.status == 0 {
            let msg = err_text.trim().trim_start_matches("curl: ").to_string();
            return vec![Ev::Done(Err(if msg.is_empty() { "network error".into() } else { msg }))];
        }
        let raw = self.raw.trim();
        if self.status >= 400 || (self.kind == Kind::Chat && !self.got_content && !raw.is_empty()) {
            return vec![Ev::Done(Err(api_error(raw, self.status)))];
        }
        match self.kind {
            Kind::Chat => vec![Ev::Done(Ok(()))],
            Kind::Models => {
                let mut ids: Vec<String> = serde_json::from_str::<Value>(raw)
                    .ok()
                    .and_then(|v| v.get("data").and_then(Value::as_array).cloned())
                    .unwrap_or_default()
                    .iter()
                    .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_string))
                    .collect();
                ids.sort();
                vec![Ev::Models(ids), Ev::Done(Ok(()))]
            }
        }
    }

    pub fn cancel(mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_file(&self.hdr);
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.hdr);
    }
}

/// A short message from an error answer: `error.message` when the body is JSON.
fn api_error(raw: &str, status: u32) -> String {
    let from_json = serde_json::from_str::<Value>(raw).ok().and_then(|v| {
        v.pointer("/error/message")
            .or_else(|| v.get("error"))
            .or_else(|| v.get("message"))
            .or_else(|| v.get("detail"))
            .and_then(|m| m.as_str().map(str::to_string))
    });
    let mut msg = from_json.unwrap_or_else(|| raw.chars().take(200).collect());
    if msg.is_empty() {
        msg = "empty answer".into();
    }
    if status >= 400 { format!("HTTP {status}: {msg}") } else { msg }
}
