//! HTTP for the chat through curl: no TLS stack in this binary. Requests run on
//! worker threads and block; a [`Cancel`] stops one at once (the curl process is
//! killed, the in-flight request is dropped, not left to finish).
//!
//! The API key never appears on a command line: it goes to curl in a header file
//! (mode 0600 in XDG_RUNTIME_DIR) that is removed when the request ends.

use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

use rustix::event::{poll, PollFd, PollFlags};
use serde_json::Value;

/// Where requests go: an OpenAI-compatible service.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Endpoint {
    /// Up to and including `/v1`, without a trailing slash.
    pub base: String,
    pub key: String,
    pub model: String,
}

/// A stop signal for a worker: a flag and a pipe that becomes readable, so a
/// thread waiting on curl's output wakes at once.
#[derive(Clone)]
pub struct Cancel(Arc<CancelInner>);

struct CancelInner {
    flag: AtomicBool,
    rd: OwnedFd,
    wr: OwnedFd,
}

impl Default for Cancel {
    fn default() -> Self {
        Self::new()
    }
}

impl Cancel {
    pub fn new() -> Cancel {
        let (rd, wr) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).expect("pipe");
        Cancel(Arc::new(CancelInner { flag: AtomicBool::new(false), rd, wr }))
    }

    pub fn cancel(&self) {
        if !self.0.flag.swap(true, Ordering::SeqCst) {
            let _ = rustix::io::write(&self.0.wr, b"x");
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.flag.load(Ordering::SeqCst)
    }
}

#[derive(Debug, PartialEq)]
pub enum NetError {
    /// Stopped by the user.
    Cancelled,
    /// curl missing.
    NoCurl,
    /// curl failed before any HTTP answer (DNS, refused, TLS, timeout).
    Transport(String),
}

/// An HTTP answer: status and the body lines that were not server-sent events
/// (an error body, or a whole JSON answer).
#[derive(Debug, Default)]
pub struct Answer {
    pub status: u32,
    pub raw: String,
}

/// Marks the HTTP status line that curl appends after the body (`-w`).
const STATUS_MARK: &str = "\u{1f}HTTP ";

static SEQ: AtomicU32 = AtomicU32::new(0);

fn header_file(key: &str) -> std::io::Result<PathBuf> {
    let dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let n = SEQ.fetch_add(1, Ordering::Relaxed);
    let path = PathBuf::from(dir).join(format!("lite-chat-{}-{n}.hdr", std::process::id()));
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&path)?;
    let key = key.trim();
    if !key.is_empty() {
        writeln!(f, "Authorization: Bearer {key}")?;
    }
    writeln!(f, "Content-Type: application/json")?;
    writeln!(f, "Accept: application/json, text/event-stream")?;
    Ok(path)
}

struct HeaderFile(PathBuf);

