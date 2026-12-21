//! The public gate in front of Gokapi.
//!
//! Tailscale Funnel (or the user's reverse proxy) publishes the whole port it
//! points at. Pointed straight at Gokapi, that would expose its admin login,
//! its REST API, the public upload form and the setup pages to the internet.
//! Lite never uses any of those through the public URL, so a tiny HTTP/1.1
//! filter sits between them. It forwards only what a recipient's browser needs
//! to open a share link ([`is_allowed`]) and answers 404 for the rest.
//!
//! Each client connection carries exactly one request: the gate rewrites the
//! request to `Connection: close`, so Gokapi closes after its response and no
//! second, unchecked request can ride the same connection (keep-alive or
//! smuggling). Recipients' browsers simply open a new connection per request.
//!
//! Ported from LiteAura's tokio gate to plain threads (one per connection and
//! direction, small stacks): the share daemon has no runtime, and while
//! nobody downloads the gate is one thread blocked in `accept`. Before
//! forwarding, it asks its [`Upstream`] to make sure Gokapi runs, so Gokapi
//! itself can sleep while no link is used (`lite-files --share-daemon`).

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

/// Largest request head accepted (request line + headers).
const MAX_HEAD: usize = 16 * 1024;
/// Time a client gets to send its request head.
const HEAD_TIMEOUT: Duration = Duration::from_secs(15);

/// Exact paths of Gokapi v2.2.4's public download pages and their assets.
const EXACT: &[&str] = &[
    "/d",            // download page (GET) and its password form (POST)
    "/downloadFile", // the download itself
    "/error",        // "file not found / expired" page
    "/main.wasm",    // client-side decryption (end-to-end encrypted files)
    "/robots.txt",
    "/site.webmanifest",
    "/favicon.ico",
    "/favicon-16x16.png",
    "/favicon-32x32.png",
    "/favicon-apple-touch-icon.png",
];

/// Path prefixes of public routes and static asset folders.
const PREFIXES: &[&str] = &[
    "/d/",       // /d/{id}/{filename} → redirect to /d?id=
    "/dh/",      // /dh/{id}/{filename} → direct download with name
    "/h/",       // hotlinks (images)
    "/hotlink/", // hotlinks, legacy form
    "/assets/",  // bootstrap, jquery, icons
    "/css/",
    "/js/",
    "/serviceworker/", // StreamSaver for end-to-end downloads
    "/custom/",        // Lite's theme (custom.css / public.js)
];

/// Paths that accept a request body.
const POST_PATHS: &[&str] = &["/d", "/downloadFile"];

/// True when a request for `target` with `method` may reach Gokapi.
///
/// Only origin-form targets (`/path?query`) pass. Anything that could be
/// resolved to a different path upstream (`..`, encoded dots or slashes,
/// backslashes) is refused outright instead of being normalised here.
pub fn is_allowed(method: &str, target: &str) -> bool {
    if !target.starts_with('/') || target.starts_with("//") {
        return false;
    }
    let path = target.split(['?', '#']).next().unwrap_or("");
    let lower = path.to_ascii_lowercase();
    if lower.contains("..")
        || lower.contains("%2e")
        || lower.contains("%2f")
        || lower.contains("%5c")
        || lower.contains('\\')
        || lower.contains("%00")
    {
        return false;
    }
    // Gokapi serves `custom/` with a directory-listing file server, and
    // `custom/s/` holds one metadata file per share: a listing would reveal
    // every live link. Only plain file names pass there, never directories.
    if path.starts_with("/custom") && !is_custom_file(path) {
        return false;
    }
    let listed = EXACT.contains(&path) || PREFIXES.iter().any(|p| path.starts_with(p));
    match method {
        "GET" | "HEAD" => listed,
        "POST" => POST_PATHS.contains(&path),
        _ => false,
    }
}

/// `/custom/<file>.<ext>` or `/custom/s/<id>.json`: a file, not a folder.
fn is_custom_file(path: &str) -> bool {
    let Some(rest) = path.strip_prefix("/custom/") else {
        return false;
    };
    let ok_name = |n: &str| {
        !n.is_empty()
            && n.contains('.')
            && !n.starts_with('.')
            && n.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    };
    match rest.split_once('/') {
        None => ok_name(rest),
        Some(("s", name)) => ok_name(name) && name.ends_with(".json") && !name.contains('/'),
        Some(_) => false,
    }
}

