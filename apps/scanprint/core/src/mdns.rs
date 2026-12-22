//! A small DNS-SD browser: asks the local network who offers a service
//! (multicast DNS, RFC 6762 and 6763) and collects the answers. No avahi, no
//! `ippfind`: the same everywhere.
//!
//! One question goes out on every interface from a port of our own, so the
//! answers come straight back ("one-shot" queries); nothing listens on port
//! 5353 and nothing stays open afterwards.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

const GROUP: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(224, 0, 0, 251)), 5353);
const A: u16 = 1;
const PTR: u16 = 12;
const TXT: u16 = 16;
const SRV: u16 = 33;

/// One service found.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Service {
    /// `_ipp._tcp`.
    pub kind: String,
    /// Its shown name ("HP OfficeJet 8010").
    pub name: String,
    /// `office.local`.
    pub host: String,
    pub addr: Option<Ipv4Addr>,
    pub port: u16,
    /// Keys in lower case.
    pub txt: HashMap<String, String>,
}

impl Service {
    pub fn text(&self, key: &str) -> &str {
        self.txt.get(key).map_or("", String::as_str)
    }

    /// The address to connect to: the number, so no name lookup is needed (a
    /// static binary has no nss-mdns), else the name.
    pub fn authority(&self) -> String {
        match self.addr {
            Some(a) => format!("{a}:{}", self.port),
            None => format!("{}:{}", self.host, self.port),
        }
    }
}

/// Where questions go: `LITE_MDNS_ADDR` (a simulator on this machine, for
/// tests) or the multicast group.
fn target() -> SocketAddr {
    std::env::var("LITE_MDNS_ADDR").ok().and_then(|a| a.parse().ok()).unwrap_or(GROUP)
}

/// The machine's own IPv4 addresses on networks that take multicast.
fn interfaces() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    // SAFETY: getifaddrs fills a list freed below; each address is read only
    // after its family says it is an IPv4 one.
    unsafe {
        let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
        if libc::getifaddrs(&mut list) != 0 {
            return out;
        }
        let mut p = list;
        while !p.is_null() {
            let i = &*p;
            let up = libc::IFF_UP as u32 | libc::IFF_MULTICAST as u32;
            if !i.ifa_addr.is_null() && (*i.ifa_addr).sa_family == libc::AF_INET as libc::sa_family_t && i.ifa_flags & up == up && i.ifa_flags & libc::IFF_LOOPBACK as u32 == 0 {
                let a = &*(i.ifa_addr as *const libc::sockaddr_in);
                out.push(Ipv4Addr::from(u32::from_be(a.sin_addr.s_addr)));
            }
            p = i.ifa_next;
        }
        libc::freeifaddrs(list);
    }
    out.dedup();
    out
}

fn name(out: &mut Vec<u8>, n: &str) {
    for label in n.split('.').filter(|l| !l.is_empty()) {
        let l = &label.as_bytes()[..label.len().min(63)];
        out.push(l.len() as u8);
        out.extend_from_slice(l);
    }
    out.push(0);
}

/// A query for the services of each kind.
pub fn question(kinds: &[&str]) -> Vec<u8> {
    let mut q = vec![0, 0, 0, 0, 0, kinds.len() as u8, 0, 0, 0, 0, 0, 0];
    for k in kinds {
        name(&mut q, &format!("{k}.local"));
        q.extend_from_slice(&PTR.to_be_bytes());
        // Class IN with the "unicast answer please" bit.
        q.extend_from_slice(&0x8001u16.to_be_bytes());
    }
    q
}

struct Reader<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Reader<'a> {
    fn u16(&mut self) -> Option<u16> {
        let v = u16::from_be_bytes(self.b.get(self.i..self.i + 2)?.try_into().ok()?);
        self.i += 2;
        Some(v)
    }

    /// A name as its labels (a label may hold dots: "Hall 2.1").
    fn labels(&mut self) -> Option<Vec<String>> {
        let (mut out, mut at, mut end, mut jumps) = (Vec::new(), self.i, None, 0);
        loop {
            let n = *self.b.get(at)? as usize;
            if n & 0xc0 == 0xc0 {
                let to = (n & 0x3f) << 8 | *self.b.get(at + 1)? as usize;
                end.get_or_insert(at + 2);
                jumps += 1;
                if jumps > 32 {
                    return None;
                }
                at = to;
            } else if n == 0 {
                self.i = end.unwrap_or(at + 1);
                return Some(out);
            } else {
                if n > 63 || out.len() > 32 {
                    return None;
                }
                out.push(String::from_utf8_lossy(self.b.get(at + 1..at + 1 + n)?).into_owned());
                at += 1 + n;
            }
        }
    }
}

