//! Decks other programs made: read with all they show, and saved by changing only what
//! was changed in the file as it was opened.
//!
//! - [`pptx`] and [`odp`] read a file into [`lite_impress_core::foreign`]'s types;
//! - [`save_pptx`] and [`save_odp`] put the changes of a deck into its file.

pub mod bit;
pub mod charts;
pub mod convert;
pub mod diagram;
pub mod edit;
pub mod odp;
pub mod paint;
pub mod pptx;
pub mod save_odp;
pub mod save_pptx;
pub mod timing;
pub mod change;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use lite_impress_core::foreign::{Design, Face, SlideMore};
use lite_impress_core::model::DeckSlide;
use lite_impress_core::package::{self, Picture};
use lite_office::xml::{unescape, Xml};

use crate::deck::Pictures;

pub type Parts = BTreeMap<String, Vec<u8>>;

pub struct Read {
    pub design: Design,
    pub slides: Vec<DeckSlide>,
}

/// A relationship of a part.
#[derive(Clone, Debug, PartialEq)]
pub struct Rel {
    /// The last word of its type: `image`, `slideLayout`.
    pub kind: String,
    /// The part it leads to, or an address outside of the file.
    pub path: String,
    pub outside: bool,
}

/// Where the relationships of a part are.
pub fn rels_path(part: &str) -> String {
    let (dir, name) = part.rsplit_once('/').unwrap_or(("", part));
    format!("{dir}{}_rels/{name}.rels", if dir.is_empty() { "" } else { "/" })
}

pub fn rels(parts: &Parts, part: &str) -> HashMap<String, Rel> {
    let Some(x) = parts.get(&rels_path(part)).and_then(|d| std::str::from_utf8(d).ok()).and_then(Xml::parse) else { return HashMap::new() };
    let dir = part.rsplit_once('/').map_or("", |p| p.0);
    (0..x.els.len())
        .filter(|e| x.local(*e) == "Relationship")
        .filter_map(|e| {
            let target = x.attr(e, "Target")?;
            let outside = x.attr(e, "TargetMode").is_some_and(|m| m == "External");
            let kind = x.attr(e, "Type")?.rsplit('/').next()?.to_string();
            Some((x.attr(e, "Id")?.into_owned(), Rel { kind, path: if outside { target.into_owned() } else { resolve(dir, &target) }, outside }))
        })
        .collect()
}

/// Whether a path leads out of the package: an address, or a file beside it.
pub fn beyond(path: &str) -> bool {
    path.contains("://") || path.starts_with("../") || path.starts_with('/')
}

impl Rel {
    /// The path, or where a file outside is: `../` before one beside the document.
    pub fn place(&self) -> String {
        let far = beyond(&self.path) || self.path.contains(':') || self.path.contains('\\');
        match (self.outside, far) {
            (true, false) => format!("../{}", self.path),
            (true, true) if !beyond(&self.path) => format!("file:///{}", self.path.trim_start_matches("file:").replace('\\', "/").trim_start_matches('/')),
            _ => self.path.clone(),
        }
    }
}

/// A path from a folder of the package.
pub fn resolve(dir: &str, target: &str) -> String {
    if let Some(t) = target.strip_prefix('/') {
        return t.to_string();
    }
    let mut v: Vec<&str> = dir.split('/').filter(|s| !s.is_empty()).collect();
    for s in target.split('/') {
        match s {
            ".." => drop(v.pop()),
            "." | "" => {}
            s => v.push(s),
        }
    }
    v.join("/")
}

/// Takes a picture of the file into the deck: its id. The same part is taken once.
pub fn media(parts: &Parts, rel: &Rel, pics: &mut Pictures) -> Option<String> {
    let id = format!("m{:016x}", rel.path.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01b3)));
    if rel.outside {
        if rel.path.is_empty() || rel.path.len() > 4096 || rel.path.starts_with("data:") {
            return None;
        }
        pics.entry(id.clone()).or_insert_with(|| Picture { bytes: rel.path.clone().into_bytes(), mime: package::LINKED.into(), width: 0, height: 0 });
    } else if !pics.contains_key(&id) {
        let bytes = parts.get(&rel.path)?.clone();
        let p = package::picture_from_bytes(bytes.clone()).ok().or_else(|| drawing(&bytes)).unwrap_or(Picture { mime: package::sniff_mime(&bytes).unwrap_or("application/octet-stream").into(), bytes, width: 0, height: 0 });
        pics.insert(id.clone(), p);
    }
    Some(id)
}

