//! Pictures and shapes that lie on something else than a slide: the sheets of a workbook.
//! They are the same objects by other names, so each is read as a slide of its own, with
//! nothing else on it, by the readers of [`crate::foreign`]; it is painted, and written
//! into a workbook of the other format, by the same means.
//!
//! A page unit is a pixel of the sheet at 96 dots an inch, and an object's place is told
//! from the point it is anchored at.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use lite_impress_core::foreign::More;
use lite_impress_core::model::{DeckSlide, Element};
use lite_office::keep::{self, Lost};
use lite_office::xml::{attrs, escape_attr, set_attr, unescape, Edits, Xml};
use lite_ui::{Canvas, Text};

use crate::deck::{Format, Pictures, State};
use crate::foreign::{self, convert, odp, paint, pptx, rels, rels_path, Parts, Rel};
use crate::stage::{Show, Stage};

/// EMU a pixel.
pub const PX: f64 = 9525.0;

/// The objects of a workbook: slide `i` has object `i`.
#[derive(Clone)]
pub struct Floats {
    pub st: State,
    pub pics: Arc<Pictures>,
}

/// An object of an .xlsx: the drawing it is in, itself with the names a slide uses
/// ([`renamed`]).
pub struct Drawn {
    pub part: String,
    pub xml: String,
}

/// An object written for the other format.
pub struct Made {
    pub xml: String,
    /// The box it covers, from its anchor, in pixels.
    pub place: [f64; 4],
    /// What it names in its package, by the ids in `xml`.
    pub rels: Vec<(String, Rel)>,
}

/// Objects for an .xlsx, one list for each asked for.
pub struct ForXlsx {
    pub objects: Vec<Vec<Made>>,
    /// The parts they lead to, under [`FOLDER`], and what these are.
    pub parts: Parts,
    pub types: Vec<(String, String)>,
    pub defaults: Vec<(String, String)>,
    pub lost: Vec<Lost>,
}

/// Objects for an .ods.
pub struct ForOds {
    pub objects: Vec<String>,
    /// Their styles: for `content.xml`, and those with a name for `styles.xml`.
    pub own: String,
    pub named: String,
    pub parts: Parts,
    pub types: Vec<(String, String)>,
    pub lost: Vec<Lost>,
}

/// Where the parts of objects go in an .xlsx.
pub const FOLDER: &str = "xl/float/";

const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// `e` with the elements of the namespace that has the prefix `from` under `to`.
pub fn renamed(x: &Xml, e: usize, from: &str, to: &str) -> String {
    let mut ed = Edits::default();
    let whole = x.range(e);
    for c in std::iter::once(e).chain(x.inside(e)) {
        let name = x.name(c);
        let (p, local) = name.split_once(':').unwrap_or(("", name));
        if p != from {
            continue;
        }
        let new = if to.is_empty() { local.to_string() } else { format!("{to}:{local}") };
        let at = x.els[c].open.0 + 1;
        ed.put(at, at + name.len(), new.clone());
        if !x.is_empty(c) {
            let end = x.inner(c).1 + 2;
            ed.put(end, end + name.len(), new);
        }
    }
    ed.apply_in(x.src, whole.0, whole.1).unwrap_or_default()
}

/// The frame of an object in the names of a slide.
fn xfrm(x: &Xml, e: usize) -> Option<usize> {
    if x.name(e) == "p:graphicFrame" {
        return x.child(e, "p:xfrm");
    }
    let props = x.child(e, if x.name(e) == "p:grpSp" { "p:grpSpPr" } else { "p:spPr" })?;
    x.child(props, "a:xfrm")
}

/// The size the object `xml` was drawn with, in the names of a slide: that of the box it
/// covers, on its side.
pub fn drawn(xml: &str) -> Option<(f64, f64)> {
    let x = Xml::parse(xml)?;
    let f = xfrm(&x, 0)?;
    let ext = x.child(f, "a:ext")?;
    let (w, h) = (pptx::num(&x, ext, "cx")? / PX, pptx::num(&x, ext, "cy")? / PX);
    Some(if on_side(&x, f) { (h, w) } else { (w, h) }).filter(|s| s.0 + s.1 > 0.0)
}

