//! Simulators on localhost, for tests: an IPP Everywhere printer and an eSCL
//! scanner behind one small HTTP server, and an mDNS responder that announces
//! them. Nothing here reaches a real device, and the tests use nothing else.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};

use shiny_print::ipp;

use crate::mdns::{self, Service};

pub const CAPABILITIES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<scan:ScannerCapabilities xmlns:scan="http://schemas.hp.com/imaging/escl/2011/05/03" xmlns:pwg="http://www.pwg.org/schemas/2010/12/sm">
<pwg:Version>2.63</pwg:Version><pwg:MakeAndModel>Lite Simulator MFP</pwg:MakeAndModel><pwg:SerialNumber>0</pwg:SerialNumber>
<scan:Platen><scan:PlatenInputCaps><scan:MinWidth>16</scan:MinWidth><scan:MaxWidth>2550</scan:MaxWidth><scan:MinHeight>16</scan:MinHeight><scan:MaxHeight>3508</scan:MaxHeight>
<scan:SettingProfiles><scan:SettingProfile><scan:ColorModes><scan:ColorMode>Grayscale8</scan:ColorMode><scan:ColorMode>RGB24</scan:ColorMode></scan:ColorModes>
<scan:SupportedResolutions><scan:DiscreteResolutions>
<scan:DiscreteResolution><scan:XResolution>75</scan:XResolution><scan:YResolution>75</scan:YResolution></scan:DiscreteResolution>
<scan:DiscreteResolution><scan:XResolution>150</scan:XResolution><scan:YResolution>150</scan:YResolution></scan:DiscreteResolution>
<scan:DiscreteResolution><scan:XResolution>300</scan:XResolution><scan:YResolution>300</scan:YResolution></scan:DiscreteResolution>
<scan:DiscreteResolution><scan:XResolution>600</scan:XResolution><scan:YResolution>600</scan:YResolution></scan:DiscreteResolution>
</scan:DiscreteResolutions></scan:SupportedResolutions></scan:SettingProfile></scan:SettingProfiles></scan:PlatenInputCaps></scan:Platen>
<scan:Adf><scan:AdfSimplexInputCaps><scan:MaxWidth>2550</scan:MaxWidth><scan:MaxHeight>4200</scan:MaxHeight></scan:AdfSimplexInputCaps></scan:Adf>
</scan:ScannerCapabilities>"#;

/// What the simulated devices saw and how they behave.
#[derive(Default)]
pub struct State {
    /// The formats the printer takes.
    pub formats: Vec<String>,
    /// `printer-state-reasons`.
    pub reasons: Vec<String>,
    /// Each job printed: its attributes and document.
    pub printed: Vec<Printed>,
    /// Jobs told to have ended (others are printing).
    pub done: bool,
    /// Pages in the feeder.
    pub feeder: u32,
    pub scans: u32,
    left: u32,
    settings: String,
    canceled: Vec<i32>,
}

#[derive(Debug, Clone, Default)]
pub struct Printed {
    pub title: String,
    pub format: String,
    pub media: String,
    pub sides: String,
    pub color: String,
    pub copies: i32,
    pub data: Vec<u8>,
}

pub struct Sim {
    pub state: Arc<Mutex<State>>,
    pub port: u16,
    pub mdns: SocketAddr,
}

impl Sim {
    /// Starts it on ports of this machine nobody uses.
    pub fn start(formats: &[&str]) -> Sim {
        let state = Arc::new(Mutex::new(State { formats: formats.iter().map(|s| s.to_string()).collect(), feeder: 3, ..State::default() }));
        let l = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = l.local_addr().expect("a port").port();
        let s = state.clone();
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let s = s.clone();
                std::thread::spawn(move || serve(c, &s, port));
            }
        });
        let u = UdpSocket::bind("127.0.0.1:0").expect("a port");
        let mdns = u.local_addr().expect("a port");
        std::thread::spawn(move || {
            let mut b = [0u8; 1500];
            while let Ok((n, from)) = u.recv_from(&mut b) {
                let q = &b[..n];
                let asks = |k: &[u8]| q.windows(k.len()).any(|w| w == k);
                let service = |kind: &str, txt: &[(&str, &str)]| {
                    let txt: HashMap<String, String> = txt.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
                    mdns::answer(&Service { kind: kind.into(), name: "Lite Simulator".into(), host: "simulator.local".into(), addr: Some(Ipv4Addr::LOCALHOST), port, txt })
                };
                if asks(b"\x04_ipp\x04_tcp") {
                    let _ = u.send_to(&service("_ipp._tcp", &[("rp", "ipp/print"), ("ty", "Lite Simulator MFP"), ("note", "Desk"), ("UUID", "11111111-2222-3333-4444-555555555555")]), from);
                }
                if asks(b"\x06_uscan\x04_tcp") {
                    let _ = u.send_to(&service("_uscan._tcp", &[("rs", "eSCL"), ("ty", "Lite Simulator MFP")]), from);
                }
            }
        });
        Sim { state, port, mdns }
    }

    pub fn printer(&self) -> String {
        format!("ipp://127.0.0.1:{}/ipp/print", self.port)
    }

    pub fn scanner(&self) -> String {
        format!("http://127.0.0.1:{}/eSCL", self.port)
    }
}