impl Drop for HeaderFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Runs one request. `body` is POSTed when given (else a GET with a 30 s
/// limit). Each line of the answer that starts with `data:` goes to `on_data`
/// (without the prefix) as it arrives; everything else is collected in
/// [`Answer::raw`].
pub fn request(ep: &Endpoint, path: &str, body: Option<String>, cancel: &Cancel, mut on_data: impl FnMut(&str)) -> Result<Answer, NetError> {
    if cancel.is_cancelled() {
        return Err(NetError::Cancelled);
    }
    let hdr = HeaderFile(header_file(&ep.key).map_err(|e| NetError::Transport(format!("header file: {e}")))?);
    let mut cmd = Command::new("curl");
    cmd.args(["-sS", "-N", "--connect-timeout", "15"])
        .arg("-H")
        .arg(format!("@{}", hdr.0.display()))
        .args(["-w", &format!("\n{STATUS_MARK}%{{http_code}}\n")]);
    let url = format!("{}/{}", ep.base.trim_end_matches('/'), path.trim_start_matches('/'));
    if body.is_some() {
        cmd.args(["-X", "POST", "--data-binary", "@-"]).arg(url);
    } else {
        cmd.args(["--max-time", "30"]).arg(url);
    }
    cmd.stdin(if body.is_some() { Stdio::piped() } else { Stdio::null() }).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(NetError::NoCurl),
        Err(e) => return Err(NetError::Transport(format!("curl: {e}"))),
    };
    if let (Some(body), Some(mut stdin)) = (body, child.stdin.take()) {
        // A long conversation can fill the pipe: write it from a thread.
        std::thread::spawn(move || {
            let _ = stdin.write_all(body.as_bytes());
        });
    }
    let mut out = child.stdout.take().expect("stdout");
    let mut answer = Answer::default();
    let mut buf: Vec<u8> = Vec::with_capacity(8192);
    let mut chunk = vec![0u8; 16 * 1024];
    let mut line = |raw: &[u8], answer: &mut Answer| {
        let s = String::from_utf8_lossy(raw);
        let s = s.trim_end_matches(['\r', '\n']);
        if let Some(code) = s.strip_prefix(STATUS_MARK) {
            answer.status = code.trim().parse().unwrap_or(0);
        } else if let Some(data) = s.strip_prefix("data:") {
            on_data(data.trim_start());
        } else if !(s.is_empty() || s.starts_with(':') || s.starts_with("event:") || s.starts_with("id:")) {
            answer.raw.push_str(s);
            answer.raw.push('\n');
        }
    };
    loop {
        let (ready, stopped) = {
            let mut fds = [PollFd::new(&out, PollFlags::IN), PollFd::new(&cancel.0.rd, PollFlags::IN)];
            let _ = poll(&mut fds, -1);
            (!fds[0].revents().is_empty(), !fds[1].revents().is_empty())
        };
        if stopped || cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err(NetError::Cancelled);
        }
        if !ready {
            continue;
        }
        let n = match out.read(&mut chunk) {
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => 0,
        };
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        let mut start = 0;
        while let Some(p) = buf[start..].iter().position(|&b| b == b'\n') {
            line(&buf[start..start + p + 1], &mut answer);
            start += p + 1;
        }
        buf.drain(..start);
    }
    if !buf.is_empty() {
        let rest = std::mem::take(&mut buf);
        line(&rest, &mut answer);
    }
    let status = child.wait().ok();
    let mut err_text = String::new();
    if let Some(e) = child.stderr.as_mut() {
        let _ = e.read_to_string(&mut err_text);
    }
    if !status.is_some_and(|s| s.success()) && answer.status == 0 {
        let msg = err_text.trim().trim_start_matches("curl: ").to_string();
        return Err(NetError::Transport(if msg.is_empty() { "network error".into() } else { msg }));
    }
    Ok(answer)
}

/// A short message from an error answer: `error.message` when the body is JSON.
pub fn api_error(raw: &str, status: u32) -> String {
    let raw = raw.trim();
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
    if status >= 400 {
        format!("HTTP {status}: {msg}")
    } else {
        msg
    }
}

/// The service's models (`GET /models`), sorted.
pub fn models(ep: &Endpoint, cancel: &Cancel) -> Result<Vec<String>, String> {
    let a = request(ep, "models", None, cancel, |_| {}).map_err(|e| match e {
        NetError::Transport(m) => m,
        NetError::NoCurl => "curl is missing".into(),
        NetError::Cancelled => "cancelled".into(),
    })?;
    if a.status >= 400 {
        return Err(api_error(&a.raw, a.status));
    }
    let mut ids: Vec<String> = serde_json::from_str::<Value>(a.raw.trim())
        .ok()
        .and_then(|v| v.get("data").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|m| m.get("id").and_then(Value::as_str).map(str::to_string))
        .collect();
    ids.sort();
    Ok(ids)
}

/// One row of the model menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Pick {
    /// The saved setup (empty: the service chosen in Settings, not saved).
    pub profile: String,
    /// The setup's name.
    pub name: String,
    pub model: String,
}