fn on_side(x: &Xml, xfrm: usize) -> bool {
    let turned = x.attr(xfrm, "rot").and_then(|v| v.parse::<f64>().ok()).map_or(0.0, |v| (v / 60_000.0).rem_euclid(180.0));
    (45.0..135.0).contains(&turned)
}

/// The object `xml` in the names of a slide, in this box (from its anchor, in pixels). One
/// turned to its side has the box it covers.
pub fn placed(xml: &str, [left, top, w, h]: [f64; 4]) -> String {
    let Some(x) = Xml::parse(xml) else { return xml.into() };
    let b = if xfrm(&x, 0).is_some_and(|f| on_side(&x, f)) { [left + (w - h) / 2.0, top + (h - w) / 2.0, h, w] } else { [left, top, w, h] };
    let emu = b.map(|v| (v * PX).round() as i64);
    let frame = |tag: &str, more: &str| format!("<{tag}><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/>{more}</{}>", emu[0], emu[1], emu[2], emu[3], tag.split(' ').next().unwrap_or(tag));
    let mut ed = Edits::default();
    match xfrm(&x, 0) {
        Some(f) => {
            let tag = x.tag(f).trim_start_matches('<').trim_end_matches('>').trim_end_matches('/').trim_end();
            // The room of the objects in a group stays as it is.
            let inner: String = x.children(f).filter(|c| matches!(x.local(*c), "chOff" | "chExt")).map(|c| x.whole(c)).collect();
            let r = x.range(f);
            ed.put(r.0, r.1, frame(tag, &inner));
        }
        None => {
            let Some(p) = x.child(0, if x.name(0) == "p:grpSp" { "p:grpSpPr" } else { "p:spPr" }) else { return xml.into() };
            if x.is_empty(p) {
                let tag = x.tag(p).trim_end_matches("/>");
                ed.put(x.range(p).0, x.range(p).1, format!("{tag}>{}</{}>", frame("a:xfrm", ""), x.name(p)));
            } else {
                ed.insert(x.inner(p).0, frame("a:xfrm", ""));
            }
        }
    }
    ed.apply(xml).unwrap_or_else(|| xml.into())
}

