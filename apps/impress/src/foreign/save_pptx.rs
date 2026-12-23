//! Puts the changes of a deck into the .pptx it was read from. What was not touched
//! stays as it was in the file, byte by byte; objects made here are written whole. The
//! result is read back and compared before it is used ([`told`]).

use std::collections::{HashMap, HashSet};

use lite_impress_core::foreign::*;
use lite_impress_core::geometry::{self, Cmd, Shade};
use lite_impress_core::model::{DeckSlide, Element};
use lite_impress_core::package::ext_for_mime;
use lite_office::keep;
use lite_office::xml::{attrs, escape, escape_attr, set_attr, Edits, Xml};

use super::bit::Bit;
use super::pptx::{self, down, num, PT};
use super::{rels, rels_path, shape_id, Affine, Parts, Rel};
use crate::doc::{Pictures, State};

const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
const DECL: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const GROUP: &str = "<p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/><a:chOff x=\"0\" y=\"0\"/><a:chExt cx=\"0\" cy=\"0\"/></a:xfrm></p:grpSpPr>";
const FILLS: [&str; 6] = ["a:solidFill", "a:noFill", "a:gradFill", "a:blipFill", "a:pattFill", "a:grpFill"];
const EFFECTS: [&str; 5] = ["a:effectLst", "a:effectDag", "a:scene3d", "a:sp3d", "a:extLst"];
/// What comes after a fill among the properties of text.
const AFTER_FILL: [&str; 17] = ["a:effectLst", "a:effectDag", "a:highlight", "a:uLnTx", "a:uLn", "a:uFillTx", "a:uFill", "a:latin", "a:ea", "a:cs", "a:sym", "a:hlinkClick", "a:hlinkMouseOver", "a:rtl", "a:extLst", "a:tailEnd", "a:headEnd"];
const BULLETS: [&str; 11] = ["a:buClrTx", "a:buClr", "a:buSzTx", "a:buSzPct", "a:buSzPts", "a:buFontTx", "a:buFont", "a:buNone", "a:buAutoNum", "a:buChar", "a:buBlip"];

pub fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.03
}

pub fn space_near(a: Space, b: Space) -> bool {
    match (a, b) {
        (Space::Times(a), Space::Times(b)) => (a - b).abs() < 0.002,
        (Space::Exact(a), Space::Exact(b)) => near(a, b),
        // None at all is the same either way.
        (Space::Times(a), Space::Exact(b)) | (Space::Exact(b), Space::Times(a)) => a == 0.0 && near(b, 0.0),
    }
}

fn thousandths(v: f32) -> String {
    format!("{}", (f64::from(v) * 100_000.0).round() as i64)
}

fn rgb(c: Rgba) -> String {
    let v = format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2]);
    if c[3] == 255 {
        return format!("<a:srgbClr val=\"{v}\"/>");
    }
    format!("<a:srgbClr val=\"{v}\"><a:alpha val=\"{}\"/></a:srgbClr>", (f64::from(c[3]) / 255.0 * 100_000.0).round() as i64)
}

/// The relationships of a part while they change.
struct Rels {
    part: String,
    xml: String,
    known: HashMap<String, Rel>,
}

impl Rels {
    fn of(parts: &Parts, part: &str) -> Rels {
        let xml = parts.get(&rels_path(part)).map(|d| String::from_utf8_lossy(d).into_owned()).filter(|s| Xml::parse(s).is_some_and(|x| !x.els.is_empty())).unwrap_or_else(|| format!("{DECL}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>"));
        Rels { part: part.into(), xml, known: rels(parts, part) }
    }

    /// The id of the relationship to `path`, made when there is none.
    fn to(&mut self, kind: &str, path: &str, outside: bool) -> String {
        if let Some((id, _)) = self.known.iter().find(|r| r.1.kind == kind && r.1.path == path && r.1.outside == outside) {
            return id.clone();
        }
        let n = self.known.keys().filter_map(|k| k.strip_prefix("rId")?.parse::<u32>().ok()).max().unwrap_or(0) + 1;
        let id = format!("rId{n}");
        let Some(x) = Xml::parse(&self.xml) else { return id };
        // The strict kind of file has names of its own for these.
        let base = x.els.iter().enumerate().find_map(|(e, _)| x.attr(e, "Type").filter(|t| t.contains("/officeDocument/") && t.contains("elationships/"))).and_then(|t| t.rsplit_once('/').map(|t| t.0.to_string())).unwrap_or(REL.into());
        let target = if outside { path.to_string() } else { relative(&self.part, path) };
        let el = format!("<{} Id=\"{id}\" Type=\"{base}/{kind}\" Target=\"{}\"{}/>", x.name(0).replace("Relationships", "Relationship"), escape_attr(&target), if outside { " TargetMode=\"External\"" } else { "" });
        let xml = if x.is_empty(0) {
            let (a, b) = x.els[0].open;
            format!("{}{}>{el}</{}>{}", &self.xml[..a], x.tag(0).trim_end_matches('>').trim_end_matches('/'), x.name(0), &self.xml[b..])
        } else {
            let at = x.els[0].close.0;
            format!("{}{el}{}", &self.xml[..at], &self.xml[at..])
        };
        self.xml = xml;
        self.known.insert(id.clone(), Rel { kind: kind.into(), path: path.into(), outside });
        id
    }

    /// Changes the relationships `f` says: another part, or none.
    fn each(&mut self, f: &dyn Fn(&str, &Rel) -> Option<Option<String>>) {
        let Some(x) = Xml::parse(&self.xml) else { return };
        let mut ed = Edits::default();
        for e in 1..x.els.len() {
            let Some(id) = x.attr(e, "Id") else { continue };
            let Some(new) = self.known.get(&*id).and_then(|r| f(&id, r)) else { continue };
            let (a, b) = x.range(e);
            match new {
                None => {
                    ed.put(a, b, "");
                    self.known.remove(&*id);
                }
                Some(p) => {
                    ed.put(x.els[e].open.0, x.els[e].open.1, set_attr(x.tag(e), "Target", Some(&relative(&self.part, &p))));
                    if let Some(r) = self.known.get_mut(&*id) {
                        r.path = p;
                    }
                }
            }
        }
        if let Some(s) = ed.apply(&self.xml) {
            self.xml = s;
        }
    }

    fn put(self, parts: &mut Parts) {
        let path = rels_path(&self.part);
        if parts.get(&path).is_none_or(|p| p != self.xml.as_bytes()) && (parts.contains_key(&path) || !self.known.is_empty()) {
            parts.insert(path, self.xml.into_bytes());
        }
    }
}

/// The way from a part to another.
fn relative(from: &str, to: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (from.split('/').collect(), to.split('/').collect());
    let n = a.iter().zip(&b).take_while(|(x, y)| x == y).count().min(a.len() - 1).min(b.len() - 1);
    let mut out = "../".repeat(a.len() - 1 - n);
    out.push_str(&b[n..].join("/"));
    out
}

pub struct Save<'a> {
    parts: Parts,
    base: &'a State,
    now: &'a State,
    pics: &'a Pictures,
    unit: f64,
    /// The slides of the file: their part and its elements.
    slides: Vec<(String, Xml<'a>)>,
    /// Objects written with all they show said outright: slide and object of `now`.
    full: &'a HashSet<(usize, usize)>,
    media: HashMap<String, String>,
}

/// An object while it is written.
struct Obj<'a, 'r> {
    x: &'a Xml<'a>,
    e: usize,
    base: &'a Element,
    now: &'a Element,
    full: bool,
    rels: &'r mut Rels,
}

/// The elements of a body the reader counts as runs, in its order.
fn run_els(x: &Xml, tb: usize) -> Vec<usize> {
    let is = |n: &str| matches!(n, "a:r" | "a:br" | "a:fld" | "mc:AlternateContent") || n.ends_with(":m");
    x.children(tb).filter(|c| x.name(*c) == "a:p").flat_map(|p| x.children(p).filter(|c| is(x.name(*c))).collect::<Vec<_>>()).collect()
}

impl<'a> Save<'a> {
    fn emu(&self, v: f64) -> i64 {
        (v / self.unit).round() as i64
    }

    /// Hundredths of a point.
    fn pt(&self, v: f32) -> i64 {
        (f64::from(v) / self.unit / PT * 100.0).round() as i64
    }

    fn free(&self, stem: &str, ext: &str) -> String {
        let n = (1..).find(|n| !self.parts.keys().any(|k| k.strip_prefix(stem).is_some_and(|r| r.split('.').next() == Some(&n.to_string())))).unwrap_or(1);
        format!("{stem}{n}.{ext}")
    }

    /// The part a picture is in, put there when the file has it not.
    fn picture(&mut self, id: &str) -> Option<String> {
        if let Some(p) = self.media.get(id) {
            return Some(p.clone());
        }
        let pic = self.pics.get(id)?;
        let part = self.parts.iter().find(|(n, d)| n.starts_with("ppt/media/") && **d == pic.bytes).map(|p| p.0.clone());
        let part = part.unwrap_or_else(|| {
            let ext = ext_for_mime(&pic.mime);
            let part = self.free("ppt/media/image", ext);
            self.parts.insert(part.clone(), pic.bytes.clone());
            self.of_type(&part, &pic.mime, Some(ext));
            part
        });
        self.media.insert(id.into(), part.clone());
        Some(part)
    }

    /// Says what a new part is in the list of types.
    fn of_type(&mut self, part: &str, kind: &str, ext: Option<&str>) {
        let Some(s) = self.parts.get("[Content_Types].xml").and_then(|d| String::from_utf8(d.clone()).ok()) else { return };
        let new = {
            let Some(x) = Xml::parse(&s).filter(|x| !x.els.is_empty()) else { return };
            let pre = x.name(0).strip_suffix("Types").unwrap_or_default();
            let has = |v: &str| x.children(0).any(|c| x.local(c) == "Default" && x.attr(c, "Extension").is_some_and(|e| e.eq_ignore_ascii_case(v)));
            let el = match ext {
                Some(e) if has(e) => return,
                // The defaults come before the rest.
                Some(e) => (x.els[0].open.1, format!("<{pre}Default Extension=\"{e}\" ContentType=\"{kind}\"/>")),
                None => (x.els[0].close.0, format!("<{pre}Override PartName=\"/{}\" ContentType=\"{kind}\"/>", escape_attr(part))),
            };
            format!("{}{}{}", &s[..el.0], el.1, &s[el.0..])
        };
        self.parts.insert("[Content_Types].xml".into(), new.into_bytes());
    }

    fn type_of(&self, part: &str) -> Option<String> {
        let s = String::from_utf8_lossy(self.parts.get("[Content_Types].xml")?).into_owned();
        let x = Xml::parse(&s)?;
        let ext = part.rsplit('.').next().unwrap_or_default();
        let get = |name: &str, key: &str, v: &str| x.children(0).find(|c| x.local(*c) == name && x.attr(*c, key).is_some_and(|k| k.trim_start_matches('/').eq_ignore_ascii_case(v))).and_then(|c| x.attr(c, "ContentType")).map(|t| t.into_owned());
        get("Override", "PartName", part).or_else(|| get("Default", "Extension", ext))
    }

    /// A copy of a part with its relationships, and of what it holds alone (a chart, a
    /// diagram).
    fn copied(&mut self, part: &str, deep: u32) -> Option<String> {
        let data = self.parts.get(part)?.clone();
        let (stem, ext) = part.rsplit_once('.')?;
        let new = self.free(stem.trim_end_matches(|c: char| c.is_ascii_digit()), ext);
        self.parts.insert(new.clone(), data);
        if let Some(t) = self.type_of(part) {
            self.of_type(&new, &t, None);
        }
        let mut r = Rels::of(&self.parts, part);
        r.part = new.clone();
        let own = |r: &Rel| !r.outside && deep < 3 && (r.kind.starts_with("chart") || r.kind.starts_with("diagram"));
        let mut to = HashMap::new();
        for q in r.known.values().filter(|r| own(r)).map(|r| r.path.clone()).collect::<HashSet<_>>() {
            if let Some(n) = self.copied(&q, deep + 1) {
                to.insert(q, n);
            }
        }
        r.each(&|_, r| (!r.outside).then(|| Some(to.get(&r.path).unwrap_or(&r.path).clone())));
        r.put(&mut self.parts);
        Some(new)
    }

    // ---------- Colors, lines, places ----------

