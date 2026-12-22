//! The printers of this user: the ones added in Lite (`printers.json`, spoken
//! to directly, no drivers and no administrator) and the queues of CUPS, where
//! it runs.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use shiny_print::{Cups, Error, Job, PrintOptions, Printer, PrinterState};

use crate::admin;
use crate::direct::{self, Caps};
use crate::discover::{self, Found, UriParts};
use crate::doc;
use crate::jobs::{Jobs, Mine};

/// A printer added in Lite.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Added {
    /// Unique, for tools and files: `Office_HP`.
    pub id: String,
    pub uri: String,
    /// The shown name.
    pub name: String,
    #[serde(default)]
    pub location: String,
    /// What it announces itself as: found again when its address changes.
    #[serde(default)]
    pub service: String,
    #[serde(default)]
    pub uuid: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Book {
    #[serde(default)]
    pub printers: Vec<Added>,
    /// The default printer's id, when it is one of these.
    #[serde(default)]
    pub default: Option<String>,
    /// The printer used last.
    #[serde(default)]
    pub last: Option<String>,
    #[serde(skip)]
    path: PathBuf,
}

/// Where a printer comes from.
#[derive(Debug, Clone, PartialEq)]
pub enum From {
    Cups,
    Direct { uri: String, caps: Box<Caps> },
}

/// A printer to choose: `printer.name` is its id.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub from: From,
    pub printer: Printer,
}

impl Device {
    pub fn is_cups(&self) -> bool {
        self.from == From::Cups
    }

    pub fn id(&self) -> &str {
        &self.printer.name
    }

    pub fn label(&self) -> &str {
        if self.printer.info.trim().is_empty() { &self.printer.name } else { &self.printer.info }
    }

    pub fn web(&self) -> Option<&str> {
        match &self.from {
            From::Direct { caps, .. } => caps.web.as_deref(),
            From::Cups => None,
        }
    }
}

/// The local CUPS. `LITE_CUPS_SOCKET` names another socket (or none that
/// exists, in tests).
pub fn cups() -> Cups {
    let user = std::env::var("USER").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| "lite".into());
    match std::env::var_os("LITE_CUPS_SOCKET") {
        Some(s) => Cups::with_socket(s.into(), &user),
        None => Cups::new(&user),
    }
}

impl Book {
    pub fn load(path: &Path) -> Book {
        let mut b: Book = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        b.path = path.to_path_buf();
        b
    }

