//! HTTP through `curl`: no TLS code of our own, and one process to end when a
//! request is given up.
//!
//! The whole request (address, headers, body) goes to curl as a configuration
//! on its stdin, so no secret is ever on a command line or in a file.
//! Redirects are not followed: a token goes to the address it was given for.

use std::io::{Read, Write};
use std::net::IpAddr;
use std::os::fd::AsFd;
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags};

use crate::client::{McpError, Stop};
use crate::url::Url;

/// An answer longer than this is given up.
pub const MAX_BODY: usize = 4 << 20;
const MAX_HEAD: usize = 64 << 10;

/// One request.
pub struct Request<'a> {
    pub url: &'a Url,
    pub method: &'static str,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
    /// Plain http to a private network was agreed to.
    pub plain_ok: bool,
    /// A stream that stays open for as long as it is read.
    pub open: bool,
}

/// A running request: its status and headers are in, its body streams.
pub struct Response {
    child: Child,
    out: ChildStdout,
    pub status: u16,
    headers: Vec<(String, String)>,
    /// Read and not consumed yet.
    buf: Vec<u8>,
    /// No event ends before this place in `buf`.
    seen: usize,
    total: usize,
    eof: bool,
}

/// A value inside double quotes in curl's configuration.
fn quoted(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '"' => o.push_str("\\\""),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c => o.push(c),
        }
    }
    format!("\"{o}\"")
}

/// Waits until `fd` has something to say; `false`: nothing for this slice.
pub(crate) fn wait(fd: impl AsFd, write: bool, deadline: Instant, stop: Stop) -> Result<bool, McpError> {
    if stop() {
        return Err(McpError::Stopped);
    }
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(McpError::Timeout(String::new()));
    }
    // Slices, to see a stop: only while someone waits for an answer.
    let ms = left.min(Duration::from_millis(150)).as_millis().max(1) as i32;
    let mut p = [PollFd::new(&fd, if write { PollFlags::OUT } else { PollFlags::IN })];
    match rustix::event::poll(&mut p, ms) {
        Ok(n) => Ok(n > 0),
        Err(rustix::io::Errno::INTR) => Ok(false),
        Err(e) => Err(McpError::Io(e.into())),
    }
}

/// curl's exit codes, in the words of [`McpError`].
fn failure(code: Option<i32>) -> McpError {
    match code {
        Some(5 | 6) => McpError::Unreachable("no such address"),
        Some(7) => McpError::Unreachable("connection refused"),
        Some(28) => McpError::Timeout(String::new()),
        Some(35 | 51 | 53 | 54 | 58 | 59 | 60 | 66 | 77 | 80 | 82 | 83 | 90 | 91) => McpError::Unreachable("no valid certificate"),
        _ => McpError::Closed,
    }
}

impl Request<'_> {
    fn config(&self, ips: &[IpAddr], deadline: Instant) -> Result<String, McpError> {
        let mut c = format!("url = {}\nrequest = {}\n", quoted(&self.url.text()), quoted(self.method));
        c.push_str("silent\nno-buffer\ninclude\ngloboff\nno-location\nsuppress-connect-headers\nproto = \"=http,https\"\nconnect-timeout = 15\nuser-agent = \"lite-mcp\"\n");
        if !self.open {
            c.push_str(&format!("max-time = {}\n", deadline.saturating_duration_since(Instant::now()).as_secs() + 2));
        }
        if !ips.is_empty() {
            c.push_str("noproxy = \"*\"\n");
        }
        if !ips.is_empty() && self.url.host.parse::<IpAddr>().is_err() {
            // The numbers that were checked are the ones used.
            let list: Vec<String> = ips.iter().map(|ip| if ip.is_ipv6() { format!("[{ip}]") } else { ip.to_string() }).collect();
            c.push_str(&format!("resolve = \"{}:{}:{}\"\n", self.url.host, self.url.port, list.join(",")));
        }
        for (k, v) in &self.headers {
            if k.is_empty() || !k.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b)) || v.chars().any(|c| c.is_control() && c != '\t') {
                return Err(McpError::Header);
            }
            // "Name;" is curl's way to send an empty value.
            c.push_str(&format!("header = {}\n", quoted(&if v.is_empty() { format!("{k};") } else { format!("{k}: {v}") })));
        }
        if let Some(b) = &self.body {
            // Without curl's "Expect: 100-continue" for a longer body.
            c.push_str(&format!("header = \"Expect:\"\ndata-raw = {}\n", quoted(b)));
        }
        Ok(c)
    }

    /// Sends it and waits for the answer's head.
    pub fn send(&self, deadline: Instant, stop: Stop) -> Result<Response, McpError> {
        let ips = self.url.check(self.plain_ok)?;
        let config = self.config(&ips, deadline)?;
        let mut child = Command::new("curl")
            .args(["-q", "-K", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { McpError::NotFound("curl") } else { McpError::Spawn(e) })?;
        // curl reads its whole configuration before it does anything else.
        let fed = child.stdin.take().map(|mut i| i.write_all(config.as_bytes()));
        let out = child.stdout.take().expect("piped");
        let mut r = Response { child, out, status: 0, headers: Vec::new(), buf: Vec::new(), seen: 0, total: 0, eof: false };
        if let Some(Err(e)) = fed {
            return Err(McpError::Io(e));
        }
        loop {
            while let Some((head, len)) = find_end(&r.buf) {
                let head = String::from_utf8_lossy(&r.buf[..head]).into_owned();
                r.buf.drain(..len);
                let mut lines = head.lines();
                r.status = lines.next().and_then(|l| l.split_whitespace().nth(1)).and_then(|s| s.parse().ok()).ok_or(McpError::Closed)?;
                if (100..200).contains(&r.status) {
                    continue;
                }
                r.headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
                return Ok(r);
            }
            if r.buf.len() > MAX_HEAD {
                return Err(McpError::TooLong);
            }
            if r.eof {
                return Err(r.ended());
            }
            r.fill(deadline, stop)?;
        }
    }
}

