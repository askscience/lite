//! Signing in to a remote server (MCP's authorization, revision 2026-07-28:
//! OAuth 2.1 with PKCE), and the tokens that come of it.
//!
//! The user's browser does the signing in; Lite waits for it on this computer
//! only (`http://127.0.0.1:<port>/callback`). The app id comes from the user
//! when the service gave them one, else from the service's own registration
//! (RFC 7591). Not done: Client ID Metadata Documents, which need a public
//! address describing Lite.
//!
//! Tokens are in `~/.config/lite/mcp-tokens.json` (0600), one entry per
//! server, bound to its address and to the service that gave them.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::client::{McpError, Stop};
use crate::curl::{wait, Request};
use crate::servers::{config_dir, lock, write_private, How, UserServer};
use crate::url::{encode, pairs, Url};

/// How long the browser gets.
const PATIENCE: Duration = Duration::from_secs(300);

fn file() -> PathBuf {
    config_dir().join("mcp-tokens.json")
}

fn load() -> Value {
    std::fs::read(file()).ok().and_then(|t| serde_json::from_slice(&t).ok()).filter(Value::is_object).unwrap_or_else(|| json!({}))
}

fn change(id: &str, f: impl FnOnce(&mut Value)) {
    let Ok(_lock) = lock("mcp-tokens") else { return };
    let mut v = load();
    f(&mut v[id]);
    if v[id].is_null() {
        if let Some(o) = v.as_object_mut() {
            o.remove(id);
        }
    }
    let _ = write_private(&file(), v.to_string().as_bytes());
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// The token of server `id`, if it was given for this address.
pub fn access(id: &str, url: &str) -> Option<String> {
    let v = load();
    let e = &v[id];
    let u = Url::parse(url).ok()?;
    (e["url"] == u.text()).then(|| e["access"].as_str().unwrap_or("").to_string()).filter(|t| !t.is_empty())
}

/// Every secret kept for `id`.
pub(crate) fn secrets(id: &str) -> Vec<String> {
    let v = load();
    ["access", "refresh", "client_secret"].iter().filter_map(|k| v[id][*k].as_str().map(str::to_string)).collect()
}

/// Signs out: forgets the tokens of `id`.
pub fn forget(id: &str) {
    if file().exists() {
        change(id, |e| *e = Value::Null);
    }
}

/// Keeps what a refusal asked for, for the next sign-in.
pub(crate) fn note_challenge(id: &str, url: &Url, challenge: &str) {
    if id.is_empty() {
        return;
    }
    change(id, |e| {
        if e["url"] != url.text() {
            *e = json!({"url": url.text()});
        }
        e["challenge"] = json!(challenge.chars().take(2000).collect::<String>());
    });
}

/// A parameter of a `WWW-Authenticate: Bearer` header.
pub(crate) fn challenge(header: &str, key: &str) -> Option<String> {
    let rest = header.trim_start();
    let mut s = rest.get(..7).filter(|b| b.eq_ignore_ascii_case("bearer ")).map(|_| &rest[7..])?;
    loop {
        s = s.trim_start_matches([' ', ',', '\t']);
        let (k, v) = s.split_once('=')?;
        let (value, next) = match v.trim_start().strip_prefix('"') {
            Some(q) => {
                let mut out = String::new();
                let mut it = q.char_indices();
                let end = loop {
                    match it.next()? {
                        (i, '"') => break i + 1,
                        (_, '\\') => out.push(it.next()?.1),
                        (_, c) => out.push(c),
                    }
                };
                (out, &q[end..])
            }
            None => {
                let end = v.find([',', ' ']).unwrap_or(v.len());
                (v[..end].to_string(), &v[end..])
            }
        };
        if k.trim().eq_ignore_ascii_case(key) {
            return Some(value);
        }
        s = next;
    }
}

/// Base64; `url`: the URL alphabet without padding.
pub(crate) fn base64(data: &[u8], url: bool) -> String {
    let abc: &[u8; 64] = if url { b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_" } else { b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/" };
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                out.push(abc[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else if !url {
                out.push('=');
            }
        }
    }
    out
}

fn random() -> Result<String, McpError> {
    let mut b = [0u8; 32];
    std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).map_err(McpError::Io)?;
    Ok(base64(&b, true))
}

fn refused(what: &str) -> McpError {
    McpError::Protocol(format!("sign-in: {what}"))
}

/// One request to the service: JSON back, and the status.
fn fetch(url: &Url, method: &'static str, headers: Vec<(String, String)>, body: Option<String>, stop: Stop) -> Result<(u16, Value), McpError> {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut headers = headers;
    headers.push(("Accept".into(), "application/json".into()));
    let r = Request { url, method, headers, body, plain_ok: false, open: false }.send(deadline, stop)?;
    let status = r.status;
    let body = r.body(deadline, stop)?;
    Ok((status, serde_json::from_slice(&body).unwrap_or(Value::Null)))
}

