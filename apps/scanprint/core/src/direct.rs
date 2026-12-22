//! A printer spoken to directly: IPP (RFC 8010 and 8011) over HTTP, as IPP
//! Everywhere and AirPrint printers take it. The messages are `shiny-print`'s;
//! what CUPS did in between (finding a format the printer takes) is
//! [`crate::doc`]'s.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use shiny_print::ipp::{self, Group, Request, Response, Value, JOB, PRINTER};
use shiny_print::{Error, Job, JobState, Marker, PrintOptions, Printer, PrinterState, Sides};

const ASK: Duration = Duration::from_secs(8);
/// A printer may take a page only when it has printed the one before.
const SEND: Duration = Duration::from_secs(600);

/// What a printer takes, beyond what [`Printer`] says.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Caps {
    pub formats: Vec<String>,
    /// PWG raster colours (`srgb_8`, `sgray_8`) and Apple's (`SRGB24`, `W8`).
    pub raster: Vec<String>,
    pub urf: Vec<String>,
    /// Dots per inch to make pages at.
    pub dpi: u32,
    /// How the back of a sheet lies (`normal`, `rotated`, `flipped`, ...).
    pub sheet_back: String,
    /// It can print some pages of a document by itself.
    pub page_ranges: bool,
    pub web: Option<String>,
    pub uuid: String,
}

/// The HTTP address of an `ipp://` or `ipps://` one.
fn url(uri: &str) -> Result<String, Error> {
    let bad = || Error::Invalid("not a printer address (ipp://…)".into());
    let (scheme, rest) = uri.split_once("://").ok_or_else(bad)?;
    let http = match scheme {
        "ipp" => "http",
        "ipps" => "https",
        _ => return Err(bad()),
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if host.is_empty() || uri.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(bad());
    }
    // IPP's own port when none is named: HTTP's would be 80.
    let named = host.rsplit_once(':').is_some_and(|(_, p)| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    Ok(format!("{http}://{host}{}/{path}", if named { "" } else { ":631" }))
}

fn request(op: u16, uri: &str) -> Request {
    static ID: AtomicU32 = AtomicU32::new(1);
    let mut r = Request::new(op, ID.fetch_add(1, Ordering::Relaxed));
    r.uri("printer-uri", uri);
    r
}

fn user() -> String {
    std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| "lite".into())
}

fn call(uri: &str, body: Vec<u8>, wait: Duration) -> Result<Response, Error> {
    let r = crate::http().post(url(uri)?).header("Content-Type", "application/ipp").timeout(wait).body(body).send().map_err(|e| {
        if e.is_timeout() || e.is_connect() {
            Error::Unavailable
        } else {
            Error::Failed(e.without_url().to_string())
        }
    })?;
    match r.status().as_u16() {
        200 => {}
        401 | 403 => return Err(Error::Denied),
        404 => return Err(Error::NotFound),
        s => return Err(Error::Failed(format!("the printer answered HTTP {s}"))),
    }
    let bytes = r.bytes().map_err(|_| Error::Unavailable)?;
    let res = ipp::decode(&bytes).map_err(Error::Failed)?;
    if res.ok() {
        return Ok(res);
    }
    Err(match res.status {
        0x0401..=0x0403 => Error::Denied,
        0x0406 => Error::NotFound,
        0x040a => Error::Invalid("the printer does not take this kind of document".into()),
        0x0507 => Error::Failed("the printer is busy".into()),
        s => Error::Failed(res.message().unwrap_or_else(|| format!("IPP status 0x{s:04x}"))),
    })
}

fn reasons(g: &Group, name: &str) -> Vec<String> {
    let mut out: Vec<String> = g
        .texts(name)
        .into_iter()
        .filter(|r| r != "none")
        .map(|r| ["-report", "-warning", "-error"].iter().find_map(|s| r.strip_suffix(s)).map(String::from).unwrap_or(r))
        .collect();
    out.dedup();
    out
}

