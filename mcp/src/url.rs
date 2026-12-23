//! Addresses of remote servers: taken apart strictly, and which of them may
//! be reached without encryption.

use std::net::{IpAddr, Ipv6Addr, ToSocketAddrs};

use crate::client::McpError;

#[derive(Clone, Debug, PartialEq)]
pub struct Url {
    pub https: bool,
    /// Without brackets, lower case.
    pub host: String,
    pub port: u16,
    /// From the first `/`; never empty.
    pub path: String,
    /// With its `?`, or empty.
    pub query: String,
}

/// Where a host is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Net {
    Loopback,
    Private,
    Public,
}

impl Url {
    /// `http` and `https` only, without a user and password. The error never
    /// repeats the text.
    pub fn parse(s: &str) -> Result<Url, McpError> {
        let bad = || McpError::Address;
        let s = s.trim();
        if s.chars().any(|c| c.is_control() || c.is_whitespace() || c == '\\' || c == '"') {
            return Err(bad());
        }
        let (scheme, rest) = s.split_once("://").ok_or_else(bad)?;
        let https = match scheme.to_ascii_lowercase().as_str() {
            "https" => true,
            "http" => false,
            _ => return Err(bad()),
        };
        let rest = rest.split('#').next().unwrap_or("");
        let cut = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, tail) = rest.split_at(cut);
        if authority.is_empty() || authority.contains('@') {
            return Err(bad());
        }
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (h, p) = v6.split_once(']').ok_or_else(bad)?;
            h.parse::<Ipv6Addr>().map_err(|_| bad())?;
            (h, p.strip_prefix(':').or(p.is_empty().then_some("")).ok_or_else(bad)?)
        } else {
            authority.split_once(':').unwrap_or((authority, ""))
        };
        let port = if port.is_empty() { if https { 443 } else { 80 } } else { port.parse().ok().filter(|p| *p > 0).ok_or_else(bad)? };
        let v6 = authority.starts_with('[');
        if host.is_empty() || !v6 && !host.chars().all(|c| c.is_alphanumeric() || "-._".contains(c)) {
            return Err(bad());
        }
        let (path, query) = match tail.split_once('?') {
            Some((p, q)) => (p, format!("?{q}")),
            None => (tail, String::new()),
        };
        Ok(Url { https, host: host.to_ascii_lowercase(), port, path: if path.is_empty() { "/".into() } else { path.into() }, query })
    }

    /// `https://host[:port]`, without a port that goes without saying.
    pub fn origin(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let port = if self.port == if self.https { 443 } else { 80 } { String::new() } else { format!(":{}", self.port) };
        format!("{}://{host}{port}", if self.https { "https" } else { "http" })
    }

    pub fn text(&self) -> String {
        format!("{}{}{}", self.origin(), self.path, self.query)
    }

    /// The address with another path and no query.
    pub fn with_path(&self, path: &str) -> Url {
        Url { path: path.to_string(), query: String::new(), ..self.clone() }
    }

    /// `to` as this address links to it: whole, or a path of this host.
    pub fn join(&self, to: &str) -> Result<Url, McpError> {
        if to.contains("://") {
            Url::parse(to)
        } else if to.starts_with('/') && !to.starts_with("//") {
            Url::parse(&format!("{}{to}", self.origin()))
        } else {
            let dir = &self.path[..self.path.rfind('/').map_or(0, |i| i + 1)];
            Url::parse(&format!("{}{dir}{to}", self.origin()))
        }
    }

    /// This computer, by its name or number.
    pub fn loopback(&self) -> bool {
        self.host == "localhost" || self.host.ends_with(".localhost") || self.host.parse::<IpAddr>().is_ok_and(|ip| net_of(ip) == Net::Loopback)
    }

    /// A name that only means something in a home or an office.
    fn local_name(&self) -> bool {
        [".local", ".lan", ".home.arpa", ".internal"].iter().any(|e| self.host.ends_with(e)) || !self.host.contains(['.', ':'])
    }

    /// Whether the address may be reached, and the numbers to pin it to.
    /// Encrypted: always, the certificate says who answers. Plain http: this
    /// computer, or a private network the user agreed to (`plain_ok`).
    pub fn check(&self, plain_ok: bool) -> Result<Vec<IpAddr>, McpError> {
        if self.https {
            return Ok(Vec::new());
        }
        let ips: Vec<IpAddr> = match self.host.parse::<IpAddr>() {
            Ok(ip) => vec![ip],
            Err(_) if self.loopback() => vec![IpAddr::from([127, 0, 0, 1]), IpAddr::from(Ipv6Addr::LOCALHOST)],
            // A public name is refused without asking the network for it.
            Err(_) if !self.local_name() && !plain_ok => return Err(McpError::Plain),
            Err(_) => (self.host.as_str(), self.port).to_socket_addrs().map_err(|_| McpError::Unreachable("no such address"))?.map(|a| a.ip()).collect(),
        };
        match ips.iter().map(|ip| net_of(*ip)).max_by_key(|n| *n as u8) {
            Some(Net::Loopback) => Ok(ips),
            Some(Net::Private) if plain_ok => Ok(ips),
            Some(Net::Private) => Err(McpError::Approval),
            _ => Err(McpError::Plain),
        }
    }

    /// Plain http to a place that may be allowed (a guess by name: the check
    /// before a connection looks at the numbers).
    pub fn plain_private(&self) -> bool {
        !self.https && !self.loopback() && (self.local_name() || self.host.parse::<IpAddr>().map_or(true, |ip| net_of(ip) == Net::Private))
    }
}