/// The first of `urls` that answers with a JSON object.
fn first(urls: &[Url], stop: Stop) -> Result<Option<Value>, McpError> {
    for u in urls {
        match fetch(u, "GET", Vec::new(), None, stop) {
            Ok((200, v)) if v.is_object() => return Ok(Some(v)),
            Err(McpError::Stopped) => return Err(McpError::Stopped),
            _ => {}
        }
    }
    Ok(None)
}

/// Where a service describes itself, given its issuer.
fn metadata_urls(issuer: &Url) -> Vec<Url> {
    let path = issuer.path.trim_end_matches('/');
    let mut v = vec![issuer.with_path(&format!("/.well-known/oauth-authorization-server{path}")), issuer.with_path(&format!("/.well-known/openid-configuration{path}"))];
    if !path.is_empty() {
        v.push(issuer.with_path(&format!("{path}/.well-known/openid-configuration")));
    }
    v
}

/// Whether the resource a server's metadata names is the server.
fn covers(resource: &str, server: &Url) -> bool {
    let Ok(r) = Url::parse(resource) else { return false };
    let base = r.path.trim_end_matches('/');
    r.origin() == server.origin() && (server.path == r.path || server.path.starts_with(&format!("{base}/")) || server.path == base)
}

fn union(a: &str, b: &str) -> String {
    let mut v: Vec<&str> = Vec::new();
    for s in a.split_whitespace().chain(b.split_whitespace()) {
        if !v.contains(&s) {
            v.push(s);
        }
    }
    v.join(" ")
}

fn list<'a>(v: &'a Value, k: &str) -> Vec<&'a str> {
    v[k].as_array().map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default()
}

