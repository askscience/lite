//! Positions from gpsd, the GPS daemon every distribution packages (LiteAura's
//! `services/gpsd.rs` on a plain thread). Connection refused or lost: asked
//! again after 5 to 60 seconds, so a receiver plugged in later is found. There
//! is no invented position.

use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Outside navigation a fix this often is enough.
const CALM: Duration = Duration::from_secs(3);
const CONNECT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Fix {
    pub lat: f64,
    pub lon: f64,
    pub altitude: Option<f64>,
    /// Metres per second.
    pub speed: Option<f64>,
    /// Degrees from north.
    pub heading: Option<f64>,
    /// Horizontal error in metres.
    pub accuracy: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Event {
    Fix(Fix),
    /// gpsd answers but has no 2D fix yet.
    NoFix,
    /// No gpsd at the address.
    Offline,
}

/// `GPSD_HOST` and `GPSD_PORT`, else gpsd's own address on this machine.
fn address() -> (String, u16) {
    let host = std::env::var("GPSD_HOST").ok().filter(|h| !h.is_empty()).unwrap_or_else(|| "127.0.0.1".into());
    let port = std::env::var("GPSD_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(2947);
    (host, port)
}

fn connect() -> Option<TcpStream> {
    let (host, port) = address();
    let mut s = (host.as_str(), port).to_socket_addrs().ok()?.find_map(|a| TcpStream::connect_timeout(&a, CONNECT).ok())?;
    s.write_all(b"?WATCH={\"enable\":true,\"json\":true}\n").ok()?;
    Some(s)
}

/// `None` for lines that are not TPV reports; `Some(None)` for a TPV without a
/// usable fix (mode below 2), which clears the last one.
pub fn parse_tpv(line: &str) -> Option<Option<Fix>> {
    if !line.contains("\"TPV\"") {
        return None;
    }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v["class"].as_str() != Some("TPV") {
        return None;
    }
    let num = |k: &str| v[k].as_f64();
    let (Some(lat), Some(lon)) = (num("lat"), num("lon")) else { return Some(None) };
    if v["mode"].as_i64().unwrap_or(0) < 2 {
        return Some(None);
    }
    let accuracy = match (num("eph"), num("epx"), num("epy")) {
        (Some(h), _, _) => Some(h),
        (None, Some(x), Some(y)) => Some(x.max(y)),
        _ => None,
    };
    Some(Some(Fix { lat, lon, altitude: num("altMSL").or_else(|| num("alt")), speed: num("speed"), heading: num("track"), accuracy }))
}

/// One fix now, for the tools: `None` when gpsd is not there or has none
/// within `timeout`.
pub fn once(timeout: Duration) -> Option<Fix> {
    let end = Instant::now() + timeout;
    let s = connect()?;
    s.set_read_timeout(Some(Duration::from_millis(300))).ok()?;
    let mut r = BufReader::new(s);
    let mut line = String::new();
    while Instant::now() < end {
        match r.read_line(&mut line) {
            Ok(0) => return None,
            Ok(_) => {
                if let Some(Some(f)) = parse_tpv(&line) {
                    return Some(f);
                }
                line.clear();
            }
            // A timeout keeps the part of the line read so far.
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return None,
        }
    }
    None
}

#[derive(Default)]
struct Shared {
    stop: Mutex<bool>,
    wake: Condvar,
    stream: Mutex<Option<TcpStream>>,
    fast: AtomicBool,
}

/// The gpsd reader: a thread that calls `on` with each event. Dropping it ends
/// the thread.
pub struct Gpsd {
    shared: Arc<Shared>,
}

impl Gpsd {
    pub fn start(on: impl Fn(Event) + Send + 'static) -> Gpsd {
        let shared = Arc::new(Shared::default());
        let sh = shared.clone();
        let _ = std::thread::Builder::new().name("gpsd".into()).stack_size(256 * 1024).spawn(move || run(&sh, &on));
        Gpsd { shared }
    }

    /// Every fix (navigation), or one every few seconds.
    pub fn set_fast(&self, on: bool) {
        self.shared.fast.store(on, Ordering::Relaxed);
    }
}

impl Drop for Gpsd {
    fn drop(&mut self) {
        *self.shared.stop.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.shared.wake.notify_all();
        if let Some(s) = self.shared.stream.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = s.shutdown(Shutdown::Both);
        }
    }
}

fn run(sh: &Shared, on: &impl Fn(Event)) {
    let stopped = || *sh.stop.lock().unwrap_or_else(|e| e.into_inner());
    let mut pause = Duration::from_secs(5);
    while !stopped() {
        match connect() {
            Some(s) => {
                pause = Duration::from_secs(5);
                *sh.stream.lock().unwrap_or_else(|e| e.into_inner()) = s.try_clone().ok();
                on(Event::NoFix);
                read(sh, on, s);
                sh.stream.lock().unwrap_or_else(|e| e.into_inner()).take();
                if stopped() {
                    return;
                }
                on(Event::Offline);
            }
            None => on(Event::Offline),
        }
        let g = sh.stop.lock().unwrap_or_else(|e| e.into_inner());
        let _ = sh.wake.wait_timeout_while(g, pause, |stop| !*stop);
        pause = (pause * 2).min(Duration::from_secs(60));
    }
}

fn read(sh: &Shared, on: &impl Fn(Event), s: TcpStream) {
    let mut last: Option<Instant> = None;
    let mut r = BufReader::new(s);
    let mut line = String::new();
    loop {
        line.clear();
        match r.read_line(&mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        match parse_tpv(&line) {
            Some(Some(f)) => {
                let due = sh.fast.load(Ordering::Relaxed) || last.is_none_or(|t| t.elapsed() >= CALM);
                if due {
                    last = Some(Instant::now());
                    on(Event::Fix(f));
                }
            }
            // Said once: a lost fix, not one line a second.
            Some(None) if last.take().is_some() => on(Event::NoFix),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tpv_with_fix() {
        let p = parse_tpv(r#"{"class":"TPV","mode":3,"lat":45.1,"lon":9.2,"track":90.5,"speed":3.0,"eph":6.0,"time":"2026-12-10T10:00:00Z"}"#).unwrap().unwrap();
        assert_eq!((p.lat, p.heading, p.accuracy), (45.1, Some(90.5), Some(6.0)));
    }

    #[test]
    fn tpv_without_fix_clears() {
        assert!(parse_tpv(r#"{"class":"TPV","mode":1}"#).unwrap().is_none());
        assert!(parse_tpv(r#"{"class":"SKY","satellites":[]}"#).is_none());
    }

    /// Both readers against a fake gpsd on this machine.
    #[test]
    fn reads_a_daemon_and_ends_when_dropped() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        std::env::set_var("GPSD_HOST", "127.0.0.1");
        std::env::set_var("GPSD_PORT", l.local_addr().unwrap().port().to_string());
        std::thread::spawn(move || {
            for s in l.incoming().take(2) {
                let mut s = s.unwrap();
                std::thread::spawn(move || {
                    let _ = s.write_all(b"{\"class\":\"VERSION\"}\n{\"class\":\"TPV\",\"mode\":1}\n{\"class\":\"TPV\",\"mode\":2,\"lat\":45.5,\"lon\":9.5}\n");
                    std::thread::sleep(Duration::from_secs(3));
                });
            }
        });
        assert_eq!(once(Duration::from_secs(2)).map(|f| f.lat), Some(45.5));
        let (tx, rx) = std::sync::mpsc::channel();
        let g = Gpsd::start(move |e| {
            let _ = tx.send(e);
        });
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)), Ok(Event::NoFix));
        assert!(matches!(rx.recv_timeout(Duration::from_secs(2)), Ok(Event::Fix(f)) if f.lon == 9.5));
        drop(g);
        // The sender goes with the thread.
        assert!(matches!(rx.recv_timeout(Duration::from_secs(2)), Err(std::sync::mpsc::RecvTimeoutError::Disconnected)));
    }
}
