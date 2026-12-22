//! A small client for the local CUPS: the printers with their state and
//! supplies, printing a file, the user's jobs, cancelling, holding and
//! releasing them.
//!
//! It speaks IPP ([`ipp`]) over CUPS' local socket (`/run/cups/cups.sock`, or
//! `CUPS_SERVER` when it names a socket). Over that socket CUPS knows who is
//! asking from the peer's credentials, so a user sees and cancels their own
//! jobs and nobody else's, with no password.
//!
//! Blocking I/O; callers on an async runtime use `spawn_blocking`.

pub mod ipp;

use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use serde::Serialize;

use crate::ipp::{Group, Request, Response, JOB, PRINTER};

const DEFAULT_SOCKET: &str = "/run/cups/cups.sock";
const TIMEOUT: Duration = Duration::from_secs(20);
/// Largest file sent to a printer.
pub const MAX_DOCUMENT: u64 = 512 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// CUPS is not installed or not running.
    Unavailable,
    /// CUPS refused: not allowed for this user.
    Denied,
    /// No such printer or job.
    NotFound,
    /// The request was wrong (a bad page range, an unknown printer name).
    Invalid(String),
    /// Any other answer or transport failure.
    Failed(String),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Unavailable => write!(f, "the print system (CUPS) is not running"),
            Error::Denied => write!(f, "not allowed"),
            Error::NotFound => write!(f, "not found"),
            Error::Invalid(m) => write!(f, "{m}"),
            Error::Failed(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PrinterState {
    Idle,
    Printing,
    Stopped,
}

/// One supply (ink, toner, waste box), as the printer reports it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Marker {
    pub name: String,
    /// `#RRGGBB` (or several joined with `#`), when known.
    pub color: Option<String>,
    /// 0-100, or `None` when the printer cannot tell.
    pub level: Option<i32>,
    pub kind: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Printer {
    pub name: String,
    /// The name people see (`printer-info`), falling back to `name`.
    pub info: String,
    pub location: String,
    pub make_model: String,
    pub state: PrinterState,
    /// Why it is in that state (`media-empty`, `toner-low`, `offline`...),
    /// without the `-report`/`-warning`/`-error` severities.
    pub reasons: Vec<String>,
    pub accepting: bool,
    pub is_default: bool,
    pub device_uri: Option<String>,
    pub color: bool,
    pub duplex: bool,
    pub media: Vec<String>,
    pub media_default: Option<String>,
    pub markers: Vec<Marker>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Pending,
    Held,
    Printing,
    Stopped,
    Canceled,
    Aborted,
    Completed,
}

impl JobState {
    fn from_ipp(v: i32) -> Self {
        match v {
            3 => JobState::Pending,
            4 => JobState::Held,
            5 => JobState::Printing,
            6 => JobState::Stopped,
            7 => JobState::Canceled,
            8 => JobState::Aborted,
            _ => JobState::Completed,
        }
    }

    /// Done one way or another: nothing more will happen to it.
    pub fn is_final(self) -> bool {
        matches!(self, JobState::Canceled | JobState::Aborted | JobState::Completed)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Job {
    pub id: i32,
    pub printer: String,
    pub title: String,
    pub state: JobState,
    pub reasons: Vec<String>,
    pub user: String,
    /// Unix seconds.
    pub created: Option<i64>,
    pub completed: Option<i64>,
    pub pages: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sides {
    One,
    LongEdge,
    ShortEdge,
}

impl Sides {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "one-sided" | "one" | "single" => Some(Sides::One),
            "two-sided-long-edge" | "long" | "long-edge" => Some(Sides::LongEdge),
            "two-sided-short-edge" | "short" | "short-edge" => Some(Sides::ShortEdge),
            _ => None,
        }
    }

    fn keyword(self) -> &'static str {
        match self {
            Sides::One => "one-sided",
            Sides::LongEdge => "two-sided-long-edge",
            Sides::ShortEdge => "two-sided-short-edge",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct PrintOptions {
    pub title: String,
    pub copies: u32,
    /// Inclusive page ranges; empty prints every page.
    pub pages: Vec<(i32, i32)>,
    pub sides: Option<Sides>,
    /// `Some(false)` prints in grey.
    pub color: Option<bool>,
    /// A PWG media name (`iso_a4_210x297mm`, `na_letter_8.5x11in`).
    pub media: Option<String>,
}

/// Parse "1-3, 5, 8-" style page ranges (an open end goes to the last page).
pub fn parse_pages(s: &str) -> Result<Vec<(i32, i32)>, Error> {
    let bad = || Error::Invalid(format!("pages \"{s}\" are not like 1-3, 5"));
    let mut out = Vec::new();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (a, b) = match part.split_once('-') {
            Some((a, b)) => {
                let a: i32 = a.trim().parse().map_err(|_| bad())?;
                let b: i32 = if b.trim().is_empty() { i32::MAX } else { b.trim().parse().map_err(|_| bad())? };
                (a, b)
            }
            None => {
                let n: i32 = part.parse().map_err(|_| bad())?;
                (n, n)
            }
        };
        if a < 1 || b < a {
            return Err(bad());
        }
        out.push((a, b));
    }
    if out.len() > 50 {
        return Err(bad());
    }
    Ok(out)
}

/// A queue name CUPS accepts: no spaces, slashes or `#`, printable ASCII.
pub fn valid_printer_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 127 && name.bytes().all(|b| b.is_ascii_graphic() && b != b'/' && b != b'#')
}

/// The document format to declare for a file (CUPS detects the rest).
pub fn document_format(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("pdf") => "application/pdf",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("txt" | "text" | "log" | "md") => "text/plain",
        Some("ps") => "application/postscript",
        _ => "application/octet-stream",
    }
}

/// A short name people know for a PWG media keyword: `iso_a4_210x297mm`
/// is "A4", `na_letter_8.5x11in` "Letter", `om_small-photo_100x150mm`
/// "10 x 15 cm". Unknown sizes fall back to their dimensions.
pub fn media_label(media: &str) -> String {
    let mut parts = media.splitn(3, '_');
    let (class, name, size) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let known = match name {
        "a3" | "a4" | "a5" | "a6" | "b4" | "b5" | "c5" | "c6" | "dl" => Some(name.to_ascii_uppercase()),
        "letter" => Some("Letter".into()),
        "legal" => Some("Legal".into()),
        "executive" => Some("Executive".into()),
        "ledger" => Some("Tabloid".into()),
        "number-10" => Some("Envelope #10".into()),
        "index-4x6" => Some("4 x 6 in".into()),
        "5x7" => Some("5 x 7 in".into()),
        _ => None,
    };
    if let Some(label) = known {
        return label;
    }
    // "100x150mm" / "8.5x11in" → "10 x 15 cm" / "8.5 x 11 in".
    let size = if size.is_empty() { name } else { size };
    if let Some(dims) = size.strip_suffix("mm") {
        if let Some((w, h)) = dims.split_once('x') {
            if let (Ok(w), Ok(h)) = (w.parse::<f64>(), h.parse::<f64>()) {
                let cm = |v: f64| format!("{}", (v / 10.0 * 10.0).round() / 10.0);
                return format!("{} x {} cm", cm(w), cm(h));
            }
        }
    }
    if let Some(dims) = size.strip_suffix("in") {
        if let Some((w, h)) = dims.split_once('x') {
            return format!("{w} x {h} in");
        }
    }
    if class.is_empty() { media.to_string() } else { size.replace('_', " ") }
}

static REQUEST_ID: AtomicU32 = AtomicU32::new(1);

fn next_id() -> u32 {
    REQUEST_ID.fetch_add(1, Ordering::Relaxed)
}

const PRINTER_ATTRS: &[&str] = &[
    "printer-name",
    "printer-info",
    "printer-location",
    "printer-make-and-model",
    "printer-state",
    "printer-state-reasons",
    "printer-is-accepting-jobs",
    "device-uri",
    "color-supported",
    "sides-supported",
    "media-supported",
    "media-default",
    "marker-names",
    "marker-colors",
    "marker-levels",
    "marker-types",
];

const JOB_ATTRS: &[&str] = &[
    "job-id",
    "job-name",
    "job-state",
    "job-state-reasons",
    "job-printer-uri",
    "job-originating-user-name",
    "time-at-creation",
    "time-at-completed",
    "job-impressions-completed",
];

/// The local CUPS, asked on behalf of one user.
#[derive(Debug, Clone)]
pub struct Cups {
    socket: PathBuf,
    user: String,
}

impl Cups {
    /// CUPS' socket (`CUPS_SERVER` when it is a path), for `user`.
    pub fn new(user: &str) -> Self {
        let socket = std::env::var("CUPS_SERVER")
            .ok()
            .filter(|s| s.starts_with('/'))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCKET));
        Self::with_socket(socket, user)
    }

    pub fn with_socket(socket: PathBuf, user: &str) -> Self {
        Self { socket, user: user.to_string() }
    }

    /// Is CUPS there at all?
    pub fn available(&self) -> bool {
        UnixStream::connect(&self.socket).is_ok()
    }

    /// Every queue, the default first.
    pub fn printers(&self) -> Result<Vec<Printer>, Error> {
        let default = self.default_name().ok().flatten();
        let mut req = Request::new(ipp::CUPS_GET_PRINTERS, next_id());
        req.name("requesting-user-name", &self.user).keywords("requested-attributes", PRINTER_ATTRS);
        // No queue at all is "not found" to CUPS: an empty list here.
        let res = match self.call("/", req.finish(), None) {
            Err(Error::NotFound) => return Ok(Vec::new()),
            other => other?,
        };
        let mut list: Vec<Printer> = res.groups(PRINTER).filter_map(|g| printer_from(g, default.as_deref())).collect();
        list.sort_by(|a, b| b.is_default.cmp(&a.is_default).then_with(|| a.info.to_lowercase().cmp(&b.info.to_lowercase())));
        Ok(list)
    }

    /// The default queue's name, if there is one.
    pub fn default_name(&self) -> Result<Option<String>, Error> {
        let mut req = Request::new(ipp::CUPS_GET_DEFAULT, next_id());
        req.keywords("requested-attributes", &["printer-name"]);
        match self.call("/", req.finish(), None) {
            Ok(res) => Ok(res.groups(PRINTER).find_map(|g| g.text("printer-name"))),
            Err(Error::NotFound) => Ok(None),
            Err(e) => Err(e),
        }
    }

    pub fn printer(&self, name: &str) -> Result<Printer, Error> {
        check_name(name)?;
        let default = self.default_name().ok().flatten();
        let mut req = Request::new(ipp::GET_PRINTER_ATTRIBUTES, next_id());
        req.uri("printer-uri", &printer_uri(name))
            .name("requesting-user-name", &self.user)
            .keywords("requested-attributes", PRINTER_ATTRS);
        let res = self.call(&format!("/printers/{name}"), req.finish(), None)?;
        let found = res.groups(PRINTER).find_map(|g| printer_from(g, default.as_deref()));
        found.ok_or(Error::NotFound)
    }

    /// Send a file to `printer`; the new job's id.
    pub fn print_file(&self, printer: &str, path: &Path, opts: &PrintOptions) -> Result<i32, Error> {
        check_name(printer)?;
        let meta = std::fs::metadata(path).map_err(|e| Error::Invalid(format!("cannot read the file: {e}")))?;
        if !meta.is_file() {
            return Err(Error::Invalid("not a file".into()));
        }
        if meta.len() > MAX_DOCUMENT {
            return Err(Error::Invalid("the file is too large to print".into()));
        }
        let fallback = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Document".into());
        self.print(printer, Document::File(path, meta.len()), document_format(path), &fallback, opts)
    }

    /// Send a document held in memory (`format` a MIME type) to `printer`.
    pub fn print_bytes(&self, printer: &str, data: &[u8], format: &str, opts: &PrintOptions) -> Result<i32, Error> {
        check_name(printer)?;
        if data.is_empty() {
            return Err(Error::Invalid("the document is empty".into()));
        }
        if data.len() as u64 > MAX_DOCUMENT {
            return Err(Error::Invalid("the document is too large to print".into()));
        }
        let format = match format {
            "application/pdf" | "image/jpeg" | "image/png" | "text/plain" | "application/postscript" => format,
            _ => "application/octet-stream",
        };
        self.print(printer, Document::Bytes(data), format, "Document", opts)
    }

    fn print(&self, printer: &str, doc: Document<'_>, format: &str, fallback_title: &str, opts: &PrintOptions) -> Result<i32, Error> {
        let title = if opts.title.trim().is_empty() { fallback_title.to_string() } else { opts.title.trim().to_string() };
        let mut req = Request::new(ipp::PRINT_JOB, next_id());
        req.uri("printer-uri", &printer_uri(printer))
            .name("requesting-user-name", &self.user)
            .name("job-name", &title)
            .mime("document-format", format);
        req.group(JOB);
        if opts.copies > 1 {
            req.integer("copies", opts.copies.min(999) as i32);
        }
        if !opts.pages.is_empty() {
            req.ranges("page-ranges", &opts.pages);
        }
        if let Some(sides) = opts.sides {
            req.keyword("sides", sides.keyword());
        }
        if let Some(color) = opts.color {
            req.keyword("print-color-mode", if color { "color" } else { "monochrome" });
        }
        if let Some(media) = opts.media.as_deref().filter(|m| valid_keyword(m)) {
            req.keyword("media", media);
        }
        let res = self.call(&format!("/printers/{printer}"), req.finish(), Some(doc))?;
        let id = res.groups(JOB).find_map(|g| g.int("job-id"));
        id.ok_or_else(|| Error::Failed("the printer gave no job number".into()))
    }

    /// The user's jobs: the ones still going, or the finished ones.
    pub fn jobs(&self, completed: bool) -> Result<Vec<Job>, Error> {
        let mut req = Request::new(ipp::GET_JOBS, next_id());
        req.uri("printer-uri", "ipp://localhost/")
            .name("requesting-user-name", &self.user)
            .keyword("which-jobs", if completed { "completed" } else { "not-completed" })
            .boolean("my-jobs", true)
            .keywords("requested-attributes", JOB_ATTRS);
        let res = match self.call("/", req.finish(), None) {
            Err(Error::NotFound) => return Ok(Vec::new()),
            other => other?,
        };
        let mut jobs: Vec<Job> = res.groups(JOB).filter_map(job_from).collect();
        jobs.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(jobs)
    }

    pub fn job(&self, id: i32) -> Result<Job, Error> {
        let mut req = Request::new(ipp::GET_JOB_ATTRIBUTES, next_id());
        req.uri("job-uri", &job_uri(id)).name("requesting-user-name", &self.user).keywords("requested-attributes", JOB_ATTRS);
        let res = self.call("/jobs", req.finish(), None)?;
        let job = res.groups(JOB).find_map(job_from);
        job.ok_or(Error::NotFound)
    }

    pub fn cancel(&self, id: i32) -> Result<(), Error> {
        self.job_op(ipp::CANCEL_JOB, id)
    }

    pub fn hold(&self, id: i32) -> Result<(), Error> {
        self.job_op(ipp::HOLD_JOB, id)
    }

    pub fn release(&self, id: i32) -> Result<(), Error> {
        self.job_op(ipp::RELEASE_JOB, id)
    }

    /// Print a finished job again (CUPS keeps its document for a while,
    /// `PreserveJobFiles`); `NotFound` or `Invalid` once it is gone.
    pub fn restart(&self, id: i32) -> Result<(), Error> {
        self.job_op(ipp::RESTART_JOB, id)
    }

    fn job_op(&self, op: u16, id: i32) -> Result<(), Error> {
        let mut req = Request::new(op, next_id());
        req.uri("job-uri", &job_uri(id)).name("requesting-user-name", &self.user);
        self.call("/jobs", req.finish(), None).map(|_| ())
    }

    /// POST one IPP request (and a document after it) and decode the answer.
    fn call(&self, path: &str, body: Vec<u8>, document: Option<Document<'_>>) -> Result<Response, Error> {
        let mut stream = UnixStream::connect(&self.socket).map_err(|_| Error::Unavailable)?;
        stream.set_read_timeout(Some(TIMEOUT)).ok();
        stream.set_write_timeout(Some(TIMEOUT)).ok();
        let length = body.len() as u64 + document.as_ref().map_or(0, Document::len);
        let head = format!(
            "POST {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/ipp\r\nContent-Length: {length}\r\nConnection: close\r\n\r\n"
        );
        let io = |e: std::io::Error| Error::Failed(format!("print system: {e}"));
        stream.write_all(head.as_bytes()).map_err(io)?;
        stream.write_all(&body).map_err(io)?;
        match document {
            Some(Document::File(path, size)) => {
                let mut file = File::open(path).map_err(|e| Error::Invalid(format!("cannot read the file: {e}")))?;
                let sent = std::io::copy(&mut (&mut file).take(size), &mut stream).map_err(io)?;
                if sent != size {
                    return Err(Error::Failed("the file changed while printing".into()));
                }
            }
            Some(Document::Bytes(data)) => stream.write_all(data).map_err(io)?,
            None => {}
        }
        let mut raw = Vec::new();
        stream.read_to_end(&mut raw).map_err(io)?;
        let (status, payload) = http_body(&raw)?;
        match status {
            200 => {}
            401 | 403 => return Err(Error::Denied),
            404 => return Err(Error::NotFound),
            s => return Err(Error::Failed(format!("print system answered HTTP {s}"))),
        }
        let res = ipp::decode(&payload).map_err(Error::Failed)?;
        if res.ok() {
            return Ok(res);
        }
        Err(match res.status {
            0x0401 | 0x0403 => Error::Denied,
            0x0406 => Error::NotFound,
            0x0400 | 0x040A | 0x040B | 0x040C => Error::Invalid(res.message().unwrap_or_else(|| "the printer refused the request".into())),
            s => Error::Failed(res.message().unwrap_or_else(|| format!("IPP status 0x{s:04x}"))),
        })
    }
}