/// Signs in to `s`: `open` shows an address in the user's browser, `page` is
/// what the browser says at the end. Blocks until the user is done, gives up
/// or `stop`.
pub fn sign_in(s: &UserServer, open: &dyn Fn(&str), page: &str, stop: Stop) -> Result<(), McpError> {
    let How::Remote { url, client_id, client_secret, .. } = &s.how else { return Err(McpError::Address) };
    let server = Url::parse(url)?;
    server.check(false)?;
    // What the server asks for: now, or when it last refused a call.
    let probe = Request {
        url: &server,
        method: "POST",
        headers: vec![("Accept".into(), "application/json, text/event-stream".into()), ("Content-Type".into(), "application/json".into())],
        body: Some(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "lite", "version": env!("CARGO_PKG_VERSION")}}}).to_string()),
        plain_ok: false,
        open: false,
    }
    .send(Instant::now() + Duration::from_secs(20), stop)?;
    let kept = load()[&s.id].clone();
    let noted = if kept["url"] == server.text() { kept["challenge"].as_str().unwrap_or("").to_string() } else { String::new() };
    let asked = probe.header("www-authenticate").filter(|_| probe.status == 401).map(str::to_string).unwrap_or_else(|| noted.clone());
    drop(probe);

    let mut places = Vec::new();
    if let Some(u) = challenge(&asked, "resource_metadata") {
        places.push(Url::parse(&u)?);
    } else {
        let path = server.path.trim_end_matches('/');
        places.push(server.with_path(&format!("/.well-known/oauth-protected-resource{path}")));
        if !path.is_empty() {
            places.push(server.with_path("/.well-known/oauth-protected-resource"));
        }
    }
    let meta = first(&places, stop)?;
    let (issuer, resource) = match &meta {
        Some(m) => {
            let r = m["resource"].as_str().unwrap_or("");
            if !covers(r, &server) {
                return Err(refused("the server describes another address"));
            }
            (list(m, "authorization_servers").first().map(|s| s.to_string()).ok_or_else(|| refused("no service named"))?, r.to_string())
        }
        // Servers of an older revision are their own service.
        None => (server.origin(), server.text()),
    };
    let service = first(&metadata_urls(&Url::parse(&issuer)?), stop)?.ok_or_else(|| refused("the service does not describe itself"))?;
    if service["issuer"].as_str() != Some(issuer.as_str()) {
        return Err(refused("the service is not who it says"));
    }
    if !list(&service, "code_challenge_methods_supported").contains(&"S256") {
        return Err(refused("the service lacks PKCE"));
    }
    let endpoint = |k: &str| -> Result<Url, McpError> {
        let u = Url::parse(service[k].as_str().ok_or_else(|| refused("the service lacks an address"))?)?;
        u.check(false).map(|_| u)
    };
    let (authorize, token_url) = (endpoint("authorization_endpoint")?, endpoint("token_endpoint")?);

    let mut scope = challenge(&asked, "scope").or_else(|| meta.as_ref().map(|m| list(m, "scopes_supported").join(" "))).unwrap_or_default();
    // More rights than last time: those of both.
    scope = union(&scope, &challenge(&noted, "scope").unwrap_or_default());
    if kept["issuer"] == issuer.as_str() {
        scope = union(kept["scope"].as_str().unwrap_or(""), &scope);
    }
    if !scope.is_empty() && list(&service, "scopes_supported").contains(&"offline_access") {
        scope = union(&scope, "offline_access");
    }

    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(McpError::Io)?;
    let back = format!("http://127.0.0.1:{}/callback", listener.local_addr().map_err(McpError::Io)?.port());
    let methods = list(&service, "token_endpoint_auth_methods_supported");
    let (id, secret) = if !client_id.is_empty() {
        (client_id.clone(), client_secret.clone())
    } else if service["registration_endpoint"].is_string() {
        let mut body = json!({
            "client_name": "Lite",
            "application_type": "native",
            "redirect_uris": [back],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": if methods.is_empty() || methods.contains(&"none") { "none" } else { methods[0] },
        });
        if !scope.is_empty() {
            body["scope"] = json!(scope);
        }
        let (status, v) = fetch(&endpoint("registration_endpoint")?, "POST", vec![("Content-Type".into(), "application/json".into())], Some(body.to_string()), stop)?;
        let id = v["client_id"].as_str().filter(|_| status < 300).ok_or(McpError::ClientId)?;
        (id.to_string(), v["client_secret"].as_str().unwrap_or("").to_string())
    } else {
        return Err(McpError::ClientId);
    };

    let (verifier, state) = (random()?, random()?);
    let mut q = vec![
        ("response_type", "code".to_string()),
        ("client_id", id.clone()),
        ("redirect_uri", back.clone()),
        ("state", state.clone()),
        ("code_challenge", base64(&Sha256::digest(verifier.as_bytes()), true)),
        ("code_challenge_method", "S256".into()),
        ("resource", resource.clone()),
    ];
    if !scope.is_empty() {
        q.push(("scope", scope.clone()));
    }
    let sep = if authorize.query.is_empty() { '?' } else { '&' };
    open(&format!("{}{sep}{}", authorize.text(), form(&q)));
    let answer = listen(&listener, &state, page, stop)?;
    let get = |k: &str| answer.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
    match get("iss") {
        Some(i) if i != issuer => return Err(refused("the answer came from another service")),
        None if service["authorization_response_iss_parameter_supported"] == true => return Err(refused("the answer does not name its service")),
        _ => {}
    }
    let code = get("code").ok_or_else(|| refused("not allowed"))?;
    let basic = !secret.is_empty() && (methods.is_empty() || methods.contains(&"client_secret_basic"));
    let grant = [("grant_type", "authorization_code".to_string()), ("code", code.to_string()), ("redirect_uri", back), ("code_verifier", verifier), ("resource", resource.clone())];
    let t = token(&token_url, &id, &secret, basic, &grant, stop)?;
    change(&s.id, |e| {
        *e = json!({
            "url": server.text(), "issuer": issuer, "token_url": token_url.text(), "resource": resource,
            "client_id": id, "client_secret": secret, "basic": basic,
            "scope": t["scope"].as_str().unwrap_or(&scope),
        });
        keep(e, &t);
    });
    Ok(())
}

fn form(q: &[(&str, String)]) -> String {
    q.iter().map(|(k, v)| format!("{k}={}", encode(v))).collect::<Vec<_>>().join("&")
}

fn keep(e: &mut Value, t: &Value) {
    e["access"] = t["access_token"].clone();
    if t["refresh_token"].is_string() {
        e["refresh"] = t["refresh_token"].clone();
    }
    e["expires"] = json!(t["expires_in"].as_u64().map(|s| now() + s));
}

