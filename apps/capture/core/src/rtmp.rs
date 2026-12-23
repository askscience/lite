//! Sending a live stream to an RTMP server (`rtmp://`, `rtmps://`).
//!
//! ffmpeg can do it too, but takes the address on its command line, and with it
//! the stream key, which every user of the computer could read in `/proc`. So
//! ffmpeg encodes into a pipe and the key stays in this process. The rest comes
//! for free: each destination reconnects by itself ([`crate::live`]), and
//! `rtmps` works with any build of ffmpeg.
//!
//! Only what a publisher needs of the protocol: the plain handshake, chunks, AMF0
//! commands (`connect`, `createStream`, `publish`), acknowledgements and pings.

use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::flv::{self, Tag};

const CONNECT: Duration = Duration::from_secs(8);
/// How long an answer or a blocked write may take.
const PATIENCE: Duration = Duration::from_secs(10);
/// The size of the chunks sent.
const CHUNK: usize = 4096;
/// A longer message is not what a server says to a publisher.
const MOST: usize = 1 << 20;

/// Where to publish. Its key never shows, not even in debug output.
#[derive(Clone, PartialEq, Eq)]
pub struct Address {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    pub app: String,
    key: String,
}

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}://{}:{}/{}/***", if self.tls { "rtmps" } else { "rtmp" }, self.host, self.port, self.app)
    }
}

impl Address {
    /// `url` as [`crate::platforms::ingest_url`] makes it: the last part of the path
    /// is the key.
    pub fn parse(url: &str) -> Option<Address> {
        let (tls, rest) = match url.split_once("://")? {
            ("rtmp", r) => (false, r),
            ("rtmps", r) => (true, r),
            _ => return None,
        };
        let (host, path) = rest.split_once('/')?;
        // A query belongs to the key, slashes in it do not count.
        let cut = path.split('?').next().unwrap_or("").rfind('/')?;
        let (app, key) = (path[..cut].trim_matches('/'), &path[cut + 1..]);
        let (name, port) = match host.rsplit_once(':') {
            Some((n, p)) if !p.ends_with(']') => (n, p.parse().ok()?),
            _ => (host, if tls { 443 } else { 1935 }),
        };
        let name = name.trim_matches(['[', ']']);
        (!name.is_empty() && !app.is_empty()).then(|| Address { tls, host: name.into(), port, app: app.into(), key: key.into() })
    }

    /// `text` from the server without the key.
    fn hide(&self, text: &str) -> String {
        if self.key.is_empty() {
            text.to_string()
        } else {
            text.replace(&self.key, "***")
        }
    }
}

fn fail(what: impl Into<String>) -> io::Error {
    io::Error::other(what.into())
}

// ---------- AMF0 ----------

#[derive(Clone, Debug, PartialEq)]
enum Amf {
    Number(f64),
    Bool(bool),
    Text(String),
    Object(Vec<(String, Amf)>),
    Null,
}

impl Amf {
    fn write(&self, out: &mut Vec<u8>) {
        fn name(s: &str, out: &mut Vec<u8>) {
            out.extend((s.len() as u16).to_be_bytes());
            out.extend(s.as_bytes());
        }
        match self {
            Amf::Number(n) => {
                out.push(0);
                out.extend(n.to_be_bytes());
            }
            Amf::Bool(b) => out.extend([1, *b as u8]),
            Amf::Text(s) => {
                out.push(2);
                name(s, out);
            }
            Amf::Object(v) => {
                out.push(3);
                for (k, a) in v {
                    name(k, out);
                    a.write(out);
                }
                out.extend([0, 0, 9]);
            }
            Amf::Null => out.push(5),
        }
    }