/// What follows the IPP request of a Print-Job.
enum Document<'a> {
    File(&'a Path, u64),
    Bytes(&'a [u8]),
}

impl Document<'_> {
    fn len(&self) -> u64 {
        match self {
            Document::File(_, n) => *n,
            Document::Bytes(b) => b.len() as u64,
        }
    }
}

fn check_name(name: &str) -> Result<(), Error> {
    if valid_printer_name(name) {
        Ok(())
    } else {
        Err(Error::Invalid("not a printer name".into()))
    }
}

fn valid_keyword(s: &str) -> bool {
    !s.is_empty() && s.len() <= 255 && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
}

fn printer_uri(name: &str) -> String {
    format!("ipp://localhost/printers/{name}")
}

fn job_uri(id: i32) -> String {
    format!("ipp://localhost/jobs/{id}")
}

/// The HTTP status and body (de-chunked) of a whole response.
fn http_body(raw: &[u8]) -> Result<(u16, Vec<u8>), Error> {
    let mut rest = raw;
    loop {
        let end = find(rest, b"\r\n\r\n").ok_or_else(|| Error::Failed("bad answer from the print system".into()))?;
        let head = String::from_utf8_lossy(&rest[..end]).into_owned();
        let body = &rest[end + 4..];
        let status: u16 = head.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
        if status == 100 {
            rest = body;
            continue;
        }
        let chunked = head.lines().any(|l| {
            let l = l.to_ascii_lowercase();
            l.starts_with("transfer-encoding:") && l.contains("chunked")
        });
        return Ok((status, if chunked { dechunk(body)? } else { body.to_vec() }));
    }
}

