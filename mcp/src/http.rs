//! Remote servers: MCP's streamable HTTP, in its stateless revision and the
//! older ones with a session, and the first revision's HTTP with SSE.
//!
//! Every message is one POST ([`crate::curl`]); the answer is JSON or a short
//! event stream. Only the oldest transport keeps a stream open.
//!
//! Not done: taking up again a stream that broke off before its answer
//! (`Last-Event-ID`); the call fails and can be made again.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::client::{era_of, Era, McpError, Stop, ToolInfo};
use crate::curl::{Request, Response, MAX_BODY};
use crate::jsonrpc::{self, METHOD_NOT_FOUND};
use crate::servers::{How, UserServer};
use crate::signin;
use crate::url::Url;
use crate::MODERN_VERSION;

pub struct Http {
    id: String,
    url: Url,
    headers: Vec<(String, String)>,
    /// The user's own token, else the one from signing in.
    token: String,
    own_token: bool,
    plain_ok: bool,
    session: Option<String>,
    version: String,
    /// The oldest transport: its open stream and where to post.
    stream: Option<(Response, Url)>,
    /// Arguments that go into headers too (`x-mcp-header`), per tool.
    mirrored: HashMap<String, Vec<(String, Vec<String>)>>,
}

impl Http {
    pub fn new(s: &UserServer) -> Result<Http, McpError> {
        let How::Remote { url, headers, token, .. } = &s.how else { return Err(McpError::Address) };
        let own_token = !token.is_empty() || headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
        Ok(Http {
            id: s.id.clone(),
            url: Url::parse(url)?,
            headers: headers.iter().filter(|(k, _)| !k.trim().is_empty()).cloned().collect(),
            token: if own_token { token.clone() } else { signin::access(&s.id, url).unwrap_or_default() },
            own_token,
            plain_ok: s.ok == s.print(),
            session: None,
            version: String::new(),
            stream: None,
            mirrored: HashMap::new(),
        })
    }

    pub(crate) fn version(&mut self, v: &str) {
        self.version = v.to_string();
    }

    fn request(&self, url: &Url, method: &'static str, body: Option<&Value>, extra: Vec<(String, String)>, deadline: Instant, stop: Stop) -> Result<Response, McpError> {
        let mut headers = vec![("Accept".to_string(), if method == "GET" { "text/event-stream" } else { "application/json, text/event-stream" }.to_string())];
        if body.is_some() {
            headers.push(("Content-Type".into(), "application/json".into()));
        }
        if let Some(s) = &self.session {
            headers.push(("Mcp-Session-Id".into(), s.clone()));
        }
        headers.extend(extra);
        if !self.token.is_empty() {
            headers.push(("Authorization".into(), format!("Bearer {}", self.token)));
        }
        headers.extend(self.headers.iter().cloned());
        Request { url, method, headers, body: body.map(Value::to_string), plain_ok: self.plain_ok, open: method == "GET" }.send(deadline, stop)
    }

    fn version_header(&self, v: &str) -> Vec<(String, String)> {
        if v.is_empty() { Vec::new() } else { vec![("MCP-Protocol-Version".into(), v.to_string())] }
    }

    /// The headers of revision 2026-07-28 for one request.
    fn modern_headers(&self, msg: &Value) -> Vec<(String, String)> {
        let mut h = self.version_header(MODERN_VERSION);
        h.push(("Mcp-Method".into(), msg["method"].as_str().unwrap_or("").into()));
        if msg["method"] == "tools/call" {
            let name = msg["params"]["name"].as_str().unwrap_or("");
            h.push(("Mcp-Name".into(), header_value(name)));
            for (header, path) in self.mirrored.get(name).into_iter().flatten() {
                let v = path.iter().fold(&msg["params"]["arguments"], |v, k| &v[k.as_str()]);
                let text = match v {
                    Value::String(s) => header_value(s),
                    Value::Bool(_) | Value::Number(_) => v.to_string(),
                    _ => continue,
                };
                h.push((format!("Mcp-Param-{header}"), text));
            }
        }
        h
    }

