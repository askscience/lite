//! Scanning without a driver: eSCL (AirScan), which network scanners and
//! multifunction printers of the last ten years speak, and USB ones through
//! `ipp-usb`. Plain HTTP and small XML documents.
//!
//! A scan is a job: `POST ScanJobs` with the settings, then `NextDocument` as
//! often as there are pages.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use reqwest::blocking::Response;
use reqwest::StatusCode;

use crate::sane::{Choice, ModeKind, Request, ScanError, ScanOptions, SourceKind};

const ASK: Duration = Duration::from_secs(10);
/// A slow page at a high resolution.
const PAGE: Duration = Duration::from_secs(300);
/// eSCL measures in 1/300 inch.
const UNIT_MM: f64 = 25.4 / 300.0;
const MAX_PAGE: u64 = 400 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Caps {
    pub model: String,
    pub options: ScanOptions,
    /// The feeder's paper when it is not the glass's, millimetres.
    pub feeder_mm: Option<(f64, f64)>,
}

fn failed(e: reqwest::Error) -> ScanError {
    if e.is_timeout() {
        ScanError::TimedOut
    } else {
        ScanError::Unreachable
    }
}

fn get(url: &str, wait: Duration) -> Result<Response, ScanError> {
    crate::http().get(url).timeout(wait).send().map_err(failed)
}

/// An eSCL address the app may use.
pub fn valid(url: &str) -> bool {
    (url.starts_with("http://") || url.starts_with("https://")) && url.len() < 300 && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

pub fn capabilities(url: &str) -> Result<Caps, ScanError> {
    if !valid(url) {
        return Err(ScanError::Invalid);
    }
    let r = get(&format!("{url}/ScannerCapabilities"), ASK)?;
    if !r.status().is_success() {
        return Err(ScanError::Unreachable);
    }
    let mut xml = String::new();
    r.take(1 << 20).read_to_string(&mut xml).map_err(|_| ScanError::Unreachable)?;
    parse(&xml).ok_or(ScanError::Failed)
}

fn mode(word: &str) -> Option<ModeKind> {
    match word {
        "RGB24" => Some(ModeKind::Color),
        "Grayscale8" => Some(ModeKind::Gray),
        // A one-bit scan is not JPEG: black and white is made from grey here.
        "BlackAndWhite1" => Some(ModeKind::Lineart),
        _ => None,
    }
}

/// The scanner's description, down to what the window offers.
pub fn parse(xml: &str) -> Option<Caps> {
    let doc = roxmltree::Document::parse(xml).ok()?;
    let root = doc.root_element();
    let find = |n: roxmltree::Node<'_, '_>, name: &str| n.descendants().find(|d| d.tag_name().name() == name).map(|d| d.id());
    let text = |n: roxmltree::Node<'_, '_>, name: &str| n.descendants().find(|d| d.tag_name().name() == name).and_then(|d| d.text()).map(|t| t.trim().to_string());
    let mut c = Caps { model: text(root, "MakeAndModel").unwrap_or_default(), ..Caps::default() };
    let mut gray = false;
    for (section, kind) in [("PlatenInputCaps", SourceKind::Flatbed), ("AdfSimplexInputCaps", SourceKind::Feeder), ("AdfDuplexInputCaps", SourceKind::Duplex)] {
        let Some(n) = find(root, section).and_then(|id| doc.get_node(id)) else { continue };
        c.options.sources.push(Choice { value: section.into(), kind });
        let side = |name: &str| text(n, name).and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0) * UNIT_MM;
        let (w, h) = (side("MaxWidth"), side("MaxHeight"));
        if c.options.width_mm == 0.0 {
            (c.options.width_mm, c.options.height_mm) = (w, h);
        } else if kind == SourceKind::Feeder && (w, h) != (c.options.width_mm, c.options.height_mm) {
            c.feeder_mm = Some((w, h));
        }
        for d in n.descendants().filter(|d| d.is_element()) {
            match d.tag_name().name() {
                "ColorMode" => {
                    if let Some(k) = d.text().and_then(|t| mode(t.trim())) {
                        gray |= k == ModeKind::Gray;
                        if !c.options.modes.iter().any(|m| m.kind == k) {
                            c.options.modes.push(Choice { value: d.text().unwrap_or("").trim().into(), kind: k });
                        }
                    }
                }
                "DiscreteResolution" => c.options.resolutions.extend(text(d, "XResolution").and_then(|t| t.parse::<u32>().ok())),
                "XResolutionRange" => {
                    let n = |k: &str| text(d, k).and_then(|t| t.parse::<u32>().ok());
                    if let (Some(lo), Some(hi)) = (n("Min"), n("Max")) {
                        c.options.resolutions.extend(crate::sane::COMMON_DPI.iter().filter(|d| (lo..=hi).contains(d)));
                    }
                }
                _ => {}
            }
        }
    }
    let o = &mut c.options;
    if o.sources.is_empty() {
        return None;
    }
    // Black and white comes from grey, so it is there whenever grey is.
    if gray && !o.modes.iter().any(|m| m.kind == ModeKind::Lineart) {
        o.modes.push(Choice { value: "Grayscale8".into(), kind: ModeKind::Lineart });
    }
    let order = |k: ModeKind| match k {
        ModeKind::Color => 0,
        ModeKind::Gray => 1,
        ModeKind::Lineart => 2,
    };
    o.modes.sort_by_key(|m| order(m.kind));
    o.resolutions.sort_unstable();
    o.resolutions.dedup();
    o.resolution = o.resolutions.iter().copied().find(|d| *d == 300).or_else(|| o.resolutions.iter().copied().filter(|d| *d <= 300).max()).or(o.resolutions.first().copied()).unwrap_or(300);
    Some(c)
}

