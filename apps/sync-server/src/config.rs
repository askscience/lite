//! `/etc/lite-sync-server.conf`: `key = value` lines, read when the server starts. A
//! line it does not understand is said, and the default used.

use std::net::IpAddr;
use std::path::Path;

use lite_sync_core::config::{clean_name, clean_relay};
use lite_sync_core::depot::Limits;

pub const PORT: u16 = 7685;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub name: String,
    pub address: Option<IpAddr>,
    pub port: u16,
    pub limit: u64,
    pub days: u32,
    /// `name[:port]` or `ip[:port]`, as the computers are to reach it from outside.
    pub public: Vec<String>,
    pub relay: String,
}

impl Default for Config {
    fn default() -> Config {
        Config { name: String::new(), address: None, port: PORT, limit: 2 << 30, days: 30, public: Vec::new(), relay: String::new() }
    }
}

/// `500M`, `2G`; bytes without a letter.
fn size(v: &str) -> Option<u64> {
    let v = v.trim().trim_end_matches(['B', 'b']).trim_end_matches('i');
    let (n, by) = match v.char_indices().last()? {
        (i, 'k' | 'K') => (&v[..i], 1 << 10),
        (i, 'm' | 'M') => (&v[..i], 1 << 20),
        (i, 'g' | 'G') => (&v[..i], 1 << 30),
        (i, 't' | 'T') => (&v[..i], 1u64 << 40),
        _ => (v, 1),
    };
    let n = n.trim().parse::<u64>().ok()?.checked_mul(by)?;
    (n >= 1 << 20).then_some(n)
}

/// An address with a port, the server's own when none is written.
fn place(v: &str, port: u16) -> Option<String> {
    let v = v.trim();
    if let Ok(ip) = v.parse::<IpAddr>() {
        return Some(std::net::SocketAddr::new(ip, port).to_string());
    }
    if v.parse::<std::net::SocketAddr>().is_ok() {
        return Some(v.into());
    }
    let (host, p) = v.rsplit_once(':').unwrap_or((v, ""));
    let good = !host.is_empty() && host.len() <= 253 && host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.".contains(&b));
    let port = if p.is_empty() { Some(port) } else { p.parse().ok() };
    good.then(|| Some(format!("{host}:{}", port?)))?
}

impl Config {
    /// The configuration in `text`, and the lines nobody understands.
    pub fn read(text: &str) -> (Config, Vec<String>) {
        let mut c = Config::default();
        let (mut bad, mut public) = (Vec::new(), String::new());
        for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let (k, v) = l.split_once('=').map(|(k, v)| (k.trim(), v.trim())).unwrap_or((l, ""));
            let good = match k {
                "name" => {
                    c.name = clean_name(v);
                    true
                }
                _ if v.is_empty() => ["address", "port", "limit", "days", "public", "relay"].contains(&k),
                "address" => v.parse().map(|a| c.address = Some(a)).is_ok(),
                "port" => v.parse().ok().filter(|p| *p != 0).map(|p| c.port = p).is_some(),
                "limit" => size(v).map(|n| c.limit = n).is_some(),
                "days" => v.parse().ok().filter(|d| *d <= 3650).map(|d| c.days = d).is_some(),
                "public" => {
                    public = v.into();
                    true
                }
                "relay" => clean_relay(v).map(|r| c.relay = r).is_some(),
                _ => false,
            };
            if !good {
                bad.push(l.to_string());
            }
        }
        for p in public.split(',').filter(|p| !p.trim().is_empty()) {
            match place(p, c.port) {
                Some(p) => c.public.push(p),
                None => bad.push(format!("public = {}", p.trim())),
            }
        }
        (c, bad)
    }

    pub fn load(path: &Path) -> Config {
        let (c, bad) = Config::read(&std::fs::read_to_string(path).unwrap_or_default());
        for l in bad {
            eprintln!("lite-sync-server: {}: not understood: {l}", path.display());
        }
        c
    }

    pub fn limits(&self) -> Limits {
        Limits { bytes: self.limit, days: self.days }
    }

    /// The name shown to the computers: the machine's, unless one is written.
    pub fn shown_name(&self) -> String {
        lite_sync_core::config::Config { name: self.name.clone(), ..Default::default() }.shown_name()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_that_is_installed_is_the_defaults() {
        assert_eq!(Config::read(include_str!("../data/lite-sync-server.conf")), (Config::default(), vec![]));
    }

    #[test]
    fn what_people_write() {
        let (c, bad) = Config::read("name = Attic\naddress=192.168.1.4\nport = 9000\nlimit = 500 MiB\ndays = 7\npublic = sync.example.org, 203.0.113.7:1, [2001:db8::1]:2\nrelay = relay.example.org\n");
        assert_eq!(bad, Vec::<String>::new());
        assert_eq!((c.name.as_str(), c.port, c.limit, c.days), ("Attic", 9000, 500 << 20, 7));
        assert_eq!(c.public, ["sync.example.org:9000", "203.0.113.7:1", "[2001:db8::1]:2"]);
        assert_eq!(c.relay, "https://relay.example.org");
        let (c, bad) = Config::read("port = 0\nlimit = lots\ndays = -1\npublic = a b\nwhat = 1\nport\n");
        assert_eq!((c, bad.len()), (Config::default(), 5));
    }
}
