//! An open presentation: slides, theme and pictures, undo, and its file.
//!
//! A deck written here comes back as it was: .odp and .pptx carry the layout and
//! every object by name. One made by another program is read with its design
//! ([`crate::foreign`]) and saved by changing in its file only what was changed.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use lite_compat::odp::Slide;
use lite_compat::odp_spec as spec;
use lite_impress_core::model::{self, DeckSlide, Element};
use lite_impress_core::package::{self, Picture};
use lite_impress_core::{odpx, pptx};
use lite_office::files;
use lite_office::crypt::{self, Lock};
use lite_office::keep::{self, Lost};
use lite_office::{repair, strict};
use lite_office::xml::{escape, unescape, Xml};
use lite_ui::text::Text;
use serde_json::{json, Value};

use crate::{foreign, stage};
pub use lite_impress::deck::{field, Format, Pictures, State};

/// Where an .odp keeps what the format has no simple place for: the theme, how lists
/// build, exact transitions, text a layout does not show. It holds for the content it
/// was written with ([`print_of`]): after an edit in another program only the theme does.
const DECK_PART: &str = "lite/deck.json";
/// The same in a .pptx.
const DECK_XML: &str = "customXml/item1.xml";
const PPTX_RELS: &str = "ppt/_rels/presentation.xml.rels";
const UNDO_MAX: usize = 150;
/// Longest side a picture is kept at.
const PICTURE_SIDE: u32 = 1920;

/// The name and the color of a step.
pub type Name = (String, u32);

pub struct Doc {
    pub st: State,
    pub pictures: Arc<Pictures>,
    pub path: Option<PathBuf>,
    pub format: Format,
    pub title: String,
    file: Option<Arc<Vec<u8>>>,
    origin: Option<Arc<Origin>>,
    /// The password the file is closed with.
    pub lock: Option<Lock>,
    /// Saving without what does not fit was agreed to.
    pub accepted: bool,
    pub mtime: Option<SystemTime>,
    undo: Vec<(State, u64, usize, Name)>,
    /// Every step gets a name: they are the points of a board ([`crate::face`]).
    pub named: bool,
    redo: Vec<(State, u64, usize, Name)>,
    /// What the last step was, so typing in one place is one step.
    last: Option<String>,
    rev: u64,
    next_rev: u64,
    saved_rev: u64,
}

/// The deck of another program as it was opened. Every save puts the changes since then
/// into its file.
pub struct Origin {
    format: Format,
    file: Arc<Vec<u8>>,
    base: State,
}

pub struct Loaded {
    pub st: State,
    pub pictures: Pictures,
    pub format: Format,
    pub file: Arc<Vec<u8>>,
    pub origin: Option<Arc<Origin>>,
    pub lock: Option<Lock>,
    /// The file could only be read in part ([`lite_office::repair`]).
    pub damaged: bool,
}

/// A deck as it goes to the disk, and what of it did not get there.
pub struct Written {
    /// The package, before it is closed with a password.
    pub bytes: Vec<u8>,
    pub lost: Vec<Lost>,
}

/// What [`load`] says of a file that needs a password.
pub const LOCKED: &str = "the document is protected with a password";

/// Opens a protected file with `password`.
pub fn unlock(bytes: &[u8], password: &str) -> Result<Loaded, crypt::Closed> {
    unlocked(crypt::open(bytes, password)?)
}

pub fn unlock_again(bytes: &[u8], lock: &Lock) -> Result<Loaded, crypt::Closed> {
    unlocked(lock.open(bytes)?)
}

fn unlocked((package, lock): (Vec<u8>, Lock)) -> Result<Loaded, crypt::Closed> {
    let mut l = load(package).map_err(|_| crypt::Closed::Broken)?;
    l.lock = Some(lock);
    Ok(l)
}

/// Reads a file; of a damaged package what is left of it.
pub fn load(bytes: Vec<u8>) -> Result<Loaded, String> {
    if crypt::protected(&bytes).is_some() {
        let known = crypt::open_known(&bytes).ok_or(LOCKED)?;
        return unlocked(known).map_err(|e| e.to_string());
    }
    let bytes = Arc::new(strict::loosened(bytes));
    load_whole(bytes.clone()).or_else(|e| {
        let r = keep::is_package(&bytes).then(|| repair::package(&bytes)).flatten().ok_or_else(|| e.clone())?;
        let mut l = load_whole(Arc::new(r.file)).map_err(|_| e)?;
        l.damaged = true;
        Ok(l)
    })
}

/// The theme whose colors a file uses most.
fn theme_in(parts: &std::collections::BTreeMap<String, Vec<u8>>) -> String {
    let mut text = String::new();
    for (n, d) in parts {
        if n == "content.xml" || n == "styles.xml" || (n.starts_with("ppt/slides/slide") && n.ends_with(".xml")) {
            text.push_str(&String::from_utf8_lossy(d).to_ascii_lowercase());
        }
    }
    let uses = |t: &str| {
        let p = spec::palette(t);
        [&p.accent, &p.dark_a, &p.dark_b].iter().map(|c| text.matches(c.trim_start_matches('#')).count()).sum::<usize>()
    };
    let best = spec::THEMES.iter().max_by_key(|t| (uses(t), **t == "aurora")).copied().unwrap_or("aurora");
    best.to_string()
}

fn load_foreign(bytes: Arc<Vec<u8>>, parts: &foreign::Parts, format: Format, mut pictures: Pictures) -> Result<Loaded, String> {
    let read = if format == Format::Pptx { foreign::pptx::read } else { foreign::odp::read };
    let r = read(parts, &mut pictures).ok_or("not a presentation (.odp or .pptx)")?;
    let mut st = State { theme: "aurora".into(), slides: r.slides, design: Some(Arc::new(r.design)) };
    let base = st.clone();
    if st.slides.is_empty() {
        st.slides.push(st.new_slide(0));
    }
    let origin = Origin { format, file: bytes.clone(), base };
    Ok(Loaded { st, pictures, format, file: bytes, origin: Some(Arc::new(origin)), lock: None, damaged: false })
}

fn load_whole(bytes: Arc<Vec<u8>>) -> Result<Loaded, String> {
    let parts = keep::parts(&bytes).ok_or("not a presentation (.odp or .pptx)")?;
    let format = if parts.contains_key("ppt/presentation.xml") { Format::Pptx } else { Format::Odp };
    let mut pictures = Pictures::new();
    if !ours(&parts, format) {
        return load_foreign(bytes, &parts, format, pictures);
    }
    let mut store = |p: Picture| {
        // The same file always gives the same ids: the assistant names them between calls.
        let id = format!("p{}", pictures.len() + 1);
        pictures.insert(id.clone(), p);
        Ok(id)
    };
    let slides = if format == Format::Pptx { pptx::pptx_to_deck(&bytes, &mut store) } else { odpx::odp_to_deck(&bytes, &mut store) }.map_err(|e| e.to_string())?;
    let mut slides: Vec<DeckSlide> = slides.into_iter().map(model::canonical_slide).collect();
    if slides.is_empty() {
        slides.push(DeckSlide::blank());
    }
    let known: Vec<&[u8]> = parts.iter().filter(|(n, _)| *n == "content.xml" || n.starts_with("ppt/slides/")).map(|(_, d)| d.as_slice()).collect();
    // The names the file has, found in one go: a deck may have thousands of objects.
    let part_of_name = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_');
    let asked: HashSet<String> = slides.iter().flat_map(|s| &s.elements).map(|e| e.id.clone()).collect();
    let there: HashSet<&[u8]> = known.iter().flat_map(|d| d.split(|b| !part_of_name(b))).filter(|w| std::str::from_utf8(w).is_ok_and(|w| asked.contains(w))).collect();
    for (i, s) in slides.iter_mut().enumerate() {
        for (k, e) in s.elements.iter_mut().enumerate() {
            let id = e.id.as_bytes();
            if !there.contains(id) && (id.iter().all(part_of_name) || !known.iter().any(|d| holds(d, &e.id))) {
                e.id = format!("s{}-{}", i + 1, k + 1);
            }
        }
    }
    let too_many = slides.len() > model::MAX_SLIDES;
    slides.truncate(model::MAX_SLIDES);
    let kept = deck_part(&parts);
    let theme = kept.as_ref().and_then(|v| v["theme"].as_str()).map(lite_compat::odp::normalize_theme).unwrap_or_else(|| theme_in(&parts));
    if let Some(l) = kept.as_ref().filter(|v| v["content"] == json!(print_of(&parts))).and_then(|v| serde_json::from_value::<Vec<Slide>>(v["slides"].clone()).ok()).filter(|l| l.len() == slides.len()) {
        for (s, b) in slides.iter_mut().zip(l) {
            s.base = b;
            *s = model::canonical_slide(s.clone());
        }
    }
    let st = State { theme, slides, design: None };
    let anew = write(&st, &pictures, "", format, Some(&bytes))?;
    if too_many || !keep::lost(&bytes, &anew, true).is_empty() {
        // Another program put more into it: changed in place, as its own decks.
        return load_foreign(bytes, &parts, format, Pictures::new());
    }
    Ok(Loaded { st, pictures, format, file: bytes, origin: None, lock: None, damaged: false })
}