/// The scan settings document.
pub fn settings(req: &Request, caps: &Caps, source: SourceKind, mode: ModeKind) -> String {
    let feeder = source != SourceKind::Flatbed;
    let (wmm, hmm) = caps.feeder_mm.filter(|_| feeder).unwrap_or((caps.options.width_mm, caps.options.height_mm));
    let (bw, bh) = (wmm / UNIT_MM, hmm / UNIT_MM);
    let [x, y, w, h] = req.area.filter(|_| !feeder).unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let c = |v: f64| v.clamp(0.0, 1.0);
    let (x, y) = (c(x), c(y));
    let (w, h) = (c(w).min(1.0 - x), c(h).min(1.0 - y));
    let u = |v: f64| v.round().max(0.0) as u32;
    // No size known: no region, the scanner takes all it has.
    let region = if bw > 0.0 && bh > 0.0 {
        format!(
            "<pwg:ScanRegions><pwg:ScanRegion><pwg:ContentRegionUnits>escl:ThreeHundredthsOfInches</pwg:ContentRegionUnits>\
             <pwg:XOffset>{}</pwg:XOffset><pwg:YOffset>{}</pwg:YOffset><pwg:Width>{}</pwg:Width><pwg:Height>{}</pwg:Height></pwg:ScanRegion></pwg:ScanRegions>",
            u(x * bw),
            u(y * bh),
            u(w * bw).max(16),
            u(h * bh).max(16)
        )
    } else {
        String::new()
    };
    let color = if mode == ModeKind::Color { "RGB24" } else { "Grayscale8" };
    let dpi = if req.resolution > 0 { req.resolution } else { caps.options.resolution };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <scan:ScanSettings xmlns:scan=\"http://schemas.hp.com/imaging/escl/2011/05/03\" xmlns:pwg=\"http://www.pwg.org/schemas/2010/12/sm\">\
         <pwg:Version>2.0</pwg:Version><scan:Intent>Document</scan:Intent>{region}\
         <pwg:InputSource>{}</pwg:InputSource>{}\
         <scan:ColorMode>{color}</scan:ColorMode><scan:XResolution>{dpi}</scan:XResolution><scan:YResolution>{dpi}</scan:YResolution>\
         <pwg:DocumentFormat>image/jpeg</pwg:DocumentFormat><scan:DocumentFormatExt>image/jpeg</scan:DocumentFormatExt></scan:ScanSettings>",
        if feeder { "Feeder" } else { "Platen" },
        if feeder { format!("<scan:Duplex>{}</scan:Duplex>", source == SourceKind::Duplex) } else { String::new() },
    )
}

/// Why the scanner will not scan, from its status page.
fn trouble(url: &str) -> ScanError {
    let mut xml = String::new();
    let ok = get(&format!("{url}/ScannerStatus"), ASK).is_ok_and(|r| r.take(1 << 20).read_to_string(&mut xml).is_ok());
    if !ok {
        return ScanError::Unreachable;
    }
    let has = |w: &str| xml.contains(w);
    if has("ScannerAdfEmpty") {
        ScanError::NoPaper
    } else if has("ScannerAdfJam") || has("ScannerAdfMispick") {
        ScanError::Jammed
    } else if has("ScannerAdfHatchOpen") || has("CoverOpen") {
        ScanError::CoverOpen
    } else if has(">Processing<") || has(">Busy<") {
        ScanError::Busy
    } else {
        ScanError::Failed
    }
}

/// Stops the job when it is left early.
struct Running(String);

impl Drop for Running {
    fn drop(&mut self) {
        if !self.0.is_empty() {
            let _ = crate::http().delete(&self.0).timeout(ASK).send();
        }
    }
}