/// Every object of `list` as the only one on a slide.
pub fn from_xlsx(parts: &Parts, list: &[Drawn]) -> Option<Floats> {
    const DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
    const PACKAGE: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
    let mut p: Parts = Parts::new();
    // What the drawings lead to, as far as an object shows it.
    let mut known: HashMap<&str, HashMap<String, Rel>> = HashMap::new();
    for d in list {
        known.entry(&d.part).or_insert_with(|| rels(parts, &d.part));
    }
    for (n, d) in parts {
        if ["xl/theme/", "xl/media/", "xl/charts/", "xl/embeddings/", "xl/diagrams/"].iter().any(|f| n.starts_with(f)) || known.values().any(|k| k.values().any(|r| !r.outside && r.path == *n)) {
            p.insert(n.clone(), d.clone());
        }
    }
    let theme = p.keys().find(|k| k.starts_with("xl/theme/") && k.ends_with(".xml")).cloned();
    let rel = |id: &str, kind: &str, to: &str, outside: bool| format!("<Relationship Id=\"{}\" Type=\"{REL}/{kind}\" Target=\"{}{}\"{}/>", escape_attr(id), if outside { "" } else { "/" }, escape_attr(to), if outside { " TargetMode=\"External\"" } else { "" });
    let list_of = |s: String| format!("{DECL}<Relationships xmlns=\"{PACKAGE}\">{s}</Relationships>").into_bytes();
    let tree = |s: &str| format!("<p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/>{s}</p:spTree></p:cSld>");
    let ids: String = (0..list.len()).map(|i| format!("<p:sldId id=\"{}\" r:id=\"s{i}\"/>", 256 + i)).collect();
    p.insert("ppt/presentation.xml".into(), format!("{DECL}<p:presentation {NS}><p:sldMasterIdLst><p:sldMasterId id=\"2147483648\" r:id=\"m\"/></p:sldMasterIdLst><p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx=\"{0}\" cy=\"{0}\"/></p:presentation>", (640.0 * PX) as i64).into_bytes());
    p.insert("ppt/_rels/presentation.xml.rels".into(), list_of(rel("m", "slideMaster", "ppt/slideMasters/m.xml", false) + &(0..list.len()).map(|i| rel(&format!("s{i}"), "slide", &format!("ppt/slides/s{i}.xml"), false)).collect::<String>()));
    let same: String = ["accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"].iter().map(|n| format!(" {n}=\"{n}\"")).collect();
    p.insert("ppt/slideMasters/m.xml".into(), format!("{DECL}<p:sldMaster {NS}>{}<p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\"{same}/><p:sldLayoutIdLst><p:sldLayoutId id=\"2147483649\" r:id=\"l\"/></p:sldLayoutIdLst><p:txStyles><p:titleStyle/><p:bodyStyle/><p:otherStyle><a:lvl1pPr><a:defRPr sz=\"1100\"/></a:lvl1pPr></p:otherStyle></p:txStyles></p:sldMaster>", tree("")).into_bytes());
    p.insert("ppt/slideMasters/_rels/m.xml.rels".into(), list_of(rel("l", "slideLayout", "ppt/slideLayouts/l.xml", false) + &theme.map(|t| rel("t", "theme", &t, false)).unwrap_or_default()));
    p.insert("ppt/slideLayouts/l.xml".into(), format!("{DECL}<p:sldLayout {NS}>{}</p:sldLayout>", tree("")).into_bytes());
    p.insert("ppt/slideLayouts/_rels/l.xml.rels".into(), list_of(rel("m", "slideMaster", "ppt/slideMasters/m.xml", false)));
    for (i, d) in list.iter().enumerate() {
        let own: String = known[d.part.as_str()].iter().map(|(id, r)| rel(id, &r.kind, &r.path, r.outside)).collect();
        p.insert(format!("ppt/slides/s{i}.xml"), format!("{DECL}<p:sld {NS}>{}</p:sld>", tree(&d.xml)).into_bytes());
        p.insert(format!("ppt/slides/_rels/s{i}.xml.rels"), list_of(rel("lite-layout", "slideLayout", "ppt/slideLayouts/l.xml", false) + &own));
    }
    let mut pics = Pictures::new();
    done(pptx::read(&p, &mut pics)?, pics, list.len())
}

/// Every object of `list`, as `content.xml` has it, as the only one on a page.
pub fn from_ods(parts: &Parts, list: &[String]) -> Option<Floats> {
    let text = |n: &str| parts.get(n).and_then(|d| std::str::from_utf8(d).ok()).map(|s| s.trim_start_matches('\u{feff}'));
    let content = text("content.xml")?;
    let x = Xml::parse(content)?;
    let own = x.child(0, "office:automatic-styles").map_or("", |a| x.whole(a));
    let pages: String = list.iter().map(|o| format!("<draw:page draw:master-page-name=\"LiteFloat\">{o}</draw:page>")).collect();
    let mut p = parts.clone();
    p.insert("content.xml".into(), format!("{}{own}<office:body><office:presentation>{pages}</office:presentation></office:body></{}>", x.tag(0), x.name(0)).into_bytes());
    let bare = "<office:document-styles></office:document-styles>";
    let styles = text("styles.xml").unwrap_or(bare);
    let y = Xml::parse(styles)?;
    let cm = 640.0 * 2.54 / 96.0;
    let page = format!("<style:page-layout style:name=\"LiteFloat\"><style:page-layout-properties fo:page-width=\"{cm}cm\" fo:page-height=\"{cm}cm\"/></style:page-layout>");
    let master = "<office:master-styles><style:master-page style:name=\"LiteFloat\" style:page-layout-name=\"LiteFloat\"/></office:master-styles>";
    let kept: String = y.children(0).filter(|c| !matches!(y.name(*c), "office:automatic-styles" | "office:master-styles")).map(|c| y.whole(c)).collect();
    let auto = y.child(0, "office:automatic-styles").map_or("", |a| y.text(y.inner(a)));
    let head = y.tag(0).trim_end_matches('>').trim_end_matches('/');
    p.insert("styles.xml".into(), format!("{head}>{kept}<office:automatic-styles>{auto}{page}</office:automatic-styles>{master}</{}>", y.name(0)).into_bytes());
    let mut pics = Pictures::new();
    done(odp::read(&p, &mut pics)?, pics, list.len())
}