/// Whether a deck was made here (or by the plugin this comes from).
fn ours(parts: &std::collections::BTreeMap<String, Vec<u8>>, format: Format) -> bool {
    match format {
        Format::Pptx => parts.get("docProps/app.xml").is_some_and(|m| holds(m, "LiteAura Impress")),
        _ => parts.get("meta.xml").is_some_and(|m| holds(m, "LiteAura Impress")),
    }
}

/// The deck part of a package.
fn deck_part(parts: &foreign::Parts) -> Option<Value> {
    if let Some(d) = parts.get(DECK_PART) {
        return serde_json::from_slice(d).ok();
    }
    let x = Xml::parse(std::str::from_utf8(parts.get(DECK_XML)?).ok()?)?;
    serde_json::from_str(&unescape(x.text(x.inner(0)))).ok()
}

/// A short print of a package's slides, to tell whether they were changed.
fn print_of(parts: &foreign::Parts) -> String {
    let h = parts.iter().filter(|(n, _)| *n == "content.xml" || n.starts_with("ppt/slides/slide")).flat_map(|p| p.1).fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
    format!("{h:016x}")
}

fn holds(data: &[u8], what: &str) -> bool {
    data.windows(what.len()).any(|w| w == what.as_bytes())
}

fn write(st: &State, pictures: &Pictures, title: &str, format: Format, file: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let err = |e: lite_compat::errors::AppError| e.to_string();
    match format {
        Format::Odp => {
            let mut out = odpx::deck_to_odp(&st.theme, &st.slides, pictures).map_err(err)?;
            if let Some(f) = file {
                out = keep::carry(f, out);
            }
            let print = print_of(&keep::parts(&out).unwrap_or_default());
            let slides: Vec<&Slide> = st.slides.iter().map(|s| &s.base).collect();
            Ok(keep::put_part(out, DECK_PART, json!({ "theme": st.theme, "content": print, "slides": slides }).to_string().as_bytes()))
        }
        Format::Pptx => {
            let out = pptx::deck_to_pptx(title, &st.theme, &st.slides, pictures).map_err(err)?;
            let mut parts = keep::parts(&out).ok_or("no package")?;
            let slides: Vec<&Slide> = st.slides.iter().map(|s| &s.base).collect();
            let deck = json!({ "theme": st.theme, "content": print_of(&parts), "slides": slides }).to_string();
            // Custom XML that the presentation names: PowerPoint keeps it.
            let rels = parts.get_mut(PPTX_RELS).ok_or("no presentation")?;
            let text = String::from_utf8_lossy(rels).replace("</Relationships>", &format!("<Relationship Id=\"rIdLiteDeck\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/customXml\" Target=\"../{DECK_XML}\"/></Relationships>"));
            *rels = text.into_bytes();
            parts.insert(DECK_XML.into(), format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<deck xmlns=\"urn:lite:deck\">{}</deck>", escape(&deck)).into_bytes());
            keep::write_package(&parts).ok_or_else(|| "no package".to_string())
        }
        Format::Pdf => crate::pdf::write(st, pictures, title),
    }
}

/// A deck to write on a thread.
pub struct Snap {
    st: State,
    pictures: Arc<Pictures>,
    title: String,
    format: Format,
    file: Option<Arc<Vec<u8>>>,
    origin: Option<Arc<Origin>>,
    lock: Option<Lock>,
}

impl Snap {
    pub fn encode(&self, format: Format) -> Result<Vec<u8>, String> {
        self.written(format).map(|w| w.bytes)
    }

    pub fn written(&self, format: Format) -> Result<Written, String> {
        if let Some(o) = self.origin.as_deref().filter(|o| o.format == format) {
            let (bytes, left) = self.changed(o)?;
            // None of this should happen: the last thing between a bug and a user's deck.
            let mut lost: Vec<Lost> = left.iter().map(|l| if l.2.contains("text") { Lost::Text } else { Lost::Formatting }).collect();
            lost.sort();
            lost.dedup();
            return Ok(Written { bytes, lost });
        }
        if let Some(o) = self.origin.as_deref().filter(|_| self.st.design.is_some() && format != Format::Pdf) {
            let from = keep::parts(&o.file).ok_or("the file is gone")?;
            let (bytes, lost) = foreign::convert::convert(&self.st, &self.pictures, &self.title, format, &from)?;
            return Ok(Written { bytes, lost });
        }
        self.anew(format).map(|bytes| Written { bytes, lost: Vec::new() })
    }

    /// What goes to the disk: closed with the deck's password, if it has one.
    pub fn sealed(&self, bytes: Vec<u8>, format: Format, often: bool) -> Result<Vec<u8>, String> {
        let kind = match format {
            Format::Pptx => crypt::Kind::Ooxml,
            Format::Odp => crypt::Kind::Odf,
            Format::Pdf => return Ok(bytes),
        };
        match &self.lock {
            Some(l) if l.kind() == kind => if often { l.seal_quick(&bytes) } else { l.seal(&bytes) },
            Some(l) => l.of(kind).seal(&bytes),
            None => Ok(bytes),
        }
    }

    fn anew(&self, format: Format) -> Result<Vec<u8>, String> {
        write(&self.st, &self.pictures, &self.title, format, self.file.as_deref().map(|v| v.as_slice()).filter(|_| format == self.format))
    }
}

impl Snap {
    /// The file a deck of another program came from with what changed since, and what did
    /// not come back from it as it is on the slides.
    pub fn changed(&self, o: &Origin) -> Result<(Vec<u8>, Vec<(usize, usize, String)>), String> {
        let parts = keep::parts(&o.file).ok_or("the file is gone")?;
        let save = if o.format == Format::Pptx { foreign::save_pptx::save } else { foreign::save_odp::save };
        save(&o.file, &parts, &o.base, &self.st, &self.pictures)
    }
}

/// A picture file as a deck keeps it: small ones as they are, big ones scaled down.
pub fn picture(bytes: Vec<u8>) -> Result<Picture, String> {
    if let Ok(p) = package::picture_from_bytes(bytes.clone()) {
        if p.width.max(p.height) <= PICTURE_SIDE && matches!(p.mime.as_str(), "image/png" | "image/jpeg") {
            return Ok(p);
        }
    }
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let img = if img.width().max(img.height()) > PICTURE_SIDE { img.resize(PICTURE_SIDE, PICTURE_SIDE, image::imageops::FilterType::Triangle) } else { img };
    let mut out = std::io::Cursor::new(Vec::new());
    if img.color().has_alpha() {
        img.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    } else {
        let enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
        img.to_rgb8().write_with_encoder(enc).map_err(|e| e.to_string())?;
    }
    package::picture_from_bytes(out.into_inner()).map_err(|e| e.to_string())
}

impl Doc {
    pub fn new(title: &str) -> Doc {
        let mut first = DeckSlide::blank();
        first.base.layout = "title".into();
        Doc::of(State { theme: "aurora".into(), slides: vec![model::canonical_slide(first)], design: None }, Pictures::new(), title)
    }

    pub fn of(st: State, pictures: Pictures, title: &str) -> Doc {
        Doc { st, pictures: Arc::new(pictures), path: None, format: Format::Odp, title: title.into(), file: None, origin: None, lock: None, accepted: false, mtime: None, undo: Vec::new(), redo: Vec::new(), named: false, last: None, rev: 0, next_rev: 0, saved_rev: 0 }
    }

    pub fn opened(l: Loaded, path: Option<PathBuf>, title: &str) -> Doc {
        let mut d = Doc::of(l.st, l.pictures, title);
        // A damaged file stays as it is: what was read of it is a new document.
        let path = path.filter(|_| !l.damaged);
        d.mtime = path.as_deref().and_then(files::mtime);
        (d.path, d.format, d.file, d.origin, d.lock) = (path, l.format, Some(l.file), l.origin, l.lock);
        if l.damaged {
            d.set_dirty();
        }
        if d.st.design.is_some() {
            return d;
        }
        // The file does not say how far its text shrank.
        let text = Text::new();
        for s in &mut d.st.slides {
            s.base.fit = stage::fit(s, &text);
        }
        d
    }

    pub fn dirty(&self) -> bool {
        self.rev != self.saved_rev
    }

