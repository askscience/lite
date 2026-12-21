//! Read-only probes over the daemon's LocalAPI socket.
//!
//! Status polling must be cheap (the netbook is the baseline), so reads do
//! not spawn the `tailscale` CLI: one HTTP/1.0 `GET` over the unix socket
//! costs microseconds. Only `GET` is used here; every change goes through the
//! CLI, which owns the LocalAPI's write protocol.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use serde_json::Value;

use crate::types::ServeRoute;

/// GET `path` (e.g. `/localapi/v0/status`) and return the JSON body.
pub fn get(socket: &Path, path: &str) -> Result<Value, String> {
    let mut stream = UnixStream::connect(socket).map_err(|e| format!("connect: {e}"))?;
    let timeout = Some(Duration::from_secs(3));
    let _ = stream.set_read_timeout(timeout);
    let _ = stream.set_write_timeout(timeout);
    let request = format!("GET {path} HTTP/1.0\r\nHost: local-tailscaled.sock\r\n\r\n");
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("write: {e}"))?;
    let mut raw = Vec::new();
    stream
        .take(4 * 1024 * 1024)
        .read_to_end(&mut raw)
        .map_err(|e| format!("read: {e}"))?;
    let body = parse_response(&raw)?;
    serde_json::from_slice(&body).map_err(|e| format!("json: {e}"))
}

/// Split an HTTP/1.x response into status and body; error unless 200.
fn parse_response(raw: &[u8]) -> Result<Vec<u8>, String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or("truncated response")?;
    let head = String::from_utf8_lossy(&raw[..split]);
    let body = &raw[split + 4..];
    let mut lines = head.lines();
    let code = lines
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|c| c.parse::<u16>().ok())
        .ok_or("bad status line")?;
    let chunked = lines.any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("transfer-encoding:") && l.contains("chunked")
    });
    let body = if chunked { dechunk(body)? } else { body.to_vec() };
    if code != 200 {
        return Err(format!(
            "HTTP {code}: {}",
            String::from_utf8_lossy(&body).trim()
        ));
    }
    Ok(body)
}

fn dechunk(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let end = data
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("bad chunk")?;
        let size_text = String::from_utf8_lossy(&data[..end]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| "bad chunk size")?;
        data = &data[end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if data.len() < size {
            return Err("short chunk".into());
        }
        out.extend_from_slice(&data[..size]);
        data = data.get(size + 2..).unwrap_or(&[]);
    }
}

/// `tailscaled` answers on `socket`.
pub fn alive(socket: &Path) -> bool {
    status(socket).is_ok()
}

/// `/localapi/v0/status` without the peer list (a few KB instead of tens).
pub fn status(socket: &Path) -> Result<Value, String> {
    get(socket, "/localapi/v0/status?peers=false")
}

pub fn serve_config(socket: &Path) -> Result<Value, String> {
    get(socket, "/localapi/v0/serve-config")
}

pub fn prefs(socket: &Path) -> Result<Value, String> {
    get(socket, "/localapi/v0/prefs")
}

/// The fields of `status` the assistant uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NodeInfo {
    pub backend_state: String,
    pub auth_url: Option<String>,
    pub machine: Option<String>,
    pub dns_name: Option<String>,
    pub tailnet: Option<String>,
    pub https_allowed: bool,
    pub funnel_allowed: bool,
    pub version: Option<String>,
}

