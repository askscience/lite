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
//! The API key travels in the `Authorization` header only; it is never part
//! of an error message.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use crate::url::Url;

/// Largest answer read (model lists are a few KB).
const MAX_BODY: usize = 16 << 20;

#[derive(Debug, Default, Clone)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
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
    let u = Url::parse(url).ok_or_else(|| format!("not an http(s) URL: {url}"))?;
    if u.scheme == "http" {
        return plain(method, &u, key, body, timeout);
    }
    match HTTPS.get() {
        Some(f) => f(method, url, key, body, timeout),
        None => Err(format!("HTTPS is not built into this program ({})", crate::url::host_of(url))),
    }
}

type Https = fn(&str, &str, &str, Option<&[u8]>, Duration) -> Result<Response, String>;

static HTTPS: std::sync::OnceLock<Https> = std::sync::OnceLock::new();

/// Turns `https://` on for this program (Settings does at start).
#[cfg(feature = "net")]
pub fn enable_https() {
    let _ = HTTPS.set(secure);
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

fn plain(method: &str, u: &Url, key: &str, body: Option<&[u8]>, timeout: Duration) -> Result<Response, String> {
    let addrs: Vec<_> = u.authority().to_socket_addrs().map_err(|e| format!("{}: {e}", u.host))?.collect();
    let mut stream = None;
    let mut last = String::from("no address");
    for a in addrs {
        match TcpStream::connect_timeout(&a, timeout) {
            Ok(s) => {
                stream = Some(s);
                break;
            }
            Err(e) => last = e.to_string(),
        }
    }
    let mut s = stream.ok_or_else(|| format!("{}: {last}", u.authority()))?;
    s.set_read_timeout(Some(timeout)).ok();
    s.set_write_timeout(Some(timeout)).ok();
    let host = if u.port.is_some() { u.authority() } else { u.host.clone() };
    let mut head = format!("{method} {} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: application/json\r\nUser-Agent: lite-ai\r\n", u.path);
    if !key.is_empty() {
        head.push_str(&format!("Authorization: Bearer {key}\r\n"));
    }
    if let Some(b) = body {
        head.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n", b.len()));
    } else if method != "GET" {
        head.push_str("Content-Length: 0\r\n");
    }
    head.push_str("\r\n");
    s.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    if let Some(b) = body {
        s.write_all(b).map_err(|e| e.to_string())?;
    }
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.len() > MAX_BODY {
                    return Err("answer too long".into());
                }
                if complete(&raw) {
                    break;
                }
            }
            Err(e) if raw.is_empty() => return Err(e.to_string()),
            Err(_) => break,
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
        return raw[end..].windows(5).any(|w| w == b"0\r\n\r\n");
    }
    false
}

fn parse(raw: &[u8]) -> Option<Response> {
    let end = header_end(raw)?;
    let head = String::from_utf8_lossy(&raw[..end]);
    let status: u16 = head.lines().next()?.split_whitespace().nth(1)?.parse().ok()?;
    let mut body = raw[end..].to_vec();
    if let Some(n) = header(&head, "content-length").and_then(|v| v.parse::<usize>().ok()) {
        body.truncate(n);
    } else if header(&head, "transfer-encoding").is_some_and(|v| v.eq_ignore_ascii_case("chunked")) {
        body = unchunk(&body)?;
    }
    Some(Response { status, body })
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
fn secure(method: &str, url: &str, key: &str, body: Option<&[u8]>, timeout: Duration) -> Result<Response, String> {
    let client = reqwest::blocking::Client::builder()
        .connect_timeout(timeout)
        .timeout(timeout)
        .user_agent("lite-ai")
        .build()
        .map_err(|e| e.without_url().to_string())?;
    let m = reqwest::Method::from_bytes(method.as_bytes()).map_err(|e| e.to_string())?;
    let mut req = client.request(m, url).header("Accept", "application/json");
    if !key.is_empty() {
        req = req.bearer_auth(key);
    }
    if let Some(b) = body {
        req = req.header("Content-Type", "application/json").body(b.to_vec());
    }
    let resp = req.send().map_err(|e| e.without_url().to_string())?;
    let status = resp.status().as_u16();
    let mut body = Vec::new();
    resp.take(MAX_BODY as u64).read_to_end(&mut body).map_err(|e| e.to_string())?;
    Ok(Response { status, body })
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
    fn chunked_answers() {
        assert_eq!(unchunk(b"3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n").unwrap(), b"abcde");
        let r = parse(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\n{}\r\n0\r\n\r\n").unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"{}"[..]));
    }
}
