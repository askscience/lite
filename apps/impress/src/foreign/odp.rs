//! Reads the slides of an .odp with everything they show: styles through their parents,
//! master pages, shapes and their forms, lists, tables, charts, pictures of objects.
//! Every object remembers its element in `content.xml`, for saving.

use std::collections::HashMap;
use std::sync::Arc;

use lite_impress_core::foreign::*;
use lite_impress_core::geometry::{self, Cmd, Enhanced, Outline, Shape};
use lite_impress_core::model::Element;
use lite_office::xml::{self, unescape, Xml};

use super::{font, letters, media, symbol, timing, Parts, Read, Rel};
use crate::deck::Pictures;

/// Hundredths of a millimeter in a point.
pub const PT: f64 = 2540.0 / 72.0;

/// An element with the file it is in.
#[derive(Clone, Copy)]
pub struct At<'a> {
    pub x: &'a Xml<'a>,
    pub e: usize,
}

impl<'a> At<'a> {
    pub fn attr(&self, name: &str) -> Option<String> {
        self.x.attr(self.e, name).map(|v| v.into_owned())
    }
}

/// A length in hundredths of a millimeter; a percentage is none.
pub fn length(s: &str) -> Option<f64> {
    let s = s.trim();
    let at = s.find(|c: char| c.is_ascii_alphabetic() || c == '%').unwrap_or(s.len());
    let v: f64 = s[..at].trim().parse().ok()?;
    let k = match &s[at..] {
        "cm" => 1000.0,
        "mm" => 100.0,
        "in" | "inch" => 2540.0,
        "pt" => PT,
        "pc" => PT * 12.0,
        "px" => 2540.0 / 96.0,
        "" => 1.0,
        _ => return None,
    };
    Some(v * k).filter(|v| v.is_finite())
}

pub fn percent(s: &str) -> Option<f64> {
    s.trim().strip_suffix('%')?.trim().parse::<f64>().ok().map(|v| v / 100.0)
}

/// An angle in degrees: the old files give tenths without a unit.
fn angle(s: &str, tenths: bool) -> f64 {
    let s = s.trim();
    let n = |t: &str| t.trim().parse::<f64>().unwrap_or(0.0);
    if let Some(v) = s.strip_suffix("grad") {
        n(v) * 0.9
    } else if let Some(v) = s.strip_suffix("rad") {
        n(v).to_degrees()
    } else if let Some(v) = s.strip_suffix("deg") {
        n(v)
    } else if tenths {
        n(s) / 10.0
    } else {
        n(s)
    }
}

/// Every style of both files by family and name.
pub struct Sheets<'a> {
    pub content: &'a Xml<'a>,
    pub styles: &'a Xml<'a>,
    /// Automatic ones of the slides, automatic ones of the masters, common ones.
    own: HashMap<(String, String), usize>,
    masters: HashMap<(String, String), usize>,
    common: HashMap<(String, String), usize>,
    /// Lists, by the same three.
    lists: [HashMap<String, usize>; 3],
    /// Gradients, dashes, pictures, markers.
    pub named: HashMap<(String, String), usize>,
    fonts: HashMap<String, String>,
}

fn list_styles(x: &Xml, top: Option<usize>) -> HashMap<String, usize> {
    top.into_iter().flat_map(|t| x.children(t)).filter(|c| x.name(*c) == "text:list-style").filter_map(|c| Some((x.attr(c, "style:name")?.into_owned(), c))).collect()
}

fn styles_in(x: &Xml, top: Option<usize>) -> HashMap<(String, String), usize> {
    top.into_iter()
        .flat_map(|t| x.children(t))
        .filter_map(|c| match x.name(c) {
            "style:style" => Some(((x.attr(c, "style:family")?.into_owned(), x.attr(c, "style:name")?.into_owned()), c)),
            "style:default-style" => Some(((x.attr(c, "style:family")?.into_owned(), String::new()), c)),
            _ => None,
        })
        .collect()
}

impl<'a> Sheets<'a> {
    pub fn new(content: &'a Xml<'a>, styles: &'a Xml<'a>) -> Sheets<'a> {
        let common = styles.child(0, "office:styles");
        let autos = |x: &Xml| x.child(0, "office:automatic-styles");
        let mut fonts = HashMap::new();
        for x in [styles, content] {
            for f in x.child(0, "office:font-face-decls").into_iter().flat_map(|d| x.children(d)) {
                if let (Some(n), Some(v)) = (x.attr(f, "style:name"), x.attr(f, "svg:font-family")) {
                    fonts.insert(n.into_owned(), v.into_owned());
                }
            }
        }
        let mut named = HashMap::new();
        for c in common.into_iter().flat_map(|c| styles.children(c)) {
            if let ("draw:gradient" | "draw:stroke-dash" | "draw:fill-image" | "draw:marker" | "draw:hatch" | "draw:opacity" | "table:table-template", Some(n)) =
                (styles.name(c), styles.attr(c, "draw:name").or_else(|| styles.attr(c, "table:name")).or_else(|| styles.attr(c, "table:style-name")))
            {
                named.insert((styles.local(c).to_string(), n.into_owned()), c);
            }
        }
        Sheets {
            content,
            styles,
            own: styles_in(content, autos(content)),
            masters: styles_in(styles, autos(styles)),
            common: styles_in(styles, common),
            lists: [list_styles(content, autos(content)), list_styles(styles, autos(styles)), list_styles(styles, common)],
            named,
            fonts,
        }
    }

    /// One style; `master`: named by an object of a master page.
    pub fn style(&self, family: &str, name: &str, master: bool) -> Option<At<'a>> {
        let k = (family.to_string(), name.to_string());
        let own = if master { self.masters.get(&k).map(|e| At { x: self.styles, e: *e }) } else { self.own.get(&k).map(|e| At { x: self.content, e: *e }) };
        own.or_else(|| self.common.get(&k).map(|e| At { x: self.styles, e: *e }))
    }

    /// A style with all it stands on, the most general first.
    pub fn chain(&self, family: &str, name: &str, master: bool) -> Vec<At<'a>> {
        let mut out = Vec::new();
        let mut next = Some(name.to_string()).filter(|n| !n.is_empty());
        while let Some(n) = next.take() {
            let Some(s) = self.style(family, &n, master && out.is_empty()) else { break };
            next = s.attr("style:parent-style-name").filter(|p| *p != n && !p.is_empty());
            out.push(s);
            if out.len() > 30 {
                break;
            }
        }
        let general = if family == "presentation" { "graphic" } else { family };
        out.extend(self.common.get(&(general.to_string(), String::new())).map(|e| At { x: self.styles, e: *e }));
        out.reverse();
        out
    }

    pub fn list(&self, name: &str, master: bool) -> Option<At<'a>> {
        let own = if master { self.lists[1].get(name).map(|e| At { x: self.styles, e: *e }) } else { self.lists[0].get(name).map(|e| At { x: self.content, e: *e }) };
        own.or_else(|| self.lists[2].get(name).map(|e| At { x: self.styles, e: *e }))
    }

    fn font(&self, name: &str) -> String {
        self.fonts.get(name).map_or(name, String::as_str).to_string()
    }
}

/// The last value a chain gives an attribute, in any of its groups of properties.
pub fn prop(chain: &[At], name: &str) -> Option<String> {
    chain.iter().rev().find_map(|s| s.x.children(s.e).filter(|c| s.x.local(*c).ends_with("-properties")).find_map(|c| s.x.attr(c, name)).map(|v| v.into_owned()))
}

/// Looks being put together: `auto` while their color is the window's.
#[derive(Clone)]
struct Pen {
    c: Chars,
    auto: bool,
}

#[derive(Clone, Default)]
struct Inherited<'a> {
    /// The styles a paragraph at each depth of lists stands on, the most general first.
    levels: Vec<Vec<At<'a>>>,
    master: bool,
    /// What color the window's own is here.
    auto: Rgba,
}

impl<'a> Inherited<'a> {
    fn at(&self, depth: usize) -> &[At<'a>] {
        self.levels.get(depth.saturating_sub(1)).or(self.levels.last()).map_or(&[], Vec::as_slice)
    }
}

/// One level of a list as its paragraphs show it.
#[derive(Clone, Default)]
struct Level {
    bullet: Option<Bullet>,
    left: f64,
    label: f64,
    /// Its own margin and first line, when it gives them itself.
    own: Option<(f64, f64)>,
}

struct Reader<'a, 'p> {
    s: &'a Sheets<'a>,
    parts: &'a Parts,
    pics: &'p mut Pictures,
    unit: f64,
    slide: usize,
    number: i64,
    /// The name of the slide.
    name: String,
    pages: usize,
    colors: [Rgba; 12],
    /// What has an id: objects, their paragraphs, groups.
    ids: timing::Ids,
    /// What is hidden, and whether that is being read.
    unseen: Vec<Element>,
    hidden: bool,
}

/// LibreOffice's own colors, for a file without a theme.
const COLORS: [Rgba; 12] = [[0, 0, 0, 255], [255; 4], [0, 0, 0, 255], [255; 4], [0x18, 0xa3, 0x03, 255], [0x03, 0x69, 0xa3, 255], [0xa3, 0x3e, 0x03, 255], [0x8e, 0x03, 0xa3, 255], [0xc9, 0x9c, 0x00, 255], [0xc9, 0x21, 0x1e, 255], [0x00, 0x00, 0xee, 255], [0x55, 0x1a, 0x8b, 255]];

fn hex(s: &str) -> Option<Rgba> {
    rgba(s.trim())
}

/// Where an object stands: its box before turning, its turn clockwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    pub b: [f64; 4],
    pub angle: f64,
}

/// `draw:transform`: a matrix, the first of its parts done first.
pub fn transform(s: &str) -> [f64; 6] {
    let mut m = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    for part in s.split(')') {
        let Some((name, args)) = part.split_once('(') else { continue };
        let words: Vec<&str> = args.split([' ', ',']).filter(|w| !w.is_empty()).collect();
        let n = |i: usize| words.get(i).and_then(|w| length(w)).unwrap_or(0.0);
        // Turns are given in radians, against the clock.
        let turn = |i: usize| words.get(i).map_or(0.0, |w| if w.ends_with(|c: char| c.is_ascii_alphabetic()) { angle(w, false).to_radians() } else { n(i) });
        let t = match name.trim().trim_start_matches(',').trim() {
            "rotate" => {
                let (sn, cs) = turn(0).sin_cos();
                [cs, -sn, sn, cs, 0.0, 0.0]
            }
            "translate" => [1.0, 0.0, 0.0, 1.0, n(0), n(1)],
            "scale" => [n(0), 0.0, 0.0, if words.len() > 1 { n(1) } else { n(0) }, 0.0, 0.0],
            "skewX" => [1.0, 0.0, -turn(0).tan(), 1.0, 0.0, 0.0],
            "skewY" => [1.0, turn(0).tan(), 0.0, 1.0, 0.0, 0.0],
            "matrix" => [n(0), n(1), n(2), n(3), n(4), n(5)],
            _ => continue,
        };
        // `t` after `m`.
        m = [t[0] * m[0] + t[2] * m[1], t[1] * m[0] + t[3] * m[1], t[0] * m[2] + t[2] * m[3], t[1] * m[2] + t[3] * m[3], t[0] * m[4] + t[2] * m[5] + t[4], t[1] * m[4] + t[3] * m[5] + t[5]];
    }
    m
}

/// The place the element gives, in the file's units.
pub fn spot(x: &Xml, e: usize) -> Option<Spot> {
    let n = |a: &str| x.attr(e, a).and_then(|v| length(&v));
    let b = [n("svg:x").unwrap_or(0.0), n("svg:y").unwrap_or(0.0), n("svg:width").unwrap_or(0.0), n("svg:height").unwrap_or(0.0)];
    let Some(t) = x.attr(e, "draw:transform") else { return Some(Spot { b, angle: 0.0 }) };
    let m = transform(&t);
    let at = |px: f64, py: f64| (m[0] * px + m[2] * py + m[4], m[1] * px + m[3] * py + m[5]);
    let (cx, cy) = at(b[0] + b[2] / 2.0, b[1] + b[3] / 2.0);
    let (w, h) = (b[2] * m[0].hypot(m[1]), b[3] * ((m[0] * m[3] - m[1] * m[2]).abs() / m[0].hypot(m[1]).max(1e-9)));
    let turn = m[1].atan2(m[0]).to_degrees().rem_euclid(360.0);
    // What is left of an angle written with few digits.
    let turn = if (turn - turn.round()).abs() < 0.01 { turn.round() % 360.0 } else { turn };
    Some(Spot { b: [cx - w / 2.0, cy - h / 2.0, w, h], angle: turn })
}

/// The kind of placeholder a `presentation:class` is.
pub fn holder(class: &str) -> &str {
    match class {
        "title" => "title",
        "subtitle" => "subTitle",
        "footer" => "ftr",
        "date-time" => "dt",
        "page-number" => "sldNum",
        "header" => "hdr",
        "notes" | "page" | "handout" => "",
        _ => "body",
    }
}

const SHAPES: [&str; 18] = ["draw:rect", "draw:line", "draw:polyline", "draw:polygon", "draw:regular-polygon", "draw:path", "draw:circle", "draw:ellipse", "draw:connector", "draw:caption", "draw:measure", "draw:custom-shape", "draw:frame", "draw:control", "dr3d:scene", "draw:page-thumbnail", "draw:g", "draw:a"];

/// Whether an element of a page is one of its objects.
pub fn is_shape(x: &Xml, e: usize) -> bool {
    SHAPES.contains(&x.name(e)) && x.name(e) != "draw:page-thumbnail"
}

/// The styles of an object: its chain, the most general first.
pub fn chain_of<'a>(s: &Sheets<'a>, at: At<'a>, master: bool) -> Vec<At<'a>> {
    if let Some(n) = at.attr("presentation:style-name") {
        return s.chain("presentation", &n, master);
    }
    s.chain("graphic", &at.attr("draw:style-name").unwrap_or_default(), master)
}

type Stops = [(f32, Rgba)];

