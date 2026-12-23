//! An open presentation: slides, theme and pictures, undo, and its file.
//!
//! A deck written here comes back as it was: .odp and .pptx carry the layout and
//! every object by name. One made by another program is read as closely as the
//! slide model allows, and [`Loaded::lost`] says that saving over it would drop its
//! design.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::SystemTime;

use lite_compat::odp::Slide;
use lite_compat::odp_spec as spec;
use lite_impress_core::foreign::{Design, NEW};
use lite_impress_core::model::{self, DeckSlide, Element};
use lite_impress_core::package::{self, Picture};
use lite_impress_core::{odpx, pptx};
use lite_office::files;
use lite_office::keep::{self, Lost};
use lite_ui::text::Text;
use serde_json::{json, Value};

use crate::{foreign, stage};

/// Where an .odp keeps what the format has no simple place for: the theme, how lists
/// build, exact transitions, text a layout does not show. It holds for the content it
/// was written with ([`print_of`]): after an edit in another program only the theme does.
const DECK_PART: &str = "lite/deck.json";
const UNDO_MAX: usize = 150;
/// Longest side a picture is kept at.
const PICTURE_SIDE: u32 = 1920;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Odp,
    Pptx,
    Pdf,
}

impl Format {
    pub fn of(ext: &str) -> Option<Format> {
        Some(match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
            "odp" => Format::Odp,
            "pptx" | "powerpoint" => Format::Pptx,
            "pdf" => Format::Pdf,
            _ => return None,
        })
    }
    pub fn ext(self) -> &'static str {
        match self {
            Format::Odp => "odp",
            Format::Pptx => "pptx",
            Format::Pdf => "pdf",
        }
    }
}

pub type Pictures = HashMap<String, Picture>;

/// What undo keeps: the slides are text and references, pictures are shared.
#[derive(Clone)]
pub struct State {
    pub theme: String,
    pub slides: Vec<DeckSlide>,
    /// What the slides of another program's deck stand on.
    pub design: Option<Arc<Design>>,
}

impl PartialEq for State {
    fn eq(&self, o: &State) -> bool {
        // The design is what the file has: it does not change.
        self.theme == o.theme && self.slides == o.slides && self.design.is_some() == o.design.is_some()
    }
}

impl State {
    /// An empty slide on a layout of another program's deck.
    pub fn new_slide(&self, look: usize) -> DeckSlide {
        let mut s = foreign::blank(NEW, look);
        if let Some(l) = self.design.as_ref().and_then(|d| d.looks.get(look)) {
            s.elements = l.holders.clone();
            s.elements.iter_mut().for_each(|e| e.id = model::new_element_id());
        }
        s
    }

    /// The size of the page, in its own units.
    pub fn page(&self) -> (f64, f64) {
        (model::PAGE_W, self.design.as_ref().map_or(model::PAGE_H, |d| d.height))
    }

    /// The largest rectangle with the shape of the page in `w` by `h`, in the middle.
    pub fn room(&self, w: f32, h: f32) -> (f32, f32, f32, f32) {
        let page = self.page();
        let k = f64::from(w / page.0 as f32).min(f64::from(h) / page.1).max(0.05);
        let (sw, sh) = (((k * page.0) as f32).floor(), ((k * page.1) as f32).floor());
        (((w - sw) / 2.0).floor(), ((h - sh) / 2.0).floor(), sw, sh)
    }
}

