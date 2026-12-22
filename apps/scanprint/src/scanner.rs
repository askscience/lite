//! The Scan section's state: the scanner and its settings, the preview with
//! the part to scan, and the pages kept until saved.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use lite_scanprint_core::pages::{self, Format, Page, Pages};
use lite_scanprint_core::sane::{ModeKind, ScanError, SourceKind};
use lite_scanprint_core::scan::{self, Ask, Ready, Scanner};
use lite_ui::app::Cx;
use lite_ui::pagestrip::PageStrip;
use lite_ui::tiny_skia::{IntSize, Pixmap};
use lite_ui::{i18n, R};
use serde_json::{json, Value};

use crate::{dir, home, t, Done, Hit, ScanPrint};

/// The preview and the thumbnails, decoded.
#[derive(Default)]
pub struct Pictures {
    pub preview: Option<Pixmap>,
    pub pages: Vec<(Page, Option<Pixmap>)>,
}

pub struct ScanView {
    pub looked: bool,
    pub looking: bool,
    pub list: Vec<Scanner>,
    /// The scanner in use and what it offers (`None` while asked).
    pub device: Option<String>,
    pub ready: Option<Ready>,
    pub error: Option<ScanError>,
    pub source: SourceKind,
    pub mode: ModeKind,
    pub dpi: u32,
    pub format: Format,
    /// `true` while a preview runs, `false` a scan.
    pub busy: Option<bool>,
    pub saving: bool,
    pub stop: Arc<AtomicBool>,
    pub pictures: Pictures,
    /// The part to scan, as fractions of the glass; `None`: all of it.
    pub area: Option<[f32; 4]>,
    pub hold: Hold,
    /// The glass on screen.
    pub glass: R,
    pub strip: PageStrip,
    /// The last files saved.
    pub saved: Vec<PathBuf>,
}

/// What the pointer does with the frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hold {
    None,
    /// Drawing or resizing it: the corner that stays.
    Corner(f32, f32),
    /// Moving it: where it was taken, inside it.
    Move(f32, f32),
}

pub const SOURCES: [(SourceKind, &str); 3] = [(SourceKind::Flatbed, "scan.source.flatbed"), (SourceKind::Feeder, "scan.source.feeder"), (SourceKind::Duplex, "scan.source.duplex")];
pub const MODES: [(ModeKind, &str); 3] = [(ModeKind::Color, "scan.mode.color"), (ModeKind::Gray, "scan.mode.gray"), (ModeKind::Lineart, "scan.mode.lineart")];
pub const FORMATS: [(Format, &str, &str); 3] = [(Format::Pdf, "PDF", "pdf"), (Format::Jpeg, "JPEG", "jpeg"), (Format::Png, "PNG", "png")];