/// What the stops give at `t`.
fn shade_at(v: &Stops, t: f32) -> Rgba {
    let i = v.partition_point(|s| s.0 <= t);
    let (Some(a), Some(b)) = (v.get(i.saturating_sub(1)), v.get(i.min(v.len() - 1))) else { return [0; 4] };
    let k = if b.0 > a.0 { ((t - a.0) / (b.0 - a.0)).clamp(0.0, 1.0) } else { 0.0 };
    [0, 1, 2, 3].map(|c| (f32::from(a.1[c]) + (f32::from(b.1[c]) - f32::from(a.1[c])) * k).round() as u8)
}

/// A fill under a gradient of opacity, if both run the same way.
fn veiled(fill: &Paint, veil: &Paint) -> Option<Paint> {
    let both = |s: &Stops, v: &Stops| -> Vec<(f32, Rgba)> {
        let clear = |c: Rgba, a: u8| [c[0], c[1], c[2], a];
        if s.len() == v.len() && s.iter().zip(v).all(|(a, b)| (a.0 - b.0).abs() < 1e-4) {
            return s.iter().zip(v).map(|(a, b)| (a.0, clear(a.1, b.1[3]))).collect();
        }
        let mut out: Vec<(f32, Rgba)> = s.iter().map(|a| (a.0, clear(a.1, shade_at(v, a.0)[3]))).collect();
        out.extend(v.iter().filter(|b| s.iter().all(|a| (a.0 - b.0).abs() > 1e-4)).map(|b| (b.0, clear(shade_at(s, b.0), b.1[3]))));
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    };
    let same = |c: Rgba, v: &Stops| v.iter().map(|b| (b.0, [c[0], c[1], c[2], b.1[3]])).collect::<Vec<_>>();
    Some(match (fill, veil) {
        (Paint::Solid(c), Paint::Linear(v, a)) => Paint::Linear(same(*c, v), *a),
        (Paint::Solid(c), Paint::Radial(v)) => Paint::Radial(same(*c, v)),
        (Paint::Linear(s, a), Paint::Linear(v, b)) => match (a - b).rem_euclid(360.0) {
            d if !(1.0..=359.0).contains(&d) => Paint::Linear(both(s, v), *a),
            d if (179.0..=181.0).contains(&d) => {
                let back: Vec<(f32, Rgba)> = v.iter().rev().map(|s| (1.0 - s.0, s.1)).collect();
                Paint::Linear(both(s, &back), *a)
            }
            // One color throughout, or one opacity: only the other one matters.
            _ if s.iter().all(|c| c.1 == s[0].1) => Paint::Linear(same(s[0].1, v), *b),
            _ => return None,
        },
        (Paint::Radial(s), Paint::Radial(v)) => Paint::Radial(both(s, v)),
        _ => return None,
    })
}

/// The number format of a list level by the names there are here.
fn count_name(format: &str, prefix: &str, suffix: &str) -> Option<String> {
    let kind = match format {
        "1" | "01" => "arabic",
        "a" => "alphaLc",
        "A" => "alphaUc",
        "i" => "romanLc",
        "I" => "romanUc",
        "" => return None,
        _ => "arabic",
    };
    let around = match (prefix, suffix) {
        ("(", ")") => "ParenBoth",
        (_, ")") => "ParenR",
        (_, s) if s.starts_with('.') => "Period",
        _ => "Plain",
    };
    Some(format!("{kind}{around}"))
}

/// The element of level `n`, from 1, of a list style.
pub fn level_of(l: At, n: usize) -> Option<usize> {
    l.x.children(l.e).find(|c| l.x.name(*c).starts_with("text:list-level-style-") && l.x.attr(*c, "text:level").is_some_and(|v| v.parse() == Ok(n)))
}

/// What a level puts before its text: the space, the width of the label, or the margin
/// and first line it gives itself.
pub fn room(l: At, n: usize) -> (f64, f64, Option<(f64, f64)>) {
    let x = l.x;
    let Some(p) = level_of(l, n).and_then(|e| x.child(e, "style:list-level-properties")) else { return (0.0, 0.0, None) };
    let v = |e: usize, a: &str| x.attr(e, a).and_then(|v| length(&v)).unwrap_or(0.0);
    let own = x.child(p, "style:list-level-label-alignment").map(|q| (v(q, "fo:margin-left"), v(q, "fo:text-indent")));
    (v(p, "text:space-before"), v(p, "text:min-label-width"), own)
}

/// The list style inside the styles of an object.
pub fn inner_list<'a>(chain: &[At<'a>]) -> Option<At<'a>> {
    chain.iter().rev().find_map(|s| s.x.child(s.e, "style:graphic-properties").and_then(|g| s.x.child(g, "text:list-style")).map(|e| At { x: s.x, e }))
}