pub fn parse_status(v: &Value) -> NodeInfo {
    let text = |v: Option<&Value>| {
        v.and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let me = v.get("Self");
    // Node capabilities: `CapMap` keys on current daemons, the older
    // `Capabilities` list as a fallback.
    let mut caps: Vec<String> = Vec::new();
    if let Some(map) = me.and_then(|s| s.get("CapMap")).and_then(Value::as_object) {
        caps.extend(map.keys().cloned());
    }
    if let Some(list) = me.and_then(|s| s.get("Capabilities")).and_then(Value::as_array) {
        caps.extend(list.iter().filter_map(Value::as_str).map(str::to_string));
    }
    let has = |name: &str| caps.iter().any(|c| c == name);
    NodeInfo {
        backend_state: text(v.get("BackendState")).unwrap_or_default(),
        auth_url: text(v.get("AuthURL")),
        machine: text(me.and_then(|s| s.get("HostName"))),
        dns_name: text(me.and_then(|s| s.get("DNSName")))
            .map(|n| n.trim_end_matches('.').to_string())
            .filter(|n| !n.is_empty()),
        tailnet: text(v.get("CurrentTailnet").and_then(|t| t.get("Name"))),
        https_allowed: has("https"),
        funnel_allowed: has("funnel"),
        version: text(v.get("Version")),
    }
}

/// Flatten a serve config (`Web` handlers + `AllowFunnel`) into routes.
pub fn parse_serve_config(v: &Value) -> Vec<ServeRoute> {
    let mut routes = Vec::new();
    let funnel = v.get("AllowFunnel").and_then(Value::as_object);
    if let Some(web) = v.get("Web").and_then(Value::as_object) {
        for (host_port, server) in web {
            let port = host_port
                .rsplit_once(':')
                .and_then(|(_, p)| p.parse::<u16>().ok())
                .unwrap_or(443);
            let public = funnel
                .and_then(|f| f.get(host_port))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            if let Some(handlers) = server.get("Handlers").and_then(Value::as_object) {
                for (path, handler) in handlers {
                    let proxy = handler
                        .get("Proxy")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    routes.push(ServeRoute {
                        https_port: port,
                        path: path.clone(),
                        proxy,
                        funnel: public,
                    });
                }
            }
        }
    }
    routes.sort_by(|a, b| (a.https_port, &a.path).cmp(&(b.https_port, &b.path)));
    routes
}

/// The daemon's operator user name (`OperatorUser` pref), if any.
pub fn parse_operator(v: &Value) -> Option<String> {
    v.get("OperatorUser")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// `http://127.0.0.1:8080`, `127.0.0.1:8080` and `localhost:8080` all name
/// the same local target; compare them by port and loopback host.
pub fn same_target(a: &str, b: &str) -> bool {
    fn norm(s: &str) -> String {
        let s = s.trim();
        let s = s
            .strip_prefix("http://")
            .unwrap_or(s)
            .trim_end_matches('/');
        let s = s.replace("localhost:", "127.0.0.1:");
        if s.chars().all(|c| c.is_ascii_digit()) {
            format!("127.0.0.1:{s}")
        } else {
            s
        }
    }
    norm(a) == norm(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_status_fields() {
        let v = json!({
            "BackendState": "Running",
            "AuthURL": "",
            "Version": "1.106.6-t",
            "CurrentTailnet": {"Name": "me@example.com", "MagicDNSSuffix": "tail1.ts.net"},
            "Self": {
                "HostName": "box",
                "DNSName": "box.tail1.ts.net.",
                "CapMap": {"https": null, "funnel": null, "ssh-env-vars": null}
            }
        });
        let n = parse_status(&v);
        assert_eq!(n.backend_state, "Running");
        assert_eq!(n.auth_url, None);
        assert_eq!(n.machine.as_deref(), Some("box"));
        assert_eq!(n.dns_name.as_deref(), Some("box.tail1.ts.net"));
        assert_eq!(n.tailnet.as_deref(), Some("me@example.com"));
        assert!(n.https_allowed && n.funnel_allowed);
    }

    #[test]
    fn needs_login_status_has_auth_url_and_no_caps() {
        let v = json!({
            "BackendState": "NeedsLogin",
            "AuthURL": "https://login.tailscale.com/a/abc123",
            "Self": {"HostName": "box", "DNSName": "", "Capabilities": ["https"]}
        });
        let n = parse_status(&v);
        assert_eq!(n.auth_url.as_deref(), Some("https://login.tailscale.com/a/abc123"));
        assert_eq!(n.dns_name, None);
        assert!(n.https_allowed);
        assert!(!n.funnel_allowed);
    }

    #[test]
    fn flattens_serve_config() {
        let v = json!({
            "TCP": {"443": {"HTTPS": true}, "8443": {"HTTPS": true}},
            "Web": {
                "box.ts.net:443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:8080"}}},
                "box.ts.net:8443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:4000"}}}
            },
            "AllowFunnel": {"box.ts.net:443": true}
        });
        let r = parse_serve_config(&v);
        assert_eq!(r.len(), 2);
        assert_eq!(r[0].https_port, 443);
        assert!(r[0].funnel);
        assert_eq!(r[1].https_port, 8443);
        assert!(!r[1].funnel);
        assert!(parse_serve_config(&json!({})).is_empty());
    }

    #[test]
    fn compares_targets() {
        assert!(same_target("http://127.0.0.1:8080", "127.0.0.1:8080"));
        assert!(same_target("http://localhost:8080/", "8080"));
        assert!(!same_target("http://127.0.0.1:8080", "127.0.0.1:8081"));
    }

    #[test]
    fn parses_http_responses() {
        let ok = b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n{\"a\":1}";
        assert_eq!(parse_response(ok).unwrap(), b"{\"a\":1}");
        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n4\r\n\":1}\r\n0\r\n\r\n";
        assert_eq!(parse_response(chunked).unwrap(), b"{\"a\":1}");
        let denied = b"HTTP/1.0 403 Forbidden\r\n\r\naccess denied";
        assert!(parse_response(denied).unwrap_err().contains("403"));
        assert!(parse_response(b"garbage").is_err());
    }

    #[test]
    fn operator_pref() {
        assert_eq!(parse_operator(&json!({"OperatorUser": "ann"})).as_deref(), Some("ann"));
        assert_eq!(parse_operator(&json!({"OperatorUser": ""})), None);
    }
}
