//! A small blocking HTTP/1.1 client for audio: GET with redirects, ranges,
//! chunked bodies, TLS through rustls, and Shoutcast's `ICY 200 OK` status
//! line, which general HTTP clients refuse.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub const USER_AGENT: &str = "Lite/0.1 (lite-audio)";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const READ_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    /// Path and query, starting with `/`.
    pub path: String,
}

impl Url {
    pub fn parse(s: &str) -> Option<Url> {
        let s = s.trim();
        let (tls, rest) = match s.strip_prefix("https://") {
            Some(r) => (true, r),
            None => (false, s.strip_prefix("http://")?),
        };
        let (auth, path) = match rest.find(['/', '?', '#']) {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, "/"),
        };
        let path = path.split('#').next().unwrap_or("/");
        let path = if path.starts_with('?') { format!("/{path}") } else { path.to_string() };
        let auth = auth.rsplit('@').next().unwrap_or(auth);
        let (host, port) = if let Some(v6) = auth.strip_prefix('[') {
            let (h, rest) = v6.split_once(']')?;
            (h.to_string(), rest.strip_prefix(':').and_then(|p| p.parse().ok()))
        } else {
            match auth.rsplit_once(':') {
                Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h.to_string(), p.parse().ok()),
                _ => (auth.to_string(), None),
            }
        };
        if host.is_empty() {
            return None;
        }
        Some(Url { tls, port: port.unwrap_or(if tls { 443 } else { 80 }), host, path: if path.is_empty() { "/".into() } else { path } })
    }

    /// Resolves a `Location` header against this URL.
    pub fn join(&self, loc: &str) -> Option<Url> {
        if loc.starts_with("http://") || loc.starts_with("https://") {
            return Url::parse(loc);
        }
        let scheme = if self.tls { "https" } else { "http" };
        let base = format!("{scheme}://{}:{}", if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() }, self.port);
        if let Some(rest) = loc.strip_prefix("//") {
            return Url::parse(&format!("{scheme}://{rest}"));
        }
        if loc.starts_with('/') {
            return Url::parse(&format!("{base}{loc}"));
        }
        let dir = self.path.split('?').next().unwrap_or("/");
        let dir = &dir[..dir.rfind('/').map(|i| i + 1).unwrap_or(1)];
        Url::parse(&format!("{base}{dir}{loc}"))
    }

    fn host_header(&self) -> String {
        let h = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if (self.tls && self.port == 443) || (!self.tls && self.port == 80) {
            h
        } else {
            format!("{h}:{}", self.port)
        }
    }
}

/// Something that ends the connection from another thread (a seek, a stop).
#[derive(Clone)]
pub struct Closer(Arc<TcpStream>);

impl Closer {
    pub fn close(&self) {
        let _ = self.0.shutdown(Shutdown::Both);
    }
}

trait Conn: Read + Write + Send {}
impl<T: Read + Write + Send> Conn for T {}

pub struct Response {
    pub status: u16,
    /// Header names in lower case.
    pub headers: HashMap<String, String>,
    pub url: Url,
    body: Box<dyn Read + Send>,
    pub closer: Closer,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    pub fn content_length(&self) -> Option<u64> {
        if self.headers.get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked")) {
            return None;
        }
        self.header("content-length").and_then(|v| v.trim().parse().ok())
    }

    /// The total size from `Content-Range` (a 206), else the length.
    pub fn total_length(&self) -> Option<u64> {
        if let Some(r) = self.header("content-range") {
            return r.rsplit('/').next().and_then(|t| t.trim().parse().ok());
        }
        self.content_length()
    }

    pub fn accepts_ranges(&self) -> bool {
        self.status == 206 || self.header("accept-ranges").is_some_and(|v| v.contains("bytes"))
    }

    pub fn content_type(&self) -> String {
        self.header("content-type").unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase()
    }

    pub fn into_body(self) -> (Box<dyn Read + Send>, Closer) {
        (self.body, self.closer)
    }

    /// The whole body, at most `max` bytes.
    pub fn bytes(self, max: usize) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        self.body.take(max as u64).read_to_end(&mut out)?;
        Ok(out)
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
        let cfg = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("tls versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        Arc::new(cfg)
    })
    .clone()
}