pub struct Doc {
    pub st: State,
    pub pictures: Arc<Pictures>,
    pub path: Option<PathBuf>,
    pub format: Format,
    pub title: String,
    file: Option<Arc<Vec<u8>>>,
    origin: Option<Arc<Origin>>,
    pub lost: Vec<Lost>,
    pub accepted: bool,
    pub mtime: Option<SystemTime>,
    undo: Vec<(State, u64, usize)>,
    redo: Vec<(State, u64, usize)>,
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
    pub lost: Vec<Lost>,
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

pub fn load(bytes: Vec<u8>) -> Result<Loaded, String> {
    let parts = keep::parts(&bytes).ok_or("not a presentation (.odp or .pptx)")?;
    let format = if parts.contains_key("ppt/presentation.xml") { Format::Pptx } else { Format::Odp };
    let mut pictures = Pictures::new();
    if !ours(&parts, format) {
        let read = if format == Format::Pptx { foreign::pptx::read } else { foreign::odp::read };
        let r = read(&parts, &mut pictures).ok_or("not a presentation (.odp or .pptx)")?;
        let mut st = State { theme: "aurora".into(), slides: r.slides, design: Some(Arc::new(r.design)) };
        let base = st.clone();
        if st.slides.is_empty() {
            st.slides.push(st.new_slide(0));
        }
        let file = Arc::new(bytes);
        let origin = Origin { format, file: file.clone(), base };
        return Ok(Loaded { st, pictures, format, file, origin: Some(Arc::new(origin)), lost: Vec::new() });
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
    for (i, s) in slides.iter_mut().enumerate() {
        for (k, e) in s.elements.iter_mut().enumerate() {
            if !known.iter().any(|d| holds(d, &e.id)) {
                e.id = format!("s{}-{}", i + 1, k + 1);
            }
        }
    }
    let too_many = slides.len() > model::MAX_SLIDES;
    slides.truncate(model::MAX_SLIDES);
    let kept: Option<Value> = parts.get(DECK_PART).and_then(|d| serde_json::from_slice(d).ok());
    let theme = kept.as_ref().and_then(|v| v["theme"].as_str()).map(lite_compat::odp::normalize_theme).unwrap_or_else(|| theme_in(&parts));
    if let Some(l) = kept.as_ref().filter(|v| v["content"] == json!(print_of(&parts))).and_then(|v| serde_json::from_value::<Vec<Slide>>(v["slides"].clone()).ok()).filter(|l| l.len() == slides.len()) {
        for (s, b) in slides.iter_mut().zip(l) {
            s.base = b;
            *s = model::canonical_slide(s.clone());
        }
    }
    let st = State { theme, slides, design: None };
    let anew = write(&st, &pictures, "", format, Some(&bytes))?;
    let mut lost = keep::lost(&bytes, &anew, true);
    if !ours(&parts, format) {
        lost.push(Lost::Formatting);
    }
    if too_many {
        lost.push(Lost::Text);
    }
    lost.sort();
    lost.dedup();
    Ok(Loaded { st, pictures, format, file: Arc::new(bytes), origin: None, lost })
}

/// Whether a deck was made here (or by the plugin this comes from).
fn ours(parts: &std::collections::BTreeMap<String, Vec<u8>>, format: Format) -> bool {
    match format {
        Format::Pptx => parts.get("docProps/app.xml").is_some_and(|m| holds(m, "LiteAura Impress")),
        _ => parts.get("meta.xml").is_some_and(|m| holds(m, "LiteAura Impress")),
    }
}

/// A short print of a package's slides, to tell whether they were changed.
fn print_of(parts: &std::collections::BTreeMap<String, Vec<u8>>) -> String {
    let h = parts.get("content.xml").into_iter().flatten().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3));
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
        Format::Pptx => pptx::deck_to_pptx(title, &st.theme, &st.slides, pictures).map_err(err),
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
}

impl Snap {
    pub fn encode(&self, format: Format) -> Result<Vec<u8>, String> {
        if let Some(o) = self.origin.as_deref().filter(|_| format != Format::Pdf) {
            if o.format == format {
                return self.changed(o).map(|r| r.0);
            }
        }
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
        Doc { st, pictures: Arc::new(pictures), path: None, format: Format::Odp, title: title.into(), file: None, origin: None, lost: Vec::new(), accepted: false, mtime: None, undo: Vec::new(), redo: Vec::new(), last: None, rev: 0, next_rev: 0, saved_rev: 0 }
    }