/// Where a picture is that a file only leads to.
pub fn linked(p: &Picture) -> Option<&str> {
    std::str::from_utf8(&p.bytes).ok().filter(|_| p.mime == package::LINKED)
}

/// A picture made of commands (SVG, WMF, EMF, SVM), with its size at 96 dots an inch.
fn drawing(bytes: &[u8]) -> Option<Picture> {
    let (mime, w, h) = match lite_office::metafile::size(bytes) {
        Some((w, h)) => (package::DRAWING, w / 0.75, h / 0.75),
        None => {
            let head = &bytes[..bytes.len().min(4096)];
            if !head.windows(4).any(|w| w == b"<svg") && !head.starts_with(&[0x1f, 0x8b]) {
                return None;
            }
            let (w, h) = lite_ui::image::svg_size(bytes)?;
            ("image/svg+xml", f64::from(w), f64::from(h))
        }
    };
    let dots = |v: f64| v.round().clamp(1.0, 65_535.0) as u32;
    Some(Picture { bytes: bytes.to_vec(), mime: mime.into(), width: dots(w), height: dots(h) })
}

/// Such a picture over `w` by `h` pixels.
pub fn drawn(p: &Picture, w: u32, h: u32) -> Option<image::DynamicImage> {
    let pm = if p.mime == package::DRAWING { lite_ui::image::svg(lite_office::metafile::to_svg(&p.bytes)?.as_bytes(), w, h)? } else { lite_ui::image::svg(&p.bytes, w, h)? };
    let mut data = pm.take();
    for p in data.chunks_exact_mut(4).filter(|p| p[3] != 0 && p[3] != 255) {
        let a = u32::from(p[3]);
        for v in &mut p[..3] {
            *v = (u32::from(*v) * 255 / a).min(255) as u8;
        }
    }
    Some(image::RgbaImage::from_raw(w, h, data)?.into())
}

/// The face that stands for a font, and how wide that font runs against ours.
pub fn font(name: &str) -> (Face, f32) {
    let n = name.to_ascii_lowercase();
    let has = |v: &[&str]| v.iter().any(|w| n.contains(w));
    if has(&["courier", "consolas", "mono", "menlo", "lucida console", "source code"]) {
        return (Face::Mono, 1.0);
    }
    let serif = has(&["times", "georgia", "garamond", "cambria", "serif", "palatino", "bookman", "century school", "baskerville", "constantia", "liberation serif", "minion", "rockwell", "didot", "bodoni", "roman"]) && !has(&["sans"]);
    let wide = if has(&["narrow", "condensed", "impact", "gill sans mt condensed", "haettenschweiler"]) {
        0.82
    } else if has(&["calibri", "carlito", "garamond", "corbel", "candara", "gill sans", "times", "liberation serif"]) {
        0.92
    } else if has(&["verdana", "dejavu sans", "bookman"]) {
        1.1
    } else if has(&["arial", "helvetica", "liberation sans", "tahoma", "segoe"]) {
        1.02
    } else {
        1.0
    };
    (if serif { Face::Serif } else { Face::Sans }, wide)
}

/// A bullet of a symbol font as the sign everyone has.
pub fn symbol(s: &str, font: &str) -> String {
    let f = font.to_ascii_lowercase();
    if !(f.contains("wingdings") || f.contains("symbol") || f.contains("webdings") || s.chars().any(|c| ('\u{f000}'..='\u{f0ff}').contains(&c))) {
        return s.to_string();
    }
    s.chars()
        .map(|c| {
            // A sign of its own, not a place in the font.
            if c > '\u{ff}' && !('\u{e000}'..='\u{f8ff}').contains(&c) {
                return c;
            }
            let k = if ('\u{f000}'..='\u{f0ff}').contains(&c) { (c as u32 - 0xf000) as u8 as char } else { c };
            match k {
                '\u{a7}' | 'n' => '\u{25aa}',
                '\u{d8}' => '\u{27a2}',
                '\u{fc}' => '\u{2713}',
                'v' => '\u{2756}',
                'q' | '\u{a8}' => '\u{25a1}',
                'u' => '\u{25c6}',
                '\u{e0}' | '\u{e8}' => '\u{2192}',
                '-' => '\u{2013}',
                'o' => '\u{25cb}',
                _ => '\u{2022}',
            }
        })
        .collect()
}