    fn fill(&mut self, p: &Paint, rels: &mut Rels) -> String {
        let stops = |v: &[(f32, Rgba)]| v.iter().map(|s| format!("<a:gs pos=\"{}\">{}</a:gs>", thousandths(s.0), rgb(s.1))).collect::<String>();
        match p {
            Paint::None => "<a:noFill/>".into(),
            Paint::Solid(c) => format!("<a:solidFill>{}</a:solidFill>", rgb(*c)),
            Paint::Linear(v, a) => format!("<a:gradFill rotWithShape=\"1\"><a:gsLst>{}</a:gsLst><a:lin ang=\"{}\" scaled=\"0\"/></a:gradFill>", stops(v), (f64::from(a.rem_euclid(360.0)) * 60_000.0).round() as i64),
            Paint::Radial(v) => format!("<a:gradFill rotWithShape=\"1\"><a:gsLst>{}</a:gsLst><a:path path=\"circle\"><a:fillToRect l=\"50000\" t=\"50000\" r=\"50000\" b=\"50000\"/></a:path></a:gradFill>", stops(v)),
            Paint::Picture { id, tile, alpha, crop } => self.blip("a:blipFill", id, *tile, *alpha, *crop, rels).unwrap_or_else(|| "<a:noFill/>".into()),
        }
    }

    fn blip(&mut self, name: &str, id: &str, tile: Option<(f32, f32)>, alpha: f32, crop: [f32; 4], rels: &mut Rels) -> Option<String> {
        let part = self.picture(id)?;
        let r = rels.to("image", &part, false);
        let faint = if alpha < 0.999 { format!("<a:alphaModFix amt=\"{}\"/>", thousandths(alpha)) } else { String::new() };
        let cut = if crop == [0.0; 4] { String::new() } else { format!("<a:srcRect l=\"{}\" t=\"{}\" r=\"{}\" b=\"{}\"/>", thousandths(crop[0]), thousandths(crop[1]), thousandths(crop[2]), thousandths(crop[3])) };
        let how = tile.map_or("<a:stretch><a:fillRect/></a:stretch>".to_string(), |t| format!("<a:tile tx=\"0\" ty=\"0\" sx=\"{}\" sy=\"{}\" flip=\"none\" algn=\"tl\"/>", thousandths(t.0), thousandths(t.1)));
        Some(format!("<{name}><a:blip r:embed=\"{r}\">{faint}</a:blip>{cut}{how}</{name}>"))
    }

    fn line(&self, name: &str, raw: &str, base: Option<&Line>, now: Option<&Line>) -> String {
        let Some(l) = now else {
            let mut b = Bit::of(raw, name);
            b.set(&FILLS, &["a:prstDash", "a:custDash", "a:round", "a:bevel", "a:miter", "a:headEnd", "a:tailEnd", "a:extLst"], "<a:noFill/>");
            return b.done();
        };
        let mut b = Bit::of(raw, name);
        let differs = |f: &dyn Fn(&Line) -> bool| base.is_none_or(f);
        if differs(&|b| !near(b.width, l.width)) {
            b.attr("w", Some(&self.emu(f64::from(l.width)).max(0).to_string()));
        }
        if differs(&|b| b.round != l.round) {
            b.attr("cap", Some(if l.round { "rnd" } else { "flat" }));
        }
        if differs(&|b| b.color != l.color) {
            b.set(&FILLS, &["a:prstDash", "a:custDash", "a:round", "a:bevel", "a:miter", "a:headEnd", "a:tailEnd", "a:extLst"], &format!("<a:solidFill>{}</a:solidFill>", rgb(l.color)));
        }
        if differs(&|b| b.dash != l.dash) {
            let ds: String = l.dash.chunks(2).map(|d| format!("<a:ds d=\"{}\" sp=\"{}\"/>", thousandths(d[0]), thousandths(d.get(1).copied().unwrap_or(1.0)))).collect();
            let s = if l.dash.is_empty() { "<a:prstDash val=\"solid\"/>".to_string() } else { format!("<a:custDash>{ds}</a:custDash>") };
            b.set(&["a:prstDash", "a:custDash"], &["a:round", "a:bevel", "a:miter", "a:headEnd", "a:tailEnd", "a:extLst"], &s);
        }
        let tip = |n: &str, t: (Tip, f32, f32)| {
            let k = match t.0 {
                Tip::None => "none",
                Tip::Triangle => "triangle",
                Tip::Stealth => "stealth",
                Tip::Diamond => "diamond",
                Tip::Oval => "oval",
                Tip::Open => "arrow",
            };
            let s = |v: f32| if v < 2.5 { "sm" } else if v > 4.0 { "lg" } else { "med" };
            format!("<{n} type=\"{k}\" w=\"{}\" len=\"{}\"/>", s(t.1), s(t.2))
        };
        if base.map_or(l.head.0 != Tip::None, |b| b.head != l.head) {
            b.set(&["a:headEnd"], &["a:tailEnd", "a:extLst"], &tip("a:headEnd", l.head));
        }
        if base.map_or(l.tail.0 != Tip::None, |b| b.tail != l.tail) {
            b.set(&["a:tailEnd"], &["a:extLst"], &tip("a:tailEnd", l.tail));
        }
        b.done()
    }

    /// An object's box in the units of where it is in the file, its turn and mirroring.
    fn at(&self, e: &Element, group: &Affine) -> ([f64; 4], f64, (bool, bool)) {
        let m = e.more.as_deref();
        let line = DeckSlide::is_line(e);
        let flip = if line { (e.w < 0.0, e.h < 0.0) } else { m.map_or((false, false), |m| m.flip) };
        let r = [e.x.min(e.x + e.w), e.y.min(e.y + e.h), e.w.abs(), e.h.abs()];
        group.unplace(r, m.map_or(0.0, |m| f64::from(m.angle)), flip)
    }

    fn xfrm(&self, name: &str, e: &Element, group: &Affine) -> String {
        let (r, rot, flip) = self.at(e, group);
        let mut tag = format!("<{name}");
        let turn = (rot * 60_000.0).round() as i64 % 21_600_000;
        if turn != 0 {
            tag.push_str(&format!(" rot=\"{turn}\""));
        }
        for (on, n) in [(flip.0, "flipH"), (flip.1, "flipV")] {
            if on {
                tag.push_str(&format!(" {n}=\"1\""));
            }
        }
        format!("{tag}><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></{name}>", r[0].round() as i64, r[1].round() as i64, r[2].round().max(0.0) as i64, r[3].round().max(0.0) as i64)
    }

    // ---------- Text ----------

    /// The properties of a run: `raw` with what differs from `base`; all of them when
    /// there is no `base`.
    fn chars(&self, name: &str, raw: &str, base: Option<&Chars>, now: &Chars) -> String {
        let mut b = Bit::of(raw, name);
        let differs = |f: &dyn Fn(&Chars) -> bool| base.is_none_or(f);
        let linked = now.link && b.child(&["a:hlinkClick"]).is_some();
        if b.child(&["a:hlinkClick", "a:hlinkMouseOver"]).is_some() && (name == "a:endParaRPr" || !now.link) {
            b.set(&["a:hlinkClick", "a:hlinkMouseOver"], &[], "");
        }
        if differs(&|b| !near(b.size, now.size)) {
            b.attr("sz", Some(&self.pt(now.size).clamp(100, 400_000).to_string()));
        }
        let flag = |v: bool| Some(if v { "1" } else { "0" });
        if differs(&|b| b.bold != now.bold) {
            b.attr("b", flag(now.bold));
        }
        if differs(&|b| b.italic != now.italic) {
            b.attr("i", flag(now.italic));
        }
        if differs(&|b| b.underline != now.underline) && !linked {
            b.attr("u", Some(if now.underline { "sng" } else { "none" }));
        }
        if differs(&|b| b.strike != now.strike) {
            b.attr("strike", Some(if now.strike { "sngStrike" } else { "noStrike" }));
        }
        if differs(&|b| b.caps != now.caps) {
            b.attr("cap", Some(["none", "all", "small"][usize::from(now.caps).min(2)]));
        }
        if differs(&|b| !near(b.spacing, now.spacing)) {
            b.attr("spc", Some(&self.pt(now.spacing).to_string()));
        }
        if differs(&|b| (b.raise - now.raise).abs() > 0.001) {
            b.attr("baseline", Some(&thousandths(now.raise)));
        }
        if differs(&|b| b.color != now.color) && !linked {
            b.set(&FILLS, &AFTER_FILL, &if now.color[3] == 0 { "<a:noFill/>".into() } else { format!("<a:solidFill>{}</a:solidFill>", rgb(now.color)) });
        }
        if differs(&|b| b.back != now.back) && (now.back.is_some() || b.child(&["a:highlight"]).is_some()) {
            b.set(&["a:highlight"], &AFTER_FILL[3..], &now.back.map(|c| format!("<a:highlight>{}</a:highlight>", rgb(c))).unwrap_or_default());
        }
        if differs(&|b| b.font != now.font) && !now.font.is_empty() {
            b.set(&["a:latin"], &AFTER_FILL[8..], &format!("<a:latin typeface=\"{}\"/>", escape_attr(&now.font)));
        }
        if b.is_bare() { String::new() } else { b.done() }
    }

    fn para(&self, raw: &str, base: Option<&Para>, now: &Para) -> String {
        let mut b = Bit::of(raw, "a:pPr");
        let differs = |f: &dyn Fn(&Para) -> bool| base.is_none_or(f);
        if differs(&|b| b.level != now.level) {
            b.attr("lvl", Some(now.level.to_string().as_str()).filter(|l| *l != "0"));
        }
        if differs(&|b| b.align != now.align) {
            b.attr("algn", Some(["l", "ctr", "r", "just"][usize::from(now.align).min(3)]));
        }
        let mut length = |name: &str, f: &dyn Fn(&Para) -> f32| {
            if differs(&|b| !near(f(b), f(now))) {
                b.attr(name, Some(&self.emu(f64::from(f(now))).to_string()));
            }
        };
        length("marL", &|p| p.left);
        length("marR", &|p| p.right);
        length("indent", &|p| p.first);
        let rest: Vec<&str> = BULLETS.iter().copied().chain(["a:tabLst", "a:defRPr", "a:extLst"]).collect();
        let order = ["a:lnSpc", "a:spcBef", "a:spcAft"];
        let get = |p: &Para, i: usize| [p.line, p.before, p.after][i];
        for i in 0..3 {
            if differs(&|b| !space_near(get(b, i), get(now, i))) {
                let v = match get(now, i) {
                    Space::Times(v) => format!("<a:spcPct val=\"{}\"/>", thousandths(v)),
                    Space::Exact(v) => format!("<a:spcPts val=\"{}\"/>", self.pt(v)),
                };
                let after: Vec<&str> = order[i + 1..].iter().copied().chain(rest.iter().copied()).collect();
                b.set(&[order[i]], &after, &format!("<{0}>{v}</{0}>", order[i]));
            }
        }
        if differs(&|b| b.bullet != now.bullet) {
            let s = match &now.bullet {
                None => "<a:buNone/>".to_string(),
                Some(m) => {
                    let color = m.color.map_or("<a:buClrTx/>".to_string(), |c| format!("<a:buClr>{}</a:buClr>", rgb(c)));
                    let size = if m.size < 0.0 { format!("<a:buSzPts val=\"{}\"/>", self.pt(-m.size)) } else if (m.size - 1.0).abs() < 0.001 || m.size == 0.0 { "<a:buSzTx/>".into() } else { format!("<a:buSzPct val=\"{}\"/>", thousandths(m.size)) };
                    let mark = match &m.mark {
                        Mark::Text(s) => format!("<a:buFont typeface=\"Arial\"/><a:buChar char=\"{}\"/>", escape_attr(s)),
                        Mark::Count(k, n) => format!("<a:buFontTx/><a:buAutoNum type=\"{}\"{}/>", if k.is_empty() { "arabicPeriod" } else { k }, if *n > 1 { format!(" startAt=\"{n}\"") } else { String::new() }),
                        // A picture stays the one the file has.
                        Mark::Picture(_) => b.child(&["a:buBlip"]).map_or("<a:buFont typeface=\"Arial\"/><a:buChar char=\"\u{2022}\"/>".into(), String::from),
                    };
                    format!("{color}{size}{mark}")
                }
            };
            b.set(&BULLETS, &["a:tabLst", "a:defRPr", "a:extLst"], &s);
        }
        if b.is_bare() { String::new() } else { b.done() }
    }

    /// Text with its line breaks, each piece with the same properties.
    fn pieces(text: &str, look: &str) -> String {
        let mut out = String::new();
        for (i, s) in text.split(BREAK).enumerate() {
            if i > 0 {
                out.push_str(&if look.is_empty() { "<a:br/>".to_string() } else { format!("<a:br>{look}</a:br>") });
            }
            if !s.is_empty() {
                let s: String = s.chars().filter(|c| *c == '\t' || !c.is_control()).collect();
                out.push_str(&format!("<a:r>{look}<a:t>{}</a:t></a:r>", escape(&s)));
            }
        }
        out
    }