fn answer(c: &mut TcpStream, status: &str, kind: &str, more: &str, body: &[u8]) {
    let _ = c.write_all(format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{more}\r\n", body.len()).as_bytes());
    let _ = c.write_all(body);
}

fn serve(mut c: TcpStream, state: &Mutex<State>, port: u16) {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 65536];
    loop {
        // One request: its head, then as much as it says.
        let end = loop {
            if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break i;
            }
            match c.read(&mut chunk) {
                Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                _ => return,
            }
        };
        let head = String::from_utf8_lossy(&buf[..end]).into_owned();
        let len = head.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or(0);
        while buf.len() < end + 4 + len {
            match c.read(&mut chunk) {
                Ok(n) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                _ => return,
            }
        }
        let body: Vec<u8> = buf[end + 4..end + 4 + len].to_vec();
        buf.drain(..end + 4 + len);
        let mut words = head.split_whitespace();
        let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
        match (method, path) {
            ("POST", "/ipp/print") => {
                let out = print(&body, state, port);
                answer(&mut c, "200 OK", "application/ipp", "", &out);
            }
            ("GET", "/eSCL/ScannerCapabilities") => answer(&mut c, "200 OK", "text/xml", "", CAPABILITIES.as_bytes()),
            ("GET", "/eSCL/ScannerStatus") => {
                let empty = state.lock().unwrap().feeder == 0;
                let x = format!("<s><State>Idle</State><AdfState>{}</AdfState></s>", if empty { "ScannerAdfEmpty" } else { "ScannerAdfLoaded" });
                answer(&mut c, "200 OK", "text/xml", "", x.as_bytes());
            }
            ("POST", "/eSCL/ScanJobs") => {
                let mut s = state.lock().unwrap();
                s.settings = String::from_utf8_lossy(&body).into_owned();
                let feeder = s.settings.contains("Feeder");
                if feeder && s.feeder == 0 {
                    answer(&mut c, "409 Conflict", "text/plain", "", b"");
                    continue;
                }
                s.left = if feeder { std::mem::take(&mut s.feeder) } else { 1 };
                s.scans += 1;
                let more = format!("Location: http://simulator.local/eSCL/ScanJobs/{}\r\n", s.scans);
                answer(&mut c, "201 Created", "text/plain", &more, b"");
            }
            ("GET", p) if p.starts_with("/eSCL/ScanJobs/") && p.ends_with("/NextDocument") => {
                let mut s = state.lock().unwrap();
                if s.left == 0 {
                    answer(&mut c, "404 Not Found", "text/plain", "", b"");
                    continue;
                }
                s.left -= 1;
                let page = picture(&s.settings, s.left);
                drop(s);
                answer(&mut c, "200 OK", "image/jpeg", "", &page);
            }
            _ => answer(&mut c, "404 Not Found", "text/plain", "", b""),
        }
    }
}

/// The page on the glass: a red band on the left, text-like lines, and a grey
/// ramp; cut and sized as the settings ask.
fn picture(settings: &str, n: u32) -> Vec<u8> {
    let num = |tag: &str, or: f64| settings.split_once(&format!("{tag}>")).and_then(|(_, r)| r.split('<').next()?.parse::<f64>().ok()).unwrap_or(or);
    let k = num("XResolution", 75.0) / 300.0;
    let (x0, y0, w, h) = (num("XOffset", 0.0), num("YOffset", 0.0), num("pwg:Width", 2550.0), num("pwg:Height", 3508.0));
    let img = image::RgbImage::from_fn((w * k) as u32, (h * k) as u32, |x, y| {
        let (u, v) = (x0 + x as f64 / k, y0 + y as f64 / k);
        image::Rgb(if u < 200.0 {
            [200, 30, 40]
        } else if v > 3000.0 {
            [(u / 10.0) as u8; 3]
        } else if v % 100.0 < 40.0 && (300.0..2200.0 - n as f64 * 300.0).contains(&u) && (u / 37.0) as u32 % 6 != 0 {
            [40, 42, 50]
        } else {
            [250, 249, 246]
        })
    });
    let mut out = Vec::new();
    let mut e = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 85);
    let _ = if settings.contains("Grayscale8") { e.encode_image(&image::DynamicImage::ImageRgb8(img).to_luma8()) } else { e.encode_image(&img) };
    out
}

