//! Scanners through SANE's `scanimage`: list them, read a scanner's options
//! and scan pages to PNG.
//!
//! The options a window can set are few and the same for every scanner:
//! source (glass or feeder), colour mode, resolution and an area. Each
//! scanner names them its own way ("Color", "24bit Color", "ADF Duplex"), so
//! [`ScanOptions`] keeps the scanner's own strings next to a plain kind.
//!
//! Cameras (SANE's `v4l` backend) are never listed nor opened: scanning one
//! would switch a webcam on.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Listing waits for network scanners to answer (sane-airscan browses mDNS).
const LIST_TIMEOUT: Duration = Duration::from_secs(25);
const OPTIONS_TIMEOUT: Duration = Duration::from_secs(25);
/// A 1200 dpi colour page on a slow USB scanner takes minutes.
const SCAN_TIMEOUT: Duration = Duration::from_secs(600);

/// Resolutions offered when a scanner gives a range rather than a list.
pub(crate) const COMMON_DPI: [u32; 7] = [75, 100, 150, 200, 300, 600, 1200];

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Scanner {
    /// SANE's device name, e.g. `airscan:e0:HP OfficeJet` or `test:0`.
    pub device: String,
    pub vendor: String,
    pub model: String,
    /// What SANE says it is ("flatbed scanner", "eSCL network scanner").
    pub kind: String,
}

impl Scanner {
    pub fn label(&self) -> String {
        let vendor = self.vendor.trim();
        let model = self.model.trim();
        if vendor.is_empty() || vendor.eq_ignore_ascii_case("noname") || model.to_lowercase().starts_with(&vendor.to_lowercase()) {
            model.to_string()
        } else {
            format!("{vendor} {model}")
        }
    }
}

/// A device name that is safe to pass to `scanimage -d` and is not a camera.
pub fn valid_device(device: &str) -> bool {
    !device.is_empty()
        && device.len() <= 256
        && !device.starts_with('-')
        && !device.chars().any(|c| c.is_control())
        && !is_camera(device, "")
}

fn is_camera(device: &str, kind: &str) -> bool {
    let d = device.to_ascii_lowercase();
    let k = kind.to_ascii_lowercase();
    d.starts_with("v4l") || k.contains("camera") || k.contains("webcam") || k.contains("video")
}

/// `scanimage -f '%d\t%v\t%m\t%t%n'` output → scanners, cameras left out.
/// A network scanner that both `airscan` and `escl` see is listed once (the
/// `airscan` one, which also speaks WSD).
pub fn parse_list(out: &str) -> Vec<Scanner> {
    let mut list: Vec<Scanner> = Vec::new();
    for line in out.lines() {
        let mut f = line.split('\t');
        let (Some(device), Some(vendor), Some(model)) = (f.next(), f.next(), f.next()) else { continue };
        let kind = f.next().unwrap_or("").trim().to_string();
        let device = device.trim().to_string();
        if !valid_device(&device) || is_camera(&device, &kind) {
            continue;
        }
        let s = Scanner { device, vendor: vendor.trim().into(), model: model.trim().into(), kind };
        let same = |o: &Scanner| o.label().eq_ignore_ascii_case(&s.label()) && backend(&o.device) != backend(&s.device);
        if let Some(i) = list.iter().position(same) {
            if backend(&s.device) == "airscan" {
                list[i] = s;
            }
            continue;
        }
        list.push(s);
    }
    list
}

/// Every scanner's label, with " 2", " 3", … after a repeated one (two of
/// the same model on one network).
pub fn distinct_labels(list: &[Scanner]) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    list.iter()
        .map(|s| {
            let base = s.label();
            let n = seen.iter().filter(|l| l.eq_ignore_ascii_case(&base)).count();
            seen.push(base.clone());
            if n == 0 { base } else { format!("{base} {}", n + 1) }
        })
        .collect()
}

fn backend(device: &str) -> &str {
    device.split(':').next().unwrap_or("")
}

