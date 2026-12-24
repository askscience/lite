//! A deck of another program in the other format: its design becomes the masters or the
//! layouts of an empty file, and every object is written there as a new one. What goes
//! over is what the slides hold: text with its looks, shapes, pictures, tables, charts
//! with their values, films, links, steps, notes and remarks.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use lite_impress_core::foreign::*;
use lite_impress_core::geometry::{Cmd, Outline, Shape};
use lite_impress_core::model::{DeckSlide, Element};
use lite_impress_core::package::{Picture, DRAWING};
use lite_office::keep::{self, Lost};
use lite_office::xml::Xml;

use super::paint::{footed, frame, outline, rails, text_box};
use super::{beyond as beyond_file, change, drawn, odp, pptx, save_odp, save_pptx, timing, Parts};
use crate::deck::{Format, Pictures, State};

/// Longest side of a drawing that becomes a picture of dots.
const SIDE: u32 = 2400;

struct Way<'a> {
    to: Format,
    unit: f64,
    /// Where the slides a link names are now.
    slides: HashMap<String, usize>,
    pics: &'a mut Pictures,
    films: &'a Parts,
    groups: usize,
    lost: Vec<Lost>,
}

/// The deck `st` as a file of the format `to`; `from` is the package it was read from.
pub fn convert(st: &State, pics: &Pictures, title: &str, to: Format, from: &Parts) -> Result<(Vec<u8>, Vec<Lost>), String> {
    let fail = || "the presentation could not be put together".to_string();
    let old = st.design.as_deref().ok_or_else(fail)?;
    let mut pics: Pictures = pics.iter().map(|(k, p)| (k.clone(), picture(p, to))).collect();
    let points = if to == Format::Pptx { pptx::PT } else { odp::PT };
    // As large as it was, within what the format takes.
    let inches = 640.0 / old.point / 72.0;
    let inches = if to == Format::Pptx { inches.clamp(1.0, 56.0).min(56.0 * 640.0 / old.height.max(1.0)) } else { inches };
    let unit = 640.0 / (inches * 72.0 * points);
    let mut design = Design { unit, point: points * unit, ..old.clone() };
    let mut w = Way { to, unit: old.unit, slides: slides(st, from), pics: &mut pics, films: from, groups: 0, lost: Vec::new() };
    for l in &mut design.looks {
        l.shapes = l.shapes.iter().filter(|e| foot(e).is_none()).flat_map(|e| w.object(e)).map(|e| e.0).collect();
        l.holders = l.holders.iter().map(|e| fresh(e, None)).collect();
        if to == Format::Odp {
            l.holders.iter_mut().for_each(lengths);
        }
        w.paint(&mut l.ground);
    }
    let made: Vec<DeckSlide> = st.slides.iter().enumerate().map(|(i, s)| w.slide(st, i, s)).collect();
    let mut lost = std::mem::take(&mut w.lost);
    let new = State { theme: st.theme.clone(), slides: made, design: Some(Arc::new(design)) };
    let template = if to == Format::Pptx { save_pptx::template(&new, &pics, title, from) } else { save_odp::template(&new, &pics, title, from) }.ok_or_else(fail)?;
    let file = keep::write_package(&template).ok_or_else(fail)?;
    let mut none = Pictures::new();
    let read = if to == Format::Pptx { pptx::read(&template, &mut none) } else { odp::read(&template, &mut none) }.ok_or_else(fail)?;
    let design = Some(Arc::new(read.design));
    let base = State { theme: st.theme.clone(), slides: Vec::new(), design: design.clone() };
    let now = State { design, ..new };
    let save = if to == Format::Pptx { save_pptx::save_with } else { save_odp::save_with };
    let (bytes, left) = save(&file, &template, &base, &now, &pics, Some(from))?;
    lost.extend(left.iter().map(|l| if l.2.contains("text") { Lost::Text } else { Lost::Formatting }));
    lost.extend(beyond(from));
    lost.sort();
    lost.dedup();
    if std::env::var_os("LITE_SPLICE_TRACE").is_some() {
        left.iter().for_each(|l| eprintln!("converted: {l:?}"));
    }
    Ok((bytes, lost))
}

