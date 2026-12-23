//! Reads the slides of a .pptx with everything they show: placeholders through layout
//! and master, themes, shapes and their styles, runs of text, tables, charts, diagrams.
//! Every object remembers its element in the slide's part, for [`super::save_pptx`].

use std::collections::HashMap;
use std::sync::Arc;

use lite_impress_core::foreign::*;
use lite_impress_core::geometry::{self, Form, FormPath};
use lite_impress_core::model::Element;
use lite_office::xml::Xml;

use super::{diagram, font, media, timing, Affine, Parts, Read, Rel};
use crate::deck::Pictures;

/// Points and EMU: an EMU is 1/12700 point.
pub const PT: f64 = 12_700.0;

pub struct Part<'a> {
    pub path: String,
    pub x: Xml<'a>,
    pub rels: HashMap<String, Rel>,
}

fn part<'a>(parts: &'a Parts, path: &str) -> Option<Part<'a>> {
    let x = Xml::parse(std::str::from_utf8(parts.get(path)?).ok()?.trim_start_matches('\u{feff}')).filter(|x| !x.els.is_empty())?;
    Some(Part { path: path.to_string(), x, rels: super::rels(parts, path) })
}

impl Part<'_> {
    fn of_type(&self, kind: &str) -> Option<&Rel> {
        let mut v: Vec<_> = self.rels.iter().filter(|r| r.1.kind == kind).collect();
        v.sort_by_key(|r| r.0.clone());
        v.first().map(|r| r.1)
    }
}

/// Shorthand for looking down a path of children.
pub fn down(x: &Xml, e: usize, path: &[&str]) -> Option<usize> {
    path.iter().try_fold(e, |e, n| x.child(e, n))
}

pub fn num(x: &Xml, e: usize, a: &str) -> Option<f64> {
    x.attr(e, a)?.trim_end_matches('%').parse().ok()
}

pub fn yes(x: &Xml, e: usize, a: &str) -> Option<bool> {
    x.attr(e, a).map(|v| matches!(&*v, "1" | "true" | "on"))
}

struct Theme<'a> {
    x: Xml<'a>,
    rels: HashMap<String, Rel>,
    colors: [Rgba; 12],
    fonts: [String; 2],
}

const SLOTS: [&str; 12] = ["dk1", "lt1", "dk2", "lt2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"];

/// What a master adds: its theme and which theme color each name stands for.
struct Master<'a> {
    part: Part<'a>,
    theme: Option<Theme<'a>>,
    map: HashMap<String, String>,
    tables: Option<&'a Xml<'a>>,
}

/// Where an element is read: its part, the theme and names of colors that hold there.
#[derive(Clone, Copy)]
struct At<'a> {
    x: &'a Xml<'a>,
    rels: &'a HashMap<String, Rel>,
    e: usize,
}

struct Cx<'a> {
    parts: &'a Parts,
    unit: f64,
    master: &'a Master<'a>,
    map: HashMap<String, String>,
    /// The number of the slide being read, and its place in the file.
    number: i64,
    slide: usize,
}

const COLORS: [&str; 6] = ["a:srgbClr", "a:schemeClr", "a:sysClr", "a:prstClr", "a:scrgbClr", "a:hslClr"];

pub fn named(n: &str) -> Rgba {
    let v = match n {
        "white" => 0xffffff,
        "red" => 0xff0000,
        "green" => 0x008000,
        "lime" => 0x00ff00,
        "blue" => 0x0000ff,
        "yellow" => 0xffff00,
        "cyan" | "aqua" => 0x00ffff,
        "magenta" | "fuchsia" => 0xff00ff,
        "gray" | "grey" => 0x808080,
        "ltGray" | "lightGray" => 0xd3d3d3,
        "dkGray" | "darkGray" => 0xa9a9a9,
        "silver" => 0xc0c0c0,
        "orange" => 0xffa500,
        "purple" => 0x800080,
        "navy" => 0x000080,
        "teal" => 0x008080,
        "maroon" => 0x800000,
        "olive" => 0x808000,
        "brown" => 0xa52a2a,
        "pink" => 0xffc0cb,
        "gold" => 0xffd700,
        _ => 0,
    };
    [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]
}

fn hex6(s: &str) -> Rgba {
    let v = u32::from_str_radix(s.trim_start_matches('#'), 16).unwrap_or(0);
    [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255]
}