    pub fn save(&self) -> std::io::Result<()> {
        if let Some(d) = self.path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).unwrap_or_default())?;
        std::fs::rename(tmp, &self.path)
    }

    /// Adds a printer that was found, once it answers as one. Returns its id.
    pub fn add(&mut self, f: &Found, taken: &[String]) -> Result<String, Error> {
        admin::check_uri(&f.uri).map_err(|e| Error::Invalid(e.message()))?;
        let (p, caps) = direct::attributes(&f.uri)?;
        let name = [&f.name, &p.info, &p.make_model].into_iter().find(|n| !n.trim().is_empty()).cloned().unwrap_or_else(|| "Printer".into());
        let name = admin::clean_text(&name).unwrap_or_else(|_| "Printer".into());
        let mut used: Vec<String> = self.printers.iter().map(|p| p.id.clone()).collect();
        used.extend_from_slice(taken);
        let id = admin::queue_name(&name, &used);
        let location = if f.location.is_empty() { p.location } else { f.location.clone() };
        self.printers.push(Added { id: id.clone(), uri: f.uri.clone(), name, location, service: f.name.clone(), uuid: if f.uuid.is_empty() { caps.uuid } else { f.uuid.clone() } });
        self.save().map_err(|e| Error::Failed(e.to_string()))?;
        Ok(id)
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let n = self.printers.len();
        self.printers.retain(|p| p.id != id);
        if self.default.as_deref() == Some(id) {
            self.default = None;
        }
        n != self.printers.len() && self.save().is_ok()
    }

    /// Renames a printer or says where it is.
    pub fn details(&mut self, id: &str, name: &str, location: &str) -> Result<(), Error> {
        let clean = |s: &str| admin::clean_text(s).map_err(|e| Error::Invalid(e.message()));
        let (name, location) = (clean(name)?, clean(location)?);
        let p = self.printers.iter_mut().find(|p| p.id == id).ok_or(Error::NotFound)?;
        if name.is_empty() {
            return Err(Error::Invalid("a printer needs a name".into()));
        }
        (p.name, p.location) = (name, location);
        self.save().map_err(|e| Error::Failed(e.to_string()))
    }

    /// What nearby printers are not here yet.
    pub fn not_added(&self, found: Vec<Found>, cups: &[Device]) -> Vec<Found> {
        let mut uris: Vec<String> = self.printers.iter().map(|p| p.uri.clone()).collect();
        uris.extend(cups.iter().filter(|d| d.is_cups()).filter_map(|d| d.printer.device_uri.clone()));
        let known = |f: &Found| !f.uuid.is_empty() && self.printers.iter().any(|p| p.uuid == f.uuid);
        discover::not_added(found, &uris).into_iter().filter(|f| !known(f)).collect()
    }

    /// Takes the new address of printers that moved; true when one did.
    pub fn follow(&mut self, found: &[Found]) -> bool {
        let mut moved = false;
        for p in &mut self.printers {
            let same = |f: &&Found| if p.uuid.is_empty() || f.uuid.is_empty() { !p.service.is_empty() && f.name == p.service } else { f.uuid == p.uuid };
            if let Some(f) = found.iter().find(same).filter(|f| UriParts::parse(&f.uri) != UriParts::parse(&p.uri)) {
                p.uri = f.uri.clone();
                moved = true;
            }
        }
        if moved {
            let _ = self.save();
        }
        moved
    }

    /// Every printer with its state, the default first. Each printer is asked
    /// at the same time; one that does not answer shows as offline.
    pub fn list(&self) -> Vec<Device> {
        let asks: Vec<_> = self
            .printers
            .iter()
            .cloned()
            .map(|a| {
                std::thread::spawn(move || {
                    let (printer, caps) = direct::attributes(&a.uri).unwrap_or_else(|_| (offline(&a), Caps::default()));
                    let printer = Printer { name: a.id.clone(), info: a.name.clone(), location: if a.location.is_empty() { printer.location.clone() } else { a.location.clone() }, ..printer };
                    Device { from: From::Direct { uri: a.uri, caps: Box::new(caps) }, printer }
                })
            })
            .collect();
        let mut out: Vec<Device> = asks.into_iter().filter_map(|t| t.join().ok()).collect();
        let queues = cups().printers().unwrap_or_default();
        // CUPS' default counts when none was chosen here.
        let own = self.default.is_some();
        out.extend(queues.into_iter().filter(|q| !self.printers.iter().any(|p| p.id == q.name)).map(|printer| Device { from: From::Cups, printer }));
        for d in &mut out {
            d.printer.is_default = if own { self.default.as_deref() == Some(d.printer.name.as_str()) } else { d.printer.is_default };
        }
        if !out.iter().any(|d| d.printer.is_default) {
            if let Some(d) = out.first_mut() {
                d.printer.is_default = true;
            }
        }
        out.sort_by_key(|d| (!d.printer.is_default, d.label().to_lowercase()));
        out
    }
}

fn offline(a: &Added) -> Printer {
    Printer {
        name: a.id.clone(),
        info: a.name.clone(),
        location: a.location.clone(),
        make_model: String::new(),
        state: PrinterState::Idle,
        reasons: vec!["offline".into()],
        accepting: true,
        is_default: false,
        device_uri: Some(a.uri.clone()),
        color: false,
        duplex: false,
        media: Vec::new(),
        media_default: None,
        markers: Vec::new(),
    }
}

/// The printer a name means: an id or a shown name, whole or a part of it;
/// empty is the default one.
pub fn pick<'a>(list: &'a [Device], want: &str) -> Option<&'a Device> {
    let w = want.trim().to_lowercase();
    if w.is_empty() {
        return list.iter().find(|d| d.printer.is_default).or_else(|| list.first());
    }
    let is = |d: &&Device| d.id().to_lowercase() == w || d.label().to_lowercase() == w;
    list.iter().find(is).or_else(|| list.iter().find(|d| d.label().to_lowercase().contains(&w) || d.id().to_lowercase().contains(&w)))
}