    /// The first value of `b`, which moves past it.
    fn read(b: &mut &[u8], depth: u8) -> Option<Amf> {
        fn take<'a>(b: &mut &'a [u8], n: usize) -> Option<&'a [u8]> {
            let (a, rest) = b.split_at_checked(n)?;
            *b = rest;
            Some(a)
        }
        fn text(b: &mut &[u8]) -> Option<String> {
            let n = u16::from_be_bytes(take(b, 2)?.try_into().ok()?);
            Some(String::from_utf8_lossy(take(b, n as usize)?).into_owned())
        }
        if depth > 8 {
            return None;
        }
        Some(match take(b, 1)?[0] {
            0 => Amf::Number(f64::from_be_bytes(take(b, 8)?.try_into().ok()?)),
            1 => Amf::Bool(take(b, 1)?[0] != 0),
            2 => Amf::Text(text(b)?),
            t @ (3 | 8) => {
                if t == 8 {
                    take(b, 4)?;
                }
                let mut v = Vec::new();
                loop {
                    let k = text(b)?;
                    if k.is_empty() && b.first() == Some(&9) {
                        take(b, 1)?;
                        break;
                    }
                    v.push((k, Amf::read(b, depth + 1)?));
                }
                Amf::Object(v)
            }
            5 | 6 => Amf::Null,
            10 => {
                let n = u32::from_be_bytes(take(b, 4)?.try_into().ok()?);
                for _ in 0..n {
                    Amf::read(b, depth + 1)?;
                }
                Amf::Null
            }
            11 => Amf::Number(f64::from_be_bytes(take(b, 10)?[..8].try_into().ok()?)),
            _ => return None,
        })
    }

    fn read_all(mut b: &[u8]) -> Vec<Amf> {
        let mut v = Vec::new();
        while let Some(a) = Amf::read(&mut b, 0) {
            v.push(a);
        }
        v
    }

    fn get(&self, key: &str) -> Option<&str> {
        match self {
            Amf::Object(v) => v.iter().find(|(k, _)| k == key).and_then(|(_, a)| match a {
                Amf::Text(s) => Some(s.as_str()),
                _ => None,
            }),
            _ => None,
        }
    }
}

// ---------- chunks ----------

/// One message in chunks: a full header, then a byte before each further part.
fn chunked(out: &mut Vec<u8>, channel: u8, kind: u8, stream: u32, ms: u32, payload: &[u8]) {
    let long = ms >= 0x00ff_ffff;
    let t = if long { 0x00ff_ffff } else { ms }.to_be_bytes();
    let n = (payload.len() as u32).to_be_bytes();
    out.extend([channel, t[1], t[2], t[3], n[1], n[2], n[3], kind]);
    out.extend(stream.to_le_bytes());
    if long {
        out.extend(ms.to_be_bytes());
    }
    for (i, part) in payload.chunks(CHUNK).enumerate() {
        if i > 0 {
            out.push(0xc0 | channel);
            if long {
                out.extend(ms.to_be_bytes());
            }
        }
        out.extend(part);
    }
}

#[derive(Debug, PartialEq)]
struct Message {
    kind: u8,
    data: Vec<u8>,
}

#[derive(Clone, Default)]
struct Channel {
    len: usize,
    kind: u8,
    long: bool,
    data: Vec<u8>,
}

/// Puts what the server sends together again.
struct Reader {
    buf: Vec<u8>,
    chunk: usize,
    channels: HashMap<u32, Channel>,
}

impl Default for Reader {
    fn default() -> Reader {
        Reader { buf: Vec::new(), chunk: 128, channels: HashMap::new() }
    }
}

impl Reader {
    /// The next whole message in what was read so far.
    fn next(&mut self) -> io::Result<Option<Message>> {
        loop {
            let Some((used, id, ch, done)) = self.one()? else { return Ok(None) };
            self.buf.drain(..used);
            if !done {
                self.channels.insert(id, ch);
                continue;
            }
            let m = Message { kind: ch.kind, data: ch.data };
            self.channels.insert(id, Channel { len: ch.len, kind: ch.kind, long: ch.long, data: Vec::new() });
            if m.kind == 1 {
                if let Some(n) = word(&m.data) {
                    self.chunk = (n as usize & 0x7fff_ffff).clamp(1, MOST);
                }
                continue;
            }
            return Ok(Some(m));
        }
    }