/// Scans into `dir`: one page from the glass, all the feeder holds else.
pub fn scan(url: &str, req: &Request, caps: &Caps, source: SourceKind, mode: ModeKind, dir: &Path, cancel: &AtomicBool) -> Result<Vec<PathBuf>, ScanError> {
    if !valid(url) {
        return Err(ScanError::Invalid);
    }
    let body = settings(req, caps, source, mode);
    let r = crate::http().post(format!("{url}/ScanJobs")).header("Content-Type", "text/xml").timeout(Duration::from_secs(60)).body(body).send().map_err(failed)?;
    match r.status() {
        StatusCode::CREATED | StatusCode::OK | StatusCode::ACCEPTED => {}
        StatusCode::SERVICE_UNAVAILABLE => {
            return Err(match trouble(url) {
                ScanError::Failed => ScanError::Busy,
                e => e,
            })
        }
        StatusCode::CONFLICT | StatusCode::BAD_REQUEST => {
            return Err(match trouble(url) {
                ScanError::Failed => ScanError::Invalid,
                e => e,
            })
        }
        _ => return Err(trouble(url)),
    }
    let place = r.headers().get("Location").and_then(|l| l.to_str().ok()).ok_or(ScanError::Failed)?.to_string();
    let mut job = Running(on_scanner(url, &place));
    let feeder = source != SourceKind::Flatbed;
    let mut made = Vec::new();
    let mut waited = Instant::now();
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(ScanError::Cancelled);
        }
        let r = get(&format!("{}/NextDocument", job.0), PAGE)?;
        match r.status() {
            s if s.is_success() => {
                let path = dir.join(format!("page-{}.jpg", made.len() + 1));
                let mut f = std::fs::File::create(&path).map_err(|_| ScanError::Failed)?;
                let mut r = r.take(MAX_PAGE);
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(ScanError::Cancelled);
                    }
                    match r.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => std::io::Write::write_all(&mut f, &buf[..n]).map_err(|_| ScanError::Failed)?,
                        Err(_) => return Err(ScanError::Unreachable),
                    }
                }
                made.push(path);
                waited = Instant::now();
                if !feeder {
                    break;
                }
            }
            // The page is not ready yet.
            StatusCode::SERVICE_UNAVAILABLE if waited.elapsed() < PAGE => std::thread::sleep(Duration::from_millis(400)),
            // No more pages.
            StatusCode::NOT_FOUND | StatusCode::GONE if !made.is_empty() => {
                job.0.clear();
                break;
            }
            _ if !made.is_empty() => break,
            _ => {
                return Err(match trouble(url) {
                    ScanError::Failed if feeder => ScanError::NoPaper,
                    e => e,
                })
            }
        }
    }
    Ok(made)
}

/// The job's address on the scanner itself: some name another host or port
/// (or a scheme their own certificate does not fit) in `Location`.
fn on_scanner(url: &str, place: &str) -> String {
    let origin = url.splitn(4, '/').take(3).collect::<Vec<_>>().join("/");
    let path = match place.split_once("://") {
        Some((_, rest)) => rest.split_once('/').map_or("", |p| p.1),
        None => place.trim_start_matches('/'),
    };
    format!("{origin}/{}", path.trim_end_matches('/'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scanner_is_understood() {
        let c = parse(crate::sim::CAPABILITIES).unwrap();
        assert_eq!(c.model, "Lite Simulator MFP");
        assert_eq!(c.options.modes.iter().map(|m| m.kind).collect::<Vec<_>>(), [ModeKind::Color, ModeKind::Gray, ModeKind::Lineart]);
        assert_eq!(c.options.sources.iter().map(|m| m.kind).collect::<Vec<_>>(), [SourceKind::Flatbed, SourceKind::Feeder]);
        assert_eq!(c.options.resolutions, [75, 150, 300, 600]);
        assert_eq!(c.options.resolution, 300);
        assert!((c.options.width_mm - 215.9).abs() < 0.1);
        assert!(parse("<html>").is_none() && parse("<a/>").is_none());
    }

    #[test]
    fn settings_say_the_frame_and_the_source() {
        let c = parse(crate::sim::CAPABILITIES).unwrap();
        let r = Request { resolution: 150, area: Some([0.5, 0.0, 0.9, 0.5]), ..Request::default() };
        let x = settings(&r, &c, SourceKind::Flatbed, ModeKind::Lineart);
        roxmltree::Document::parse(&x).unwrap();
        assert!(x.contains("<pwg:XOffset>1275</pwg:XOffset>") && x.contains("<pwg:Width>1275</pwg:Width>"), "{x}");
        assert!(x.contains("Platen") && x.contains("Grayscale8") && x.contains(">150<") && !x.contains("Duplex"));
        let x = settings(&r, &c, SourceKind::Feeder, ModeKind::Color);
        assert!(x.contains("<pwg:XOffset>0<") && x.contains("<scan:Duplex>false<") && x.contains("RGB24"));
    }

    #[test]
    fn a_job_stays_on_its_scanner() {
        assert_eq!(on_scanner("http://10.0.0.9:80/eSCL", "/eSCL/ScanJobs/7"), "http://10.0.0.9:80/eSCL/ScanJobs/7");
        assert_eq!(on_scanner("https://10.0.0.9:443/eSCL", "http://elsewhere.example/eSCL/ScanJobs/7/"), "https://10.0.0.9:443/eSCL/ScanJobs/7");
    }
}