    /// One paragraph. `from`: the body of the file it may come from.
    fn paragraph(&self, from: Option<(&Xml, usize)>, base: Option<&Body>, now: &Para, full: bool) -> String {
        let was = base.and_then(|b| b.paras.iter().find(|p| p.src == now.src));
        let src = from.and_then(|(x, tb)| Some((x, x.children(tb).filter(|c| x.name(*c) == "a:p").nth(now.src)?)));
        if let (Some((x, e)), true) = (src, !full && was == Some(now)) {
            return x.whole(e).to_string();
        }
        let raw = |e: usize, n: &str| src.and_then(|(x, _)| x.child(e, n).map(|c| x.whole(c))).unwrap_or_default();
        let mut out = src.map_or("<a:p>".to_string(), |(x, e)| x.tag(e).replace("/>", ">"));
        out.push_str(&self.para(src.map_or("", |s| raw(s.1, "a:pPr")), was.filter(|_| !full), now));
        let els = from.map(|(x, tb)| run_els(x, tb)).unwrap_or_default();
        let runs: HashMap<usize, &Run> = base.into_iter().flat_map(|b| &b.paras).flat_map(|p| &p.runs).map(|r| (r.src, r)).collect();
        let end = src.map_or("", |s| raw(s.1, "a:endParaRPr"));
        // What something typed where nothing was is made like.
        let first = was.and_then(|w| w.runs.first()).and_then(|r| Some((raw(*els.get(r.src)?, "a:rPr"), &r.look)));
        let plain = if end.is_empty() { first.or(was.map(|w| ("", &w.end))) } else { was.map(|w| (end, &w.end)) };
        for r in &now.runs {
            let old = runs.get(&r.src).copied();
            let e = els.get(r.src).copied().filter(|_| old.is_some());
            if let (Some((x, _)), Some(e), Some(o)) = (from, e, old) {
                if o.text == r.text && (!full && o.look == r.look || x.name(e) == "mc:AlternateContent" || x.name(e).ends_with(":m")) {
                    out.push_str(x.whole(e));
                    continue;
                }
                if r.field && o.text == r.text {
                    let look = self.chars("a:rPr", raw(e, "a:rPr"), Some(&o.look).filter(|_| !full), &r.look);
                    let mut b = Bit::of(x.whole(e), x.name(e));
                    b.set(&["a:rPr"], &["a:pPr", "a:t"], &look);
                    out.push_str(&b.done());
                    continue;
                }
            }
            let (kept, look) = match (e, old) {
                (Some(e), Some(o)) => (raw(e, "a:rPr"), Some(&o.look)),
                _ => plain.map_or(("", None), |p| (p.0, Some(p.1))),
            };
            out.push_str(&Self::pieces(&r.text, &self.chars("a:rPr", kept, look.filter(|_| !full), &r.look)));
        }
        if now.runs.iter().all(|r| r.text.is_empty()) {
            let (kept, look) = plain.map_or(("", None), |p| (p.0, Some(p.1)));
            out.push_str(&self.chars("a:endParaRPr", kept, look.filter(|_| !full), &now.end));
        } else {
            out.push_str(end);
        }
        out.push_str("</a:p>");
        out
    }

    fn body_props(&self, raw: &str, base: Option<&Body>, now: &Body) -> String {
        let mut b = Bit::of(raw, "a:bodyPr");
        let differs = |f: &dyn Fn(&Body) -> bool| base.is_none_or(f);
        if differs(&|b| b.turn != now.turn) {
            b.attr("vert", Some(match now.turn { 1 => "vert", 3 => "vert270", _ => "horz" }));
        }
        if differs(&|b| b.wrap != now.wrap) {
            b.attr("wrap", Some(if now.wrap { "square" } else { "none" }));
        }
        for (i, n) in ["lIns", "tIns", "rIns", "bIns"].iter().enumerate() {
            if differs(&|b| !near(b.inset[i], now.inset[i])) {
                b.attr(n, Some(&self.emu(f64::from(now.inset[i])).to_string()));
            }
        }
        if differs(&|b| b.columns != now.columns) {
            b.attr("numCol", Some(&now.columns.max(1).to_string()));
        }
        if differs(&|b| !near(b.gap, now.gap)) {
            b.attr("spcCol", Some(&self.emu(f64::from(now.gap)).to_string()));
        }
        if differs(&|b| b.valign != now.valign) {
            b.attr("anchor", Some(["t", "ctr", "b"][usize::from(now.valign).min(2)]));
        }
        if differs(&|b| (b.fit, b.scale, b.closer) != (now.fit, now.scale, now.closer)) {
            let s = match now.fit {
                Fit::None => "<a:noAutofit/>".to_string(),
                Fit::Grow => "<a:spAutoFit/>".into(),
                Fit::Shrink => {
                    let mut f = Bit::of("", "a:normAutofit");
                    if now.scale > 0.0 && now.scale < 0.9995 {
                        f.attr("fontScale", Some(&thousandths(now.scale)));
                    }
                    if now.closer > 0.0 {
                        f.attr("lnSpcReduction", Some(&thousandths(now.closer)));
                    }
                    f.done()
                }
            };
            b.set(&["a:noAutofit", "a:normAutofit", "a:spAutoFit"], &["a:scene3d", "a:sp3d", "a:flatTx", "a:extLst"], &s);
        }
        b.done()
    }

    /// The changes from `base` to `now` in the body `tb`.
    fn body(&self, x: &Xml, tb: usize, base: &Body, now: &Body, full: bool, ed: &mut Edits) {
        let props = |b: &Body| Body { paras: Vec::new(), ..b.clone() };
        let pr = x.child(tb, "a:bodyPr");
        if full || props(base) != props(now) {
            let s = self.body_props(pr.map_or("", |p| x.whole(p)), Some(base).filter(|_| !full), now);
            match pr {
                Some(p) => ed.put(x.range(p).0, x.range(p).1, s),
                None => ed.insert(x.inner(tb).0, s),
            }
        }
        if !full && base.paras == now.paras {
            return;
        }
        let ps: Vec<usize> = x.children(tb).filter(|c| x.name(*c) == "a:p").collect();
        let new = |p: &Para| self.paragraph(Some((x, tb)), Some(base), p, full);
        if ps.len() == now.paras.len() && now.paras.iter().enumerate().all(|(i, p)| p.src == i) {
            for (e, p) in ps.iter().zip(&now.paras) {
                let (a, b) = x.range(*e);
                let s = new(p);
                if s != x.text((a, b)) {
                    ed.put(a, b, s);
                }
            }
            return;
        }
        let all: String = now.paras.iter().map(new).collect();
        match (ps.first(), ps.last()) {
            (Some(a), Some(b)) => ed.put(x.range(*a).0, x.range(*b).1, all),
            _ => ed.insert(x.inner(tb).1, all),
        }
    }

    /// A body written whole. `base`: what it inherits, when it fills a place of the layout.
    fn new_body(&self, name: &str, base: Option<&Body>, now: &Body) -> String {
        let pr = self.body_props("", base, now);
        let ps: String = now.paras.iter().map(|p| self.paragraph(None, base, p, false)).collect();
        format!("<{name}>{pr}<a:lstStyle/>{ps}</{name}>")
    }

    // ---------- Tables ----------

    /// The widths a table's columns have on the page.
    pub fn widths(e: &Element, t: &Table) -> Vec<f32> {
        let sum: f32 = t.cols.iter().map(|c| c.0).sum();
        let k = if sum > 0.0 { e.w as f32 / sum } else { 1.0 };
        t.cols.iter().map(|c| c.0 * k).collect()
    }

    fn cell(&mut self, x: &Xml, tc: usize, base: &Cell, now: &Cell, merged: (bool, bool), full: bool, rels: &mut Rels, ed: &mut Edits) {
        if (base.cols, base.rows, base.covered) != (now.cols, now.rows, now.covered) {
            let mut tag = x.tag(tc).to_string();
            let n = |v: usize| (v > 1).then(|| v.to_string());
            for (a, v) in [("gridSpan", n(now.cols)), ("rowSpan", n(now.rows)), ("hMerge", merged.0.then(|| "1".into())), ("vMerge", merged.1.then(|| "1".into()))] {
                tag = set_attr(&tag, a, v.as_deref());
            }
            ed.put(x.els[tc].open.0, x.els[tc].open.1, tag);
        }
        match x.child(tc, "a:txBody") {
            Some(tb) => {
                // What a cell says of its box stands on the cell.
                let (mut a, mut b) = (base.body.clone(), now.body.clone());
                (a.inset, a.valign, a.turn) = (b.inset, b.valign, b.turn);
                b.fit = a.fit;
                (b.scale, b.closer) = (a.scale, a.closer);
                if full {
                    let ps: Vec<usize> = x.children(tb).filter(|c| x.name(*c) == "a:p").collect();
                    let all: String = b.paras.iter().map(|p| self.paragraph(Some((x, tb)), Some(&a), p, true)).collect();
                    if let (Some(p), Some(q)) = (ps.first(), ps.last()) {
                        ed.put(x.range(*p).0, x.range(*q).1, all);
                    }
                } else {
                    self.body(x, tb, &a, &b, false, ed);
                }
            }
            None if !now.body.text().is_empty() => ed.insert(x.inner(tc).0, self.new_body("a:txBody", None, &Body { paras: now.body.paras.clone(), ..Body::default() })),
            None => {}
        }
        let pr = x.child(tc, "a:tcPr");
        let s = self.cell_props(pr.map_or("", |p| x.whole(p)), Some(base).filter(|_| !full), now, rels);
        match pr {
            Some(p) if s != x.whole(p) => ed.put(x.range(p).0, x.range(p).1, if s.is_empty() { "<a:tcPr/>".into() } else { s }),
            None if !s.is_empty() => ed.insert(x.inner(tc).1, s),
            _ => {}
        }
    }

    fn cell_props(&mut self, raw: &str, base: Option<&Cell>, now: &Cell, rels: &mut Rels) -> String {
        let mut b = Bit::of(raw, "a:tcPr");
        for (i, n) in ["marL", "marT", "marR", "marB"].iter().enumerate() {
            if base.is_none_or(|b| !near(b.body.inset[i], now.body.inset[i])) {
                b.attr(n, Some(&self.emu(f64::from(now.body.inset[i])).to_string()));
            }
        }
        if base.is_none_or(|b| b.body.valign != now.body.valign) {
            b.attr("anchor", Some(["t", "ctr", "b"][usize::from(now.body.valign).min(2)]));
        }
        if base.is_none_or(|b| b.body.turn != now.body.turn) {
            b.attr("vert", Some(match now.body.turn { 1 => "vert", 3 => "vert270", _ => "horz" }));
        }
        const SIDES: [&str; 4] = ["a:lnL", "a:lnR", "a:lnT", "a:lnB"];
        let rest = [&["a:lnTlToBr", "a:lnBlToTr", "a:cell3D"][..], &FILLS, &["a:headers", "a:extLst"]].concat();
        for (i, n) in SIDES.iter().enumerate() {
            let (was, l) = (base.map(|b| b.edges[i].as_ref()), now.edges[i].as_ref());
            if was != Some(l) {
                let raw = b.child(&[*n]).unwrap_or_default().to_string();
                let s = self.line(n, &raw, was.flatten(), l);
                let after: Vec<&str> = SIDES[i + 1..].iter().copied().chain(rest.iter().copied()).collect();
                b.set(&[*n], &after, &s);
            }
        }
        if base.is_none_or(|b| b.fill != now.fill) {
            let s = self.fill(&now.fill, rels);
            b.set(&FILLS, &["a:headers", "a:extLst"], &s);
        }
        if b.changed() || !raw.is_empty() { b.done() } else { String::new() }
    }

    /// Which way each cell lies under another: across, down.
    fn merged(t: &Table, r: usize, c: usize) -> (bool, bool) {
        if !t.cells[r][c].covered {
            return (false, false);
        }
        for (i, row) in t.cells.iter().enumerate().take(r + 1) {
            for (j, q) in row.iter().enumerate().take(c + 1) {
                if !q.covered && i + q.rows.max(1) > r && j + q.cols.max(1) > c {
                    return (j < c, i < r);
                }
            }
        }
        (true, false)
    }