fn to_hsl(c: Rgba) -> (f64, f64, f64) {
    let [r, g, b] = [c[0], c[1], c[2]].map(|v| f64::from(v) / 255.0);
    let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
    let l = (hi + lo) / 2.0;
    let d = hi - lo;
    if d == 0.0 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - hi - lo) } else { d / (hi + lo) };
    let h = if hi == r { (g - b) / d + if g < b { 6.0 } else { 0.0 } } else if hi == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    (h / 6.0, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64, a: u8) -> Rgba {
    let (h, s, l) = (h.rem_euclid(1.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |t: f64| {
        let t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 { p + (q - p) * 6.0 * t } else if t < 0.5 { q } else if t < 2.0 / 3.0 { p + (q - p) * (2.0 / 3.0 - t) * 6.0 } else { p };
        (v * 255.0).round() as u8
    };
    [f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0), a]
}

/// sRGB to linear light and back, which shades and tints are worked out in.
fn linear(v: u8) -> f64 {
    let c = f64::from(v) / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn encoded(c: f64) -> u8 {
    let c = c.clamp(0.0, 1.0);
    ((if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }) * 255.0).round() as u8
}

impl<'a> Cx<'a> {
    fn px(&self, emu: f64) -> f32 {
        (emu * self.unit) as f32
    }

    fn scheme(&self, name: &str) -> Rgba {
        let n = match name {
            "tx1" | "tx2" | "bg1" | "bg2" => self.map.get(name).map_or(match name { "tx1" => "dk1", "tx2" => "dk2", "bg1" => "lt1", _ => "lt2" }, String::as_str),
            n => self.map.get(n).map_or(n, String::as_str),
        };
        let i = SLOTS.iter().position(|s| *s == n).unwrap_or(0);
        self.master.theme.as_ref().map_or(if i == 1 { [255; 4] } else { [0, 0, 0, 255] }, |t| t.colors[i])
    }

    /// The color inside element `e` (a fill, a stop, a reference); `ph` is what the
    /// theme's own styles call the placeholder color.
    fn color(&self, x: &Xml, e: usize, ph: Option<Rgba>) -> Option<Rgba> {
        let c = x.children(e).find(|c| COLORS.contains(&x.name(*c)))?;
        let val = x.attr(c, "val").unwrap_or_default();
        let mut v = match x.name(c) {
            "a:srgbClr" => hex6(&val),
            "a:schemeClr" if val == "phClr" => ph.unwrap_or([0, 0, 0, 255]),
            "a:schemeClr" => self.scheme(&val),
            "a:sysClr" => x.attr(c, "lastClr").map_or_else(|| if val == "window" { [255; 4] } else { [0, 0, 0, 255] }, |v| hex6(&v)),
            "a:prstClr" => named(&val),
            "a:hslClr" => from_hsl(num(x, c, "hue").unwrap_or(0.0) / 21_600_000.0, num(x, c, "sat").unwrap_or(0.0) / 100_000.0, num(x, c, "lum").unwrap_or(0.0) / 100_000.0, 255),
            _ => {
                let p = |a: &str| encoded(num(x, c, a).unwrap_or(0.0) / 100_000.0);
                [p("r"), p("g"), p("b"), 255]
            }
        };
        for m in x.children(c) {
            let k = num(x, m, "val").unwrap_or(0.0) / 100_000.0;
            let (h, s, l) = to_hsl(v);
            let each = |f: &dyn Fn(f64) -> f64| [encoded(f(linear(v[0]))), encoded(f(linear(v[1]))), encoded(f(linear(v[2]))), v[3]];
            v = match x.name(m) {
                "a:alpha" => [v[0], v[1], v[2], (k.clamp(0.0, 1.0) * 255.0).round() as u8],
                "a:alphaMod" => [v[0], v[1], v[2], (f64::from(v[3]) * k).clamp(0.0, 255.0) as u8],
                "a:lumMod" => from_hsl(h, s, l * k, v[3]),
                "a:lumOff" => from_hsl(h, s, l + k, v[3]),
                "a:lum" => from_hsl(h, s, k, v[3]),
                "a:satMod" => from_hsl(h, s * k, l, v[3]),
                "a:satOff" => from_hsl(h, s + k, l, v[3]),
                "a:sat" => from_hsl(h, k, l, v[3]),
                "a:hueMod" => from_hsl(h * k, s, l, v[3]),
                "a:hueOff" => from_hsl(h + num(x, m, "val").unwrap_or(0.0) / 21_600_000.0, s, l, v[3]),
                "a:shade" => each(&|c| c * k),
                "a:tint" => each(&|c| c * k + 1.0 - k),
                "a:inv" => [255 - v[0], 255 - v[1], 255 - v[2], v[3]],
                "a:gray" => {
                    let g = ((u32::from(v[0]) * 299 + u32::from(v[1]) * 587 + u32::from(v[2]) * 114) / 1000) as u8;
                    [g, g, g, v[3]]
                }
                "a:comp" => from_hsl(h + 0.5, s, l, v[3]),
                _ => v,
            };
        }
        Some(v)
    }

    /// The fill among the children of `e`; `None` when it says nothing of one.
    fn fill(&self, at: At<'a>, ph: Option<Rgba>, pics: &mut Pictures) -> Option<Paint> {
        let x = at.x;
        for c in x.children(at.e) {
            return Some(match x.name(c) {
                "a:noFill" => Paint::None,
                "a:solidFill" => Paint::Solid(self.color(x, c, ph).unwrap_or([0, 0, 0, 255])),
                "a:gradFill" => {
                    let mut stops: Vec<(f32, Rgba)> = x.child(c, "a:gsLst").map(|l| x.children(l).filter_map(|g| Some(((num(x, g, "pos")? / 100_000.0) as f32, self.color(x, g, ph)?))).collect()).unwrap_or_default();
                    stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                    if stops.is_empty() {
                        return None;
                    }
                    if x.child(c, "a:path").is_some() {
                        Paint::Radial(stops)
                    } else {
                        Paint::Linear(stops, x.child(c, "a:lin").and_then(|l| num(x, l, "ang")).unwrap_or(0.0) as f32 / 60_000.0)
                    }
                }
                // A pattern reads as the color between its two.
                "a:pattFill" => {
                    let f = x.child(c, "a:fgClr").and_then(|e| self.color(x, e, ph)).unwrap_or([0, 0, 0, 255]);
                    let b = x.child(c, "a:bgClr").and_then(|e| self.color(x, e, ph)).unwrap_or([255; 4]);
                    let share = x.attr(c, "prst").and_then(|p| p.strip_prefix("pct").and_then(|n| n.parse::<f32>().ok())).unwrap_or(30.0) / 100.0;
                    Paint::Solid([0, 1, 2, 3].map(|i| (f32::from(f[i]) * share + f32::from(b[i]) * (1.0 - share)).round() as u8))
                }
                "a:blipFill" => self.blip(At { e: c, ..at }, pics).unwrap_or(Paint::Solid([200, 200, 200, 255])),
                _ => continue,
            });
        }
        None
    }

    fn blip(&self, at: At<'a>, pics: &mut Pictures) -> Option<Paint> {
        let x = at.x;
        let b = x.child(at.e, "a:blip")?;
        let id = media(self.parts, ["r:embed", "r:link"].iter().find_map(|a| at.rels.get(&*x.attr(b, a)?))?, pics)?;
        let alpha = x.child(b, "a:alphaModFix").and_then(|a| num(x, a, "amt")).map_or(1.0, |v| (v / 100_000.0) as f32);
        let tile = x.child(at.e, "a:tile").map(|t| ((num(x, t, "sx").unwrap_or(100_000.0) / 100_000.0) as f32, (num(x, t, "sy").unwrap_or(100_000.0) / 100_000.0) as f32));
        let cut = |r: usize| ["l", "t", "r", "b"].map(|a| (num(x, r, a).unwrap_or(0.0) / 100_000.0) as f32);
        let crop = x.child(at.e, "a:srcRect").map(cut).unwrap_or_default();
        Some(Paint::Picture { id, tile, alpha, crop })
    }

    /// The line `a:ln` describes, over what a style gave; the inner `None` is no line.
    fn line(&self, at: At<'a>, under: Option<Line>, ph: Option<Rgba>, pics: &mut Pictures) -> Option<Line> {
        let x = at.x;
        let mut l = under.clone().unwrap_or_default();
        match self.fill(at, ph, pics) {
            Some(Paint::None) => return None,
            Some(p) => l.color = p.color().unwrap_or(l.color),
            None if under.is_none() => return None,
            None => {}
        }
        if let Some(w) = num(x, at.e, "w") {
            // No width at all is the thinnest line there is.
            l.width = if w > 0.0 { self.px(w) } else { 0.4 };
        } else if under.is_none() {
            l.width = self.px(9525.0);
        }
        l.round = x.attr(at.e, "cap").is_some_and(|c| c == "rnd");
        for c in x.children(at.e) {
            let tip = |c: usize| {
                let k = match &*x.attr(c, "type").unwrap_or_default() {
                    "triangle" => Tip::Triangle,
                    "stealth" => Tip::Stealth,
                    "diamond" => Tip::Diamond,
                    "oval" => Tip::Oval,
                    "arrow" => Tip::Open,
                    _ => Tip::None,
                };
                let s = |a: &str| match x.attr(c, a).as_deref() {
                    Some("sm") => 2.0,
                    Some("lg") => 5.0,
                    _ => 3.0,
                };
                (k, s("w"), s("len"))
            };
            match x.name(c) {
                "a:headEnd" => l.head = tip(c),
                "a:tailEnd" => l.tail = tip(c),
                "a:prstDash" => {
                    l.dash = match &*x.attr(c, "val").unwrap_or_default() {
                        "dot" => vec![1.0, 3.0],
                        "sysDot" => vec![1.0, 1.0],
                        "dash" => vec![4.0, 3.0],
                        "sysDash" => vec![3.0, 1.0],
                        "lgDash" => vec![8.0, 3.0],
                        "dashDot" => vec![4.0, 3.0, 1.0, 3.0],
                        "sysDashDot" => vec![3.0, 1.0, 1.0, 1.0],
                        "lgDashDot" => vec![8.0, 3.0, 1.0, 3.0],
                        "lgDashDotDot" => vec![8.0, 3.0, 1.0, 3.0, 1.0, 3.0],
                        "sysDashDotDot" => vec![3.0, 1.0, 1.0, 1.0, 1.0, 1.0],
                        _ => Vec::new(),
                    }
                }
                "a:custDash" => l.dash = x.children(c).flat_map(|d| [num(x, d, "d").unwrap_or(0.0) as f32 / 100_000.0, num(x, d, "sp").unwrap_or(0.0) as f32 / 100_000.0]).collect(),
                _ => {}
            }
        }
        Some(l)
    }

    /// A list of the theme's styles (`a:fillStyleLst`...) and its entry `n`, from 1.
    fn styled(&self, list: &str, n: usize) -> Option<At<'a>> {
        let t = self.master.theme.as_ref()?;
        let f = down(&t.x, 0, &["a:themeElements", "a:fmtScheme", list])?;
        let e = t.x.children(f).nth(n.checked_sub(1)?)?;
        Some(At { x: &t.x, rels: &t.rels, e })
    }

    /// The fill of entry `n` of a list of fills, whose entries are the fills themselves.
    fn fill_of_style(&self, list: &str, n: usize, ph: Option<Rgba>, pics: &mut Pictures) -> Option<Paint> {
        self.fill_one(self.styled(list, n)?, ph, pics)
    }

    /// The fill that `at` itself is.
    fn fill_one(&self, at: At<'a>, ph: Option<Rgba>, pics: &mut Pictures) -> Option<Paint> {
        match at.x.name(at.e) {
            "a:solidFill" => Some(Paint::Solid(self.color(at.x, at.e, ph)?)),
            "a:noFill" => Some(Paint::None),
            "a:blipFill" => self.blip(at, pics),
            _ => {
                let x = at.x;
                let c = at.e;
                let mut stops: Vec<(f32, Rgba)> = x.child(c, "a:gsLst").map(|l| x.children(l).filter_map(|g| Some(((num(x, g, "pos")? / 100_000.0) as f32, self.color(x, g, ph)?))).collect()).unwrap_or_default();
                stops.sort_by(|a, b| a.0.total_cmp(&b.0));
                if stops.is_empty() {
                    return ph.map(Paint::Solid);
                }
                if x.child(c, "a:path").is_some() {
                    return Some(Paint::Radial(stops));
                }
                Some(Paint::Linear(stops, x.child(c, "a:lin").and_then(|l| num(x, l, "ang")).unwrap_or(0.0) as f32 / 60_000.0))
            }
        }
    }

    fn shadow(&self, x: &Xml, sp_pr: usize) -> Option<Option<Shadow>> {
        let list = x.child(sp_pr, "a:effectLst")?;
        Some(x.child(list, "a:outerShdw").map(|s| {
            let d = self.px(num(x, s, "dist").unwrap_or(0.0));
            let a = (num(x, s, "dir").unwrap_or(0.0) / 60_000.0).to_radians();
            Shadow { color: self.color(x, s, None).unwrap_or([0, 0, 0, 100]), dx: d * a.cos() as f32, dy: d * a.sin() as f32, blur: self.px(num(x, s, "blurRad").unwrap_or(0.0)) }
        }))
    }

    fn face(&self, name: &str) -> String {
        let f = |i: usize| self.master.theme.as_ref().map(|t| t.fonts[i].clone()).filter(|f| !f.is_empty()).unwrap_or_else(|| "Calibri".into());
        match name {
            "+mj-lt" | "+mj-ea" | "+mj-cs" => f(0),
            "+mn-lt" | "+mn-ea" | "+mn-cs" => f(1),
            n => n.to_string(),
        }
    }

    /// Takes run properties (`a:rPr`, `a:defRPr`) over `c`.
    fn chars(&self, at: At<'a>, c: &mut Chars) {
        let (x, e) = (at.x, at.e);
        if let Some(s) = num(x, e, "sz") {
            c.size = self.px(s / 100.0 * PT);
        }
        if let Some(b) = yes(x, e, "b") {
            c.bold = b;
        }
        if let Some(b) = yes(x, e, "i") {
            c.italic = b;
        }
        if let Some(u) = x.attr(e, "u") {
            c.underline = u != "none";
        }
        if let Some(u) = x.attr(e, "strike") {
            c.strike = u != "noStrike";
        }
        if let Some(b) = num(x, e, "baseline") {
            c.raise = (b / 100_000.0) as f32;
        }
        if let Some(v) = x.attr(e, "cap") {
            c.caps = match &*v { "all" => 1, "small" => 2, _ => 0 };
        }
        if let Some(s) = num(x, e, "spc") {
            c.spacing = self.px(s / 100.0 * PT);
        }
        for k in x.children(e) {
            match x.name(k) {
                "a:solidFill" => c.color = self.color(x, k, None).unwrap_or(c.color),
                "a:gradFill" => {
                    if let Some(v) = x.child(k, "a:gsLst").and_then(|l| x.children(l).next()).and_then(|g| self.color(x, g, None)) {
                        c.color = v;
                    }
                }
                "a:noFill" => c.color[3] = 0,
                "a:highlight" => c.back = self.color(x, k, None),
                "a:latin" => {
                    if let Some(n) = x.attr(k, "typeface").filter(|n| !n.is_empty()) {
                        c.font = self.face(&n);
                        (c.face, c.narrow) = font(&c.font);
                    }
                }
                "a:hlinkClick" => {
                    if x.attr(k, "r:id").is_some_and(|i| !i.is_empty()) {
                        c.link = true;
                        c.underline |= x.attr(e, "u").is_none();
                        // Newer programs can give a link the color of its text.
                        if !x.inside(k).any(|c| x.local(c) == "hlinkClr" && x.attr(c, "val").is_some_and(|v| v == "tx")) {
                            c.color = self.scheme("hlink");
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// Takes paragraph properties (`a:pPr`, `a:lvl1pPr`) over `p`, and the looks they
    /// give the text over `c`.
    fn para(&self, at: At<'a>, p: &mut Para, c: &mut Chars, bullet: &mut Marks, pics: &mut Pictures) {
        let (x, e) = (at.x, at.e);
        if let Some(a) = x.attr(e, "algn") {
            p.align = match &*a { "ctr" => 1, "r" => 2, "just" | "dist" | "justLow" | "thaiDist" => 3, _ => 0 };
        }
        if let Some(v) = num(x, e, "marL") {
            p.left = self.px(v);
        }
        if let Some(v) = num(x, e, "marR") {
            p.right = self.px(v);
        }
        if let Some(v) = num(x, e, "indent") {
            p.first = self.px(v);
        }
        for k in x.children(e) {
            let space = || {
                let s = x.children(k).next()?;
                let v = num(x, s, "val")?;
                Some(if x.name(s) == "a:spcPct" { Space::Times((v / if x.attr(s, "val")?.ends_with('%') { 100.0 } else { 100_000.0 }) as f32) } else { Space::Exact(self.px(v / 100.0 * PT)) })
            };
            match x.name(k) {
                "a:lnSpc" => p.line = space().unwrap_or(p.line),
                "a:spcBef" => p.before = space().unwrap_or(p.before),
                "a:spcAft" => p.after = space().unwrap_or(p.after),
                "a:buNone" => bullet.mark = None,
                "a:buChar" => bullet.mark = x.attr(k, "char").map(|s| Mark::Text(s.into_owned())),
                "a:buAutoNum" => bullet.mark = Some(Mark::Count(x.attr(k, "type").unwrap_or_default().into_owned(), num(x, k, "startAt").unwrap_or(1.0) as u32)),
                "a:buBlip" => bullet.mark = x.child(k, "a:blip").and_then(|b| x.attr(b, "r:embed")).and_then(|i| media(self.parts, at.rels.get(&*i)?, pics)).map(Mark::Picture),
                "a:buClr" => bullet.color = self.color(x, k, None),
                "a:buClrTx" => bullet.color = None,
                "a:buSzPct" => bullet.size = num(x, k, "val").map_or(1.0, |v| (v / if v > 400.0 { 100_000.0 } else { 100.0 }) as f32),
                "a:buSzPts" => bullet.size = -self.px(num(x, k, "val").unwrap_or(1800.0) / 100.0 * PT),
                "a:buSzTx" => bullet.size = 1.0,
                "a:buFont" => bullet.font = x.attr(k, "typeface").unwrap_or_default().into_owned(),
                "a:defRPr" => self.chars(At { e: k, ..at }, c),
                _ => {}
            }
        }
    }
}

#[derive(Clone, Default)]
struct Marks {
    mark: Option<Mark>,
    color: Option<Rgba>,
    size: f32,
    font: String,
}

/// What a shape inherits: the elements of its kind on the layout and the master.
#[derive(Clone, Default)]
struct Under<'a> {
    /// The most general first.
    shapes: Vec<At<'a>>,
    /// Lists of paragraph styles, the most general first.
    lists: Vec<At<'a>>,
}

struct Reader<'a, 'p> {
    cx: Cx<'a>,
    pics: &'p mut Pictures,
    /// Reads what a place of a layout gives, not the text that stands there.
    bare: bool,
    /// What is hidden, and whether that is being read.
    unseen: Vec<Element>,
    hidden: bool,
}

fn sp_pr(x: &Xml, e: usize) -> Option<usize> {
    x.children(e).find(|c| matches!(x.name(*c), "p:spPr" | "p:grpSpPr" | "dsp:spPr"))
}

/// What a picture shows; one for programs that know more gives way to the plain one.
fn fill_of(x: &Xml, e: usize) -> Option<usize> {
    let of = |e: usize| x.child(e, "p:blipFill");
    let both = |e: usize| ["mc:Fallback", "mc:Choice"].iter().find_map(|n| of(x.child(e, n)?));
    of(e).or_else(|| both(x.child(e, "mc:AlternateContent")?))
}

/// The placeholder an object fills: type and index.
pub fn holder(x: &Xml, e: usize) -> Option<(String, String)> {
    let nv = x.children(e).find(|c| x.name(*c).starts_with("p:nv"))?;
    let ph = down(x, nv, &["p:nvPr", "p:ph"])?;
    Some((x.attr(ph, "type").map_or("obj".into(), |t| t.into_owned()), x.attr(ph, "idx").map_or("0".into(), |t| t.into_owned())))
}

/// Where a click on `a:hlinkClick` leads.
fn leads(k: At) -> Option<Arc<str>> {
    let action = k.x.attr(k.e, "action").unwrap_or_default();
    if let Some(j) = action.strip_prefix("ppaction://hlinkshowjump?jump=") {
        let to = match j { "nextslide" => "#next", "previousslide" => "#prev", "firstslide" => "#first", "lastslide" => "#last", "endshow" => "#end", _ => return None };
        return Some(to.into());
    }
    let r = k.rels.get(&*k.x.attr(k.e, "r:id")?)?;
    Some(if r.outside { r.path.as_str().into() } else { format!("#{}", r.path).into() })
}

/// The remarks on a slide, of both kinds there are.
fn comments(parts: &Parts, p: &Part, pres: &Part, unit: f64) -> Vec<Comment> {
    let mut names: HashMap<String, String> = HashMap::new();
    for r in pres.rels.values().filter(|r| matches!(r.kind.as_str(), "commentAuthors" | "authors")) {
        let Some(q) = part(parts, &r.path) else { continue };
        names.extend(q.x.children(0).filter_map(|e| Some((q.x.attr(e, "id")?.into_owned(), q.x.attr(e, "name")?.into_owned()))));
    }
    let mut out = Vec::new();
    for q in p.rels.values().filter(|r| r.kind == "comments").filter_map(|r| part(parts, &r.path)) {
        let x = &q.x;
        for c in (0..x.els.len()).filter(|e| matches!(x.local(*e), "cm" | "reply")) {
            let text = match x.name(c) {
                "p:cm" => x.child(c, "p:text").map(|t| super::letters(x, t)).unwrap_or_default(),
                _ => {
                    let body = x.children(c).find(|k| x.local(*k) == "txBody");
                    let ps = body.into_iter().flat_map(|b| x.children(b)).filter(|k| x.name(*k) == "a:p");
                    ps.map(|k| x.inside(k).filter(|t| x.name(*t) == "a:t").map(|t| super::letters(x, t)).collect::<String>()).collect::<Vec<_>>().join("\n")
                }
            };
            // Eighths of a point.
            let pos = x.child(c, "p:pos");
            let at = |n: &str| pos.and_then(|e| num(x, e, n)).unwrap_or(0.0) * 1587.5 * unit;
            let date = x.attr(c, "dt").or_else(|| x.attr(c, "created")).unwrap_or_default().into_owned();
            out.push(Comment { author: x.attr(c, "authorId").and_then(|i| names.get(&*i).cloned()).unwrap_or_default(), date, text, x: at("x"), y: at("y") });
        }
    }
    out
}

/// The place an element gives itself: x, y, w, h in the file's units, turn, mirroring.
pub fn place(x: &Xml, xfrm: usize) -> Option<([f64; 4], f64, (bool, bool))> {
    let (o, s) = (x.child(xfrm, "a:off")?, x.child(xfrm, "a:ext")?);
    let b = [num(x, o, "x")?, num(x, o, "y")?, num(x, s, "cx")?, num(x, s, "cy")?];
    Some((b, num(x, xfrm, "rot").unwrap_or(0.0) / 60_000.0, (yes(x, xfrm, "flipH").unwrap_or(false), yes(x, xfrm, "flipV").unwrap_or(false))))
}

fn group_of(x: &Xml, e: usize, outer: &Affine) -> Affine {
    let Some(f) = sp_pr(x, e).and_then(|p| x.child(p, "a:xfrm")) else { return outer.clone() };
    let Some((b, rot, flip)) = place(x, f) else { return outer.clone() };
    let (co, ce) = (x.child(f, "a:chOff"), x.child(f, "a:chExt"));
    let c = [co.and_then(|o| num(x, o, "x")).unwrap_or(b[0]), co.and_then(|o| num(x, o, "y")).unwrap_or(b[1]), ce.and_then(|o| num(x, o, "cx")).unwrap_or(b[2]), ce.and_then(|o| num(x, o, "cy")).unwrap_or(b[3])];
    outer.group(b, c, rot, flip)
}

impl<'a> Reader<'a, '_> {
    /// The holder on a layout or master that goes with (`kind`, `idx`).
    fn holder_in(x: &'a Xml<'a>, kind: &str, idx: &str, by_index: bool) -> Option<usize> {
        let general = |k: &str| match k {
            "ctrTitle" => "title".to_string(),
            "subTitle" | "obj" | "tbl" | "chart" | "pic" | "dgm" | "media" | "clipArt" => "body".to_string(),
            k => k.to_string(),
        };
        let all: Vec<(usize, (String, String))> = (0..x.els.len()).filter(|e| matches!(x.name(*e), "p:sp" | "p:pic" | "p:graphicFrame")).filter_map(|e| Some((e, holder(x, e)?))).collect();
        if by_index {
            if let Some(h) = all.iter().find(|h| h.1 .1 == idx && (idx != "0" || general(&h.1 .0) == general(kind))) {
                return Some(h.0);
            }
        }
        all.iter().find(|h| h.1 .0 == kind).or_else(|| all.iter().find(|h| general(&h.1 .0) == general(kind))).map(|h| h.0)
    }

    fn inherited(&self, layout: Option<&'a Part<'a>>, ph: Option<&(String, String)>) -> Under<'a> {
        let m = &self.cx.master.part;
        let mut u = Under::default();
        let styles = m.x.child(0, "p:txStyles");
        let Some((kind, idx)) = ph else {
            if let Some(o) = styles.and_then(|s| m.x.child(s, "p:otherStyle")) {
                u.lists.push(At { x: &m.x, rels: &m.rels, e: o });
            }
            return u;
        };
        let name = match kind.as_str() {
            "title" | "ctrTitle" => "p:titleStyle",
            "dt" | "ftr" | "sldNum" => "p:otherStyle",
            _ => "p:bodyStyle",
        };
        if let Some(o) = styles.and_then(|s| m.x.child(s, name)) {
            u.lists.push(At { x: &m.x, rels: &m.rels, e: o });
        }
        let on = layout.and_then(|l| Some((l, Self::holder_in(&l.x, kind, idx, true)?)));
        // The master goes by the kind the layout gives the place.
        let kind = on.and_then(|(l, e)| holder(&l.x, e)).map_or(kind.clone(), |h| if h.0 == "obj" { kind.clone() } else { h.0 });
        for (p, e) in Self::holder_in(&m.x, &kind, idx, false).map(|e| (m, e)).into_iter().chain(on) {
            let at = At { x: &p.x, rels: &p.rels, e };
            u.shapes.push(at);
            if let Some(l) = down(&p.x, e, &["p:txBody", "a:lstStyle"]) {
                u.lists.push(At { e: l, ..at });
            }
        }
        u
    }

    /// The text of `body` (a `p:txBody` or an `a:txBody`) in the looks it inherits.
    fn body(&mut self, at: At<'a>, lists: &[At<'a>], base: &Chars, bodies: &[At<'a>], first: Body) -> Body {
        let x = at.x;
        let mut b = Body { paras: Vec::new(), ..first };
        let cx = &self.cx;
        for a in bodies.iter().chain(x.child(at.e, "a:bodyPr").map(|e| At { e, ..at }).iter()) {
            let (x, e) = (a.x, a.e);
            for (i, n) in ["lIns", "tIns", "rIns", "bIns"].iter().enumerate() {
                if let Some(v) = num(x, e, n) {
                    b.inset[i] = cx.px(v);
                }
            }
            if let Some(v) = x.attr(e, "anchor") {
                b.valign = match &*v { "ctr" => 1, "b" => 2, _ => 0 };
            }
            if let Some(v) = x.attr(e, "wrap") {
                b.wrap = v != "none";
            }
            if let Some(v) = x.attr(e, "vert") {
                b.turn = match &*v { "vert" | "eaVert" | "wordArtVert" => 1, "vert270" => 3, _ => 0 };
            }
            if let Some(v) = num(x, e, "numCol") {
                b.columns = v.clamp(1.0, 16.0) as u8;
            }
            if let Some(v) = num(x, e, "spcCol") {
                b.gap = cx.px(v);
            }
            for k in x.children(e) {
                match x.name(k) {
                    "a:normAutofit" => {
                        b.fit = Fit::Shrink;
                        b.scale = num(x, k, "fontScale").map_or(1.0, |v| (v / 100_000.0) as f32);
                        b.closer = num(x, k, "lnSpcReduction").map_or(0.0, |v| (v / 100_000.0) as f32);
                    }
                    "a:spAutoFit" => b.fit = Fit::Grow,
                    "a:noAutofit" => (b.fit, b.scale, b.closer) = (Fit::None, 1.0, 0.0),
                    _ => {}
                }
            }
        }
        let own = x.child(at.e, "a:lstStyle").map(|e| At { e, ..at });
        let lists: Vec<At> = lists.iter().copied().chain(own).collect();
        let bullet = |mark: Marks| mark.mark.map(|m| Bullet { mark: match m { Mark::Text(s) => Mark::Text(super::symbol(&s, &mark.font)), m => m }, color: mark.color, size: mark.size });
        if self.bare {
            let (mut p, mut c, mut mark) = (Para::default(), base.clone(), Marks { size: 1.0, ..Marks::default() });
            for l in &lists {
                for e in ["a:defPPr", "a:lvl1pPr"].iter().filter_map(|k| l.x.child(l.e, k)) {
                    self.cx.para(At { e, ..*l }, &mut p, &mut c, &mut mark, self.pics);
                }
            }
            (p.end, p.bullet) = (c, bullet(mark));
            b.paras.push(p);
            return b;
        }
        let mut n_run = 0;
        for (n, pe) in x.children(at.e).filter(|c| x.name(*c) == "a:p").enumerate() {
            let ppr = x.child(pe, "a:pPr");
            let level = ppr.and_then(|p| num(x, p, "lvl")).unwrap_or(0.0).clamp(0.0, 8.0) as u8;
            let mut p = Para { src: n, level, ..Para::default() };
            let mut c = base.clone();
            let mut mark = Marks { size: 1.0, ..Marks::default() };
            let name = format!("a:lvl{}pPr", level + 1);
            for l in &lists {
                for k in ["a:defPPr", name.as_str()] {
                    if let Some(e) = l.x.child(l.e, k) {
                        self.cx.para(At { e, ..*l }, &mut p, &mut c, &mut mark, self.pics);
                    }
                }
            }
            if let Some(e) = ppr {
                // Its own defRPr says nothing about the runs.
                let keep = c.clone();
                self.cx.para(At { e, ..at }, &mut p, &mut c, &mut mark, self.pics);
                c = keep;
            }
            for r in x.children(pe) {
                let mut to = x.child(r, "a:rPr").and_then(|p| x.child(p, "a:hlinkClick")).and_then(|k| leads(At { e: k, ..at }));
                let (text, field) = match x.name(r) {
                    "a:r" => (x.child(r, "a:t").map(|t| lite_office::xml::unescape(x.text(x.inner(t))).into_owned()).unwrap_or_default(), false),
                    "a:br" => (BREAK.to_string(), false),
                    "a:fld" => {
                        let t = x.child(r, "a:t").map(|t| lite_office::xml::unescape(x.text(x.inner(t))).into_owned()).unwrap_or_default();
                        to = x.attr(r, "type").filter(|t| !t.is_empty()).map(|t| if t.starts_with("datetime") { "datetime".into() } else { t.as_ref().into() });
                        (if x.attr(r, "type").is_some_and(|t| t == "slidenum") { self.cx.number.to_string() } else { t }, true)
                    }
                    "a:endParaRPr" => {
                        p.end = c.clone();
                        self.cx.chars(At { e: r, ..at }, &mut p.end);
                        continue;
                    }
                    n if n.ends_with(":m") || n == "mc:AlternateContent" => {
                        // A formula: its letters, as they stand.
                        let t: String = x.inside(r).filter(|e| x.name(*e) == "m:t").map(|e| lite_office::xml::unescape(x.text(x.inner(e))).into_owned()).collect();
                        (t, true)
                    }
                    _ => continue,
                };
                let mut look = c.clone();
                if let Some(e) = x.child(r, "a:rPr") {
                    self.cx.chars(At { e, ..at }, &mut look);
                }
                let text: String = text.chars().map(|c| if c == '\t' || c == BREAK || !c.is_control() { c } else { ' ' }).collect();
                p.runs.push(Run { text, look, src: n_run, field, to });
                n_run += 1;
            }
            if x.child(pe, "a:endParaRPr").is_none() {
                // A link ends with its text.
                p.end = p.runs.last().filter(|r| !r.look.link).map_or(c, |r| r.look.clone());
            }
            p.runs.retain(|r| !r.text.is_empty());
            p.bullet = bullet(mark);
            b.paras.push(p);
        }
        if b.paras.is_empty() {
            b.paras.push(Para { end: base.clone(), ..Para::default() });
        }
        b
    }

    fn geo(&self, x: &Xml, pr: usize, w: f64, h: f64) -> Option<Geo> {
        let avs = |g: usize| x.child(g, "a:avLst").map(|l| x.children(l).filter_map(|e| Some((x.attr(e, "name")?.into_owned(), x.attr(e, "fmla")?.strip_prefix("val ")?.trim().parse().ok()?))).collect::<Vec<(String, f64)>>()).unwrap_or_default();
        if let Some(g) = x.child(pr, "a:prstGeom") {
            let n = x.attr(g, "prst")?.into_owned();
            return Some(if n == "rect" { Geo::Rect } else { Geo::Preset(n, avs(g)) });
        }
        let g = x.child(pr, "a:custGeom")?;
        let mut f = Form::default();
        for l in ["a:avLst", "a:gdLst"] {
            f.values.extend(x.child(g, l).into_iter().flat_map(|l| x.children(l)).filter_map(|e| Some((x.attr(e, "name")?.into_owned(), x.attr(e, "fmla")?.into_owned()))));
        }
        if let Some(r) = x.child(g, "a:rect") {
            f.text = Some(["l", "t", "r", "b"].map(|a| x.attr(r, a).unwrap_or_default().into_owned()));
        }
        for p in x.child(g, "a:pathLst").into_iter().flat_map(|l| x.children(l)) {
            let mut q = FormPath { w: num(x, p, "w").unwrap_or(0.0), h: num(x, p, "h").unwrap_or(0.0), shade: geometry::shade(&x.attr(p, "fill").unwrap_or_default()), stroke: yes(x, p, "stroke") != Some(false), cmds: Vec::new() };
            for c in x.children(p) {
                let (letter, points) = match x.name(c) {
                    "a:moveTo" => ("M", true),
                    "a:lnTo" => ("L", true),
                    "a:cubicBezTo" => ("C", true),
                    "a:quadBezTo" => ("Q", true),
                    "a:close" => ("Z", false),
                    "a:arcTo" => {
                        q.cmds.push("A".into());
                        q.cmds.extend(["wR", "hR", "stAng", "swAng"].map(|a| x.attr(c, a).unwrap_or_default().into_owned()));
                        continue;
                    }
                    _ => continue,
                };
                q.cmds.push(letter.into());
                if points {
                    q.cmds.extend(x.children(c).flat_map(|p| ["x", "y"].map(|a| x.attr(p, a).unwrap_or_default().into_owned())));
                }
            }
            f.paths.push(q);
        }
        let per = 1.0 / self.cx.unit;
        Some(Geo::Paths(geometry::shape(&f, &[], w, h, per), (w / per) as f32, (h / per) as f32))
    }

    /// Reads the objects of a tree into `out`.
    fn tree(&mut self, p: &'a Part<'a>, layout: Option<&'a Part<'a>>, tree: usize, tf: &Affine, own: bool, out: &mut Vec<Element>, deep: u32) {
        if deep > 40 {
            return;
        }
        for e in p.x.children(tree) {
            self.one(p, layout, e, e, tf, own, out, deep);
        }
    }

    /// Reads the object `e`; `top` is what holds it in the tree (an
    /// `mc:AlternateContent` around it).
    #[allow(clippy::too_many_arguments)]
    fn one(&mut self, p: &'a Part<'a>, layout: Option<&'a Part<'a>>, e: usize, top: usize, tf: &Affine, own: bool, out: &mut Vec<Element>, deep: u32) {
        let x = &p.x;
        let at = At { x, rels: &p.rels, e };
        let hides = |e: usize| x.children(e).find(|c| x.name(*c).contains(":nv")).and_then(|n| x.children(n).next()).is_some_and(|c| yes(x, c, "hidden") == Some(true));
        if !self.hidden && deep < 60 && hides(e) {
            self.hidden = true;
            let mut v = Vec::new();
            self.one(p, layout, e, top, tf, own, &mut v, deep + 1);
            self.hidden = false;
            self.unseen.append(&mut v);
            return;
        }
        match x.name(e) {
            "p:grpSp" | "dsp:grpSp" => {
                let g = group_of(x, e, tf);
                return self.tree(p, layout, e, &g, own, out, deep + 1);
            }
            "mc:AlternateContent" => {
                // What stands in for something newer; else the newer thing itself.
                let pick = x.child(e, "mc:Fallback").filter(|f| x.children(*f).next().is_some()).or_else(|| x.child(e, "mc:Choice"));
                let from = out.len();
                for c in pick.into_iter().flat_map(|c| x.children(c)) {
                    self.one(p, layout, c, e, tf, own, out, deep + 1);
                }
                // One object, moved and taken off as a whole.
                if out.len() > from + 1 {
                    let many = out.split_off(from);
                    out.push(together(many, tf));
                }
                if let Some(m) = out[from..].first_mut().and_then(|o| o.more.as_mut()) {
                    let m = Arc::make_mut(m);
                    if m.fixed.is_empty() {
                        m.fixed = "object".into();
                    }
                }
                return;
            }
            "p:sp" | "p:cxnSp" | "p:pic" | "p:graphicFrame" | "dsp:sp" => {}
            _ => return,
        }
        let ph = holder(x, e);
        // Empty boxes of the layout and the master are not shown.
        if !own && ph.is_some() {
            return;
        }
        let under = self.inherited(layout, ph.as_ref());
        let xfrm = if x.name(e) == "p:graphicFrame" { x.child(e, "p:xfrm") } else { sp_pr(x, e).and_then(|p| x.child(p, "a:xfrm")) };
        let own_place = xfrm.and_then(|f| place(x, f));
        let from_holder = || under.shapes.iter().rev().find_map(|a| place(a.x, a.x.child(sp_pr(a.x, a.e)?, "a:xfrm")?));
        let follows = own_place.is_none();
        let Some((b, rot, flip)) = own_place.or_else(from_holder) else { return };
        let (r, angle, flip) = tf.place(b, rot, flip);
        let mut unit = top;
        while x.els[unit].parent != lite_office::xml::NONE && x.local(x.els[unit].parent) != "spTree" {
            unit = x.els[unit].parent;
        }
        let mut m = More { src: top, slide: self.cx.slide, unit, holder: ph, follows, angle: angle as f32, flip, group: Some(tf.0), alpha: 1.0, ..More::default() };
        let mut el = Element { id: format!("f{top}-{}", out.len()), x: r[0], y: r[1], w: r[2], h: r[3], ..Element::default() };
        if let Some(d) = x.children(e).find(|c| x.name(*c).contains(":nv")).and_then(|n| x.children(n).next()) {
            el.alt = x.attr(d, "descr").unwrap_or_default().into_owned();
            m.to = x.child(d, "a:hlinkClick").and_then(|e| leads(At { e, ..at }));
        }
        if x.name(e) == "p:graphicFrame" {
            self.frame(p, e, &mut el, &mut m, deep);
        } else {
            self.shape(at, &under, b, &mut el, &mut m);
        }
        el.more = Some(Arc::new(m));
        plain(&mut el);
        out.push(el);
    }

    fn shape(&mut self, at: At<'a>, under: &Under<'a>, b: [f64; 4], el: &mut Element, m: &mut More) {
        let (x, e) = (at.x, at.e);
        let pic = x.name(e) == "p:pic";
        let style = x.children(e).find(|c| x.local(*c) == "style");
        let reference = |cx: &Cx, n: &str| {
            let r = x.child(style?, n)?;
            Some((num(x, r, "idx").unwrap_or(0.0) as usize, cx.color(x, r, None)))
        };
        if let Some((i, c)) = reference(&self.cx, "a:fillRef") {
            if i > 0 {
                m.fill = if i >= 1000 { self.cx.fill_of_style("a:bgFillStyleLst", i - 1000, c, self.pics) } else { self.cx.fill_of_style("a:fillStyleLst", i, c, self.pics) }.unwrap_or_default();
            }
        }
        if let Some((i, c)) = reference(&self.cx, "a:lnRef") {
            if let Some(s) = self.cx.styled("a:lnStyleLst", i) {
                m.line = self.cx.line(s, None, c, self.pics);
            }
        }
        if let Some((i, _)) = reference(&self.cx, "a:effectRef") {
            if let Some(s) = self.cx.styled("a:effectStyleLst", i) {
                m.shadow = self.cx.shadow(s.x, s.e).flatten();
            }
        }
        // From the master's box over the layout's to its own.
        for a in under.shapes.iter().chain([&at]) {
            let Some(pr) = sp_pr(a.x, a.e) else { continue };
            let pa = At { e: pr, ..*a };
            if let Some(f) = self.cx.fill(pa, None, self.pics) {
                m.fill = f;
            }
            if let Some(l) = a.x.child(pr, "a:ln") {
                m.line = self.cx.line(At { e: l, ..*a }, m.line.take(), None, self.pics);
            }
            if let Some(s) = self.cx.shadow(a.x, pr) {
                m.shadow = s;
            }
            if let Some(g) = self.geo(a.x, pr, b[2], b[3]) {
                m.geo = g;
            }
        }
        if pic {
            el.kind = "image".into();
            if let Some(Paint::Picture { id, alpha, crop, .. }) = fill_of(x, e).and_then(|f| self.cx.blip(At { e: f, ..at }, self.pics)) {
                el.src = format!("media:{id}");
                (m.alpha, m.crop) = (alpha, crop);
            }
            let nv = x.child(e, "p:nvPicPr").and_then(|n| x.child(n, "p:nvPr"));
            if nv.is_some_and(|n| x.inside(n).any(|c| matches!(x.name(c), "a:videoFile" | "a:audioFile" | "p14:media" | "a:audioCd" | "a:quickTimeFile"))) {
                m.fixed = "media".into();
                let of = |n: &str, a: &str| nv.and_then(|n0| x.inside(n0).find(|c| x.name(*c) == n)).and_then(|c| x.attr(c, a)).and_then(|i| at.rels.get(&*i)).map(|r| Arc::from(r.place()));
                m.media = of("p14:media", "r:embed").or_else(|| ["a:videoFile", "a:audioFile", "a:quickTimeFile"].iter().find_map(|n| of(n, "r:link")));
            }
            return;
        }
        let line = matches!(&m.geo, Geo::Preset(n, _) if n == "line" || n == "straightConnector1");
        if line {
            // Lines run from corner to corner.
            el.kind = "shape".into();
            el.shape = if m.line.as_ref().is_some_and(|l| l.tail.0 != Tip::None) { "arrow" } else { "line" }.into();
            if m.flip.0 {
                (el.x, el.w) = (el.x + el.w, -el.w);
            }
            if m.flip.1 {
                (el.y, el.h) = (el.y + el.h, -el.h);
            }
        } else {
            let text = m.holder.is_some() || x.inside(e).any(|c| x.name(c) == "p:cNvSpPr" && yes(x, c, "txBox") == Some(true));
            el.kind = if text { "text" } else { "shape" }.into();
            el.shape = match &m.geo {
                Geo::Preset(n, _) if n == "ellipse" => "ellipse",
                _ => "rect",
            }
            .into();
        }
        let Some(body) = x.children(e).find(|c| x.local(*c) == "txBody") else { return };
        let size = self.cx.px(18.0 * PT);
        let mut base = Chars { size, color: self.cx.scheme("tx1"), font: self.cx.face("+mn-lt"), ..Chars::default() };
        if let Some(r) = style.and_then(|s| x.child(s, "a:fontRef")) {
            if let Some(c) = self.cx.color(x, r, None) {
                base.color = c;
            }
            base.font = self.cx.face(if x.attr(r, "idx").is_some_and(|i| i == "major") { "+mj-lt" } else { "+mn-lt" });
        }
        (base.face, base.narrow) = font(&base.font);
        let bodies: Vec<At> = under.shapes.iter().filter_map(|a| Some(At { e: down(a.x, a.e, &["p:txBody", "a:bodyPr"])?, ..*a })).collect();
        let first = Body { inset: [91_440.0, 45_720.0, 91_440.0, 45_720.0].map(|v| self.cx.px(v)), ..Body::default() };
        // The style's color stands over the lists' for what is no placeholder.
        let mut t = self.body(At { e: body, ..at }, &under.lists, &base, &bodies, first);
        if m.holder.is_none() && style.is_some_and(|s| x.child(s, "a:fontRef").is_some_and(|r| self.cx.color(x, r, None).is_some())) {
            t = self.recolored(At { e: body, ..at }, &base, t);
        }
        if m.holder.is_some() && t.paras.iter().all(Para::is_empty) {
            m.hint = true;
        }
        if let Some(w) = down(x, body, &["a:bodyPr", "a:prstTxWarp"]).and_then(|w| x.attr(w, "prst")).filter(|w| *w != "textNoShape") {
            m.warp = w.into_owned();
        }
        m.body = Some(t);
    }

    /// The runs that say no color of their own take the one of the shape's style.
    fn recolored(&self, at: At<'a>, base: &Chars, mut b: Body) -> Body {
        let x = at.x;
        let own = |e: usize| x.children(e).any(|c| matches!(x.name(c), "a:solidFill" | "a:gradFill" | "a:hlinkClick" | "a:noFill"));
        let listed = x.child(at.e, "a:lstStyle").is_some_and(|l| x.inside(l).any(|c| x.name(c) == "a:defRPr" && own(c)));
        if listed {
            return b;
        }
        let (mut said, mut ends) = (Vec::new(), Vec::new());
        for pe in x.children(at.e).filter(|c| x.name(*c) == "a:p") {
            for r in x.children(pe).filter(|r| matches!(x.name(*r), "a:r" | "a:br" | "a:fld") || x.name(*r).ends_with(":m") || x.name(*r) == "mc:AlternateContent") {
                said.push(x.child(r, "a:rPr").is_some_and(own));
            }
            ends.push(x.child(pe, "a:endParaRPr").is_some_and(own));
        }
        for p in &mut b.paras {
            for r in &mut p.runs {
                if said.get(r.src) == Some(&false) {
                    r.look.color = base.color;
                }
            }
            if p.runs.is_empty() && ends.get(p.src) != Some(&true) {
                p.end.color = base.color;
            }
        }
        b
    }

    /// A table, a chart, a diagram or an embedded object.
    fn frame(&mut self, p: &'a Part<'a>, e: usize, el: &mut Element, m: &mut More, deep: u32) {
        let x = &p.x;
        el.kind = "shape".into();
        el.shape = "rect".into();
        let Some(data) = down(x, e, &["a:graphic", "a:graphicData"]) else {
            m.fixed = "object".into();
            return;
        };
        if let Some(t) = x.child(data, "a:tbl") {
            el.kind = "table".into();
            m.table = Some(self.table(At { x, rels: &p.rels, e: t }));
            el.header = x.child(t, "a:tblPr").and_then(|p| yes(x, p, "firstRow")).unwrap_or(false);
            return;
        }
        let inner = x.children(data).next();
        if let Some(c) = inner.filter(|c| x.name(*c) == "c:chart") {
            m.fixed = "chart".into();
            m.chart = x.attr(c, "r:id").and_then(|i| p.rels.get(&*i)).and_then(|r| self.chart(&r.path));
            return;
        }
        if let Some(d) = inner.filter(|c| x.name(*c) == "dgm:relIds") {
            m.fixed = "diagram".into();
            let drawn = x.attr(d, "r:dm").and_then(|i| p.rels.get(&*i)).and_then(|r| self.cx.parts.get(&r.path)).and_then(|d| {
                let s = String::from_utf8_lossy(d);
                let id = s.split("relId=\"").nth(1)?.split('"').next()?.to_string();
                Some(p.rels.get(&id)?.path.clone())
            });
            let drawn = drawn.or_else(|| p.of_type("diagramDrawing").map(|r| r.path.clone()));
            if let Some(q) = drawn.and_then(|d| part(self.cx.parts, &d)) {
                m.parts = self.drawn(&q, deep);
            }
            if m.parts.is_empty() {
                let of = |a: &str| x.attr(d, a).and_then(|i| p.rels.get(&*i)).map(|r| r.path.clone());
                let name = of("r:lo").and_then(|l| part(self.cx.parts, &l)).and_then(|l| Some(l.x.attr(0, "uniqueId")?.into_owned())).unwrap_or_default();
                if let Some(q) = of("r:dm").and_then(|d| part(self.cx.parts, &d)) {
                    m.parts = self.laid(&q, &name, (el.w, el.h));
                }
            }
            m.parts_w = Some(el.w as f32);
            return;
        }
        // An embedded object shows the picture its program left.
        m.fixed = "object".into();
        let held = x.inside(e).filter(|c| x.name(*c) == "p:oleObj").last();
        m.media = held.and_then(|o| p.rels.get(&*x.attr(o, "r:id")?)).map(|r| Arc::from(r.place()));
        if held.is_some() && !m.media.as_deref().is_some_and(|f| super::beyond(f) || self.cx.parts.contains_key(f)) {
            // It is gone from the file: only its picture is there.
            (m.fixed, m.media) = ("nothing".into(), None);
        }
        if let Some(q) = x.inside(e).filter(|c| x.name(*c) == "p:pic").last() {
            if let Some(Paint::Picture { id, crop, alpha, .. }) = fill_of(x, q).and_then(|f| self.cx.blip(At { x, rels: &p.rels, e: f }, self.pics)) {
                el.kind = "image".into();
                el.src = format!("media:{id}");
                (m.crop, m.alpha) = (crop, alpha);
            }
            if let Some(l) = sp_pr(x, q).and_then(|s| x.child(s, "a:ln")) {
                m.line = self.cx.line(At { x, rels: &p.rels, e: l }, None, None, self.pics);
            }
        } else if let Some(id) = held.and_then(|o| x.attr(o, "spid")).and_then(|s| self.older(p, &s)) {
            el.kind = "image".into();
            el.src = format!("media:{id}");
        }
    }

    /// The picture of an object in a deck of 2007: it stands in a drawing beside the slide.
    fn older(&mut self, p: &Part, shape: &str) -> Option<String> {
        let path = &p.of_type("vmlDrawing")?.path;
        let q = part(self.cx.parts, path)?;
        let s = (0..q.x.els.len()).find(|e| q.x.name(*e) == "v:shape" && ["id", "o:spid"].iter().any(|n| q.x.attr(*e, n).is_some_and(|v| v == shape)))?;
        let d = q.x.inside(s).find(|c| q.x.name(*c) == "v:imagedata")?;
        let id = ["o:relid", "r:id", "r:pict"].iter().find_map(|n| q.x.attr(d, n))?;
        super::media(self.cx.parts, q.rels.get(&*id)?, self.pics)
    }

    /// The shapes a diagram was last drawn as.
    fn drawn(&mut self, q: &Part, deep: u32) -> Vec<Element> {
        let Some(t) = q.x.child(0, "dsp:spTree") else { return Vec::new() };
        // The part does not live as long as the deck's: read with a reader of its own.
        let cx = Cx { parts: self.cx.parts, unit: self.cx.unit, master: self.cx.master, map: self.cx.map.clone(), number: self.cx.number, slide: NEW };
        let u = self.cx.unit;
        let mut r = Reader { cx: shorter(cx), pics: self.pics, bare: false, unseen: Vec::new(), hidden: false };
        let mut out = Vec::new();
        r.tree(q, None, t, &Affine([u, 0.0, 0.0, u, 0.0, 0.0]), true, &mut out, deep + 1);
        out
    }

    /// A diagram nobody drew yet, from its texts alone.
    fn laid(&mut self, q: &Part, name: &str, (w, h): (f64, f64)) -> Vec<Element> {
        let (all, tops) = diagram::nodes(&q.x);
        let spots = diagram::arrange(&all, &tops, diagram::way(name), w, h);
        let inset = self.cx.px(4.0 * PT);
        // The middle of a circle, and what an arrow leaves between its tips.
        let room = |s: &diagram::Spot| {
            let (kx, ky) = match s.shape { "ellipse" => (0.7, 0.7), "chevron" => ((1.0 - s.b[3] / s.b[2]).max(0.2), 1.0), _ => (1.0, 1.0) };
            (s.b[2] * kx - 2.0 * f64::from(inset), s.b[3] * ky - 2.0 * f64::from(inset))
        };
        let texts: Vec<(Vec<&str>, f64, f64)> = spots.iter().filter(|s| !s.nodes.is_empty()).map(|s| (s.nodes.iter().map(|n| all[n.0].text.as_str()).collect(), room(s).0, room(s).1)).collect();
        let size = diagram::size(&texts, f64::from(self.cx.px(40.0 * PT))) as f32;
        let (fill, white) = (self.cx.scheme("accent1"), self.cx.scheme("lt1"));
        let mut base = Chars { size, color: white, font: self.cx.face("+mn-lt"), ..Chars::default() };
        (base.face, base.narrow) = font(&base.font);
        let cx = Cx { parts: self.cx.parts, unit: self.cx.unit, master: self.cx.master, map: self.cx.map.clone(), number: self.cx.number, slide: NEW };
        let mut r = Reader { cx: shorter(cx), pics: self.pics, bare: false, unseen: Vec::new(), hidden: false };
        let mut out = Vec::new();
        for (i, s) in spots.iter().enumerate() {
            let mut body = Body { paras: Vec::new(), inset: [inset; 4], valign: 1, ..Body::default() };
            for (n, deep) in &s.nodes {
                let Some(e) = all[*n].e else { continue };
                let first = Body { paras: Vec::new(), ..body.clone() };
                for mut p in r.body(At { x: &q.x, rels: &q.rels, e }, &[], &base, &[], first).paras {
                    if s.nodes.len() > 1 && *deep > 0 {
                        p.level = deep - 1;
                        p.left = size * 0.7 * f32::from(*deep);
                        p.first = -size * 0.7;
                        p.bullet = Some(Bullet { mark: Mark::Text("\u{2022}".into()), color: None, size: 1.0 });
                    } else {
                        p.align = 1;
                    }
                    body.paras.push(p);
                }
            }
            let geo = if s.shape == "rect" { Geo::Rect } else { Geo::Preset(s.shape.into(), Vec::new()) };
            let line = (!s.nodes.is_empty()).then(|| Line { color: white, width: self.cx.px(PT), ..Line::default() });
            let more = More { src: i, slide: NEW, unit: NEW, alpha: 1.0, geo, fill: Paint::Solid(fill), line, body: Some(body).filter(|b| !b.paras.is_empty()), ..More::default() };
            let kind = if s.shape == "ellipse" { "ellipse" } else { "rect" };
            out.push(Element { id: format!("d{i}"), kind: "shape".into(), shape: kind.into(), x: s.b[0], y: s.b[1], w: s.b[2], h: s.b[3], more: Some(Arc::new(more)), ..Element::default() });
        }
        out
    }

    fn table(&mut self, at: At<'a>) -> Table {
        let x = at.x;
        let pr = x.child(at.e, "a:tblPr");
        let on = |a: &str| pr.is_some_and(|p| yes(x, p, a) == Some(true));
        let id = pr.and_then(|p| x.child(p, "a:tableStyleId")).map(|i| x.text(x.inner(i)).trim().to_string()).unwrap_or_default();
        let styles = self.cx.master.tables;
        let known = styles.and_then(|s| s.children(0).find(|e| s.attr(*e, "styleId").is_some_and(|i| i == id)).map(|e| (s, e)));
        let parts = match known {
            Some((s, e)) => Some(self.table_style(s, e)),
            None => self.known_style(&id),
        };
        let color = self.cx.scheme("tx1");
        let style = parts.map(|parts| Arc::new(TableStyle { on: ["firstRow", "lastRow", "firstCol", "lastCol", "bandRow", "bandCol"].map(on), parts, color }));
        let mut t = Table { cols: x.child(at.e, "a:tblGrid").map(|g| x.children(g).filter(|c| x.name(*c) == "a:gridCol").map(|c| (self.cx.px(num(x, c, "w").unwrap_or(0.0)), c)).collect()).unwrap_or_default(), style: style.clone(), ..Table::default() };
        let rows: Vec<usize> = x.children(at.e).filter(|c| x.name(*c) == "a:tr").collect();
        let size = self.cx.px(18.0 * PT);
        for (ri, tr) in rows.iter().enumerate() {
            t.rows.push((self.cx.px(num(x, *tr, "h").unwrap_or(0.0)), *tr));
            let mut row = Vec::new();
            let cells: Vec<usize> = x.children(*tr).filter(|c| x.name(*c) == "a:tc").collect();
            for (ci, tc) in cells.iter().enumerate() {
                let mut base = Chars { size, color, font: self.cx.face("+mn-lt"), ..Chars::default() };
                let mut c = Cell { cols: num(x, *tc, "gridSpan").unwrap_or(1.0).max(1.0) as usize, rows: num(x, *tc, "rowSpan").unwrap_or(1.0).max(1.0) as usize, covered: yes(x, *tc, "hMerge") == Some(true) || yes(x, *tc, "vMerge") == Some(true), src: *tc, ..Cell::default() };
                if let Some(st) = &style {
                    let l = st.look((ri, ci), (rows.len(), cells.len()), (c.rows, c.cols));
                    (base.bold, base.color, c.fill, c.edges) = (l.bold, l.color, l.fill, l.edges);
                }
                (base.face, base.narrow) = font(&base.font);
                let mut first = Body { inset: [91_440.0, 45_720.0, 91_440.0, 45_720.0].map(|v| self.cx.px(v)), ..Body::default() };
                if let Some(q) = x.child(*tc, "a:tcPr") {
                    for (i, n) in ["marL", "marT", "marR", "marB"].iter().enumerate() {
                        if let Some(v) = num(x, q, n) {
                            first.inset[i] = self.cx.px(v);
                        }
                    }
                    first.valign = match x.attr(q, "anchor").as_deref() { Some("ctr") => 1, Some("b") => 2, _ => 0 };
                    first.turn = match x.attr(q, "vert").as_deref() { Some("vert" | "eaVert") => 1, Some("vert270") => 3, _ => 0 };
                    if let Some(f) = self.cx.fill(At { e: q, ..at }, None, self.pics) {
                        c.fill = f;
                    }
                    for (k, n) in ["a:lnL", "a:lnR", "a:lnT", "a:lnB"].iter().enumerate() {
                        if let Some(l) = x.child(q, n) {
                            c.edges[k] = self.cx.line(At { e: l, ..at }, c.edges[k].take(), None, self.pics);
                        }
                    }
                }
                c.body = match x.child(*tc, "a:txBody") {
                    Some(b) => {
                        let lists: Vec<At> = Vec::new();
                        self.body(At { e: b, ..at }, &lists, &base, &[], first)
                    }
                    None => Body { paras: vec![Para { end: base, ..Para::default() }], ..first },
                };
                row.push(c);
            }
            // A row may have fewer cells than the grid has columns.
            while row.len() < t.cols.len() {
                row.push(Cell { cols: 1, rows: 1, src: NEW, ..Cell::default() });
            }
            t.cells.push(row);
        }
        t
    }

    /// A table style the file describes.
    fn table_style(&mut self, s: &'a Xml<'a>, e: usize) -> [TablePart; 9] {
        let sat = At { x: s, rels: &self.cx.master.part.rels, e };
        ["a:wholeTbl", "a:band1H", "a:band2H", "a:band1V", "a:band2V", "a:firstCol", "a:lastCol", "a:lastRow", "a:firstRow"].map(|n| {
            let mut out = TablePart::default();
            let Some(q) = s.child(e, n) else { return out };
            if let Some(tx) = s.child(q, "a:tcTxStyle") {
                out.bold = s.attr(tx, "b").map(|b| b == "on");
                out.color = self.cx.color(s, tx, None);
            }
            let Some(tcs) = s.child(q, "a:tcStyle") else { return out };
            if let Some(f) = s.child(tcs, "a:fill").and_then(|f| self.cx.fill(At { e: f, ..sat }, None, self.pics)) {
                out.fill = Some(f);
            } else if let Some(f) = s.child(tcs, "a:fillRef") {
                let ph = self.cx.color(s, f, None);
                out.fill = Some(self.cx.fill_of_style("a:fillStyleLst", num(s, f, "idx").unwrap_or(1.0) as usize, ph, self.pics).unwrap_or_default());
            }
            let Some(bd) = s.child(tcs, "a:tcBdr") else { return out };
            for (k, side) in ["a:left", "a:right", "a:top", "a:bottom", "a:insideH", "a:insideV"].iter().enumerate() {
                let Some(q) = s.child(bd, side) else { continue };
                if let Some(l) = s.child(q, "a:ln") {
                    out.sides[k] = Some(self.cx.line(At { e: l, ..sat }, None, None, self.pics));
                } else if let Some(r) = s.child(q, "a:lnRef") {
                    let ph = self.cx.color(s, r, None);
                    out.sides[k] = Some(self.cx.styled("a:lnStyleLst", num(s, r, "idx").unwrap_or(1.0) as usize).and_then(|a| self.cx.line(a, None, ph, self.pics)));
                }
            }
            out
        })
    }

    /// PowerPoint's own styles, which files name without describing them.
    fn known_style(&self, id: &str) -> Option<[TablePart; 9]> {
        let accent = match id {
            "{5C22544A-7EE6-4342-B048-85BDC9FD1C3A}" => "accent1",
            "{21E4AEA4-8DFA-4A89-87EB-49C32662AFE0}" => "accent2",
            "{F5AB1C69-6EDB-4FF4-983F-18BD219EF322}" => "accent3",
            "{00A15C55-8517-42AA-B614-E9B94910E393}" => "accent4",
            "{7DF18680-E054-41AD-8BC1-D1AEF772440D}" => "accent5",
            "{93296810-A885-4BE3-A3E7-6D5BEEA58F35}" => "accent6",
            "{073A0DAA-6AF3-43AB-8588-CEC1D06C72B9}" => "dk1",
            "{5940675A-B579-460E-94D1-54222C63F5DA}" => "",
            _ => return None,
        };
        let mut out: [TablePart; 9] = Default::default();
        let line = |color: Rgba, w: f64| Some(Some(Line { color, width: self.cx.px(w), ..Line::default() }));
        if accent.is_empty() {
            out[0].sides = std::array::from_fn(|_| line(self.cx.scheme("tx1"), 12_700.0));
            return Some(out);
        }
        let a = self.cx.scheme(accent);
        let tint = |k: f64| Some(Paint::Solid([encoded(linear(a[0]) * k + 1.0 - k), encoded(linear(a[1]) * k + 1.0 - k), encoded(linear(a[2]) * k + 1.0 - k), 255]));
        let white = self.cx.scheme("lt1");
        out[0].fill = tint(0.2);
        out[0].sides = std::array::from_fn(|_| line(white, 12_700.0));
        (out[1].fill, out[3].fill) = (tint(0.4), tint(0.4));
        for p in &mut out[5..] {
            (p.bold, p.color, p.fill) = (Some(true), Some(white), Some(Paint::Solid(a)));
        }
        out[8].sides[3] = line(white, 38_100.0);
        Some(out)
    }

    fn chart(&self, path: &str) -> Option<Chart> {
        let p = part(self.cx.parts, path)?;
        let x = &p.x;
        let c = x.child(0, "c:chart")?;
        let area = x.child(c, "c:plotArea")?;
        let letters = |e: usize| x.inside(e).filter(|t| matches!(x.name(*t), "a:t" | "c:v")).map(|t| lite_office::xml::unescape(x.text(x.inner(t))).into_owned()).collect::<Vec<_>>().join("");
        let mut out = Chart { title: x.child(c, "c:title").map(letters).unwrap_or_default(), legend: x.child(c, "c:legend").is_some(), ..Chart::default() };
        // The points of a cache: by their index.
        let points = |e: usize| {
            let mut v: Vec<(usize, String)> = x.inside(e).filter(|t| x.name(*t) == "c:pt").filter_map(|t| Some((num(x, t, "idx")? as usize, x.child(t, "c:v").map(|v| lite_office::xml::unescape(x.text(x.inner(v))).into_owned())?))).collect();
            v.retain(|p| p.0 < 4096);
            v
        };
        let val = |e: usize, n: &str| x.child(e, n).and_then(|d| x.attr(d, "val")).map(|v| v.into_owned());
        let plots = || x.children(area).filter(|e| x.name(*e).ends_with("Chart") || x.name(*e).ends_with("Chart3D"));
        let axes: Vec<usize> = x.children(area).filter(|e| matches!(x.name(*e), "c:catAx" | "c:dateAx" | "c:valAx")).collect();
        // The axis of the numbers a group goes by is the last it names, that of the names the first.
        let of = |g: usize| -> Vec<usize> { x.children(g).filter(|e| x.name(*e) == "c:axId").filter_map(|e| x.attr(e, "val").map(|v| v.into_owned())).filter_map(|id| axes.iter().copied().find(|a| val(*a, "c:axId").as_ref() == Some(&id))).collect() };
        let numbers = |g: usize| of(g).into_iter().rev().find(|a| x.name(*a) == "c:valAx");
        let axis = |a: usize| {
            let end = |k: &str| x.child(a, "c:scaling").and_then(|s| val(s, k)).and_then(|v| v.parse::<f64>().ok()).filter(|v| v.is_finite());
            Axis { title: x.child(a, "c:title").map(letters).unwrap_or_default(), ends: (end("c:min"), end("c:max")) }
        };
        let main = plots().next().and_then(numbers);
        out.up[0] = main.map(axis).unwrap_or_default();
        out.across = plots().next().and_then(|g| of(g).into_iter().find(|a| Some(*a) != main)).map(axis).unwrap_or_default().title;
        if let Some(a) = plots().next().and_then(|g| of(g).into_iter().find(|a| Some(*a) != main)) {
            if x.name(a) == "c:valAx" {
                out.along = axis(a).ends;
            } else {
                out.reversed = x.child(a, "c:scaling").and_then(|s| val(s, "c:orientation")).as_deref() == Some("maxMin");
            }
        }
        let says = |e: usize| {
            let l = x.child(e, "c:dLbls")?;
            let on = |k: &str| matches!(val(l, k).as_deref(), Some("1" | "true"));
            if on("c:showPercent") { Some("percent") } else { on("c:showVal").then_some("value") }
        };
        let palette = |i: usize| self.cx.scheme(["accent1", "accent2", "accent3", "accent4", "accent5", "accent6"][i % 6]);
        for g in plots() {
            let kind = match x.local(g).trim_end_matches("3D").trim_end_matches("Chart") {
                "bar" => if x.child(g, "c:barDir").and_then(|d| x.attr(d, "val")).is_some_and(|v| v == "bar") { "bar" } else { "column" },
                "line" | "stock" => "line",
                "radar" => "radar",
                "area" | "surface" => "area",
                "pie" | "ofPie" => "pie",
                "doughnut" => "doughnut",
                _ => "scatter",
            };
            if out.kind.is_empty() {
                out.kind = kind.into();
            }
            out.stacked |= x.child(g, "c:grouping").and_then(|d| x.attr(d, "val")).is_some_and(|v| v == "stacked" || v == "percentStacked");
            out.shares |= val(g, "c:grouping").as_deref() == Some("percentStacked");
            let by = numbers(g);
            let second = by.is_some() && by != main && matches!(kind, "column" | "line" | "area");
            if let Some(a) = by.filter(|_| second) {
                out.up[1] = axis(a);
            }
            for s in x.children(g).filter(|e| x.name(*e) == "c:ser") {
                // What a line says of its own numbers goes before what its group does.
                let told = if x.child(s, "c:dLbls").is_some() { says(s) } else { says(g) };
                if let (true, Some(w)) = (out.says.is_empty(), told) {
                    out.says = w.into();
                }
                let stroke = x.child(s, "c:spPr").and_then(|p| x.child(p, "a:ln"));
                let joined = x.local(g) == "scatterChart" && !matches!(val(g, "c:scatterStyle").as_deref(), Some("marker" | "none")) && !stroke.is_some_and(|l| x.child(l, "a:noFill").is_some());
                let mut r = Series { kind: kind.into(), second, mute: told.is_none(), joined, name: x.child(s, "c:tx").map(letters).unwrap_or_default(), ..Series::default() };
                if let Some(cat) = x.child(s, "c:cat").filter(|_| out.names.is_empty()) {
                    for (i, n) in points(cat) {
                        if out.names.len() <= i {
                            out.names.resize(i + 1, String::new());
                        }
                        out.names[i] = n;
                    }
                }
                if let Some(v) = x.child(s, "c:val").or_else(|| x.child(s, "c:yVal")) {
                    for (i, n) in points(v) {
                        if r.values.len() <= i {
                            r.values.resize(i + 1, None);
                        }
                        r.values[i] = n.parse().ok();
                    }
                }
                if let Some(v) = x.child(s, "c:xVal") {
                    r.xs = points(v).into_iter().map(|p| p.1.parse().unwrap_or(p.0 as f64)).collect();
                }
                let pr = x.child(s, "c:spPr");
                let of = |e: usize| x.child(e, "a:solidFill").and_then(|f| self.cx.color(x, f, None));
                r.color = pr.and_then(of).or_else(|| pr.and_then(|p| x.child(p, "a:ln")).and_then(of)).or_else(|| x.child(s, "c:marker").and_then(|m| x.child(m, "c:spPr")).and_then(of).filter(|_| matches!(kind, "line" | "radar" | "scatter"))).or(Some(palette(out.series.len())));
                out.series.push(r);
            }
        }
        out.series.iter_mut().for_each(|s| s.mute &= !out.says.is_empty());
        Some(out)
    }
}

/// Several objects as the parts of one.
fn together(mut many: Vec<Element>, tf: &Affine) -> Element {
    let edge = |f: &dyn Fn(&Element) -> f64, g: fn(f64, f64) -> f64| many.iter().map(f).reduce(g).unwrap_or(0.0);
    let (x, y) = (edge(&|e| e.x.min(e.x + e.w), f64::min), edge(&|e| e.y.min(e.y + e.h), f64::min));
    let (w, h) = (edge(&|e| e.x.max(e.x + e.w), f64::max) - x, edge(&|e| e.y.max(e.y + e.h), f64::max) - y);
    let first = many[0].more.clone().unwrap_or_default();
    many.iter_mut().for_each(|e| (e.x, e.y) = (e.x - x, e.y - y));
    let id = many[0].id.clone();
    let more = More { src: first.src, slide: first.slide, unit: first.unit, group: Some(tf.0), alpha: 1.0, parts: many, parts_w: Some(w as f32), ..More::default() };
    let mut e = Element { id, kind: "shape".into(), shape: "rect".into(), x, y, w, h, more: Some(Arc::new(more)), ..Element::default() };
    plain(&mut e);
    e
}

/// A reader for a part that lives shorter than the deck's own.
fn shorter<'b, 'a: 'b>(c: Cx<'a>) -> Cx<'b> {
    c
}

fn theme<'a>(parts: &'a Parts, path: &str) -> Option<Theme<'a>> {
    let p = part(parts, path)?;
    let x = &p.x;
    let s = down(x, 0, &["a:themeElements", "a:clrScheme"]);
    let colors = SLOTS.map(|n| {
        let c = s.and_then(|s| x.child(s, &format!("a:{n}"))).and_then(|c| x.children(c).next());
        c.and_then(|c| x.attr(c, "lastClr").or_else(|| x.attr(c, "val"))).map_or([0, 0, 0, 255], |v| if v.len() == 6 { hex6(&v) } else { named(&v) })
    });
    let f = |n: &str| down(x, 0, &["a:themeElements", "a:fontScheme", n, "a:latin"]).and_then(|l| x.attr(l, "typeface")).map(|t| t.into_owned()).unwrap_or_default();
    let fonts = [f("a:majorFont"), f("a:minorFont")];
    Some(Theme { colors, fonts, rels: p.rels, x: p.x })
}