fn done(r: foreign::Read, pics: Pictures, n: usize) -> Option<Floats> {
    (r.slides.len() == n).then(|| Floats { st: State { theme: String::new(), slides: r.slides, design: Some(Arc::new(r.design)) }, pics: Arc::new(pics) })
}

/// The objects of a slide in one box: those on their side by the box they cover.
pub fn bounds(s: &DeckSlide) -> Option<[f64; 4]> {
    let b = s.elements.iter().map(covered);
    let b = b.reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])])?;
    Some([b[0], b[1], b[2] - b[0], b[3] - b[1]])
}

/// The box of one, from corner to corner.
pub fn covered(e: &Element) -> [f64; 4] {
    let b = [e.x.min(e.x + e.w), e.y.min(e.y + e.h), e.x.max(e.x + e.w), e.y.max(e.y + e.h)];
    if !sideways(e) {
        return b;
    }
    let (cx, cy, w, h) = ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0, b[2] - b[0], b[3] - b[1]);
    [cx - h / 2.0, cy - w / 2.0, cx + h / 2.0, cy + w / 2.0]
}

fn sideways(e: &Element) -> bool {
    e.more.as_ref().is_some_and(|m| (45.0..135.0).contains(&m.angle.rem_euclid(180.0)))
}

/// The slide with its objects in the box `to` instead of `was`.
fn stretched(s: &DeckSlide, was: [f64; 4], to: [f64; 4]) -> DeckSlide {
    let mut s = s.clone();
    let k = |i: usize| if was[i] > 0.5 { to[i] / was[i] } else { 1.0 };
    let (kx, ky) = (k(2), k(3));
    for e in &mut s.elements {
        let (kw, kh) = if sideways(e) { (ky, kx) } else { (kx, ky) };
        let (cx, cy) = (to[0] + (e.x + e.w / 2.0 - was[0]) * kx, to[1] + (e.y + e.h / 2.0 - was[1]) * ky);
        (e.w, e.h) = (e.w * kw, e.h * kh);
        (e.x, e.y) = (cx - e.w / 2.0, cy - e.h / 2.0);
    }
    s
}

impl Floats {
    /// Object `i` alone, in the box `to` from its anchor.
    fn only(&self, i: usize, to: [f64; 4]) -> Option<DeckSlide> {
        let s = self.st.slides.get(i)?;
        let was = bounds(s)?;
        let same = was.iter().zip(&to).all(|(a, b)| (a - b).abs() < 0.3);
        Some(if same { s.clone() } else { stretched(s, was, to) })
    }

