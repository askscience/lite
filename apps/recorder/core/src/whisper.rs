//! The desktop's Faster Whisper sidecar (`voice/whisper_server.py`), the
//! same speech-to-text the voice bar and Capture's editor use. Plugins have
//! no host route for it, so, like Capture, this talks to the sidecar on
//! loopback (`WHISPER_URL`, default `http://127.0.0.1:7789`):
//!
//! - `GET /health`: 200 once the model is loaded;
//! - `POST /stt/transcribe?lang=`: one block of 16 kHz mono s16le audio,
//!   answered with `{ text, words: [[word, start, end], ...] }`.
//!
//! Long audio goes in 30 s blocks with one second of overlap so a word cut
//! by a block edge is heard whole in the next block; times are moved back to
//! recording time and the overlap is removed ([`merge_block`]).
//!
//! A minimal blocking HTTP/1.1 client over a loopback TCP socket: no client
//! crate, and every call runs on a `spawn_blocking` thread.

use std::io::{Read, Write};
use std::time::Duration;

use crate::transcript::Word;

pub const SAMPLE_RATE: usize = 16_000;
const BLOCK_S: usize = 30;
const OVERLAP_S: usize = 1;

pub fn base_url() -> String {
    std::env::var("WHISPER_URL")
        .ok()
        .map(|u| u.trim().trim_end_matches('/').to_string())
        .filter(|u| !u.is_empty())
        .unwrap_or_else(|| "http://127.0.0.1:7789".into())
}

/// Is the sidecar up with its model loaded?
pub fn available() -> bool {
    request("GET", &format!("{}/health", base_url()), "", &[], Duration::from_secs(3)).is_ok()
}

/// Transcribe 16 kHz mono s16le audio. `progress` gets 0..1 after each block.
pub fn transcribe_pcm(pcm: &[u8], lang: Option<&str>, mut progress: impl FnMut(f32)) -> Result<Vec<Word>, String> {
    let total = pcm.len() / 2;
    let step = BLOCK_S * SAMPLE_RATE;
    let mut words: Vec<Word> = Vec::new();
    let mut start = 0usize;
    while start < total {
        let end = (start + step + OVERLAP_S * SAMPLE_RATE).min(total);
        let off = start as f64 / SAMPLE_RATE as f64;
        let block = post_block(&pcm[start * 2..end * 2], lang)?;
        merge_block(&mut words, block, off);
        start += step;
        progress((start.min(total) as f64 / total.max(1) as f64) as f32);
    }
    Ok(words)
}

fn post_block(block: &[u8], lang: Option<&str>) -> Result<Vec<Word>, String> {
    let mut url = format!("{}/stt/transcribe", base_url());
    if let Some(l) = lang.map(str::trim).filter(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphabetic() || c == '-')) {
        url.push_str(&format!("?lang={l}"));
    }
    let resp = request("POST", &url, "application/octet-stream", block, Duration::from_secs(600))?;
    let v: serde_json::Value = serde_json::from_slice(&resp).map_err(|e| format!("whisper: {e}"))?;
    Ok(v["words"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|w| Some((w.get(0)?.as_str()?.to_string(), w.get(1)?.as_f64()?, w.get(2)?.as_f64()?)))
                .collect()
        })
        .unwrap_or_default())
}