    /// Posts `msg`; a refusal for a token that ran out is tried again once with
    /// a fresh one.
    fn post(&mut self, msg: &Value, modern: bool, deadline: Instant, stop: Stop) -> Result<Response, McpError> {
        let mut fresh = false;
        loop {
            let extra = if modern { self.modern_headers(msg) } else { self.version_header(&self.version) };
            let r = self.request(&self.url, "POST", Some(msg), extra, deadline, stop)?;
            if r.status == 401 && !self.own_token && !fresh {
                fresh = true;
                if let Some(t) = signin::refresh(&self.id, &self.url, &self.token, deadline, stop) {
                    self.token = t;
                    continue;
                }
            }
            self.wants_sign_in(&r)?;
            return Ok(r);
        }
    }

    fn wants_sign_in(&self, r: &Response) -> Result<(), McpError> {
        let challenge = r.header("www-authenticate").unwrap_or("");
        let more = r.status == 403 && signin::challenge(challenge, "error").as_deref() == Some("insufficient_scope");
        if r.status == 401 || more {
            if !self.own_token {
                signin::note_challenge(&self.id, &self.url, challenge);
            }
            return Err(McpError::SignIn);
        }
        Ok(())
    }

    /// Asks which revision it speaks, as the specification says: the newest
    /// first, whatever is not an answer of that revision means an older one.
    pub(crate) fn discover(&mut self, id: u64, msg: &Value, deadline: Instant, stop: Stop) -> Result<Era, McpError> {
        let r = self.post(msg, true, deadline, stop)?;
        if (300..400).contains(&r.status) {
            return Err(McpError::Http(r.status));
        }
        match answer(r, id, deadline, stop, &mut |_| {}) {
            Ok(v) => era_of(&v),
            Err(e @ (McpError::Stopped | McpError::Timeout(_) | McpError::TooLong | McpError::Unreachable(_))) => Err(e),
            Err(_) => Ok(Era::Legacy),
        }
    }

    /// Sends request `id` and returns its whole answer.
    pub(crate) fn exchange(&mut self, id: u64, msg: &Value, modern: bool, deadline: Instant, stop: Stop) -> Result<Value, McpError> {
        if self.stream.is_some() {
            return self.old_exchange(id, msg, deadline, stop);
        }
        let r = self.post(msg, modern, deadline, stop)?;
        let hello = msg["method"] == "initialize";
        if hello {
            self.session = r.header("mcp-session-id").map(str::to_string);
        }
        let status = r.status;
        let mut asked = Vec::new();
        let a = answer(r, id, deadline, stop, &mut |v| asked.push(v));
        for v in asked {
            let _ = self.reply(&v, deadline, stop);
        }
        match a {
            // A server of the first revision has no POST here.
            Err(McpError::Http(400 | 404 | 405)) if hello => match self.old_stream(deadline, stop) {
                Ok(()) => self.old_exchange(id, msg, deadline, stop),
                Err(McpError::Closed) => Err(McpError::Http(status)),
                Err(e) => Err(e),
            },
            // The session ended there: the pool connects again.
            Err(McpError::Http(404)) if self.session.is_some() => Err(McpError::Closed),
            a => a,
        }
    }

    /// Answers a request of the server (ping) made while we wait.
    fn reply(&mut self, asked: &Value, deadline: Instant, stop: Stop) -> Result<(), McpError> {
        let id = &asked["id"];
        let v = if asked["method"] == "ping" { jsonrpc::result(id, json!({})) } else { jsonrpc::error(id, METHOD_NOT_FOUND, "Method not found") };
        self.tell(&v, deadline, stop)
    }

    /// Sends a message that has no answer.
    pub(crate) fn tell(&mut self, msg: &Value, deadline: Instant, stop: Stop) -> Result<(), McpError> {
        let deadline = deadline.min(Instant::now() + Duration::from_secs(15));
        let r = match &self.stream {
            Some((_, to)) => self.request(to, "POST", Some(msg), Vec::new(), deadline, stop)?,
            None => self.request(&self.url, "POST", Some(msg), self.version_header(&self.version), deadline, stop)?,
        };
        self.wants_sign_in(&r)?;
        if r.status < 300 { Ok(()) } else { Err(McpError::Http(r.status)) }
    }