/// Rewrite a request head for the single forwarded request: keep the request
/// line and headers, drop hop-by-hop connection headers, force `close`.
/// Returns `(method, target, new_head)` or `None` when the head is malformed.
pub fn rewrite_head(head: &str) -> Option<(String, String, String)> {
    let mut lines = head.split("\r\n");
    let request_line = lines.next()?;
    let mut parts = request_line.split(' ');
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();
    let version = parts.next()?;
    if parts.next().is_some() || !version.starts_with("HTTP/1.") || method.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(head.len() + 32);
    out.push_str(request_line);
    out.push_str("\r\n");
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let name = line
            .split(':')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "connection" | "keep-alive" | "proxy-connection" | "upgrade" | "te"
        ) {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str("Connection: close\r\n\r\n");
    Some((method, target, out))
}

const NOT_FOUND: &[u8] = b"HTTP/1.1 404 Not Found\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 10\r\nConnection: close\r\n\r\nNot found\n";
const BAD_REQUEST: &[u8] =
    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const BAD_GATEWAY: &[u8] =
    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// Find the end of the request head (`\r\n\r\n`), returning its length.
fn head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4)
}

const SERVICE_UNAVAILABLE: &[u8] = b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nRetry-After: 5\r\nConnection: close\r\n\r\n";
/// Connections served at once; more get 503.
const MAX_CONNECTIONS: usize = 64;
const STACK: usize = 128 * 1024;
const BUF: usize = 16 * 1024;

/// What the gate forwards to.
pub trait Upstream: Send + Sync + 'static {
    /// Make sure Gokapi answers on its port (start it, wait for it); false
    /// when it cannot.
    fn ensure(&self) -> bool;
    /// A forwarded request starts.
    fn begin(&self) {}
    /// A forwarded request ended.
    fn end(&self) {}
}

/// One counted connection; the count drops with it.
struct Slot(Arc<AtomicUsize>);