impl ScanView {
    pub fn load() -> ScanView {
        let v: Value = std::fs::read(dir().join("scan.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null);
        ScanView {
            looked: false,
            looking: false,
            list: Vec::new(),
            device: v["device"].as_str().map(String::from),
            ready: None,
            error: None,
            source: SOURCES.iter().find(|s| v["source"] == json!(s.0)).map_or(SourceKind::Flatbed, |s| s.0),
            mode: MODES.iter().find(|s| v["mode"] == json!(s.0)).map_or(ModeKind::Color, |s| s.0),
            dpi: v["dpi"].as_u64().unwrap_or(300) as u32,
            format: FORMATS.iter().find(|s| v["format"] == s.2).map_or(Format::Pdf, |s| s.0),
            busy: None,
            saving: false,
            stop: Arc::default(),
            pictures: Pictures::default(),
            area: None,
            hold: Hold::None,
            glass: (0.0, 0.0, 0.0, 0.0),
            strip: PageStrip::new(76.0),
            saved: Vec::new(),
        }
    }

    pub fn save(&self) {
        let f = FORMATS.iter().find(|f| f.0 == self.format).map(|f| f.2);
        let v = json!({ "device": self.device, "source": self.source, "mode": self.mode, "dpi": self.dpi, "format": f });
        let _ = std::fs::create_dir_all(dir());
        let _ = lite_core::paths::write_atomic(&dir().join("scan.json"), v.to_string().as_bytes());
    }

    pub fn name(&self) -> Option<&str> {
        let d = self.device.as_deref()?;
        self.list.iter().find(|s| s.device == d).map(|s| s.name.as_str())
    }

    /// The glass's shape: width over height.
    pub fn ratio(&self) -> f32 {
        match (&self.ready, &self.pictures.preview) {
            (_, Some(p)) => p.width() as f32 / p.height().max(1) as f32,
            (Some(r), _) if r.options.height_mm > 0.0 => (r.options.width_mm / r.options.height_mm) as f32,
            _ => 210.0 / 297.0,
        }
    }

    /// A frame while the pointer moves, `x` and `y` fractions of the glass.
    pub fn drag(&mut self, x: f32, y: f32) {
        let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
        match self.hold {
            Hold::Corner(a, b) => self.area = Some([a.min(x), b.min(y), (x - a).abs(), (y - b).abs()]),
            Hold::Move(dx, dy) => {
                if let Some([ax, ay, w, h]) = &mut self.area {
                    (*ax, *ay) = ((x - dx).clamp(0.0, 1.0 - *w), (y - dy).clamp(0.0, 1.0 - *h));
                }
            }
            Hold::None => {}
        }
    }

    /// A press on the glass: near a corner resizes, inside moves, else a new
    /// frame.
    pub fn grab(&mut self, x: f32, y: f32) {
        let near = |a: f32, b: f32| ((a - x) * self.glass.2).hypot((b - y) * self.glass.3) < 14.0;
        self.hold = match self.area {
            Some([ax, ay, w, h]) => {
                let corners = [(ax, ay), (ax + w, ay), (ax, ay + h), (ax + w, ay + h)];
                match corners.iter().position(|c| near(c.0, c.1)) {
                    // The opposite corner stays.
                    Some(i) => Hold::Corner(corners[3 - i].0, corners[3 - i].1),
                    None if x > ax && x < ax + w && y > ay && y < ay + h => Hold::Move(x - ax, y - ay),
                    None => Hold::Corner(x, y),
                }
            }
            None => Hold::Corner(x, y),
        };
    }

    /// The pointer let go: a frame too small to mean anything is none.
    pub fn drop_hold(&mut self) {
        self.hold = Hold::None;
        if self.area.is_some_and(|a| a[2] * self.glass.2 < 12.0 || a[3] * self.glass.3 < 12.0) {
            self.area = None;
        }
    }
}

/// What a scan error is called.
pub fn error_text(e: ScanError) -> &'static str {
    t(match e {
        ScanError::Missing => "scan.error.missing",
        ScanError::NoScanner => "scan.none",
        ScanError::Invalid => "scan.error.invalid",
        ScanError::Busy => "scan.error.busy",
        ScanError::NoPaper => "scan.error.noPaper",
        ScanError::Jammed => "scan.error.jammed",
        ScanError::CoverOpen => "scan.error.coverOpen",
        ScanError::Unreachable => "scan.error.unreachable",
        ScanError::TimedOut => "scan.error.timedOut",
        ScanError::Cancelled | ScanError::Failed => "scan.error.failed",
    })
}

fn open_pages() -> Option<Pages> {
    Pages::open(pages::cache_dir(&home(), "window")).ok()
}

/// A picture file as a pixmap at most `max` pixels on its longer side.
fn decode(path: &std::path::Path, max: u32) -> Option<Pixmap> {
    let bytes = std::fs::read(path).ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let img = if img.width().max(img.height()) > max { img.thumbnail(max, max) } else { img };
    let rgba = img.to_rgba8();
    Pixmap::from_vec(rgba.to_vec(), IntSize::from_wh(rgba.width(), rgba.height())?)
}

fn pictures(p: &Pages) -> Pictures {
    Pictures {
        preview: p.preview_file().and_then(|f| decode(&f, 1600)),
        pages: p.list().iter().map(|pg| (pg.clone(), decode(&p.thumb(pg), 360))).collect(),
    }
}

impl ScanPrint {
    /// Reads the kept preview and pages, off the UI thread.
    pub fn scan_pictures(&self) {
        self.spawn(|done| {
            if let Some(p) = open_pages() {
                done(Done::Pictures(pictures(&p)));
            }
        });
    }

    pub fn look_for_scanners(&mut self) {
        (self.scan.looked, self.scan.looking, self.scan.error) = (true, true, None);
        self.spawn(|done| done(Done::Scanners(scan::list())));
    }