    fn table(&mut self, o: &mut Obj, tbl: usize, ed: &mut Edits) {
        let x = o.x;
        let (Some(was), Some(t)) = (o.base.more.as_ref().and_then(|m| m.table.as_ref()), o.now.more.as_ref().and_then(|m| m.table.as_ref())) else { return };
        let (w0, w1) = (Self::widths(o.base, was), Self::widths(o.now, t));
        let same = |a: &[(f32, usize)], b: &[(f32, usize)]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.1 == b.1);
        let cells = was.cells.len() == t.cells.len() && was.cells.iter().zip(&t.cells).all(|(a, b)| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.src == b.src));
        let width = |v: f32| self.emu(f64::from(v)).to_string();
        let Some(grid) = x.child(tbl, "a:tblGrid") else { return };
        if same(&was.cols, &t.cols) && same(&was.rows, &t.rows) && cells {
            for (i, c) in t.cols.iter().enumerate().filter(|c| c.1 .1 != NEW) {
                if !near(w0[i], w1[i]) {
                    ed.put(x.els[c.1].open.0, x.els[c.1].open.1, set_attr(x.tag(c.1), "w", Some(&width(w1[i]))));
                }
            }
            for (r, row) in t.rows.iter().enumerate() {
                if !near(row.0, was.rows[r].0) {
                    let h = self.emu(f64::from(row.0)).to_string();
                    ed.put(x.els[row.1].open.0, x.els[row.1].open.1, set_attr(x.tag(row.1), "h", Some(&h)));
                }
                for c in 0..t.cells[r].len() {
                    let (a, b) = (&was.cells[r][c], &t.cells[r][c]);
                    if b.src != NEW && (o.full || a != b) {
                        let m = Self::merged(t, r, c);
                        self.cell(x, b.src, a, b, m, o.full, o.rels, ed);
                    }
                }
            }
            return;
        }
        // Rows or columns came or went: the grid and the rows are laid anew, from the
        // cells there are.
        // What a cell has from the style is what it has at its new place.
        let (l0, l1) = (was.looks(), t.looks());
        let find = |src: usize, r: usize, c: usize| {
            let (i, j) = was.cells.iter().enumerate().find_map(|(i, row)| Some((i, row.iter().position(|c| c.src == src && src != NEW)?)))?;
            let mut w = was.cells[i][j].clone();
            if let (Some(a), Some(b)) = (l0.get(i).and_then(|l| l.get(j)), l1.get(r).and_then(|l| l.get(c))) {
                w.restyled(a, b);
            }
            Some(w)
        };
        let cols: String = t.cols.iter().enumerate().map(|(i, c)| {
            let near_enough = c.1 != NEW && was.cols.iter().position(|w| w.1 == c.1).is_some_and(|k| near(w0[k], w1[i]));
            if c.1 == NEW { format!("<a:gridCol w=\"{}\"/>", width(w1[i])) } else if near_enough { x.whole(c.1).to_string() } else { x.whole(c.1).replacen(x.tag(c.1), &set_attr(x.tag(c.1), "w", Some(&width(w1[i]))), 1) }
        }).collect();
        let (a, b) = x.inner(grid);
        ed.put(a, b, cols);
        let mut rows = String::new();
        for (r, row) in t.rows.iter().enumerate() {
            let h = self.emu(f64::from(row.0)).to_string();
            rows.push_str(&if row.1 == NEW { format!("<a:tr h=\"{h}\">") } else { set_attr(x.tag(row.1), "h", Some(&h)).replace("/>", ">") });
            for (c, q) in t.cells[r].iter().enumerate() {
                let m = Self::merged(t, r, c);
                let src = if q.src == NEW { q.like } else { q.src };
                match find(src, r, c) {
                    Some(w) => {
                        let mut e = Edits::default();
                        self.cell(x, src, &w, q, m, o.full, o.rels, &mut e);
                        let (a, b) = x.range(src);
                        rows.push_str(&e.outermost().apply_in(x.src, a, b).unwrap_or_else(|| x.whole(src).into()));
                    }
                    None => rows.push_str(&self.new_cell(q, m, o.rels)),
                }
            }
            if row.1 != NEW {
                rows.extend(x.children(row.1).filter(|c| x.name(*c) != "a:tc").map(|c| x.whole(c)));
            }
            rows.push_str("</a:tr>");
        }
        let old: Vec<usize> = x.children(tbl).filter(|c| x.name(*c) == "a:tr").collect();
        match (old.first(), old.last()) {
            (Some(p), Some(q)) => ed.put(x.range(*p).0, x.range(*q).1, rows),
            _ => ed.insert(x.inner(tbl).1, rows),
        }
    }

    fn new_cell(&mut self, q: &Cell, merged: (bool, bool), rels: &mut Rels) -> String {
        let mut tag = "<a:tc>".to_string();
        let n = |v: usize| (v > 1).then(|| v.to_string());
        for (a, v) in [("gridSpan", n(q.cols)), ("rowSpan", n(q.rows)), ("hMerge", merged.0.then(|| "1".into())), ("vMerge", merged.1.then(|| "1".into()))] {
            tag = set_attr(&tag, a, v.as_deref());
        }
        let body: String = q.body.paras.iter().map(|p| self.paragraph(None, None, p, false)).collect();
        format!("{tag}<a:txBody><a:bodyPr/><a:lstStyle/>{body}</a:txBody>{}</a:tc>", self.cell_props("", None, q, rels))
    }

    // ---------- Objects ----------

    fn geometry(&self, m: &More, w: f64, h: f64) -> String {
        let (fw, fh) = (w / self.unit, h / self.unit);
        let shape = match &m.geo {
            Geo::Rect => return "<a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>".into(),
            Geo::Preset(n, a) => {
                let list: String = a.iter().map(|a| format!("<a:gd name=\"{}\" fmla=\"val {}\"/>", escape_attr(&a.0), a.1.round() as i64)).collect();
                return format!("<a:prstGeom prst=\"{}\"><a:avLst>{list}</a:avLst></a:prstGeom>", escape_attr(n));
            }
            Geo::Paths(s, w0, h0) => stretched(s, (*w0, *h0), (w as f32, h as f32)),
            Geo::Enhanced(e) => geometry::enhanced(e, fw, fh, 1.0 / self.unit),
        };
        let p = |x: f32, y: f32| format!("<a:pt x=\"{}\" y=\"{}\"/>", self.emu(f64::from(x)), self.emu(f64::from(y)));
        let paths: String = shape.paths.iter().map(|o| {
            let shade = match o.shade {
                Shade::None => " fill=\"none\"",
                Shade::Lighter(k) if k > 0.3 => " fill=\"lighten\"",
                Shade::Lighter(_) => " fill=\"lightenLess\"",
                Shade::Darker(k) if k > 0.3 => " fill=\"darken\"",
                Shade::Darker(_) => " fill=\"darkenLess\"",
                Shade::Normal => "",
            };
            let cmds: String = o.cmds.iter().map(|c| match *c {
                Cmd::M(x, y) => format!("<a:moveTo>{}</a:moveTo>", p(x, y)),
                Cmd::L(x, y) => format!("<a:lnTo>{}</a:lnTo>", p(x, y)),
                Cmd::C(a, b, c, d, x, y) => format!("<a:cubicBezTo>{}{}{}</a:cubicBezTo>", p(a, b), p(c, d), p(x, y)),
                Cmd::Z => "<a:close/>".into(),
            }).collect();
            format!("<a:path w=\"{}\" h=\"{}\"{shade}{}>{cmds}</a:path>", self.emu(w), self.emu(h), if o.stroke { "" } else { " stroke=\"0\"" })
        }).collect();
        let text = shape.text.map(|t| {
            let v = t.map(|v| self.emu(f64::from(v)));
            format!("<a:rect l=\"{}\" t=\"{}\" r=\"{}\" b=\"{}\"/>", v[0], v[1], v[2], v[3])
        }).unwrap_or_default();
        format!("<a:custGeom><a:avLst/><a:gdLst/><a:ahLst/><a:cxnLst/>{text}<a:pathLst>{paths}</a:pathLst></a:custGeom>")
    }

    /// The changes of one object of the file. `flat`: it leaves the groups it is in.
    fn object(&mut self, o: &mut Obj, flat: bool, ed: &mut Edits) {
        let (x, e) = (o.x, o.e);
        let (Some(was), Some(m)) = (o.base.more.clone(), o.now.more.clone()) else { return };
        let page = Affine([self.unit, 0.0, 0.0, self.unit, 0.0, 0.0]);
        let own = was.group.map_or(page.clone(), Affine);
        let group = if flat { page } else { own.clone() };
        let (p, q) = (o.base, o.now);
        let apart = |a: f64, b: f64| (a - b).abs() > 0.02;
        let moved = apart(p.x, q.x) || apart(p.y, q.y) || apart(p.w, q.w) || apart(p.h, q.h) || !near(was.angle, m.angle) || (was.flip != m.flip && !DeckSlide::is_line(q));
        if p.alt != q.alt {
            if let Some(c) = x.inside(e).find(|c| x.local(*c) == "cNvPr") {
                ed.put(x.els[c].open.0, x.els[c].open.1, set_attr(x.tag(c), "descr", Some(&q.alt)));
            }
        }
        if x.name(e) == "mc:AlternateContent" {
            // Both its shapes go along.
            if moved || (flat && group != own) {
                let (a, b) = (self.at(p, &own).0, self.at(q, &group).0);
                let k = [2, 3].map(|i| if a[i] > 0.0 { b[i] / a[i] } else { 1.0 });
                for s in x.children(e).flat_map(|c| x.children(c).collect::<Vec<_>>()) {
                    let f = x.inside(s).find(|c| matches!(x.name(*c), "a:xfrm" | "p:xfrm"));
                    let Some((f, (r, ..))) = f.and_then(|f| Some((f, pptx::place(x, f)?))) else { continue };
                    let new = [b[0] + (r[0] - a[0]) * k[0], b[1] + (r[1] - a[1]) * k[1], r[2] * k[0], r[3] * k[1]].map(|v| (v.round() as i64).to_string());
                    for (c, names) in [("a:off", ["x", "y"]), ("a:ext", ["cx", "cy"])] {
                        let Some(c) = x.child(f, c) else { continue };
                        let i = if names[0] == "x" { 0 } else { 2 };
                        ed.put(x.els[c].open.0, x.els[c].open.1, set_attr(&set_attr(x.tag(c), names[0], Some(&new[i])), names[1], Some(&new[i + 1])));
                    }
                }
            }
            return;
        }
        let place = o.full || moved || (was.follows && !m.follows) || (flat && (group != own || was.follows));
        if x.name(e) == "p:graphicFrame" {
            if place {
                let s = self.xfrm("p:xfrm", q, &group);
                match (x.child(e, "p:xfrm"), x.child(e, "a:graphic")) {
                    (Some(f), _) => ed.put(x.range(f).0, x.range(f).1, s),
                    (None, Some(g)) => ed.insert(x.range(g).0, s),
                    _ => {}
                }
            }
            if let Some(t) = down(x, e, &["a:graphic", "a:graphicData", "a:tbl"]) {
                self.table(o, t, ed);
            }
            return;
        }
        if let Some(pr) = x.children(e).find(|c| matches!(x.name(*c), "p:spPr" | "dsp:spPr")) {
            let mut b = Bit::of(x.whole(pr), x.name(pr));
            const GEO: [&str; 2] = ["a:custGeom", "a:prstGeom"];
            if place {
                let s = self.xfrm("a:xfrm", q, &group);
                b.set(&["a:xfrm"], &[&GEO[..], &FILLS, &["a:ln"], &EFFECTS].concat(), &s);
            }
            if was.geo != m.geo {
                let s = self.geometry(&m, q.w.abs(), q.h.abs());
                b.set(&GEO, &[&FILLS[..], &["a:ln"], &EFFECTS].concat(), &s);
            }
            if x.name(e) != "p:pic" && (was.fill != m.fill || (o.full && !DeckSlide::is_line(q))) {
                let s = self.fill(&m.fill, o.rels);
                b.set(&FILLS, &[&["a:ln"][..], &EFFECTS].concat(), &s);
            }
            if was.line != m.line || (o.full && (m.line.is_some() || b.child(&["a:ln"]).is_some())) {
                let raw = b.child(&["a:ln"]).unwrap_or_default().to_string();
                let s = self.line("a:ln", &raw, was.line.as_ref().filter(|_| !o.full), m.line.as_ref());
                b.set(&["a:ln"], &EFFECTS, &s);
            }
            if b.changed() {
                ed.put(x.range(pr).0, x.range(pr).1, b.done());
            }
        }
        if x.name(e) == "p:pic" {
            if p.src != q.src || was.crop != m.crop || was.alpha != m.alpha {
                let f = q.src.strip_prefix("media:").and_then(|id| self.blip("p:blipFill", id, None, m.alpha, m.crop, o.rels));
                if let (Some(f), Some(c)) = (f, x.child(e, "p:blipFill")) {
                    ed.put(x.range(c).0, x.range(c).1, f);
                }
            }
            return;
        }
        match (x.children(e).find(|c| x.local(*c) == "txBody"), &was.body, &m.body) {
            (Some(tb), Some(a), Some(b)) => self.body(x, tb, a, b, o.full, ed),
            (None, _, Some(b)) if x.name(e) == "p:sp" => {
                // After the shape's properties and its style.
                let at = x.children(e).filter(|c| matches!(x.name(*c), "p:spPr" | "p:style")).last().map(|c| x.range(c).1);
                if let Some(at) = at {
                    ed.insert(at, self.new_body("p:txBody", None, b));
                }
            }
            _ => {}
        }
    }

    /// An object that is not in the file, written whole.
    fn made(&mut self, e: &Element, id: u32, holders: &[Element], rels: &mut Rels) -> String {
        let Some(m) = e.more.clone() else { return String::new() };
        let page = Affine([self.unit, 0.0, 0.0, self.unit, 0.0, 0.0]);
        let descr = if e.alt.is_empty() { String::new() } else { format!(" descr=\"{}\"", escape_attr(&e.alt)) };
        let head = |name: &str| format!("<p:cNvPr id=\"{id}\" name=\"{name} {id}\"{descr}/>");
        let line = |s: &Self| s.line("a:ln", "", None, m.line.as_ref());
        if let Some(t) = &m.table {
            let w = Self::widths(e, t);
            let cols: String = w.iter().map(|w| format!("<a:gridCol w=\"{}\"/>", self.emu(f64::from(*w)))).collect();
            let mut rows = String::new();
            for (r, row) in t.rows.iter().enumerate() {
                rows.push_str(&format!("<a:tr h=\"{}\">", self.emu(f64::from(row.0))));
                for (c, q) in t.cells[r].iter().enumerate() {
                    rows.push_str(&self.new_cell(q, Self::merged(t, r, c), rels));
                }
                rows.push_str("</a:tr>");
            }
            return format!("<p:graphicFrame><p:nvGraphicFramePr>{}<p:cNvGraphicFramePr><a:graphicFrameLocks noGrp=\"1\"/></p:cNvGraphicFramePr><p:nvPr/></p:nvGraphicFramePr>{}<a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/table\"><a:tbl><a:tblPr{}/><a:tblGrid>{cols}</a:tblGrid>{rows}</a:tbl></a:graphicData></a:graphic></p:graphicFrame>", head("Table"), self.xfrm("p:xfrm", e, &page), if e.header { " firstRow=\"1\"" } else { "" });
        }
        let xfrm = self.xfrm("a:xfrm", e, &page);
        let geo = self.geometry(&m, e.w.abs(), e.h.abs());
        if e.kind == "image" {
            let Some(blip) = e.src.strip_prefix("media:").and_then(|i| self.blip("p:blipFill", i, None, m.alpha, m.crop, rels)) else { return String::new() };
            return format!("<p:pic><p:nvPicPr>{}<p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>{blip}<p:spPr>{xfrm}{geo}{}</p:spPr></p:pic>", head("Picture"), if m.line.is_some() { line(self) } else { String::new() });
        }
        if DeckSlide::is_line(e) {
            return format!("<p:cxnSp><p:nvCxnSpPr>{}<p:cNvCxnSpPr/><p:nvPr/></p:nvCxnSpPr><p:spPr>{xfrm}{geo}{}</p:spPr></p:cxnSp>", head("Line"), line(self));
        }
        if let Some((kind, idx)) = &m.holder {
            // A place of the layout: it says only what is its own.
            let base = holders.iter().find(|h| h.more.as_ref().is_some_and(|h| h.holder == m.holder));
            let was = base.and_then(|b| b.more.as_deref());
            let mut attrs = String::new();
            if kind != "obj" {
                attrs.push_str(&format!(" type=\"{}\"", escape_attr(kind)));
            }
            if idx != "0" {
                attrs.push_str(&format!(" idx=\"{}\"", escape_attr(idx)));
            }
            let apart = base.is_none_or(|b| (b.x - e.x).abs() + (b.y - e.y).abs() + (b.w - e.w).abs() + (b.h - e.h).abs() > 0.05);
            let mut pr = if apart || !m.follows { xfrm } else { String::new() };
            if was.is_none_or(|w| w.fill != m.fill) {
                pr.push_str(&self.fill(&m.fill, rels));
            }
            if was.is_none_or(|w| w.line != m.line) {
                pr.push_str(&line(self));
            }
            let empty = Body::default();
            let b = m.body.as_ref().unwrap_or(&empty);
            return format!("<p:sp><p:nvSpPr>{}<p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph{attrs}/></p:nvPr></p:nvSpPr><p:spPr>{pr}</p:spPr>{}</p:sp>", head("Placeholder"), self.new_body("p:txBody", was.and_then(|w| w.body.as_ref()), b));
        }
        let fill = self.fill(&m.fill, rels);
        let shadow = m.shadow.as_ref().map(|s| {
            let (d, a) = (f64::from(s.dx.hypot(s.dy)), f64::from(s.dy.atan2(s.dx)).to_degrees().rem_euclid(360.0));
            format!("<a:effectLst><a:outerShdw blurRad=\"{}\" dist=\"{}\" dir=\"{}\" algn=\"ctr\" rotWithShape=\"0\">{}</a:outerShdw></a:effectLst>", self.emu(f64::from(s.blur)), self.emu(d), (a * 60_000.0).round() as i64, rgb(s.color))
        }).unwrap_or_default();
        let text = m.body.as_ref().map(|b| self.new_body("p:txBody", None, b)).unwrap_or_else(|| "<p:txBody><a:bodyPr/><a:lstStyle/><a:p/></p:txBody>".into());
        format!("<p:sp><p:nvSpPr>{}<p:cNvSpPr{}/><p:nvPr/></p:nvSpPr><p:spPr>{xfrm}{geo}{fill}{}{shadow}</p:spPr>{text}</p:sp>", head(if e.kind == "text" { "Text" } else { "Shape" }), if e.kind == "text" { " txBox=\"1\"" } else { "" }, line(self))
    }

    /// An object of the file once more, or on another slide.
    fn copy(&mut self, e: &Element, full: bool, rels: &mut Rels, next: &mut u32) -> Option<String> {
        let m = e.more.as_deref()?;
        let base = self.base;
        let was = base.slides.get(m.slide)?.elements.iter().find(|b| b.more.as_ref().is_some_and(|b| b.src == m.src))?;
        let (path, src) = self.slides.get(m.slide).map(|s| (s.0.clone(), s.1.src))?;
        let x = Xml::parse(src)?;
        let mut ed = Edits::default();
        self.object(&mut Obj { x: &x, e: m.src, base: was, now: e, full, rels: &mut *rels }, true, &mut ed);
        let (a, b) = x.range(m.src);
        let text = ed.outermost().apply_in(src, a, b)?;
        let x = Xml::parse(&text)?;
        let mut ed = Edits::default();
        let from = if path == rels.part { HashMap::new() } else { super::rels(&self.parts, &path) };
        for c in 0..x.els.len() {
            let mut tag = x.tag(c).to_string();
            if x.local(c) == "cNvPr" {
                *next += 1;
                tag = set_attr(&tag, "id", Some(&next.to_string()));
            }
            for (k, v, _) in attrs(x.tag(c)).filter(|a| a.0.starts_with("r:")) {
                if let Some(r) = from.get(v) {
                    let id = rels.to(&r.kind, &r.path, r.outside);
                    tag = set_attr(&tag, k, Some(&id));
                }
            }
            if tag != x.tag(c) {
                ed.put(x.els[c].open.0, x.els[c].open.1, tag);
            }
        }
        ed.apply(&text)
    }

    // ---------- Slides ----------

    /// The XML of slide `i` of the deck, which comes from slide `n` of the file.
    fn slide(&mut self, i: usize, n: usize, rels: &mut Rels) -> Option<String> {
        let (base, now) = (self.base, self.now);
        let src = self.slides.get(n)?.1.src;
        let x = Xml::parse(src)?;
        let (was, s) = (base.slides.get(n)?, now.slides.get(i)?);
        let more = s.more.as_deref()?;
        let tree = down(&x, 0, &["p:cSld", "p:spTree"])?;
        let by: HashMap<usize, &Element> = was.elements.iter().filter_map(|e| Some((e.more.as_ref()?.src, e))).collect();
        let mut next = x.els.iter().enumerate().filter(|(e, _)| x.local(*e) == "cNvPr").filter_map(|(e, _)| x.attr(e, "id")?.parse::<u32>().ok()).max().unwrap_or(1);
        let holders: &[Element] = base.design.as_ref().and_then(|d| d.looks.get(more.look)).map_or(&[], |l| &l.holders);
        let mut ed = Edits::default();
        let mut used: HashSet<usize> = HashSet::new();
        // The order of the file's own, and what is new after each of them.
        let mut units: Vec<usize> = Vec::new();
        let mut added: Vec<(Option<usize>, String)> = Vec::new();
        for (k, e) in s.elements.iter().enumerate() {
            let Some(m) = e.more.as_deref() else { continue };
            let full = self.full.contains(&(i, k));
            if m.src != NEW && m.slide == n && by.contains_key(&m.src) && used.insert(m.src) {
                let was = by[&m.src];
                if full || was != e {
                    self.object(&mut Obj { x: &x, e: m.src, base: was, now: e, full, rels: &mut *rels }, false, &mut ed);
                }
                if !units.contains(&m.unit) {
                    units.push(m.unit);
                }
                continue;
            }
            let text = if m.src == NEW { None } else { self.copy(e, full, rels, &mut next) };
            let text = text.unwrap_or_else(|| {
                next += 1;
                self.made(e, next, holders, rels)
            });
            added.push((units.last().copied(), text));
        }
        // What was taken off, with the steps that brought it in.
        let gone: Vec<usize> = by.keys().copied().filter(|e| !used.contains(e)).collect();
        let mut off: HashSet<usize> = gone.iter().copied().collect();
        for e in &gone {
            let mut e = *e;
            // A group goes with the last of what it holds.
            let kinds = |c: &usize| matches!(x.name(*c), "p:sp" | "p:pic" | "p:cxnSp" | "p:grpSp" | "p:graphicFrame" | "p:contentPart" | "mc:AlternateContent");
            while x.name(x.els[e].parent) == "p:grpSp" && x.children(x.els[e].parent).filter(kinds).all(|c| off.contains(&c)) {
                e = x.els[e].parent;
                off.insert(e);
            }
        }
        for e in off {
            ed.put(x.range(e).0, x.range(e).1, "");
        }
        timing(&x, was, s, &gone, &mut ed);
        if was.base.transition != s.base.transition {
            transition(&x, &s.base.transition, &mut ed);
        }
        let hidden = was.more.as_ref().is_some_and(|m| m.hidden);
        if hidden != more.hidden {
            ed.put(x.els[0].open.0, x.els[0].open.1, set_attr(x.tag(0), "show", if more.hidden { Some("0") } else { None }));
        }
        let head = x.children(tree).find(|c| x.name(*c) == "p:grpSpPr").map_or(x.inner(tree).0, |c| x.range(c).1);
        let slots: Vec<usize> = x.children(tree).filter(|c| units.contains(c)).collect();
        let put = |ed: &mut Edits, u: Option<usize>, t: &str| ed.insert(u.map_or(slots.first().map_or(head, |s| x.range(*s).0), |u| x.range(u).1), t);
        if slots == units {
            for (u, t) in &added {
                put(&mut ed, *u, t);
            }
            return ed.outermost().apply(src);
        }
        // Another order: each place takes the object that is now there.
        let ed = ed.outermost();
        let mut moved = Edits::default();
        for (slot, u) in slots.iter().zip(&units) {
            let (a, b) = x.range(*u);
            let mut t = ed.within(a, b).apply_in(src, a, b)?;
            t.extend(added.iter().filter(|q| q.0 == Some(*u)).map(|q| q.1.as_str()));
            moved.put(x.range(*slot).0, x.range(*slot).1, t);
        }
        for (u, t) in added.iter().filter(|a| a.0.is_none()) {
            put(&mut moved, *u, t);
        }
        // The edits elsewhere: objects taken off, steps, the transition.
        let mut all = ed;
        all.append(moved);
        all.outermost().apply(src)
    }

    /// A slide that is not in the file.
    fn new_slide(&mut self, i: usize, rels: &mut Rels) -> Option<String> {
        let (base, now) = (self.base, self.now);
        let s = now.slides.get(i)?;
        let more = s.more.as_deref()?;
        let look = base.design.as_ref()?.looks.get(more.look)?;
        let mut next = 1;
        let mut shapes = String::new();
        for (k, e) in s.elements.iter().enumerate() {
            let new = e.more.as_ref().is_none_or(|m| m.src == NEW);
            let t = if new { None } else { self.copy(e, self.full.contains(&(i, k)), rels, &mut next) };
            shapes.push_str(&t.unwrap_or_else(|| {
                next += 1;
                self.made(e, next, &look.holders, rels)
            }));
        }
        let ground = more.ground.as_ref().map(|g| format!("<p:bg><p:bgPr>{}<a:effectLst/></p:bgPr></p:bg>", self.fill(g, rels))).unwrap_or_default();
        Some(format!("{DECL}<p:sld {NS}{}><p:cSld>{ground}<p:spTree>{GROUP}{shapes}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr>{}</p:sld>", if more.hidden { " show=\"0\"" } else { "" }, transition_xml(&s.base.transition)))
    }

    /// The notes of a slide.
    fn notes(&mut self, rels: &mut Rels, text: &str) {
        let page = rels.known.values().find(|r| r.kind == "notesSlide").map(|r| r.path.clone());
        if let Some(p) = &page {
            let Some(src) = self.parts.get(p).and_then(|d| String::from_utf8(d.clone()).ok()) else { return };
            let Some(x) = Xml::parse(src.trim_start_matches('\u{feff}')) else { return };
            if let Some((tb, _)) = pptx::notes_of(&x) {
                let base = notes_body(&x, tb);
                let mut now = base.clone();
                now.retext(&broken(&base.text(), text));
                let mut ed = Edits::default();
                self.body(&x, tb, &base, &now, false, &mut ed);
                if let Some(s) = ed.apply(x.src) {
                    self.parts.insert(p.clone(), s.into_bytes());
                }
                return;
            }
        }
        if text.is_empty() {
            return;
        }
        let ps: String = text.split('\n').map(|l| format!("<a:p>{}</a:p>", Self::pieces(l, ""))).collect();
        let body = format!("<p:sp><p:nvSpPr><p:cNvPr id=\"90\" name=\"Notes 90\"/><p:cNvSpPr><a:spLocks noGrp=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"body\" idx=\"1\"/></p:nvPr></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{ps}</p:txBody></p:sp>");
        if let Some(p) = page {
            // A page without a place for them.
            let Some(src) = self.parts.get(&p).and_then(|d| String::from_utf8(d.clone()).ok()) else { return };
            let Some(x) = Xml::parse(&src) else { return };
            if let Some(t) = down(&x, 0, &["p:cSld", "p:spTree"]) {
                let at = x.inner(t).1;
                self.parts.insert(p, format!("{}{body}{}", &src[..at], &src[at..]).into_bytes());
            }
            return;
        }
        let Some(master) = self.notes_master() else { return };
        let part = self.free("ppt/notesSlides/notesSlide", "xml");
        let image = "<p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"Slide 2\"/><p:cNvSpPr><a:spLocks noGrp=\"1\" noRot=\"1\" noChangeAspect=\"1\"/></p:cNvSpPr><p:nvPr><p:ph type=\"sldImg\"/></p:nvPr></p:nvSpPr><p:spPr/></p:sp>";
        self.parts.insert(part.clone(), format!("{DECL}<p:notes {NS}><p:cSld><p:spTree>{GROUP}{image}{body}</p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:notes>").into_bytes());
        self.of_type(&part, "application/vnd.openxmlformats-officedocument.presentationml.notesSlide+xml", None);
        let mut r = Rels::of(&self.parts, &part);
        r.to("notesMaster", &master, false);
        r.to("slide", &rels.part, false);
        r.put(&mut self.parts);
        rels.to("notesSlide", &part, false);
    }

    /// The part all pages of notes stand on, made when the file has none.
    fn notes_master(&mut self) -> Option<String> {
        const PRES: &str = "ppt/presentation.xml";
        let mut r = Rels::of(&self.parts, PRES);
        if let Some(m) = r.known.values().find(|r| r.kind == "notesMaster") {
            return Some(m.path.clone());
        }
        let theme = self.parts.keys().find(|k| k.starts_with("ppt/theme/theme") && k.ends_with(".xml"))?.clone();
        let theme = self.copied(&theme, 0)?;
        let part = self.free("ppt/notesMasters/notesMaster", "xml");
        self.parts.insert(part.clone(), lite_impress_core::pptx::notes_master_xml().into_bytes());
        self.of_type(&part, "application/vnd.openxmlformats-officedocument.presentationml.notesMaster+xml", None);
        let mut own = Rels::of(&self.parts, &part);
        own.to("theme", &theme, false);
        own.put(&mut self.parts);
        let id = r.to("notesMaster", &part, false);
        r.put(&mut self.parts);
        let src = String::from_utf8(self.parts.get(PRES)?.clone()).ok()?;
        let x = Xml::parse(&src)?;
        let at = x.range(x.child(0, "p:sldMasterIdLst")?).1;
        let new = format!("{}<p:notesMasterIdLst><p:notesMasterId r:id=\"{id}\"/></p:notesMasterIdLst>{}", &src[..at], &src[at..]);
        self.parts.insert(PRES.into(), new.into_bytes());
        Some(part)
    }

    fn all(mut self, paths: &[(String, String)]) -> Option<Parts> {
        const PRES: &str = "ppt/presentation.xml";
        let (base, now) = (self.base, self.now);
        // Slides copied from the file as it was, before any of them changes.
        let mut taken = HashSet::new();
        let mut places: Vec<(String, Option<usize>, bool)> = Vec::new();
        for s in &now.slides {
            let n = s.more.as_ref().map(|m| m.src).filter(|n| *n < paths.len() && *n < base.slides.len());
            match n {
                Some(n) if taken.insert(n) => places.push((paths[n].0.clone(), Some(n), false)),
                Some(n) => {
                    let part = self.copied(&paths[n].0, 0)?;
                    let mut r = Rels::of(&self.parts, &part);
                    // Notes of its own; comments stay with the first.
                    let notes = r.known.values().find(|r| r.kind == "notesSlide").map(|r| r.path.clone());
                    let page = notes.as_ref().and_then(|p| self.copied(p, 0));
                    if let Some(p) = &page {
                        let mut q = Rels::of(&self.parts, p);
                        q.each(&|_, r| (r.kind == "slide").then(|| Some(part.clone())));
                        q.put(&mut self.parts);
                    }
                    r.each(&|_, r| match r.kind.as_str() {
                        "notesSlide" => Some(page.clone()),
                        "comments" => Some(None),
                        _ => None,
                    });
                    r.put(&mut self.parts);
                    places.push((part, Some(n), true));
                }
                None => {
                    let part = self.free("ppt/slides/slide", "xml");
                    // Its name is taken from now on.
                    self.parts.insert(part.clone(), Vec::new());
                    self.of_type(&part, "application/vnd.openxmlformats-officedocument.presentationml.slide+xml", None);
                    places.push((part, None, true));
                }
            }
        }
        for (i, (part, n, _)) in places.iter().enumerate() {
            let s = &now.slides[i];
            let look = s.more.as_ref().map_or(0, |m| m.look);
            let mut r = Rels::of(&self.parts, part);
            let layout = base.design.as_ref().and_then(|d| d.looks.get(look)).map(|l| l.part.clone());
            let was = n.and_then(|n| base.slides.get(n));
            if was.is_none_or(|w| w.more.as_ref().map(|m| m.look) != Some(look)) {
                if let Some(l) = layout {
                    if r.known.values().any(|r| r.kind == "slideLayout") {
                        r.each(&|_, r| (r.kind == "slideLayout").then(|| Some(l.clone())));
                    } else {
                        r.to("slideLayout", &l, false);
                    }
                }
            }
            let text = match n {
                Some(n) if was == Some(s) && !self.full.iter().any(|f| f.0 == i) => Some(self.slides[*n].1.src.to_string()),
                Some(n) => self.slide(i, *n, &mut r),
                None => self.new_slide(i, &mut r),
            }?;
            if self.parts.get(part).is_none_or(|d| d.strip_prefix("\u{feff}".as_bytes()).unwrap_or(d) != text.as_bytes()) {
                self.parts.insert(part.clone(), text.into_bytes());
            }
            if was.map_or("", |w| w.base.notes.as_str()) != s.base.notes {
                self.notes(&mut r, &s.base.notes);
            }
            r.put(&mut self.parts);
        }
        let gone: Vec<&str> = (0..paths.len()).filter(|n| !taken.contains(n)).map(|n| paths[n].0.as_str()).collect();
        let same = gone.is_empty() && places.iter().enumerate().all(|(i, p)| p.1 == Some(i) && !p.2);
        if !same {
            self.list(paths, &places)?;
        }
        if !gone.is_empty() {
            self.without(&gone);
        }
        Some(self.parts)
    }

    /// Writes the list of slides.
    fn list(&mut self, paths: &[(String, String)], places: &[(String, Option<usize>, bool)]) -> Option<()> {
        const PRES: &str = "ppt/presentation.xml";
        let mut r = Rels::of(&self.parts, PRES);
        let src = String::from_utf8(self.parts.get(PRES)?.clone()).ok()?;
        let x = Xml::parse(src.trim_start_matches('\u{feff}'))?;
        let old: HashMap<String, usize> = x.named("p:sldId").filter_map(|e| Some((x.attr(e, "r:id")?.into_owned(), e))).collect();
        let mut top = old.values().filter_map(|e| x.attr(*e, "id")?.parse::<u32>().ok()).max().unwrap_or(255).max(255);
        let mut out = String::new();
        // The number each slide goes by, and the one it had.
        let mut ids: Vec<(String, bool)> = Vec::new();
        for (part, n, new) in places {
            let e = n.filter(|_| !new).and_then(|n| old.get(&paths[n].1));
            match e {
                Some(e) => {
                    out.push_str(x.whole(*e));
                    ids.push((x.attr(*e, "id").unwrap_or_default().into_owned(), false));
                }
                None => {
                    top += 1;
                    out.push_str(&format!("<p:sldId id=\"{top}\" r:id=\"{}\"/>", r.to("slide", part, false)));
                    ids.push((top.to_string(), true));
                }
            }
        }
        let mut ed = Edits::default();
        match x.child(0, "p:sldIdLst") {
            Some(l) => ed.put(x.range(l).0, x.range(l).1, format!("<p:sldIdLst>{out}</p:sldIdLst>")),
            None => {
                let after = ["p:handoutMasterIdLst", "p:notesMasterIdLst", "p:sldMasterIdLst"].iter().find_map(|n| x.child(0, n))?;
                ed.insert(x.range(after).1, format!("<p:sldIdLst>{out}</p:sldIdLst>"));
            }
        }
        sections(&x, &ids, &mut ed);
        let kept: HashSet<&str> = places.iter().filter(|p| !p.2).filter_map(|p| Some(paths[p.1?].1.as_str())).collect();
        for e in x.named("p:sld").filter(|e| x.name(x.els[*e].parent) == "p:sldLst") {
            if x.attr(e, "r:id").is_some_and(|i| !kept.contains(&*i)) {
                ed.put(x.range(e).0, x.range(e).1, "");
            }
        }
        let new = ed.outermost().apply(x.src)?;
        self.parts.insert(PRES.into(), new.into_bytes());
        r.put(&mut self.parts);
        Some(())
    }

    /// Takes off the parts of slides that are no more, what only they used, and the
    /// links that led to them.
    fn without(&mut self, gone: &[&str]) {
        let used = |parts: &Parts| {
            let mut seen: HashSet<String> = HashSet::new();
            let mut todo: Vec<String> = parts.get("_rels/.rels").map(|_| rels(parts, "").into_values().filter(|r| !r.outside).map(|r| r.path).collect()).unwrap_or_default();
            while let Some(p) = todo.pop() {
                if seen.insert(p.clone()) {
                    todo.extend(rels(parts, &p).into_values().filter(|r| !r.outside).map(|r| r.path));
                }
            }
            seen
        };
        let before = used(&self.parts);
        let from: Vec<String> = self.parts.keys().filter(|k| k.ends_with(".rels")).cloned().collect();
        for f in from {
            let part = f.replacen("_rels/", "", 1);
            let part = part.strip_suffix(".rels").unwrap_or(&part).to_string();
            if gone.contains(&part.as_str()) {
                continue;
            }
            let mut r = Rels::of(&self.parts, &part);
            let ids: HashSet<String> = r.known.iter().filter(|(_, r)| !r.outside && gone.contains(&r.path.as_str())).map(|r| r.0.clone()).collect();
            if ids.is_empty() || part.starts_with("ppt/notesSlides/") {
                continue;
            }
            r.each(&|id, _| ids.contains(id).then_some(None));
            r.put(&mut self.parts);
            let new = self.parts.get(&part).and_then(|d| std::str::from_utf8(d).ok()).and_then(|s| {
                let x = Xml::parse(s)?;
                let mut ed = Edits::default();
                for e in (0..x.els.len()).filter(|e| x.local(*e).starts_with("hlink") && x.attr(*e, "r:id").is_some_and(|i| ids.contains(&*i))) {
                    ed.put(x.range(e).0, x.range(e).1, "");
                }
                if ed.is_empty() { None } else { ed.apply(s) }
            });
            if let Some(s) = new {
                self.parts.insert(part, s.into_bytes());
            }
        }
        let after = used(&self.parts);
        let lost: Vec<String> = before.into_iter().filter(|p| !after.contains(p) && self.parts.contains_key(p)).collect();
        for p in &lost {
            self.parts.remove(p);
            self.parts.remove(&rels_path(p));
        }
        let types = self.parts.get("[Content_Types].xml").and_then(|d| std::str::from_utf8(d).ok()).and_then(|s| {
            let x = Xml::parse(s)?;
            let mut ed = Edits::default();
            for e in x.children(0).filter(|e| x.attr(*e, "PartName").is_some_and(|p| lost.iter().any(|l| l.eq_ignore_ascii_case(p.trim_start_matches('/'))))) {
                ed.put(x.range(e).0, x.range(e).1, "");
            }
            ed.apply(s)
        });
        if let Some(s) = types {
            self.parts.insert("[Content_Types].xml".into(), s.into_bytes());
        }
    }
}