    /// Opens the stream of the first revision and waits for the address to post to.
    fn old_stream(&mut self, deadline: Instant, stop: Stop) -> Result<(), McpError> {
        let mut r = self.request(&self.url, "GET", None, Vec::new(), deadline, stop)?;
        self.wants_sign_in(&r)?;
        if r.status != 200 || !r.is_sse() {
            return Err(McpError::Closed);
        }
        let deadline = deadline.min(Instant::now() + Duration::from_secs(15));
        match r.event(deadline, stop)? {
            Some((name, data)) if name == "endpoint" => {
                let to = self.url.join(data.trim())?;
                // The token is for this server only.
                if to.origin() != self.url.origin() {
                    return Err(McpError::Protocol("its messages go to another address".into()));
                }
                self.stream = Some((r, to));
                Ok(())
            }
            _ => Err(McpError::Closed),
        }
    }

    fn old_exchange(&mut self, id: u64, msg: &Value, deadline: Instant, stop: Stop) -> Result<Value, McpError> {
        self.tell(msg, deadline, stop)?;
        loop {
            let (r, _) = self.stream.as_mut().ok_or(McpError::Closed)?;
            let Some((_, data)) = r.event(deadline, stop)? else { return Err(McpError::Closed) };
            let Ok(v) = serde_json::from_str::<Value>(&data) else { continue };
            match kind(&v, id) {
                Kind::Answer => return Ok(v),
                Kind::Asked => self.reply(&v, deadline, stop)?,
                Kind::Other => {}
            }
        }
    }

    /// Remembers which arguments go into headers, and drops the tools whose
    /// marks are wrong (the specification: such a tool is left out).
    pub(crate) fn learn(&mut self, tools: &mut Vec<ToolInfo>) {
        self.mirrored.clear();
        tools.retain(|t| match marks(&t.input_schema) {
            Some(m) => {
                if !m.is_empty() {
                    self.mirrored.insert(t.name.clone(), m);
                }
                true
            }
            None => false,
        });
    }

    /// Ends a session, if there is one.
    pub(crate) fn end(&mut self) {
        self.stream = None;
        if self.session.is_some() {
            let _ = self.request(&self.url, "DELETE", None, self.version_header(&self.version), Instant::now() + Duration::from_secs(2), &crate::client::never);
            self.session = None;
        }
    }
}

enum Kind {
    Answer,
    Asked,
    Other,
}

fn kind(v: &Value, id: u64) -> Kind {
    if v.get("method").is_some() {
        if v.get("id").is_some_and(|i| !i.is_null()) { Kind::Asked } else { Kind::Other }
    } else if v.get("id").and_then(Value::as_u64) == Some(id) || v.get("error").is_some() && v.get("id").map_or(true, Value::is_null) {
        // An error without an id is about the one request of this POST.
        Kind::Answer
    } else {
        Kind::Other
    }
}

/// The answer to request `id` in what a POST returned.
fn answer(mut r: Response, id: u64, deadline: Instant, stop: Stop, asked: &mut dyn FnMut(Value)) -> Result<Value, McpError> {
    let status = r.status;
    if r.is_sse() && status < 300 {
        let mut read = 0;
        while let Some((_, data)) = r.event(deadline, stop)? {
            read += data.len();
            if read > MAX_BODY {
                return Err(McpError::TooLong);
            }
            let Ok(v) = serde_json::from_str::<Value>(&data) else { continue };
            match kind(&v, id) {
                Kind::Answer => return Ok(v),
                Kind::Asked => asked(v),
                Kind::Other => {}
            }
        }
        return Err(McpError::Closed);
    }
    let body = r.body(deadline, stop)?;
    match serde_json::from_slice::<Value>(&body) {
        Ok(v) if matches!(kind(&v, id), Kind::Answer) => Ok(v),
        // Old servers may answer with a batch.
        Ok(Value::Array(a)) => a.into_iter().find(|v| matches!(kind(v, id), Kind::Answer)).ok_or(McpError::Http(status)),
        _ if status < 300 => Err(McpError::Protocol("not an answer of an MCP server".into())),
        _ => Err(McpError::Http(status)),
    }
}