fn net_of(ip: IpAddr) -> Net {
    let ip = match ip {
        IpAddr::V6(v) => v.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v => v,
    };
    match ip {
        IpAddr::V4(v) => {
            let [a, b, ..] = v.octets();
            if v.is_loopback() {
                Net::Loopback
            } else if v.is_private() || v.is_link_local() || a == 100 && (64..128).contains(&b) {
                Net::Private
            } else {
                Net::Public
            }
        }
        IpAddr::V6(v) => {
            let s = v.segments()[0];
            if v.is_loopback() {
                Net::Loopback
            } else if s & 0xfe00 == 0xfc00 || s & 0xffc0 == 0xfe80 {
                Net::Private
            } else {
                Net::Public
            }
        }
    }
}

/// Percent-encodes `s` for a query or a form.
pub fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let hex = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten().and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(v) => {
                out.push(v);
                i += 3;
            }
            None => {
                out.push(if b[i] == b'+' { b' ' } else { b[i] });
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The pairs of a query (without its `?`).
pub fn pairs(q: &str) -> Vec<(String, String)> {
    q.split('&').filter(|p| !p.is_empty()).map(|p| p.split_once('=').unwrap_or((p, ""))).map(|(k, v)| (decode(k), decode(v))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_strictly() {
        let u = Url::parse("https://Example.org/a/mcp?x=1#f").unwrap();
        assert_eq!((u.text(), u.port), ("https://example.org/a/mcp?x=1".into(), 443));
        assert_eq!(Url::parse("http://[::1]:80/x").unwrap().text(), "http://[::1]/x");
        assert_eq!(Url::parse("https://h:8443").unwrap().text(), "https://h:8443/");
        for bad in ["ftp://x/", "https://", "https://user:pw@h/", "https://h/a b", "https://h:0/", "https://h/\"\nurl=x", "file:///etc/passwd", "h/x"] {
            assert!(Url::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(u.join("/m?s=1").unwrap().text(), "https://example.org/m?s=1");
        assert_eq!(u.join("m").unwrap().text(), "https://example.org/a/m");
    }

    #[test]
    fn plain_http_stays_near() {
        let ok = |s: &str, yes: bool| Url::parse(s).unwrap().check(yes);
        assert!(ok("https://example.org/", false).is_ok());
        assert!(ok("http://localhost:1/", false).is_ok() && ok("http://127.9.9.9/", false).is_ok() && ok("http://[::1]/", false).is_ok());
        for s in ["http://10.1.1.1/", "http://192.168.0.2/", "http://172.16.0.1/", "http://100.64.0.1/", "http://[fd00::1]/", "http://169.254.1.1/"] {
            assert!(matches!(ok(s, false), Err(McpError::Approval)), "{s}");
            assert!(ok(s, true).is_ok(), "{s}");
        }
        for s in ["http://8.8.8.8/", "http://[2001:db8::1]/", "http://[::ffff:8.8.8.8]/", "http://172.32.0.1/"] {
            assert!(matches!(ok(s, true), Err(McpError::Plain)), "{s}");
        }
        assert!(matches!(ok("http://example.org/", false), Err(McpError::Plain)));
    }

    #[test]
    fn queries() {
        assert_eq!(encode("a b/é"), "a%20b%2F%C3%A9");
        assert_eq!(pairs("code=a%2Bb&x=1+2&y"), [("code".into(), "a+b".into()), ("x".into(), "1 2".into()), ("y".into(), String::new())]);
        assert_eq!(decode("%zz%4"), "%zz%4");
    }
}