fn color_map(x: &Xml, e: usize) -> HashMap<String, String> {
    lite_office::xml::attrs(x.tag(e)).map(|(k, v, _)| (k.to_string(), v.to_string())).collect()
}

/// The slides' parts in their order.
pub fn slide_paths(parts: &Parts) -> Option<Vec<(String, String)>> {
    let p = part(parts, "ppt/presentation.xml")?;
    let l = p.x.child(0, "p:sldIdLst");
    Some(l.into_iter().flat_map(|l| p.x.children(l)).filter_map(|s| {
        let id = p.x.attr(s, "r:id")?.into_owned();
        Some((p.rels.get(&id).filter(|r| parts.contains_key(&r.path))?.path.clone(), id))
    }).collect())
}

/// The text of the notes page of a slide: the paragraphs of its body.
pub fn notes_of(x: &Xml) -> Option<(usize, String)> {
    let e = (0..x.els.len()).filter(|e| x.name(*e) == "p:sp").find(|e| holder(x, *e).is_some_and(|h| h.0 == "body"))?;
    let b = x.child(e, "p:txBody")?;
    let line = |p: usize| x.inside(p).filter_map(|t| match x.name(t) {
        "a:t" => Some(lite_office::xml::unescape(x.text(x.inner(t))).into_owned()),
        "a:br" => Some(BREAK.to_string()),
        _ => None,
    }).collect::<String>();
    Some((b, x.children(b).filter(|p| x.name(*p) == "a:p").map(line).collect::<Vec<_>>().join("\n")))
}