/// A slide with nothing on it that stands on layout `look`.
pub fn blank(src: usize, look: usize) -> DeckSlide {
    let mut s = DeckSlide::blank();
    s.base.layout = "blank".into();
    s.more = Some(Arc::new(SlideMore { src, look, shapes: true, ..SlideMore::default() }));
    s
}

/// The id an object has on its slide; `e` may be what holds it.
pub fn shape_id(x: &Xml, e: usize) -> Option<String> {
    x.inside(e).find(|c| x.local(*c) == "cNvPr").and_then(|c| x.attr(c, "id")).map(|i| i.into_owned())
}

/// The letters inside an element, entities read.
pub fn letters(x: &Xml, e: usize) -> String {
    let mut out = String::new();
    let mut rest = x.text(x.inner(e));
    while let Some(i) = rest.find('<') {
        out.push_str(&unescape(&rest[..i]));
        rest = rest[i..].find('>').map_or("", |j| &rest[i + j + 1..]);
    }
    out.push_str(&unescape(rest));
    out
}

/// x' = a x + c y + e, y' = b x + d y + f: from the places a file gives to the page.
#[derive(Clone, Debug, PartialEq)]
pub struct Affine(pub [f64; 6]);

impl Affine {
    pub fn at(&self, x: f64, y: f64) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    /// `self` after `o`.
    fn after(&self, o: &[f64; 6]) -> Affine {
        let [a, b, c, d, _, _] = self.0;
        let (e, f) = self.at(o[4], o[5]);
        Affine([a * o[0] + c * o[1], b * o[0] + d * o[1], a * o[2] + c * o[3], b * o[2] + d * o[3], e, f])
    }

    pub fn inverse(&self) -> Affine {
        let [a, b, c, d, e, f] = self.0;
        let k = a * d - b * c;
        let k = if k.abs() < 1e-18 { 1.0 } else { k };
        Affine([d / k, -b / k, -c / k, a / k, (c * f - d * e) / k, (b * e - a * f) / k])
    }

    /// What holds inside a group at `b` whose own coordinates are `c`.
    pub fn group(&self, b: [f64; 4], c: [f64; 4], rot: f64, flip: (bool, bool)) -> Affine {
        let k = |to: f64, from: f64| if from.abs() > 1e-9 { to / from } else { 1.0 };
        let (sx, sy) = (k(b[2], c[2]), k(b[3], c[3]));
        let (mx, my) = (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0);
        let (sn, cs) = rot.to_radians().sin_cos();
        let (fx, fy) = (if flip.0 { -1.0 } else { 1.0 }, if flip.1 { -1.0 } else { 1.0 });
        // Scaled around its own middle, mirrored, turned, then put in its place.
        let (cx, cy) = (c[0] + c[2] / 2.0, c[1] + c[3] / 2.0);
        let m = [cs * fx * sx, sn * fx * sx, -sn * fy * sy, cs * fy * sy];
        self.after(&[m[0], m[1], m[2], m[3], mx - m[0] * cx - m[2] * cy, my - m[1] * cx - m[3] * cy])
    }

    /// Its scale along both axes, its turn in degrees and whether it mirrors.
    fn parts(&self) -> (f64, f64, f64, bool) {
        let [a, b, c, d, _, _] = self.0;
        let mirrored = a * d - b * c < 0.0;
        let turn = if mirrored { (-b).atan2(-a) } else { b.atan2(a) }.to_degrees();
        (a.hypot(b), c.hypot(d), turn, mirrored)
    }

