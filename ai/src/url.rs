//! The few parts of a URL lite-ai needs, without a URL crate: scheme, host,
//! port and path of `http://` and `https://` addresses.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub scheme: String,
    /// Without brackets for IPv6 (`::1`).
    pub host: String,
    /// The port written in the URL.
    pub port: Option<u16>,
    /// From the first `/` on (`/` when there is none), query included.
    pub path: String,
}

impl Url {
    pub fn parse(url: &str) -> Option<Url> {
        let url = url.trim();
        let (scheme, rest) = url.split_once("://")?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return None;
        }
        let (authority, path) = match rest.find(['/', '?']) {
            Some(i) => (&rest[..i], rest[i..].to_string()),
            None => (rest, "/".to_string()),
        };
        let path = if path.starts_with('?') { format!("/{path}") } else { path };
        // user:password@ is not for us.
        let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (h, after) = v6.split_once(']')?;
            let port = match after.strip_prefix(':') {
                Some(p) => Some(p.parse().ok()?),
                None if after.is_empty() => None,
                None => return None,
            };
            (h.to_string(), port)
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) => (h.to_string(), Some(p.parse().ok()?)),
                None => (authority.to_string(), None),
            }
        };
        if host.is_empty() {
            return None;
        }
        Some(Url { scheme, host: host.to_ascii_lowercase(), port, path })
    }

    /// The port, or the scheme's own.
    pub fn port_or_default(&self) -> u16 {
        self.port.unwrap_or(if self.scheme == "https" { 443 } else { 80 })
    }

    /// `host:port` to connect to (IPv6 in brackets).
    pub fn authority(&self) -> String {
        if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port_or_default())
        } else {
            format!("{}:{}", self.host, self.port_or_default())
        }
    }

    /// A loopback address (this machine).
    pub fn is_loopback(&self) -> bool {
        matches!(self.host.as_str(), "127.0.0.1" | "localhost" | "::1") || self.host.starts_with("127.")
    }
}

/// `host[:port]` of an endpoint URL (the port only when written), or the
/// URL itself when it does not parse. As LiteAura's `ai_profiles::host_of`.
pub fn host_of(url: &str) -> String {
    match Url::parse(url) {
        Some(u) => {
            let host = if u.host.contains(':') { format!("[{}]", u.host) } else { u.host.clone() };
            match u.port {
                Some(p) => format!("{host}:{p}"),
                None => host,
            }
        }
        None => url.trim().to_string(),
    }
}

/// `host:port` of a loopback endpoint, the key local servers are known by;
/// `None` for an endpoint on another machine. As LiteAura's
/// `local_launch::local_key`.
pub fn local_key(base_url: &str) -> Option<String> {
    let u = Url::parse(base_url)?;
    if !u.is_loopback() {
        return None;
    }
    Some(format!("{}:{}", u.host, u.port_or_default()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_read_like_liteauras() {
        assert_eq!(host_of("http://127.0.0.1:11435/v1"), "127.0.0.1:11435");
        assert_eq!(host_of("https://api.deepseek.com/v1"), "api.deepseek.com");
        assert_eq!(host_of("https://user:pw@Example.com:8443"), "example.com:8443");
        assert_eq!(host_of("http://[::1]:8090/v1"), "[::1]:8090");
        assert_eq!(host_of("not a url"), "not a url");
    }

    #[test]
    fn only_loopback_endpoints_are_local() {
        assert_eq!(local_key("http://127.0.0.1:8090/v1").as_deref(), Some("127.0.0.1:8090"));
        assert_eq!(local_key("http://localhost:11434/v1").as_deref(), Some("localhost:11434"));
        assert_eq!(local_key("http://localhost/v1").as_deref(), Some("localhost:80"));
        assert_eq!(local_key("https://api.deepseek.com/v1"), None);
        assert_eq!(local_key("http://192.168.1.5:8000/v1"), None);
    }

    #[test]
    fn parts() {
        let u = Url::parse("http://127.0.0.1:11434/api/tags?x=1").unwrap();
        assert_eq!((u.authority().as_str(), u.path.as_str()), ("127.0.0.1:11434", "/api/tags?x=1"));
        assert_eq!(Url::parse("https://api.x.com").unwrap().path, "/");
        assert!(Url::parse("ftp://x").is_none());
        assert!(Url::parse("http://:80").is_none());
        assert!(Url::parse("http://h:notaport/").is_none());
    }
}