const TRANSITIONS: [(&str, &str); 6] = [("p:fade", "fade"), ("p:push", "push"), ("p:zoom", "zoom"), ("p:wipe", "slide"), ("p:cover", "slide"), ("p:pull", "slide")];

/// The transition of a slide by the names there are here.
pub fn transition(x: &Xml) -> String {
    let Some(t) = x.children(0).find_map(|c| if x.name(c) == "p:transition" { Some(c) } else { x.inside(c).find(|e| x.name(c) == "mc:AlternateContent" && x.name(*e) == "p:transition") }) else { return "none".into() };
    let Some(k) = x.children(t).find(|c| x.name(*c) != "p:sndAc" && x.name(*c) != "p:extLst") else { return "none".into() };
    TRANSITIONS.iter().find(|p| p.0 == x.name(k)).map_or("fade", |p| p.1).into()
}

/// What each click brings in, by the ids the objects have on the slide.
fn builds(x: &Xml, ids: &timing::Ids, all: &[Element]) -> Vec<Vec<(usize, Option<usize>)>> {
    let Some(main) = (0..x.els.len()).find(|e| x.name(*e) == "p:cTn" && x.attr(*e, "nodeType").is_some_and(|n| n == "mainSeq")) else { return Vec::new() };
    let Some(list) = x.child(main, "p:childTnLst") else { return Vec::new() };
    let mut out = Vec::new();
    for click in x.children(list) {
        let mut step: Vec<(usize, Option<usize>)> = Vec::new();
        for c in x.inside(click).filter(|e| x.name(*e) == "p:cTn" && x.attr(*e, "presetClass").is_some_and(|c| c == "entr")) {
            for t in x.inside(c).filter(|e| x.name(*e) == "p:spTgt") {
                let Some(hits) = x.attr(t, "spid").and_then(|i| ids.get(&*i)) else { continue };
                let para = x.inside(t).find(|r| x.name(*r) == "p:pRg").and_then(|r| num(x, r, "st")).map(|n| n as usize);
                let hits: Vec<Aim> = hits.iter().map(|h| Aim { para, ..*h }).collect();
                timing::step(&hits, all, &mut step);
            }
        }
        if !step.is_empty() {
            out.push(step);
        }
    }
    out
}