/// Keeps the sections of a deck right: slides stay in theirs, new and moved ones go with
/// the slide before them.
fn sections(x: &Xml, ids: &[(String, bool)], ed: &mut Edits) {
    let lists: Vec<usize> = (0..x.els.len()).filter(|e| x.local(*e) == "section").filter_map(|e| x.children(e).find(|c| x.local(*c) == "sldIdLst")).collect();
    if lists.is_empty() {
        return;
    }
    let of: HashMap<String, usize> = lists.iter().enumerate().flat_map(|(i, l)| x.children(*l).filter_map(move |c| Some((x.attr(c, "id")?.into_owned(), i))).collect::<Vec<_>>()).collect();
    let own: Vec<Option<usize>> = ids.iter().map(|i| if i.1 { None } else { of.get(&i.0).copied() }).collect();
    // The longest run of slides whose sections still follow one another keeps them.
    let mut best: Vec<(usize, Option<usize>)> = Vec::new();
    for i in 0..own.len() {
        let mut b = (usize::from(own[i].is_some()), None);
        if own[i].is_some() {
            for j in 0..i {
                if own[j].is_some() && own[j] <= own[i] && best[j].0 + 1 > b.0 {
                    b = (best[j].0 + 1, Some(j));
                }
            }
        }
        best.push(b);
    }
    let mut keep = vec![None; own.len()];
    let mut at = (0..own.len()).filter(|i| own[*i].is_some()).max_by_key(|i| (best[*i].0, usize::MAX - i));
    while let Some(i) = at {
        keep[i] = own[i];
        at = best[i].1;
    }
    let mut now = keep.iter().flatten().next().copied().unwrap_or(0);
    let mut new = vec![Vec::new(); lists.len()];
    for (i, k) in keep.iter().enumerate() {
        now = k.unwrap_or(now);
        new[now].push(ids[i].0.as_str());
    }
    for (l, ids) in lists.iter().zip(new) {
        let was: Vec<_> = x.children(*l).filter_map(|c| x.attr(c, "id")).collect();
        if was.iter().map(|w| &**w).eq(ids.iter().copied()) {
            continue;
        }
        let name = x.name(*l);
        let one = name.replace("sldIdLst", "sldId");
        let inner: String = ids.iter().map(|i| format!("<{one} id=\"{i}\"/>")).collect();
        let tag = x.tag(*l).trim_end_matches('>').trim_end_matches('/');
        ed.put(x.range(*l).0, x.range(*l).1, format!("{tag}>{inner}</{name}>"));
    }
}

