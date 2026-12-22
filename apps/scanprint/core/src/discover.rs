//! Printers and scanners on the network, or on USB through `ipp-usb`.
//!
//! They announce themselves (AirPrint, IPP Everywhere, eSCL); [`crate::mdns`]
//! collects that. A printer that is already here (added, or behind a CUPS
//! queue) is left out, matched by host, port and resource, or by service name.
//! Nothing is added here: the user taps Add.

use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use serde::Serialize;

use crate::mdns::{self, Service};
use crate::{direct, escl};

/// How long to listen for announcements.
pub const LISTEN: Duration = Duration::from_secs(3);
const PRINT: [&str; 2] = ["_ipp._tcp", "_ipps._tcp"];
const SCAN: [&str; 2] = ["_uscan._tcp", "_uscans._tcp"];
/// `ipp-usb` gives each USB device a port from here on, on this machine only.
const USB_PORTS: std::ops::Range<u16> = 60000..60008;

/// A printer found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Found {
    pub uri: String,
    /// Its service name ("HP OfficeJet 8010 [A1B2C3]").
    pub name: String,
    /// Make and model when it says (`ty`).
    pub make_model: String,
    /// Where it says it is (`note`).
    pub location: String,
    pub host: String,
    pub uuid: String,
    /// Reached through `ipp-usb` (a USB printer on this computer).
    pub usb: bool,
}

/// A scanner found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FoundScanner {
    /// The eSCL address (`http://10.0.0.9:80/eSCL`).
    pub url: String,
    pub name: String,
    pub usb: bool,
}

/// Printers among `services`: the two entries of one printer (`ipp` and
/// `ipps`, by UUID, else name and host) are one, the encrypted one kept.
pub fn printers(services: &[Service]) -> Vec<Found> {
    let mut out: Vec<Found> = Vec::new();
    for s in services.iter().filter(|s| PRINT.contains(&s.kind.as_str())) {
        // `rp` is the queue; a shared CUPS class or a fax line is no printer.
        let path = s.text("rp").trim_start_matches('/');
        let tls = s.kind == "_ipps._tcp";
        let f = Found {
            uri: format!("{}://{}/{}", if tls { "ipps" } else { "ipp" }, s.authority(), if path.is_empty() { "ipp/print" } else { path }),
            name: if s.name.is_empty() { s.host.clone() } else { s.name.clone() },
            make_model: s.text("ty").to_string(),
            location: s.text("note").to_string(),
            host: s.host.clone(),
            uuid: s.text("uuid").to_ascii_lowercase(),
            usb: s.addr.is_some_and(|a| a.is_loopback()) || is_local_host(&s.host),
        };
        if UriParts::parse(&f.uri).is_none() {
            continue;
        }
        match out.iter_mut().find(|o| (!f.uuid.is_empty() && o.uuid == f.uuid) || (o.name == f.name && o.host == f.host)) {
            Some(o) if tls && !o.uri.starts_with("ipps") => *o = f,
            Some(_) => {}
            None => out.push(f),
        }
    }
    out
}

/// Scanners among `services`.
pub fn scanners(services: &[Service]) -> Vec<FoundScanner> {
    let mut out: Vec<(FoundScanner, String)> = Vec::new();
    for s in services.iter().filter(|s| SCAN.contains(&s.kind.as_str())) {
        let path = s.text("rs").trim_matches('/');
        let tls = s.kind == "_uscans._tcp";
        let f = FoundScanner {
            url: format!("{}://{}/{}", if tls { "https" } else { "http" }, s.authority(), if path.is_empty() { "eSCL" } else { path }),
            name: if s.text("ty").is_empty() { s.name.clone() } else { s.text("ty").to_string() },
            usb: s.addr.is_some_and(|a| a.is_loopback()) || is_local_host(&s.host),
        };
        match out.iter_mut().find(|o| o.1 == s.name) {
            Some(o) if tls && !o.0.url.starts_with("https") => o.0 = f,
            Some(_) => {}
            None => out.push((f, s.name.clone())),
        }
    }
    out.into_iter().map(|o| o.0).collect()
}

/// Every printer that announces itself, and USB ones. Takes [`LISTEN`].
pub fn find_printers() -> Vec<Found> {
    let mut out = printers(&mdns::browse(&PRINT, LISTEN));
    for port in usb_ports() {
        let uri = format!("ipp://127.0.0.1:{port}/ipp/print");
        if out.iter().any(|f| UriParts::parse(&f.uri).is_some_and(|p| p.port == port && p.host == "localhost")) {
            continue;
        }
        if let Ok((p, caps)) = direct::attributes(&uri) {
            let name = if p.make_model.is_empty() { p.info } else { p.make_model.clone() };
            out.push(Found { uri, name, make_model: p.make_model, location: String::new(), host: "localhost".into(), uuid: caps.uuid, usb: true });
        }
    }
    out
}

/// Every eSCL scanner that announces itself, and USB ones.
pub fn find_scanners() -> Vec<FoundScanner> {
    let mut out = scanners(&mdns::browse(&SCAN, LISTEN));
    for port in usb_ports() {
        let url = format!("http://127.0.0.1:{port}/eSCL");
        if !out.iter().any(|f| f.url == url) {
            if let Ok(c) = escl::capabilities(&url) {
                out.push(FoundScanner { url, name: c.model, usb: true });
            }
        }
    }
    out
}