impl<'a> Reader<'a, '_> {
    fn px(&self, v: f64) -> f32 {
        (v * self.unit) as f32
    }

    // ---------- Colors, fills, lines ----------

    fn gradient(&self, name: &str) -> Option<Paint> {
        self.shades("gradient", name)
    }

    /// A gradient of colors, or one of opacity as shades of black.
    fn shades(&self, kind: &str, name: &str) -> Option<Paint> {
        let (x, e) = (self.s.styles, *self.s.named.get(&(kind.into(), name.into()))?);
        let attr = |a: &str| x.attr(e, a).map(|v| v.into_owned()).unwrap_or_default();
        let dim = |c: Rgba, k: f64| [0, 1, 2, 3].map(|i| if i == 3 { c[3] } else { (f64::from(c[i]) * k).round() as u8 });
        let veil = |v: &str| percent(v).or_else(|| v.parse().ok()).map(|k| [0, 0, 0, (k.clamp(0.0, 1.0) * 255.0).round() as u8]);
        let start = dim(hex(&attr("draw:start-color")).unwrap_or([0, 0, 0, 255]), percent(&attr("draw:start-intensity")).unwrap_or(1.0));
        let end = dim(hex(&attr("draw:end-color")).unwrap_or([255; 4]), percent(&attr("draw:end-intensity")).unwrap_or(1.0));
        let (start, end) = if kind == "opacity" { (veil(&attr("draw:start"))?, veil(&attr("draw:end"))?) } else { (start, end) };
        let border = percent(&attr("draw:border")).unwrap_or(0.0).clamp(0.0, 1.0) as f32;
        let mut stops: Vec<(f32, Rgba)> = x.children(e).filter(|c| matches!(x.local(*c), "gradient-stop" | "opacity-stop")).filter_map(|c| Some((x.attr(c, "svg:offset")?.parse().ok()?, if kind == "opacity" { veil(&x.attr(c, "svg:stop-opacity")?)? } else { hex(&x.attr(c, "loext:color-value")?)? }))).collect();
        if stops.len() < 2 {
            stops = vec![(0.0, start), (1.0, end)];
        }
        stops.sort_by(|a, b| a.0.total_cmp(&b.0));
        // The outer edge stays in the first color for the border's share.
        let mut v: Vec<(f32, Rgba)> = stops.iter().map(|s| (border + s.0 * (1.0 - border), s.1)).collect();
        let turn = 90.0 - angle(&attr("draw:angle"), true) as f32;
        Some(match attr("draw:style").as_str() {
            "linear" | "" => Paint::Linear(v, turn.rem_euclid(360.0)),
            "axial" => {
                let half: Vec<(f32, Rgba)> = v.iter().map(|s| (s.0 / 2.0, s.1)).collect();
                v = half.iter().copied().chain(half.iter().rev().map(|s| (1.0 - s.0, s.1))).collect();
                Paint::Linear(v, turn.rem_euclid(360.0))
            }
            _ => Paint::Radial(v.iter().rev().map(|s| (1.0 - s.0, s.1)).collect()),
        })
    }

    /// The fill a chain gives; `None` when it says nothing of one.
    fn fill(&mut self, chain: &[At<'a>]) -> Option<Paint> {
        let alpha = prop(chain, "draw:opacity").and_then(|v| percent(&v)).unwrap_or(1.0).clamp(0.0, 1.0);
        let veil = prop(chain, "draw:opacity-name").filter(|n| !n.is_empty()).and_then(|n| self.shades("opacity", &n));
        if let Some(v) = &veil {
            // Colors that let through more here than there.
            let under = match prop(chain, "draw:fill")?.as_str() {
                "gradient" => prop(chain, "draw:fill-gradient-name").and_then(|n| self.gradient(&n)),
                "solid" => prop(chain, "draw:fill-color").and_then(|c| hex(&c)).map(Paint::Solid),
                _ => None,
            };
            if let Some(p) = under.and_then(|p| veiled(&p, v)) {
                return Some(p);
            }
        }
        // Else as much as there is in the middle.
        let alpha = veil.and_then(|v| match v { Paint::Linear(v, _) | Paint::Radial(v) => Some((f64::from(v.first()?.1[3]) + f64::from(v.last()?.1[3])) / 510.0), _ => None }).unwrap_or(alpha);
        let clear = |c: Rgba| [c[0], c[1], c[2], (f64::from(c[3]) * alpha).round() as u8];
        let solid = || prop(chain, "draw:fill-color").and_then(|c| hex(&c));
        Some(match prop(chain, "draw:fill")?.as_str() {
            "none" => Paint::None,
            "gradient" => match prop(chain, "draw:fill-gradient-name").and_then(|n| self.gradient(&n)) {
                Some(Paint::Linear(v, a)) => Paint::Linear(v.into_iter().map(|s| (s.0, clear(s.1))).collect(), a),
                Some(Paint::Radial(v)) => Paint::Radial(v.into_iter().map(|s| (s.0, clear(s.1))).collect()),
                _ => Paint::Solid(clear(solid()?)),
            },
            "hatch" => {
                // Reads as the color its lines give the ground.
                let line = prop(chain, "draw:fill-hatch-name").and_then(|n| self.s.named.get(&("hatch".to_string(), n)).and_then(|e| self.s.styles.attr(*e, "draw:color")).and_then(|c| hex(&c))).unwrap_or([0, 0, 0, 255]);
                match prop(chain, "draw:fill-hatch-solid").as_deref() {
                    Some("true") => {
                        let g = solid().unwrap_or([255; 4]);
                        Paint::Solid(clear([0, 1, 2, 3].map(|i| ((u32::from(line[i]) + 3 * u32::from(g[i])) / 4) as u8)))
                    }
                    _ => Paint::Solid(clear([line[0], line[1], line[2], 64])),
                }
            }
            "bitmap" => self.bitmap(chain, alpha as f32).unwrap_or(Paint::Solid([200, 200, 200, 255])),
            _ => Paint::Solid(clear(solid().unwrap_or([0x72, 0x9f, 0xcf, 255]))),
        })
    }

    fn bitmap(&mut self, chain: &[At<'a>], alpha: f32) -> Option<Paint> {
        let name = prop(chain, "draw:fill-image-name")?;
        let e = *self.s.named.get(&("fill-image".to_string(), name))?;
        let id = self.picture(&self.s.styles.attr(e, "xlink:href")?)?;
        let tile = match prop(chain, "style:repeat").as_deref() {
            Some("stretch") => None,
            // Once, in its place: as wide as the page it reads the same stretched.
            Some("no-repeat") => None,
            _ => {
                let p = &self.pics[&id];
                let natural = [f64::from(p.width.max(1)), f64::from(p.height.max(1))].map(|v| v * 2540.0 / 96.0);
                let k = |a: &str, n: f64| prop(chain, a).and_then(|v| length(&v)).filter(|v| *v > 0.0).map_or(1.0, |v| v / n) as f32;
                Some((k("draw:fill-image-width", natural[0]), k("draw:fill-image-height", natural[1])))
            }
        };
        Some(Paint::Picture { id, tile, alpha, crop: [0.0; 4] })
    }

    fn picture(&mut self, href: &str) -> Option<String> {
        let path = href.trim_start_matches("./");
        // One next to the file is told from inside of it.
        let near = path.strip_prefix("../");
        let outside = near.is_some() || path.starts_with('/') || path.contains(":/");
        media(self.parts, &Rel { kind: "image".into(), path: near.unwrap_or(path).to_string(), outside }, self.pics)
    }

    fn line(&self, chain: &[At<'a>], by_default: bool) -> Option<Line> {
        let kind = prop(chain, "draw:stroke");
        match kind.as_deref() {
            Some("none") => return None,
            None if !by_default => return None,
            _ => {}
        }
        let alpha = prop(chain, "svg:stroke-opacity").and_then(|v| percent(&v).or_else(|| v.parse().ok())).unwrap_or(1.0).clamp(0.0, 1.0);
        let c = prop(chain, "svg:stroke-color").and_then(|c| hex(&c)).unwrap_or([0x34, 0x65, 0xa4, 255]);
        let real = prop(chain, "svg:stroke-width").and_then(|v| length(&v)).unwrap_or(0.0);
        // No width at all is the thinnest line there is.
        let width = if real > 0.0 { self.px(real) } else { 0.4 };
        let tip = |which: &str| {
            let name = prop(chain, &format!("draw:marker-{which}")).unwrap_or_default().to_ascii_lowercase();
            if name.is_empty() {
                return (Tip::None, 3.0, 3.0);
            }
            let k = if name.contains("circle") || name.contains("dot") || name.contains("oval") || name.contains("kreis") {
                Tip::Oval
            } else if name.contains("diamond") || name.contains("square") {
                Tip::Diamond
            } else if name.contains("open") || name.contains("line") && !name.contains("dimension") {
                Tip::Open
            } else if name.contains("concave") || name.contains("stealth") {
                Tip::Stealth
            } else {
                Tip::Triangle
            };
            let w = prop(chain, &format!("draw:marker-{which}-width")).and_then(|v| length(&v)).unwrap_or(300.0);
            let w = (self.px(w) / width).clamp(1.0, 60.0);
            (k, w, w)
        };
        let mut dash = Vec::new();
        if kind.as_deref() == Some("dash") {
            if let Some(e) = prop(chain, "draw:stroke-dash").and_then(|n| self.s.named.get(&("stroke-dash".to_string(), n))) {
                let x = self.s.styles;
                let size = |a: &str| x.attr(*e, a).and_then(|v| percent(&v).map(|p| p as f32).or_else(|| length(&v).map(|l| self.px(l) / width)));
                let gap = size("draw:distance").unwrap_or(1.0).max(0.1);
                for (n, l) in [("draw:dots1", "draw:dots1-length"), ("draw:dots2", "draw:dots2-length")] {
                    let n = x.attr(*e, n).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0).min(12);
                    let l = size(l).filter(|v| *v > 0.0).unwrap_or(1.0);
                    dash.extend((0..n).flat_map(|_| [l, gap]));
                }
            }
            if dash.is_empty() {
                dash = vec![4.0, 3.0];
            }
        }
        Some(Line { color: [c[0], c[1], c[2], (f64::from(c[3]) * alpha).round() as u8], width, dash, round: prop(chain, "svg:stroke-linecap").as_deref() == Some("round"), head: tip("start"), tail: tip("end") })
    }

    fn shadow(&self, chain: &[At<'a>]) -> Option<Shadow> {
        if prop(chain, "draw:shadow").as_deref() != Some("visible") {
            return None;
        }
        let n = |a: &str| prop(chain, a).and_then(|v| length(&v)).unwrap_or(0.0);
        let c = prop(chain, "draw:shadow-color").and_then(|c| hex(&c)).unwrap_or([0x80, 0x80, 0x80, 255]);
        let alpha = prop(chain, "draw:shadow-opacity").and_then(|v| percent(&v)).unwrap_or(1.0).clamp(0.0, 1.0);
        Some(Shadow { color: [c[0], c[1], c[2], (alpha * 255.0).round() as u8], dx: self.px(n("draw:shadow-offset-x")), dy: self.px(n("draw:shadow-offset-y")), blur: self.px(n("loext:shadow-blur")) })
    }

    // ---------- Text ----------

    /// Takes what one style says of letters over `p`.
    fn chars(&self, s: &At<'a>, p: &mut Pen) {
        let Some(e) = s.x.child(s.e, "style:text-properties") else { return };
        self.chars_of(s.x, e, p);
    }

    fn chars_of(&self, x: &Xml, e: usize, p: &mut Pen) {
        let c = &mut p.c;
        for (k, v, _) in xml::attrs(x.tag(e)) {
            let v = unescape(v);
            match k {
                "fo:font-size" => {
                    if let Some(q) = percent(&v) {
                        c.size *= q as f32;
                    } else if let Some(l) = length(&v) {
                        c.size = self.px(l);
                    }
                }
                "fo:font-weight" => c.bold = &*v == "bold" || v.parse::<u32>().is_ok_and(|n| n >= 600),
                "fo:font-style" => c.italic = &*v != "normal",
                "style:text-underline-style" => c.underline = &*v != "none",
                "style:text-line-through-style" => c.strike = &*v != "none",
                "style:text-line-through-type" => c.strike = c.strike || &*v != "none",
                "style:use-window-font-color" if &*v == "true" => p.auto = true,
                "style:font-name" | "fo:font-family" => {
                    let n = if k == "style:font-name" { self.s.font(&v) } else { v.into_owned() };
                    c.font = n.split(',').next().unwrap_or_default().trim().trim_matches(['\'', '"']).to_string();
                    (c.face, c.narrow) = font(&c.font);
                }
                "style:text-position" => {
                    let mut w = v.split_whitespace();
                    let size = |s: Option<&str>| s.and_then(percent).unwrap_or(0.58) as f32;
                    c.raise = match w.next().unwrap_or_default() {
                        "super" => 0.33,
                        "sub" => -0.33,
                        q => percent(q).unwrap_or(0.0) as f32,
                    };
                    if size(w.next()) >= 1.0 && c.raise == 0.0 {
                        c.raise = 0.0;
                    }
                }
                "fo:text-transform" => c.caps = if &*v == "uppercase" { 1 } else if c.caps == 1 { 0 } else { c.caps },
                "fo:font-variant" => c.caps = if &*v == "small-caps" { 2 } else if c.caps == 2 { 0 } else { c.caps },
                "fo:letter-spacing" => c.spacing = length(&v).map_or(0.0, |l| self.px(l)),
                "fo:background-color" | "style:text-background-color" => c.back = hex(&v),
                _ => {}
            }
        }
        if let Some(v) = x.attr(e, "fo:color").and_then(|v| hex(&v)) {
            let on = x.attr(e, "style:use-window-font-color").as_deref() == Some("true");
            if !on {
                (c.color, p.auto) = (v, false);
                if let Some(a) = x.attr(e, "loext:opacity").and_then(|v| percent(&v)) {
                    c.color[3] = (a.clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        }
    }

    /// Takes what one style says of paragraphs over `p`.
    fn para(&self, s: &At<'a>, p: &mut Para) {
        let Some(e) = s.x.child(s.e, "style:paragraph-properties") else { return };
        let x = s.x;
        let n = |a: &str| x.attr(e, a).and_then(|v| length(&v));
        let rtl = x.attr(e, "style:writing-mode").is_some_and(|m| m.starts_with("rl"));
        if let Some(a) = x.attr(e, "fo:text-align") {
            p.align = match &*a { "center" => 1, "end" if !rtl => 2, "start" if rtl => 2, "right" => 2, "justify" => 3, _ => 0 };
        }
        if let Some(v) = n("fo:margin-left") {
            p.left = self.px(v);
        }
        if let Some(v) = n("fo:margin-right") {
            p.right = self.px(v);
        }
        if let Some(v) = n("fo:text-indent") {
            p.first = self.px(v);
        }
        if let Some(v) = n("fo:margin-top") {
            p.before = Space::Exact(self.px(v));
        }
        if let Some(v) = n("fo:margin-bottom") {
            p.after = Space::Exact(self.px(v));
        }
        if let Some(v) = x.attr(e, "fo:line-height") {
            p.line = percent(&v).map(|q| Space::Times(q as f32)).or_else(|| length(&v).map(|l| Space::Exact(self.px(l)))).unwrap_or(p.line);
        }
    }

    /// Level `n`, from 1, of the list style `l`.
    fn level(&mut self, l: At<'a>, n: usize, pen: &Pen) -> Option<Level> {
        let x = l.x;
        let e = level_of(l, n)?;
        let room = room(l, n);
        let mut out = Level { left: room.0, label: room.1, own: room.2, bullet: None };
        let mut size = 1.0;
        let mut color = None;
        let mut face = String::new();
        if let Some(t) = x.child(e, "style:text-properties") {
            size = x.attr(t, "fo:font-size").and_then(|v| percent(&v)).unwrap_or(1.0) as f32;
            if x.attr(t, "style:use-window-font-color").as_deref() != Some("true") {
                color = x.attr(t, "fo:color").and_then(|v| hex(&v));
            }
            let mut q = pen.clone();
            q.c.font.clear();
            self.chars_of(x, t, &mut q);
            face = q.c.font;
        }
        let mark = match x.name(e) {
            "text:list-level-style-bullet" => x.attr(e, "text:bullet-char").map(|s| Mark::Text(symbol(&s, &face))),
            "text:list-level-style-number" => {
                let a = |n: &str| x.attr(e, n).map(|v| v.into_owned()).unwrap_or_default();
                count_name(&a("style:num-format"), a("style:num-prefix").trim(), a("style:num-suffix").trim()).map(|c| Mark::Count(c, a("text:start-value").parse().unwrap_or(1)))
            }
            _ => {
                if let Some(h) = x.child(e, "style:list-level-properties").and_then(|p| x.attr(p, "fo:height")).and_then(|v| length(&v)).filter(|h| *h > 0.0) {
                    size = -self.px(h);
                }
                x.attr(e, "xlink:href").and_then(|h| self.picture(&h)).map(Mark::Picture)
            }
        };
        out.bullet = mark.map(|mark| Bullet { mark, color, size });
        Some(out)
    }

    /// Reads the paragraphs and lists among the children of `e`.
    #[allow(clippy::too_many_arguments)]
    fn flow(&mut self, x: &'a Xml<'a>, e: usize, under: &Inherited<'a>, own: Option<&str>, lists: &[(usize, Option<At<'a>>)], header: bool, first: &Pen, src: &mut (usize, usize), out: &mut Vec<Para>) {
        for c in x.children(e) {
            match x.name(c) {
                "text:p" | "text:h" => {
                    let p = self.paragraph(At { x, e: c }, under, own, lists, header, first, src);
                    out.push(p);
                }
                "text:list" => {
                    let style = x.attr(c, "text:style-name").and_then(|n| self.s.list(&n, under.master)).or_else(|| lists.last().and_then(|l| l.1));
                    let mut now = lists.to_vec();
                    now.push((0, style));
                    for i in x.children(c) {
                        // A number an item starts at.
                        if let Some(l) = now.last_mut() {
                            l.0 = x.attr(i, "text:start-value").and_then(|v| v.parse().ok()).unwrap_or(0);
                        }
                        if now.len() < 12 {
                            self.flow(x, i, under, own, &now, x.name(i) == "text:list-header", first, src, out);
                        }
                    }
                }
                "text:section" | "text:list-item" | "text:list-header" => self.flow(x, c, under, own, lists, header, first, src, out),
                _ => {}
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paragraph(&mut self, at: At<'a>, under: &Inherited<'a>, own: Option<&str>, lists: &[(usize, Option<At<'a>>)], header: bool, first: &Pen, src: &mut (usize, usize)) -> Para {
        let x = at.x;
        let mut p = Para { src: src.0, level: lists.len().saturating_sub(1).min(8) as u8, ..Para::default() };
        src.0 += 1;
        let mut pen = first.clone();
        let name = at.attr("text:style-name").unwrap_or_default();
        // The object's styles for this depth, the object's own paragraph style, the paragraph's.
        let mut chain: Vec<At> = under.at(lists.len()).to_vec();
        chain.extend(own.map(|n| self.s.chain("paragraph", n, under.master)).unwrap_or_default().into_iter().filter(|s| s.x.name(s.e) != "style:default-style"));
        chain.extend(self.s.chain("paragraph", &name, under.master).into_iter().filter(|s| s.x.name(s.e) != "style:default-style"));
        for s in &chain {
            self.para(s, &mut p);
            self.chars(s, &mut pen);
        }
        if let Some((from, style)) = lists.last() {
            // The list's own style, else the one inside the object's style.
            let found = style.or_else(|| inner_list(under.at(lists.len())));
            if let Some(l) = found.and_then(|l| self.level(l, lists.len(), &pen)) {
                let (left, label) = (self.px(l.left), self.px(l.label));
                match l.own {
                    Some((m, i)) => (p.left, p.first) = (self.px(m), self.px(i)),
                    // Files of other programs say the same place in both.
                    None if (p.left - left - label).abs() < 0.5 && p.first < 0.0 => {}
                    None => {
                        p.left += left + label;
                        p.first -= label;
                    }
                }
                if !header {
                    p.bullet = l.bullet;
                    if let (Some(Bullet { mark: Mark::Count(_, n), .. }), true) = (&mut p.bullet, *from > 0) {
                        *n = *from as u32;
                    }
                }
            }
        }
        let mut t = Pieces { src: src.1, space: true, ..Pieces::default() };
        self.letters_in(x, at.e, &pen, under, &mut t, 0);
        src.1 = t.src + usize::from(t.open);
        p.end = t.runs.last().map(|r| r.look.clone()).unwrap_or_else(|| {
            // An empty paragraph may hold the looks of what is typed there.
            let mut pen = pen.clone();
            for e in x.inside(at.e).filter(|e| x.name(*e) == "text:span") {
                self.spanned(x, e, under, &mut pen);
            }
            shown(&pen, under)
        });
        p.runs = t.runs;
        p.runs.retain(|r| r.field || !r.text.is_empty());
        p
    }

    fn spanned(&self, x: &'a Xml<'a>, e: usize, under: &Inherited<'a>, pen: &mut Pen) {
        for s in self.s.chain("text", &x.attr(e, "text:style-name").unwrap_or_default(), under.master).iter().filter(|s| s.x.name(s.e) != "style:default-style") {
            self.chars(s, pen);
        }
    }

    fn letters_in(&self, x: &'a Xml<'a>, e: usize, pen: &Pen, under: &Inherited<'a>, t: &mut Pieces, deep: u32) {
        if deep > 40 || x.is_empty(e) {
            return;
        }
        let look = shown(pen, under);
        let (mut at, end) = x.inner(e);
        for c in x.children(e) {
            t.plain(&unescape(x.text((at, x.range(c).0))), &look);
            at = x.range(c).1;
            match x.name(c) {
                "text:s" => t.put(&" ".repeat(x.attr(c, "text:c").and_then(|n| n.parse().ok()).unwrap_or(1usize).min(4096)), &look),
                "text:tab" => t.put("\t", &look),
                "text:line-break" => t.put(&BREAK.to_string(), &look),
                "text:span" | "text:a" => {
                    let mut p = pen.clone();
                    if x.name(c) == "text:a" {
                        (p.c.link, p.c.underline, p.c.color, p.auto) = (true, true, self.colors[10], false);
                    } else {
                        self.spanned(x, c, under, &mut p);
                    }
                    t.cut();
                    let to = if x.name(c) == "text:a" { leads(x, c) } else { t.to.clone() };
                    let was = std::mem::replace(&mut t.to, to);
                    self.letters_in(x, c, &p, under, t, deep + 1);
                    t.cut();
                    t.to = was;
                }
                "text:page-number" => t.field(self.number.to_string(), &look, Some("slidenum")),
                "text:page-name" | "loext:page-name" => t.field(self.name.clone(), &look, Some("slidename")),
                "text:page-count" => t.field(self.pages.to_string(), &look, Some("slidecount")),
                "text:soft-page-break" | "office:annotation" | "office:annotation-end" | "text:bookmark" | "text:bookmark-start" | "text:bookmark-end" | "office:event-listeners" => {}
                "presentation:footer" | "presentation:header" | "presentation:date-time" => t.field(String::new(), &look, None),
                // One that was fixed says what it said.
                "text:date" | "text:time" if x.attr(c, "text:fixed").as_deref() != Some("true") => t.field(letters(x, c), &look, Some(if x.name(c) == "text:date" { "datetime" } else { "time" })),
                _ => t.field(letters(x, c), &look, None),
            }
        }
        t.plain(&unescape(x.text((at, end))), &look);
    }

    /// What a body of text starts from, before any style.
    fn pen(&self) -> Pen {
        let name = "Liberation Sans".to_string();
        let (face, narrow) = font(&name);
        Pen { c: Chars { size: self.px(18.0 * PT), color: self.colors[0], font: name, face, narrow, ..Chars::default() }, auto: true }
    }

    /// The text in `e` of an object with the styles `chain`.
    fn body(&mut self, x: &'a Xml<'a>, e: usize, at: At<'a>, chain: &[At<'a>], under: &Inherited<'a>, boxed: bool) -> Body {
        let n = |a: &str, d: f64| prop(chain, a).or_else(|| prop(chain, "fo:padding").filter(|_| a.starts_with("fo:padding"))).and_then(|v| length(&v)).unwrap_or(d);
        let mut b = Body { paras: Vec::new(), inset: [n("fo:padding-left", 250.0), n("fo:padding-top", 125.0), n("fo:padding-right", 250.0), n("fo:padding-bottom", 125.0)].map(|v| self.px(v)), ..Body::default() };
        b.valign = match prop(chain, "draw:textarea-vertical-align").as_deref() { Some("middle") => 1, Some("bottom") => 2, Some(_) => 0, None => u8::from(!boxed) };
        let grows = prop(chain, "draw:auto-grow-width").as_deref() == Some("true");
        b.wrap = !(prop(chain, "fo:wrap-option").as_deref() == Some("no-wrap") && !boxed || grows && boxed);
        b.turn = match prop(chain, "style:writing-mode").as_deref() { Some("tb-rl" | "tb" | "tb-lr") => 1, Some("bt-lr") => 3, _ => 0 };
        b.columns = prop_in(chain, "style:columns", "fo:column-count").and_then(|v| v.parse::<u8>().ok()).unwrap_or(1).clamp(1, 16);
        b.gap = prop_in(chain, "style:columns", "fo:column-gap").and_then(|v| length(&v)).map_or(0.0, |v| self.px(v));
        let shrinks = prop(chain, "draw:fit-to-size").is_some_and(|v| v == "shrink-to-fit") || prop(chain, "style:shrink-to-fit").as_deref() == Some("true");
        if shrinks {
            b.fit = Fit::Shrink;
            b.scale = prop(chain, "loext:fit-to-size-font-scale").or_else(|| prop(chain, "draw:fit-to-size-font-scale")).and_then(|v| percent(&v)).unwrap_or(0.0) as f32;
            b.closer = prop(chain, "loext:fit-to-size-spacing").or_else(|| prop(chain, "draw:fit-to-size-spacing")).and_then(|v| percent(&v)).map_or(0.0, |v| (1.0 - v).clamp(0.0, 0.5)) as f32;
        } else if prop(chain, "draw:auto-grow-height").map_or(boxed, |v| v == "true") {
            b.fit = Fit::Grow;
        }
        let own = at.attr("draw:text-style-name");
        let first = self.pen();
        self.flow(x, e, under, own.as_deref(), &[], false, &first, &mut (0, 0), &mut b.paras);
        if b.paras.is_empty() {
            let mut p = Para::default();
            let mut pen = first;
            let mut all = under.at(0).to_vec();
            all.extend(own.map(|n| self.s.chain("paragraph", &n, under.master)).unwrap_or_default().into_iter().filter(|s| s.x.name(s.e) != "style:default-style"));
            for s in &all {
                self.para(s, &mut p);
                self.chars(s, &mut pen);
            }
            p.end = shown(&pen, under);
            b.paras.push(p);
        }
        b
    }

    /// The styles the text of an object stands on, for every depth of its lists.
    fn inherited(&self, chain: &[At<'a>], master: bool, auto: Rgba) -> Inherited<'a> {
        let mut out = Inherited { levels: vec![chain.to_vec()], master, auto };
        // The places for text have a style for every level: Name-outline1 to 9.
        let named = |s: &At| s.attr("style:name").filter(|n| n.ends_with("-outline1"));
        if let Some((i, n)) = chain.iter().enumerate().rev().find_map(|(i, s)| Some((i, named(s)?))) {
            for level in 2..=9 {
                let name = format!("{}{level}", &n[..n.len() - 1]);
                if self.s.style("presentation", &name, false).is_none() {
                    break;
                }
                let mut c = self.s.chain("presentation", &name, false);
                c.extend_from_slice(&chain[i + 1..]);
                out.levels.push(c);
            }
        }
        out
    }

    // ---------- Objects ----------

    /// Reads an object of a page; `top` is what holds it on the page.
    #[allow(clippy::too_many_arguments)]
    fn one(&mut self, x: &'a Xml<'a>, e: usize, unit: usize, master: bool, ground: Rgba, out: &mut Vec<Element>, deep: u32) {
        if deep > 40 || !is_shape(x, e) {
            return;
        }
        if !self.hidden && x.attr(e, "draw:display").is_some_and(|v| matches!(&*v, "none" | "printer")) {
            self.hidden = true;
            let mut v = Vec::new();
            self.one(x, e, unit, master, ground, &mut v, deep + 1);
            self.hidden = false;
            self.unseen.append(&mut v);
            return;
        }
        if matches!(x.name(e), "draw:g" | "draw:a") {
            let from = out.len();
            for c in x.children(e) {
                self.one(x, c, unit, master, ground, out, deep + 1);
            }
            if let Some(id) = x.attr(e, "xml:id").or_else(|| x.attr(e, "draw:id")) {
                let all = out[from..].iter().filter_map(|e| Some(e.more.as_ref()?.src));
                self.ids.insert(id.into_owned(), if e == unit { vec![Aim { what: e, para: None, group: true }] } else { all.map(|what| Aim { what, para: None, group: false }).collect() });
            }
            return;
        }
        let at = At { x, e };
        let class = at.attr("presentation:class");
        let holder = class.as_deref().map(holder).filter(|h| !h.is_empty()).map(|h| (h.to_string(), String::new()));
        if class.is_some() && holder.is_none() {
            return;
        }
        let chain = chain_of(self.s, at, master);
        let Some(p) = spot(x, e) else { return };
        let u = self.unit;
        let mut m = More { src: e, slide: self.slide, unit, holder, angle: p.angle as f32, group: Some([u, 0.0, 0.0, u, 0.0, 0.0]), alpha: 1.0, ..More::default() };
        let mut el = Element { id: format!("f{e}-{}", out.len()), kind: "shape".into(), shape: "rect".into(), x: p.b[0] * u, y: p.b[1] * u, w: p.b[2] * u, h: p.b[3] * u, ..Element::default() };
        el.alt = ["svg:desc", "svg:title"].iter().find_map(|n| x.child(e, n)).map(|d| letters(x, d)).unwrap_or_default();
        let framed = x.name(e) == "draw:frame";
        m.fill = self.fill(&chain).unwrap_or_else(|| if framed || matches!(x.name(e), "draw:line" | "draw:connector" | "draw:measure") { Paint::None } else { Paint::Solid(prop(&chain, "draw:fill-color").and_then(|c| hex(&c)).unwrap_or([0x72, 0x9f, 0xcf, 255])) });
        m.line = self.line(&chain, !framed);
        m.shadow = self.shadow(&chain);
        let on = match &m.fill {
            Paint::None => ground,
            f => f.color().filter(|c| c[3] > 100).unwrap_or(ground),
        };
        let under = self.inherited(&chain, master, if light(on) { self.colors[0] } else { self.colors[1] });
        if framed {
            self.frame(at, &chain, &under, &mut el, &mut m);
        } else {
            self.form(at, &mut el, &mut m);
            if m.fixed.is_empty() && !matches!(x.name(e), "draw:line") {
                let any = x.children(e).any(|c| matches!(x.name(c), "text:p" | "text:h" | "text:list"));
                let full = any && x.inside(e).any(|c| matches!(x.name(c), "text:span" | "text:p" | "text:h") && !x.is_empty(c));
                if any {
                    let mut b = self.body(x, e, at, &chain, &under, false);
                    // Text next to a line stands in its middle.
                    if x.name(e) == "draw:connector" {
                        b.valign = 1;
                    }
                    m.body = Some(b).filter(|_| full || x.name(e) == "draw:custom-shape" || x.name(e) == "draw:rect");
                }
            }
        }
        // What is typed into an empty place for text begins at its first level.
        if m.holder.as_ref().is_some_and(|h| h.0 == "body") {
            if let Some(p) = m.body.as_mut().and_then(|b| b.paras.first_mut()).filter(|p| p.src == NEW) {
                self.first_level(p, &under);
            }
        }
        m.to = x.child(e, "office:event-listeners").and_then(|l| x.children(l).find(|c| x.name(*c) == "presentation:event-listener")).and_then(|l| match x.attr(l, "presentation:action").as_deref() {
            Some("next-page") => Some("#next".into()),
            Some("previous-page") => Some("#prev".into()),
            Some("first-page") => Some("#first".into()),
            Some("last-page") => Some("#last".into()),
            Some("stop") => Some("#end".into()),
            Some("show") => leads(x, l),
            _ => None,
        });
        let around = x.els[e].parent;
        if m.to.is_none() && around != lite_office::xml::NONE && x.name(around) == "draw:a" {
            m.to = leads(x, around);
        }
        if let Some(b) = &m.body {
            let empty = b.paras.iter().all(Para::is_empty);
            m.hint = empty && m.holder.is_some() && at.attr("presentation:placeholder").as_deref() == Some("true");
        }
        for (i, q) in x.inside(e).filter(|c| matches!(x.name(*c), "text:p" | "text:h")).enumerate() {
            if let Some(id) = x.attr(q, "xml:id").or_else(|| x.attr(q, "text:id")) {
                self.ids.insert(id.into_owned(), vec![Aim { what: e, para: Some(i), group: false }]);
            }
        }
        if let Some(id) = x.attr(e, "xml:id").or_else(|| x.attr(e, "draw:id")) {
            self.ids.insert(id.into_owned(), vec![Aim { what: e, para: None, group: false }]);
        }
        el.more = Some(Arc::new(m));
        plain(&mut el);
        out.push(el);
    }

    /// The outline of a drawn object, and its place when points give it.
    fn form(&mut self, at: At<'a>, el: &mut Element, m: &mut More) {
        let (x, e) = (at.x, at.e);
        let u = self.unit;
        let n = |a: &str| x.attr(e, a).and_then(|v| length(&v));
        match x.name(e) {
            "draw:line" | "draw:measure" | "draw:connector" => {
                let t = x.attr(e, "draw:transform").map_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0], |t| transform(&t));
                let end = |a: &str, b: &str| {
                    let (px, py) = (n(a).unwrap_or(0.0), n(b).unwrap_or(0.0));
                    ((t[0] * px + t[2] * py + t[4]) * u, (t[1] * px + t[3] * py + t[5]) * u)
                };
                let (a, b) = (end("svg:x1", "svg:y1"), end("svg:x2", "svg:y2"));
                m.angle = 0.0;
                m.fill = Paint::None;
                m.open = true;
                let straight = x.name(e) != "draw:connector" || x.attr(e, "draw:type").is_some_and(|t| t == "line") || x.attr(e, "svg:d").is_none();
                if straight {
                    (el.x, el.y, el.w, el.h) = (a.0, a.1, b.0 - a.0, b.1 - a.1);
                    el.shape = if m.line.as_ref().is_some_and(|l| l.tail.0 != Tip::None) { "arrow" } else { "line" }.into();
                    m.geo = Geo::Preset(if x.name(e) == "draw:connector" { "straightConnector1" } else { "line" }.into(), Vec::new());
                    if x.name(e) == "draw:measure" {
                        m.fixed = "object".into();
                    }
                    return;
                }
                // The way is written in hundredths of a millimeter of the page.
                let mut cmds = geometry::svg(&x.attr(e, "svg:d").unwrap_or_default());
                let Some(Cmd::M(x0, y0)) = cmds.first().copied() else { return };
                let c = geometry::bounds(&cmds).map(f64::from);
                (el.x, el.y) = (a.0 + (c[0] - f64::from(x0)) * u, a.1 + (c[1] - f64::from(y0)) * u);
                (el.w, el.h) = ((c[2] - c[0]) * u, (c[3] - c[1]) * u);
                let to = |x: &mut f32, y: &mut f32| (*x, *y) = (((f64::from(*x) - c[0]) * u) as f32, ((f64::from(*y) - c[1]) * u) as f32);
                for q in &mut cmds {
                    match q {
                        Cmd::M(x, y) | Cmd::L(x, y) => to(x, y),
                        Cmd::C(a, b, c, d, x, y) => {
                            to(a, b);
                            to(c, d);
                            to(x, y);
                        }
                        Cmd::Z => {}
                    }
                }
                m.geo = Geo::Paths(Shape { paths: vec![Outline { stroke: true, cmds, ..Outline::default() }], text: None }, el.w as f32, el.h as f32);
            }
            "draw:rect" => {
                let r = n("draw:corner-radius").or_else(|| n("svg:rx")).unwrap_or(0.0) * u;
                let side = el.w.abs().min(el.h.abs());
                if r > 0.0 && side > 0.0 {
                    m.geo = Geo::Preset("roundRect".into(), vec![("adj".into(), (r / side * 100_000.0).min(50_000.0))]);
                }
            }
            "draw:ellipse" | "draw:circle" => {
                if x.attr(e, "svg:width").is_none() {
                    let (rx, ry) = (n("svg:r").or_else(|| n("svg:rx")).unwrap_or(0.0), n("svg:r").or_else(|| n("svg:ry")).unwrap_or(0.0));
                    let (cx, cy) = (n("svg:cx").unwrap_or(0.0), n("svg:cy").unwrap_or(0.0));
                    (el.x, el.y, el.w, el.h) = ((cx - rx) * u, (cy - ry) * u, 2.0 * rx * u, 2.0 * ry * u);
                }
                let turn = |a: &str| x.attr(e, a).map_or(0.0, |v| angle(&v, false));
                // Against the clock in the file, with it here.
                let cut = vec![("adj1".to_string(), (360.0 - turn("draw:end-angle")).rem_euclid(360.0) * 60_000.0), ("adj2".to_string(), (360.0 - turn("draw:start-angle")).rem_euclid(360.0) * 60_000.0)];
                m.geo = match x.attr(e, "draw:kind").as_deref() {
                    Some("section") => Geo::Preset("pie".into(), cut),
                    Some("cut") => Geo::Preset("chord".into(), cut),
                    Some("arc") => Geo::Preset("arc".into(), cut),
                    _ => {
                        el.shape = "ellipse".into();
                        Geo::Preset("ellipse".into(), Vec::new())
                    }
                };
            }
            "draw:custom-shape" => {
                let Some(g) = x.child(e, "draw:enhanced-geometry") else { return };
                if x.attr(g, "draw:text-path").is_some_and(|v| v == "true") {
                    m.warp = "path".into();
                }
                let yes = |a: &str| x.attr(g, a).is_some_and(|v| v == "true");
                m.flip = (yes("draw:mirror-horizontal"), yes("draw:mirror-vertical"));
                let kind = x.attr(g, "draw:type").unwrap_or_default().into_owned();
                if kind == "ellipse" || kind == "ooxml-ellipse" {
                    el.shape = "ellipse".into();
                }
                // LibreOffice writes beside it what the standard has no word for.
                let path = x.attr(g, "drawooo:enhanced-path").or_else(|| x.attr(g, "draw:enhanced-path")).unwrap_or_default().into_owned();
                if path.trim().is_empty() || kind == "rectangle" || kind == "ooxml-rect" || kind == "mso-spt202" {
                    m.geo = match kind.strip_prefix("ooxml-") {
                        Some(n) if n != "rect" && geometry::preset(n).is_some() => Geo::Preset(n.into(), Vec::new()),
                        _ => Geo::Rect,
                    };
                    return;
                }
                let four: Vec<f64> = x.attr(g, "svg:viewBox").map(|v| v.split_whitespace().filter_map(|w| w.parse().ok()).collect()).unwrap_or_default();
                let view = <[f64; 4]>::try_from(four).unwrap_or([0.0, 0.0, 21_600.0, 21_600.0]);
                m.geo = Geo::Enhanced(Arc::new(Enhanced {
                    view,
                    path,
                    sizes: x.attr(g, "drawooo:sub-view-size").map(|v| v.split_whitespace().filter_map(|w| w.parse().ok()).collect::<Vec<f64>>().chunks_exact(2).map(|p| (p[0], p[1])).collect()).unwrap_or_default(),
                    text: x.attr(g, "draw:text-areas").unwrap_or_default().into_owned(),
                    equations: x.children(g).filter(|c| x.name(*c) == "draw:equation").filter_map(|c| Some((x.attr(c, "draw:name")?.into_owned(), x.attr(c, "draw:formula")?.into_owned()))).collect(),
                    modifiers: x.attr(g, "draw:modifiers").map(|v| v.split_whitespace().map(|w| w.parse().unwrap_or(0.0)).collect()).unwrap_or_default(),
                    mirror: (false, false),
                }));
            }
            "draw:polyline" | "draw:polygon" | "draw:path" => self.drawn(at, el, m, x.name(e) != "draw:polyline"),
            "draw:regular-polygon" => {
                let k = x.attr(e, "draw:corners").and_then(|v| v.parse::<usize>().ok()).unwrap_or(5).clamp(3, 200);
                let sharp = (x.attr(e, "draw:concave").as_deref() == Some("true")).then(|| 1.0 - x.attr(e, "draw:sharpness").and_then(|v| percent(&v)).unwrap_or(0.0));
                let (w, h) = (el.w, el.h);
                let total = if sharp.is_some() { 2 * k } else { k };
                let mut cmds: Vec<Cmd> = (0..total)
                    .map(|i| {
                        let r = if i % 2 == 1 { sharp.unwrap_or(1.0) } else { 1.0 };
                        let a = (i as f64 / total as f64 * 360.0 - 90.0).to_radians();
                        let (px, py) = ((w / 2.0 * (1.0 + r * a.cos())) as f32, (h / 2.0 * (1.0 + r * a.sin())) as f32);
                        if i == 0 { Cmd::M(px, py) } else { Cmd::L(px, py) }
                    })
                    .collect();
                cmds.push(Cmd::Z);
                m.geo = Geo::Paths(Shape { paths: vec![Outline { stroke: true, cmds, ..Outline::default() }], text: None }, w as f32, h as f32);
            }
            "draw:caption" => {}
            _ => m.fixed = "object".into(),
        }
    }

    /// `svg:d` or `draw:points` in its view box.
    fn drawn(&self, at: At, el: &mut Element, m: &mut More, closed: bool) {
        let (x, e) = (at.x, at.e);
        let view: Vec<f64> = x.attr(e, "svg:viewBox").map(|v| v.split_whitespace().filter_map(|w| w.parse().ok()).collect()).unwrap_or_default();
        let cmds = match x.attr(e, "draw:points") {
            Some(p) => {
                let v: Vec<f64> = p.split([' ', ',', '\n', '\t']).filter_map(|w| w.parse().ok()).collect();
                let mut c: Vec<Cmd> = v.chunks_exact(2).enumerate().map(|(i, q)| if i == 0 { Cmd::M(q[0] as f32, q[1] as f32) } else { Cmd::L(q[0] as f32, q[1] as f32) }).collect();
                if closed {
                    c.push(Cmd::Z);
                }
                c
            }
            None => geometry::svg(&x.attr(e, "svg:d").unwrap_or_default()),
        };
        let v = <[f64; 4]>::try_from(view).unwrap_or([0.0, 0.0, el.w / self.unit, el.h / self.unit]);
        if x.attr(e, "svg:width").is_none() {
            (el.w, el.h) = (v[2] * self.unit, v[3] * self.unit);
        }
        let k = (if v[2] > 0.0 { el.w / v[2] } else { self.unit }, if v[3] > 0.0 { el.h / v[3] } else { self.unit });
        let map = |px: f32, py: f32| (((f64::from(px) - v[0]) * k.0) as f32, ((f64::from(py) - v[1]) * k.1) as f32);
        let cmds = cmds.into_iter().map(|c| match c {
            Cmd::M(a, b) => { let p = map(a, b); Cmd::M(p.0, p.1) }
            Cmd::L(a, b) => { let p = map(a, b); Cmd::L(p.0, p.1) }
            Cmd::C(a, b, c, d, f, g) => { let (p, q, r) = (map(a, b), map(c, d), map(f, g)); Cmd::C(p.0, p.1, q.0, q.1, r.0, r.1) }
            Cmd::Z => Cmd::Z,
        }).collect::<Vec<_>>();
        if !cmds.iter().any(|c| matches!(c, Cmd::Z)) {
            m.fill = Paint::None;
            m.open = true;
        }
        m.geo = Geo::Paths(Shape { paths: vec![Outline { stroke: true, cmds, ..Outline::default() }], text: None }, el.w as f32, el.h as f32);
    }

    /// A text box, a picture, a table, a chart or another program's object.
    fn frame(&mut self, at: At<'a>, chain: &[At<'a>], under: &Inherited<'a>, el: &mut Element, m: &mut More) {
        let (x, e) = (at.x, at.e);
        let image = x.children(e).filter(|c| x.name(*c) == "draw:image").collect::<Vec<_>>();
        for c in x.children(e) {
            match x.name(c) {
                "draw:text-box" => {
                    el.kind = "text".into();
                    let r = x.attr(c, "draw:corner-radius").and_then(|v| length(&v)).unwrap_or(0.0) * self.unit;
                    let side = el.w.abs().min(el.h.abs());
                    if r > 0.0 && side > 0.0 {
                        m.geo = Geo::Preset("roundRect".into(), vec![("adj".into(), (r / side * 100_000.0).min(50_000.0))]);
                    }
                    // A box may give only the height it must have.
                    if x.attr(e, "svg:height").is_none() {
                        el.h = x.attr(c, "fo:min-height").and_then(|v| length(&v)).unwrap_or(1000.0) * self.unit;
                    }
                    m.body = Some(self.body(x, c, at, chain, under, true));
                    return;
                }
                "table:table" => {
                    el.kind = "table".into();
                    el.header = x.attr(c, "table:use-first-row-styles").as_deref() == Some("true");
                    m.table = Some(self.table(At { x, e: c }, under));
                    (m.fill, m.line) = (Paint::None, None);
                    return;
                }
                "draw:object" | "draw:object-ole" | "draw:plugin" | "draw:applet" | "draw:floating-frame" => {
                    m.fixed = if x.name(c) == "draw:plugin" { "media" } else { "object" }.into();
                    m.fill = Paint::None;
                    m.media = x.attr(c, "xlink:href").filter(|_| matches!(x.name(c), "draw:plugin" | "draw:object" | "draw:object-ole")).map(|h| h.trim_start_matches("./").into());
                    let at = x.attr(c, "xlink:href").map(|h| h.trim_start_matches("./").to_string()).unwrap_or_default();
                    if let Some(ch) = self.parts.get(&format!("{at}/content.xml")).and_then(|d| std::str::from_utf8(d).ok()).and_then(chart) {
                        (m.fixed, m.chart, m.media) = ("chart".into(), Some(ch), None);
                        return;
                    }
                    if m.fixed == "object" && !at.is_empty() && !super::beyond(&at) && !self.parts.contains_key(&at) && !self.parts.contains_key(&format!("{at}/content.xml")) {
                        // It is gone from the file: only its picture is there.
                        (m.fixed, m.media) = ("nothing".into(), None);
                    }
                    break;
                }
                "draw:image" => break,
                _ => {}
            }
        }
        let known = |r: &mut Self, c: usize| r.picture(&x.attr(c, "xlink:href")?);
        let mut found = None;
        for c in image {
            // The first is the best one; another stands in when it cannot be shown.
            if let Some(id) = known(self, c) {
                let shows = self.pics[&id].width > 0;
                if found.is_none() || shows {
                    found = Some(id);
                }
                if shows {
                    break;
                }
            }
        }
        if let Some(id) = found {
            el.kind = "image".into();
            m.alpha = prop(chain, "draw:image-opacity").and_then(|v| percent(&v)).unwrap_or(1.0) as f32;
            m.crop = self.crop(chain, &id);
            el.src = format!("media:{id}");
            m.flip.0 = prop(chain, "style:mirror").is_some_and(|v| v.contains("horizontal"));
            m.flip.1 = prop(chain, "style:mirror").is_some_and(|v| v.contains("vertical"));
        } else if m.fixed.is_empty() {
            m.fixed = "nothing".into();
        }
    }

    /// `fo:clip="rect(top, right, bottom, left)"` as shares of the picture.
    fn crop(&self, chain: &[At], id: &str) -> [f32; 4] {
        let Some(v) = prop(chain, "fo:clip") else { return [0.0; 4] };
        let Some(list) = v.strip_prefix("rect(").and_then(|v| v.strip_suffix(')')) else { return [0.0; 4] };
        let n: Vec<f64> = list.split([',', ' ']).filter(|w| !w.is_empty()).map(|w| length(w).unwrap_or(0.0)).collect();
        let (Ok([t, r, b, l]), Some(p)) = (<[f64; 4]>::try_from(n), self.pics.get(id)) else { return [0.0; 4] };
        let (dx, dy) = density(&p.bytes);
        let (w, h) = (f64::from(p.width) * 2540.0 / dx, f64::from(p.height) * 2540.0 / dy);
        if w <= 0.0 || h <= 0.0 {
            return [0.0; 4];
        }
        [l / w, t / h, r / w, b / h].map(|v| v.clamp(-10.0, 0.99) as f32)
    }

    fn table(&mut self, at: At<'a>, under: &Inherited<'a>) -> Table {
        let x = at.x;
        let master = under.master;
        let on = |a: &str| x.attr(at.e, a).as_deref() == Some("true");
        let on = ["first-row", "last-row", "first-column", "last-column", "banding-rows", "banding-columns"].map(|n| on(&format!("table:use-{n}-styles")));
        let template = x.attr(at.e, "table:template-name").and_then(|n| self.s.named.get(&("table-template".to_string(), n.into_owned())).copied());
        let color = under.auto;
        let mut general: Vec<At<'a>> = Vec::new();
        let style = template.map(|t| {
            let s = self.s.styles;
            let mut chains = ["table:body", "table:odd-rows", "table:even-rows", "table:odd-columns", "table:even-columns", "table:first-column", "table:last-column", "table:last-row", "table:first-row"].map(|n| {
                let name = s.child(t, n).and_then(|c| s.attr(c, "table:style-name").or_else(|| s.attr(c, "text:style-name")));
                name.map(|n| self.s.chain("table-cell", &n, false)).unwrap_or_default()
            });
            general.clone_from(&chains[0]);
            // Counted from the top when there is no row of titles.
            if !on[0] {
                chains.swap(1, 2);
            }
            if !on[2] {
                chains.swap(3, 4);
            }
            let parts = chains.map(|c| self.table_part(&c));
            Arc::new(TableStyle { on, parts, color })
        });
        let mut out = Table { style: style.clone(), ..Table::default() };
        let mut columns = Vec::new();
        let mut rows = Vec::new();
        nested(x, at.e, "table:table-column", &["table:table-columns", "table:table-header-columns", "table:table-column-group"], &mut columns);
        nested(x, at.e, "table:table-row", &["table:table-rows", "table:table-header-rows", "table:table-row-group"], &mut rows);
        let many = |e: usize, a: &str| x.attr(e, a).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 1024);
        let size = |r: &Self, family: &str, e: usize, names: [&str; 2]| {
            let c = r.s.chain(family, &x.attr(e, "table:style-name").unwrap_or_default(), master);
            names.iter().find_map(|n| prop(&c, n)).and_then(|v| length(&v)).map_or(0.0, |v| r.px(v))
        };
        let mut column_styles = Vec::new();
        for c in columns {
            let w = size(self, "table-column", c, ["style:column-width", "style:rel-column-width"]);
            for _ in 0..many(c, "table:number-columns-repeated") {
                out.cols.push((w, c));
                column_styles.push(x.attr(c, "table:default-cell-style-name").map(|v| v.into_owned()));
            }
        }
        let mut grid: Vec<(usize, Vec<usize>)> = Vec::new();
        for r in rows {
            let mut cells = Vec::new();
            for c in x.children(r).filter(|c| matches!(x.name(*c), "table:table-cell" | "table:covered-table-cell")) {
                cells.extend((0..many(c, "table:number-columns-repeated")).map(|_| c));
            }
            for _ in 0..many(r, "table:number-rows-repeated") {
                grid.push((r, cells.clone()));
            }
        }
        let n = grid.len();
        for (ri, (r, cells)) in grid.into_iter().enumerate() {
            out.rows.push((size(self, "table-row", r, ["style:row-height", "style:min-row-height"]), r));
            let by_row = x.attr(r, "table:default-cell-style-name").map(|v| v.into_owned());
            let mut row = Vec::new();
            for (ci, tc) in cells.iter().enumerate() {
                let mut c = Cell { cols: many(*tc, "table:number-columns-spanned"), rows: many(*tc, "table:number-rows-spanned"), covered: x.name(*tc) == "table:covered-table-cell", src: *tc, ..Cell::default() };
                let name = x.attr(*tc, "table:style-name").map(|v| v.into_owned()).or_else(|| by_row.clone()).or_else(|| column_styles.get(ci).cloned().flatten());
                let mut chain = general.clone();
                let own = self.s.chain("table-cell", name.as_deref().unwrap_or("default"), master);
                let mut look = CellLook { color, ..CellLook::default() };
                if let Some(st) = &style {
                    look = st.look((ri, ci), (n, cells.len()), (c.rows, c.cols));
                }
                (c.fill, c.edges) = (look.fill.clone(), look.edges.clone());
                // Over the template only what the cell's own style says.
                let own: Vec<At> = if style.is_some() { own.into_iter().filter(|s| s.x.name(s.e) != "style:default-style" && !(s.attr("style:name").as_deref() == Some("default"))).collect() } else { own };
                if let Some(f) = self.fill(&own).or_else(|| prop(&own, "draw:fill-color").and_then(|c| hex(&c)).map(Paint::Solid)).or_else(|| prop(&own, "fo:background-color").map(|v| hex(&v).map_or(Paint::None, Paint::Solid))) {
                    c.fill = f;
                }
                for (k, side) in ["fo:border-left", "fo:border-right", "fo:border-top", "fo:border-bottom"].iter().enumerate() {
                    if let Some(v) = prop(&own, side).or_else(|| prop(&own, "fo:border")) {
                        c.edges[k] = self.border(&v);
                    }
                }
                chain.extend(own);
                let on = c.fill.color().filter(|c| c[3] > 100);
                let auto = on.map_or(look.color, |c| if light(c) { self.colors[0] } else { self.colors[1] });
                let mut bare = self.inherited(&chain, master, auto);
                bare.levels.truncate(1);
                let mut b = self.body(x, *tc, At { x, e: *tc }, &chain, &bare, true);
                b.fit = Fit::None;
                if prop(&chain, "draw:textarea-vertical-align").is_none() {
                    b.valign = match prop(&chain, "style:vertical-align").as_deref() { Some("middle") => 1, Some("bottom") => 2, _ => 0 };
                }
                // The template's looks stand over the general ones, under the cell's own.
                if style.is_some() {
                    self.templated(&mut b, &look, &chain[general.len().min(chain.len())..], x, *tc, master);
                }
                c.body = b;
                row.push(c);
            }
            while row.len() < out.cols.len() {
                row.push(Cell { cols: 1, rows: 1, src: NEW, ..Cell::default() });
            }
            out.cells.push(row);
        }
        let wide = out.cells.iter().map(Vec::len).max().unwrap_or(0);
        while out.cols.len() < wide {
            let w = out.cols.last().map_or(40.0, |c| c.0);
            out.cols.push((w, NEW));
        }
        for r in &mut out.cells {
            while r.len() < wide {
                r.push(Cell { cols: 1, rows: 1, src: NEW, ..Cell::default() });
            }
        }
        out
    }

    /// Bold and color of a place of the template, where the cell, its paragraphs and its
    /// spans say nothing of them.
    fn templated(&self, b: &mut Body, look: &CellLook, own: &[At<'a>], x: &'a Xml<'a>, cell: usize, master: bool) {
        let says = |names: &[&str]| {
            let texts = x.inside(cell).filter_map(|e| {
                let family = match x.name(e) { "text:p" | "text:h" => "paragraph", "text:span" => "text", _ => return None };
                Some(self.s.chain(family, &x.attr(e, "text:style-name")?, master).into_iter().filter(|s| s.x.name(s.e) != "style:default-style").collect::<Vec<_>>())
            });
            own.iter().map(|s| vec![*s]).chain(texts).any(|c| names.iter().any(|n| prop(&c, n).is_some()))
        };
        let (bold, color) = (!says(&["fo:font-weight"]), !says(&["fo:color", "style:use-window-font-color"]));
        b.all(&|c| {
            if bold {
                c.bold = look.bold;
            }
            if color {
                c.color = look.color;
            }
        });
    }

    fn table_part(&mut self, chain: &[At<'a>]) -> TablePart {
        let mut out = TablePart::default();
        if chain.is_empty() {
            return out;
        }
        out.bold = prop(chain, "fo:font-weight").map(|v| v == "bold");
        out.color = prop(chain, "fo:color").and_then(|v| hex(&v));
        out.fill = self.fill(chain).or_else(|| prop(chain, "draw:fill-color").and_then(|c| hex(&c)).map(Paint::Solid));
        for (k, side) in ["fo:border-left", "fo:border-right", "fo:border-top", "fo:border-bottom", "fo:border-top", "fo:border-left"].iter().enumerate() {
            out.sides[k] = prop(chain, side).or_else(|| prop(chain, "fo:border")).map(|v| self.border(&v));
        }
        out
    }

    /// `0.5pt solid #000000`.
    fn border(&self, v: &str) -> Option<Line> {
        let mut l = Line { width: self.px(35.0), ..Line::default() };
        for w in v.split_whitespace() {
            match w {
                "none" | "hidden" => return None,
                "dashed" => l.dash = vec![4.0, 3.0],
                "fine-dashed" => l.dash = vec![3.0, 1.0],
                "dotted" => l.dash = vec![1.0, 1.0],
                "dash-dot" => l.dash = vec![4.0, 3.0, 1.0, 3.0],
                "dash-dot-dot" => l.dash = vec![3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
                _ => {
                    if let Some(c) = hex(w) {
                        l.color = c;
                    } else if let Some(n) = length(w) {
                        l.width = self.px(n);
                    }
                }
            }
        }
        (l.width > 0.0).then_some(l)
    }
}

/// An attribute of an element inside the properties (`style:columns`).
fn prop_in(chain: &[At], child: &str, name: &str) -> Option<String> {
    chain.iter().rev().find_map(|s| s.x.children(s.e).filter(|c| s.x.local(*c).ends_with("-properties")).find_map(|c| s.x.attr(s.x.child(c, child)?, name)).map(|v| v.into_owned()))
}

/// Elements called `name` below `e`, through the groups there may be.
pub fn nested(x: &Xml, e: usize, name: &str, groups: &[&str], out: &mut Vec<usize>) {
    for c in x.children(e) {
        if x.name(c) == name {
            out.push(c);
        } else if groups.contains(&x.name(c)) {
            nested(x, c, name, groups, out);
        }
    }
}

/// The dots an inch a picture says it has, 96 when it says nothing.
pub fn density(b: &[u8]) -> (f64, f64) {
    let fine = |x: f64, y: f64| if (10.0..=5000.0).contains(&x) && (10.0..=5000.0).contains(&y) { (x, y) } else { (96.0, 96.0) };
    if b.starts_with(&[0x89, b'P', b'N', b'G']) {
        let mut at = 8;
        while let Some(h) = b.get(at..at + 8) {
            let n = u32::from_be_bytes([h[0], h[1], h[2], h[3]]) as usize;
            if &h[4..8] == b"pHYs" {
                let Some(d) = b.get(at + 8..at + 17) else { break };
                let v = |i: usize| f64::from(u32::from_be_bytes([d[i], d[i + 1], d[i + 2], d[i + 3]])) * 0.0254;
                return if d[8] == 1 { fine(v(0), v(4)) } else { (96.0, 96.0) };
            }
            if &h[4..8] == b"IDAT" {
                break;
            }
            at = at.saturating_add(n).saturating_add(12);
        }
    } else if b.starts_with(&[0xff, 0xd8, 0xff, 0xe0]) && b.get(6..11) == Some(b"JFIF\0") {
        if let Some(d) = b.get(13..18) {
            let (x, y) = (f64::from(u16::from_be_bytes([d[1], d[2]])), f64::from(u16::from_be_bytes([d[3], d[4]])));
            return match d[0] { 1 => fine(x, y), 2 => fine(x * 2.54, y * 2.54), _ => (96.0, 96.0) };
        }
    }
    (96.0, 96.0)
}

/// Letters of a paragraph as they are gathered: what stands together in one span is
/// one piece.
#[derive(Default)]
struct Pieces {
    runs: Vec<Run>,
    src: usize,
    /// The piece at `src` has begun.
    open: bool,
    /// The last sign was a space, or nothing came yet: the next space does not count.
    space: bool,
    /// Where the link around it leads.
    to: Option<Arc<str>>,
}

impl Pieces {
    fn cut(&mut self) {
        if self.open {
            (self.src, self.open) = (self.src + 1, false);
        }
    }

    fn put(&mut self, s: &str, look: &Chars) {
        if s.is_empty() {
            return;
        }
        if self.open {
            if let Some(r) = self.runs.last_mut() {
                r.text.push_str(s);
            }
        } else {
            self.runs.push(Run { text: s.into(), look: look.clone(), src: self.src, to: self.to.clone(), ..Run::default() });
            self.open = true;
        }
        self.space = false;
    }

    /// Text as it stands between tags: many spaces and line ends count as one.
    fn plain(&mut self, s: &str, look: &Chars) {
        let mut t = String::new();
        let mut space = self.space;
        for c in s.chars() {
            if matches!(c, ' ' | '\t' | '\r' | '\n') {
                if !space {
                    t.push(' ');
                }
                space = true;
            } else if !c.is_control() {
                t.push(c);
                space = false;
            }
        }
        self.put(&t, look);
        self.space = space;
    }

    fn field(&mut self, s: String, look: &Chars, what: Option<&str>) {
        self.cut();
        self.runs.push(Run { text: s.replace(['\n', '\r', '\t'], " "), look: look.clone(), src: self.src, field: true, to: what.map(Arc::from) });
        self.src += 1;
        self.space = false;
    }
}

/// The looks with the window's color worked out.
fn shown(p: &Pen, under: &Inherited) -> Chars {
    let mut c = p.c.clone();
    if p.auto {
        c.color = under.auto;
        c.auto = Some(under.auto);
    }
    c
}

/// A chart from the values its own part keeps.
pub fn chart(s: &str) -> Option<Chart> {
    let x = Xml::parse(s.trim_start_matches('\u{feff}'))?;
    let c = (0..x.els.len()).find(|e| x.name(*e) == "chart:chart")?;
    let area = x.child(c, "chart:plot-area")?;
    let styles: HashMap<String, usize> = x.child(0, "office:automatic-styles").into_iter().flat_map(|a| x.children(a)).filter_map(|e| Some((x.attr(e, "style:name")?.into_owned(), e))).collect();
    let says = |e: usize, n: &str| {
        let s = *styles.get(&*x.attr(e, "chart:style-name")?)?;
        x.children(s).find_map(|p| x.attr(p, n)).map(|v| v.into_owned())
    };
    let class = |e: usize| x.attr(e, "chart:class").map(|v| v.rsplit(':').next().unwrap_or_default().to_string());
    let across = says(area, "chart:vertical").as_deref() == Some("true");
    let kind = |k: &str| match k {
        "bar" if across => "bar",
        "bar" | "gantt" => "column",
        "line" | "stock" => "line",
        "radar" | "filled-radar" => "radar",
        "area" | "surface" => "area",
        "circle" => "pie",
        "ring" => "doughnut",
        _ => "scatter",
    }
    .to_string();
    let main = class(c).unwrap_or_default();
    let mut out = Chart { kind: kind(&main), title: x.child(c, "chart:title").map(|t| letters(&x, t)).unwrap_or_default(), legend: x.child(c, "chart:legend").is_some(), ..Chart::default() };
    let mark = |e: usize| match says(e, "chart:data-label-number").as_deref() {
        Some("percentage" | "value-and-percentage") => Some("percent"),
        Some("value") => Some("value"),
        _ => None,
    };
    out.shares = says(area, "chart:percentage").as_deref() == Some("true");
    let all = mark(area);
    for a in x.children(area).filter(|e| x.name(*e) == "chart:axis") {
        let title = x.child(a, "chart:title").map(|t| letters(&x, t)).unwrap_or_default();
        let second = x.attr(a, "chart:name").is_some_and(|n| n.starts_with("secondary"));
        match x.attr(a, "chart:dimension").as_deref() {
            Some("x") if !second => {
                out.across = title;
                let end = |k: &str| says(a, k).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
                if out.kind == "scatter" {
                    out.along = (end("chart:minimum"), end("chart:maximum"));
                }
                out.reversed = says(a, "chart:reverse-direction").as_deref() == Some("true");
            }
            Some("y") => {
                let end = |k: &str| says(a, k).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
                out.up[usize::from(second)] = Axis { title, ends: (end("chart:minimum"), end("chart:maximum")) };
            }
            _ => {}
        }
    }
    out.stacked = says(area, "chart:stacked").as_deref() == Some("true") || says(area, "chart:percentage").as_deref() == Some("true");
    // The table beside it: the first row names the series, the first column the places.
    let mut rows = Vec::new();
    if let Some(t) = x.child(c, "table:table") {
        nested(&x, t, "table:table-row", &["table:table-rows", "table:table-header-rows"], &mut rows);
    }
    let cells: Vec<Vec<(String, Option<f64>)>> = rows
        .iter()
        .take(4096)
        .map(|r| {
            let mut v = Vec::new();
            for c in x.children(*r).filter(|c| x.name(*c) == "table:table-cell") {
                let n = x.attr(c, "table:number-columns-repeated").and_then(|n| n.parse::<usize>().ok()).unwrap_or(1).clamp(1, 256);
                let one = (letters(&x, c), x.attr(c, "office:value").and_then(|v| v.parse().ok()).filter(|v: &f64| v.is_finite()));
                v.extend((0..n).map(|_| one.clone()));
            }
            v
        })
        .collect();
    let (head, body) = cells.split_first()?;
    out.names = body.iter().map(|r| r.first().map(|c| c.0.clone()).unwrap_or_default()).collect();
    let column = |i: usize| body.iter().map(|r| r.get(i).and_then(|c| c.1)).collect::<Vec<_>>();
    let own: Vec<usize> = x.children(area).filter(|e| x.name(*e) == "chart:series").collect();
    let mut at = 1;
    let mut xs: Vec<f64> = Vec::new();
    for (i, s) in own.iter().enumerate() {
        for _ in x.children(*s).filter(|e| x.name(*e) == "chart:domain") {
            xs = column(at).into_iter().map(|v| v.unwrap_or(0.0)).collect();
            at += 1;
        }
        // `local-table.$C$2:.$C$5` names the column itself.
        let named = x.attr(*s, "chart:values-cell-range-address").and_then(|a| {
            let c: String = a.rsplit_once('.').map_or(&*a, |p| p.0).split('.').nth(1)?.trim_start_matches('$').chars().take_while(char::is_ascii_uppercase).collect();
            c.bytes().try_fold(0usize, |n, b| n.checked_mul(26)?.checked_add(usize::from(b - b'A') + 1))?.checked_sub(1)
        });
        let k = named.filter(|k| *k < head.len()).unwrap_or(at);
        at = k + 1;
        let color = says(*s, "draw:fill-color").filter(|_| kind(&class(*s).unwrap_or(main.clone())) != "line" && kind(&class(*s).unwrap_or(main.clone())) != "radar").or_else(|| says(*s, "svg:stroke-color")).or_else(|| says(*s, "draw:fill-color")).and_then(|c| hex(&c));
        // What a line says of its own numbers goes before what all do.
        let told = if says(*s, "chart:data-label-number").is_some() { mark(*s) } else { all };
        if let (true, Some(w)) = (out.says.is_empty(), told) {
            out.says = w.into();
        }
        let joined = class(*s).unwrap_or(main.clone()) == "scatter" && says(*s, "draw:stroke").as_deref() != Some("none");
        let second = x.attr(*s, "chart:attached-axis").is_some_and(|a| a.starts_with("secondary"));
        out.series.push(Series { second, mute: told.is_none(), joined, name: head.get(k).map(|c| c.0.clone()).unwrap_or_default(), values: column(k), xs: xs.clone(), color: color.or(Some(COLORS[4 + i % 6])), kind: kind(&class(*s).unwrap_or(main.clone())) });
    }
    out.series.iter_mut().for_each(|s| s.mute &= !out.says.is_empty());
    Some(out)
}

/// Where a link leads.
fn leads(x: &Xml, e: usize) -> Option<Arc<str>> {
    x.attr(e, "xlink:href").filter(|h| !h.is_empty()).map(|h| h.as_ref().into())
}

/// The remarks on a page.
fn comments(x: &Xml, page: usize, unit: f64) -> Vec<Comment> {
    let at = |e: usize, n: &str| x.attr(e, n).and_then(|v| length(&v)).unwrap_or(0.0) * unit;
    let says = |e: usize, n: &str| x.child(e, n).map(|c| letters(x, c)).unwrap_or_default();
    x.children(page)
        .filter(|c| x.name(*c) == "office:annotation")
        .map(|c| {
            let lines: Vec<String> = x.inside(c).filter(|p| x.name(*p) == "text:p").map(|p| letters(x, p)).collect();
            Comment { author: says(c, "dc:creator"), date: says(c, "dc:date"), text: lines.join("\n"), x: at(c, "svg:x"), y: at(c, "svg:y") }
        })
        .collect()
}

/// The pages of the presentation.
pub fn pages(x: &Xml) -> Vec<usize> {
    let body = x.child(0, "office:body").and_then(|b| x.child(b, "office:presentation"));
    body.into_iter().flat_map(|b| x.children(b)).filter(|c| x.name(*c) == "draw:page").collect()
}

/// The box of a page's notes with their text: one line a paragraph.
pub fn notes_of(x: &Xml, page: usize) -> Option<(usize, String)> {
    let n = x.child(page, "presentation:notes")?;
    let f = x.children(n).find(|c| x.attr(*c, "presentation:class").is_some_and(|c| c == "notes"))?;
    let b = x.child(f, "draw:text-box")?;
    if x.attr(f, "presentation:placeholder").is_some_and(|v| v == "true") {
        return Some((b, String::new()));
    }
    let line = |p: usize| {
        let mut t = Pieces { space: true, ..Pieces::default() };
        fn go(x: &Xml, e: usize, t: &mut Pieces) {
            let look = Chars::default();
            let (mut at, end) = x.inner(e);
            for c in x.children(e) {
                t.plain(&unescape(x.text((at, x.range(c).0))), &look);
                at = x.range(c).1;
                match x.name(c) {
                    "text:s" => t.put(&" ".repeat(x.attr(c, "text:c").and_then(|n| n.parse().ok()).unwrap_or(1usize).min(4096)), &look),
                    "text:tab" => t.put("\t", &look),
                    "text:line-break" => t.put("\n", &look),
                    "office:annotation" => {}
                    _ => go(x, c, t),
                }
            }
            if !x.is_empty(e) {
                t.plain(&unescape(x.text((at, end))), &look);
            }
        }
        go(x, p, &mut t);
        t.runs.into_iter().map(|r| r.text).collect::<String>()
    };
    Some((b, x.inside(b).filter(|c| matches!(x.name(*c), "text:p" | "text:h")).map(line).collect::<Vec<_>>().join("\n")))
}

/// The transition of a page by the names there are here.
fn transition(chain: &[At]) -> String {
    let kind = prop(chain, "smil:type").or_else(|| prop(chain, "presentation:transition-style"));
    match kind.as_deref() {
        None | Some("none" | "") => "none",
        Some("pushWipe") => "push",
        Some("zoom") => "zoom",
        Some(k) if k == "slideWipe" || k.starts_with("move-from") || k.starts_with("uncover") => "slide",
        Some(_) => "fade",
    }
    .into()
}

/// What each click brings in.
fn builds(x: &Xml, page: usize, ids: &timing::Ids, all: &[Element]) -> Vec<Vec<(usize, Option<usize>)>> {
    let Some(main) = x.inside(page).find(|e| x.name(*e) == "anim:seq" && x.attr(*e, "presentation:node-type").is_some_and(|n| n == "main-sequence")) else { return Vec::new() };
    let mut out = Vec::new();
    for click in x.children(main) {
        let mut step: Vec<(usize, Option<usize>)> = Vec::new();
        for e in x.inside(click).filter(|e| x.attr(*e, "presentation:preset-class").is_some_and(|c| c == "entrance")) {
            for t in std::iter::once(e).chain(x.inside(e)) {
                let Some(hits) = x.attr(t, "smil:targetElement").or_else(|| x.attr(t, "anim:targetElement")).and_then(|i| ids.get(&*i)) else { continue };
                timing::step(hits, all, &mut step);
            }
        }
        if !step.is_empty() {
            out.push(step);
        }
    }
    out
}

/// How many kinds of layout every master offers.
pub const KINDS: usize = 6;

/// The kinds of layout every master offers: the places by their kind and box, in shares
/// of the master's own room for text.
const LAYOUTS: [(&str, &[(&str, [f64; 4])]); KINDS] = [
    ("title", &[("title", [0.0, 0.0, 1.0, 1.0]), ("subTitle", [0.0, 0.0, 1.0, 1.0])]),
    ("content", &[("title", [0.0, 0.0, 1.0, 1.0]), ("body", [0.0, 0.0, 1.0, 1.0])]),
    ("two", &[("title", [0.0, 0.0, 1.0, 1.0]), ("body", [0.0, 0.0, 0.488, 1.0]), ("body", [0.512, 0.0, 0.488, 1.0])]),
    ("only", &[("title", [0.0, 0.0, 1.0, 1.0])]),
    ("centered", &[("subTitle", [0.0, 0.0, 1.0, 1.0])]),
    ("blank", &[]),
];

/// Which of [`LAYOUTS`] a page with these places stands on.
pub fn layout_of(kinds: &[&str]) -> usize {
    let n = |k: &str| kinds.iter().filter(|x| **x == k).count();
    match (n("title"), n("subTitle"), n("body")) {
        (1.., 1.., _) => 0,
        (1.., 0, 1) => 1,
        (1.., 0, 2..) => 2,
        (1.., 0, 0) => 3,
        (0, 1.., _) | (0, 0, 1..) => 4,
        _ => 5,
    }
}

/// Now, as a date style of the file writes it.
fn today(style: Option<At>) -> String {
    let now = lite_office::files::now();
    let part = |f: &str| lite_office::files::local_time(now, f);
    // Names in the user's language: the month and the day of the week.
    let named = |key: &str, n: usize, long: bool| {
        let key = if long { key.to_string() } else { format!("{key}Short") };
        crate::t(&key).split(',').nth(n).unwrap_or_default().replace('%', "%%")
    };
    let number = |f: &str| part(f).parse::<usize>().unwrap_or(1).max(1) - 1;
    let mut form = String::new();
    if let Some(At { x, e }) = style {
        for c in x.children(e) {
            let long = x.attr(c, "number:style").as_deref() == Some("long");
            let worded = x.attr(c, "number:textual").as_deref() == Some("true");
            form += &match x.name(c) {
                "number:month" if worded => named("lite.office.months", number("%m"), long),
                "number:day-of-week" => named("lite.office.weekdays", number("%u"), long),
                "number:text" => letters(x, c).replace('%', "%%"),
                n => match n {
                    "number:day" if long => "%d",
                    "number:day" => "%-d",
                    "number:month" if long => "%m",
                    "number:month" => "%-m",
                    "number:year" if long => "%Y",
                    "number:year" => "%y",
                    "number:hours" if long => "%H",
                    "number:hours" => "%-H",
                    "number:minutes" => "%M",
                    "number:seconds" => "%S",
                    "number:am-pm" => "%p",
                    _ => "",
                }
                .to_string(),
            };
        }
    }
    if form.trim().is_empty() {
        form = "%Y-%m-%d".into();
    }
    part(&form)
}

pub fn read(parts: &Parts, pics: &mut Pictures) -> Option<Read> {
    let text = |n: &str| parts.get(n).and_then(|d| std::str::from_utf8(d).ok()).map(|s| s.trim_start_matches('\u{feff}'));
    let content = Xml::parse(text("content.xml")?)?;
    let styles = text("styles.xml").and_then(Xml::parse).unwrap_or(Xml::parse("<office:document-styles/>")?);
    if content.els.is_empty() || content.child(0, "office:body").and_then(|b| content.child(b, "office:presentation")).is_none() {
        return None;
    }
    let sheets = Sheets::new(&content, &styles);
    let (x, y) = (&content, &styles);
    let list = pages(x);
    let masters: Vec<usize> = y.child(0, "office:master-styles").into_iter().flat_map(|m| y.children(m)).filter(|c| y.name(*c) == "style:master-page").collect();
    let name = |e: usize| y.attr(e, "style:name").unwrap_or_default().into_owned();
    // Whose theme gives the colors: the first slide's.
    let first = list.first().and_then(|p| x.attr(*p, "draw:master-page-name")).and_then(|n| masters.iter().find(|m| name(**m) == *n)).or(masters.first());
    // All slides have one size: the first that can be shown (a canvas of all the slides
    // is five meters wide), so that it stays when slides come and go.
    let page = masters.iter().filter_map(|m| y.attr(*m, "style:page-layout-name")).filter_map(|n| {
        let l = y.child(0, "office:automatic-styles").into_iter().flat_map(|a| y.children(a)).find(|c| y.name(*c) == "style:page-layout" && y.attr(*c, "style:name").is_some_and(|v| v == n))?;
        let p = y.child(l, "style:page-layout-properties")?;
        let v = |a: &str| y.attr(p, a).and_then(|v| length(&v)).filter(|v| *v > 0.0);
        Some((v("fo:page-width")?, v("fo:page-height")?))
    }).find(|p| p.0.max(p.1) <= 142_300.0);
    let (w, h) = page.unwrap_or((28_000.0, 15_750.0));
    let unit = 640.0 / w;
    let mut design = Design { height: h * unit, unit, point: PT * unit, first: 1, colors: COLORS, ..Design::default() };
    // The colors of the first master's theme.
    if let Some(t) = first.and_then(|m| y.inside(*m).find(|c| y.local(*c) == "theme-colors")) {
        for c in y.children(t) {
            let Some(v) = y.attr(c, "loext:color").and_then(|v| hex(&v)) else { continue };
            let slot = match &*y.attr(c, "loext:name").unwrap_or_default() { "dark1" => 0, "light1" => 1, "dark2" => 2, "light2" => 3, "accent1" => 4, "accent2" => 5, "accent3" => 6, "accent4" => 7, "accent5" => 8, "accent6" => 9, "hyperlink" => 10, "followed-hyperlink" => 11, _ => continue };
            design.colors[slot] = v;
        }
    }
    let mut r = Reader { s: &sheets, parts, pics, unit, slide: NEW, number: 0, name: String::new(), pages: list.len(), colors: design.colors, ids: HashMap::new(), unseen: Vec::new(), hidden: false };
    let mut grounds = Vec::new();
    for m in &masters {
        let master = name(*m);
        let page = r.s.chain("drawing-page", &y.attr(*m, "draw:style-name").unwrap_or_default(), true);
        let ground = r.fill(&page).filter(|f| *f != Paint::None).or_else(|| {
            let c = r.s.chain("presentation", &format!("{master}-background"), false);
            // One that names no fill has the color every object starts with.
            r.fill(&c).or_else(|| if c.is_empty() { None } else { Some(Paint::Solid(prop(&c, "draw:fill-color").and_then(|v| hex(&v)).unwrap_or([0x72, 0x9f, 0xcf, 255]))) })
        });
        let ground = ground.filter(|f| *f != Paint::None).unwrap_or(Paint::Solid([255; 4]));
        let on = ground.color().unwrap_or([255; 4]);
        grounds.push(on);
        let mut all = Vec::new();
        for c in y.children(*m) {
            r.one(y, c, c, true, on, &mut all, 0);
        }
        let kind = |e: &Element| e.more.as_ref().and_then(|m| m.holder.as_ref()).map_or(String::new(), |h| h.0.clone());
        let (places, shapes): (Vec<Element>, Vec<Element>) = all.into_iter().partition(|e| matches!(kind(e).as_str(), "title" | "body" | "subTitle"));
        let place = |k: &str| places.iter().find(|e| kind(e) == k).map(|e| [e.x, e.y, e.w, e.h]);
        let title = place("title").unwrap_or([32.0, design.height * 0.04, 576.0, design.height * 0.17]);
        let body = place("body").unwrap_or([32.0, design.height * 0.234, 576.0, design.height * 0.58]);
        for (key, boxes) in LAYOUTS {
            let mut look = Look { name: format!("{}\u{1f}{key}", y.attr(*m, "style:display-name").map_or(master.clone(), |v| v.into_owned())), part: master.clone(), ground: ground.clone(), shapes: shapes.clone(), holders: Vec::new() };
            for (i, (k, share)) in boxes.iter().enumerate() {
                let b = if *k == "title" { title } else { body };
                let style = match *k { "title" => "title", "subTitle" => "subtitle", _ => "outline1" };
                let chain = r.s.chain("presentation", &format!("{master}-{style}"), false);
                let under = r.inherited(&chain, false, if light(on) { r.colors[0] } else { r.colors[1] });
                // An empty place: what is typed there is at the first level.
                let mut text = r.body(y, *m, At { x: y, e: *m }, &chain, &under, true);
                text.paras.truncate(1);
                if let Some(p) = text.paras.first_mut() {
                    (p.runs, p.src) = (Vec::new(), NEW);
                    if *k == "body" {
                        r.first_level(p, &under);
                    }
                }
                let mut more = More { src: NEW, slide: NEW, unit: NEW, holder: Some((k.to_string(), i.to_string())), hint: true, alpha: 1.0, body: Some(text), group: Some([unit, 0.0, 0.0, unit, 0.0, 0.0]), ..More::default() };
                // Without a style for it, what the master's own place looks like.
                let own = places.iter().find(|e| kind(e) == *k || *k == "subTitle" && kind(e) == "body").and_then(|e| e.more.as_ref()).filter(|_| r.s.style("presentation", &format!("{master}-{style}"), false).is_none());
                if let Some(o) = own {
                    (more.fill, more.line) = (o.fill.clone(), o.line.clone());
                    if let Some(mut b) = o.body.clone() {
                        b.paras.truncate(1);
                        for p in &mut b.paras {
                            if let Some(r) = p.runs.first() {
                                p.end = r.look.clone();
                            }
                            (p.runs, p.src) = (Vec::new(), NEW);
                        }
                        more.body = Some(b);
                    }
                }
                let mut e = Element { id: format!("h{i}"), kind: "text".into(), shape: "rect".into(), x: b[0] + share[0] * b[2], y: b[1] + share[1] * b[3], w: b[2] * share[2], h: b[3] * share[3], more: Some(Arc::new(more)), ..Element::default() };
                plain(&mut e);
                look.holders.push(e);
            }
            design.looks.push(look);
        }
    }
    if design.looks.is_empty() {
        design.looks.push(Look { name: "\u{1f}blank".into(), ground: Paint::Solid([255; 4]), ..Look::default() });
        grounds.push([255; 4]);
    }
    for (i, k) in [(0, 0), (1, 1)] {
        if let Some(f) = design.looks.get(1).and_then(|l| l.holders.get(k)).and_then(|e| e.more.as_ref()).and_then(|m| m.body.as_ref()).map(|b| b.look_at(0).font) {
            design.fonts[i] = f;
        }
    }

    // What the footers and dates are called by name.
    let decl = |tag: &str, attr: &str, n: Option<String>| {
        let body = x.child(0, "office:body").and_then(|b| x.child(b, "office:presentation"))?;
        let n = n?;
        x.children(body).find(|c| x.name(*c) == tag && x.attr(*c, attr).is_some_and(|v| v == n)).map(|c| {
            if x.attr(c, "presentation:source").as_deref() != Some("current-date") {
                return letters(x, c);
            }
            let style = x.attr(c, "style:data-style-name").unwrap_or_default();
            let found = [x, y].into_iter().find_map(|x| ["office:automatic-styles", "office:styles"].iter().find_map(|t| x.children(x.child(0, t)?).find(|d| matches!(x.name(*d), "number:date-style" | "number:time-style") && x.attr(*d, "style:name").is_some_and(|v| v == style))).map(|e| At { x, e }));
            today(found)
        })
    };
    let mut slides = Vec::new();
    for (n, p) in list.iter().enumerate() {
        let master = x.attr(*p, "draw:master-page-name").and_then(|v| masters.iter().position(|m| name(*m) == *v)).unwrap_or(0);
        let chain = r.s.chain("drawing-page", &x.attr(*p, "draw:style-name").unwrap_or_default(), false);
        let yes = |a: &str, d: bool| prop(&chain, a).map_or(d, |v| v == "true");
        (r.slide, r.number) = (n, n as i64 + 1);
        // One without a name of its own is called by its number.
        r.name = x.attr(*p, "draw:name").filter(|v| !v.is_empty() && **v != format!("page{}", n + 1)).map_or_else(|| format!("{} {}", crate::t("plugin.impress.inspector.title"), n + 1), |v| v.into_owned());
        r.ids.clear();
        let ground = r.fill(&chain).filter(|f| *f != Paint::None).or_else(|| (!yes("presentation:background-visible", true)).then_some(Paint::Solid([255; 4])));
        let on = ground.as_ref().and_then(Paint::color).unwrap_or(grounds[master.min(grounds.len() - 1)]);
        let mut els = Vec::new();
        r.unseen.clear();
        for c in x.children(*p) {
            r.one(x, c, c, false, on, &mut els, 0);
        }
        let unseen = std::mem::take(&mut r.unseen);
        let kinds: Vec<&str> = els.iter().filter_map(|e| e.more.as_ref()?.holder.as_ref().map(|h| h.0.as_str())).collect();
        let look = if masters.is_empty() { 0 } else { master * LAYOUTS.len() + layout_of(&kinds) };
        let mut s = super::blank(n, look);
        let foot = |on: &str, v: Option<String>| yes(on, false).then(|| v.unwrap_or_default());
        let own = |a: &str| x.attr(*p, a).map(|v| v.into_owned());
        let more = SlideMore {
            src: n,
            look,
            ground,
            shapes: yes("presentation:background-objects-visible", true),
            hidden: prop(&chain, "presentation:visibility").as_deref() == Some("hidden"),
            builds: builds(x, *p, &r.ids, &els),
            timing: timing::read_odp(x, *p, &r.ids).map(Arc::new),
            foot: [
                foot("presentation:display-footer", decl("presentation:footer-decl", "presentation:name", own("presentation:use-footer-name"))),
                foot("presentation:display-date-time", decl("presentation:date-time-decl", "presentation:name", own("presentation:use-date-time-name"))),
                foot("presentation:display-page-number", Some((n + 1).to_string())),
            ],
            comments: comments(x, *p, unit),
            unseen,
        };
        s.base.transition = transition(&chain);
        s.base.notes = notes_of(x, *p).map(|n| n.1).unwrap_or_default();
        (s.elements, s.more) = (els, Some(Arc::new(more)));
        slides.push(s);
    }
    Some(Read { design, slides })
}

impl<'a> Reader<'a, '_> {
    /// An empty paragraph at the first level of the outline.
    fn first_level(&mut self, p: &mut Para, under: &Inherited<'a>) {
        let Some(l) = inner_list(under.at(1)) else { return };
        let pen = Pen { c: p.end.clone(), auto: false };
        if let Some(l) = self.level(l, 1, &pen) {
            match l.own {
                Some((m, i)) => (p.left, p.first) = (self.px(m), self.px(i)),
                None => {
                    p.left += self.px(l.left + l.label);
                    p.first -= self.px(l.label);
                }
            }
            p.bullet = l.bullet;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opacity_goes_with_the_colors() {
        let (a, b) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        let dark = |k: u8| [0, 0, 0, k];
        let fill = Paint::Linear(vec![(0.0, a), (1.0, b)], 45.0);
        let veil = |v: Vec<(f32, Rgba)>, d: f32| Paint::Linear(v, d);
        assert_eq!(veiled(&fill, &veil(vec![(0.0, dark(0)), (1.0, dark(200))], 45.0)), Some(Paint::Linear(vec![(0.0, [255, 0, 0, 0]), (1.0, [0, 0, 255, 200])], 45.0)));
        assert_eq!(veiled(&fill, &veil(vec![(0.0, dark(0)), (1.0, dark(200))], 225.0)), Some(Paint::Linear(vec![(0.0, [255, 0, 0, 200]), (1.0, [0, 0, 255, 0])], 45.0)));
        assert_eq!(veiled(&fill, &veil(vec![(0.0, dark(0)), (0.5, dark(100)), (1.0, dark(200))], 45.0)), Some(Paint::Linear(vec![(0.0, [255, 0, 0, 0]), (0.5, [128, 0, 128, 100]), (1.0, [0, 0, 255, 200])], 45.0)));
        assert_eq!(veiled(&fill, &veil(vec![(0.0, dark(0)), (1.0, dark(200))], 90.0)), None);
        assert_eq!(veiled(&Paint::Solid(a), &Paint::Radial(vec![(0.0, dark(9)), (1.0, dark(0))])), Some(Paint::Radial(vec![(0.0, [255, 0, 0, 9]), (1.0, [255, 0, 0, 0])])));
    }

    #[test]
    fn lengths_and_turns() {
        assert_eq!(length("2.54cm"), Some(2540.0));
        assert_eq!(length("1in"), Some(2540.0));
        assert_eq!(length("72pt").map(f64::round), Some(2540.0));
        assert_eq!(length("45%"), None);
        assert_eq!(percent("45%"), Some(0.45));
        assert_eq!(angle("900", true), 90.0);
        assert_eq!(angle("90deg", true), 90.0);
        // A quarter turn against the clock about the corner, then moved.
        let m = transform("rotate (1.5707963267949) translate (1cm 5cm)");
        let at = |x: f64, y: f64| ((m[0] * x + m[2] * y + m[4]).round(), (m[1] * x + m[3] * y + m[5]).round());
        assert_eq!((at(0.0, 0.0), at(2000.0, 0.0), at(0.0, 1000.0)), ((1000.0, 5000.0), (1000.0, 3000.0), (2000.0, 5000.0)));
    }

    #[test]
    fn a_turned_box_keeps_its_size() {
        let x = Xml::parse(r#"<draw:rect svg:width="2cm" svg:height="1cm" draw:transform="rotate (1.5707963267949) translate (1cm 5cm)"/>"#).unwrap();
        let s = spot(&x, 0).unwrap();
        assert_eq!(s.b.map(f64::round), [500.0, 3500.0, 2000.0, 1000.0]);
        assert_eq!(s.angle, 270.0);
    }

    #[test]
    fn spaces_count_once_and_spans_are_pieces() {
        let look = Chars::default();
        let mut t = Pieces { space: true, ..Pieces::default() };
        t.plain("\n  a  b\n", &look);
        t.cut();
        t.plain(" c", &look);
        t.put("  ", &look);
        t.plain(" d", &look);
        t.field("9".into(), &look, None);
        t.plain("e", &look);
        let v: Vec<(&str, usize, bool)> = t.runs.iter().map(|r| (r.text.as_str(), r.src, r.field)).collect();
        assert_eq!(v, [("a b ", 0, false), ("c   d", 1, false), ("9", 2, true), ("e", 3, false)]);
    }

    #[test]
    fn layouts_by_their_places() {
        assert_eq!(layout_of(&["title", "subTitle"]), 0);
        assert_eq!(layout_of(&["title", "body"]), 1);
        assert_eq!(layout_of(&["title", "body", "body"]), 2);
        assert_eq!(layout_of(&["title"]), 3);
        assert_eq!(layout_of(&[]), 5);
    }

    #[test]
    fn a_chart_reads_its_table() {
        let cell = |t: &str, v: Option<f64>| format!("<table:table-cell{}><text:p>{t}</text:p></table:table-cell>", v.map_or(String::new(), |v| format!(" office:value-type=\"float\" office:value=\"{v}\"")));
        let row = |c: String| format!("<table:table-row>{c}</table:table-row>");
        let s = format!(
            r##"<office:document-content><office:automatic-styles><style:style style:name="s"><style:graphic-properties draw:fill-color="#112233"/></style:style></office:automatic-styles><office:body><office:chart><chart:chart chart:class="chart:bar"><chart:title><text:p>T</text:p></chart:title><chart:legend/><chart:plot-area><chart:series chart:style-name="s" chart:values-cell-range-address="local-table.$B$2:.$B$3" chart:class="chart:bar"/></chart:plot-area><table:table><table:table-header-rows>{}</table:table-header-rows><table:table-rows>{}{}</table:table-rows></table:table></chart:chart></office:chart></office:body></office:document-content>"##,
            row(cell("", None) + &cell("Sales", None)),
            row(cell("Q1", None) + &cell("3", Some(3.0))),
            row(cell("Q2", None) + &cell("5", Some(5.0)))
        );
        let c = chart(&s).unwrap();
        assert_eq!((c.kind.as_str(), c.title.as_str(), c.legend), ("column", "T", true));
        assert_eq!(c.names, ["Q1", "Q2"]);
        assert_eq!((c.series[0].name.as_str(), c.series[0].values.clone(), c.series[0].color), ("Sales", vec![Some(3.0), Some(5.0)], Some([0x11, 0x22, 0x33, 255])));
    }
}