    pub fn scanners_found(&mut self, r: Result<Vec<Scanner>, ScanError>) {
        self.scan.looking = false;
        match r {
            Ok(l) => self.scan.list = l,
            Err(e) => self.scan.error = Some(e),
        }
        let known = self.scan.device.as_ref().is_some_and(|d| self.scan.list.iter().any(|s| s.device == *d));
        let pick = if known { self.scan.device.clone() } else { self.scan.list.first().map(|s| s.device.clone()) };
        if let Some(d) = pick {
            self.use_scanner(d);
        }
    }

    pub fn use_scanner(&mut self, device: String) {
        self.scan.ready = None;
        self.scan.error = None;
        self.scan.device = Some(device.clone());
        self.scan.save();
        self.spawn(move |done| {
            let r = scan::open(&device);
            done(Done::Opened(device, r));
        });
    }

    pub fn scanner_opened(&mut self, device: String, r: Result<Ready, ScanError>) {
        if self.scan.device.as_deref() != Some(device.as_str()) {
            return;
        }
        match r {
            Ok(r) => {
                // What it does not have falls back to what it has.
                let o = &r.options;
                if !o.sources.iter().any(|s| s.kind == self.scan.source) {
                    self.scan.source = o.sources.first().map_or(SourceKind::Flatbed, |s| s.kind);
                }
                if !o.modes.iter().any(|s| s.kind == self.scan.mode) {
                    self.scan.mode = o.modes.first().map_or(ModeKind::Color, |s| s.kind);
                }
                if !o.resolutions.contains(&self.scan.dpi) {
                    self.scan.dpi = o.resolution;
                }
                self.scan.ready = Some(r);
            }
            Err(e) => self.scan.error = Some(e),
        }
    }

    /// Preview or Scan was pressed.
    pub fn start_scan(&mut self, preview: bool) {
        let (Some(r), None) = (self.scan.ready.clone(), self.scan.busy) else { return };
        self.scan.busy = Some(preview);
        self.scan.error = None;
        self.scan.saved.clear();
        self.scan.stop = Arc::default();
        let stop = self.scan.stop.clone();
        let ask = Ask {
            source: Some(self.scan.source),
            mode: Some(self.scan.mode),
            resolution: self.scan.dpi,
            area: self.scan.area.filter(|_| self.scan.source == SourceKind::Flatbed).map(|a| a.map(f64::from)),
        };
        if preview {
            self.scan.area = None;
        }
        self.spawn(move |done| {
            let Some(mut p) = open_pages() else { return done(Done::Scanned(Err(ScanError::Failed))) };
            let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
            let r = if preview { r.preview(&mut p, stamp, &stop) } else { r.page(&mut p, &ask, &stop).map(|_| ()) };
            done(Done::Pictures(pictures(&p)));
            done(Done::Scanned(r.map(|()| preview)));
        });
    }

    /// The assistant's scan, after the yes: in its own folder, saved at once.
    pub fn assistant_scan(&mut self, v: &Value) {
        let device = v["device"].as_str().unwrap_or("").to_string();
        let kind = |k: &str| v[k].as_str().unwrap_or("").to_string();
        let ask = Ask {
            source: SOURCES.iter().find(|s| json!(s.0) == json!(kind("source"))).map(|s| s.0),
            mode: MODES.iter().find(|s| json!(s.0) == json!(kind("mode"))).map(|s| s.0),
            resolution: v["resolution"].as_u64().unwrap_or(300).min(1200) as u32,
            area: None,
        };
        let format = FORMATS.iter().find(|f| f.2 == kind("format")).map_or(Format::Pdf, |f| f.0);
        let base = scan::base_name(v["name"].as_str(), &stamp());
        self.scan.busy = Some(false);
        self.scan.stop = Arc::default();
        let stop = self.scan.stop.clone();
        self.spawn(move |done| {
            let r = scan::open(&device).and_then(|r| scan::scan_and_save(&r, &ask, &home(), format, &base, &stop));
            match r {
                Ok(files) => {
                    done(Done::Scanned(Ok(true)));
                    done(Done::Saved(Ok(files)));
                }
                Err(e) => done(Done::Scanned(Err(e))),
            }
        });
    }