/// What a deck has that the other format takes in part or not at all.
fn beyond(from: &Parts) -> Vec<Lost> {
    let mut out = Vec::new();
    if from.keys().any(|k| k.ends_with("vbaProject.bin") || k.starts_with("Basic/")) {
        out.push(Lost::Macros);
    }
    out
}

/// The slides by what links call them, as they stand now.
fn slides(st: &State, from: &Parts) -> HashMap<String, usize> {
    let names: Vec<String> = match pptx::slide_paths(from) {
        Some(v) => v.into_iter().map(|p| p.0).collect(),
        None => {
            let x = from.get("content.xml").and_then(|d| std::str::from_utf8(d).ok()).and_then(|s| Xml::parse(s.trim_start_matches('\u{feff}')));
            x.map(|x| odp::pages(&x).into_iter().map(|p| x.attr(p, "draw:name").unwrap_or_default().into_owned()).collect()).unwrap_or_default()
        }
    };
    names.into_iter().enumerate().filter_map(|(n, name)| Some((name, st.slides.iter().position(|s| s.more.as_ref().is_some_and(|m| m.src == n))?))).collect()
}

/// A picture as the format can show it.
fn picture(p: &Picture, to: Format) -> Picture {
    let mut p = p.clone();
    let kind = if p.mime != DRAWING {
        p.mime.as_str()
    } else if p.bytes.starts_with(b"VCLMTF") {
        "image/x-svm"
    } else if p.bytes.get(40..44) == Some(b" EMF") {
        "image/x-emf"
    } else if p.bytes.starts_with(&[0x1f, 0x8b]) {
        "image/x-packed"
    } else {
        "image/x-wmf"
    };
    if to == Format::Pptx && matches!(kind, "image/svg+xml" | "image/x-svm" | "image/x-packed") {
        let k = f64::from(SIDE) / f64::from(p.width.max(p.height).max(1));
        let side = |v: u32| (f64::from(v) * k).round().clamp(1.0, f64::from(SIDE)) as u32;
        let (w, h) = (side(p.width), side(p.height));
        let mut out = std::io::Cursor::new(Vec::new());
        if drawn(&p, w, h).is_some_and(|i| i.write_to(&mut out, image::ImageFormat::Png).is_ok()) {
            return Picture { bytes: out.into_inner(), mime: "image/png".into(), width: w, height: h };
        }
    }
    p.mime = kind.to_string();
    p
}

/// Which footer of the master an object is: the text, the date or the number.
fn foot(e: &Element) -> Option<usize> {
    let h = e.more.as_ref()?.holder.as_ref()?;
    ["ftr", "dt", "sldNum"].iter().position(|k| *k == h.0)
}

/// `e` as if it was made here, filling the place `holder`.
fn fresh(e: &Element, holder: Option<(String, String)>) -> Element {
    let mut e = e.clone();
    if let Some(m) = &mut e.more {
        let m = Arc::make_mut(m);
        (m.src, m.slide, m.unit, m.group, m.follows) = (NEW, NEW, NEW, None, false);
        if let Some(h) = holder {
            m.holder = Some(h);
        }
        m.hint &= m.holder.is_some();
        let cells = m.table.iter_mut().flat_map(|t| {
            t.style = None;
            t.cells.iter_mut().flatten()
        });
        let bodies = cells.map(|c| {
            (c.src, c.like) = (NEW, NEW);
            &mut c.body
        });
        for p in bodies.chain(m.body.iter_mut()).flat_map(|b| &mut b.paras) {
            // Letters without a font are drawn with this one, and say so in the new file.
            for k in p.runs.iter_mut().map(|r| &mut r.look).chain([&mut p.end]).filter(|k| k.font.is_empty()) {
                k.font = "Arial".into();
            }
            (p.src, p.end.auto) = (NEW, None);
            for r in &mut p.runs {
                (r.src, r.look.auto) = (NEW, None);
                r.field &= r.to.is_some();
            }
        }
    }
    e
}