/// Prints a PDF on `d`; the job's number. `step` is told each page made for a
/// printer that takes no PDF, and stops it by answering false.
pub fn print(d: &Device, pdf: Arc<Vec<u8>>, o: &PrintOptions, jobs: &mut Jobs, step: &mut dyn FnMut(usize, usize) -> bool) -> Result<i32, Error> {
    match &d.from {
        From::Cups => cups().print_bytes(&d.printer.name, &pdf, "application/pdf", o),
        From::Direct { uri, caps } => {
            let mut o = o.clone();
            o.media = o.media.or_else(|| d.printer.media_default.clone());
            // Said only when the printer offers the choice.
            o.sides = o.sides.filter(|_| d.printer.duplex);
            o.color = o.color.filter(|_| d.printer.color);
            let ready = doc::prepare(pdf, caps, &o, step)?;
            let id = direct::print(uri, ready.format, ready.data, &o, ready.ranges)?;
            jobs.add(Mine::new(d.id(), uri, id, &o.title));
            Ok(id)
        }
    }
}

/// The queue: CUPS' jobs and the ones printed directly, newest first.
pub fn queue(book: &Book, jobs: &mut Jobs, finished: bool) -> Vec<Job> {
    jobs.refresh();
    let mut out: Vec<Job> = jobs.list().iter().map(Mine::job).filter(|j| j.state.is_final() == finished).collect();
    let c = cups();
    out.extend(c.jobs(finished).unwrap_or_default());
    let _ = book;
    out.sort_by_key(|j| std::cmp::Reverse((j.created.unwrap_or(0), j.id)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(id: &str, label: &str, default: bool) -> Device {
        let a = Added { id: id.into(), name: label.into(), ..Added::default() };
        Device { from: From::Cups, printer: Printer { is_default: default, ..offline(&a) } }
    }

    #[test]
    fn a_name_picks_a_printer() {
        let l = [dev("Office_HP", "Office HP", false), dev("Hall", "Hall printer", true)];
        assert_eq!(pick(&l, "").unwrap().id(), "Hall");
        assert_eq!(pick(&l, "office hp").unwrap().id(), "Office_HP");
        assert_eq!(pick(&l, "hall").unwrap().id(), "Hall");
        assert_eq!(pick(&l, "OFFICE").unwrap().id(), "Office_HP");
        assert!(pick(&l, "garage").is_none() && pick(&[], "").is_none());
    }

    #[test]
    fn a_printer_is_followed_to_its_new_address() {
        let path = std::env::temp_dir().join(format!("lite-book-{}.json", std::process::id()));
        let mut b = Book::load(&path);
        b.printers.push(Added { id: "A".into(), uri: "ipp://10.0.0.5:631/ipp/print".into(), name: "A".into(), service: "Office".into(), uuid: "u1".into(), ..Added::default() });
        let f = |uri: &str, uuid: &str| Found { uri: uri.into(), name: "Office".into(), make_model: String::new(), location: String::new(), host: String::new(), uuid: uuid.into(), usb: false };
        assert!(!b.follow(&[f("ipp://10.0.0.5/ipp/print", "u1")]));
        assert!(!b.follow(&[f("ipp://10.0.0.8/ipp/print", "u2")]), "another printer of the same name");
        assert!(b.follow(&[f("ipp://10.0.0.7/ipp/print", "u1")]));
        assert_eq!(Book::load(&path).printers[0].uri, "ipp://10.0.0.7/ipp/print");
        assert!(b.not_added(vec![f("ipp://10.0.0.9/ipp/print", "u1")], &[]).is_empty());
        assert_eq!(b.not_added(vec![f("ipp://10.0.0.9/ipp/print", "u3")], &[]).len(), 1);
        let _ = std::fs::remove_file(path);
    }
}
