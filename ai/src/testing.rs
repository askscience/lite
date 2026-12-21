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