/// A color without letting anything through, over `ground`; one that is not to be seen is
/// none.
fn solid(c: [u8; 4], ground: [u8; 4]) -> Option<[u8; 4]> {
    let mix = |i: usize| ((u32::from(c[i]) * u32::from(c[3]) + u32::from(ground[i]) * (255 - u32::from(c[3])) + 127) / 255) as u8;
    (c[3] > 0).then(|| [mix(0), mix(1), mix(2), 255])
}

/// What an .odp says in another way: the spaces around paragraphs are lengths there, not
/// parts of the size of the text, and the lines of cells and the ground of letters let
/// nothing through.
fn lengths(e: &mut Element) {
    let Some(m) = e.more.as_mut().map(Arc::make_mut) else { return };
    let white = [255; 4];
    for c in m.table.iter_mut().flat_map(|t| t.cells.iter_mut().flatten()) {
        let on = c.fill.color().unwrap_or(white);
        for l in &mut c.edges {
            match l.as_mut().and_then(|l| Some((solid(l.color, on)?, l))) {
                Some((c, l)) => l.color = c,
                None => *l = None,
            }
        }
        c.body.all(&|k| k.back = k.back.and_then(|b| solid(b, on)));
    }
    let on = m.fill.color().unwrap_or(white);
    if let Some(b) = &mut m.body {
        b.all(&|k| k.back = k.back.and_then(|b| solid(b, on)));
    }
    let cells = m.table.iter_mut().flat_map(|t| t.cells.iter_mut().flatten()).map(|c| &mut c.body);
    for p in cells.chain(m.body.iter_mut()).flat_map(|b| &mut b.paras) {
        let size = p.look_at(0).size;
        if let Some(b) = p.bullet.as_mut().filter(|b| matches!(b.mark, Mark::Picture(_)) && b.size >= 0.0) {
            b.size = -size * if b.size == 0.0 { 1.0 } else { b.size };
        }
        for s in [&mut p.before, &mut p.after] {
            if let Space::Times(v) = *s {
                *s = Space::Exact(v * size);
            }
        }
    }
}

/// Larger by `k`, with its text and lines.
fn scaled(e: &mut Element, k: f64) {
    (e.x, e.y, e.w, e.h) = (e.x * k, e.y * k, e.w * k, e.h * k);
    let k = k as f32;
    let Some(m) = e.more.as_mut().map(Arc::make_mut) else { return };
    if let Some(l) = &mut m.line {
        l.width *= k;
    }
    if let Some(s) = &mut m.shadow {
        (s.dx, s.dy, s.blur) = (s.dx * k, s.dy * k, s.blur * k);
    }
    let Some(b) = &mut m.body else { return };
    b.inset = b.inset.map(|v| v * k);
    b.gap *= k;
    b.all(&|c| (c.size, c.spacing) = (c.size * k, c.spacing * k));
    for p in &mut b.paras {
        (p.left, p.right, p.first) = (p.left * k, p.right * k, p.first * k);
        if let Some(b) = p.bullet.as_mut().filter(|b| b.size < 0.0) {
            b.size *= k;
        }
        for s in [&mut p.line, &mut p.before, &mut p.after] {
            if let Space::Exact(v) = s {
                *v *= k;
            }
        }
    }
}