    pub fn set_dirty(&mut self) {
        self.next_rev += 1;
        self.rev = self.next_rev;
    }

    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn slot(&self) -> String {
        self.path.as_ref().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| format!("untitled-{}", std::process::id()))
    }

    pub fn snap(&self) -> Snap {
        Snap { st: self.st.clone(), pictures: self.pictures.clone(), title: self.title.clone(), format: self.format, file: self.file.clone(), origin: self.origin.clone(), lock: self.lock.clone() }
    }

    pub fn saved(&mut self, path: &Path, format: Format, bytes: Vec<u8>, rev: u64) {
        self.title = files::title_of(path);
        self.path = Some(path.to_path_buf());
        self.format = format;
        self.mtime = files::mtime(path);
        self.file = Some(Arc::new(bytes));
        self.saved_rev = rev;
        self.accepted = false;
    }

    /// Changes the deck as one step at slide `at`; steps with the same `what` in a row
    /// (typing, a drag) are one.
    pub fn change(&mut self, at: usize, what: Option<String>, f: impl FnOnce(&mut State)) {
        let old = self.st.clone();
        f(&mut self.st);
        if self.st == old {
            return;
        }
        let name = if self.named { called(&old, &self.st) } else { Name::default() };
        if what.is_none() || what != self.last || self.undo.is_empty() {
            self.undo.push((old, self.rev, at, name));
            if self.undo.len() > UNDO_MAX {
                self.undo.remove(0);
            }
        } else if let Some(u) = self.undo.last_mut() {
            u.3 = name;
        }
        self.last = what;
        self.redo.clear();
        self.set_dirty();
    }

    /// The next change is a step of its own.
    pub fn seal(&mut self) {
        self.last = None;
    }

    /// Undoes or redoes: the slide it was on.
    pub fn step(&mut self, back: bool, at: usize) -> Option<usize> {
        let (st, rev, slide, name) = if back { self.undo.pop() } else { self.redo.pop() }?;
        let was = (std::mem::replace(&mut self.st, st), std::mem::replace(&mut self.rev, rev), at, name);
        if back { &mut self.redo } else { &mut self.undo }.push(was);
        self.last = None;
        Some(slide.min(self.st.slides.len() - 1))
    }

    /// The steps, those undone after the others, and how many are done.
    pub fn points(&self) -> (Vec<Name>, usize) {
        (self.undo.iter().chain(self.redo.iter().rev()).map(|s| s.3.clone()).collect(), self.undo.len())
    }

    pub fn add_picture(&mut self, p: Picture) -> String {
        let id = model::new_element_id();
        Arc::make_mut(&mut self.pictures).insert(id.clone(), p);
        format!("media:{id}")
    }
}

/// What an object is called.
fn kind(e: &Element) -> &'static str {
    crate::t(match (e.kind.as_str(), e.shape.as_str()) {
        ("image", _) => "plugin.impress.object.picture",
        ("table", _) => "plugin.impress.object.table",
        ("shape", "ellipse") => "plugin.impress.object.ellipse",
        ("shape", "line") => "plugin.impress.object.line",
        ("shape", "arrow") => "plugin.impress.object.arrow",
        ("shape", _) => "plugin.impress.object.rect",
        _ => "plugin.impress.object.text",
    })
}

/// What a step that made `new` of `old` did, and the color of that.
fn called(old: &State, new: &State) -> Name {
    use lite_ui::i18n::tn;
    use lite_ui::loom::{AMBER, BLUE, CORAL, GREEN, PINK, VIOLET};
    let say = |k: &str, hue: u32| (crate::t(k).to_string(), hue);
    let (a, b) = (&old.slides, &new.slides);
    if a.len() != b.len() {
        return if a.len() < b.len() { say("plugin.impress.ops.addSlide", GREEN) } else { say("plugin.impress.ops.deleteSlide", CORAL) };
    }
    if old.theme != new.theme {
        return (tn("plugin.impress.theme", &new.theme).into(), VIOLET);
    }
    let mut other = a.iter().zip(b).filter(|(x, y)| x != y);
    let (Some((x, y)), more) = (other.next(), other.next().is_some()) else { return say("plugin.impress.inspector.title", PINK) };
    if more {
        let same = a.iter().zip(b).all(|(x, y)| x.base.title == y.base.title && x.elements.len() == y.elements.len());
        return if same { say("plugin.impress.inspector.applyAllLabel", AMBER) } else { say("plugin.impress.ops.moveDown", AMBER) };
    }
    let (p, q) = (&x.base, &y.base);
    let words = |s: &str| {
        let s: String = s.lines().find(|l| !l.trim().is_empty()).unwrap_or_default().trim().chars().take(28).collect();
        (if s.is_empty() { crate::t("plugin.impress.object.text").to_string() } else { s }, PINK)
    };
    let look = |s: &DeckSlide| s.more.as_ref().map(|m| m.look);
    if p.layout != q.layout || look(x) != look(y) {
        return say("plugin.impress.inspector.layout", BLUE);
    }
    if p.transition != q.transition {
        return (tn("plugin.impress.transition", &q.transition).into(), AMBER);
    }
    if p.reveal != q.reveal {
        return (tn("plugin.impress.reveal", &q.reveal).into(), AMBER);
    }
    if p.notes != q.notes {
        return say("plugin.impress.inspector.speakerNotes", GREEN);
    }
    if x.elements.len() != y.elements.len() {
        return if x.elements.len() > y.elements.len() { say("plugin.impress.object.delete", CORAL) } else { (y.elements.last().map_or("", kind).into(), BLUE) };
    }
    for (o, n) in [(&p.title, &q.title), (&p.subtitle, &q.subtitle), (&p.body, &q.body), (&p.attribution, &q.attribution)] {
        if o != n {
            return words(n);
        }
    }
    let lines = |s: &DeckSlide| s.base.bullets.iter().chain(s.base.columns.iter().flatten()).cloned().collect::<Vec<_>>();
    let (o, n) = (lines(x), lines(y));
    if o != n {
        let new = n.iter().enumerate().find(|(i, l)| o.get(*i) != Some(l)).map_or("", |l| l.1);
        return words(new);
    }
    match x.elements.iter().zip(&y.elements).find(|(o, n)| o != n) {
        Some((o, n)) if o.text != n.text => words(&n.text),
        Some((_, n)) => (kind(n).into(), BLUE),
        None => say("plugin.impress.inspector.title", PINK),
    }
}

pub fn set_field(s: &mut DeckSlide, name: &str, text: &str) {
    let lines = || if text.is_empty() { Vec::new() } else { text.split('\n').map(String::from).collect::<Vec<_>>() };
    let b = &mut s.base;
    match name {
        "title" => b.title = text.into(),
        "subtitle" => b.subtitle = text.into(),
        "body" => b.body = text.into(),
        "attribution" => b.attribution = text.into(),
        "bullets" => b.bullets = lines(),
        "columns.0" | "columns.1" => {
            b.columns.resize(2, Vec::new());
            b.columns[usize::from(name.ends_with('1'))] = lines();
        }
        _ => {}
    }
}

/// Changes a slide's layout, taking its text along: bullets become columns or a body
/// and back, so nothing typed disappears.
pub fn set_layout(s: &mut DeckSlide, to: &str) {
    let b = &mut s.base;
    let mut lines: Vec<String> = b.bullets.iter().chain(b.columns.iter().flatten()).cloned().chain(b.body.split('\n').map(String::from)).filter(|l| !l.trim().is_empty()).collect();
    lines.dedup();
    if to == b.layout {
        return;
    }
    match to {
        "content" => (b.bullets, b.columns, b.body) = (lines, Vec::new(), String::new()),
        "two-column" => {
            if b.columns.is_empty() {
                let half = lines.len().div_ceil(2);
                let right = lines.split_off(half);
                (b.columns, b.bullets, b.body) = (vec![lines, right], Vec::new(), String::new());
            }
        }
        "quote" | "blank" => (b.body, b.bullets, b.columns) = (lines.join("\n"), Vec::new(), Vec::new()),
        // A title or a section shows no list: the text waits in its field.
        _ => {}
    }
    b.layout = to.into();
}

