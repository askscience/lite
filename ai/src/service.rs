//! What the services that make something for the user have in common, songs
//! ([`crate::music`]) and pictures ([`crate::image`]): sending a request and
//! saying what went wrong without ever repeating the key, forms, base64.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::http::{self, Call, Response};

/// Why there is no song or picture. The texts never hold a key.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "why", content = "text", rename_all = "lowercase")]
pub enum Fail {
    /// The key is missing, wrong or may not do this.
    Key,
    /// No money or credits left.
    Credit,
    /// Too many requests: later.
    Busy,
    /// It will not make this (the service's words).
    Refused(String),
    Unreachable(String),
    Other(String),
    Cancelled,
}

impl Fail {
    /// The message key that says it, and the service's words for `{reason}`.
    pub fn message(&self) -> (&'static str, &str) {
        match self {
            Fail::Key => ("lite.music.fail.key", ""),
            Fail::Credit => ("lite.music.fail.credit", ""),
            Fail::Busy => ("lite.music.fail.busy", ""),
            Fail::Refused(s) => ("lite.music.fail.refused", s),
            Fail::Unreachable(s) => ("lite.music.fail.unreachable", s),
            Fail::Other(s) => ("lite.music.fail.other", s),
            Fail::Cancelled => ("common.cancelled", ""),
        }
    }
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fail::Key => write!(f, "the key was not accepted"),
            Fail::Credit => write!(f, "no credit left"),
            Fail::Busy => write!(f, "too many requests, try again later"),
            Fail::Refused(s) | Fail::Unreachable(s) | Fail::Other(s) => write!(f, "{s}"),
            Fail::Cancelled => write!(f, "cancelled"),
        }
    }
}

/// Sends `c`, sorting out what went wrong. `key`: cut from any text that
/// comes back.
pub fn send(c: &Call, key: &str) -> Result<Response, Fail> {
    let r = http::call(c).map_err(|e| Fail::Unreachable(clean(&e, key)))?;
    if r.ok() {
        return Ok(r);
    }
    let text = said(&r, key);
    Err(match r.status {
        401 => Fail::Key,
        402 => Fail::Credit,
        403 if text.to_lowercase().contains("key") || text.to_lowercase().contains("permission") => Fail::Key,
        429 => Fail::Busy,
        400 | 403 | 422 => Fail::Refused(text),
        500..=599 => Fail::Unreachable(text),
        _ => Fail::Other(text),
    })
}

/// A service's own words about an error, short and without the key.
fn said(r: &Response, key: &str) -> String {
    fn find(v: &Value) -> Option<String> {
        match v {
            Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Value::Object(m) => ["message", "msg", "detail", "error", "errors", "status_msg", "failed_reason", "reason"].iter().find_map(|k| m.get(*k).and_then(find)),
            Value::Array(a) => a.iter().find_map(find),
            _ => None,
        }
    }
    let text = r.json().ok().as_ref().and_then(find).unwrap_or_default();
    let text = clean(&text, key);
    if text.is_empty() {
        format!("HTTP {}", r.status)
    } else {
        format!("{text} (HTTP {})", r.status)
    }
}

pub fn clean(text: &str, key: &str) -> String {
    let key = key.trim();
    let t = if key.len() >= 4 { text.replace(key, "***") } else { text.to_string() };
    t.chars().map(|c| if c.is_control() { ' ' } else { c }).take(300).collect::<String>().trim().to_string()
}

/// Standard base64, blanks ignored.
pub fn base64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for b in s.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' => continue,
            _ => return None,
        };
        acc = acc << 6 | v as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

pub fn hex(s: &str) -> Option<Vec<u8>> {
    let b = s.trim().as_bytes();
    let n = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    (b.len() % 2 == 0).then(|| b.chunks(2).map(|p| Some(n(p[0])? << 4 | n(p[1])?)).collect::<Option<Vec<u8>>>()).flatten()
}

/// An id, written as text or as a number.
pub fn id_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Percent-encodes all but letters, digits and `-_.~`.
pub fn escape(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// A part of a form: its name and its text, or a file with a name and a type.
pub enum Part<'a> {
    Text(&'a str),
    File(&'a str, &'a str, &'a [u8]),
}

/// A `multipart/form-data` body of text fields, and its content type.
pub fn form(fields: &[(&str, String)]) -> (String, Vec<u8>) {
    form_of(&fields.iter().map(|(n, v)| (*n, Part::Text(v))).collect::<Vec<_>>())
}

/// The same with files.
pub fn form_of(fields: &[(&str, Part)]) -> (String, Vec<u8>) {
    let mut edge = String::from("lite-form-boundary");
    let holds = |edge: &str| {
        fields.iter().any(|(_, p)| match p {
            Part::Text(t) => t.contains(edge),
            Part::File(_, _, b) => b.windows(edge.len()).any(|w| w == edge.as_bytes()),
        })
    };
    while holds(&edge) {
        edge.push('x');
    }
    let mut b = Vec::new();
    for (n, p) in fields {
        b.extend(format!("--{edge}\r\nContent-Disposition: form-data; name=\"{n}\"").as_bytes());
        match p {
            Part::Text(t) => b.extend(format!("\r\n\r\n{t}").as_bytes()),
            Part::File(name, mime, data) => {
                b.extend(format!("; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n").as_bytes());
                b.extend(*data);
            }
        }
        b.extend(b"\r\n");
    }
    b.extend(format!("--{edge}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={edge}"), b)
}

/// Bytes as standard base64.
pub fn to_base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { ABC[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}
