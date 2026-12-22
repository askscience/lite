//! One scanner whatever it speaks: eSCL first (no driver, the same on every
//! distribution), and what only SANE knows where `scanimage` is installed.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::discover;
use crate::escl;
use crate::pages::{Format, Page, Pages};
use crate::sane::{self, ModeKind, Request, ScanError, ScanOptions, SourceKind};

#[derive(Debug, Clone, PartialEq)]
pub struct Scanner {
    /// An eSCL address or SANE's device name.
    pub device: String,
    pub name: String,
    pub usb: bool,
}

pub fn is_escl(device: &str) -> bool {
    escl::valid(device)
}

/// Every scanner found. Takes a few seconds: network ones have to answer.
pub fn list() -> Result<Vec<Scanner>, ScanError> {
    // SANE looks at the same time: its own search takes as long.
    let sane = std::thread::spawn(|| if sane::available() { sane::list().unwrap_or_default() } else { Vec::new() });
    let mut out: Vec<Scanner> = discover::find_scanners().into_iter().map(|f| Scanner { device: f.url, name: f.name, usb: f.usb }).collect();
    let old = sane.join().unwrap_or_default();
    let labels = sane::distinct_labels(&old);
    for (s, name) in old.into_iter().zip(labels) {
        // The same machine through SANE's own eSCL code: once is enough.
        let twice = ["airscan", "escl"].contains(&s.device.split(':').next().unwrap_or("")) && out.iter().any(|o| similar(&o.name, &name));
        if !twice {
            out.push(Scanner { device: s.device, name, usb: s.kind.contains("USB") });
        }
    }
    Ok(out)
}

fn similar(a: &str, b: &str) -> bool {
    let (a, b) = (a.to_lowercase(), b.to_lowercase());
    a.contains(&b) || b.contains(&a)
}

/// What a scanner offers, and what is needed to ask it.
#[derive(Debug, Clone, PartialEq)]
pub struct Ready {
    pub device: String,
    pub options: ScanOptions,
    escl: Option<escl::Caps>,
}

pub fn open(device: &str) -> Result<Ready, ScanError> {
    if is_escl(device) {
        let c = escl::capabilities(device)?;
        return Ok(Ready { device: device.into(), options: c.options.clone(), escl: Some(c) });
    }
    Ok(Ready { device: device.into(), options: sane::options(device)?, escl: None })
}

/// What to scan.
#[derive(Debug, Clone, Default)]
pub struct Ask {
    pub source: Option<SourceKind>,
    pub mode: Option<ModeKind>,
    pub resolution: u32,
    /// The part of the glass, as fractions of it.
    pub area: Option<[f64; 4]>,
}

impl Ready {
    fn source(&self, want: Option<SourceKind>) -> Option<&sane::Choice<SourceKind>> {
        let s = &self.options.sources;
        want.and_then(|w| s.iter().find(|c| c.kind == w)).or_else(|| s.first())
    }

    /// The nearest thing the scanner has to what was asked.
    fn request(&self, a: &Ask) -> (Request, SourceKind, ModeKind) {
        let o = &self.options;
        let source = self.source(a.source);
        let mode = a.mode.and_then(|w| o.modes.iter().find(|c| c.kind == w)).or_else(|| o.modes.first());
        let want = if a.resolution > 0 { a.resolution } else { o.resolution };
        let resolution = o.resolutions.iter().copied().min_by_key(|d| d.abs_diff(want)).unwrap_or(want);
        let kind = source.map_or(SourceKind::Flatbed, |s| s.kind);
        let r = Request { device: self.device.clone(), source: source.map(|s| s.value.clone()), mode: mode.map(|m| m.value.clone()), resolution, area: a.area, batch: kind != SourceKind::Flatbed };
        (r, kind, mode.map_or(ModeKind::Color, |m| m.kind))
    }

    /// Scans into `dir`; the files and the resolution they have.
    fn scan(&self, a: &Ask, dir: &Path, cancel: &AtomicBool) -> Result<(Vec<PathBuf>, u32, ModeKind), ScanError> {
        let (req, source, mode) = self.request(a);
        let files = match &self.escl {
            Some(c) => escl::scan(&self.device, &req, c, source, mode, dir, cancel)?,
            None => sane::scan(&req, &self.options, dir, cancel)?,
        };
        Ok((files, req.resolution, mode))
    }

    /// The whole glass, quickly, kept as the preview.
    pub fn preview(&self, pages: &mut Pages, stamp: u64, cancel: &AtomicBool) -> Result<(), ScanError> {
        let dpi = self.options.resolutions.iter().copied().find(|d| *d >= 75).unwrap_or(75);
        let dir = pages.work_dir().map_err(|_| ScanError::Failed)?;
        let (files, ..) = self.scan(&Ask { source: Some(SourceKind::Flatbed), mode: Some(ModeKind::Color), resolution: dpi, area: None }, &dir, cancel)?;
        let f = files.first().ok_or(ScanError::Failed)?;
        pages.set_preview(f, &self.device, stamp).map_err(|_| ScanError::Failed)
    }

    /// Scans and adds the pages.
    pub fn page(&self, pages: &mut Pages, a: &Ask, cancel: &AtomicBool) -> Result<Vec<Page>, ScanError> {
        let dir = pages.work_dir().map_err(|_| ScanError::Failed)?;
        let (files, dpi, mode) = self.scan(a, &dir, cancel)?;
        pages.add(&files, dpi, mode).map_err(|_| ScanError::Failed)
    }
}

/// `Scan 2026-12-21 10-30-00`, or the name asked for.
pub fn base_name(name: Option<&str>, stamp: &str) -> String {
    name.and_then(crate::pages::clean_base).unwrap_or_else(|| format!("Scan {stamp}"))
}

/// Scans and saves at once, in a folder of its own: the assistant's way, after
/// the user said yes.
pub fn scan_and_save(r: &Ready, a: &Ask, home: &Path, format: Format, base: &str, cancel: &AtomicBool) -> Result<Vec<PathBuf>, ScanError> {
    let mut pages = Pages::open(crate::pages::cache_dir(home, "assistant")).map_err(|_| ScanError::Failed)?;
    pages.clear();
    r.page(&mut pages, a, cancel)?;
    let made = pages.save(&crate::pages::scans_dir(home), base, format).map_err(|_| ScanError::Failed);
    pages.clear();
    made
}