/// The text of a page of notes with where its pieces come from.
fn notes_body(x: &Xml, tb: usize) -> Body {
    let mut n = 0;
    let paras = x.children(tb).filter(|p| x.name(*p) == "a:p").enumerate().map(|(i, p)| {
        let mut runs = Vec::new();
        for r in x.children(p) {
            let field = match x.name(r) {
                "a:r" | "a:br" => false,
                "a:fld" => true,
                k if k == "mc:AlternateContent" || k.ends_with(":m") => {
                    n += 1;
                    continue;
                }
                _ => continue,
            };
            let text = if x.name(r) == "a:br" { BREAK.to_string() } else { x.child(r, "a:t").map(|t| super::letters(x, t)).unwrap_or_default() };
            n += 1;
            if !text.is_empty() {
                runs.push(Run { text, src: n - 1, field, ..Run::default() });
            }
        }
        Para { runs, src: i, ..Para::default() }
    }).collect();
    Body { paras, ..Body::default() }
}

/// `new` with the line breaks inside paragraphs that `old` has where nothing changed:
/// the panel shows both kinds as new lines.
pub fn broken(old: &str, new: &str) -> String {
    let same = |a: char, b: char| a == b || (a == BREAK && b == '\n');
    let (o, mut n): (Vec<char>, Vec<char>) = (old.chars().collect(), new.chars().collect());
    let a = o.iter().zip(&n).take_while(|(x, y)| same(**x, **y)).count();
    let z = o.iter().rev().zip(n.iter().rev()).take(o.len().min(n.len()) - a).take_while(|(x, y)| same(**x, **y)).count();
    n[..a].copy_from_slice(&o[..a]);
    let k = n.len() - z;
    n[k..].copy_from_slice(&o[o.len() - z..]);
    n.into_iter().collect()
}