/// What the answers said so far.
#[derive(Default)]
pub struct Answers {
    /// Full service name in lower case: kind, shown name.
    ptr: Vec<(String, String, String)>,
    srv: HashMap<String, (String, u16)>,
    txt: HashMap<String, HashMap<String, String>>,
    a: HashMap<String, Ipv4Addr>,
    from: HashMap<String, Ipv4Addr>,
}

impl Answers {
    /// Takes one packet; damaged ones are read as far as they make sense.
    pub fn take(&mut self, b: &[u8], from: Option<Ipv4Addr>) {
        let _ = self.read(b, from);
    }

    fn read(&mut self, b: &[u8], from: Option<Ipv4Addr>) -> Option<()> {
        let mut r = Reader { b, i: 2 };
        // Only answers.
        if r.u16()? & 0x8000 == 0 {
            return None;
        }
        let (q, n) = (r.u16()?, r.u16()? as u32 + r.u16()? as u32 + r.u16()? as u32);
        for _ in 0..q {
            r.labels()?;
            r.i += 4;
        }
        for _ in 0..n {
            let labels = r.labels()?;
            let (kind, _class) = (r.u16()?, r.u16()?);
            r.i += 4;
            let len = r.u16()? as usize;
            let start = r.i;
            let data = b.get(start..start + len)?;
            let key = labels.join(".").to_lowercase();
            match kind {
                PTR if labels.len() >= 3 => {
                    let target = Reader { b, i: start }.labels()?;
                    let full = target.join(".").to_lowercase();
                    let service = labels[labels.len() - 3..labels.len() - 1].join(".").to_lowercase();
                    if target.len() > 3 && !self.ptr.iter().any(|p| p.0 == full) {
                        if let Some(f) = from {
                            self.from.insert(full.clone(), f);
                        }
                        self.ptr.push((full, service, target[0].clone()));
                    }
                }
                SRV if len >= 7 => {
                    let mut s = Reader { b, i: start + 4 };
                    let port = s.u16()?;
                    self.srv.insert(key, (s.labels()?.join("."), port));
                }
                TXT => {
                    let (mut map, mut i) = (HashMap::new(), 0);
                    while let Some(&n) = data.get(i) {
                        let s = String::from_utf8_lossy(data.get(i + 1..i + 1 + n as usize)?).into_owned();
                        if let Some((k, v)) = s.split_once('=') {
                            map.insert(k.to_lowercase(), v.trim().to_string());
                        }
                        i += 1 + n as usize;
                    }
                    self.txt.insert(key, map);
                }
                A if len == 4 => {
                    self.a.insert(key, Ipv4Addr::new(data[0], data[1], data[2], data[3]));
                }
                _ => {}
            }
            r.i = start + len;
        }
        Some(())
    }

    /// The services whose address is known, in the order they answered.
    pub fn services(&self) -> Vec<Service> {
        self.ptr
            .iter()
            .filter_map(|(full, kind, shown)| {
                let (host, port) = self.srv.get(full)?;
                let addr = self.a.get(&host.to_lowercase()).or_else(|| self.from.get(full)).copied();
                Some(Service { kind: kind.clone(), name: shown.clone(), host: host.trim_end_matches('.').to_string(), addr, port: *port, txt: self.txt.get(full).cloned().unwrap_or_default() })
            })
            .collect()
    }

    /// Services named without saying where they are: asked for by name.
    fn incomplete(&self) -> Vec<String> {
        self.ptr.iter().filter(|p| !self.srv.contains_key(&p.0)).map(|p| p.0.clone()).collect()
    }
}