/// Every saved setup with the models its server offers (LiteAura's
/// `/api/ai/choices`), asked in parallel. A local server that is stopped is
/// not started for this: it lists the model it was saved with and those its
/// start command names. A service in use that is not saved is listed first.
pub fn picks(ai: &lite_ai::Config, cancel: &Cancel) -> Result<Vec<Pick>, String> {
    let (saved, _) = lite_ai::profiles::list(ai);
    let mut setups: Vec<(String, String, String, lite_ai::Config)> = Vec::new();
    if !saved.iter().any(|p| p.active) {
        setups.push((String::new(), String::new(), String::new(), ai.clone()));
    }
    for p in saved {
        let mut own = ai.clone();
        if lite_ai::profiles::apply(&mut own, &p.id).is_ok() {
            setups.push((p.id, p.name, p.model, own));
        }
    }
    let lists: Vec<(Vec<Pick>, Option<String>)> = std::thread::scope(|s| {
        let asked: Vec<_> = setups
            .iter()
            .map(|(id, name, saved, own)| {
                s.spawn(move || {
                    let mut conf = crate::conf::Conf::default();
                    conf.apply(own);
                    let ep = conf.endpoint();
                    let named = lite_ai::launch::models(own, &ep.base);
                    let stopped = lite_ai::launch::way(own, &ep.base).is_some() && !lite_ai::launch::answers(&ep.base);
                    let (mut list, error) = match if stopped { Ok(Vec::new()) } else { models(&ep, cancel) } {
                        Ok(l) => (l, None),
                        Err(e) => (Vec::new(), Some(e)),
                    };
                    for m in named.into_iter().chain(Some(saved.clone())) {
                        if !m.is_empty() && !list.contains(&m) {
                            list.push(m);
                        }
                    }
                    (list.into_iter().map(|model| Pick { profile: id.clone(), name: name.clone(), model }).collect(), error)
                })
            })
            .collect();
        asked.into_iter().filter_map(|h| h.join().ok()).collect()
    });
    let error = lists.iter().find_map(|l| l.1.clone());
    let all: Vec<Pick> = lists.into_iter().flat_map(|l| l.0).collect();
    match error {
        Some(e) if all.is_empty() => Err(e),
        _ => Ok(all),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_lists_every_saved_setup() {
        let mut ai = lite_ai::Config::default();
        lite_ai::profiles::save_endpoint_and_apply(&mut ai, "One", "http://127.0.0.1:9/v1", "alpha");
        lite_ai::profiles::save_endpoint_and_apply(&mut ai, "Two", "http://127.0.0.1:10/v1", "beta");
        let got = picks(&ai, &Cancel::new()).unwrap();
        let rows: Vec<(&str, &str)> = got.iter().map(|p| (p.name.as_str(), p.model.as_str())).collect();
        assert_eq!(rows, [("One", "alpha"), ("Two", "beta")]);
        // A pick in the chat answers with that setup, whichever Settings chose.
        let mut conf = crate::conf::Conf { choice: (got[0].profile.clone(), "alpha".into()), ..Default::default() };
        conf.apply(&ai);
        assert_eq!((conf.base_url.as_str(), conf.model.as_str()), ("http://127.0.0.1:9/v1", "alpha"));
    }

    #[test]
    fn errors_read_the_message() {
        assert_eq!(api_error(r#"{"error":{"message":"bad key"}}"#, 401), "HTTP 401: bad key");
        assert_eq!(api_error("", 500), "HTTP 500: empty answer");
        assert_eq!(api_error("plain", 0), "plain");
    }

    #[test]
    fn cancel_is_sticky() {
        let c = Cancel::new();
        assert!(!c.is_cancelled());
        c.cancel();
        c.cancel();
        assert!(c.is_cancelled());
        let ep = Endpoint { base: "http://127.0.0.1:9".into(), ..Default::default() };
        assert_eq!(request(&ep, "x", None, &c, |_| {}).unwrap_err(), NetError::Cancelled);
    }
}