    pub fn scan_ended(&mut self, cx: &mut Cx<Self>, r: Result<bool, ScanError>) {
        self.scan.busy = None;
        match r {
            Ok(_) | Err(ScanError::Cancelled) => {}
            Err(e) => {
                self.scan.error = Some(e);
                self.say(cx, error_text(e), true);
            }
        }
    }

    /// Writes the pages into Documents/Scans.
    pub fn save_pages(&mut self) {
        if self.scan.pictures.pages.is_empty() || self.scan.saving {
            return;
        }
        self.scan.saving = true;
        let format = self.scan.format;
        self.spawn(move |done| {
            let r = open_pages().ok_or_else(|| "no pages".to_string()).and_then(|mut p| {
                let files = p.save(&pages::scans_dir(&home()), &scan::base_name(None, &stamp()), format)?;
                p.clear();
                done(Done::Pictures(pictures(&p)));
                Ok(files)
            });
            done(Done::Saved(r));
        });
    }

    pub fn scan_saved(&mut self, cx: &mut Cx<Self>, r: Result<Vec<PathBuf>, String>) {
        self.scan.saving = false;
        match r {
            Ok(files) => {
                let folder = files.first().and_then(|f| f.parent()).map(|f| f.strip_prefix(home()).unwrap_or(f).display().to_string()).unwrap_or_default();
                self.say(cx, &i18n::tf("plugin.scanprint.scan.savedToast", &[("folder", &folder)]), false);
                self.scan.saved = files;
            }
            Err(e) => {
                eprintln!("{}: {e}", crate::APP);
                self.say(cx, t("scan.saveFailed"), true);
            }
        }
    }

    /// Changes the kept pages: order, one less, none.
    fn change_pages(&mut self, f: impl FnOnce(&mut Pages) + Send + 'static) {
        self.spawn(move |done| {
            if let Some(mut p) = open_pages() {
                f(&mut p);
                done(Done::Pictures(pictures(&p)));
            }
        });
    }

    pub fn clear_pages(&mut self) {
        self.scan.strip.active = 0;
        self.change_pages(Pages::clear);
    }

    pub fn move_page(&mut self, from: usize, to: usize) {
        let Some((p, _)) = self.scan.pictures.pages.get(from) else { return };
        let name = p.name.clone();
        self.scan.strip.active = to;
        self.change_pages(move |p| {
            p.move_to(&name, to);
        });
    }

    pub fn page_step(&mut self, h: Hit) {
        let (i, n) = (self.scan.strip.active, self.scan.pictures.pages.len());
        match h {
            Hit::PageBack if i > 0 => self.move_page(i, i - 1),
            Hit::PageForward if i + 1 < n => self.move_page(i, i + 1),
            Hit::PageDelete => {
                let Some((p, _)) = self.scan.pictures.pages.get(i) else { return };
                let name = p.name.clone();
                self.scan.strip.active = i.min(n.saturating_sub(2));
                self.change_pages(move |p| {
                    p.remove(&name);
                });
            }
            _ => {}
        }
    }

    pub fn stop_scan(&mut self) {
        self.scan.stop.store(true, Ordering::Relaxed);
    }
}

fn stamp() -> String {
    chrono::Local::now().format("%Y-%m-%d %H-%M-%S").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_is_drawn_resized_and_moved() {
        let mut s = ScanView::load();
        s.glass = (0.0, 0.0, 400.0, 600.0);
        s.grab(0.2, 0.2);
        s.drag(0.6, 0.5);
        s.drop_hold();
        let near = |a: Option<[f32; 4]>, b: [f32; 4]| a.is_some_and(|a| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-4));
        assert!(near(s.area, [0.2, 0.2, 0.4, 0.3]));
        // Its far corner stays when the near one is dragged past it.
        s.grab(0.2, 0.2);
        s.drag(0.8, 0.9);
        s.drop_hold();
        assert!(near(s.area, [0.6, 0.5, 0.2, 0.4]));
        // Moved, it stops at the edge of the glass.
        s.grab(0.7, 0.7);
        s.drag(2.0, 0.6);
        s.drop_hold();
        assert!(near(s.area, [0.8, 0.4, 0.2, 0.4]));
        // A click is no frame.
        s.grab(0.1, 0.1);
        s.drop_hold();
        s.grab(0.1, 0.1);
        s.drag(0.105, 0.105);
        s.drop_hold();
        assert_eq!(s.area, None);
    }
}