fn transition_xml(name: &str) -> &'static str {
    match name {
        "fade" => "<p:transition spd=\"med\"><p:fade/></p:transition>",
        "slide" => "<p:transition spd=\"med\"><p:cover dir=\"l\"/></p:transition>",
        "push" => "<p:transition spd=\"med\"><p:push dir=\"l\"/></p:transition>",
        "zoom" => "<p:transition spd=\"med\"><p:zoom/></p:transition>",
        _ => "",
    }
}

fn transition(x: &Xml, to: &str, ed: &mut Edits) {
    let old = x.children(0).find(|c| x.name(*c) == "p:transition" || (x.name(*c) == "mc:AlternateContent" && x.inside(*c).any(|e| x.name(e) == "p:transition")));
    match old {
        Some(e) => ed.put(x.range(e).0, x.range(e).1, transition_xml(to)),
        None => {
            let after = x.children(0).filter(|c| matches!(x.name(*c), "p:cSld" | "p:clrMapOvr")).last();
            if let Some(e) = after {
                ed.insert(x.range(e).1, transition_xml(to));
            }
        }
    }
}

/// Keeps the steps of a slide right: those of objects and paragraphs that are gone go,
/// and paragraphs that moved are counted anew.
fn timing(x: &Xml, was: &DeckSlide, now: &DeckSlide, gone: &[usize], ed: &mut Edits) {
    let roots: Vec<usize> = x.named("p:timing").collect();
    if roots.is_empty() {
        return;
    }
    let mut ids: HashSet<String> = gone.iter().flat_map(|e| x.inside(*e).chain([*e]).filter(|c| x.local(*c) == "cNvPr").filter_map(|c| x.attr(c, "id")).map(|i| i.into_owned()).collect::<Vec<_>>()).collect();
    // A group that lost all it had went with it.
    for g in x.named("p:grpSp") {
        let inside: Vec<usize> = x.inside(g).filter(|c| matches!(x.name(*c), "p:sp" | "p:pic" | "p:cxnSp" | "p:graphicFrame")).collect();
        if !inside.is_empty() && inside.iter().all(|c| gone.contains(c)) {
            ids.extend(shape_id(x, g));
        }
    }
    // Where each paragraph of a changed text is now.
    let mut paras: HashMap<String, Vec<Option<usize>>> = HashMap::new();
    for e in &was.elements {
        let Some(m) = e.more.as_deref().filter(|m| m.body.is_some()) else { continue };
        let Some(n) = now.elements.iter().filter_map(|n| n.more.as_deref()).find(|n| n.src == m.src && n.slide == m.slide) else { continue };
        let (Some(a), Some(b), Some(id)) = (&m.body, &n.body, shape_id(x, m.src)) else { continue };
        let same = a.paras.len() == b.paras.len() && b.paras.iter().enumerate().all(|(i, p)| p.src == i);
        if !same {
            paras.insert(id, (0..a.paras.len()).map(|i| b.paras.iter().position(|p| p.src == i)).collect());
        }
    }
    if ids.is_empty() && paras.is_empty() {
        return;
    }
    for root in roots {
        let mut out: HashSet<usize> = HashSet::new();
        for t in x.inside(root).filter(|e| x.name(*e) == "p:spTgt") {
            let Some(id) = x.attr(t, "spid") else { continue };
            let mut dead = ids.contains(&*id);
            if let (Some(map), Some(r)) = (paras.get(&*id), x.inside(t).find(|e| x.name(*e) == "p:pRg")) {
                let (a, b) = (num(x, r, "st").unwrap_or(0.0) as usize, num(x, r, "end").unwrap_or(0.0) as usize);
                let left: Vec<usize> = (a..=b.min(map.len().saturating_sub(1))).filter_map(|i| map.get(i).copied().flatten()).collect();
                match (left.iter().min(), left.iter().max()) {
                    (Some(p), Some(q)) if (*p, *q) != (a, b) => ed.put(x.els[r].open.0, x.els[r].open.1, set_attr(&set_attr(x.tag(r), "st", Some(&p.to_string())), "end", Some(&q.to_string()))),
                    (Some(_), _) => {}
                    _ => dead = true,
                }
            }
            if !dead {
                continue;
            }
            // Up to the whole effect, or the whole row of steps a click on it starts.
            let mut e = t;
            let mut step = None;
            while x.els[e].parent != root && x.els[e].parent != lite_office::xml::NONE {
                let up = x.els[e].parent;
                if x.name(up) == "p:childTnLst" {
                    if x.child(e, "p:cTn").is_some_and(|c| x.attr(c, "presetClass").is_some()) {
                        step = Some(e);
                        break;
                    }
                    step = step.or(Some(e));
                }
                e = up;
            }
            out.extend(step);
        }
        // A list with nothing left goes with what holds it.
        loop {
            let more: Vec<usize> = x.inside(root).filter(|l| x.name(*l) == "p:childTnLst" && x.children(*l).next().is_some() && x.children(*l).all(|c| out.contains(&c))).filter_map(|l| Some(x.els[l].parent).filter(|c| x.name(*c) == "p:cTn").map(|c| x.els[c].parent)).filter(|e| !out.contains(e)).collect();
            if more.is_empty() {
                break;
            }
            out.extend(more);
        }
        if x.child(root, "p:tnLst").is_some_and(|l| x.children(l).next().is_some() && x.children(l).all(|c| out.contains(&c))) {
            ed.put(x.range(root).0, x.range(root).1, "");
            continue;
        }
        for e in &out {
            ed.put(x.range(*e).0, x.range(*e).1, "");
        }
        if let Some(l) = x.child(root, "p:bldLst") {
            // A build without any step left is an error to other programs.
            let live = |id: &str| x.inside(root).any(|t| x.name(t) == "p:spTgt" && x.attr(t, "spid").is_some_and(|i| i == id) && {
                let mut e = t;
                loop {
                    if out.contains(&e) {
                        break false;
                    }
                    if e == root {
                        break true;
                    }
                    e = x.els[e].parent;
                }
            });
            let dead: Vec<usize> = x.children(l).filter(|b| x.attr(*b, "spid").is_some_and(|i| ids.contains(&*i) || (!out.is_empty() && !live(&i)))).collect();
            if dead.len() == x.children(l).count() {
                ed.put(x.range(l).0, x.range(l).1, "");
            } else {
                dead.iter().for_each(|e| ed.put(x.range(*e).0, x.range(*e).1, ""));
            }
        }
    }
}

// ---------- Reading back ----------

fn same_looks(a: &Chars, b: &Chars) -> Option<&'static str> {
    let c = |a: Rgba, b: Rgba| a == b || (a[3] == 0 && b[3] == 0);
    Some(match () {
        _ if !near(a.size, b.size) => "size",
        _ if a.bold != b.bold => "bold",
        _ if a.italic != b.italic => "italic",
        _ if a.underline != b.underline => "underline",
        _ if a.strike != b.strike => "strike",
        _ if a.caps != b.caps => "capitals",
        _ if !(c(a.color, b.color) || a.is_auto() && b.is_auto()) => "color",
        _ if a.font != b.font => "font",
        _ if a.back != b.back => "highlight",
        _ if a.link != b.link => "link",
        _ if (a.raise - b.raise).abs() > 0.001 => "raise",
        _ if !near(a.spacing, b.spacing) => "letter spacing",
        _ => return None,
    })
}