    /// Paints object `i` in its box from the anchor, which is at (`x`, `y`), at the zoom `z`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, stage: &mut Stage, cv: &mut Canvas, text: &mut Text, i: usize, to: [f64; 4], (x, y): (f32, f32), z: f32) {
        let Some(s) = self.only(i, to) else { return };
        let st = State { theme: String::new(), slides: vec![s], design: self.st.design.clone() };
        paint::objects(stage, cv, text, &st, 0, &self.pics, (x, y, 640.0 * z, 640.0 * z), &Show::default());
    }

    fn converted(&self, which: &[(usize, [f64; 4])], to: Format) -> Option<(Parts, Vec<Lost>)> {
        let slides = which.iter().map(|(i, b)| self.only(*i, *b)).collect::<Option<Vec<_>>>()?;
        let st = State { theme: String::new(), slides, design: self.st.design.clone() };
        let (bytes, lost) = convert::convert(&st, &self.pics, "", to, &Parts::new()).ok()?;
        Some((keep::parts(&bytes)?, lost))
    }

    /// The objects `which` with the boxes they have from their anchors now.
    pub fn for_xlsx(&self, which: &[(usize, [f64; 4])]) -> Option<ForXlsx> {
        let (parts, lost) = self.converted(which, Format::Pptx)?;
        let mut out = ForXlsx { objects: Vec::new(), parts: Parts::new(), types: Vec::new(), defaults: Vec::new(), lost };
        let moved = |n: &str| n.strip_prefix("ppt/").map(|n| format!("{FOLDER}{n}"));
        let mut used: BTreeSet<String> = BTreeSet::new();
        let mut ids = FIRST;
        for (path, _) in pptx::slide_paths(&parts)? {
            let known = rels(&parts, &path);
            let s = std::str::from_utf8(parts.get(&path)?).ok()?;
            let x = Xml::parse(s)?;
            let tree = pptx::down(&x, 0, &["p:cSld", "p:spTree"])?;
            let mut list = Vec::new();
            for e in x.children(tree).filter(|e| !matches!(x.name(*e), "p:nvGrpSpPr" | "p:grpSpPr" | "p:extLst")) {
                let Some(f) = xfrm(&x, e) else { continue };
                let get = |n: &str, a: &str| x.child(f, n).and_then(|c| pptx::num(&x, c, a)).unwrap_or(0.0) / PX;
                let mut place = [get("a:off", "x"), get("a:off", "y"), get("a:ext", "cx"), get("a:ext", "cy")];
                if on_side(&x, f) {
                    let (w, h) = (place[2], place[3]);
                    place = [place[0] + (w - h) / 2.0, place[1] + (h - w) / 2.0, h, w];
                }
                let mut names = Vec::new();
                for c in std::iter::once(e).chain(x.inside(e)) {
                    for (_, v, _) in attrs(x.tag(c)).filter(|a| a.0.starts_with("r:")) {
                        let Some(r) = known.get(v) else { continue };
                        let mut r = r.clone();
                        if !r.outside {
                            used.insert(r.path.clone());
                            r.path = moved(&r.path).unwrap_or(r.path);
                        }
                        if !names.iter().any(|n: &(String, Rel)| n.0 == v) {
                            names.push((v.to_string(), r));
                        }
                    }
                }
                list.push(Made { xml: bare(&renamed(&x, e, "p", "xdr"), ids), place, rels: names });
            }
            ids += x.inside(tree).filter(|c| x.local(*c) == "cNvPr").filter_map(|c| x.attr(c, "id")?.parse::<u32>().ok()).max().unwrap_or(0);
            out.objects.push(list);
        }
        // What is named, and what that names.
        let mut todo: Vec<String> = used.iter().cloned().collect();
        while let Some(n) = todo.pop() {
            for r in rels(&parts, &n).into_values().filter(|r| !r.outside) {
                if used.insert(r.path.clone()) {
                    todo.push(r.path);
                }
            }
        }
        let types = std::str::from_utf8(parts.get("[Content_Types].xml")?).ok()?;
        let t = Xml::parse(types)?;
        for e in t.children(0) {
            let kind = t.attr(e, "ContentType").unwrap_or_default().into_owned();
            if let Some(n) = t.attr(e, "PartName").map(|n| n.trim_start_matches('/').to_string()).filter(|n| used.contains(n)) {
                out.types.push((moved(&n)?, kind));
            } else if let Some(ext) = t.attr(e, "Extension") {
                out.defaults.push((ext.into_owned(), kind));
            }
        }
        for n in &used {
            out.parts.insert(moved(n)?, parts.get(n)?.clone());
            if let Some(r) = parts.get(&rels_path(n)) {
                out.parts.insert(moved(&rels_path(n))?, r.clone());
            }
        }
        Some(out)
    }

    pub fn for_ods(&self, which: &[(usize, [f64; 4])]) -> Option<ForOds> {
        let (parts, lost) = self.converted(which, Format::Odp)?;
        let text = |n: &str| parts.get(n).and_then(|d| std::str::from_utf8(d).ok());
        let (x, y) = (Xml::parse(text("content.xml")?)?, Xml::parse(text("styles.xml")?)?);
        // The styles by their names.
        let mut defs: BTreeMap<String, (String, bool)> = BTreeMap::new();
        for (x, group, named) in [(&y, "office:styles", true), (&x, "office:automatic-styles", false)] {
            for c in x.child(0, group).into_iter().flat_map(|g| x.children(g)) {
                if let Some(n) = x.attr(c, "style:name").or_else(|| x.attr(c, "draw:name")) {
                    defs.insert(n.into_owned(), (x.whole(c).to_string(), named));
                }
            }
        }
        let mut out = ForOds { objects: Vec::new(), own: String::new(), named: String::new(), parts: Parts::new(), types: Vec::new(), lost };
        let mut used: BTreeSet<String> = BTreeSet::new();
        let mut todo = Vec::new();
        for page in odp::pages(&x) {
            let s: String = x.children(page).filter(|c| (x.name(*c).starts_with("draw:") || x.name(*c).starts_with("dr3d:")) && x.name(*c) != "draw:layer-set").map(|c| x.whole(c)).collect();
            todo.extend(refs(&s));
            out.objects.push(restyled(&format!("<o>{s}</o>"))?.strip_prefix("<o>")?.strip_suffix("</o>")?.to_string());
        }
        while let Some(n) = todo.pop() {
            let Some((def, named)) = defs.get(&n) else { continue };
            if used.insert(n) {
                todo.extend(refs(def));
                let def = named_anew(&restyled(def)?)?;
                if *named { &mut out.named } else { &mut out.own }.push_str(&def);
            }
        }
        // The files the objects show, under names of their own.
        let dirs: BTreeSet<&str> = parts.keys().filter_map(|k| k.split_once('/')).map(|p| p.0).filter(|d| !matches!(*d, "META-INF" | "Pictures" | "Thumbnails" | "Configurations2")).collect();
        for o in &mut out.objects {
            for d in &dirs {
                *o = o.replace(&format!("\"./{d}\""), &format!("\"./Float {d}\"")).replace(&format!("\"{d}\""), &format!("\"Float {d}\"")).replace(&format!("\"./{d}/"), &format!("\"./Float {d}/"));
            }
        }
        let moved = |n: &str| if n.split_once('/').is_some_and(|p| dirs.contains(p.0)) { format!("Float {n}") } else { n.to_string() };
        out.parts.extend(parts.iter().filter(|(n, _)| n.contains('/') && !n.starts_with("META-INF/") && !n.starts_with("Thumbnails/")).map(|(n, d)| (moved(n), d.clone())));
        let m = Xml::parse(text("META-INF/manifest.xml")?)?;
        for e in m.named("manifest:file-entry") {
            let Some(n) = m.attr(e, "manifest:full-path").filter(|n| n.contains('/') && n.len() > 1) else { continue };
            out.types.push((moved(&n), m.attr(e, "manifest:media-type").unwrap_or_default().into_owned()));
        }
        Some(out)
    }
}

