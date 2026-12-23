//! A tiny HTTP server for the tests: fixed answers by `METHOD /path`, every
//! request recorded. No real AI server is ever contacted by the tests.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

type Routes = Vec<(&'static str, u16, Vec<u8>)>;

pub struct Server {
    port: u16,
    stop: Arc<AtomicBool>,
    seen: Arc<Mutex<Vec<(String, String, String)>>>,
    routes: Arc<Mutex<Routes>>,
}

impl Server {
    pub fn start(routes: Routes) -> Server {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let routes = Arc::new(Mutex::new(routes));
        let (st, sn, rt) = (stop.clone(), seen.clone(), routes.clone());
        std::thread::spawn(move || {
            for c in l.incoming() {
                if st.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(c) = c {
                    let (sn, rt) = (sn.clone(), rt.clone());
                    std::thread::spawn(move || serve(c, &sn, &rt));
                }
            }
        });
        Server { port, stop, seen, routes }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Changes or adds the answer for a route.
    pub fn set(&self, route: &'static str, status: u16, body: impl Into<Vec<u8>>) {
        let mut r = self.routes.lock().unwrap();
        r.retain(|(k, _, _)| *k != route);
        r.push((route, status, body.into()));
    }

    /// `(METHOD /path, body)` of every request so far.
    pub fn requests(&self) -> Vec<(String, String)> {
        self.seen.lock().unwrap().iter().map(|(a, _, b)| (a.clone(), b.clone())).collect()
    }

    pub fn headers(&self) -> Vec<String> {
        self.seen.lock().unwrap().iter().map(|(_, h, _)| h.clone()).collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

fn serve(mut c: TcpStream, seen: &Mutex<Vec<(String, String, String)>>, routes: &Mutex<Routes>) {
    let mut raw = Vec::new();
    let mut buf = [0u8; 8192];
    let (head, body) = loop {
        let Ok(n) = c.read(&mut buf) else { return };
        if n == 0 {
            return;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..i]).to_string();
            let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
            while raw.len() < i + 4 + len {
                let Ok(n) = c.read(&mut buf) else { return };
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&buf[..n]);
            }
            break (head, String::from_utf8_lossy(&raw[i + 4..]).to_string());
        }
    };
    let line = head.lines().next().unwrap_or("").to_string();
    let mut parts = line.split_whitespace();
    let (m, p) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let route = format!("{m} {}", p.split('?').next().unwrap_or(""));
    seen.lock().unwrap().push((route.clone(), head.clone(), body));
    let (status, body) = routes.lock().unwrap().iter().find(|(k, _, _)| *k == route).map(|(_, s, b)| (*s, b.clone())).unwrap_or((404, b"{}".to_vec()));
    let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    let _ = c.write_all(&body);
}

#[cfg(feature = "net")]
#[derive(Default)]
struct Shelf {
    files: Vec<(String, Vec<u8>)>,
    moved: Vec<(String, String)>,
    closed: Vec<String>,
    heads: Vec<String>,
    /// Bytes given before a drop, and how many more drops.
    cut: (usize, u32),
    whole_only: bool,
}

/// A server of files for the downloads: ranges, connections that drop,
/// redirects, refusals.
#[cfg(feature = "net")]
pub struct Files {
    port: u16,
    stop: Arc<AtomicBool>,
    shelf: Arc<Mutex<Shelf>>,
}

#[cfg(feature = "net")]
impl Files {
    pub fn start(files: Vec<(&str, Vec<u8>)>) -> Files {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let stop = Arc::new(AtomicBool::new(false));
        let shelf = Arc::new(Mutex::new(Shelf { files: files.into_iter().map(|(p, d)| (p.to_string(), d)).collect(), ..Shelf::default() }));
        let (st, sh) = (stop.clone(), shelf.clone());
        std::thread::spawn(move || {
            for c in l.incoming() {
                if st.load(Ordering::SeqCst) {
                    break;
                }
                if let Ok(c) = c {
                    let sh = sh.clone();
                    std::thread::spawn(move || give(c, &sh));
                }
            }
        });
        Files { port, stop, shelf }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    pub fn put(&self, path: &str, data: Vec<u8>) {
        let mut s = self.shelf.lock().unwrap();
        s.files.retain(|f| f.0 != path);
        s.files.push((path.to_string(), data));
    }

    /// The next `times` answers stop after `bytes`.
    pub fn cut(&self, bytes: usize, times: u32) {
        self.shelf.lock().unwrap().cut = (bytes, times);
    }

    pub fn no_ranges(&self) {
        self.shelf.lock().unwrap().whole_only = true;
    }

    pub fn redirect(&self, from: &str, to: String) {
        self.shelf.lock().unwrap().moved.push((from.to_string(), to));
    }

    pub fn deny(&self, path: &str) {
        self.shelf.lock().unwrap().closed.push(path.to_string());
    }

    pub fn heads(&self) -> Vec<String> {
        self.shelf.lock().unwrap().heads.clone()
    }

    /// Where each request asked to start.
    pub fn ranges(&self) -> Vec<Option<u64>> {
        self.heads().iter().map(|h| start_of(h)).collect()
    }
}

#[cfg(feature = "net")]
impl Drop for Files {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(("127.0.0.1", self.port));
    }
}

#[cfg(feature = "net")]
fn start_of(head: &str) -> Option<u64> {
    head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=")?.trim_end_matches('-').parse().ok())
}

#[cfg(feature = "net")]
fn give(mut c: TcpStream, shelf: &Mutex<Shelf>) {
    let mut raw = Vec::new();
    let mut buf = [0u8; 4096];
    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
        match c.read(&mut buf) {
            Ok(n) if n > 0 => raw.extend_from_slice(&buf[..n]),
            _ => return,
        }
    }
    let head = String::from_utf8_lossy(&raw).to_string();
    let target = head.split_whitespace().nth(1).unwrap_or("").to_string();
    let path = target.split('?').next().unwrap_or("").to_string();
    let answer = {
        let mut s = shelf.lock().unwrap();
        s.heads.push(head.clone());
        if let Some((_, to)) = s.moved.iter().find(|m| m.0 == path) {
            Err(format!("302 Found\r\nLocation: {to}"))
        } else if s.closed.contains(&path) {
            Err("403 Forbidden".to_string())
        } else {
            // A file named with its query comes before the plain path.
            match s.files.iter().find(|f| f.0 == target).or_else(|| s.files.iter().find(|f| f.0 == path)).map(|f| f.1.clone()) {
                None => Err("404 Not Found".to_string()),
                Some(d) => {
                    let at = start_of(&head).filter(|_| !s.whole_only).map(|a| (a as usize).min(d.len()));
                    let from = at.unwrap_or(0);
                    let mut end = d.len();
                    if s.cut.1 > 0 && end - from > s.cut.0 {
                        s.cut.1 -= 1;
                        end = from + s.cut.0;
                    }
                    let first = match at {
                        Some(a) => format!("206 Partial Content\r\nContent-Range: bytes {a}-{}/{}", d.len() - 1, d.len()),
                        None => "200 OK".to_string(),
                    };
                    Ok((first, d.len() - from, d[from..end].to_vec()))
                }
            }
        }
    };
    match answer {
        Err(line) => {
            let _ = write!(c, "HTTP/1.1 {line}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
        Ok((first, len, body)) => {
            let _ = write!(c, "HTTP/1.1 {first}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n");
            let _ = c.write_all(&body);
        }
    }
}