fn token(url: &Url, id: &str, secret: &str, basic: bool, grant: &[(&str, String)], stop: Stop) -> Result<Value, McpError> {
    let mut q = grant.to_vec();
    let mut headers = vec![("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string())];
    if basic {
        headers.push(("Authorization".into(), format!("Basic {}", base64(format!("{}:{}", encode(id), encode(secret)).as_bytes(), false))));
    } else {
        q.push(("client_id", id.to_string()));
        if !secret.is_empty() {
            q.push(("client_secret", secret.to_string()));
        }
    }
    let (status, v) = fetch(url, "POST", headers, Some(form(&q)), stop)?;
    let good = status == 200 && v["access_token"].is_string() && v["token_type"].as_str().map_or(true, |t| t.eq_ignore_ascii_case("bearer"));
    if good { Ok(v) } else { Err(refused("the service gave no token")) }
}

/// A new token for `id` when `old` no longer does.
pub(crate) fn refresh(id: &str, url: &Url, old: &str, deadline: Instant, stop: Stop) -> Option<String> {
    let _ = deadline;
    if old.is_empty() {
        return None;
    }
    let _lock = lock("mcp-tokens").ok()?;
    let mut v = load();
    let e = &mut v[id];
    if e["url"] != url.text() {
        return None;
    }
    // Another process was quicker.
    if let Some(t) = e["access"].as_str().filter(|t| *t != old) {
        return Some(t.to_string());
    }
    let s = |k: &str| e[k].as_str().unwrap_or("").to_string();
    let grant = [("grant_type", "refresh_token".to_string()), ("refresh_token", Some(s("refresh")).filter(|r| !r.is_empty())?), ("resource", s("resource"))];
    let t = token(&Url::parse(&s("token_url")).ok()?, &s("client_id"), &s("client_secret"), e["basic"] == true, &grant, stop).ok()?;
    keep(e, &t);
    let access = e["access"].as_str()?.to_string();
    let _ = write_private(&file(), v.to_string().as_bytes());
    Some(access)
}

/// Waits for the browser to come back with our `state`.
fn listen(l: &TcpListener, state: &str, page: &str, stop: Stop) -> Result<Vec<(String, String)>, McpError> {
    let deadline = Instant::now() + PATIENCE;
    loop {
        if !wait(l, false, deadline, stop)? {
            continue;
        }
        let Ok((mut c, _)) = l.accept() else { continue };
        let _ = c.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = c.set_write_timeout(Some(Duration::from_secs(2)));
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        while buf.len() < 16 << 10 && !buf.windows(4).any(|w| w == b"\r\n\r\n") {
            match c.read(&mut chunk) {
                Ok(n @ 1..) => buf.extend_from_slice(&chunk[..n]),
                _ => break,
            }
        }
        let line = String::from_utf8_lossy(&buf).lines().next().unwrap_or("").to_string();
        let target = line.strip_prefix("GET ").and_then(|l| l.split(' ').next()).unwrap_or("");
        let q = target.strip_prefix("/callback?").map(pairs);
        let ours = q.filter(|q| q.iter().any(|(k, v)| k == "state" && v == state));
        let (status, text) = if ours.is_some() { ("200 OK", page) } else { ("404 Not Found", "") };
        let text: String = text.chars().map(|c| match c { '<' => "&lt;".to_string(), '&' => "&amp;".into(), c => c.to_string() }).collect();
        let body = format!("<!doctype html><meta charset=utf-8><title>Lite</title><body style=\"font:18px sans-serif;display:grid;place-items:center;height:90vh\">{text}");
        let _ = write!(c, "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}", body.len());
        if let Some(q) = ours {
            return Ok(q);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenges_are_read() {
        let h = r#"Bearer error="insufficient_scope", scope="a b", resource_metadata="https://h/x?y=1,2", n=3"#;
        assert_eq!(challenge(h, "scope").as_deref(), Some("a b"));
        assert_eq!(challenge(h, "resource_metadata").as_deref(), Some("https://h/x?y=1,2"));
        assert_eq!(challenge(h, "n").as_deref(), Some("3"));
        assert_eq!(challenge(h, "nope"), None);
        assert_eq!(challenge("Basic realm=\"x\"", "realm"), None);
        assert_eq!(challenge("Bearer", "x"), None);
        assert_eq!(challenge("é", "x"), None);
    }

    #[test]
    fn base64_and_pkce() {
        assert_eq!(base64(b"a", false), "YQ==");
        assert_eq!(base64(b"ab", false), "YWI=");
        // RFC 7636, appendix B.
        assert_eq!(base64(&Sha256::digest(b"dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"), true), "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
    }

    #[test]
    fn places_and_resources() {
        let t = |s: &str| metadata_urls(&Url::parse(s).unwrap()).iter().map(Url::text).collect::<Vec<_>>();
        assert_eq!(t("https://a.example"), ["https://a.example/.well-known/oauth-authorization-server", "https://a.example/.well-known/openid-configuration"]);
        assert_eq!(t("https://a.example/t1"), ["https://a.example/.well-known/oauth-authorization-server/t1", "https://a.example/.well-known/openid-configuration/t1", "https://a.example/t1/.well-known/openid-configuration"]);
        let s = Url::parse("https://h/mcp").unwrap();
        assert!(covers("https://h/mcp", &s) && covers("https://h", &s) && covers("https://h/", &s));
        assert!(!covers("https://h/mc", &s) && !covers("https://evil/mcp", &s) && !covers("", &s));
        assert_eq!(union("a b", "b c"), "a b c");
    }
}