/// Asks for the services of `kinds` and waits `listen` for the answers.
pub fn browse(kinds: &[&str], listen: Duration) -> Vec<Service> {
    let to = target();
    let mut sockets = Vec::new();
    let from: Vec<Ipv4Addr> = if to.ip().is_loopback() { vec![Ipv4Addr::LOCALHOST] } else { interfaces() };
    for a in from {
        // Bound to the interface's own address, the multicast leaves by it.
        if let Ok(s) = UdpSocket::bind((a, 0)) {
            let _ = s.set_nonblocking(true);
            let _ = s.set_multicast_ttl_v4(255);
            sockets.push(s);
        }
    }
    let (mut answers, q) = (Answers::default(), question(kinds));
    let start = Instant::now();
    // Asked twice: a sleeping printer may miss the first one.
    let mut again = [Duration::ZERO, Duration::from_millis(900)].into_iter().peekable();
    let mut asked: Vec<String> = Vec::new();
    let mut buf = [0u8; 9000];
    while start.elapsed() < listen && !sockets.is_empty() {
        if again.peek().is_some_and(|t| start.elapsed() >= *t) {
            again.next();
            for s in &sockets {
                let _ = s.send_to(&q, to);
            }
        }
        let mut quiet = true;
        for s in &sockets {
            while let Ok((n, who)) = s.recv_from(&mut buf) {
                quiet = false;
                let ip = match who.ip() {
                    IpAddr::V4(a) => Some(a),
                    _ => None,
                };
                answers.take(&buf[..n], ip);
            }
        }
        for full in answers.incomplete() {
            if !asked.contains(&full) {
                let mut q = vec![0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0];
                for t in [SRV, TXT] {
                    name(&mut q, &full);
                    q.extend_from_slice(&t.to_be_bytes());
                    q.extend_from_slice(&0x8001u16.to_be_bytes());
                }
                for s in &sockets {
                    let _ = s.send_to(&q, to);
                }
                asked.push(full);
            }
        }
        if quiet {
            std::thread::sleep(Duration::from_millis(30));
        }
    }
    answers.services()
}

/// Encodes an answer with one service, for the simulator and the tests.
#[cfg(any(test, feature = "sim"))]
pub fn answer(s: &Service) -> Vec<u8> {
    let kind = format!("{}.local", s.kind);
    let mut full = Vec::new();
    full.push(s.name.len() as u8);
    full.extend_from_slice(s.name.as_bytes());
    name(&mut full, &kind);
    let mut out = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 3];
    let mut record = |owner: &[u8], t: u16, data: &[u8]| {
        out.extend_from_slice(owner);
        out.extend_from_slice(&t.to_be_bytes());
        out.extend_from_slice(&[0, 1, 0, 0, 0, 120]);
        out.extend_from_slice(&(data.len() as u16).to_be_bytes());
        out.extend_from_slice(data);
    };
    let mut service = Vec::new();
    name(&mut service, &kind);
    record(&service, PTR, &full);
    let mut srv = vec![0, 0, 0, 0];
    srv.extend_from_slice(&s.port.to_be_bytes());
    name(&mut srv, &s.host);
    record(&full, SRV, &srv);
    let mut txt = Vec::new();
    for (k, v) in &s.txt {
        let e = format!("{k}={v}");
        txt.push(e.len() as u8);
        txt.extend_from_slice(e.as_bytes());
    }
    record(&full, TXT, &txt);
    let mut host = Vec::new();
    name(&mut host, &s.host);
    record(&host, A, &s.addr.unwrap_or(Ipv4Addr::LOCALHOST).octets());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service() -> Service {
        Service {
            kind: "_ipp._tcp".into(),
            name: "Hall 2.1".into(),
            host: "hall.local".into(),
            addr: Some(Ipv4Addr::new(10, 0, 0, 9)),
            port: 631,
            txt: [("rp".to_string(), "ipp/print".to_string()), ("ty".to_string(), "Lite Sim".to_string())].into(),
        }
    }

    #[test]
    fn an_answer_is_read_back() {
        let mut a = Answers::default();
        a.take(&answer(&service()), None);
        assert_eq!(a.services(), [service()]);
        assert_eq!(service().authority(), "10.0.0.9:631");
        // The same printer answering twice is one.
        a.take(&answer(&service()), None);
        assert_eq!(a.services().len(), 1);
    }

    #[test]
    fn damaged_packets_never_panic_nor_loop() {
        let whole = answer(&service());
        for n in 0..whole.len() {
            Answers::default().take(&whole[..n], None);
            let mut b = whole.clone();
            b[n] = 0xc0;
            Answers::default().take(&b, None);
        }
        // A name pointing at itself.
        Answers::default().take(&[0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0xc0, 12, 0, 12], None);
    }

    #[test]
    fn a_question_is_well_formed() {
        let q = question(&["_ipp._tcp", "_uscan._tcp"]);
        assert_eq!(q[5], 2);
        assert_eq!(&q[12..17], b"\x04_ipp");
    }
}
