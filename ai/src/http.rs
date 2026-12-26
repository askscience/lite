//! Short blocking HTTP requests to AI servers.
//!
//! Plain `http://` (Ollama, local servers, a server on the LAN) goes through a
//! small HTTP/1.1 client on `std::net` that every build has, the chat's too.
//! `https://` needs the `net` feature (reqwest with rustls, the stack the
//! workspace already locks) and a call to [`enable_https`] at start; without
//! them such a request fails with a message. The switch keeps the TLS stack
//! out of programs that never call it (the chat), even when a workspace build
//! turns `net` on for every user of this crate: nothing reaches the code, so
//! the linker drops it.
//!
//! The API key travels in a header only; it is never part of an error
//! message. [`call`] is the whole request (headers, any body, how much to
//! read); a request that carries a key never follows a redirect, which could
//! take the key to another host.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::url::Url;

/// Largest answer read (model lists are a few KB).
const MAX_BODY: usize = 16 << 20;

#[derive(Debug, Default, Clone)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    /// The `Content-Type`, empty when the server sent none.
    pub mime: String,
}

/// One request, whole.
#[derive(Clone)]
pub struct Call<'a> {
    pub method: &'a str,
    pub url: &'a str,
    /// Beyond `Host`, `User-Agent` and the body's own.
    pub headers: Vec<(&'a str, String)>,
    /// Its type and its bytes.
    pub body: Option<(&'a str, &'a [u8])>,
    pub timeout: Duration,
    /// The largest answer accepted, bytes.
    pub max: usize,
    /// Set by another thread to give up (not with `net`'s HTTPS).
    pub stop: Option<&'a AtomicBool>,
}

impl<'a> Call<'a> {
    pub fn new(method: &'a str, url: &'a str) -> Call<'a> {
        Call { method, url, headers: vec![("Accept", "application/json".into())], body: None, timeout: Duration::from_secs(30), max: MAX_BODY, stop: None }
    }

    /// Adds a header, or replaces `Accept`.
    pub fn header(mut self, name: &'a str, value: &str) -> Call<'a> {
        self.headers.retain(|h| h.0 != name);
        self.headers.push((name, value.to_string()));
        self
    }
}

/// Connecting takes this long at the most, whatever the answer takes.
const CONNECT: Duration = Duration::from_secs(20);

/// Sends a request. Errors never repeat a header.
pub fn call(c: &Call) -> Result<Response, String> {
    if c.headers.iter().any(|(n, v)| n.chars().chain(v.chars()).any(|c| c.is_control())) {
        return Err("a header holds a control character".into());
    }
    let u = Url::parse(c.url).ok_or("not an http(s) URL")?;
    if u.scheme == "http" {
        return plain(&u, c);
    }
    match HTTPS.get() {
        Some(f) => f(c),
        None => Err(format!("HTTPS is not built into this program ({})", crate::url::host_of(c.url))),
    }
}

impl Response {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Result<serde_json::Value, String> {
        serde_json::from_slice(&self.body).map_err(|e| format!("not JSON: {e}"))
    }
}

/// One request. `key`, when not empty, goes as a bearer token; `body` as JSON.
pub fn request(method: &str, url: &str, key: &str, body: Option<&[u8]>, timeout: Duration) -> Result<Response, String> {
    if Url::parse(url).is_none() {
        return Err(format!("not an http(s) URL: {url}"));
    }
    let mut c = Call { timeout, ..Call::new(method, url) };
    if !key.is_empty() {
        c.headers.push(("Authorization", format!("Bearer {key}")));
    }
    c.body = body.map(|b| ("application/json", b));
    call(&c)
}

type Https = fn(&Call) -> Result<Response, String>;

static HTTPS: std::sync::OnceLock<Https> = std::sync::OnceLock::new();

/// Turns `https://` on for this program (Settings does at start).
#[cfg(feature = "net")]
pub fn enable_https() {
    let _ = HTTPS.set(secure);
}

/// The same through the `curl` program, for a program built without `net` (the chat).
pub fn https_through_curl() {
    let _ = HTTPS.set(crate::curl::call);
}

/// GET; the answer as JSON when the status is 2xx.
pub fn get_json(url: &str, key: &str, timeout: Duration) -> Result<serde_json::Value, String> {
    let r = request("GET", url, key, None, timeout)?;
    if !r.ok() {
        return Err(format!("HTTP {}", r.status));
    }
    r.json()
}