/// Letters and digits only, lower case: how two hearings of a word compare.
fn norm(w: &str) -> String {
    w.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// Append one block's words (block time) to `words` (recording time). The
/// start of a block repeats the end of the previous one: a word is dropped
/// when it starts before the last kept word ends, or when, near the block's
/// start, it repeats one of the last kept words or the end of one. (The
/// same rule as Capture's editor.)
pub fn merge_block(words: &mut Vec<Word>, block: Vec<Word>, off: f64) {
    let first_block = words.is_empty();
    let mut leading = true;
    for (w, a, b) in block {
        let (a, b) = (a + off, b + off);
        if words.last().is_some_and(|l| a < l.2 - 0.05) {
            continue;
        }
        if !first_block && leading && a < off + OVERLAP_S as f64 + 2.0 {
            let n = norm(&w);
            let repeats = !n.is_empty() && words.iter().rev().take(3).any(|(lw, _, _)| norm(lw).ends_with(&n));
            if repeats {
                continue;
            }
        }
        leading = false;
        words.push((w, a, b));
    }
}

fn request(method: &str, url: &str, content_type: &str, body: &[u8], timeout: Duration) -> Result<Vec<u8>, String> {
    let rest = url.strip_prefix("http://").ok_or_else(|| format!("{url}: only a local http:// sidecar is supported"))?;
    let (hostport, path) = rest.split_once('/').map(|(h, p)| (h, format!("/{p}"))).unwrap_or((rest, "/".into()));
    let addr = std::net::ToSocketAddrs::to_socket_addrs(hostport)
        .map_err(|e| format!("{hostport}: {e}"))?
        .next()
        .ok_or_else(|| format!("{hostport}: no address"))?;
    let mut s = std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|_| "the speech recognition service is not running".to_string())?;
    s.set_read_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    s.set_write_timeout(Some(timeout)).map_err(|e| e.to_string())?;
    let ct = if content_type.is_empty() { String::new() } else { format!("Content-Type: {content_type}\r\n") };
    write!(s, "{method} {path} HTTP/1.1\r\nHost: {hostport}\r\n{ct}Content-Length: {}\r\nConnection: close\r\n\r\n", body.len())
        .map_err(|e| e.to_string())?;
    s.write_all(body).map_err(|e| e.to_string())?;
    let mut resp = Vec::new();
    s.read_to_end(&mut resp).map_err(|e| e.to_string())?;
    let split = resp.windows(4).position(|w| w == b"\r\n\r\n").ok_or_else(|| format!("{hostport}: malformed reply"))?;
    let head = String::from_utf8_lossy(&resp[..split]).to_string();
    let payload = &resp[split + 4..];
    let status = head.lines().next().unwrap_or("").to_string();
    let body = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") { dechunk(payload) } else { payload.to_vec() };
    if !(status.starts_with("HTTP/1.1 200") || status.starts_with("HTTP/1.0 200")) {
        let detail = String::from_utf8_lossy(&body[..body.len().min(300)]).to_string();
        return Err(format!("the speech recognition service answered {status}: {detail}"));
    }
    Ok(body)
}

/// Undo `Transfer-Encoding: chunked`.
fn dechunk(mut rest: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(eol) = rest.windows(2).position(|w| w == b"\r\n") {
        let len = std::str::from_utf8(&rest[..eol])
            .ok()
            .and_then(|l| usize::from_str_radix(l.split(';').next().unwrap_or("").trim(), 16).ok())
            .unwrap_or(0);
        if len == 0 {
            break;
        }
        let start = eol + 2;
        let end = (start + len).min(rest.len());
        out.extend_from_slice(&rest[start..end]);
        rest = rest.get(end + 2..).unwrap_or(&[]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(t: &str, a: f64, b: f64) -> Word {
        (t.into(), a, b)
    }

    #[test]
    fn a_word_cut_by_the_block_edge_is_kept_once() {
        let mut words = vec![w(" e", 29.75, 30.01), w(" trasporti.", 30.01, 30.69)];
        merge_block(&mut words, vec![w(" Sporti.", 1.38, 2.14), w(" Nella", 2.6, 2.72)], 30.0);
        let text: Vec<&str> = words.iter().map(|x| x.0.trim()).collect();
        assert_eq!(text, ["e", "trasporti.", "Nella"]);
    }

    #[test]
    fn chunked_replies_are_joined() {
        assert_eq!(dechunk(b"3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n"), b"abcde");
    }

    #[test]
    fn a_closed_port_is_a_clear_error() {
        let r = request("GET", "http://127.0.0.1:9/health", "", &[], Duration::from_millis(200));
        assert!(r.is_err());
        assert!(request("GET", "https://x/health", "", &[], Duration::from_millis(10)).is_err());
    }
}