pub fn read(parts: &Parts, pics: &mut Pictures) -> Option<Read> {
    let pres = part(parts, "ppt/presentation.xml")?;
    let size = pres.x.child(0, "p:sldSz");
    let (cx, cy) = (size.and_then(|s| num(&pres.x, s, "cx")).filter(|v| *v > 0.0).unwrap_or(9_144_000.0), size.and_then(|s| num(&pres.x, s, "cy")).filter(|v| *v > 0.0).unwrap_or(6_858_000.0));
    let unit = 640.0 / cx;
    let tables = pres.of_type("tableStyles").and_then(|r| part(parts, &r.path));
    let first = num(&pres.x, 0, "firstSlideNum").unwrap_or(1.0) as i64;

    // Every master with its layouts, in the order of the file.
    let mut masters: Vec<Master> = Vec::new();
    let mut layouts: Vec<(usize, Part)> = Vec::new();
    let ids = pres.x.child(0, "p:sldMasterIdLst");
    for m in ids.into_iter().flat_map(|l| pres.x.children(l)).filter_map(|m| pres.rels.get(&*pres.x.attr(m, "r:id")?)) {
        let Some(p) = part(parts, &m.path) else { continue };
        let theme = p.of_type("theme").and_then(|r| theme(parts, &r.path));
        let map = p.x.child(0, "p:clrMap").map(|e| color_map(&p.x, e)).unwrap_or_default();
        for l in p.x.child(0, "p:sldLayoutIdLst").into_iter().flat_map(|l| p.x.children(l)).filter_map(|l| p.rels.get(&*p.x.attr(l, "r:id")?)) {
            if let Some(q) = part(parts, &l.path) {
                layouts.push((masters.len(), q));
            }
        }
        masters.push(Master { part: p, theme, map, tables: tables.as_ref().map(|t| &t.x) });
    }
    if masters.is_empty() {
        return None;
    }
    let mapped = |m: &Master, x: &Xml| x.child(0, "p:clrMapOvr").and_then(|o| x.child(o, "a:overrideClrMapping")).map_or_else(|| m.map.clone(), |e| color_map(x, e));
    let base = Affine([unit, 0.0, 0.0, unit, 0.0, 0.0]);

    let mut design = Design { height: cy * unit, unit, first, point: PT * unit, ..Design::default() };
    if let Some(t) = &masters[0].theme {
        (design.colors, design.fonts) = (t.colors, t.fonts.clone());
    }
    for (mi, l) in &layouts {
        let m = &masters[*mi];
        let mut r = Reader { cx: Cx { parts, unit, master: m, map: mapped(m, &l.x), number: 0, slide: NEW }, pics, bare: false, unseen: Vec::new(), hidden: false };
        let mut look = Look { name: l.x.child(0, "p:cSld").and_then(|c| l.x.attr(c, "name")).unwrap_or_default().into_owned(), part: l.path.clone(), ..Look::default() };
        look.ground = ground(&mut r, l).or_else(|| ground(&mut r, &m.part)).unwrap_or(Paint::Solid(r.cx.scheme("bg1")));
        if yes(&l.x, 0, "showMasterSp") != Some(false) {
            if let Some(t) = down(&m.part.x, 0, &["p:cSld", "p:spTree"]) {
                r.tree(&m.part, None, t, &base, false, &mut look.shapes, 0);
            }
        }
        if let Some(t) = down(&l.x, 0, &["p:cSld", "p:spTree"]) {
            r.tree(l, Some(l), t, &base, false, &mut look.shapes, 0);
            // The boxes a new slide gets, as a slide with nothing in them would have.
            let mut all = Vec::new();
            r.bare = true;
            r.tree(l, Some(l), t, &base, true, &mut all, 0);
            r.bare = false;
            for mut e in all {
                let Some(m) = &mut e.more else { continue };
                let m = Arc::make_mut(m);
                if m.holder.as_ref().is_none_or(|h| matches!(h.0.as_str(), "dt" | "ftr" | "sldNum" | "hdr")) {
                    continue;
                }
                (m.src, m.follows, m.hint) = (NEW, true, true);
                if let Some(b) = &mut m.body {
                    b.paras.truncate(1);
                    b.paras.iter_mut().for_each(|p| p.src = NEW);
                } else {
                    m.body = Some(Body::default());
                }
                (e.kind, e.src) = ("text".into(), String::new());
                plain(&mut e);
                look.holders.push(e);
            }
        }
        design.looks.push(look);
    }

    let mut slides = Vec::new();
    for (n, (path, _)) in slide_paths(parts)?.iter().enumerate() {
        let Some(p) = part(parts, path) else {
            slides.push(super::blank(n, 0));
            continue;
        };
        let li = p.of_type("slideLayout").and_then(|r| layouts.iter().position(|l| l.1.path == r.path)).unwrap_or(0);
        let mut s = super::blank(n, li);
        let Some((mi, l)) = layouts.get(li) else {
            slides.push(s);
            continue;
        };
        let m = &masters[*mi];
        let map = if p.x.child(0, "p:clrMapOvr").and_then(|o| p.x.child(o, "a:overrideClrMapping")).is_some() { mapped(m, &p.x) } else { mapped(m, &l.x) };
        let mut els = Vec::new();
        let mut more = SlideMore { src: n, look: li, shapes: yes(&p.x, 0, "showMasterSp") != Some(false), hidden: yes(&p.x, 0, "show") == Some(false), ..SlideMore::default() };
        {
            // The part lives only for this slide.
            let (p, l): (&Part, &Part) = (&p, l);
            let mut r = Reader { cx: shorter(Cx { parts, unit, master: m, map: map.clone(), number: first + n as i64, slide: n }), pics, bare: false, unseen: Vec::new(), hidden: false };
            more.ground = ground(&mut r, p);
            if let Some(t) = down(&p.x, 0, &["p:cSld", "p:spTree"]) {
                r.tree(p, Some(l), t, &base, true, &mut els, 0);
            }
            more.unseen = std::mem::take(&mut r.unseen);
        }
        let mut ids: timing::Ids = els.iter().filter_map(|e| e.more.as_ref()).filter_map(|m| Some((super::shape_id(&p.x, m.src)?, vec![Aim { what: m.src, para: None, group: false }]))).collect();
        for g in p.x.named("p:grpSp") {
            let within: Vec<&More> = els.iter().filter_map(|e| e.more.as_deref()).filter(|m| p.x.inside(g).contains(&m.src)).collect();
            let whole = within.iter().any(|m| m.unit == g);
            if let Some(id) = super::shape_id(&p.x, g) {
                ids.insert(id, if whole { vec![Aim { what: g, para: None, group: true }] } else { within.iter().map(|m| Aim { what: m.src, para: None, group: false }).collect() });
            }
        }
        more.builds = builds(&p.x, &ids, &els);
        let cx = Cx { parts, unit, master: m, map, number: 0, slide: n };
        let sound = |id: &str| p.rels.get(id).map(Rel::place);
        more.timing = timing::read_pptx(&p.x, &ids, &|e| cx.color(&p.x, e, None), &sound).map(Arc::new);
        more.comments = comments(parts, &p, &pres, unit);
        s.base.transition = transition(&p.x);
        s.base.notes = p.of_type("notesSlide").and_then(|r| part(parts, &r.path)).and_then(|q| notes_of(&q.x)).map(|n| n.1.replace(BREAK, "\n")).unwrap_or_default();
        (s.elements, s.more) = (els, Some(Arc::new(more)));
        slides.push(s);
    }
    Some(Read { design, slides })
}

fn ground<'a>(r: &mut Reader<'a, '_>, p: &'a Part<'a>) -> Option<Paint> {
    let x = &p.x;
    let bg = down(x, 0, &["p:cSld", "p:bg"])?;
    if let Some(e) = x.child(bg, "p:bgPr") {
        return r.cx.fill(At { x, rels: &p.rels, e }, None, r.pics);
    }
    let e = x.child(bg, "p:bgRef")?;
    let i = num(x, e, "idx").unwrap_or(0.0) as usize;
    let c = r.cx.color(x, e, None);
    if i > 1000 { r.cx.fill_of_style("a:bgFillStyleLst", i - 1000, c, r.pics) } else { r.cx.fill_of_style("a:fillStyleLst", i, c, r.pics) }.or(c.map(Paint::Solid))
}