    /// An object of the file on the page: its box before turning, its turn, its mirroring.
    pub fn place(&self, b: [f64; 4], rot: f64, flip: (bool, bool)) -> ([f64; 4], f64, (bool, bool)) {
        let (mut sx, mut sy, turn, mirrored) = self.parts();
        if sideways(rot) {
            (sx, sy) = (sy, sx);
        }
        let (cx, cy) = self.at(b[0] + b[2] / 2.0, b[1] + b[3] / 2.0);
        let (w, h) = (b[2] * sx, b[3] * sy);
        let angle = if mirrored { turn - rot } else { turn + rot };
        ([cx - w / 2.0, cy - h / 2.0, w, h], angle.rem_euclid(360.0), (flip.0 ^ mirrored, flip.1))
    }

    /// The way back from [`Affine::place`].
    pub fn unplace(&self, r: [f64; 4], angle: f64, flip: (bool, bool)) -> ([f64; 4], f64, (bool, bool)) {
        let (mut sx, mut sy, turn, mirrored) = self.parts();
        let rot = if mirrored { turn - angle } else { angle - turn }.rem_euclid(360.0);
        if sideways(rot) {
            (sx, sy) = (sy, sx);
        }
        let (cx, cy) = self.inverse().at(r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        let (w, h) = (r[2] / sx.max(1e-12), r[3] / sy.max(1e-12));
        ([cx - w / 2.0, cy - h / 2.0, w, h], rot, (flip.0 ^ mirrored, flip.1))
    }
}

/// Turned so far that a group scales its width by its height.
fn sideways(rot: f64) -> bool {
    let r = rot.rem_euclid(180.0);
    (45.0..135.0).contains(&r)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_go_there_and_back() {
        let page = Affine([0.5, 0.0, 0.0, 0.5, 0.0, 0.0]);
        let g = page.group([100.0, 100.0, 200.0, 100.0], [0.0, 0.0, 400.0, 400.0], 0.0, (false, false));
        let (r, a, f) = g.place([0.0, 0.0, 200.0, 200.0], 0.0, (false, false));
        assert_eq!((r, a, f), ([50.0, 50.0, 50.0, 25.0], 0.0, (false, false)));
        for (rot, flip) in [(0.0, (false, false)), (30.0, (true, false)), (200.0, (false, true)), (90.0, (true, true))] {
            let g = page.group([100.0, 100.0, 200.0, 100.0], [10.0, 0.0, 400.0, 300.0], rot, flip);
            for (own, mine) in [(0.0, (false, false)), (75.0, (true, false)), (350.0, (false, true))] {
                let b = [20.0, 40.0, 100.0, 60.0];
                let (r, a, f) = g.place(b, own, mine);
                let (q, o, m) = g.unplace(r, a, f);
                assert!(q.iter().zip(&b).all(|(x, y)| (x - y).abs() < 1e-6) && ((o - own + 180.0).rem_euclid(360.0) - 180.0).abs() < 1e-6 && m == mine, "{rot} {flip:?} {own}: {q:?} {o}");
            }
        }
        // A group mirrored across: what was left is right.
        let g = page.group([0.0, 0.0, 100.0, 100.0], [0.0, 0.0, 100.0, 100.0], 0.0, (true, false));
        let (r, a, f) = g.place([0.0, 0.0, 20.0, 20.0], 0.0, (false, false));
        assert!((r[0] - 40.0).abs() < 1e-9 && a.abs() < 1e-9 && f == (true, false), "{r:?} {a}");
    }

    #[test]
    fn relationships() {
        assert_eq!(rels_path("ppt/slides/slide1.xml"), "ppt/slides/_rels/slide1.xml.rels");
        assert_eq!(resolve("ppt/slides", "../media/a.png"), "ppt/media/a.png");
        assert_eq!(symbol("\u{a7}", "Wingdings"), "\u{25aa}");
        assert_eq!(symbol("\u{2022}", "Arial"), "\u{2022}");
        assert_eq!(symbol("\u{25cf}\u{e00c}", "OpenSymbol"), "\u{25cf}\u{2022}");
        assert_eq!(font("Calibri").0, Face::Sans);
        assert_eq!(font("Times New Roman").0, Face::Serif);
    }

    #[test]
    fn letters_of_an_element() {
        let x = Xml::parse("<p>a<s/>b<t>c&amp;<u>d</u>e</t>f</p>").unwrap();
        assert_eq!(letters(&x, 0), "abc&def");
    }
}