fn find_end(b: &[u8]) -> Option<(usize, usize)> {
    let crlf = b.windows(4).position(|w| w == b"\r\n\r\n").map(|i| (i, i + 4));
    let lf = b.windows(2).position(|w| w == b"\n\n").map(|i| (i, i + 2));
    [crlf, lf].into_iter().flatten().min()
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    pub fn is_sse(&self) -> bool {
        self.header("content-type").is_some_and(|t| t.trim_start().to_ascii_lowercase().starts_with("text/event-stream"))
    }

    fn ended(&mut self) -> McpError {
        failure(self.child.wait().ok().and_then(|s| s.code()))
    }

    /// Reads what is there, waiting up to one slice.
    fn fill(&mut self, deadline: Instant, stop: Stop) -> Result<(), McpError> {
        if !wait(&self.out, false, deadline, stop)? {
            return Ok(());
        }
        let mut chunk = [0u8; 16 << 10];
        let n = self.out.read(&mut chunk).map_err(McpError::Io)?;
        self.eof = n == 0;
        self.total += n;
        self.buf.extend_from_slice(&chunk[..n]);
        Ok(())
    }

    /// The whole body.
    pub fn body(mut self, deadline: Instant, stop: Stop) -> Result<Vec<u8>, McpError> {
        while !self.eof {
            if self.total > MAX_BODY {
                return Err(McpError::TooLong);
            }
            self.fill(deadline, stop)?;
        }
        match self.child.wait().ok().and_then(|s| s.code()) {
            Some(0) => Ok(std::mem::take(&mut self.buf)),
            c => Err(failure(c)),
        }
    }

    /// The next event of a stream: its name and data. `None` at the end.
    pub fn event(&mut self, deadline: Instant, stop: Stop) -> Result<Option<(String, String)>, McpError> {
        loop {
            if let Some(end) = event_end(&self.buf[self.seen..]) {
                let text = String::from_utf8_lossy(&self.buf[..self.seen + end.0]).into_owned();
                self.buf.drain(..self.seen + end.1);
                self.seen = 0;
                if let Some(e) = parse_event(&text) {
                    return Ok(Some(e));
                }
                continue;
            }
            self.seen = self.buf.len().saturating_sub(3);
            if self.buf.len() > MAX_BODY {
                return Err(McpError::TooLong);
            }
            if self.eof {
                return Ok(None);
            }
            self.fill(deadline, stop)?;
        }
    }
}

/// Where the first event ends and the next begins.
fn event_end(b: &[u8]) -> Option<(usize, usize)> {
    let r = b.windows(2).position(|w| w == b"\r\r").map(|i| (i, i + 2));
    [find_end(b), r].into_iter().flatten().min()
}

fn parse_event(text: &str) -> Option<(String, String)> {
    let (mut name, mut data) = ("message".to_string(), Vec::new());
    for line in text.replace("\r\n", "\n").replace('\r', "\n").lines() {
        let line = line.trim_start_matches('\u{feff}');
        let (k, v) = line.split_once(':').unwrap_or((line, ""));
        let v = v.strip_prefix(' ').unwrap_or(v);
        match k {
            "event" => name = v.to_string(),
            "data" => data.push(v.to_string()),
            _ => {} // a comment, an id, a retry time
        }
    }
    (!data.is_empty()).then(|| (name, data.join("\n")))
}

impl Drop for Response {
    fn drop(&mut self) {
        // Ending curl closes the connection, which is how a request is cancelled.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_cannot_leave_their_quotes() {
        assert_eq!(quoted("a\"\nurl = \"x\\"), "\"a\\\"\\nurl = \\\"x\\\\\"");
        let u = Url::parse("https://h/").unwrap();
        for (k, v) in [("X", "a\r\nY: b"), ("X Y", "a"), ("", "a"), ("X:", "a")] {
            let r = Request { url: &u, method: "POST", headers: vec![(k.into(), v.into())], body: None, plain_ok: false, open: false };
            assert!(matches!(r.config(&[], Instant::now()), Err(McpError::Header)));
        }
    }

    #[test]
    fn events_are_parted() {
        assert_eq!(event_end(b"data: a\n\ndata"), Some((7, 9)));
        assert_eq!(event_end(b"data: a\r\n\r\nx"), Some((7, 11)));
        assert_eq!(event_end(b"data: a\r\n"), None);
        assert_eq!(parse_event(": hello"), None);
        assert_eq!(parse_event("id: 1\r\nevent: endpoint\r\ndata: /m\r\ndata: 2"), Some(("endpoint".into(), "/m\n2".into())));
    }
}