/// Objects written into a drawing have numbers from here on: it may have charts already.
const FIRST: u32 = 1000;

/// An object without what only one on a slide has, its numbers counted from `ids`.
fn bare(xml: &str, ids: u32) -> String {
    let Some(x) = Xml::parse(xml) else { return xml.into() };
    let mut ed = Edits::default();
    for e in 0..x.els.len() {
        if x.name(e) == "xdr:nvPr" {
            ed.put(x.range(e).0, x.range(e).1, "");
        } else if matches!(x.local(e), "cNvPr" | "stCxn" | "endCxn") {
            if let Some(n) = x.attr(e, "id").and_then(|v| v.parse::<u32>().ok()) {
                ed.put(x.els[e].open.0, x.els[e].open.1, set_attr(x.tag(e), "id", Some(&(ids + n).to_string())));
            }
        }
    }
    ed.apply(xml).unwrap_or_else(|| xml.into())
}

fn is_ref(name: &str) -> bool {
    name.ends_with("style-name") || matches!(name, "draw:fill-gradient-name" | "draw:fill-hatch-name" | "draw:fill-image-name" | "draw:opacity-name" | "draw:stroke-dash" | "draw:marker-start" | "draw:marker-end")
}

/// The styles `xml` names.
fn refs(xml: &str) -> Vec<String> {
    let whole = format!("<o>{xml}</o>");
    let Some(x) = Xml::parse(&whole) else { return Vec::new() };
    (0..x.els.len()).flat_map(|e| attrs(x.tag(e)).filter(|a| is_ref(a.0) && !a.1.is_empty()).map(|a| unescape(a.1).into_owned()).collect::<Vec<_>>()).collect()
}