    /// One chunk: its size in the buffer, its channel with the chunk added, and
    /// whether the message is whole. `None`: not all of it is there.
    #[allow(clippy::type_complexity)]
    fn one(&self) -> io::Result<Option<(usize, u32, Channel, bool)>> {
        let b = &self.buf;
        let Some(&first) = b.first() else { return Ok(None) };
        let mut at = 1;
        let id = match (first & 0x3f, b.get(1), b.get(2)) {
            (0, Some(a), _) => {
                at = 2;
                *a as u32 + 64
            }
            (1, Some(a), Some(c)) => {
                at = 3;
                *a as u32 + 64 + ((*c as u32) << 8)
            }
            (0 | 1, ..) => return Ok(None),
            (n, ..) => n as u32,
        };
        let mut ch = self.channels.get(&id).cloned().unwrap_or_default();
        let head = [11, 7, 3, 0][(first >> 6) as usize];
        let Some(h) = b.get(at..at + head) else { return Ok(None) };
        at += head;
        if head >= 3 {
            ch.long = h[..3] == [0xff; 3];
        }
        if head >= 7 {
            ch.len = u32::from_be_bytes([0, h[3], h[4], h[5]]) as usize;
            ch.kind = h[6];
            ch.data.clear();
        }
        if ch.long {
            at += 4;
        }
        if ch.len > MOST {
            return Err(fail("the server does not speak RTMP"));
        }
        let part = (ch.len - ch.data.len()).min(self.chunk);
        let Some(p) = b.get(at..at + part) else { return Ok(None) };
        ch.data.extend(p);
        let done = ch.data.len() == ch.len;
        Ok(Some((at + part, id, ch, done)))
    }
}

fn word(b: &[u8]) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(..4)?.try_into().ok()?))
}

// ---------- the connection ----------

enum Wire {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Wire {
    fn socket(&self) -> &TcpStream {
        match self {
            Wire::Plain(s) => s,
            Wire::Tls(s) => &s.sock,
        }
    }

    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Wire::Plain(s) => s.read(b),
            Wire::Tls(s) => s.read(b),
        }
    }

    fn write_all(&mut self, b: &[u8]) -> io::Result<()> {
        match self {
            Wire::Plain(s) => s.write_all(b),
            Wire::Tls(s) => s.write_all(b).and_then(|_| s.flush()),
        }
    }
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    static CFG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    CFG.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let cfg = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().expect("tls versions");
        Arc::new(cfg.with_root_certificates(roots).with_no_client_auth())
    })
    .clone()
}

/// A connection that publishes.
pub struct Publisher {
    wire: Wire,
    rx: Reader,
    out: Vec<u8>,
    stream: u32,
    /// Bytes read, those told to the server, and how often it wants to hear.
    got: u64,
    told: u64,
    window: u64,
}

impl Publisher {
    /// Connects and starts to publish; the server is ready for the stream.
    pub fn connect(to: &Address) -> io::Result<Publisher> {
        Publisher::open(to, tls_config).map_err(|e| io::Error::new(e.kind(), to.hide(&e.to_string())))
    }

    fn open(to: &Address, tls: impl Fn() -> Arc<rustls::ClientConfig>) -> io::Result<Publisher> {
        let mut last = fail(format!("{}: no address", to.host));
        let mut socket = None;
        for a in (to.host.as_str(), to.port).to_socket_addrs()? {
            match TcpStream::connect_timeout(&a, CONNECT) {
                Ok(s) => {
                    socket = Some(s);
                    break;
                }
                Err(e) => last = e,
            }
        }
        let s = socket.ok_or(last)?;
        s.set_nodelay(true)?;
        s.set_write_timeout(Some(PATIENCE))?;
        s.set_read_timeout(Some(PATIENCE))?;
        let wire = if to.tls {
            let name = rustls::pki_types::ServerName::try_from(to.host.clone()).map_err(|_| fail("not a server's name"))?;
            Wire::Tls(Box::new(rustls::StreamOwned::new(rustls::ClientConnection::new(tls(), name).map_err(io::Error::other)?, s)))
        } else {
            Wire::Plain(s)
        };
        let mut p = Publisher { wire, rx: Reader::default(), out: Vec::new(), stream: 0, got: 0, told: 0, window: 2_500_000 };
        p.handshake()?;
        p.start(to)?;
        Ok(p)
    }