/// A form mirrored across in its box, which is `w` wide.
fn mirrored(mut s: Shape, w: f32) -> Shape {
    for c in s.paths.iter_mut().flat_map(|p| &mut p.cmds) {
        match c {
            Cmd::M(x, _) | Cmd::L(x, _) => *x = w - *x,
            Cmd::C(a, _, c, _, x, _) => (*a, *c, *x) = (w - *a, w - *c, w - *x),
            Cmd::Z => {}
        }
    }
    if let Some([l, _, r, _]) = &mut s.text {
        (*l, *r) = (w - *r, w - *l);
    }
    s
}

impl Way<'_> {
    fn paint(&mut self, p: &mut Paint) {
        // One whose picture is gone fills nothing.
        if matches!(p, Paint::Picture { id, .. } if !self.pics.contains_key(id)) {
            *p = Paint::None;
        }
    }

    fn has(&self, src: &str) -> bool {
        src.strip_prefix("media:").is_some_and(|i| self.pics.contains_key(i))
    }

    /// Gives an object that has no picture of its own a plain one.
    fn shown(&mut self, e: &mut Element, name: &str, color: [u8; 3]) {
        if e.kind == "image" && self.has(&e.src) {
            return;
        }
        let mut out = std::io::Cursor::new(Vec::new());
        if image::RgbImage::from_pixel(160, 90, image::Rgb(color)).write_to(&mut out, image::ImageFormat::Png).is_ok() {
            self.pics.insert(name.into(), Picture { bytes: out.into_inner(), mime: "image/png".into(), width: 160, height: 90 });
            (e.kind, e.src) = ("image".into(), format!("media:{name}"));
        }
    }

    /// Where a link leads in the new file.
    fn leads(&self, to: &mut Option<Arc<str>>) {
        let Some(name) = to.as_deref().and_then(|t| t.strip_prefix('#')) else { return };
        if !matches!(name, "next" | "prev" | "first" | "last" | "end") {
            *to = self.slides.get(name).map(|n| format!("#{n}").into());
        }
    }

    /// An object of the deck as new ones, and whether each is the object itself.
    fn object(&mut self, e: &Element) -> Vec<(Element, bool)> {
        let mut e = fresh(e, None);
        if self.to == Format::Odp {
            lengths(&mut e);
            // A box for text has no outline there, other than its sides.
            if e.kind == "text" && e.more.as_ref().is_some_and(|m| m.geo != Geo::Rect && (m.fill != Paint::None || m.line.is_some())) {
                e.kind = "shape".into();
            }
        }
        let Some(m) = e.more.as_mut().map(Arc::make_mut) else { return Vec::new() };
        self.paint(&mut m.fill);
        self.leads(&mut m.to);
        for r in m.body.iter_mut().flat_map(|b| &mut b.paras).chain(m.table.iter_mut().flat_map(|t| t.cells.iter_mut().flatten()).flat_map(|c| &mut c.body.paras)).flat_map(|p| &mut p.runs) {
            if self.to == Format::Pptx && r.field && matches!(r.to.as_deref(), Some("slidecount" | "slidename")) {
                // It has none of these: what they say now stays.
                (r.field, r.to) = (false, None);
            } else if !r.field {
                self.leads(&mut r.to);
                // One that leads nowhere is only text.
                r.look.link &= r.to.is_some();
            }
        }
        let parts = std::mem::take(&mut m.parts);
        if !parts.is_empty() {
            let k = m.parts_w.take().filter(|v| *v > 0.0).map_or(1.0, |v| e.w.abs() / f64::from(v));
            let (x, y) = (e.x.min(e.x + e.w), e.y.min(e.y + e.h));
            let mut out: Vec<(Element, bool)> = Vec::new();
            for p in &parts {
                for (mut p, _) in self.object(p) {
                    scaled(&mut p, k);
                    (p.x, p.y) = (p.x + x, p.y + y);
                    out.push((p, true));
                }
            }
            // What was one object stays together.
            if out.len() > 1 {
                self.groups += 1;
                for p in &mut out {
                    if let Some(m) = p.0.more.as_mut().map(Arc::make_mut) {
                        m.unit = self.groups;
                    }
                }
            }
            return out;
        }
        let gone = m.fixed == "nothing" && e.kind == "shape";
        match m.fixed.as_str() {
            "" => {}
            "chart" if m.chart.is_some() => return vec![(e, true)],
            "media" => {
                let known = m.media.as_deref().is_some_and(|f| self.films.contains_key(f) || beyond_file(f));
                if !known {
                    m.fixed.clear();
                    self.lost.push(Lost::Media);
                }
                self.shown(&mut e, "film", [24, 24, 27]);
            }
            // The file has no picture for it: there is nothing to take over but its lines.
            "nothing" => m.fixed.clear(),
            "object" if m.media.as_deref().is_some_and(|f| self.films.contains_key(f) || self.films.contains_key(&format!("{f}/content.xml")) || beyond_file(f)) => {
                // What it holds goes along, with the picture its program left.
                (m.chart, m.body) = (None, None);
                self.shown(&mut e, "sheet", [255, 255, 255]);
            }
            _ => {
                // An object of another program goes over as what it shows.
                m.fixed.clear();
                m.chart = None;
                self.lost.push(Lost::Other);
                if e.kind != "image" && m.body.is_none() && m.table.is_none() && m.fill == Paint::None && m.line.is_none() {
                    return Vec::new();
                }
            }
        }
        if e.kind == "image" && !self.has(&e.src) || gone {
            // The file has no picture there: what is left of it is its box.
            (e.kind, e.src) = ("shape".into(), String::new());
            if e.more.as_ref().is_some_and(|m| m.body.is_none() && m.fill == Paint::None && m.line.is_none() && m.to.is_none()) {
                return Vec::new();
            }
        }
        if self.to == Format::Odp {
            return self.pictured(e);
        }
        self.bent(e)
    }

    /// Pictures as an .odp has them. A frame there is square and mirrored only across; a
    /// fill has no cuts and is never mirrored with its shape.
    fn pictured(&mut self, mut e: Element) -> Vec<(Element, bool)> {
        let b = frame(&e).0;
        let mut back = e.clone();
        let Some(m) = e.more.as_mut().map(Arc::make_mut) else { return Vec::new() };
        let mut out = Vec::new();
        if e.kind == "image" && m.geo != Geo::Rect && m.fixed.is_empty() {
            let id = e.src.trim_start_matches("media:").to_string();
            if m.fill != Paint::None {
                // What shows through the picture is an object of its own.
                back.src = String::new();
                back.kind = "shape".into();
                if let Some(k) = back.more.as_mut().map(Arc::make_mut) {
                    (k.line, k.crop, k.alpha, k.holder, k.shadow) = (None, [0.0; 4], 1.0, None, None);
                }
                out.push((back, false));
            }
            m.fill = Paint::Picture { id, tile: None, alpha: m.alpha, crop: m.crop };
            (m.crop, m.alpha, m.holder) = ([0.0; 4], 1.0, None);
            e.kind = "shape".into();
            e.src = String::new();
        }
        if m.flip.1 && (e.kind == "image" || matches!(m.fill, Paint::Picture { .. })) {
            // Upside down is across and half a turn, with its text.
            m.flip = (!m.flip.0, false);
            m.angle = (m.angle + 180.0).rem_euclid(360.0);
        }
        if e.kind != "image" {
            let turned = m.flip.0;
            if let Paint::Picture { id, tile, crop, .. } = &m.fill {
                if turned || (tile.is_none() && *crop != [0.0; 4]) {
                    let cut = if tile.is_none() { *crop } else { [0.0; 4] };
                    if let Some(new) = self.baked(id, cut, turned) {
                        if turned {
                            // The outline is mirrored by itself, and its text never is.
                            m.geo = Geo::Paths(mirrored(outline(m, b.2, b.3, self.unit), b.2), b.2, b.3);
                            m.flip = (false, false);
                        }
                        if let Paint::Picture { id, crop, .. } = &mut m.fill {
                            (*id, *crop) = (new, [0.0; 4]);
                        }
                    }
                }
            }
        }
        out.extend(self.bent(e));
        out
    }

    /// The picture `id` cut and maybe mirrored in its own dots, as a new picture.
    fn baked(&mut self, id: &str, cut: [f32; 4], mirror: bool) -> Option<String> {
        let name = format!("{id}-{cut:?}-{mirror}");
        if self.pics.contains_key(&name) {
            return Some(name);
        }
        let p = self.pics.get(id)?;
        let dots = image::load_from_memory(&p.bytes).ok().or_else(|| {
            let k = f64::from(SIDE) / f64::from(p.width.max(p.height).max(1));
            let side = |v: u32| (f64::from(v) * k).round().clamp(1.0, f64::from(SIDE)) as u32;
            drawn(&Picture { mime: if p.mime == "image/svg+xml" { p.mime.clone() } else { DRAWING.into() }, ..p.clone() }, side(p.width), side(p.height))
        })?;
        let (w, h) = (dots.width() as f32, dots.height() as f32);
        // A cut below zero leaves an empty border.
        let at = |v: f32, full: f32| (v * full).round() as i64;
        let (x, y) = (at(cut[0], w), at(cut[1], h));
        let (nw, nh) = (at(1.0 - cut[2], w) - x, at(1.0 - cut[3], h) - y);
        if nw < 1 || nh < 1 || nw > 8000 || nh > 8000 {
            return None;
        }
        let mut new = image::RgbaImage::new(nw as u32, nh as u32);
        image::imageops::replace(&mut new, &dots.to_rgba8(), -x, -y);
        if mirror {
            image::imageops::flip_horizontal_in_place(&mut new);
        }
        let mut out = std::io::Cursor::new(Vec::new());
        // Without holes it can stay as small as a photo is.
        let photo = image::guess_format(&p.bytes).is_ok_and(|f| f == image::ImageFormat::Jpeg) && cut.iter().all(|c| *c >= 0.0);
        let mime = if photo {
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92).encode_image(&image::DynamicImage::ImageRgba8(new).to_rgb8()).ok()?;
            "image/jpeg"
        } else {
            new.write_to(&mut out, image::ImageFormat::Png).ok()?;
            "image/png"
        };
        self.pics.insert(name.clone(), Picture { bytes: out.into_inner(), mime: mime.into(), width: nw as u32, height: nh as u32 });
        Some(name)
    }

    /// Bent text by the means of the other format.
    fn bent(&self, mut e: Element) -> Vec<(Element, bool)> {
        let Some(m) = e.more.as_deref().filter(|m| !m.warp.is_empty()).cloned() else { return vec![(e, true)] };
        let b = frame(&e).0;
        let shape = outline(&m, b.2, b.3, self.unit);
        let q = text_box(&e, self.unit);
        let q = (q.0 - b.0, q.1 - b.1, q.2, q.3);
        let (top, low) = rails(&m.warp, &shape, q);
        let mut n = m.clone();
        let mut out = Vec::new();
        if self.to == Format::Odp && m.warp != "path" {
            if m.fill != Paint::None || m.line.is_some() {
                // The shape behind the text is an object of its own.
                let mut back = e.clone();
                back.more = Some(Arc::new(More { warp: String::new(), body: None, ..m.clone() }));
                out.push((back, false));
            }
            let path = |p: &[(f32, f32)]| Outline { stroke: true, cmds: p.iter().enumerate().map(|(i, p)| if i == 0 { Cmd::M(p.0, p.1) } else { Cmd::L(p.0, p.1) }).collect(), ..Outline::default() };
            n.geo = Geo::Paths(Shape { paths: std::iter::once(&top).chain(&low).map(|p| path(p)).collect(), text: None }, b.2, b.3);
            (n.warp, n.line) = ("path".into(), None);
            n.fill = Paint::Solid(m.body.as_ref().map_or([0, 0, 0, 255], |b| b.look_at(0).color));
        } else if self.to == Format::Pptx && m.warp == "path" {
            // The form of the other program that runs nearest to it.
            let far = |k: &str| {
                let line = rails(k, &shape, (0.0, 0.0, b.2, b.3)).0;
                let at = |v: &[(f32, f32)], i: usize| v[(v.len() - 1) * i / 8];
                (0..=8).map(|i| { let (p, q) = (at(&top, i), at(&line, i)); (p.0 - q.0).hypot(p.1 - q.1) }).sum::<f32>()
            };
            let kinds: &[&str] = if low.is_some() { &["textPlain"] } else { &["textArchUp", "textArchDown", "textCircle", "textPlain"] };
            n.warp = kinds.iter().min_by(|a, b| far(a).total_cmp(&far(b))).unwrap_or(&"textPlain").to_string();
            if let (Some(c), Some(b)) = (m.fill.color(), &mut n.body) {
                b.all(&|k| k.color = c);
            }
            (n.geo, n.fill, n.line) = (Geo::Rect, Paint::None, None);
        }
        e.more = Some(Arc::new(n));
        out.push((e, true));
        out
    }

    fn slide(&mut self, st: &State, i: usize, s: &DeckSlide) -> DeckSlide {
        let mut out = s.clone();
        out.elements.clear();
        let (Some(old), Some(d)) = (s.more.as_deref(), st.design.as_deref()) else { return out };
        let mut more = SlideMore { src: NEW, builds: Vec::new(), timing: None, foot: Default::default(), ..old.clone() };
        if let Some(g) = &mut more.ground {
            self.paint(g);
        }
        let look = d.looks.get(old.look);
        // The footers this slide has on.
        for e in look.into_iter().filter(|_| old.shapes).flat_map(|l| &l.shapes) {
            let Some(k) = foot(e) else { continue };
            let Some(says) = &old.foot[k] else { continue };
            let mut e = if k == 2 { e.clone() } else { footed(e, says, false) };
            if let Some(m) = e.more.as_mut().map(Arc::make_mut) {
                m.holder = None;
                for r in m.body.iter_mut().flat_map(|b| &mut b.paras).flat_map(|p| &mut p.runs).filter(|r| r.field && k == 2) {
                    r.text = (d.first + i as i64).to_string();
                }
            }
            out.elements.extend(self.object(&e).into_iter().map(|e| e.0));
        }
        let mut at: HashMap<usize, Vec<usize>> = HashMap::new();
        let mut taken: Vec<(String, String)> = Vec::new();
        let mut kinds: Vec<&str> = Vec::new();
        // Groups stay together, but what steps act on by itself stands alone.
        let mut aims: Vec<Aim> = Vec::new();
        match &old.timing {
            Some(t) => timing::aims(&t.root, &mut aims),
            None => aims.extend(old.builds.iter().flatten().map(|b| Aim { what: b.0, para: b.1, group: false })),
        }
        let alone: HashSet<usize> = aims.iter().filter(|a| !a.group).map(|a| a.what).collect();
        let mut many: HashMap<usize, (usize, usize)> = HashMap::new();
        for m in s.elements.iter().filter_map(|e| e.more.as_deref()).filter(|m| m.unit != NEW) {
            many.entry(m.unit).or_default().0 += usize::from(!alone.contains(&m.src));
        }
        many.retain(|_, n| n.0 > 1);
        for (_, n) in many.values_mut() {
            self.groups += 1;
            *n = self.groups;
        }
        for e in &s.elements {
            let group = e.more.as_ref().filter(|m| !alone.contains(&m.src)).and_then(|m| many.get(&m.unit)).map(|g| g.1);
            let src = e.more.as_ref().map_or(NEW, |m| m.src);
            for (mut e, own) in self.object(e) {
                let plain = e.kind == "text";
                if let Some(m) = e.more.as_mut().map(Arc::make_mut) {
                    let kind = m.holder.take().filter(|_| plain && m.body.is_some()).and_then(|h| match h.0.as_str() {
                        "title" | "ctrTitle" => Some("title"),
                        "subTitle" => Some("subTitle"),
                        "body" | "obj" | "" => Some("body"),
                        _ => None,
                    });
                    m.holder = kind.and_then(|k| {
                        if self.to == Format::Odp {
                            return Some((k.to_string(), String::new()));
                        }
                        let free = look?.holders.iter().filter_map(|h| h.more.as_ref()?.holder.clone()).find(|h| h.0 == k && !taken.contains(h))?;
                        taken.push(free.clone());
                        Some(free)
                    });
                    if let Some(g) = group {
                        (m.unit, m.holder) = (g, None);
                    }
                    m.hint &= m.holder.is_some();
                    kinds.extend(kind);
                }
                if own && src != NEW {
                    at.entry(src).or_default().push(out.elements.len());
                }
                out.elements.push(e);
            }
        }
        more.unseen = old.unseen.iter().flat_map(|e| self.object(e)).map(|(mut e, _)| {
            if let Some(m) = e.more.as_mut().map(Arc::make_mut) {
                (m.holder, m.unit) = (None, NEW);
            }
            e
        }).collect();
        // A paragraph is where it is now; one that is gone takes its steps along.
        let part = |src: usize, p: Option<usize>| -> Option<Option<usize>> {
            let Some(p) = p else { return Some(None) };
            let paras = s.elements.iter().filter_map(|e| e.more.as_deref()).find(|m| m.src == src).and_then(|m| m.body.as_ref()).map(|b| &b.paras).filter(|v| v.iter().any(|q| q.src != NEW));
            paras.map_or(Some(Some(p)), |v| v.iter().position(|q| q.src == p).map(Some))
        };
        let one = |src: usize, p: Option<usize>| -> Vec<Aim> {
            let Some(para) = part(src, p) else { return Vec::new() };
            at.get(&src).into_iter().flatten().map(|k| Aim { what: *k, para, group: false }).collect()
        };
        let to = |a: &Aim| -> Vec<Aim> {
            if !a.group {
                return one(a.what, a.para);
            }
            let whole = many.get(&a.what).map(|g| Aim { what: g.1, para: None, group: true });
            let rest = s.elements.iter().filter_map(|e| e.more.as_deref()).filter(|m| m.unit == a.what && (whole.is_none() || alone.contains(&m.src)));
            whole.into_iter().chain(rest.flat_map(|m| one(m.src, None))).collect()
        };
        more.builds = old.builds.iter().map(|b| b.iter().flat_map(|(src, p)| one(*src, *p)).map(|a| (a.what, a.para)).collect::<Vec<_>>()).filter(|b| !b.is_empty()).collect();
        if let Some(t) = &old.timing {
            more.timing = timing::placed(&t.root, &to).map(|root| Arc::new(Timing { root, lost: false }));
            if t.lost || self.to == Format::Pptx && more.timing.as_ref().is_some_and(|t| !timing::fits_pptx(&t.root)) {
                self.lost.push(Lost::Animations);
            }
        }
        if let Some(c) = &old.change {
            // How it comes in may be another by now.
            let c = change::wanted(Some(c), &s.base.transition);
            if c.lost || (self.to == Format::Pptx && !change::fits_pptx(&c)) || (self.to == Format::Odp && c.held && c.after.is_none()) {
                self.lost.push(Lost::Animations);
            }
            more.change = Some(Arc::new(c));
        }
        if self.to == Format::Odp {
            more.look = old.look * odp::KINDS + odp::layout_of(&kinds);
        }
        out.more = Some(Arc::new(more));
        out
    }
}