    pub fn opened(l: Loaded, path: Option<PathBuf>, title: &str) -> Doc {
        let mut d = Doc::of(l.st, l.pictures, title);
        d.mtime = path.as_deref().and_then(files::mtime);
        (d.path, d.format, d.file, d.origin, d.lost) = (path, l.format, Some(l.file), l.origin, l.lost);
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

    /// What saving the file it came from, in its format, would drop.
    pub fn losses(&self) -> Vec<Lost> {
        let mut v = self.lost.clone();
        // PowerPoint's format has no place for text the layout does not show.
        let hidden = |s: &DeckSlide| {
            let shown = stage::fields(s, &self.st.theme);
            FIELDS.iter().any(|n| !shown.iter().any(|f| f.name == *n) && !field(s, n).trim().is_empty())
        };
        if self.format == Format::Pptx && !v.contains(&Lost::Text) && self.st.slides.iter().any(hidden) {
            v.insert(0, Lost::Text);
        }
        v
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
        Snap { st: self.st.clone(), pictures: self.pictures.clone(), title: self.title.clone(), format: self.format, file: self.file.clone(), origin: self.origin.clone() }
    }

    pub fn saved(&mut self, path: &Path, format: Format, bytes: Vec<u8>, rev: u64) {
        self.title = files::title_of(path);
        self.path = Some(path.to_path_buf());
        self.format = format;
        self.mtime = files::mtime(path);
        self.file = Some(Arc::new(bytes));
        self.saved_rev = rev;
        self.lost.clear();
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
        if what.is_none() || what != self.last || self.undo.is_empty() {
            self.undo.push((old, self.rev, at));
            if self.undo.len() > UNDO_MAX {
                self.undo.remove(0);
            }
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
        let (st, rev, slide) = if back { self.undo.pop() } else { self.redo.pop() }?;
        let was = (std::mem::replace(&mut self.st, st), std::mem::replace(&mut self.rev, rev), at);
        if back { &mut self.redo } else { &mut self.undo }.push(was);
        self.last = None;
        Some(slide.min(self.st.slides.len() - 1))
    }

    pub fn add_picture(&mut self, p: Picture) -> String {
        let id = model::new_element_id();
        Arc::make_mut(&mut self.pictures).insert(id.clone(), p);
        format!("media:{id}")
    }
}

const FIELDS: [&str; 7] = ["title", "subtitle", "body", "attribution", "bullets", "columns.0", "columns.1"];

/// The text of a layout field, one paragraph or bullet a line.
pub fn field(s: &DeckSlide, name: &str) -> String {
    let b = &s.base;
    match name {
        "title" => b.title.clone(),
        "subtitle" => b.subtitle.clone(),
        "body" => b.body.clone(),
        "attribution" => b.attribution.clone(),
        "bullets" => b.bullets.join("\n"),
        "columns.0" | "columns.1" => b.columns.get(usize::from(name.ends_with('1'))).map(|c| c.join("\n")).unwrap_or_default(),
        _ => String::new(),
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
            assert_eq!(l.lost, vec![], "{f:?}");
            assert_eq!(l.st.theme, "ocean", "{f:?}");
            for (a, b) in bare(&l.st).iter().zip(&bare(&d.st)) {
                assert_eq!(a, b, "{f:?}");
            }
            assert_eq!(l.st.slides.len(), d.st.slides.len());
            assert_eq!(l.pictures.len(), 1);
        }
    }

    #[test]
    fn text_a_layout_hides_is_kept_or_told() {
        let mut d = sample();
        set_layout(&mut d.st.slides[1], "title");
        let odp = d.snap().encode(Format::Odp).unwrap();
        assert_eq!(load(odp.clone()).unwrap().st.slides[1].base.bullets, ["One", "Two & three"]);
        assert_eq!(d.losses(), vec![]);
        d.format = Format::Pptx;
        assert_eq!(d.losses(), vec![Lost::Text]);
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
        assert_eq!(l.lost, vec![]);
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
        p.insert("custom/x.xml".into(), b"<x/>".to_vec());
        keep::write_package(&p).unwrap()
    }

    #[test]
    fn a_deck_of_another_program_is_changed_in_place() {
        for f in [Format::Pptx, Format::Odp] {
            let file = foreign_sample(f);
            let l = load(file.clone()).unwrap();
            assert!(l.st.design.is_some() && l.lost.is_empty());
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
        let (ms, f) = (t.elapsed().as_millis() as u64, l.format);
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
        assert!(d.snap().encode(f).unwrap() == bytes, "an untouched file changed");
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