/// The ports of this machine where `ipp-usb` answers.
fn usb_ports() -> Vec<u16> {
    // A simulator stands for the whole network, USB included.
    if std::env::var_os("LITE_MDNS_ADDR").is_some() {
        return Vec::new();
    }
    let open = |p: &u16| TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, *p)), Duration::from_millis(100)).is_ok();
    USB_PORTS.filter(open).collect()
}

/// What two printer URIs are compared on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UriParts {
    pub host: String,
    pub port: u16,
    pub resource: String,
}

impl UriParts {
    pub fn parse(uri: &str) -> Option<Self> {
        let (scheme, rest) = uri.split_once("://")?;
        let default_port = match scheme {
            "ipp" | "ipps" | "http" | "https" => 631,
            _ => return None,
        };
        let (authority, resource) = match rest.find('/') {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let authority = authority.rsplit('@').next().unwrap_or(authority);
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (h, after) = v6.split_once(']')?;
            (h.to_string(), after.strip_prefix(':').and_then(|p| p.parse().ok()).unwrap_or(default_port))
        } else {
            match authority.rsplit_once(':') {
                Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h.to_string(), p.parse().ok()?),
                _ => (authority.to_string(), default_port),
            }
        };
        let host = host.trim_end_matches('.').to_ascii_lowercase();
        let host = if is_local_host(&host) { "localhost".to_string() } else { host };
        Some(UriParts { host, port, resource: resource.split('?').next().unwrap_or("/").to_string() })
    }
}

fn is_local_host(host: &str) -> bool {
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    if matches!(h.as_str(), "localhost" | "127.0.0.1" | "::1") {
        return true;
    }
    // This computer's own mDNS name (ipp-usb and simulators announce it).
    local_names().contains(&h)
}

fn local_names() -> HashSet<String> {
    let mut names = HashSet::new();
    if let Ok(name) = std::fs::read_to_string("/etc/hostname") {
        let name = name.trim().to_ascii_lowercase();
        if !name.is_empty() {
            names.insert(format!("{name}.local"));
            names.insert(name);
        }
    }
    names
}

/// The service name of a `dnssd://Name._ipp._tcp.local/...` queue URI.
pub fn dnssd_name(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("dnssd://")?;
    let service = rest.split('/').next()?;
    let name = service.split("._ipp").next()?;
    Some(percent_decode(name))
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = |b: u8| (b as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Leave out what an existing queue already prints to (`device_uri`s).
pub fn not_added(found: Vec<Found>, queues: &[String]) -> Vec<Found> {
    let parts: Vec<UriParts> = queues.iter().filter_map(|u| UriParts::parse(u)).collect();
    let names: Vec<String> = queues.iter().filter_map(|u| dnssd_name(u)).collect();
    found
        .into_iter()
        .filter(|f| {
            let p = UriParts::parse(&f.uri);
            !names.contains(&f.name) && !p.is_some_and(|p| parts.iter().any(|q| q.host == p.host && q.port == p.port && q.resource == p.resource))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(kind: &str, name: &str, host: &str, port: u16, uuid: &str) -> Service {
        Service { kind: kind.into(), name: name.into(), host: host.into(), addr: None, port, txt: [("rp".into(), "ipp/print".into()), ("uuid".into(), uuid.into())].into() }
    }

    #[test]
    fn ipp_and_ipps_of_one_printer_are_one() {
        let found = printers(&[
            service("_ipp._tcp", "Office HP", "office.local", 631, "ABC"),
            service("_ipps._tcp", "Office HP", "office.local", 443, "abc"),
            service("_ipp._tcp", "Lab", "lab.local", 631, ""),
            service("_uscan._tcp", "Office HP", "office.local", 80, ""),
        ]);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].uri, "ipps://office.local:443/ipp/print");
        assert_eq!(found[1].name, "Lab");
    }

    #[test]
    fn a_scanner_has_one_address() {
        let mut s = service("_uscan._tcp", "Office HP", "office.local", 80, "");
        s.txt.insert("rs".into(), "/eSCL/".into());
        let mut t = service("_uscans._tcp", "Office HP", "office.local", 443, "");
        t.txt.insert("ty".into(), "HP OfficeJet".into());
        let f = scanners(&[s, t]);
        assert_eq!(f.len(), 1);
        assert_eq!((f[0].url.as_str(), f[0].name.as_str()), ("https://office.local:443/eSCL", "HP OfficeJet"));
    }

    #[test]
    fn uris_compare_by_host_port_and_resource() {
        let a = UriParts::parse("ipp://Office.local.:631/ipp/print").unwrap();
        let b = UriParts::parse("ipp://office.local/ipp/print").unwrap();
        assert_eq!(a, b);
        let c = UriParts::parse("ipp://127.0.0.1:8631/ipp/print").unwrap();
        assert_eq!(c.host, "localhost");
        assert_eq!(UriParts::parse("ipp://[fe80::1]:8631/x").unwrap().port, 8631);
    }

    #[test]
    fn added_printers_are_left_out() {
        let found = printers(&[
            service("_ipp._tcp", "Office HP", "office.local", 631, ""),
            service("_ipp._tcp", "Lab Printer", "lab.local", 631, ""),
            service("_ipp._tcp", "Hall", "hall.local", 631, ""),
        ]);
        let queues = vec![
            "ipp://office.local/ipp/print".to_string(),
            "dnssd://Lab%20Printer._ipp._tcp.local/?uuid=1".to_string(),
        ];
        let left = not_added(found, &queues);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].name, "Hall");
    }
}