const WANT: &[&str] = &[
    "printer-name",
    "printer-info",
    "printer-location",
    "printer-make-and-model",
    "printer-state",
    "printer-state-reasons",
    "printer-is-accepting-jobs",
    "printer-more-info",
    "printer-uuid",
    "color-supported",
    "sides-supported",
    "media-supported",
    "media-ready",
    "media-default",
    "marker-names",
    "marker-colors",
    "marker-levels",
    "marker-types",
    "document-format-supported",
    "page-ranges-supported",
    "pwg-raster-document-type-supported",
    "pwg-raster-document-resolution-supported",
    "pwg-raster-document-sheet-back",
    "printer-resolution-supported",
    "printer-resolution-default",
    "urf-supported",
];

/// 300 dpi when it can (sharp, and a quarter of 600's work), else the nearest
/// finer one, else what there is.
fn pick_dpi(list: &[Value], urf: &[String]) -> u32 {
    let mut all: Vec<u32> = list
        .iter()
        .filter_map(|v| match v {
            // Units: 3 is per inch, 4 per centimetre.
            Value::Resolution(x, y, 3) if x == y => Some(*x as u32),
            _ => None,
        })
        .collect();
    // "RS300-600"
    all.extend(urf.iter().filter_map(|u| u.strip_prefix("RS")).flat_map(|r| r.split('-').filter_map(|n| n.parse::<u32>().ok()).collect::<Vec<_>>()));
    all.retain(|d| (100..=1200).contains(d));
    all.sort_unstable();
    all.iter().copied().find(|d| *d >= 300).or(all.last().copied()).unwrap_or(300)
}

/// Asks the printer what it is, how it is and what it takes.
pub fn attributes(uri: &str) -> Result<(Printer, Caps), Error> {
    let mut r = request(ipp::GET_PRINTER_ATTRIBUTES, uri);
    r.name("requesting-user-name", &user()).keywords("requested-attributes", WANT);
    let res = call(uri, r.finish(), ASK)?;
    let g = res.groups(PRINTER).next().ok_or(Error::NotFound)?;
    Ok(read(uri, g))
}

fn read(uri: &str, g: &Group) -> (Printer, Caps) {
    let name = g.text("printer-name").unwrap_or_default();
    let model = g.text("printer-make-and-model").unwrap_or_default();
    let (names, colors, levels, kinds) = (g.texts("marker-names"), g.texts("marker-colors"), g.ints("marker-levels"), g.texts("marker-types"));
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
    // The paper loaded first, then the rest: a phone-sized list to choose from.
    let ready = g.texts("media-ready");
    let mut media = ready.clone();
    media.extend(g.texts("media-supported").into_iter().filter(|m| !ready.contains(m) && !m.starts_with("custom_")));
    let urf = g.texts("urf-supported");
    let all = |n: &str| g.attrs.get(n).cloned().unwrap_or_default();
    let mut dpi = all("pwg-raster-document-resolution-supported");
    if dpi.is_empty() {
        dpi = all("printer-resolution-supported");
    }
    let printer = Printer {
        info: g.text("printer-info").filter(|s| !s.trim().is_empty()).or_else(|| Some(model.clone()).filter(|m| !m.is_empty())).unwrap_or_else(|| name.clone()),
        location: g.text("printer-location").unwrap_or_default(),
        make_model: model,
        state: match g.int("printer-state") {
            Some(4) => PrinterState::Printing,
            Some(5) => PrinterState::Stopped,
            _ => PrinterState::Idle,
        },
        reasons: reasons(g, "printer-state-reasons"),
        accepting: g.bool("printer-is-accepting-jobs").unwrap_or(true),
        is_default: false,
        device_uri: Some(uri.to_string()),
        color: g.bool("color-supported").unwrap_or(false),
        duplex: g.texts("sides-supported").iter().any(|s| s.starts_with("two-sided")),
        media_default: g.text("media-default").or_else(|| ready.first().cloned()),
        media,
        markers,
        name,
    };
    let caps = Caps {
        formats: g.texts("document-format-supported").iter().map(|f| f.to_ascii_lowercase()).collect(),
        raster: g.texts("pwg-raster-document-type-supported"),
        dpi: pick_dpi(&dpi, &urf),
        urf,
        sheet_back: g.text("pwg-raster-document-sheet-back").unwrap_or_else(|| "normal".into()),
        page_ranges: g.bool("page-ranges-supported").unwrap_or(false),
        // Only a web address: it is handed to the browser.
        web: g.text("printer-more-info").filter(|u| u.starts_with("http://") || u.starts_with("https://")),
        uuid: g.text("printer-uuid").unwrap_or_default().trim_start_matches("urn:uuid:").to_ascii_lowercase(),
    };
    (printer, caps)
}