/// A value for a header; what a header cannot hold goes as base64.
fn header_value(s: &str) -> String {
    let plain = s.bytes().all(|b| (0x20..0x7f).contains(&b)) && s.trim() == s && !(s.starts_with("=?base64?") && s.ends_with("?="));
    if plain { s.to_string() } else { format!("=?base64?{}?=", signin::base64(s.as_bytes(), false)) }
}

/// The `x-mcp-header` marks of a schema: header name and path of properties.
/// `None` when one is not allowed.
fn marks(schema: &Value) -> Option<Vec<(String, Vec<String>)>> {
    fn walk(v: &Value, path: &mut Vec<String>, chain: bool, out: &mut Vec<(String, Vec<String>)>) -> bool {
        let Some(o) = v.as_object() else {
            return v.as_array().map_or(true, |a| a.iter().all(|v| walk(v, path, false, out)));
        };
        if let Some(h) = o.get("x-mcp-header") {
            let name = h.as_str().unwrap_or("");
            let token = !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b));
            let simple = matches!(o.get("type").and_then(Value::as_str), Some("string" | "integer" | "boolean"));
            if !token || !simple || !chain || path.is_empty() || out.iter().any(|(n, _)| n.eq_ignore_ascii_case(name)) {
                return false;
            }
            out.push((name.to_string(), path.clone()));
        }
        o.iter().all(|(k, v)| {
            if k == "properties" && chain {
                return v.as_object().map_or(true, |p| {
                    p.iter().all(|(name, v)| {
                        path.push(name.clone());
                        let ok = walk(v, path, true, out);
                        path.pop();
                        ok
                    })
                });
            }
            // Data, not schemas.
            matches!(k.as_str(), "default" | "const" | "enum" | "examples" | "x-mcp-header") || walk(v, path, false, out)
        })
    }
    let mut out = Vec::new();
    walk(schema, &mut Vec::new(), true, &mut out).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_values_and_marks() {
        assert_eq!(header_value("us-west1"), "us-west1");
        assert_eq!(header_value("Hello, 世界"), "=?base64?SGVsbG8sIOS4lueVjA==?=");
        assert_eq!(header_value(" a"), "=?base64?IGE=?=");
        assert_eq!(header_value("=?base64?x?="), "=?base64?PT9iYXNlNjQ/eD89?=");
        let ok = json!({"type": "object", "properties": {"r": {"type": "string", "x-mcp-header": "Region"}, "o": {"type": "object", "properties": {"n": {"type": "integer", "x-mcp-header": "N"}}}}});
        let mut m = marks(&ok).unwrap();
        m.sort();
        assert_eq!(m, [("N".to_string(), vec!["o".to_string(), "n".to_string()]), ("Region".to_string(), vec!["r".to_string()])]);
        for bad in [
            json!({"properties": {"a": {"type": "string", "x-mcp-header": ""}}}),
            json!({"properties": {"a": {"type": "string", "x-mcp-header": "A b"}}}),
            json!({"properties": {"a": {"type": "number", "x-mcp-header": "A"}}}),
            json!({"properties": {"a": {"type": "string", "x-mcp-header": "A"}, "b": {"type": "string", "x-mcp-header": "a"}}}),
            json!({"properties": {"a": {"type": "array", "items": {"type": "string", "x-mcp-header": "A"}}}}),
            json!({"oneOf": [{"properties": {"a": {"type": "string", "x-mcp-header": "A"}}}]}),
        ] {
            assert_eq!(marks(&bad), None, "{bad}");
        }
    }
}