/// POST a JSON body; the answer as JSON when the status is 2xx.
pub fn post_json(url: &str, key: &str, body: &serde_json::Value, timeout: Duration) -> Result<serde_json::Value, String> {
    let b = body.to_string();
    let r = request("POST", url, key, Some(b.as_bytes()), timeout)?;
    if !r.ok() {
        return Err(format!("HTTP {}", r.status));
    }
    r.json()
}

/// Anything answers at `url` (a server that wants a key still answers 401).
pub fn answers(url: &str, timeout: Duration) -> bool {
    request("GET", url, "", None, timeout).is_ok()
}

fn plain(u: &Url, c: &Call) -> Result<Response, String> {
    let timeout = c.timeout;
    let addrs: Vec<_> = u.authority().to_socket_addrs().map_err(|e| format!("{}: {e}", u.host))?.collect();
    let mut stream = None;
    let mut last = String::from("no address");
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout.min(CONNECT)) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last = e.to_string(),
        }
    }
    let mut s = stream.ok_or_else(|| format!("{}: {last}", u.authority()))?;
    // Whoever may give up looks five times a second.
    s.set_read_timeout(Some(if c.stop.is_some() { timeout.min(Duration::from_millis(200)) } else { timeout })).ok();
    s.set_write_timeout(Some(timeout)).ok();
    let host = if u.port.is_some() { u.authority() } else { u.host.clone() };
    let mut head = format!("{} {} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nUser-Agent: lite-ai\r\n", c.method, u.path);
    for (n, v) in &c.headers {
        head.push_str(&format!("{n}: {v}\r\n"));
    }
    if let Some((kind, b)) = c.body {
        head.push_str(&format!("Content-Type: {kind}\r\nContent-Length: {}\r\n", b.len()));
    } else if c.method != "GET" {
        head.push_str("Content-Length: 0\r\n");
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    if let Some((_, b)) = c.body {
        s.write_all(b).map_err(|e| e.to_string())?;
    }
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    let mut heard = Instant::now();
    loop {
        if c.stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
            return Err("cancelled".into());
        }
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                heard = Instant::now();
                if raw.len() > c.max {
                    return Err("answer too long".into());
                }
                if complete(&raw) {
                    break;
                }
            }
            Err(e) if c.stop.is_some() && matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) && heard.elapsed() < timeout => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    parse(&raw).ok_or_else(|| "not an HTTP answer".to_string())
}

/// The header block's end, after `\r\n\r\n`.
fn header_end(raw: &[u8]) -> Option<usize> {
    raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|l| {
        let (k, v) = l.split_once(':')?;
        k.trim().eq_ignore_ascii_case(name).then(|| v.trim())
    })
}

/// The whole answer is in (a server may keep the connection open despite
/// `Connection: close`).
fn complete(raw: &[u8]) -> bool {
    let Some(end) = header_end(raw) else { return false };
    let head = String::from_utf8_lossy(&raw[..end]);
    if let Some(n) = header(&head, "content-length").and_then(|v| v.parse::<usize>().ok()) {
        return raw.len() >= end + n;
    }
    if header(&head, "transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        return raw[end..].ends_with(b"0\r\n\r\n");
    }
    false
}

fn parse(raw: &[u8]) -> Option<Response> {
    let end = header_end(raw)?;
    let head = String::from_utf8_lossy(&raw[..end]);
    let status: u16 = head.lines().next()?.split_whitespace().nth(1)?.parse().ok()?;
    let mime = header(&head, "content-type").unwrap_or_default().to_string();
    let mut body = raw[end..].to_vec();
    if let Some(n) = header(&head, "content-length").and_then(|v| v.parse::<usize>().ok()) {
        if body.len() < n {
            // Cut short: not an answer.
            return None;
        }
        body.truncate(n);
    } else if header(&head, "transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        body = unchunk(&body)?;
    }
    Some(Response { status, body, mime })
}

fn unchunk(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = b.windows(2).position(|w| w == b"\r\n")?;
        let size_text = std::str::from_utf8(&b[..line_end]).ok()?;
        let size = usize::from_str_radix(size_text.split(';').next()?.trim(), 16).ok()?;
        b = &b[line_end + 2..];
        if size == 0 {
            return Some(out);
        }
        if b.len() < size {
            out.extend_from_slice(b);
            return Some(out);
        }
        out.extend_from_slice(&b[..size]);
        b = b.get(size + 2..).unwrap_or(&[]);
    }
}