fn dechunk(mut data: &[u8]) -> Result<Vec<u8>, Error> {
    let bad = || Error::Failed("bad chunked answer".into());
    let mut out = Vec::new();
    loop {
        let line_end = find(data, b"\r\n").ok_or_else(bad)?;
        let size_text = String::from_utf8_lossy(&data[..line_end]);
        let size = usize::from_str_radix(size_text.split(';').next().unwrap_or("").trim(), 16).map_err(|_| bad())?;
        data = &data[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if data.len() < size + 2 {
            return Err(bad());
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn reasons(g: &Group, name: &str) -> Vec<String> {
    let mut out: Vec<String> = g
        .texts(name)
        .into_iter()
        .filter(|r| r != "none")
        .map(|r| {
            for suffix in ["-report", "-warning", "-error"] {
                if let Some(base) = r.strip_suffix(suffix) {
                    return base.to_string();
                }
            }
            r
        })
        .collect();
    out.dedup();
    out
}

fn printer_from(g: &Group, default: Option<&str>) -> Option<Printer> {
    let name = g.text("printer-name")?;
    let info = g.text("printer-info").filter(|s| !s.trim().is_empty()).unwrap_or_else(|| name.clone());
    let state = match g.int("printer-state") {
        Some(4) => PrinterState::Printing,
        Some(5) => PrinterState::Stopped,
        _ => PrinterState::Idle,
    };
    let names = g.texts("marker-names");
    let colors = g.texts("marker-colors");
    let levels = g.ints("marker-levels");
    let kinds = g.texts("marker-types");
    let markers = names
        .iter()
        .enumerate()
        .map(|(i, n)| Marker {
            name: n.clone(),
            color: colors.get(i).cloned().filter(|c| c.starts_with('#')),
            level: levels.get(i).copied().filter(|l| (0..=100).contains(l)),
            kind: kinds.get(i).cloned(),
        })
        .collect();
    let sides = g.texts("sides-supported");
    Some(Printer {
        is_default: default == Some(name.as_str()),
        info,
        location: g.text("printer-location").unwrap_or_default(),
        make_model: g.text("printer-make-and-model").unwrap_or_default(),
        state,
        reasons: reasons(g, "printer-state-reasons"),
        accepting: g.bool("printer-is-accepting-jobs").unwrap_or(true),
        device_uri: g.text("device-uri"),
        color: g.bool("color-supported").unwrap_or(false),
        duplex: sides.iter().any(|s| s.starts_with("two-sided")),
        media: g.texts("media-supported"),
        media_default: g.text("media-default"),
        markers,
        name,
    })
}

fn job_from(g: &Group) -> Option<Job> {
    let id = g.int("job-id")?;
    let printer = g.text("job-printer-uri").and_then(|u| u.rsplit('/').next().map(str::to_string)).unwrap_or_default();
    Some(Job {
        id,
        printer,
        title: g.text("job-name").unwrap_or_default(),
        state: JobState::from_ipp(g.int("job-state").unwrap_or(3)),
        reasons: reasons(g, "job-state-reasons"),
        user: g.text("job-originating-user-name").unwrap_or_default(),
        created: g.int("time-at-creation").map(i64::from),
        completed: g.int("time-at-completed").map(i64::from).filter(|t| *t > 0),
        pages: g.int("job-impressions-completed"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_ranges() {
        assert_eq!(parse_pages("1-3, 5,8-").unwrap(), vec![(1, 3), (5, 5), (8, i32::MAX)]);
        assert_eq!(parse_pages("").unwrap(), vec![]);
        assert!(parse_pages("3-1").is_err());
        assert!(parse_pages("0").is_err());
        assert!(parse_pages("a-b").is_err());
    }

    #[test]
    fn printer_names() {
        assert!(valid_printer_name("Office_Laser-2"));
        assert!(!valid_printer_name("bad name"));
        assert!(!valid_printer_name("../x"));
        assert!(!valid_printer_name(""));
    }

    #[test]
    fn formats() {
        assert_eq!(document_format(Path::new("a/B.PDF")), "application/pdf");
        assert_eq!(document_format(Path::new("x.docx")), "application/octet-stream");
    }

    #[test]
    fn http_answers() {
        let plain = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc";
        assert_eq!(http_body(plain).unwrap(), (200, b"abc".to_vec()));
        let chunked = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n";
        assert_eq!(http_body(chunked).unwrap(), (200, b"abcde".to_vec()));
        assert_eq!(http_body(b"HTTP/1.1 401 Unauthorized\r\n\r\n").unwrap().0, 401);
    }

    #[test]
    fn a_printer_group_becomes_a_printer() {
        let mut req = Request::new(0, 1);
        req.group(PRINTER)
            .name("printer-name", "Office")
            .keywords("printer-state-reasons", &["media-empty-error", "toner-low-report"])
            .keywords("sides-supported", &["one-sided", "two-sided-long-edge"])
            .keywords("marker-names", &["Black", "Cyan"])
            .keywords("marker-colors", &["#000000", "none"])
            .integer("printer-state", 5);
        let mut bytes = req.finish();
        bytes[2..4].copy_from_slice(&0u16.to_be_bytes());
        let res = ipp::decode(&bytes).unwrap();
        let p = printer_from(res.groups(PRINTER).next().unwrap(), Some("Office")).unwrap();
        assert_eq!(p.info, "Office");
        assert!(p.is_default && p.duplex && !p.color);
        assert_eq!(p.state, PrinterState::Stopped);
        assert_eq!(p.reasons, vec!["media-empty", "toner-low"]);
        assert_eq!(p.markers.len(), 2);
        assert_eq!(p.markers[0].color.as_deref(), Some("#000000"));
        assert_eq!(p.markers[1].color, None);
        assert_eq!(p.markers[0].level, None);
    }

    /// Against the machine's own CUPS when there is one (no printer needed).
    #[test]
    fn the_local_cups_answers() {
        let cups = Cups::new("nobody");
        if !cups.available() {
            return;
        }
        cups.printers().expect("CUPS-Get-Printers");
        cups.jobs(false).expect("Get-Jobs");
    }

    #[test]
    fn media_labels() {
        assert_eq!(media_label("iso_a4_210x297mm"), "A4");
        assert_eq!(media_label("na_letter_8.5x11in"), "Letter");
        assert_eq!(media_label("om_small-photo_100x150mm"), "10 x 15 cm");
        assert_eq!(media_label("na_govt-letter_8x10in"), "8 x 10 in");
    }
}