/// Every scanner SANE finds.
pub fn list() -> Result<Vec<Scanner>, ScanError> {
    let out = run(&["-f", "%d\t%v\t%m\t%t%n"], LIST_TIMEOUT)?;
    Ok(parse_list(&out))
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ModeKind {
    Color,
    Gray,
    Lineart,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    Flatbed,
    Feeder,
    Duplex,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Choice<K> {
    /// The scanner's own word for it, passed back to `scanimage`.
    pub value: String,
    pub kind: K,
}

#[derive(Debug, Clone, Serialize, PartialEq, Default)]
pub struct ScanOptions {
    pub modes: Vec<Choice<ModeKind>>,
    pub sources: Vec<Choice<SourceKind>>,
    pub resolutions: Vec<u32>,
    /// The resolution scans use unless the window picks another.
    pub resolution: u32,
    /// The largest area, in millimetres (0 when the scanner does not say).
    pub width_mm: f64,
    pub height_mm: f64,
}

fn mode_kind(v: &str) -> Option<ModeKind> {
    let l = v.to_ascii_lowercase();
    if l.contains("colo") {
        Some(ModeKind::Color)
    } else if l.contains("gray") || l.contains("grey") {
        Some(ModeKind::Gray)
    } else if l.contains("lineart") || l.contains("binary") || l.contains("black") || l.contains("halftone") || l.contains("mono") {
        Some(ModeKind::Lineart)
    } else {
        None
    }
}

fn source_kind(v: &str) -> SourceKind {
    let l = v.to_ascii_lowercase();
    if l.contains("duplex") {
        SourceKind::Duplex
    } else if l.contains("adf") || l.contains("feeder") || l.contains("automatic") {
        SourceKind::Feeder
    } else {
        SourceKind::Flatbed
    }
}

/// `1..1200` or `0..215.9` (unit already stripped).
fn range(spec: &str) -> Option<(f64, f64)> {
    let spec = spec.split(" (").next().unwrap_or(spec);
    let (a, b) = spec.split_once("..")?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

fn strip_unit(s: &str, unit: &str) -> String {
    match s.split_once(" (") {
        Some((head, tail)) => format!("{} ({}", head.trim_end_matches(unit), tail),
        None => s.trim_end_matches(unit).to_string(),
    }
}

/// One option line of `scanimage -A`: `--mode Gray|Color [Gray]` →
/// (`mode`, `Gray|Color`, `Gray`); inactive options are skipped.
fn option_line(line: &str) -> Option<(String, String, String)> {
    let line = line.trim();
    if !line.starts_with('-') {
        return None;
    }
    let (name, rest) = line.split_once(' ')?;
    let name = name.trim_start_matches('-');
    let name = name.split('[').next().unwrap_or(name).to_string();
    let open = rest.rfind(" [")?;
    let spec = rest[..open].trim().to_string();
    let default = rest[open + 2..].trim_end_matches(']').to_string();
    if default == "inactive" {
        return None;
    }
    Some((name, spec, default))
}

/// `scanimage -d DEV -A` → the options the window offers.
pub fn parse_options(out: &str) -> ScanOptions {
    let mut o = ScanOptions::default();
    let mut dpi_default = 0u32;
    for line in out.lines() {
        let Some((name, spec, default)) = option_line(line) else { continue };
        match name.as_str() {
            "mode" => {
                for v in spec.split('|') {
                    if let Some(kind) = mode_kind(v) {
                        if !o.modes.iter().any(|c| c.kind == kind) {
                            o.modes.push(Choice { value: v.trim().into(), kind });
                        }
                    }
                }
            }
            "source" => {
                for v in spec.split('|') {
                    let kind = source_kind(v);
                    if !o.sources.iter().any(|c| c.kind == kind) {
                        o.sources.push(Choice { value: v.trim().into(), kind });
                    }
                }
            }
            "resolution" | "x-resolution" if o.resolutions.is_empty() => {
                let spec = strip_unit(&spec, "dpi");
                if let Some((lo, hi)) = range(&spec) {
                    o.resolutions = COMMON_DPI.iter().copied().filter(|d| (*d as f64) >= lo && (*d as f64) <= hi).collect();
                } else {
                    o.resolutions = spec.split('|').filter_map(|v| v.trim().parse::<f64>().ok()).map(|v| v.round() as u32).collect();
                }
                dpi_default = default.trim_end_matches("dpi").parse::<f64>().map(|v| v.round() as u32).unwrap_or(0);
            }
            "x" | "l" => {
                if let Some((_, hi)) = range(&strip_unit(&spec, "mm")) {
                    o.width_mm = o.width_mm.max(hi);
                }
            }
            "y" | "t" => {
                if let Some((_, hi)) = range(&strip_unit(&spec, "mm")) {
                    o.height_mm = o.height_mm.max(hi);
                }
            }
            _ => {}
        }
    }
    o.resolutions.sort_unstable();
    o.resolutions.dedup();
    // 300 dpi reads well and stays small; else the scanner's own default.
    o.resolution = if o.resolutions.contains(&300) {
        300
    } else if o.resolutions.contains(&dpi_default) {
        dpi_default
    } else {
        o.resolutions.iter().copied().filter(|d| *d <= 300).max().or_else(|| o.resolutions.first().copied()).unwrap_or(0)
    };
    o
}

pub fn options(device: &str) -> Result<ScanOptions, ScanError> {
    if !valid_device(device) {
        return Err(ScanError::Invalid);
    }
    let out = run(&["-d", device, "-A"], OPTIONS_TIMEOUT)?;
    Ok(parse_options(&out))
}

/// What one scan asks for. `area` is a fraction of the whole bed
/// (`x, y, w, h` in 0..1); none scans everything.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub device: String,
    pub source: Option<String>,
    pub mode: Option<String>,
    pub resolution: u32,
    pub area: Option<[f64; 4]>,
    /// Every page the feeder holds (else one page).
    pub batch: bool,
}

/// `scanimage` arguments for `req`, writing PNG to `out` (with `%d` for a
/// batch).
pub fn args(req: &Request, opts: &ScanOptions, out: &Path) -> Vec<String> {
    let mut a = vec!["-d".to_string(), req.device.clone(), "--format=png".to_string()];
    if let Some(s) = &req.source {
        a.push(format!("--source={s}"));
    }
    if let Some(m) = &req.mode {
        a.push(format!("--mode={m}"));
    }
    if req.resolution > 0 {
        a.push(format!("--resolution={}", req.resolution));
    }
    // No area means the whole bed: a scanner's own default is often smaller.
    if opts.width_mm > 0.0 && opts.height_mm > 0.0 {
        let [x, y, w, h] = req.area.unwrap_or([0.0, 0.0, 1.0, 1.0]);
        let c = |v: f64| v.clamp(0.0, 1.0);
        let (x, y) = (c(x), c(y));
        let (w, h) = (c(w).min(1.0 - x), c(h).min(1.0 - y));
        let mm = |v: f64| format!("{:.1}", v);
        a.extend(["-l".to_string(), mm(x * opts.width_mm)]);
        a.extend(["-t".to_string(), mm(y * opts.height_mm)]);
        a.extend(["-x".to_string(), mm(w * opts.width_mm)]);
        a.extend(["-y".to_string(), mm(h * opts.height_mm)]);
    }
    if req.batch {
        a.push(format!("--batch={}", out.display()));
    } else {
        a.push(format!("--output-file={}", out.display()));
    }
    a
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanError {
    /// SANE or `scanimage` is not installed.
    Missing,
    /// No scanner answered (or none matched the one asked for).
    NoScanner,
    Invalid,
    Busy,
    NoPaper,
    Jammed,
    CoverOpen,
    Unreachable,
    Cancelled,
    TimedOut,
    Failed,
}

impl ScanError {
    pub fn code(&self) -> &'static str {
        match self {
            ScanError::Missing => "missing",
            ScanError::NoScanner => "no_scanner",
            ScanError::Invalid => "invalid",
            ScanError::Busy => "busy",
            ScanError::NoPaper => "no_paper",
            ScanError::Jammed => "jammed",
            ScanError::CoverOpen => "cover_open",
            ScanError::Unreachable => "unreachable",
            ScanError::Cancelled => "cancelled",
            ScanError::TimedOut => "timed_out",
            ScanError::Failed => "failed",
        }
    }

    pub fn message(&self) -> &'static str {
        match self {
            ScanError::Missing => "Scanning needs SANE (sane-utils) on this computer",
            ScanError::NoScanner => "No scanner was found",
            ScanError::Invalid => "That scanner or setting is not valid",
            ScanError::Busy => "The scanner is busy",
            ScanError::NoPaper => "There is no paper in the feeder",
            ScanError::Jammed => "The paper is jammed",
            ScanError::CoverOpen => "The scanner's cover is open",
            ScanError::Unreachable => "The scanner did not answer",
            ScanError::Cancelled => "Scan cancelled",
            ScanError::TimedOut => "The scanner took too long",
            ScanError::Failed => "The scan failed",
        }
    }
}

/// What `scanimage`'s error output means.
pub fn classify(stderr: &str) -> ScanError {
    let l = stderr.to_ascii_lowercase();
    if l.contains("out of documents") || l.contains("no documents") || l.contains("no_docs") || l.contains("feeder is empty") {
        ScanError::NoPaper
    } else if l.contains("jam") {
        ScanError::Jammed
    } else if l.contains("cover") {
        ScanError::CoverOpen
    } else if l.contains("busy") {
        ScanError::Busy
    } else if l.contains("invalid argument") || l.contains("no such") || l.contains("not found") || l.contains("i/o error") || l.contains("error during device i/o") {
        ScanError::Unreachable
    } else if l.contains("not a valid") || l.contains("unrecognized option") || l.contains("is not a valid") {
        ScanError::Invalid
    } else {
        ScanError::Failed
    }
}

/// `scanimage` (`LITE_SCANIMAGE` for another one, or none in tests).
fn scanimage() -> Command {
    Command::new(std::env::var_os("LITE_SCANIMAGE").unwrap_or_else(|| "scanimage".into()))
}

/// Whether SANE's program is installed.
pub fn available() -> bool {
    let name = std::env::var_os("LITE_SCANIMAGE").unwrap_or_else(|| "scanimage".into());
    let p = Path::new(&name);
    p.is_absolute() && p.exists() || !p.is_absolute() && std::env::var_os("PATH").is_some_and(|v| std::env::split_paths(&v).any(|d| d.join(p).is_file()))
}

/// Runs it to its end: whether it went well, its output and its errors.
fn finish(mut cmd: Command, limit: Duration, cancel: &AtomicBool) -> Result<(bool, String, String), ScanError> {
    let mut child = cmd.stdin(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|_| ScanError::Missing)?;
    let read = |r: Option<Box<dyn std::io::Read + Send>>| {
        std::thread::spawn(move || {
            let mut s = Vec::new();
            if let Some(mut r) = r {
                let _ = r.read_to_end(&mut s);
            }
            String::from_utf8_lossy(&s).into_owned()
        })
    };
    let out = read(child.stdout.take().map(|r| Box::new(r) as _));
    let err = read(child.stderr.take().map(|r| Box::new(r) as _));
    let end = Instant::now() + limit;
    let status = loop {
        let stop = if cancel.load(Ordering::Relaxed) { Some(ScanError::Cancelled) } else { (Instant::now() >= end).then_some(ScanError::TimedOut) };
        if let Some(e) = stop {
            let _ = child.kill();
            let _ = child.wait();
            return Err(e);
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => std::thread::sleep(Duration::from_millis(60)),
            Err(_) => return Err(ScanError::Failed),
        }
    };
    Ok((status.success(), out.join().unwrap_or_default(), err.join().unwrap_or_default()))
}

fn run(args: &[&str], limit: Duration) -> Result<String, ScanError> {
    let mut cmd = scanimage();
    cmd.args(args).stdout(Stdio::piped());
    let (ok, out, err) = finish(cmd, limit, &AtomicBool::new(false))?;
    if ok { Ok(out) } else { Err(classify(&err)) }
}

/// Scan into `dir`: one `page.png`, or for a batch `page-1.png`,
/// `page-2.png`, … . Returns the files made, in order. `cancel` stops it.
pub fn scan(req: &Request, opts: &ScanOptions, dir: &Path, cancel: &AtomicBool) -> Result<Vec<PathBuf>, ScanError> {
    if !valid_device(&req.device) {
        return Err(ScanError::Invalid);
    }
    let out = if req.batch { dir.join("page-%d.png") } else { dir.join("page.png") };
    let mut cmd = scanimage();
    cmd.args(args(req, opts, &out)).stdout(Stdio::null());
    let (ok, _, err) = finish(cmd, SCAN_TIMEOUT, cancel)?;
    let made = made_files(dir, req.batch);
    if req.batch {
        // A feeder batch ends with "out of documents": fine once a page came.
        if made.is_empty() {
            return Err(if ok { ScanError::NoPaper } else { classify(&err) });
        }
        return Ok(made);
    }
    if !ok || made.is_empty() {
        return Err(classify(&err));
    }
    Ok(made)
}

fn made_files(dir: &Path, batch: bool) -> Vec<PathBuf> {
    if !batch {
        let p = dir.join("page.png");
        return if p.metadata().map(|m| m.len() > 0).unwrap_or(false) { vec![p] } else { vec![] };
    }
    let mut n: Vec<(u32, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let i = name.strip_prefix("page-")?.strip_suffix(".png")?.parse().ok()?;
            (e.metadata().ok()?.len() > 0).then(|| (i, e.path()))
        })
        .collect();
    n.sort_by_key(|(i, _)| *i);
    n.into_iter().map(|(_, p)| p).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_scanners_without_cameras_or_doubles() {
        let out = "test:0\tNoname\tfrontend-tester\tvirtual device\n\
                   v4l:/dev/video0\tNoname\tFaceTime HD Camera\tvirtual device\n\
                   escl:https://192.168.1.20:443\tHP\tHP OfficeJet 8010\tflatbed scanner\n\
                   airscan:e0:HP OfficeJet 8010\tHP\tOfficeJet 8010\teSCL network scanner\n\
                   epson2:net:10.0.0.5\tEpson\tWebcam-free\tUSB video camera\n";
        let l = parse_list(out);
        let devices: Vec<&str> = l.iter().map(|s| s.device.as_str()).collect();
        assert_eq!(devices, ["test:0", "airscan:e0:HP OfficeJet 8010"]);
        assert_eq!(l[0].label(), "frontend-tester");
        assert_eq!(l[1].label(), "HP OfficeJet 8010");
        assert!(!valid_device("v4l:/dev/video0"));
        assert!(!valid_device("--help"));
        let twins = [l[0].clone(), Scanner { device: "test:1".into(), ..l[0].clone() }];
        assert_eq!(distinct_labels(&twins), ["frontend-tester", "frontend-tester 2"]);
    }

    #[test]
    fn reads_options_of_the_test_backend() {
        let out = "All options specific to device `test:0':\n  Scan Mode:\n    --mode Gray|Color [Gray]\n\
            --depth 1|8|16 [8]\n    --hand-scanner[=(yes|no)] [no]\n    --three-pass[=(yes|no)] [inactive]\n\
            --resolution 1..1200dpi (in steps of 1) [50]\n\
            --source Flatbed|Automatic Document Feeder [Flatbed]\n\
            -l 0..200mm (in steps of 1) [0]\n    -t 0..200mm (in steps of 1) [0]\n\
            -x 0..200mm (in steps of 1) [80]\n    -y 0..200mm (in steps of 1) [100]\n";
        let o = parse_options(out);
        assert_eq!(o.modes.iter().map(|c| c.kind).collect::<Vec<_>>(), [ModeKind::Gray, ModeKind::Color]);
        assert_eq!(o.sources[1], Choice { value: "Automatic Document Feeder".into(), kind: SourceKind::Feeder });
        assert_eq!(o.resolutions, COMMON_DPI);
        assert_eq!(o.resolution, 300);
        assert_eq!((o.width_mm, o.height_mm), (200.0, 200.0));
    }

    #[test]
    fn reads_options_of_an_airscan_device() {
        let out = "    --mode Color|Gray [Color]\n    --resolution 75|100|150|200|240|600dpi [300]\n\
            --source Flatbed|ADF|ADF Duplex [Flatbed]\n    -l 0..215.9mm [0]\n    -t 0..297.011mm [0]\n\
            -x 0..215.9mm [215.9]\n    -y 0..297.011mm [297.011]\n";
        let o = parse_options(out);
        assert_eq!(o.resolutions, [75, 100, 150, 200, 240, 600]);
        assert_eq!(o.resolution, 240);
        assert_eq!(o.sources.iter().map(|c| c.kind).collect::<Vec<_>>(), [SourceKind::Flatbed, SourceKind::Feeder, SourceKind::Duplex]);
        assert!((o.height_mm - 297.011).abs() < 1e-9);
    }

    #[test]
    fn area_becomes_millimetres() {
        let opts = ScanOptions { width_mm: 200.0, height_mm: 300.0, ..Default::default() };
        let req = Request { device: "test:0".into(), mode: Some("Color".into()), resolution: 150, area: Some([0.1, 0.5, 0.5, 0.9]), ..Default::default() };
        let a = args(&req, &opts, Path::new("/tmp/x/page.png"));
        let joined = a.join(" ");
        assert!(joined.contains("-l 20.0 -t 150.0 -x 100.0 -y 150.0"), "height clipped to the bed: {joined}");
        assert!(a.contains(&"--output-file=/tmp/x/page.png".to_string()));
        let whole = args(&Request { device: "test:0".into(), ..Default::default() }, &opts, Path::new("/tmp/x/page.png")).join(" ");
        assert!(whole.contains("-l 0.0 -t 0.0 -x 200.0 -y 300.0"), "{whole}");
    }

    #[test]
    fn errors_are_named() {
        assert_eq!(classify("scanimage: sane_start: Document feeder out of documents"), ScanError::NoPaper);
        assert_eq!(classify("scanimage: sane_read: Document feeder jammed"), ScanError::Jammed);
        assert_eq!(classify("scanimage: open of device x failed: Invalid argument"), ScanError::Unreachable);
        assert_eq!(classify("scanimage: sane_start: Device busy"), ScanError::Busy);
    }
}