/// The same with the names its styles get in the workbook.
fn restyled(xml: &str) -> Option<String> {
    let x = Xml::parse(xml)?;
    let mut ed = Edits::default();
    for e in 0..x.els.len() {
        let mut tag = x.tag(e).to_string();
        for (n, v, _) in attrs(x.tag(e)).filter(|a| is_ref(a.0) && !a.1.is_empty()) {
            tag = set_attr(&tag, n, Some(&format!("LiteF{}", unescape(v))));
        }
        if tag != x.tag(e) {
            ed.put(x.els[e].open.0, x.els[e].open.1, tag);
        }
    }
    ed.apply(xml)
}

/// A style with the name it gets there.
fn named_anew(xml: &str) -> Option<String> {
    let x = Xml::parse(xml)?;
    let name = if x.attr(0, "style:name").is_some() { "style:name" } else { "draw:name" };
    let tag = set_attr(x.tag(0), name, Some(&format!("LiteF{}", x.attr(0, name)?)));
    let mut ed = Edits::default();
    ed.put(x.els[0].open.0, x.els[0].open.1, tag);
    ed.apply(xml)
}

/// What of `a` does not show in `b` the same way: for tests of what was written.
pub fn told((a, i): (&Floats, usize), (b, j): (&Floats, usize)) -> Option<String> {
    let (s, t) = (a.st.slides.get(i)?, b.st.slides.get(j)?);
    // Wherever they are.
    let flat = |s: &DeckSlide| {
        let b = bounds(s).unwrap_or_default();
        stretched(s, b, [0.0, 0.0, b[2], b[3]]).elements.iter().flat_map(parts_of).collect::<Vec<_>>()
    };
    let (s, t) = (flat(s), flat(t));
    if s.len() != t.len() {
        return Some(format!("{} objects for {}", t.len(), s.len()));
    }
    s.iter().zip(&t).find_map(|(e, f)| foreign::save_pptx::told_object(e, f, &a.pics, &b.pics))
}