/// Where the document starts in a request: after its end-of-attributes tag.
fn document(b: &[u8]) -> Option<&[u8]> {
    let mut i = 8;
    loop {
        let tag = *b.get(i)?;
        i += 1;
        if tag == ipp::END {
            return b.get(i..);
        }
        if tag >= 0x10 {
            for _ in 0..2 {
                i += 2 + u16::from_be_bytes([*b.get(i)?, *b.get(i + 1)?]) as usize;
            }
        }
    }
}

fn print(b: &[u8], state: &Mutex<State>, port: u16) -> Vec<u8> {
    // An answer has a request's layout, the status in the operation's place.
    let Ok(req) = ipp::decode(b) else { return ipp::Request::new(0x0400, 1).finish() };
    let all = |n: &str| req.groups.iter().find_map(|g| g.text(n)).unwrap_or_default();
    let int = |n: &str| req.groups.iter().find_map(|g| g.int(n));
    let mut s = state.lock().unwrap();
    let mut a = ipp::Request::new(0, req.request_id);
    match req.status {
        ipp::GET_PRINTER_ATTRIBUTES => {
            a.group(ipp::PRINTER)
                .name("printer-name", "sim")
                .name("printer-info", "Lite Simulator")
                .name("printer-location", "Desk")
                .name("printer-make-and-model", "Lite Simulator MFP")
                .integer("printer-state", 3)
                .boolean("printer-is-accepting-jobs", true)
                .boolean("color-supported", true)
                .boolean("page-ranges-supported", false)
                .uri("printer-more-info", &format!("http://127.0.0.1:{port}/"))
                .uri("printer-uuid", "urn:uuid:11111111-2222-3333-4444-555555555555")
                .keywords("sides-supported", &["one-sided", "two-sided-long-edge"])
                .keywords("media-supported", &["iso_a4_210x297mm", "na_letter_8.5x11in", "iso_a5_148x210mm"])
                .keywords("media-ready", &["iso_a4_210x297mm"])
                .keyword("media-default", "iso_a4_210x297mm")
                .keywords("pwg-raster-document-type-supported", &["srgb_8", "sgray_8"])
                .keyword("pwg-raster-document-sheet-back", "rotated")
                .keywords("marker-names", &["Black", "Cyan"])
                .keywords("marker-colors", &["#202020", "#00A0E0"])
                .keywords("marker-types", &["toner", "toner"]);
            a.integer("marker-levels", 72).integer("", 18);
            for (i, f) in s.formats.iter().enumerate() {
                a.mime(if i == 0 { "document-format-supported" } else { "" }, f);
            }
            let reasons: Vec<&str> = s.reasons.iter().map(String::as_str).collect();
            a.keywords("printer-state-reasons", if reasons.is_empty() { &["none"] } else { &reasons });
        }
        ipp::PRINT_JOB => {
            let format = all("document-format");
            if !s.formats.contains(&format) {
                return ipp::Request::new(0x040a, req.request_id).finish();
            }
            s.printed.push(Printed {
                title: all("job-name"),
                format,
                media: all("media"),
                sides: all("sides"),
                color: all("print-color-mode"),
                copies: int("copies").unwrap_or(1),
                data: document(b).unwrap_or_default().to_vec(),
            });
            a.group(ipp::JOB).integer("job-id", s.printed.len() as i32).integer("job-state", 5);
        }
        ipp::GET_JOB_ATTRIBUTES => {
            let id = int("job-id").unwrap_or(0);
            if id < 1 || id as usize > s.printed.len() {
                return ipp::Request::new(0x0406, req.request_id).finish();
            }
            let state = if s.canceled.contains(&id) { 7 } else if s.done { 9 } else { 5 };
            a.group(ipp::JOB).integer("job-id", id).integer("job-state", state).integer("job-impressions-completed", 1);
        }
        ipp::CANCEL_JOB => s.canceled.extend(int("job-id")),
        _ => return ipp::Request::new(0x0501, req.request_id).finish(),
    }
    a.finish()
}