#[cfg(feature = "net")]
fn secure(c: &Call) -> Result<Response, String> {
    let secret = c.headers.iter().any(|(n, _)| !n.eq_ignore_ascii_case("accept"));
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(c.timeout.min(CONNECT))
        .timeout(c.timeout)
        .user_agent("lite-ai")
        .redirect(if secret { reqwest::redirect::Policy::none() } else { reqwest::redirect::Policy::limited(5) })
        .build()
        .map_err(|e| e.without_url().to_string())?;
    let m = reqwest::Method::from_bytes(c.method.as_bytes()).map_err(|e| e.to_string())?;
    let mut req = client.request(m, c.url);
    for (n, v) in &c.headers {
        let mut v = reqwest::header::HeaderValue::from_str(v).map_err(|_| "a header holds a character it may not".to_string())?;
        v.set_sensitive(true);
        req = req.header(*n, v);
    }
    if let Some((kind, b)) = c.body {
        req = req.header("Content-Type", kind).body(b.to_vec());
    }
    let resp = req.send().map_err(|e| e.without_url().to_string())?;
    let status = resp.status().as_u16();
    let mime = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_string();
    let mut body = Vec::new();
    resp.take(c.max as u64 + 1).read_to_end(&mut body).map_err(|e| e.to_string())?;
    if body.len() > c.max {
        return Err("answer too long".into());
    }
    Ok(Response { status, body, mime })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Server;

    #[test]
    fn plain_requests() {
        let s = Server::start(vec![("GET /api/tags", 200, r#"{"models":[{"name":"a"}]}"#.into()), ("DELETE /api/delete", 200, "{}".into())]);
        let t = Duration::from_secs(2);
        assert_eq!(get_json(&format!("{}/api/tags", s.url()), "", t).unwrap()["models"][0]["name"], "a");
        assert!(request("DELETE", &format!("{}/api/delete", s.url()), "", Some(br#"{"model":"a"}"#), t).unwrap().ok());
        assert_eq!(request("GET", &format!("{}/nothing", s.url()), "", None, t).unwrap().status, 404);
        assert!(answers(&s.url(), t));
        let seen = s.requests();
        assert_eq!(seen[1].1, r#"{"model":"a"}"#);
        // Nobody there.
        assert!(!answers("http://127.0.0.1:1/", t));
    }

    #[test]
    fn the_key_goes_in_a_header_only() {
        let s = Server::start(vec![("GET /v1/models", 401, "{}".into())]);
        let err = get_json(&format!("{}/v1/models", s.url()), "sk-secret", Duration::from_secs(2)).unwrap_err();
        assert!(!err.contains("sk-secret"));
        assert!(s.headers()[0].contains("Authorization: Bearer sk-secret"));
    }

    #[test]
    fn a_header_cannot_be_smuggled_and_a_cut_answer_is_none() {
        let e = call(&Call::new("GET", "http://127.0.0.1:1/").header("xi-api-key", "a\r\nX: 1")).unwrap_err();
        assert!(!e.contains("X: 1"));
        assert!(parse(b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nabc").is_none());
        assert_eq!(parse(b"HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: 3\r\n\r\nabc").unwrap().mime, "audio/wav");
    }

    #[test]
    fn a_slow_answer_can_be_given_up() {
        // Takes the connection and says nothing.
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", l.local_addr().unwrap());
        let stop = AtomicBool::new(false);
        let t = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| {
                std::thread::sleep(Duration::from_millis(100));
                stop.store(true, Ordering::Relaxed);
            });
            assert_eq!(call(&Call { stop: Some(&stop), ..Call::new("GET", &url) }).unwrap_err(), "cancelled");
        });
        assert!(t.elapsed() < Duration::from_secs(5));
        // Nobody gives up: the time runs out.
        let never = AtomicBool::new(false);
        assert_ne!(call(&Call { stop: Some(&never), timeout: Duration::from_millis(300), ..Call::new("GET", &url) }).unwrap_err(), "cancelled");
    }

    #[test]
    fn chunked_answers() {
        assert_eq!(unchunk(b"3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n").unwrap(), b"abcde");
        let r = parse(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n").unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"{}"[..]));
    }
}