fn parts_of(e: &Element) -> Vec<Element> {
    match e.more.as_deref() {
        Some(More { parts, .. }) if !parts.is_empty() => parts.iter().flat_map(parts_of).collect(),
        _ => vec![e.clone()],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPE: &str = r#"<xdr:sp macro="" xmlns:xdr="x" xmlns:a="a"><xdr:nvSpPr><xdr:cNvPr id="2" name="Box"/><xdr:cNvSpPr/></xdr:nvSpPr><xdr:spPr><a:xfrm><a:off x="1" y="2"/><a:ext cx="3" cy="4"/></a:xfrm><a:prstGeom prst="roundRect"><a:avLst/></a:prstGeom><a:solidFill><a:srgbClr val="FF8800"/></a:solidFill><a:ln w="19050"><a:solidFill><a:srgbClr val="112233"/></a:solidFill></a:ln></xdr:spPr><xdr:txBody><a:bodyPr anchor="ctr"/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="1200" b="1"/><a:t>On the sheet</a:t></a:r></a:p></xdr:txBody></xdr:sp>"#;

    const BOX: [f64; 4] = [4.0, 6.0, 120.0, 60.0];

    fn read() -> Floats {
        let x = Xml::parse(SHAPE).unwrap();
        let xml = placed(&renamed(&x, 0, "xdr", "p"), [4.0, 6.0, 120.0, 60.0]);
        from_xlsx(&Parts::new(), &[Drawn { part: "xl/drawings/drawing1.xml".into(), xml }]).unwrap()
    }

    #[test]
    fn a_shape_of_a_sheet_is_an_object() {
        let f = read();
        assert_eq!(bounds(&f.st.slides[0]), Some(BOX));
        let m = f.st.slides[0].elements[0].more.as_deref().unwrap();
        assert_eq!(m.body.as_ref().unwrap().text(), "On the sheet");
        assert_eq!(m.fill.color(), Some([0xff, 0x88, 0, 255]));
        assert!((m.body.as_ref().unwrap().look_at(0).size - 16.0).abs() < 0.01);
    }

    #[test]
    fn it_goes_into_both_formats_and_comes_back() {
        let f = read();
        let made = f.for_xlsx(&[(0, BOX)]).unwrap();
        let o = &made.objects[0][0];
        assert_eq!(o.place, BOX);
        assert!(o.xml.starts_with("<xdr:sp") && !o.xml.contains("<p:") && !o.xml.contains("nvPr/>"), "{}", o.xml);
        let x = Xml::parse(&o.xml).unwrap();
        let back = from_xlsx(&Parts::new(), &[Drawn { part: String::new(), xml: renamed(&x, 0, "xdr", "p") }]).unwrap();
        assert_eq!(told((&f, 0), (&back, 0)), None);

        let made = f.for_ods(&[(0, BOX)]).unwrap();
        assert!(made.lost.is_empty(), "{:?}", made.lost);
        let content = format!("<office:document-content><office:automatic-styles>{}</office:automatic-styles></office:document-content>", made.own);
        let styles = format!("<office:document-styles><office:styles>{}</office:styles></office:document-styles>", made.named);
        let parts: Parts = [("content.xml", content), ("styles.xml", styles)].into_iter().map(|(n, s)| (n.to_string(), s.into_bytes())).collect();
        let back = from_ods(&parts, &made.objects).unwrap();
        assert_eq!(told((&f, 0), (&back, 0)), None);
    }

    #[test]
    fn a_picture_the_file_only_leads_to_goes_over_as_that() {
        let frame = r#"<draw:frame svg:width="3cm" svg:height="2cm" svg:x="1cm" svg:y="1cm"><draw:image xlink:href="../near/leaf.jpg" xlink:type="simple"/></draw:frame>"#;
        let parts: Parts = [("content.xml", "<office:document-content><office:automatic-styles/></office:document-content>"), ("styles.xml", "<office:document-styles/>")].into_iter().map(|(n, s)| (n.to_string(), s.as_bytes().to_vec())).collect();
        let f = from_ods(&parts, &[frame.into()]).unwrap();
        let b = bounds(&f.st.slides[0]).unwrap();
        let made = f.for_xlsx(&[(0, b)]).unwrap();
        assert!(made.lost.is_empty(), "{:?}", made.lost);
        let o = &made.objects[0][0];
        assert!(o.xml.contains(" r:link=\""), "{}", o.xml);
        assert!(o.rels.iter().any(|r| r.1.outside && r.1.path == "near/leaf.jpg"), "{:?}", o.rels);
        let made = f.for_ods(&[(0, b)]).unwrap();
        assert!(made.objects[0].contains("xlink:href=\"../near/leaf.jpg\""), "{}", made.objects[0]);
    }

    #[test]
    fn groups_are_as_big_as_what_shows_of_them() {
        let one = |x: f64, y: f64, angle: f32| Element { x, y, w: 40.0, h: 10.0, more: Some(std::sync::Arc::new(More { angle, ..Default::default() })), ..Default::default() };
        assert_eq!(covered(&one(0.0, 0.0, 30.0)), [0.0, 0.0, 40.0, 10.0]);
        assert_eq!(covered(&one(0.0, 0.0, 75.0)), [15.0, -15.0, 25.0, 25.0]);
    }

    #[test]
    fn it_follows_its_cells() {
        let f = read();
        let s = f.only(0, [4.0, 6.0, 240.0, 30.0]).unwrap();
        assert_eq!(bounds(&s), Some([4.0, 6.0, 240.0, 30.0]));
    }

    #[test]
    fn one_on_its_side_has_the_box_it_covers() {
        let s = placed(r#"<p:pic><p:spPr><a:xfrm rot="5400000"><a:off x="0" y="0"/><a:ext cx="1" cy="1"/></a:xfrm></p:spPr></p:pic>"#, [0.0, 0.0, 20.0, 60.0]);
        assert!(s.contains(&format!("<a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/>", -20 * 9525, 20 * 9525, 60 * 9525, 20 * 9525)), "{s}");
        assert!(placed("<p:sp><p:spPr/></p:sp>", [0.0, 0.0, 1.0, 1.0]).contains("<p:spPr><a:xfrm>"));
    }
}