impl Slot {
    fn take(n: &Arc<AtomicUsize>) -> Slot {
        n.fetch_add(1, Ordering::SeqCst);
        Slot(n.clone())
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A running gate: one listening socket and its accept thread.
pub struct Gate {
    port: u16,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Gate {
    /// Listen on `127.0.0.1:listen_port` and forward allowed requests to
    /// `127.0.0.1:upstream_port`. The port is bound here, so a taken port is
    /// the caller's error.
    pub fn start(listen_port: u16, upstream_port: u16, up: Arc<dyn Upstream>) -> Result<Gate, String> {
        let listener = TcpListener::bind(("127.0.0.1", listen_port)).map_err(|e| format!("share gate: cannot listen on port {listen_port}: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let stop = Arc::new(AtomicBool::new(false));
        let stop2 = stop.clone();
        let active = Arc::new(AtomicUsize::new(0));
        let thread = std::thread::Builder::new()
            .name("share-gate".into())
            .stack_size(STACK)
            .spawn(move || {
                for conn in listener.incoming() {
                    if stop2.load(Ordering::SeqCst) {
                        break;
                    }
                    let Ok(mut conn) = conn else { continue };
                    if active.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                        let _ = conn.write_all(SERVICE_UNAVAILABLE);
                        continue;
                    }
                    let slot = Slot::take(&active);
                    let up = up.clone();
                    // A failed spawn drops the closure, and the slot with it.
                    let _ = std::thread::Builder::new().name("share-conn".into()).stack_size(STACK).spawn(move || {
                        let _slot = slot;
                        handle(conn, upstream_port, &*up);
                    });
                }
            })
            .map_err(|e| format!("share gate thread: {e}"))?;
        Ok(Gate { port, stop, thread: Some(thread) })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Stop listening (open transfers finish on their own threads).
    pub fn stop(mut self) {
        self.halt();
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wake the accept.
        let _ = TcpStream::connect(("127.0.0.1", self.port));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.halt();
        }
    }
}

/// Read one request head from `client`; `None` when it is too big, too slow
/// or the client went away (an answer was sent when one makes sense).
fn read_head(client: &mut TcpStream) -> Option<(Vec<u8>, usize)> {
    let _ = client.set_read_timeout(Some(HEAD_TIMEOUT));
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(n) = head_end(&buf) {
            return Some((buf, n));
        }
        if buf.len() >= MAX_HEAD {
            let _ = client.write_all(BAD_REQUEST);
            return None;
        }
        match client.read(&mut chunk) {
            Ok(0) | Err(_) => return None,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
}

fn handle(mut client: TcpStream, upstream_port: u16, up: &dyn Upstream) {
    let Some((buf, head_len)) = read_head(&mut client) else { return };
    let Ok(head) = std::str::from_utf8(&buf[..head_len]) else {
        let _ = client.write_all(BAD_REQUEST);
        return;
    };
    let Some((method, target, new_head)) = rewrite_head(head.trim_end_matches("\r\n")) else {
        let _ = client.write_all(BAD_REQUEST);
        return;
    };
    if !is_allowed(&method, &target) {
        let _ = client.write_all(NOT_FOUND);
        let _ = client.shutdown(Shutdown::Both);
        return;
    }
    up.begin();
    forward(client, upstream_port, up, new_head.as_bytes(), &buf[head_len..]);
    up.end();
}

fn forward(mut client: TcpStream, upstream_port: u16, up: &dyn Upstream, head: &[u8], body: &[u8]) {
    if !up.ensure() {
        let _ = client.write_all(SERVICE_UNAVAILABLE);
        return;
    }
    let Ok(mut upstream) = TcpStream::connect(("127.0.0.1", upstream_port)) else {
        let _ = client.write_all(BAD_GATEWAY);
        return;
    };
    // Head, then whatever body bytes already arrived, then pipe both ways.
    if upstream.write_all(head).is_err() || upstream.write_all(body).is_err() {
        return;
    }
    let _ = client.set_read_timeout(None);
    let (Ok(mut c2), Ok(mut u2)) = (client.try_clone(), upstream.try_clone()) else { return };
    // Client to Gokapi (a password form's body) on a second thread.
    let up_thread = std::thread::Builder::new().name("share-up".into()).stack_size(STACK).spawn(move || {
        let _ = copy(&mut c2, &mut u2);
        let _ = u2.shutdown(Shutdown::Write);
    });
    // Gokapi to the client here; Gokapi closes after its answer.
    let _ = copy(&mut upstream, &mut client);
    let _ = client.shutdown(Shutdown::Both);
    let _ = upstream.shutdown(Shutdown::Both);
    if let Ok(t) = up_thread {
        let _ = t.join();
    }
}

fn copy(from: &mut TcpStream, to: &mut TcpStream) -> std::io::Result<u64> {
    let mut buf = vec![0u8; BUF];
    let mut n = 0u64;
    loop {
        let k = from.read(&mut buf)?;
        if k == 0 {
            return Ok(n);
        }
        to.write_all(&buf[..k])?;
        n += k as u64;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_download_page_assets_and_hotlinks() {
        for t in [
            "/d?id=abc123",
            "/downloadFile?id=abc123",
            "/d/abc123/report.pdf",
            "/dh/abc123/report.pdf",
            "/h/xyz.png",
            "/hotlink/xyz.png",
            "/assets/dist/css/bootstrap.min.css",
            "/js/min/all_public.min.js",
            "/css/min/gokapi.min.5.css",
            "/custom/custom.v1.css",
            "/serviceworker/index.html",
            "/main.wasm?v=1",
            "/error?e2e",
        ] {
            assert!(is_allowed("GET", t), "{t}");
        }
        assert!(is_allowed("POST", "/d?id=abc123"));
        assert!(is_allowed("POST", "/downloadFile?id=abc123"));
    }

    #[test]
    fn blocks_admin_api_upload_and_root() {
        for t in [
            "/",
            "/index",
            "/login",
            "/admin",
            "/api/files/list",
            "/api/",
            "/apiKeys",
            "/publicUpload",
            "/uploadChunk",
            "/e2eSetup",
            "/users",
            "/logs",
            "/forgotpw",
            "/changePassword",
            "/auth/token",
            "/e2e.wasm",
            "/filerequests",
            "/logout",
            "/dx",
            "/downloadFileX",
            "/d2",
        ] {
            assert!(!is_allowed("GET", t), "{t}");
        }
    }

    #[test]
    fn custom_folder_serves_files_never_listings() {
        assert!(is_allowed("GET", "/custom/custom.v3.css"));
        assert!(is_allowed("GET", "/custom/public.v3.js"));
        assert!(is_allowed("GET", "/custom/s/Ab12_x-9.json"));
        for t in [
            "/custom",
            "/custom/",
            "/custom/s",
            "/custom/s/",
            "/custom/s/x",
            "/custom/s/a.js",
            "/custom/s/sub/a.json",
            "/custom/other/a.css",
            "/custom/.hidden.css",
            "/custom/a%20b.css",
            "/customx.css",
        ] {
            assert!(!is_allowed("GET", t), "{t}");
        }
    }

    #[test]
    fn blocks_traversal_and_odd_forms() {
        for t in [
            "/assets/../admin",
            "/assets/%2e%2e/admin",
            "/assets/%2E%2E/admin",
            "/js/..%2fadmin",
            "/css\\..\\admin",
            "//admin",
            "http://host/admin",
            "*",
            "/d%00",
        ] {
            assert!(!is_allowed("GET", t), "{t}");
        }
        // Body-carrying or exotic methods only where expected.
        assert!(!is_allowed("POST", "/assets/x.css"));
        assert!(!is_allowed("POST", "/api/chunk/add"));
        assert!(!is_allowed("PUT", "/d?id=a"));
        assert!(!is_allowed("DELETE", "/downloadFile?id=a"));
        assert!(!is_allowed("CONNECT", "/d"));
    }

    #[test]
    fn rewrite_forces_single_request() {
        let head = "GET /d?id=a HTTP/1.1\r\nHost: h\r\nConnection: keep-alive\r\nKeep-Alive: 5\r\nUpgrade: h2c\r\nAccept: */*";
        let (m, t, out) = rewrite_head(head).unwrap();
        assert_eq!((m.as_str(), t.as_str()), ("GET", "/d?id=a"));
        assert_eq!(
            out,
            "GET /d?id=a HTTP/1.1\r\nHost: h\r\nAccept: */*\r\nConnection: close\r\n\r\n"
        );
        assert!(rewrite_head("GET /d").is_none());
        assert!(rewrite_head("GET /d HTTP/2.0").is_none());
        assert!(rewrite_head("GET /d HTTP/1.1 extra").is_none());
    }

    struct Fake {
        ensured: AtomicUsize,
    }

    impl Upstream for Fake {
        fn ensure(&self) -> bool {
            self.ensured.fetch_add(1, Ordering::SeqCst);
            true
        }
    }

    fn ask(port: u16, req: &str) -> String {
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        c.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        c.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn gate_forwards_allowed_and_blocks_others() {
        // Fake upstream: echoes back the request head it received.
        let up = TcpListener::bind("127.0.0.1:0").unwrap();
        let up_port = up.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in up.incoming() {
                let Ok(mut s) = s else { continue };
                std::thread::spawn(move || {
                    let mut buf = vec![0u8; 4096];
                    let n = s.read(&mut buf).unwrap();
                    let body = String::from_utf8_lossy(&buf[..n]).to_string();
                    let resp = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                    let _ = s.write_all(resp.as_bytes());
                });
            }
        });
        let fake = Arc::new(Fake { ensured: AtomicUsize::new(0) });
        let gate = Gate::start(0, up_port, fake.clone()).unwrap();
        let port = gate.port();

        let ok = ask(port, "GET /d?id=x HTTP/1.1\r\nHost: h\r\nConnection: keep-alive\r\n\r\n");
        assert!(ok.starts_with("HTTP/1.1 200"), "{ok}");
        assert!(ok.contains("Connection: close\r\n\r\n"), "{ok}");
        assert!(!ok.contains("keep-alive"), "{ok}");
        assert_eq!(fake.ensured.load(Ordering::SeqCst), 1);

        let blocked = ask(port, "GET /admin HTTP/1.1\r\nHost: h\r\n\r\n");
        assert!(blocked.starts_with("HTTP/1.1 404"), "{blocked}");
        // A blocked request never wakes Gokapi.
        assert_eq!(fake.ensured.load(Ordering::SeqCst), 1);

        let bad = ask(port, "GARBAGE\r\n\r\n");
        assert!(bad.starts_with("HTTP/1.1 400"), "{bad}");

        gate.stop();
        assert!(TcpStream::connect(("127.0.0.1", port)).is_err());
    }

    #[test]
    fn gate_answers_503_when_gokapi_cannot_start() {
        struct Down;
        impl Upstream for Down {
            fn ensure(&self) -> bool {
                false
            }
        }
        let gate = Gate::start(0, 1, Arc::new(Down)).unwrap();
        let r = ask(gate.port(), "GET /d?id=x HTTP/1.1\r\nHost: h\r\n\r\n");
        assert!(r.starts_with("HTTP/1.1 503"), "{r}");
    }
}
