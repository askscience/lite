//! JSON-RPC 2.0 framing for MCP's stdio transport: one message per line,
//! UTF-8, no embedded newlines (serde_json never writes raw newlines).

use std::io::{self, BufRead, Read, Write};

use serde_json::{json, Value};

pub const PARSE_ERROR: i64 = -32700;
pub const INVALID_REQUEST: i64 = -32600;
pub const METHOD_NOT_FOUND: i64 = -32601;
pub const INVALID_PARAMS: i64 = -32602;
pub const INTERNAL_ERROR: i64 = -32603;

/// The longest line read; a longer one is dropped and answered as a parse error,
/// so a broken peer cannot make the process grow without bound.
pub const MAX_LINE: usize = 16 << 20;

/// What came in on one line.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    Message(Value),
    /// Not JSON, not UTF-8 or too long: the text of the parse error.
    Garbage(String),
}

/// Reads the next non-empty line. `None` at end of input.
pub fn read_line<R: BufRead>(r: &mut R, buf: &mut Vec<u8>) -> io::Result<Option<Incoming>> {
    read_line_max(r, buf, MAX_LINE)
}

/// The text of [`Incoming::Garbage`] for a line over the limit.
pub const TOO_LONG: &str = "message too long";

/// [`read_line`] with another limit for a line.
pub fn read_line_max<R: BufRead>(r: &mut R, buf: &mut Vec<u8>, max: usize) -> io::Result<Option<Incoming>> {
    loop {
        buf.clear();
        // What a long message needed is not kept for the next ones.
        buf.shrink_to(64 << 10);
        let n = Read::take(&mut *r, max as u64 + 1).read_until(b'\n', buf)?;
        if n == 0 {
            return Ok(None);
        }
        if buf.len() > max && buf.last() != Some(&b'\n') {
            // Skip the rest of the oversized line.
            let mut sink = Vec::new();
            loop {
                sink.clear();
                let m = Read::take(&mut *r, 1 << 16).read_until(b'\n', &mut sink)?;
                if m == 0 || sink.last() == Some(&b'\n') {
                    break;
                }
            }
            return Ok(Some(Incoming::Garbage(TOO_LONG.into())));
        }
        while matches!(buf.last(), Some(b'\n' | b'\r')) {
            buf.pop();
        }
        if buf.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        return Ok(Some(match serde_json::from_slice::<Value>(buf) {
            Ok(v) => Incoming::Message(v),
            Err(e) => Incoming::Garbage(e.to_string()),
        }));
    }
}

/// Writes one message and its newline, then flushes.
pub fn write_message<W: Write>(w: &mut W, msg: &Value) -> io::Result<()> {
    let mut line = serde_json::to_vec(msg).map_err(io::Error::other)?;
    line.push(b'\n');
    w.write_all(&line)?;
    w.flush()
}

pub fn request(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

pub fn notification(method: &str, params: Option<Value>) -> Value {
    match params {
        Some(p) => json!({ "jsonrpc": "2.0", "method": method, "params": p }),
        None => json!({ "jsonrpc": "2.0", "method": method }),
    }
}

pub fn result(id: &Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn error(id: &Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn lines_blank_lines_and_crlf() {
        let mut r = Cursor::new(b"\n{\"a\":1}\r\n  \nnot json\n{\"b\":2}".to_vec());
        let mut buf = Vec::new();
        assert_eq!(read_line(&mut r, &mut buf).unwrap(), Some(Incoming::Message(json!({"a":1}))));
        assert!(matches!(read_line(&mut r, &mut buf).unwrap(), Some(Incoming::Garbage(_))));
        // The last line has no newline: still a message.
        assert_eq!(read_line(&mut r, &mut buf).unwrap(), Some(Incoming::Message(json!({"b":2}))));
        assert_eq!(read_line(&mut r, &mut buf).unwrap(), None);
    }

    #[test]
    fn oversized_line_is_skipped() {
        let mut data = vec![b'x'; MAX_LINE + 10];
        data.extend_from_slice(b"\n{\"ok\":true}\n");
        let mut r = Cursor::new(data);
        let mut buf = Vec::new();
        assert_eq!(read_line(&mut r, &mut buf).unwrap(), Some(Incoming::Garbage("message too long".into())));
        assert_eq!(read_line(&mut r, &mut buf).unwrap(), Some(Incoming::Message(json!({"ok":true}))));
    }

    #[test]
    fn written_messages_are_one_line() {
        let mut out = Vec::new();
        write_message(&mut out, &json!({"text": "two\nlines"})).unwrap();
        assert_eq!(out.iter().filter(|b| **b == b'\n').count(), 1);
        assert!(out.ends_with(b"\n"));
    }
}