/// Runs that look the same, put together; what the program works out is marked.
fn joined(p: &Para) -> Vec<(String, &Chars, bool)> {
    let mut out: Vec<(String, &Chars, bool)> = Vec::new();
    for r in p.runs.iter().filter(|r| !r.text.is_empty()) {
        match out.last_mut() {
            Some(l) if !l.2 && !r.field && same_looks(l.1, &r.look).is_none() => l.0.push_str(&r.text),
            _ => out.push((r.text.clone(), &r.look, r.field)),
        }
    }
    out
}

/// What differs between two bodies.
pub fn told_body(a: &Body, b: &Body) -> Option<String> {
    if a.paras.len() != b.paras.len() {
        return Some(format!("{} paragraphs, now {}", a.paras.len(), b.paras.len()));
    }
    for (i, (p, q)) in a.paras.iter().zip(&b.paras).enumerate() {
        let say = |s: &str| Some(format!("paragraph {}: {s}", i + 1));
        let (r, s) = (joined(p), joined(q));
        let digits = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_ascii_digit());
        let text = |v: &[(String, &Chars, bool)]| v.iter().map(|r| if r.2 && digits(&r.0) { "#" } else { r.0.as_str() }).collect::<String>();
        if text(&r) != text(&s) {
            return say("text");
        }
        // Looks letter by letter, whatever the runs are cut into.
        let spread = |v: &[(String, &Chars, bool)]| {
            let mut out = Vec::new();
            let mut n = 0;
            for r in v {
                n += if r.2 && digits(&r.0) { 1 } else { r.0.len() };
                out.push((n, r.1.clone(), r.2));
            }
            out
        };
        let (r, s) = (spread(&r), spread(&s));
        let (mut j, mut k) = (0, 0);
        while j < r.len() && k < s.len() {
            if !r[j].2 && !s[k].2 {
                if let Some(d) = same_looks(&r[j].1, &s[k].1) {
                    return say(d);
                }
            }
            let (e, f) = (r[j].0, s[k].0);
            j += usize::from(e <= f);
            k += usize::from(f <= e);
        }
        if p.is_empty() {
            if let Some(d) = same_looks(&p.end, &q.end) {
                return say(&format!("{d} of its end"));
            }
        }
        if p.align != q.align || p.level != q.level {
            return say("alignment or level");
        }
        if !near(p.left, q.left) || !near(p.right, q.right) || !near(p.first, q.first) {
            return say("indents");
        }
        if !space_near(p.line, q.line) || !space_near(p.before, q.before) || !space_near(p.after, q.after) {
            return say("spacing");
        }
        let mark = |b: &Option<Bullet>| b.as_ref().map(|b| (b.mark.clone(), b.color, (b.size * 100.0).round() as i32));
        if mark(&p.bullet) != mark(&q.bullet) {
            return say("bullet");
        }
    }
    let near4 = a.inset.iter().zip(&b.inset).all(|(a, b)| near(*a, *b));
    if a.valign != b.valign || a.wrap != b.wrap || a.turn != b.turn || !near4 || a.columns != b.columns {
        return Some("the box of its text".into());
    }
    if a.fit != b.fit || (a.scale - b.scale).abs() > 0.002 && a.scale > 0.0 {
        return Some("the fit of its text".into());
    }
    None
}

fn same_line(a: Option<&Line>, b: Option<&Line>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.color == b.color && near(a.width, b.width) && a.head.0 == b.head.0 && a.tail.0 == b.tail.0 && a.dash.len() == b.dash.len() && a.dash.iter().zip(&b.dash).all(|(a, b)| near(*a, *b)),
        _ => false,
    }
}

fn same_paint(a: &Paint, b: &Paint, pa: &Pictures, pb: &Pictures) -> bool {
    let stops = |a: &[(f32, Rgba)], b: &[(f32, Rgba)]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a.0 - b.0).abs() < 0.001 && a.1 == b.1);
    match (a, b) {
        (Paint::Picture { id: a, tile: s, alpha: k, crop: c }, Paint::Picture { id: b, tile: t, alpha: l, crop: d }) => pa.get(a).map(|p| &p.bytes) == pb.get(b).map(|p| &p.bytes) && s.is_some() == t.is_some() && near(*k, *l) && c.iter().zip(d).all(|(a, b)| near(*a, *b)),
        (Paint::Linear(a, s), Paint::Linear(b, t)) => stops(a, b) && near(*s, *t),
        (Paint::Radial(a), Paint::Radial(b)) => stops(a, b),
        (a, b) => a == b,
    }
}

/// What differs between two objects.
pub fn told_object(a: &Element, b: &Element, pa: &Pictures, pb: &Pictures) -> Option<String> {
    let (Some(m), Some(n)) = (a.more.as_deref(), b.more.as_deref()) else { return Some("what it is".into()) };
    let apart = |a: f64, b: f64| (a - b).abs() > 0.05;
    if m.fixed != n.fixed || a.kind != b.kind {
        return Some(format!("what it is: {} {}, now {} {}", a.kind, m.fixed, b.kind, n.fixed));
    }
    // A turned line is the same as one between the turned ends.
    let ends = |e: &Element, angle: f32| {
        let (sn, cs) = f64::from(angle).to_radians().sin_cos();
        let (cx, cy) = (e.x + e.w / 2.0, e.y + e.h / 2.0);
        [(e.x, e.y), (e.x + e.w, e.y + e.h)].map(|(x, y)| (cx + cs * (x - cx) - sn * (y - cy), cy + sn * (x - cx) + cs * (y - cy)))
    };
    if DeckSlide::is_line(a) && DeckSlide::is_line(b) {
        let (p, q) = (ends(a, m.angle), ends(b, n.angle));
        if p.iter().zip(&q).any(|(p, q)| apart(p.0, q.0) || apart(p.1, q.1)) {
            return Some(format!("ends: {p:.2?}, now {q:.2?}"));
        }
    } else if apart(a.x, b.x) || apart(a.y, b.y) || apart(a.w, b.w) || apart(a.h, b.h) {
        return Some(format!("place: {:.2} {:.2} {:.2} {:.2}, now {:.2} {:.2} {:.2} {:.2}", a.x, a.y, a.w, a.h, b.x, b.y, b.w, b.h));
    }
    let turn = f64::from(m.angle - n.angle + 180.0).rem_euclid(360.0) - 180.0;
    if !DeckSlide::is_line(a) && turn.abs() > 0.05 || (m.flip != n.flip && !DeckSlide::is_line(a)) {
        return Some("turn".into());
    }
    if !same_paint(&m.fill, &n.fill, pa, pb) {
        return Some("fill".into());
    }
    if !same_line(m.line.as_ref(), n.line.as_ref()) {
        return Some("line".into());
    }
    let places = |h: &Option<(String, String)>| h.as_ref().map(|h| h.0.clone());
    // An .odp has no numbers for them.
    let numbered = |h: &Option<(String, String)>| h.as_ref().is_some_and(|h| !h.1.is_empty());
    if places(&m.holder) != places(&n.holder) || (numbered(&m.holder) && numbered(&n.holder) && m.holder != n.holder) {
        return Some("its place on the layout".into());
    }
    if a.alt != b.alt {
        return Some("description".into());
    }
    let pic = |e: &Element, p: &Pictures| e.src.strip_prefix("media:").and_then(|i| p.get(i)).map(|p| p.bytes.clone());
    if a.kind == "image" && (pic(a, pa) != pic(b, pb) || m.crop.iter().zip(&n.crop).any(|(a, b)| !near(*a, *b)) || !near(m.alpha, n.alpha)) {
        return Some("picture".into());
    }
    match (&m.body, &n.body) {
        (Some(p), Some(q)) => {
            if let Some(d) = told_body(p, q) {
                return Some(d);
            }
        }
        (Some(p), None) if !p.text().is_empty() => return Some("text".into()),
        (None, Some(q)) if !q.text().is_empty() => return Some("text".into()),
        _ => {}
    }
    if let (Some(t), Some(u)) = (&m.table, &n.table) {
        let (w, v) = (Save::widths(a, t), Save::widths(b, u));
        if w.len() != v.len() || w.iter().zip(&v).any(|(a, b)| (a - b).abs() > 0.1) || t.rows.len() != u.rows.len() || t.rows.iter().zip(&u.rows).any(|(a, b)| !near(a.0, b.0)) {
            return Some("rows and columns".into());
        }
        for (r, (p, q)) in t.cells.iter().zip(&u.cells).enumerate() {
            if p.len() != q.len() {
                return Some(format!("row {}: cells", r + 1));
            }
            for (c, (p, q)) in p.iter().zip(q).enumerate() {
                let say = |s: String| Some(format!("cell {} {}: {s}", r + 1, c + 1));
                if let Some(d) = told_body(&p.body, &q.body) {
                    return say(d);
                }
                if (p.cols, p.rows, p.covered) != (q.cols, q.rows, q.covered) || !same_paint(&p.fill, &q.fill, pa, pb) || !p.edges.iter().zip(&q.edges).all(|(a, b)| same_line(a.as_ref(), b.as_ref())) {
                    return say("fill, lines or span".into());
                }
            }
        }
    } else if m.table.is_some() != n.table.is_some() {
        return Some("table".into());
    }
    None
}

/// What differs between two decks: the slide, the object and what of it.
pub fn told(a: &State, b: &State, pa: &Pictures, pb: &Pictures) -> Vec<(usize, usize, String)> {
    let mut out = Vec::new();
    if a.slides.len() != b.slides.len() {
        out.push((usize::MAX, usize::MAX, format!("{} slides, now {}", a.slides.len(), b.slides.len())));
        return out;
    }
    for (i, (s, t)) in a.slides.iter().zip(&b.slides).enumerate() {
        let mut say = |k: usize, d: String| out.push((i, k, d));
        if s.base.notes != t.base.notes {
            say(usize::MAX, "notes".into());
        }
        if s.base.transition != t.base.transition {
            say(usize::MAX, "transition".into());
        }
        if let (Some(m), Some(n)) = (&s.more, &t.more) {
            let ground = match (&m.ground, &n.ground) {
                (Some(g), Some(h)) => same_paint(g, h, pa, pb),
                (g, h) => g.is_some() == h.is_some(),
            };
            // The kind of a layout comes from the places on the slide in an .odp.
            let part = |s: &State, k: usize| s.design.as_ref().and_then(|d| d.looks.get(k)).map(|l| l.part.clone());
            if part(a, m.look) != part(b, n.look) || m.hidden != n.hidden || m.shapes != n.shapes || !ground {
                say(usize::MAX, "layout, ground or hiding".into());
            }
        }
        if s.elements.len() != t.elements.len() {
            say(usize::MAX, format!("{} objects, now {}", s.elements.len(), t.elements.len()));
            continue;
        }
        for (k, (e, f)) in s.elements.iter().zip(&t.elements).enumerate() {
            if let Some(d) = told_object(e, f, pa, pb) {
                say(k, d);
            }
        }
    }
    out
}

/// The file with the changes of `now`, and what did not come back as it is in `now`.
pub fn save(file: &[u8], old: &Parts, base: &State, now: &State, pics: &Pictures) -> Result<(Vec<u8>, Vec<(usize, usize, String)>), String> {
    if base.slides == now.slides {
        return Ok((file.to_vec(), Vec::new()));
    }
    let fail = || "the presentation could not be put together".to_string();
    let paths = pptx::slide_paths(old).ok_or_else(fail)?;
    let unit = base.design.as_ref().map_or(1.0, |d| d.unit);
    let mut full = HashSet::new();
    let mut last = None;
    for _ in 0..2 {
        let slides: Option<Vec<(String, Xml)>> = paths.iter().map(|(p, _)| {
            let s = std::str::from_utf8(old.get(p)?).ok()?.trim_start_matches('\u{feff}');
            Some((p.clone(), Xml::parse(s).unwrap_or(Xml { src: s, els: Vec::new() })))
        }).collect();
        let s = Save { parts: old.clone(), base, now, pics, unit, slides: slides.ok_or_else(fail)?, full: &full, media: HashMap::new() };
        let parts = s.all(&paths).ok_or_else(fail)?;
        let mut back = Pictures::new();
        let r = pptx::read(&parts, &mut back).ok_or_else(fail)?;
        let r = State { theme: now.theme.clone(), slides: r.slides, design: Some(std::sync::Arc::new(r.design)) };
        let left = told(now, &r, pics, &back);
        let again: HashSet<(usize, usize)> = left.iter().filter(|l| l.1 != usize::MAX).map(|l| (l.0, l.1)).collect();
        last = Some((parts, left));
        if again.is_empty() || again.is_subset(&full) {
            break;
        }
        full.extend(again);
    }
    let (parts, left) = last.ok_or_else(fail)?;
    Ok((keep::rewrite(file, &parts).ok_or_else(fail)?, left))
}