/// Sends a document (`format` a MIME type the printer takes); the job's
/// number.
pub fn print(uri: &str, format: &str, data: Vec<u8>, o: &PrintOptions, ranges: bool) -> Result<i32, Error> {
    if data.is_empty() {
        return Err(Error::Invalid("the document is empty".into()));
    }
    let mut r = request(ipp::PRINT_JOB, uri);
    r.name("requesting-user-name", &user()).name("job-name", if o.title.trim().is_empty() { "Document" } else { o.title.trim() }).mime("document-format", format);
    r.group(JOB);
    if o.copies > 1 {
        r.integer("copies", o.copies.min(99) as i32);
    }
    if ranges && !o.pages.is_empty() {
        r.ranges("page-ranges", &o.pages);
    }
    if let Some(s) = o.sides {
        r.keyword("sides", match s {
            Sides::One => "one-sided",
            Sides::LongEdge => "two-sided-long-edge",
            Sides::ShortEdge => "two-sided-short-edge",
        });
    }
    if let Some(c) = o.color {
        r.keyword("print-color-mode", if c { "color" } else { "monochrome" });
    }
    if let Some(m) = o.media.as_deref().filter(|m| !m.is_empty() && m.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))) {
        r.keyword("media", m);
    }
    let mut body = r.finish();
    body.extend_from_slice(&data);
    drop(data);
    let res = call(uri, body, SEND)?;
    let id = res.groups(JOB).find_map(|g| g.int("job-id"));
    id.ok_or_else(|| Error::Failed("the printer gave no job number".into()))
}

/// How a job is doing.
pub fn job(uri: &str, id: i32) -> Result<Job, Error> {
    let mut r = request(ipp::GET_JOB_ATTRIBUTES, uri);
    r.integer("job-id", id).name("requesting-user-name", &user()).keywords("requested-attributes", &["job-id", "job-name", "job-state", "job-state-reasons", "job-impressions-completed"]);
    let res = call(uri, r.finish(), ASK)?;
    let g = res.groups(JOB).next().ok_or(Error::NotFound)?;
    Ok(Job {
        id,
        printer: String::new(),
        title: g.text("job-name").unwrap_or_default(),
        state: match g.int("job-state").unwrap_or(3) {
            3 => JobState::Pending,
            4 => JobState::Held,
            5 => JobState::Printing,
            6 => JobState::Stopped,
            7 => JobState::Canceled,
            8 => JobState::Aborted,
            _ => JobState::Completed,
        },
        reasons: reasons(g, "job-state-reasons"),
        user: user(),
        created: None,
        completed: None,
        pages: g.int("job-impressions-completed").filter(|n| *n > 0),
    })
}

pub fn cancel(uri: &str, id: i32) -> Result<(), Error> {
    let mut r = request(ipp::CANCEL_JOB, uri);
    r.integer("job-id", id).name("requesting-user-name", &user());
    call(uri, r.finish(), ASK).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_become_http() {
        assert_eq!(url("ipp://10.0.0.9/ipp/print").unwrap(), "http://10.0.0.9:631/ipp/print");
        assert_eq!(url("ipps://hall.local:443/ipp/print").unwrap(), "https://hall.local:443/ipp/print");
        assert_eq!(url("ipp://[fe80::1]:631/x").unwrap(), "http://[fe80::1]:631/x");
        assert!(url("file:///etc/passwd").is_err() && url("ipp://a b/").is_err() && url("ipp:///x").is_err());
    }

    #[test]
    fn three_hundred_dots_when_it_can() {
        let r = |d| Value::Resolution(d, d, 3);
        assert_eq!(pick_dpi(&[r(600), r(300), r(1200)], &[]), 300);
        assert_eq!(pick_dpi(&[r(600)], &[]), 600);
        assert_eq!(pick_dpi(&[], &["W8".into(), "RS360-720".into()]), 360);
        assert_eq!(pick_dpi(&[r(203)], &[]), 203);
        assert_eq!(pick_dpi(&[], &[]), 300);
    }
}