/// A new object of a kind, in the middle of the slide.
pub fn element(kind: &str, shape: &str) -> Element {
    let (w, h) = match (kind, shape) {
        ("text", _) => (280.0, 60.0),
        ("table", _) => (400.0, 120.0),
        (_, "line" | "arrow") => (200.0, 0.0),
        _ => (200.0, 120.0),
    };
    let e = Element { kind: kind.into(), shape: shape.into(), x: (model::PAGE_W - w) / 2.0, y: (model::PAGE_H - h) / 2.0, w, h, rows: if kind == "table" { vec![vec![String::new(); 3]; 3] } else { Vec::new() }, ..Default::default() };
    model::canonical_element(e).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_impress_core::foreign::NEW;

    pub fn sample() -> Doc {
        let mut d = Doc::new("Deck");
        d.st.theme = "ocean".into();
        let mut s = DeckSlide::blank();
        s.base.title = "Plan".into();
        s.base.bullets = vec!["One".into(), "Two & three".into()];
        s.base.notes = "Say hello".into();
        s.base.transition = "fade".into();
        let png = {
            let mut out = std::io::Cursor::new(Vec::new());
            image::RgbaImage::from_pixel(40, 20, image::Rgba([200, 40, 40, 255])).write_to(&mut out, image::ImageFormat::Png).unwrap();
            out.into_inner()
        };
        let src = d.add_picture(picture(png).unwrap());
        s.elements = vec![Element { src, ..element("image", "") }, element("shape", "ellipse"), element("shape", "arrow"), Element { text: "Free".into(), ..element("text", "") }, element("table", "")];
        s.elements[4].rows[1][2] = "cell".into();
        s.base.reveal = "bullets".into();
        let image = s.elements[0].src.clone();
        d.st.slides.push(model::canonical_slide(s));
        // Every field away from its default.
        let v = json!([
            { "layout": "two-column", "title": "Two", "columns": [["a", "b"], ["c"]], "reveal": "bullets", "transition": "push", "image_side": "left", "notes": "one\ntwo",
              "elements": [{ "id": "side", "kind": "image", "src": image, "x": 0, "y": 0, "w": 320, "h": 360, "fit": "cover", "alt": "A \"red\" box" }] },
            { "layout": "quote", "body": "Less\nmore", "attribution": "Me", "transition": "zoom" },
            { "layout": "section", "title": "Part", "transition": "slide" },
            { "layout": "blank", "elements": [
                { "id": "t", "kind": "text", "text": "a\n\nb  c", "x": 10, "y": 20, "w": 200, "h": 90, "size": 24, "bold": true, "italic": true, "align": "right", "valign": "bottom", "color": "#336699", "fill": "accent" },
                { "id": "r", "kind": "shape", "shape": "rect", "text": "in", "x": 250, "y": 20, "w": 90, "h": 60, "size": 14, "fill": "none", "stroke": "#aa0000", "stroke_width": 4, "behind": true },
                { "id": "l", "kind": "shape", "shape": "line", "x": 300, "y": 300, "w": -80, "h": 40, "stroke": "ink", "stroke_width": 3 },
                { "id": "g", "kind": "table", "header": false, "rows": [["1", "2"], ["", "4"]], "x": 30, "y": 150, "w": 300, "h": 80, "size": 12 }
            ] }
        ]);
        d.st.slides.extend(serde_json::from_value::<Vec<DeckSlide>>(v).unwrap().into_iter().map(model::canonical_slide));
        d
    }

    fn bare(st: &State) -> Vec<DeckSlide> {
        let mut v = st.slides.clone();
        for s in &mut v {
            s.base.fit = 1.0;
            // What is behind the text is written first: the same picture.
            s.elements.sort_by_key(|e| !e.behind);
            // Places are kept to a hundredth of a millimeter.
            s.elements.iter_mut().for_each(|e| {
                e.src.clear();
                for v in [&mut e.x, &mut e.y, &mut e.w, &mut e.h] {
                    *v = v.round();
                }
            });
        }
        v
    }

    #[test]
    fn a_deck_comes_back_from_both_formats() {
        let d = sample();
        for f in [Format::Odp, Format::Pptx] {
            let l = load(d.snap().encode(f).unwrap()).unwrap();
            assert!(l.origin.is_none(), "{f:?}");
            assert_eq!(l.st.theme, "ocean", "{f:?}");
            for (a, b) in bare(&l.st).iter().zip(&bare(&d.st)) {
                assert_eq!(a, b, "{f:?}");
            }
            assert_eq!(l.st.slides.len(), d.st.slides.len());
            assert_eq!(l.pictures.len(), 1);
        }
    }

    #[test]
    fn text_a_layout_hides_is_kept() {
        let mut d = sample();
        set_layout(&mut d.st.slides[1], "title");
        let odp = d.snap().encode(Format::Odp).unwrap();
        assert_eq!(load(odp.clone()).unwrap().st.slides[1].base.bullets, ["One", "Two & three"]);
        let l = load(d.snap().encode(Format::Pptx).unwrap()).unwrap();
        assert_eq!((l.st.slides[1].base.bullets.len(), l.origin.is_none()), (2, true));
        // Changed by another program: what it wrote counts.
        let mut p = keep::parts(&odp).unwrap();
        let c = String::from_utf8(p["content.xml"].clone()).unwrap().replace(">Plan<", ">Changed<");
        p.insert("content.xml".into(), c.into_bytes());
        let l = load(keep::write_package(&p).unwrap()).unwrap();
        assert_eq!((l.st.slides[1].base.title.as_str(), l.st.slides[1].base.bullets.len(), l.st.theme.as_str()), ("Changed", 0, "ocean"));
    }

    #[test]
    fn a_foreign_deck_keeps_its_design() {
        let d = sample();
        let mut p = keep::parts(&d.snap().encode(Format::Odp).unwrap()).unwrap();
        p.remove(DECK_PART);
        let m = String::from_utf8(p["meta.xml"].clone()).unwrap().replace("LiteAura Impress", "LibreOffice");
        p.insert("meta.xml".into(), m.into_bytes());
        p.insert("Basic/x.xml".into(), b"<x/>".to_vec());
        let l = load(keep::write_package(&p).unwrap()).unwrap();
        assert!(l.st.design.is_some());
        let d = Doc::opened(l, None, "x");
        assert!(keep::parts(&d.snap().encode(Format::Odp).unwrap()).unwrap().contains_key("Basic/x.xml"));
    }

    /// What a person does to a deck of another program, by name: whether it could be done.
    type Change = fn(&mut Doc) -> bool;

    fn at(d: &Doc, f: &dyn Fn(&Element, &lite_impress_core::foreign::More) -> bool) -> Option<(usize, usize)> {
        d.st.slides.iter().enumerate().find_map(|(i, s)| Some((i, s.elements.iter().position(|e| e.more.as_ref().is_some_and(|m| f(e, m)))?)))
    }

    fn on(d: &mut Doc, f: &dyn Fn(&Element, &lite_impress_core::foreign::More) -> bool, g: &dyn Fn(&mut Element)) -> bool {
        let Some((i, k)) = at(d, f) else { return false };
        let e = &mut d.st.slides[i].elements[k];
        g(e);
        lite_impress_core::foreign::settle(e);
        true
    }

    fn body(e: &mut Element, f: &dyn Fn(&mut lite_impress_core::foreign::Body)) {
        if let Some(b) = e.more.as_mut().and_then(|m| Arc::make_mut(m).body.as_mut()) {
            f(b);
        }
        lite_impress_core::foreign::plain(e);
    }

    fn changes() -> Vec<(&'static str, Change)> {
        use lite_impress_core::foreign::{self, Paint};
        fn texted(e: &Element, m: &foreign::More) -> bool {
            m.fixed.is_empty() && m.body.is_some() && e.text.chars().filter(|c| c.is_alphabetic()).count() > 5
        }
        fn free(_: &Element, m: &foreign::More) -> bool {
            m.fixed.is_empty()
        }
        fn middle(e: &Element) -> usize {
            let n = e.text.len() / 2;
            (n..=e.text.len()).find(|i| e.text.is_char_boundary(*i)).unwrap_or(0)
        }
        vec![
            ("type", |d| on(d, &texted, &|e| e.text.push_str(" litecorpus"))),
            ("word", |d| on(d, &texted, &|e| e.text.insert_str(middle(e), "xyz"))),
            ("split", |d| on(d, &texted, &|e| e.text.insert(middle(e), '\n'))),
            ("break", |d| on(d, &texted, &|e| e.text.insert(middle(e), foreign::BREAK))),
            ("join", |d| on(d, &|e, m| texted(e, m) && e.text.contains('\n'), &|e| e.text = e.text.replacen('\n', " ", 1))),
            ("clear", |d| on(d, &texted, &|e| e.text.clear())),
            ("first para", |d| on(d, &|e, m| texted(e, m) && e.text.contains('\n'), &|e| e.text = e.text.split_once('\n').unwrap().1.into())),
            ("bold", |d| on(d, &texted, &|e| { let n = middle(e); body(e, &|b| b.restyle(0, n, &|c| c.bold = !c.bold)) })),
            ("looks", |d| on(d, &texted, &|e| { let n = middle(e); body(e, &|b| b.restyle(1.min(n), n, &|c| { c.size *= 1.5; c.color = [10, 200, 30, 255]; c.underline = !c.underline; c.raise = 0.3; c.back = Some([255, 255, 0, 255]) })) })),
            ("font", |d| on(d, &texted, &|e| body(e, &|b| b.all(&|c| c.font = "Georgia".into())))),
            ("para", |d| on(d, &texted, &|e| body(e, &|b| for p in &mut b.paras { p.align = if p.align == 2 { 0 } else { 2 }; p.line = foreign::Space::Times(1.5); p.before = foreign::Space::Exact(4.0) }))),
            ("bullets", |d| on(d, &texted, &|e| body(e, &|b| for p in &mut b.paras {
                p.bullet = if p.bullet.is_some() { None } else { Some(foreign::Bullet { mark: foreign::Mark::Count("arabicPeriod".into(), 1), color: None, size: 1.0 }) };
                (p.left, p.first) = (20.0, -20.0);
            }))),
            ("level", |d| on(d, &texted, &|e| body(e, &|b| for p in &mut b.paras { p.level += 1; p.left += 15.0 }))),
            ("middle", |d| on(d, &texted, &|e| e.valign = if e.valign == "middle" { "bottom" } else { "middle" }.into())),
            ("size", |d| on(d, &texted, &|e| e.size = 30.0)),
            ("move", |d| on(d, &|_, _| true, &|e| (e.x, e.y) = (e.x + 11.0, e.y + 7.0))),
            ("move all", |d| { d.st.slides[0].elements.iter_mut().for_each(|e| e.x += 5.0); !d.st.slides[0].elements.is_empty() }),
            ("resize", |d| on(d, &free, &|e| { let h = e.h; (e.w, e.h) = (e.w * 0.8, e.h * 1.2); if h != 0.0 { foreign::stretch_rows(e, 1.2) } })),
            ("turn", |d| on(d, &|e, m| free(e, m) && e.kind != "table", &|e| Arc::make_mut(e.more.as_mut().unwrap()).angle += 30.0)),
            ("fill", |d| on(d, &|e, m| free(e, m) && matches!(e.kind.as_str(), "shape" | "text") && !DeckSlide::is_line(e), &|e| e.fill = "#12ab34".into())),
            ("no fill", |d| on(d, &|e, m| free(e, m) && m.fill != Paint::None, &|e| e.fill = "none".into())),
            ("line", |d| on(d, &|e, m| free(e, m) && e.kind != "table", &|e| (e.stroke, e.stroke_width) = ("#aa0000".into(), 3.0))),
            ("alt", |d| on(d, &|_, m| m.src != NEW, &|e| e.alt = "A \"new\" <one>".into())),
            ("delete", |d| at(d, &|_, _| true).map(|(i, k)| d.st.slides[i].elements.remove(k)).is_some()),
            ("delete all", |d| { let n = d.st.slides[0].elements.len(); d.st.slides[0].elements.clear(); n > 0 }),
            ("order", |d| {
                let Some(s) = d.st.slides.iter_mut().find(|s| s.elements.len() > 1) else { return false };
                foreign::order(&mut s.elements, 0, true);
                true
            }),
            ("copy", |d| {
                let Some((i, k)) = at(d, &|_, _| true) else { return false };
                let mut e = d.st.slides[i].elements[k].clone();
                e.x += 12.0;
                d.st.slides[i].elements.push(e.clone());
                let last = d.st.slides.last_mut().unwrap();
                last.elements.push(e);
                true
            }),
            ("new objects", |d| {
                let png = picture(png()).unwrap();
                let src = d.add_picture(png);
                let Some(design) = d.st.design.clone() else { return false };
                let mut table = element("table", "");
                table.rows[1][1] = "in\na cell".into();
                for e in [Element { text: "New text".into(), ..element("text", "") }, table, Element { text: "In it".into(), ..element("shape", "ellipse") }, element("shape", "arrow"), Element { w: -90.0, h: 40.0, ..element("shape", "line") }, Element { src, ..element("image", "") }] {
                    let e = foreign::adopt(model::canonical_element(e).unwrap(), &design);
                    d.st.slides[0].elements.push(e);
                }
                true
            }),
            ("cell", |d| on(d, &|e, _| e.kind == "table", &|e| e.rows[0][0].push_str(" more"))),
            ("row", |d| on(d, &|e, _| e.kind == "table", &|e| foreign::table_edit(e, false, 1, true))),
            ("column", |d| on(d, &|e, _| e.kind == "table", &|e| foreign::table_edit(e, true, 1, true))),
            ("no row", |d| on(d, &|e, _| e.kind == "table" && e.rows.len() > 1, &|e| foreign::table_edit(e, false, 0, false))),
            ("no column", |d| on(d, &|e, _| e.kind == "table" && e.rows[0].len() > 1, &|e| foreign::table_edit(e, true, 0, false))),
            ("new slide", |d| {
                let look = d.st.design.as_ref().map_or(0, |d| d.looks.len().saturating_sub(1).min(1));
                let mut s = d.st.new_slide(look);
                if let Some(e) = s.elements.first_mut() {
                    e.text = "Hello".into();
                    foreign::settle(e);
                }
                s.base.notes = "Its notes".into();
                d.st.slides.insert(1.min(d.st.slides.len()), s);
                true
            }),
            ("copy slide", |d| { let s = d.st.slides[0].clone(); d.st.slides.push(s); true }),
            ("no slide", |d| d.st.slides.len() > 1 && { d.st.slides.remove(0); true }),
            ("slides", |d| { d.st.slides.reverse(); d.st.slides.len() > 1 }),
            ("layout", |d| {
                let Some(design) = d.st.design.clone().filter(|d| d.looks.len() > 1) else { return false };
                let to = usize::from(d.st.slides[0].more.as_ref().is_some_and(|m| m.look == 0));
                foreign::relook(&mut d.st.slides[0], &design, to);
                true
            }),
            ("notes", |d| { d.st.slides[0].base.notes.push_str("\nMore to say"); true }),
            ("transition", |d| { let s = &mut d.st.slides[0].base; s.transition = if s.transition == "push" { "none" } else { "push" }.into(); true }),
            ("hide", |d| { let m = Arc::make_mut(d.st.slides[0].more.as_mut().unwrap()); m.hidden = !m.hidden; true }),
        ]
    }

    fn png() -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(30, 20, image::Rgba([20, 40, 200, 255])).write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    /// The sample deck as another program's.
    fn foreign_sample(f: Format) -> Vec<u8> {
        let mut p = keep::parts(&sample().snap().encode(f).unwrap()).unwrap();
        let part = if f == Format::Pptx { "docProps/app.xml" } else { "meta.xml" };
        let m = String::from_utf8(p[part].clone()).unwrap().replace("LiteAura Impress", "Another");
        p.insert(part.into(), m.into_bytes());
        p.remove(DECK_PART);
        p.remove(DECK_XML);
        p.insert("custom/x.xml".into(), b"<x/>".to_vec());
        keep::write_package(&p).unwrap()
    }

    #[test]
    fn a_deck_of_another_program_is_changed_in_place() {
        for f in [Format::Pptx, Format::Odp] {
            let file = foreign_sample(f);
            let l = load(file.clone()).unwrap();
            assert!(l.st.design.is_some());
            assert_eq!(l.st.slides.len(), 6);
            assert_eq!(Doc::opened(load(file.clone()).unwrap(), None, "x").snap().encode(f).unwrap(), file, "untouched it is the same");
            let mut done = 0;
            for (id, g) in changes() {
                let mut d = Doc::opened(load(file.clone()).unwrap(), None, "x");
                if !g(&mut d) {
                    continue;
                }
                done += 1;
                let (b, left) = d.snap().changed(d.origin.as_deref().unwrap()).unwrap();
                assert!(left.is_empty(), "{f:?} {id}: {left:?}");
                let p = keep::parts(&b).unwrap();
                assert!(p.contains_key("custom/x.xml"), "{id}");
                assert_eq!(load(b).unwrap().st.slides.len(), d.st.slides.len(), "{id}");
            }
            assert!(done > 35, "{done}");
        }
    }

    /// Shapes as other programs write them, each alone on a slide, through every change:
    /// what is edited comes back, and nothing is told as lost.
    #[test]
    fn odd_objects_take_every_change() {
        let file = foreign_sample(Format::Pptx);
        let place = "<a:xfrm><a:off x=\"952500\" y=\"952500\"/><a:ext cx=\"2857500\" cy=\"952500\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>";
        let head = |k: &str| format!("<p:nv{k}Pr><p:cNvPr id=\"9\" name=\"x\"/><p:cNv{k}Pr/><p:nvPr/></p:nv{k}Pr>");
        let text = |more: &str, run: &str, end: &str| format!("<p:sp>{}<p:spPr>{place}</p:spPr>{more}<p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r>{run}<a:t>go there</a:t></a:r>{end}</a:p><a:p><a:r><a:rPr lang=\"en\"/><a:t>two</a:t></a:r></a:p></p:txBody></p:sp>", head("Sp"));
        let black = |n: &str| format!("<a:{n}><a:solidFill><a:srgbClr val=\"000000\"/></a:solidFill></a:{n}>");
        let style = "<p:style><a:lnRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:lnRef><a:fillRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:fillRef><a:effectRef idx=\"0\"><a:schemeClr val=\"accent1\"/></a:effectRef><a:fontRef idx=\"minor\"><a:schemeClr val=\"lt1\"/></a:fontRef></p:style>";
        let link = |a: &str, k: &str| format!("<a:rPr lang=\"en\"{a}><a:solidFill><a:srgbClr val=\"102030\"/></a:solidFill><a:hlinkClick xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" r:id=\"lite\">{k}</a:hlinkClick></a:rPr>");
        let own = "<a:extLst><a:ext uri=\"{A12FA001-AC4F-418D-AE19-62706E023703}\"><ahyp:hlinkClr xmlns:ahyp=\"http://schemas.microsoft.com/office/drawing/2018/hyperlinkcolor\" val=\"tx\"/></a:ext></a:extLst>";
        let plain = text("", "<a:rPr/>", "");
        let twice = format!("<mc:AlternateContent xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\"><mc:Choice Requires=\"p14\">{plain}</mc:Choice><mc:Fallback>{plain}</mc:Fallback></mc:AlternateContent>");
        let picture = format!("<p:pic>{}<p:blipFill/><p:spPr>{place}<a:solidFill><a:srgbClr val=\"FF8800\"/></a:solidFill></p:spPr></p:pic>", head("Pic"));
        for (name, odd) in [("styled", text(style, &black("rPr"), &black("endParaRPr"))), ("link", text("", &link("", ""), "")), ("own link", text("", &link(" u=\"none\"", own), "")), ("twice", twice), ("picture", picture)] {
            let mut p = keep::parts(&file).unwrap();
            let slide = String::from_utf8(p["ppt/slides/slide1.xml"].clone()).unwrap();
            let (a, b) = (slide.find("<p:grpSpPr").unwrap(), slide.find("</p:spTree>").unwrap());
            p.insert("ppt/slides/slide1.xml".into(), format!("{}<p:grpSpPr/>{odd}{}", &slide[..a], &slide[b..]).into_bytes());
            let rels = String::from_utf8(p["ppt/slides/_rels/slide1.xml.rels"].clone()).unwrap();
            let more = "<Relationship Id=\"lite\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/hyperlink\" Target=\"https://example.org/\" TargetMode=\"External\"/></Relationships>";
            p.insert("ppt/slides/_rels/slide1.xml.rels".into(), rels.replace("</Relationships>", more).into_bytes());
            let odd = keep::write_package(&p).unwrap();
            let first = load(odd.clone()).unwrap();
            assert_eq!(first.st.slides[0].elements.len(), 1, "{name}");
            if name.ends_with("link") {
                let look = &first.st.slides[0].elements[0].more.as_ref().unwrap().body.as_ref().unwrap().paras[0].runs[0].look;
                assert_eq!((look.link, look.underline, look.color == [16, 32, 48, 255]), (true, name == "link", name != "link"), "{name}");
            }
            for (id, g) in changes() {
                let mut d = Doc::opened(load(odd.clone()).unwrap(), None, "x");
                if g(&mut d) {
                    let (_, left) = d.snap().changed(d.origin.as_deref().unwrap()).unwrap();
                    assert!(left.is_empty(), "{name}, {id}: {left:?}");
                }
            }
        }
    }

    /// One file of another program, opened and changed (scripts/office-corpus.py runs it
    /// file by file): LITE_CORPUS_FILE, results and saved copies in LITE_CORPUS_OUT.
    #[test]
    #[ignore = "needs a corpus"]
    fn corpus() {
        let path = PathBuf::from(std::env::var_os("LITE_CORPUS_FILE").unwrap());
        let out = PathBuf::from(std::env::var_os("LITE_CORPUS_OUT").unwrap());
        let say = |v: Value| std::fs::write(out.join("result.json"), v.to_string()).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let t = std::time::Instant::now();
        let l = match load(bytes.clone()) {
            Ok(l) => l,
            Err(e) => return say(json!({ "refused": e })),
        };
        let (ms, f, damaged) = (t.elapsed().as_millis() as u64, l.format, l.damaged);
        let d = Doc::opened(l, None, "x");
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        if let Some(dir) = std::env::var_os("LITE_CORPUS_PNG") {
            let most: usize = std::env::var("LITE_CORPUS_SLIDES").ok().and_then(|n| n.parse().ok()).unwrap_or(1);
            let (mut stage, mut text) = (stage::Stage::default(), Text::new());
            for i in 0..most.min(d.st.slides.len()) {
                let pm = crate::pdf::draw(&d.st, &d.pictures, i, 640, &mut stage, &mut text).unwrap();
                pm.save_png(Path::new(&dir).join(format!("{name}-{}.png", i + 1))).unwrap();
            }
        }
        let Some(o) = d.origin.clone() else { return say(json!({ "ours": true })) };
        // What was damaged is saved whole again.
        assert!(damaged || d.snap().encode(f).unwrap() == strict::loosened(bytes.clone()), "an untouched file changed");
        if std::env::var_os("LITE_CORPUS_CONVERT").is_some() {
            // In the other format, and as it looks when it is read back.
            let to = if f == Format::Pptx { Format::Odp } else { Format::Pptx };
            let t = std::time::Instant::now();
            let w = match d.snap().written(to) {
                Ok(w) => w,
                Err(e) => return say(json!({ "convert": e })),
            };
            let ms = t.elapsed().as_millis() as u64;
            std::fs::write(out.join(format!("converted.{}", to.ext())), &w.bytes).unwrap();
            let e = load(w.bytes).unwrap();
            assert_eq!(e.st.slides.len(), d.st.slides.len());
            let most: usize = std::env::var("LITE_CORPUS_SLIDES").ok().and_then(|n| n.parse().ok()).unwrap_or(1);
            let (mut stage, mut text) = (stage::Stage::default(), Text::new());
            for i in 0..most.min(e.st.slides.len()) {
                let pm = crate::pdf::draw(&e.st, &e.pictures, i, 640, &mut stage, &mut text).unwrap();
                pm.save_png(out.join(format!("{name}-{}c.png", i + 1))).unwrap();
            }
            let lost: Vec<String> = w.lost.iter().map(|l| format!("{l:?}")).collect();
            return say(json!({ "lost": lost, "convert ms": ms, "slides": e.st.slides.len() }));
        }
        let want = std::env::var("LITE_CORPUS_EDITS").unwrap_or_default();
        let mut all = serde_json::Map::new();
        for (id, g) in changes().into_iter().filter(|e| want.is_empty() || want == "1" || want.split(',').any(|w| w == e.0)) {
            let mut e = Doc::opened(load(bytes.clone()).unwrap(), None, "x");
            if !g(&mut e) {
                continue;
            }
            let r = match e.snap().changed(&o) {
                Err(x) => json!({ "anew": [x] }),
                Ok((b, left)) => {
                    std::fs::write(out.join(format!("e-{}.{}", id.replace(' ', "-"), f.ext())), &b).unwrap();
                    let left: Vec<String> = left.iter().take(12).map(|l| format!("slide {} object {}: {}", l.0.wrapping_add(1), if l.1 == usize::MAX { 0 } else { l.1 + 1 }, l.2)).collect();
                    json!({ "text": left.is_empty(), "runs": true, "paras": true, "left": left })
                }
            };
            all.insert(id.into(), r);
        }
        let objects: usize = d.st.slides.iter().map(|s| s.elements.len()).sum();
        say(json!({ "edits": all, "open ms": ms, "slides": d.st.slides.len(), "objects": objects }));
    }

    /// A picture that is mirrored, upside down, cut or round goes over as it looks: an .odp
    /// has square frames, mirrors them across and neither cuts nor mirrors a fill.
    #[test]
    fn pictures_keep_their_form_in_the_other_format() {
        use lite_impress_core::foreign::{Geo, More, Paint};
        let mut d = Doc::opened(load(foreign_sample(Format::Pptx)).unwrap(), None, "x");
        // Red, green over blue, white.
        let dots = image::RgbaImage::from_raw(2, 2, vec![255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255]).unwrap();
        let mut png = std::io::Cursor::new(Vec::new());
        dots.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let id = d.add_picture(picture(png.into_inner()).unwrap());
        let round = || Geo::Preset("ellipse".into(), Vec::new());
        let looks = [
            More { flip: (true, false), ..More::default() },
            More { flip: (false, true), ..More::default() },
            More { flip: (true, false), crop: [0.5, 0.0, 0.0, 0.0], geo: round(), ..More::default() },
            More { flip: (false, true), geo: round(), ..More::default() },
        ];
        let s = &mut d.st.slides[2];
        let first = s.elements.len();
        for (i, m) in looks.into_iter().enumerate() {
            s.elements.push(Element { id: model::new_element_id(), kind: "image".into(), src: id.clone(), x: 20.0 + 110.0 * i as f64, y: 200.0, w: 100.0, h: 60.0, more: Some(Arc::new(More { src: 100_000 + i, alpha: 1.0, ..m })), ..Element::default() });
        }
        let w = d.snap().written(Format::Odp).unwrap();
        let back = load(w.bytes).unwrap();
        let e = &back.st.slides[2].elements;
        let e = &e[e.len() - 4..];
        assert_eq!(d.st.slides[2].elements.len(), first + 4);
        let more = |i: usize| e[i].more.as_ref().unwrap();
        assert_eq!((e[0].kind.as_str(), more(0).flip, more(0).angle), ("image", (true, false), 0.0));
        assert_eq!((e[1].kind.as_str(), more(1).flip, more(1).angle), ("image", (true, false), 180.0));
        let dots = |i: usize| {
            assert!(e[i].kind == "shape" && more(i).geo != Geo::Rect, "{i}: {:?}", more(i).geo);
            let Paint::Picture { id, .. } = &more(i).fill else { panic!("{i}: {:?}", more(i).fill) };
            image::load_from_memory(&back.pictures[id].bytes).unwrap().to_rgb8()
        };
        assert_eq!((dots(2).dimensions(), dots(2).get_pixel(0, 0).0, more(2).flip), ((1, 2), [0, 255, 0], (false, false)));
        assert_eq!((dots(3).get_pixel(0, 0).0, more(3).angle), ([0, 255, 0], 180.0));
    }

    /// The file an object holds goes along, and what somebody hid stays hidden: there and
    /// back again.
    #[test]
    fn objects_keep_what_they_hold_in_the_other_format() {
        use lite_impress_core::foreign::{More, Paint, SlideMore};
        let pack = |v: &[(&str, &str)]| keep::write_package(&v.iter().map(|(n, d)| (n.to_string(), d.as_bytes().to_vec())).collect()).unwrap();
        let sheet = pack(&[("[Content_Types].xml", "<Types><Override ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/></Types>"), ("xl/workbook.xml", "<workbook/>")]);
        let words = "<office:document-content><office:body><office:text>words</office:text></office:body></office:document-content>";
        for f in [Format::Pptx, Format::Odp] {
            let to = if f == Format::Pptx { Format::Odp } else { Format::Pptx };
            let mut d = Doc::opened(load(foreign_sample(f)).unwrap(), None, "x");
            let o = d.origin.clone().unwrap();
            let mut p = keep::parts(&o.file).unwrap();
            let (part, data) = if f == Format::Pptx { ("ppt/embeddings/a.xlsx", sheet.clone()) } else { ("Object 7/content.xml", words.as_bytes().to_vec()) };
            p.insert(part.into(), data.clone());
            d.origin = Some(Arc::new(Origin { format: f, file: Arc::new(keep::write_package(&p).unwrap()), base: o.base.clone() }));
            let src = d.add_picture(picture(png()).unwrap());
            let object = |x: f64, more: More| Element { id: model::new_element_id(), kind: "image".into(), shape: "rect".into(), src: src.clone(), x, y: 200.0, w: 100.0, h: 60.0, more: Some(Arc::new(More { src: 100_000, alpha: 1.0, ..more })), ..Element::default() };
            let from = part.trim_end_matches("/content.xml");
            let s = &mut d.st.slides[2];
            s.elements.push(object(10.0, More { fixed: "object".into(), media: Some(from.into()), ..More::default() }));
            let hidden = Element { kind: "shape".into(), src: String::new(), ..object(120.0, More { fill: Paint::Solid([1, 2, 3, 255]), ..More::default() }) };
            s.more = Some(Arc::new(SlideMore { unseen: vec![hidden], ..SlideMore::clone(s.more.as_ref().unwrap()) }));
            let mut file = d.snap().written(to).unwrap();
            for format in [f, to, f] {
                assert!(!file.lost.contains(&Lost::Other) && !file.lost.contains(&Lost::Formatting), "{f:?} {:?}", file.lost);
                let back = load(file.bytes).unwrap();
                let s = &back.st.slides[2];
                assert_eq!(s.more.as_ref().unwrap().unseen.len(), 1, "{f:?}");
                assert!(s.elements.iter().all(|e| e.more.as_ref().unwrap().fill != Paint::Solid([1, 2, 3, 255])));
                let m = s.elements.last().unwrap().more.clone().unwrap();
                assert_eq!(m.fixed, "object");
                let back = Doc::opened(back, None, "x");
                file = back.snap().written(format).unwrap();
            }
            let p = keep::parts(&file.bytes).unwrap();
            if f == Format::Pptx {
                assert!(p.values().any(|d| *d == data), "{:?}", p.keys());
            } else {
                assert!(p.iter().any(|(n, d)| n.starts_with("Object ") && n.ends_with("/content.xml") && *d == data), "{:?}", p.keys());
            }
        }
    }

    /// What the other format has other words for: dashes and unseen lines of cells, a mark on
    /// letters that lets things through, the thinnest lines, the second level of a list.
    #[test]
    fn looks_keep_in_the_other_format() {
        use lite_impress_core::foreign::{Body, Cell, Chars, Line, More, Para, Run, Table};
        let line = |dash: &[f32], alpha: u8| Some(Line { color: [10, 20, 30, alpha], width: 1.0, dash: dash.to_vec(), ..Line::default() });
        for f in [Format::Pptx, Format::Odp] {
            let to = if f == Format::Pptx { Format::Odp } else { Format::Pptx };
            let mut d = Doc::opened(load(foreign_sample(f)).unwrap(), None, "x");
            // The second level as large as the first, where a new layout makes it smaller.
            let place = |e: &&mut Element| e.more.as_ref().is_some_and(|m| m.holder.as_ref().is_some_and(|h| matches!(h.0.as_str(), "body" | "obj" | "")) && m.body.as_ref().is_some_and(|b| !b.text().is_empty()));
            let size = d.st.slides.iter_mut().flat_map(|s| &mut s.elements).find(place).map(|e| {
                let b = Arc::make_mut(e.more.as_mut().unwrap()).body.as_mut().unwrap();
                let mut p = b.paras[0].clone();
                (p.level, p.src) = (1, NEW);
                p.runs.iter_mut().for_each(|r| (r.src, r.text) = (NEW, "second".into()));
                let size = p.look_at(0).size;
                b.paras.push(p);
                size
            });
            let look = Chars { font: "Arial".into(), size: 12.0, color: [0, 0, 0, 255], back: Some([0, 0, 0, 0]), ..Chars::default() };
            let cell = |edges| Cell { edges, cols: 1, rows: 1, body: Body { paras: vec![Para { runs: vec![Run { text: "cell".into(), look: look.clone(), ..Run::default() }], end: look.clone(), ..Para::default() }], ..Body::default() }, ..Cell::default() };
            let edges = [
                [line(&[3.0, 1.0], 255), line(&[1.0, 3.0], 255), line(&[4.0, 3.0, 1.0, 3.0], 255), line(&[3.0, 1.0, 1.0, 1.0, 1.0, 1.0], 255)],
                [line(&[], 0), line(&[8.0, 3.0], 255), line(&[], 255), None],
            ];
            let table = Table { cols: vec![(50.0, NEW), (50.0, NEW)], rows: vec![(30.0, NEW)], cells: vec![edges.map(cell).to_vec()], style: None };
            let more = |m: More| Some(Arc::new(More { src: 100_000, alpha: 1.0, ..m }));
            let new = |kind: &str, m: More| Element { id: model::new_element_id(), kind: kind.into(), shape: "rect".into(), x: 20.0, y: 200.0, w: 100.0, h: 30.0, more: more(m), ..Element::default() };
            let s = &mut d.st.slides[2].elements;
            s.push(new("table", More { table: Some(table), ..More::default() }));
            s.push(new("shape", More { line: Some(Line { color: [1, 2, 3, 255], width: 0.25, ..Line::default() }), ..More::default() }));
            let w = d.snap().written(to).unwrap();
            assert!(!w.lost.contains(&Lost::Formatting), "{f:?} {:?}", w.lost);
            let back = load(w.bytes).unwrap();
            let e = &back.st.slides[2].elements;
            let thin = e.last().unwrap().more.as_ref().unwrap().line.clone().unwrap();
            assert!((thin.width - 0.25).abs() < 0.01, "{f:?} {thin:?}");
            let cells = &e[e.len() - 2].more.as_ref().unwrap().table.as_ref().unwrap().cells[0];
            let dash = |c: usize, i: usize| cells[c].edges[i].as_ref().filter(|l| l.color[3] > 0).map(|l| l.dash.len());
            assert_eq!([dash(0, 0), dash(0, 1), dash(0, 2), dash(0, 3), dash(1, 0), dash(1, 1), dash(1, 2), dash(1, 3)], [Some(2), Some(2), Some(4), Some(6), None, Some(2), Some(0), None], "{f:?}");
            assert!(cells[0].body.look_at(0).back.is_none_or(|b| b[3] == 0));
            let two = back.st.slides.iter().flat_map(|s| &s.elements).filter_map(|e| e.more.as_ref()?.body.as_ref()).flat_map(|b| &b.paras).find(|p| p.text() == "second");
            assert!(size.is_none_or(|s| two.is_some_and(|t| t.level == 1 && (t.look_at(0).size / s - 1.0).abs() < 0.01)), "{f:?} {two:?}");
        }
    }

    #[test]
    fn a_new_slide_fills_the_places_of_its_layout() {
        let mut done = 0;
        for f in [Format::Pptx, Format::Odp] {
            let mut d = Doc::opened(load(foreign_sample(f)).unwrap(), None, "x");
            let Some(look) = d.st.design.as_ref().unwrap().looks.iter().position(|l| !l.holders.is_empty()) else { continue };
            done += 1;
            let mut s = d.st.new_slide(look);
            s.elements[0].text = "Its place".into();
            lite_impress_core::foreign::settle(&mut s.elements[0]);
            d.st.slides.insert(1, s);
            let p = keep::parts(&d.snap().written(f).unwrap().bytes).unwrap();
            let all: Vec<String> = p.iter().filter(|p| p.0.contains("slides/slide") || p.0 == "content.xml").map(|p| String::from_utf8_lossy(p.1).into_owned()).collect();
            let page = all.iter().flat_map(|s| s.split("<draw:page ")).find(|s| s.contains(">Its place<")).unwrap();
            assert!(!page.contains("grpSp>") && !page.contains("<draw:g>"), "{page}");
        }
        assert!(done > 0);
    }

    /// A deck of another program in the other format has all it had: text and its looks,
    /// a chart with its values, a film, links, steps, a hidden slide, remarks, notes.
    #[test]
    fn a_deck_goes_over_to_the_other_format() {
        use lite_impress_core::foreign::{Body, Bullet, Chars, Chart, Comment, Mark, More, Paint, Para, Run, Series, Space};
        for f in [Format::Pptx, Format::Odp] {
            let to = if f == Format::Pptx { Format::Odp } else { Format::Pptx };
            let mut d = Doc::opened(load(foreign_sample(f)).unwrap(), None, "x");
            let film = if f == Format::Pptx { "ppt/media/film.mp4" } else { "Media/film.mp4" };
            let mut p = keep::parts(&d.origin.as_ref().unwrap().file).unwrap();
            p.insert(film.into(), b"film".to_vec());
            let o = d.origin.as_ref().unwrap();
            d.origin = Some(Arc::new(Origin { format: f, file: Arc::new(keep::write_package(&p).unwrap()), base: o.base.clone() }));
            let id = d.add_picture(picture(png()).unwrap());
            let object = |x: f64, kind: &str, more: More| Element { id: model::new_element_id(), kind: kind.into(), shape: "rect".into(), x, y: 200.0, w: 100.0, h: 60.0, more: Some(Arc::new(More { src: 100_000 + x as usize, alpha: 1.0, ..more })), ..Element::default() };
            let one = |name: &str, v: [f64; 2]| Series { name: name.into(), values: v.map(Some).to_vec(), xs: Vec::new(), color: Some([9, 8, 7, 255]), kind: "column".into(), ..Series::default() };
            let chart = Chart { kind: "column".into(), title: "T".into(), names: vec!["a".into(), "b".into()], series: vec![one("One", [1.0, 2.0]), one("Two", [3.0, 4.0])], legend: true, ..Chart::default() };
            {
                let s = &mut d.st.slides[2];
                s.elements.push(object(10.0, "shape", More { fixed: "chart".into(), chart: Some(chart.clone()), ..More::default() }));
                let mut e = object(120.0, "image", More { fixed: "media".into(), media: Some(film.into()), ..More::default() });
                let dot = id.trim_start_matches("media:").to_string();
                e.src = id;
                s.elements.push(e);
                s.elements.push(object(230.0, "shape", More { fill: Paint::Solid([1, 2, 3, 255]), to: Some("#last".into()), ..More::default() }));
                s.elements.push(object(340.0, "shape", More { fill: Paint::Solid([1, 2, 3, 255]), to: Some("https://example.org/?a=1&b=2".into()), ..More::default() }));
                // Colors that let through more here than there, and a picture for a bullet.
                let look = Chars { font: "Arial".into(), ..Chars::default() };
                let dot = Bullet { mark: Mark::Picture(dot), color: None, size: 0.5 };
                let para = Para { runs: vec![Run { text: "dotted".into(), look: look.clone(), ..Run::default() }], end: look, left: 20.0, first: -20.0, bullet: Some(dot), before: Space::Times(0.5), ..Para::default() };
                let fill = Paint::Linear(vec![(0.0, [1, 2, 3, 50]), (1.0, [4, 5, 6, 255])], 45.0);
                let mut e = object(450.0, "shape", More { fill, body: Some(Body { paras: vec![para], ..Body::default() }), ..More::default() });
                e.text = "dotted".into();
                s.elements.push(e);
                let first = s.elements.iter().position(|e| e.more.as_ref().is_some_and(|m| m.body.as_ref().is_some_and(|b| b.paras.len() > 1)));
                let src = |i: usize| s.elements[i].more.as_ref().unwrap().src;
                let mut builds = vec![vec![(100_230, None), (100_340, None)]];
                builds.extend(first.map(|i| vec![(src(i), Some(1))]));
                let m = Arc::make_mut(s.more.as_mut().unwrap());
                (m.builds, m.timing) = (builds, None);
                m.comments = vec![Comment { author: "A <b>".into(), date: "2026-01-02T03:04:05".into(), text: "one\ntwo".into(), x: 64.0, y: 32.0 }];
                Arc::make_mut(d.st.slides[1].more.as_mut().unwrap()).hidden = true;
            }
            let w = d.snap().written(to).unwrap();
            assert!(w.lost.is_empty(), "{f:?}: {:?}", w.lost);
            let e = load(w.bytes.clone()).unwrap();
            assert!(e.st.design.is_some() && e.format == to);
            assert_eq!(e.st.slides.len(), d.st.slides.len());
            for (a, b) in d.st.slides.iter().zip(&e.st.slides) {
                let text = |s: &DeckSlide| { let mut v: Vec<String> = s.elements.iter().map(|e| format!("{} {:?}", e.text, e.rows)).filter(|t| t != " []").collect(); v.sort(); v };
                assert_eq!(text(a), text(b), "{f:?}");
                assert_eq!((&a.base.notes, &a.base.transition), (&b.base.notes, &b.base.transition));
                assert_eq!(a.more.as_ref().unwrap().hidden, b.more.as_ref().unwrap().hidden);
            }
            let s = &e.st.slides[2];
            let m = s.more.as_ref().unwrap();
            assert_eq!(m.builds.iter().map(Vec::len).collect::<Vec<_>>()[0], 2, "{f:?} {:?}", m.builds);
            assert!(m.builds.len() < 2 || m.builds[1][0].1 == Some(1), "{:?}", m.builds);
            let c = &m.comments[0];
            assert_eq!((c.author.as_str(), c.date.as_str(), c.text.as_str(), c.x.round(), c.y.round()), ("A <b>", "2026-01-02T03:04:05", "one\ntwo", 64.0, 32.0));
            let all: Vec<&More> = s.elements.iter().filter_map(|e| e.more.as_deref()).collect();
            assert_eq!(all.iter().find_map(|m| m.chart.clone()), Some(chart));
            assert!(all.iter().any(|m| matches!(&m.fill, Paint::Linear(v, _) if v[0].1 == [1, 2, 3, 50] && v[1].1 == [4, 5, 6, 255])), "{f:?}");
            let dotted = all.iter().filter_map(|m| m.body.as_ref()?.paras.iter().find(|p| p.text() == "dotted")?.bullet.clone()).next().unwrap();
            assert!(matches!(&dotted.mark, Mark::Picture(id) if e.pictures.contains_key(id)), "{f:?} {dotted:?}");
            let p = keep::parts(&w.bytes).unwrap();
            let media = all.iter().find_map(|m| m.media.clone()).unwrap();
            assert_eq!(p[&*media], b"film");
            // PowerPoint plays it only with a player among the slide's times.
            assert!(to != Format::Pptx || p.iter().any(|p| p.0.starts_with("ppt/slides/slide") && String::from_utf8_lossy(p.1).contains("<p:video><p:cMediaNode")));
            let links: Vec<&str> = all.iter().filter_map(|m| m.to.as_deref()).collect();
            assert_eq!(links, ["#last", "https://example.org/?a=1&b=2"], "{f:?}");
        }
    }

    /// What the assistant writes in the plain fields goes to the deck's own places.
    #[test]
    fn plain_slides_take_the_design() {
        use crate::foreign::edit;
        for f in [Format::Pptx, Format::Odp] {
            let mut d = Doc::opened(load(foreign_sample(f)).unwrap(), None, "x");
            let text = |s: &DeckSlide| s.elements.iter().map(|e| e.text.clone()).collect::<Vec<_>>().join("|");
            let mut s = DeckSlide::blank();
            s.base.title = "New".into();
            s.base.bullets = vec!["a".into(), "b".into()];
            s.elements = vec![Element { id: "new-one".into(), text: "In a circle".into(), fill: "accent".into(), ..element("shape", "ellipse") }];
            let new = edit::from_plain(&d.st, s.clone(), None, true);
            assert!(text(&new).contains("New") && text(&new).contains("a\nb") && text(&new).contains("In a circle"), "{}", text(&new));
            let count = d.st.slides[1].elements.len();
            let over = edit::from_plain(&d.st, s, d.st.slides.get(1), false);
            assert!(over.elements.len() >= count, "its objects stay");
            d.st.slides[1] = over;
            d.st.slides.push(new);
            let (b, left) = d.snap().changed(d.origin.as_deref().unwrap()).unwrap();
            assert!(left.is_empty(), "{f:?}: {left:?}");
            assert_eq!(load(b).unwrap().st.slides.len(), 7);
        }
    }

    #[test]
    fn a_protected_deck_stays_protected() {
        for f in [Format::Pptx, Format::Odp] {
            let mut d = Doc::opened(load(foreign_sample(f)).unwrap(), None, "x");
            let kind = if f == Format::Pptx { crypt::Kind::Ooxml } else { crypt::Kind::Odf };
            d.lock = Some(Lock::new("a b", kind));
            let s = d.snap();
            let file = s.sealed(s.encode(f).unwrap(), f, true).unwrap();
            assert!(load(file.clone()).is_err_and(|e| e == LOCKED));
            assert!(matches!(unlock(&file, "ab"), Err(crypt::Closed::Wrong)));
            let l = unlock(&file, "a b").unwrap();
            assert_eq!((l.st.slides.len(), l.lock.is_some()), (6, true));
        }
    }

    #[test]
    fn typing_is_one_step() {
        let mut d = Doc::new("x");
        for s in ["a", "ab", "abc"] {
            d.change(0, Some("title".into()), |st| set_field(&mut st.slides[0], "title", s));
        }
        d.seal();
        d.change(0, Some("title".into()), |st| set_field(&mut st.slides[0], "title", "abcd"));
        assert_eq!(d.step(true, 0), Some(0));
        assert_eq!(d.st.slides[0].base.title, "abc");
        d.step(true, 0);
        assert!(d.st.slides[0].base.title.is_empty() && !d.dirty() && !d.can_undo());
        d.step(false, 0);
        assert_eq!(d.st.slides[0].base.title, "abc");
    }

    #[test]
    fn a_layout_change_keeps_the_text() {
        let mut s = DeckSlide::blank();
        s.base.bullets = vec!["a".into(), "b".into(), "c".into()];
        set_layout(&mut s, "two-column");
        assert_eq!(s.base.columns, vec![vec!["a", "b"], vec!["c"]]);
        set_layout(&mut s, "title");
        set_layout(&mut s, "blank");
        assert_eq!(s.base.body, "a\nb\nc");
        set_layout(&mut s, "content");
        assert_eq!(s.base.bullets, ["a", "b", "c"]);
    }

    #[test]
    fn a_pdf_has_a_page_a_slide() {
        let b = sample().snap().encode(Format::Pdf).unwrap();
        assert!(b.starts_with(b"%PDF-1.4") && b.ends_with(b"%%EOF\n"));
        assert_eq!(b.windows(11).filter(|w| w == b"/Type /Page").count(), 7, "six pages and their tree");
    }
}