fn connect(url: &Url) -> io::Result<(Box<dyn Conn>, Closer)> {
    let addrs: Vec<_> = (url.host.as_str(), url.port).to_socket_addrs()?.collect();
    let mut last = io::Error::new(io::ErrorKind::NotFound, format!("{}: no address", url.host));
    for a in addrs {
        match TcpStream::connect_timeout(&a, CONNECT_TIMEOUT) {
            Ok(s) => {
                s.set_read_timeout(Some(READ_TIMEOUT))?;
                s.set_write_timeout(Some(READ_TIMEOUT))?;
                let _ = s.set_nodelay(true);
                let closer = Closer(Arc::new(s.try_clone()?));
                if !url.tls {
                    return Ok((Box::new(s), closer));
                }
                let name = rustls::pki_types::ServerName::try_from(url.host.clone()).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
                let conn = rustls::ClientConnection::new(tls_config(), name).map_err(io::Error::other)?;
                return Ok((Box::new(rustls::StreamOwned::new(conn, s)), closer));
            }
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// GET `url`, following up to five redirects. `from`: a byte offset (a
/// `Range` request); `icy`: ask for in-stream titles.
pub fn get(url: &str, from: u64, icy: bool) -> io::Result<Response> {
    let mut u = Url::parse(url).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("not an http(s) URL: {url}")))?;
    for _ in 0..6 {
        let (mut conn, closer) = connect(&u)?;
        let mut req = format!("GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: {USER_AGENT}\r\nAccept: */*\r\nConnection: close\r\n", u.path, u.host_header());
        if icy {
            req.push_str("Icy-MetaData: 1\r\n");
        }
        if from > 0 {
            req.push_str(&format!("Range: bytes={from}-\r\n"));
        }
        req.push_str("\r\n");
        conn.write_all(req.as_bytes())?;
        conn.flush()?;
        let mut r = BufReader::with_capacity(16 * 1024, conn);
        let (status, headers) = read_head(&mut r)?;
        if (300..400).contains(&status) {
            if let Some(next) = headers.get("location").and_then(|l| u.join(l)) {
                u = next;
                continue;
            }
        }
        if status >= 400 {
            return Err(io::Error::other(format!("HTTP {status}")));
        }
        let chunked = headers.get("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        let body: Box<dyn Read + Send> = if chunked {
            Box::new(Chunked { inner: r, left: 0, done: false })
        } else if let Some(n) = headers.get("content-length").and_then(|v| v.trim().parse::<u64>().ok()) {
            Box::new(r.take(n))
        } else {
            Box::new(r)
        };
        return Ok(Response { status, headers, url: u, body, closer });
    }
    Err(io::Error::other("too many redirects"))
}

fn read_head(r: &mut impl BufRead) -> io::Result<(u16, HashMap<String, String>)> {
    let mut line = String::new();
    r.read_line(&mut line)?;
    // "HTTP/1.1 200 OK" or Shoutcast's "ICY 200 OK".
    let mut parts = line.split_whitespace();
    let proto = parts.next().unwrap_or("");
    if !(proto.starts_with("HTTP/") || proto == "ICY") {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not an HTTP answer"));
    }
    let status: u16 = parts.next().and_then(|s| s.parse().ok()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no status"))?;
    let mut headers = HashMap::new();
    let mut total = line.len();
    loop {
        line.clear();
        let n = r.read_line(&mut line)?;
        total += n;
        if n == 0 || line == "\r\n" || line == "\n" || total > 64 * 1024 {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }
    Ok((status, headers))
}

struct Chunked<R> {
    inner: R,
    left: u64,
    done: bool,
}

impl<R: BufRead> Read for Chunked<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.done {
            return Ok(0);
        }
        if self.left == 0 {
            let mut line = String::new();
            self.inner.read_line(&mut line)?;
            if line.trim().is_empty() {
                line.clear();
                self.inner.read_line(&mut line)?;
            }
            let size = line.trim().split(';').next().unwrap_or("");
            self.left = u64::from_str_radix(size, 16).map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad chunk"))?;
            if self.left == 0 {
                self.done = true;
                return Ok(0);
            }
        }
        let n = buf.len().min(self.left as usize);
        let n = self.inner.read(&mut buf[..n])?;
        if n == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        self.left -= n as u64;
        Ok(n)
    }
}

/// The first stream address of a playlist file (`.m3u`, `.pls`, `.xspf`
/// are not followed further).
pub fn playlist_entry(text: &str) -> Option<String> {
    for line in text.lines() {
        let l = line.trim();
        let v = l.split_once('=').filter(|(k, _)| k.to_ascii_lowercase().starts_with("file")).map(|(_, v)| v.trim()).unwrap_or(l);
        if v.starts_with("http://") || v.starts_with("https://") {
            return Some(v.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let u = Url::parse("https://a.example:8443/x/y.mp3?z=1#f").unwrap();
        assert_eq!((u.tls, u.host.as_str(), u.port, u.path.as_str()), (true, "a.example", 8443, "/x/y.mp3?z=1"));
        let u = Url::parse("http://h.example").unwrap();
        assert_eq!((u.port, u.path.as_str()), (80, "/"));
        let u = Url::parse("http://[::1]:8000/s").unwrap();
        assert_eq!((u.host.as_str(), u.port), ("::1", 8000));
        assert_eq!(u.host_header(), "[::1]:8000");
        assert!(Url::parse("ftp://x").is_none());
        let base = Url::parse("http://h.example/a/b.pls").unwrap();
        assert_eq!(base.join("c.mp3").unwrap().path, "/a/c.mp3");
        assert_eq!(base.join("/d").unwrap().path, "/d");
        assert_eq!(base.join("https://o.example/e").unwrap().host, "o.example");
    }

    #[test]
    fn heads_and_chunks() {
        let mut r = io::Cursor::new(b"ICY 200 OK\r\nicy-metaint: 16000\r\nContent-Type: audio/mpeg\r\n\r\nbody".to_vec());
        let (s, h) = read_head(&mut r).unwrap();
        assert_eq!(s, 200);
        assert_eq!(h["icy-metaint"], "16000");
        let mut c = Chunked { inner: io::Cursor::new(b"4\r\nabcd\r\n3\r\nefg\r\n0\r\n\r\n".to_vec()), left: 0, done: false };
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        assert_eq!(out, "abcdefg");
    }

    #[test]
    fn playlists() {
        assert_eq!(playlist_entry("[playlist]\nFile1=http://s.example/live\nTitle1=x").as_deref(), Some("http://s.example/live"));
        assert_eq!(playlist_entry("#EXTM3U\n#EXTINF:-1,x\nhttps://s.example/a.mp3\n").as_deref(), Some("https://s.example/a.mp3"));
        assert_eq!(playlist_entry("nothing"), None);
    }
}