    fn handshake(&mut self) -> io::Result<()> {
        // Version 3, the time, a zero, and bytes the server sends back.
        let mut hello = vec![0u8; 1537];
        hello[0] = 3;
        let mut x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1;
        for b in &mut hello[9..] {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x as u8;
        }
        self.wire.write_all(&hello)?;
        let end = Instant::now() + PATIENCE;
        while self.rx.buf.len() < 1 + 2 * 1536 {
            self.read(end)?;
        }
        let answer: Vec<u8> = self.rx.buf.drain(..1 + 2 * 1536).collect();
        if answer[0] != 3 {
            return Err(fail("the server does not speak RTMP"));
        }
        self.wire.write_all(&answer[1..1537])
    }

    /// Reads what is there, waiting for it until `end`.
    fn read(&mut self, end: Instant) -> io::Result<()> {
        let mut b = [0u8; 4096];
        loop {
            if Instant::now() >= end {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "the server does not answer"));
            }
            match self.wire.read(&mut b) {
                Ok(0) => return Err(io::Error::new(io::ErrorKind::ConnectionReset, "the server closed the connection")),
                Ok(n) => {
                    self.got += n as u64;
                    self.rx.buf.extend(&b[..n]);
                    return Ok(());
                }
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
                Err(e) => return Err(e),
            }
        }
    }

    fn command(&mut self, stream: u32, parts: &[Amf]) -> io::Result<()> {
        let mut b = Vec::new();
        parts.iter().for_each(|p| p.write(&mut b));
        self.out.clear();
        chunked(&mut self.out, 3, 20, stream, 0, &b);
        self.wire.write_all(&self.out)
    }

    fn start(&mut self, to: &Address) -> io::Result<()> {
        let text = |s: &str| Amf::Text(s.into());
        self.out.clear();
        chunked(&mut self.out, 2, 1, 0, 0, &(CHUNK as u32).to_be_bytes());
        self.wire.write_all(&self.out)?;
        let port = if to.port == if to.tls { 443 } else { 1935 } { String::new() } else { format!(":{}", to.port) };
        let url = format!("{}://{}{port}/{}", if to.tls { "rtmps" } else { "rtmp" }, to.host, to.app);
        let about = vec![("app".into(), text(&to.app)), ("type".into(), text("nonprivate")), ("flashVer".into(), text("FMLE/3.0 (compatible; Lite)")), ("tcUrl".into(), Amf::Text(url))];
        self.command(0, &[text("connect"), Amf::Number(1.0), Amf::Object(about)])?;
        self.answer(1.0)?;
        self.command(0, &[text("releaseStream"), Amf::Number(2.0), Amf::Null, text(&to.key)])?;
        self.command(0, &[text("FCPublish"), Amf::Number(3.0), Amf::Null, text(&to.key)])?;
        self.command(0, &[text("createStream"), Amf::Number(4.0), Amf::Null])?;
        self.stream = match self.answer(4.0)?.get(3) {
            Some(Amf::Number(n)) => *n as u32,
            _ => return Err(fail("the server gave no stream")),
        };
        self.command(self.stream, &[text("publish"), Amf::Number(5.0), Amf::Null, text(&to.key), text("live")])?;
        self.until(|v| match v.first() {
            Some(Amf::Text(s)) if s == "onStatus" => Some(()),
            _ => None,
        })
    }

    /// Waits for the answer to the command numbered `id`.
    fn answer(&mut self, id: f64) -> io::Result<Vec<Amf>> {
        self.until(|v| match (v.first(), v.get(1)) {
            (Some(Amf::Text(s)), Some(Amf::Number(n))) if s == "_result" && *n == id => Some(v.to_vec()),
            _ => None,
        })
    }

    fn until<T>(&mut self, f: impl Fn(&[Amf]) -> Option<T>) -> io::Result<T> {
        let end = Instant::now() + PATIENCE;
        loop {
            while let Some(m) = self.rx.next()? {
                if let Some(t) = self.heard(&m)?.and_then(|v| f(&v)) {
                    return Ok(t);
                }
            }
            self.read(end)?;
        }
    }

    /// Answers what the protocol asks for; a command comes back. A refusal is an
    /// error, but for the two commands that servers may not know.
    fn heard(&mut self, m: &Message) -> io::Result<Option<Vec<Amf>>> {
        match (m.kind, m.data.as_slice()) {
            (5, d) => self.window = word(d).unwrap_or(0).max(1) as u64,
            (4, [0, 6, rest @ ..]) => {
                self.out.clear();
                chunked(&mut self.out, 2, 4, 0, 0, &[&[0, 7], rest].concat());
                self.wire.write_all(&self.out)?;
            }
            (20 | 17, d) => {
                let v = Amf::read_all(if m.kind == 17 { d.get(1..).unwrap_or(&[]) } else { d });
                let said = v.iter().find(|a| matches!(a, Amf::Object(_))).map(|a| (a.get("level").unwrap_or(""), a.get("code").unwrap_or(""), a.get("description").unwrap_or("")));
                let refused = match (v.first(), v.get(1)) {
                    (Some(Amf::Text(s)), Some(Amf::Number(n))) if s == "_error" => !(*n == 2.0 || *n == 3.0),
                    (Some(Amf::Text(s)), _) if s == "close" => true,
                    _ => said.is_some_and(|(level, code, _)| level == "error" || code.starts_with("NetStream.Unpublish")),
                };
                if refused {
                    let (_, code, text) = said.unwrap_or_default();
                    let why = [code, text].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(": ");
                    return Err(fail(if why.is_empty() { "the server refused the stream".into() } else { why }));
                }
                return Ok(Some(v));
            }
            _ => {}
        }
        Ok(None)
    }

    /// Sends one tag at the time `ms` of this connection.
    pub fn send(&mut self, tag: &Tag, ms: u32) -> io::Result<()> {
        self.out.clear();
        match tag.kind {
            flv::VIDEO => chunked(&mut self.out, 6, 9, self.stream, ms, &tag.data),
            flv::AUDIO => chunked(&mut self.out, 4, 8, self.stream, ms, &tag.data),
            flv::DATA => {
                // What a player reads first ("onMetaData") is kept by the server.
                let mut b = Vec::new();
                Amf::Text("@setDataFrame".into()).write(&mut b);
                b.extend(&tag.data);
                chunked(&mut self.out, 4, 18, self.stream, ms, &b);
            }
            _ => return Ok(()),
        }
        self.wire.write_all(&self.out)
    }

    /// Hears what the server said meanwhile, without waiting.
    pub fn listen(&mut self) -> io::Result<()> {
        self.wire.socket().set_nonblocking(true)?;
        let mut b = [0u8; 4096];
        let r = loop {
            match self.wire.read(&mut b) {
                Ok(0) => break Err(io::Error::new(io::ErrorKind::ConnectionReset, "the server closed the connection")),
                Ok(n) => {
                    self.got += n as u64;
                    self.rx.buf.extend(&b[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break Ok(()),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => break Err(e),
            }
        };
        self.wire.socket().set_nonblocking(false)?;
        // What it said last explains why it closed.
        while let Some(m) = self.rx.next()? {
            self.heard(&m)?;
        }
        r?;
        if self.got - self.told >= self.window / 2 {
            self.told = self.got;
            self.out.clear();
            chunked(&mut self.out, 2, 3, 0, 0, &(self.got as u32).to_be_bytes());
            self.wire.write_all(&self.out)?;
        }
        Ok(())
    }

    /// Says goodbye, so that the platform ends the stream at once.
    pub fn close(mut self, to: &Address) {
        let text = |s: &str| Amf::Text(s.into());
        let _ = self.command(0, &[text("FCUnpublish"), Amf::Number(6.0), Amf::Null, text(&to.key)]);
        let _ = self.command(0, &[text("deleteStream"), Amf::Number(7.0), Amf::Null, Amf::Number(self.stream as f64)]);
        let _ = self.wire.socket().shutdown(std::net::Shutdown::Write);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_split_and_hide_the_key() {
        let a = Address::parse("rtmp://127.0.0.1:1936/live/se/cret?a=b/c").unwrap();
        assert_eq!((a.tls, a.host.as_str(), a.port, a.app.as_str(), a.key.as_str()), (false, "127.0.0.1", 1936, "live/se", "cret?a=b/c"));
        assert_eq!(format!("{a:?}"), "rtmp://127.0.0.1:1936/live/se/***");
        assert_eq!(a.hide("no stream cret?a=b/c here"), "no stream *** here");
        let b = Address::parse("rtmps://live.example:443/rtmp/k").unwrap();
        assert_eq!((b.tls, b.port), (true, 443));
        assert_eq!(Address::parse("rtmp://h/app/k").unwrap().port, 1935);
        assert_eq!(Address::parse("rtmp://[::1]:19/app/k").unwrap().host, "::1");
        for bad in ["http://h/a/k", "rtmp://h", "rtmp://h/k", "rtmp:///a/k", "rtmp://h:x/a/k"] {
            assert!(Address::parse(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn values_go_there_and_back() {
        let v = vec![Amf::Text("connect".into()), Amf::Number(1.5), Amf::Object(vec![("a".into(), Amf::Bool(true)), ("b".into(), Amf::Text("x".into()))]), Amf::Null];
        let mut b = Vec::new();
        v.iter().for_each(|a| a.write(&mut b));
        assert_eq!(Amf::read_all(&b), v);
        // Cut anywhere, it ends without a panic.
        for n in 0..b.len() {
            Amf::read_all(&b[..n]);
        }
    }

    #[test]
    fn messages_survive_any_cut() {
        let long: Vec<u8> = (0..10_000u32).map(|n| n as u8).collect();
        let mut b = Vec::new();
        chunked(&mut b, 2, 1, 0, 0, &(CHUNK as u32).to_be_bytes());
        chunked(&mut b, 6, 9, 1, 0x0100_0000, &long);
        chunked(&mut b, 3, 20, 0, 5, b"hi");
        for step in [1, 7, 4096, b.len()] {
            let mut r = Reader::default();
            let mut got = Vec::new();
            for part in b.chunks(step) {
                r.buf.extend(part);
                while let Some(m) = r.next().unwrap() {
                    got.push(m);
                }
            }
            assert_eq!(got, [Message { kind: 9, data: long.clone() }, Message { kind: 20, data: b"hi".to_vec() }], "{step}");
        }
    }

    trait Both: Read + Write {}
    impl<T: Read + Write> Both for T {}

    /// A server for one publisher: it takes the key "good" and gives what it got.
    fn serve(mut s: impl Both) -> Vec<Message> {
        let mut hello = vec![0; 1537];
        s.read_exact(&mut hello).unwrap();
        s.write_all(&[&[3u8][..], &[0; 1536], &hello[1..]].concat()).unwrap();
        s.read_exact(&mut hello[1..]).unwrap();
        let mut r = Reader::default();
        let mut got = Vec::new();
        let mut b = [0u8; 700];
        loop {
            match s.read(&mut b) {
                Ok(n) if n > 0 => r.buf.extend(&b[..n]),
                _ => return got,
            }
            while let Some(m) = r.next().unwrap() {
                if m.kind != 20 {
                    got.push(m);
                    continue;
                }
                let v = Amf::read_all(&m.data);
                let (Some(Amf::Text(what)), Some(id)) = (v.first(), v.get(1).cloned()) else { panic!("{v:?}") };
                let text = |s: &str| Amf::Text(s.into());
                let status = |level: &str, code: &str, more: String| Amf::Object(vec![("level".into(), text(level)), ("code".into(), text(code)), ("description".into(), Amf::Text(more))]);
                let answer = match what.as_str() {
                    "connect" => vec![text("_result"), id, Amf::Null, status("status", "NetConnection.Connect.Success", String::new())],
                    "FCPublish" => vec![text("_error"), id, Amf::Null, status("error", "NetConnection.Call.Failed", String::new())],
                    "createStream" => vec![text("_result"), id, Amf::Null, Amf::Number(7.0)],
                    "publish" => {
                        let Some(Amf::Text(key)) = v.get(3) else { panic!("{v:?}") };
                        let ok = key == "good";
                        vec![text("onStatus"), Amf::Number(0.0), Amf::Null, status(if ok { "status" } else { "error" }, if ok { "NetStream.Publish.Start" } else { "NetStream.Publish.BadName" }, format!("stream {key}"))]
                    }
                    _ => continue,
                };
                let (mut data, mut out) = (Vec::new(), Vec::new());
                answer.iter().for_each(|a| a.write(&mut data));
                // An acknowledgement size and a ping come along.
                chunked(&mut out, 2, 5, 0, 0, &5000u32.to_be_bytes());
                chunked(&mut out, 2, 4, 0, 0, &[0, 6, 1, 2, 3, 4]);
                // Servers cut at 128 bytes until they say otherwise.
                chunked(&mut out, 2, 1, 0, 0, &(CHUNK as u32).to_be_bytes());
                chunked(&mut out, 3, 20, 0, 0, &data);
                s.write_all(&out).unwrap();
            }
        }
    }

    fn publish(to: &Address, tls: impl Fn() -> Arc<rustls::ClientConfig>) -> io::Result<()> {
        let mut p = Publisher::open(to, tls)?;
        for ms in 0..3 {
            p.send(&Tag { kind: flv::VIDEO, ms: 0, data: vec![0x17; 9000] }, ms * 33)?;
            p.listen()?;
        }
        p.close(to);
        Ok(())
    }

    #[test]
    fn a_server_gets_the_stream_or_says_why_not() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || [serve(l.accept().unwrap().0), serve(l.accept().unwrap().0)]);
        publish(&Address::parse(&format!("rtmp://127.0.0.1:{port}/live/good")).unwrap(), tls_config).unwrap();
        let e = Publisher::connect(&Address::parse(&format!("rtmp://127.0.0.1:{port}/live/a-secret")).unwrap()).err().unwrap().to_string();
        assert_eq!(e, "NetStream.Publish.BadName: stream ***");
        let [got, none] = server.join().unwrap();
        assert_eq!(got.iter().filter(|m| m.kind == 9 && m.data == [0x17; 9000]).count(), 3);
        assert!(got.iter().any(|m| m.kind == 4 && m.data == [0, 7, 1, 2, 3, 4]), "the ping is answered");
        assert!(none.iter().all(|m| m.kind != 9));
    }

    #[test]
    fn rtmps_speaks_tls() {
        // A certificate made now: none is kept with the sources.
        let dir = std::env::temp_dir().join(format!("lite-rtmps-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let openssl = |a: &str| std::process::Command::new("openssl").args(a.split(' ')).current_dir(&dir).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        let made = openssl("req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 -subj /CN=localhost -addext subjectAltName=DNS:localhost -addext basicConstraints=critical,CA:FALSE -keyout k.pem -outform DER -out c.der")
            && openssl("pkcs8 -topk8 -nocrypt -in k.pem -outform DER -out k.der");
        let read = |n: &str| std::fs::read(dir.join(n)).unwrap();
        if !made {
            let _ = std::fs::remove_dir_all(&dir);
            return eprintln!("skipped: no openssl");
        }
        let cert = rustls::pki_types::CertificateDer::from(read("c.der"));
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(read("k.der"));
        let _ = std::fs::remove_dir_all(&dir);
        let provider = || Arc::new(rustls::crypto::ring::default_provider());
        let theirs = rustls::ServerConfig::builder_with_provider(provider()).with_safe_default_protocol_versions().unwrap().with_no_client_auth().with_single_cert(vec![cert.clone()], key.into()).unwrap();
        let mut roots = rustls::RootCertStore::empty();
        roots.add(cert).unwrap();
        let ours = Arc::new(rustls::ClientConfig::builder_with_provider(provider()).with_safe_default_protocol_versions().unwrap().with_root_certificates(roots).with_no_client_auth());

        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let conn = |c: &rustls::ServerConfig| rustls::ServerConnection::new(Arc::new(c.clone())).unwrap();
            let good = serve(rustls::StreamOwned::new(conn(&theirs), l.accept().unwrap().0));
            // The second client does not trust it and leaves.
            let mut s = rustls::StreamOwned::new(conn(&theirs), l.accept().unwrap().0);
            (good, s.read(&mut [0; 10]).is_err())
        });
        let to = Address::parse(&format!("rtmps://localhost:{port}/live/good")).unwrap();
        publish(&to, || ours.clone()).unwrap();
        assert!(Publisher::connect(&to).is_err(), "an unknown certificate is refused");
        let (got, refused) = server.join().unwrap();
        assert_eq!(got.iter().filter(|m| m.kind == 9).count(), 3);
        assert!(refused);
    }

    #[test]
    fn nonsense_is_refused() {
        let mut r = Reader { buf: vec![0x03, 0, 0, 0, 0xff, 0xff, 0xff, 20, 0, 0, 0, 0], ..Reader::default() };
        assert!(r.next().is_err());
    }
}
