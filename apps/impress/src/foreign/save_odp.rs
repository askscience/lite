//! Puts the changes of a deck into the .odp it was read from. What was not touched stays
//! as it was in the file; a changed look is a new automatic style made from the one that
//! was there. The result is read back and compared before it is used
//! ([`super::save_pptx::told`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use lite_impress_core::foreign::*;
use lite_impress_core::geometry::{Cmd, Shade, Shape};
use lite_impress_core::model::{DeckSlide, Element};
use lite_impress_core::package::ext_for_mime;
use lite_office::{embed, keep};
use lite_office::xml::{attrs, declare, escape, escape_attr, set_attr, unescape, Edits, Xml};

use super::bit::Bit;
use super::odp::{self, chain_of, density, inner_list, is_shape, level_of, notes_of, pages, prop, room, At, Sheets, PT};
use super::paint::outline;
use super::save_pptx::{near, space_near, told, Save as Pptx};
use super::{change, linked, timing, Parts};
use crate::deck::{Pictures, State};

const GRAPHIC: &str = "style:graphic-properties";
const PARA: &str = "style:paragraph-properties";
const TEXT: &str = "style:text-properties";
const PAGE: &str = "style:drawing-page-properties";
/// The groups of properties in the order a style has them.
const GROUPS: [&str; 8] = [PAGE, GRAPHIC, "loext:graphic-properties", "style:table-cell-properties", "style:table-column-properties", "style:table-row-properties", PARA, TEXT];
const MAIN: &str = "content.xml";

/// Attributes to set in a style, or to take off, by their group.
#[derive(Default)]
struct Props(Vec<(&'static str, &'static str, Option<String>)>);

impl Props {
    fn set(&mut self, group: &'static str, name: &'static str, value: impl Into<String>) {
        self.0.push((group, name, Some(value.into())));
    }
    fn off(&mut self, group: &'static str, name: &'static str) {
        self.0.push((group, name, None));
    }
}

fn trimmed(s: String) -> String {
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s.is_empty() || s == "-0" { "0".into() } else { s.to_string() }
}

/// Hundredths of a millimeter as the file writes lengths.
fn cm(v: f64) -> String {
    format!("{}cm", trimmed(format!("{:.4}", v / 1000.0)))
}

fn percent(v: f64) -> String {
    format!("{}%", trimmed(format!("{:.2}", v * 100.0)))
}

fn hex(c: Rgba) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

fn yes(v: bool) -> &'static str {
    if v { "true" } else { "false" }
}

/// A stretch of a paragraph the reader counts as one run: letters of one span, or a field.
struct Piece {
    /// The spans and links around it, the outermost first.
    stack: Vec<usize>,
    text: String,
    field: Option<String>,
    /// What shows nothing (bookmarks, notes), by the letters before it.
    marks: Vec<(usize, String)>,
}

/// The text of an element as it stands in the file.
struct Flow<'a> {
    x: &'a Xml<'a>,
    /// The paragraphs in the reader's order, each with the lists and items around it.
    ps: Vec<usize>,
    paths: Vec<Vec<(usize, usize)>>,
    pieces: Vec<Piece>,
    own: Vec<Range<usize>>,
    /// The styles of the object.
    chain: Vec<At<'a>>,
    /// An empty place for text of the outline: what is typed is an item of its list.
    outline: bool,
}

struct Walk<'a> {
    x: &'a Xml<'a>,
    pieces: Vec<Piece>,
    open: bool,
    space: bool,
    loose: Vec<String>,
}

impl Walk<'_> {
    fn put(&mut self, s: &str, stack: &[usize]) {
        if s.is_empty() {
            return;
        }
        if !self.open {
            let marks = self.loose.drain(..).map(|m| (0, m)).collect();
            self.pieces.push(Piece { stack: stack.to_vec(), text: String::new(), field: None, marks });
            self.open = true;
        }
        if let Some(p) = self.pieces.last_mut() {
            p.text.push_str(s);
        }
        self.space = false;
    }

    fn plain(&mut self, s: &str, stack: &[usize]) {
        let (mut t, mut space) = (String::new(), self.space);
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
        self.put(&t, stack);
        self.space = space;
    }

    fn go(&mut self, e: usize, stack: &mut Vec<usize>) {
        let x = self.x;
        if stack.len() > 40 || x.is_empty(e) {
            return;
        }
        let (mut at, end) = x.inner(e);
        for c in x.children(e) {
            self.plain(&unescape(x.text((at, x.range(c).0))), stack);
            at = x.range(c).1;
            match x.name(c) {
                "text:s" => self.put(&" ".repeat(x.attr(c, "text:c").and_then(|n| n.parse().ok()).unwrap_or(1usize).min(4096)), stack),
                "text:tab" => self.put("\t", stack),
                "text:line-break" => self.put(&BREAK.to_string(), stack),
                "text:span" | "text:a" => {
                    self.open = false;
                    stack.push(c);
                    self.go(c, stack);
                    stack.pop();
                    self.open = false;
                }
                "text:soft-page-break" => {}
                "office:annotation" | "office:annotation-end" | "text:bookmark" | "text:bookmark-start" | "text:bookmark-end" | "office:event-listeners" => {
                    let raw = x.whole(c).to_string();
                    match self.pieces.last_mut().filter(|_| self.open) {
                        Some(p) => p.marks.push((p.text.chars().count(), raw)),
                        None => self.loose.push(raw),
                    }
                }
                _ => {
                    let marks = self.loose.drain(..).map(|m| (0, m)).collect();
                    self.pieces.push(Piece { stack: stack.clone(), text: super::letters(x, c), field: Some(x.whole(c).into()), marks });
                    (self.open, self.space) = (false, false);
                }
            }
        }
        self.plain(&unescape(x.text((at, end))), stack);
    }
}

impl<'a> Flow<'a> {
    fn of(x: &'a Xml<'a>, e: usize, chain: Vec<At<'a>>) -> Flow<'a> {
        let mut out = Flow { x, ps: Vec::new(), paths: Vec::new(), pieces: Vec::new(), own: Vec::new(), chain, outline: false };
        out.find(e, &mut Vec::new());
        let mut w = Walk { x, pieces: Vec::new(), open: false, space: true, loose: Vec::new() };
        for p in &out.ps {
            let from = w.pieces.len();
            (w.open, w.space) = (false, true);
            w.go(*p, &mut Vec::new());
            let loose = std::mem::take(&mut w.loose);
            if let Some(l) = w.pieces[from..].last_mut() {
                let n = l.text.chars().count();
                l.marks.extend(loose.into_iter().map(|m| (n, m)));
            }
            out.own.push(from..w.pieces.len());
        }
        out.pieces = w.pieces;
        out
    }

    fn find(&mut self, e: usize, lists: &mut Vec<(usize, usize)>) {
        let x = self.x;
        for c in x.children(e) {
            match x.name(c) {
                "text:p" | "text:h" => {
                    self.ps.push(c);
                    self.paths.push(lists.clone());
                }
                "text:list" if lists.len() < 11 => {
                    for i in x.children(c) {
                        lists.push((c, i));
                        self.find(i, lists);
                        lists.pop();
                    }
                }
                "text:section" | "text:list-item" | "text:list-header" => self.find(c, lists),
                _ => {}
            }
        }
    }

    /// The outermost elements its paragraphs are in: from the first to the last.
    fn range(&self, e: usize) -> Option<(usize, usize)> {
        let x = self.x;
        let mut all = x.children(e).filter(|c| matches!(x.name(*c), "text:p" | "text:h" | "text:list" | "text:section"));
        let first = all.next()?;
        Some((x.range(first).0, x.range(all.last().unwrap_or(first)).1))
    }

    /// The letters of the body with where they come from, without any looks.
    fn bare(&self) -> Body {
        let paras = self.own.iter().enumerate().map(|(i, own)| Para {
            src: i,
            level: self.paths[i].len().saturating_sub(1).min(8) as u8,
            runs: own.clone().map(|k| Run { text: self.pieces[k].text.clone(), src: k, field: self.pieces[k].field.is_some(), ..Run::default() }).collect(),
            ..Para::default()
        });
        Body { paras: paras.collect(), ..Body::default() }
    }
}

/// A list an item is in: one of the file, or one made with this style.
#[derive(Clone, PartialEq, Debug)]
enum List {
    Old(usize),
    New(String),
}

/// Notes and bookmarks on their way into the new text.
#[derive(Default)]
struct Marks {
    /// By piece: the place in the new letters.
    left: HashMap<usize, Vec<(usize, String)>>,
    passed: HashMap<usize, usize>,
    total: HashMap<usize, usize>,
}

impl Marks {
    fn of(f: &Flow, now: &Body) -> Marks {
        let mut new: HashMap<usize, Vec<char>> = HashMap::new();
        for r in now.paras.iter().flat_map(|p| &p.runs) {
            new.entry(r.src).or_default().extend(r.text.chars());
        }
        let mut out = Marks::default();
        for (i, p) in f.pieces.iter().enumerate().filter(|p| !p.1.marks.is_empty()) {
            let old: Vec<char> = p.text.chars().collect();
            let n = new.get(&i).map_or(&[][..], Vec::as_slice);
            let a = old.iter().zip(n).take_while(|(x, y)| x == y).count();
            let z = old[a..].iter().rev().zip(n[a..].iter().rev()).take_while(|(x, y)| x == y).count();
            let to = |at: usize| if at <= a { at } else if at >= old.len() - z { at + n.len() - old.len() } else { a };
            out.left.insert(i, p.marks.iter().map(|m| (to(m.0), m.1.clone())).collect());
        }
        out.total = new.into_iter().map(|(k, v)| (k, v.len())).collect();
        out
    }

    /// Those that stand before the next letter of `piece`.
    fn due(&mut self, piece: usize) -> String {
        let at = self.passed.get(&piece).copied().unwrap_or(0);
        let Some(v) = self.left.get_mut(&piece) else { return String::new() };
        let n = v.iter().take_while(|m| m.0 <= at).count();
        v.drain(..n).map(|m| m.1).collect()
    }

    /// All of a piece whose letters are gone.
    fn orphans(&mut self, own: Range<usize>) -> String {
        own.filter(|i| self.total.get(i).copied().unwrap_or(0) == 0).filter_map(|i| self.left.remove(&i)).flatten().map(|m| m.1).collect()
    }
}

/// Letters with their spaces as elements where the file would lose them.
fn put_text(out: &mut String, s: &str, space: &mut bool) {
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            ' ' => {
                if !*space {
                    out.push(' ');
                    *space = true;
                    continue;
                }
                let mut n = 1;
                while it.next_if_eq(&' ').is_some() {
                    n += 1;
                }
                out.push_str(&if n > 1 { format!("<text:s text:c=\"{n}\"/>") } else { "<text:s/>".into() });
                *space = false;
            }
            '\t' => {
                out.push_str("<text:tab/>");
                *space = false;
            }
            BREAK | '\n' => {
                out.push_str("<text:line-break/>");
                *space = false;
            }
            c if c.is_control() => {}
            c => {
                out.push_str(&escape(c.encode_utf8(&mut [0; 4])));
                *space = false;
            }
        }
    }
}

struct Save<'a> {
    x: &'a Xml<'a>,
    s: &'a Sheets<'a>,
    parts: Parts,
    base: &'a State,
    now: &'a State,
    pics: &'a Pictures,
    unit: f64,
    full: &'a HashSet<(usize, usize)>,
    /// New automatic styles: their text without a name, and their names.
    made: HashMap<String, String>,
    styles: Vec<String>,
    /// New gradients, dashes, pictures and ends of lines for `styles.xml`.
    named: Vec<String>,
    names: HashSet<String>,
    /// The last number given out after each beginning of a name.
    last: HashMap<String, usize>,
    media: HashMap<String, String>,
    /// New files of the package with their types.
    files: Vec<(String, String)>,
    ids: usize,
    /// The master a slide stood on and the one it stands on now.
    remaster: Option<(String, String)>,
    /// Where films and sounds of objects that are not in the file come from.
    films: Option<&'a Parts>,
}

impl<'a> Save<'a> {
    fn cm(&self, v: f64) -> String {
        cm(v / self.unit)
    }

    fn pt(&self, v: f32) -> String {
        format!("{}pt", trimmed(format!("{:.2}", f64::from(v) / self.unit / PT)))
    }

    fn free(&mut self, stem: &str) -> String {
        // Those before the last one of this kind are taken.
        let from = self.last.get(stem).map_or(1, |n| n + 1);
        let n = (from..).find(|n| !self.names.contains(&format!("{stem}{n}"))).unwrap_or(1);
        self.last.insert(stem.into(), n);
        let name = format!("{stem}{n}");
        self.names.insert(name.clone());
        name
    }

    // ---------- Styles ----------

    fn put(b: &mut Bit, group: &'static str, name: &str, value: Option<&str>) {
        if name == "presentation:sound" {
            let i = b.kids().iter().position(|k| k.0 == group);
            let mut g = Bit::of(i.map_or("", |i| b.kids()[i].1.as_str()), group);
            g.set(&["presentation:sound"], &["style:background-image"], value.unwrap_or_default());
            Self::group(b, i, group, &g.done());
            return;
        }
        if let Some(inner) = name.strip_prefix("columns/") {
            let i = b.kids().iter().position(|k| k.0 == group);
            let mut g = Bit::of(i.map_or("", |i| b.kids()[i].1.as_str()), group);
            let mut c = Bit::of(g.child(&["style:columns"]).unwrap_or_default(), "style:columns");
            c.attr(inner, value);
            g.set(&["style:columns"], &["text:list-style", "style:background-image"], &c.done());
            Self::group(b, i, group, &g.done());
            return;
        }
        // Letters and paragraphs are read from their own group only.
        let strict = group == TEXT || (group == PARA && !name.starts_with("fo:border") && name != "style:writing-mode");
        let hits: Vec<usize> = b.kids().iter().enumerate().filter(|(_, k)| k.0.ends_with("-properties") && (!strict || k.0 == group) && Bit::of(&k.1, &k.0).get(name).is_some()).map(|k| k.0).collect();
        if hits.is_empty() {
            if value.is_some() {
                let i = b.kids().iter().position(|k| k.0 == group);
                let mut g = Bit::of(i.map_or("", |i| b.kids()[i].1.as_str()), group);
                g.attr(name, value);
                Self::group(b, i, group, &g.done());
            }
            return;
        }
        for (n, i) in hits.into_iter().enumerate() {
            let (k, raw) = b.kids()[i].clone();
            let mut g = Bit::of(&raw, &k);
            g.attr(name, value.filter(|_| n == 0));
            b.put(i, &g.done());
        }
    }

    fn group(b: &mut Bit, at: Option<usize>, group: &'static str, xml: &str) {
        match at {
            Some(i) => b.put(i, xml),
            None => {
                let k = GROUPS.iter().position(|g| *g == group).unwrap_or(0);
                b.set(&[group], &GROUPS[k + 1..], xml);
            }
        }
    }

    /// The name of a style that is `from` with `props`: `from` itself when they are none.
    fn derive(&mut self, family: &str, from: Option<&str>, props: &Props, parent: Option<&str>) -> Option<String> {
        if props.0.is_empty() && parent.is_none() {
            return from.map(String::from);
        }
        let at = from.and_then(|n| self.s.style(family, n, false));
        let mut b = match at.filter(|a| std::ptr::eq(a.x, self.s.content)) {
            Some(a) => Bit::of(a.x.whole(a.e), "style:style"),
            None => {
                let mut b = Bit::of("", "style:style");
                b.attr("style:family", Some(family));
                b.attr("style:parent-style-name", from.filter(|_| at.is_some()));
                b
            }
        };
        if parent.is_some() {
            b.attr("style:parent-style-name", parent);
        }
        for (g, n, v) in &props.0 {
            Self::put(&mut b, g, n, v.as_deref());
        }
        Some(self.named_style(b, "style:name", "lite"))
    }

    fn named_style(&mut self, mut b: Bit, attr: &str, stem: &str) -> String {
        b.attr(attr, None);
        let key = b.done();
        if let Some(n) = self.made.get(&key) {
            return n.clone();
        }
        let name = self.free(stem);
        b.attr(attr, Some(&name));
        self.styles.push(b.done());
        self.made.insert(key, name.clone());
        name
    }

    /// An entry of `styles.xml` (`<draw:gradient draw:name="{}" ...>`): its name.
    fn entry(&mut self, xml: &str, stem: &str) -> String {
        if let Some(n) = self.made.get(xml) {
            return n.clone();
        }
        let name = self.free(stem);
        self.named.push(xml.replacen("{}", &name, 1));
        self.made.insert(xml.into(), name.clone());
        name
    }

    fn picture(&mut self, id: &str) -> Option<String> {
        if let Some(p) = self.media.get(id) {
            return Some(p.clone());
        }
        let pic = self.pics.get(id)?;
        if let Some(to) = linked(pic) {
            return Some(if to.starts_with('/') || to.contains(":/") { to.into() } else { format!("../{to}") });
        }
        let known = self.parts.iter().find(|(n, d)| (n.starts_with("Pictures/") || n.starts_with("media/")) && **d == pic.bytes).map(|p| p.0.clone());
        let part = known.unwrap_or_else(|| {
            let ext = ext_for_mime(&pic.mime);
            let n = (1..).find(|n| !self.parts.contains_key(&format!("Pictures/lite{n}.{ext}"))).unwrap_or(1);
            let part = format!("Pictures/lite{n}.{ext}");
            self.parts.insert(part.clone(), pic.bytes.clone());
            self.files.push((part.clone(), pic.mime.clone()));
            part
        });
        self.media.insert(id.into(), part.clone());
        Some(part)
    }

    /// The opacity of a gradient, when its colors do not all have the same: the name of
    /// its own gradient. `way`: how the colors run.
    fn veil(&mut self, v: &[(f32, Rgba)], way: &str) -> Option<String> {
        let (a, b) = (v.first()?.1[3], v.last()?.1[3]);
        if v.iter().all(|s| s.1[3] == a) {
            return None;
        }
        let part = |k: u8| f64::from(k) / 255.0;
        let inner: String = v.iter().map(|s| format!("<loext:opacity-stop svg:offset=\"{}\" svg:stop-opacity=\"{}\"/>", trimmed(format!("{:.4}", s.0)), trimmed(format!("{:.4}", part(s.1[3]))))).collect();
        Some(self.entry(&format!("<draw:opacity draw:name=\"{{}}\" {way} draw:start=\"{}\" draw:end=\"{}\" draw:border=\"0%\">{inner}</draw:opacity>", percent(part(a)), percent(part(b))), "Lite_20_opacity_20_"))
    }

    fn fill(&mut self, p: &Paint, group: &'static str, out: &mut Props) {
        let mut veil = None;
        let share = |v: &[(f32, Rgba)]| v.iter().map(|s| f64::from(s.1[3])).sum::<f64>() / 255.0 / v.len().max(1) as f64;
        let stops = |v: Vec<(f32, Rgba)>| {
            let ends = [v.first(), v.last()].map(|s| s.map_or([0, 0, 0, 255], |s| s.1));
            let inner: String = if v.len() == 2 && v[0].0 == 0.0 && v[1].0 == 1.0 {
                String::new()
            } else {
                v.iter().map(|s| format!("<loext:gradient-stop svg:offset=\"{}\" loext:color-type=\"rgb\" loext:color-value=\"{}\"/>", trimmed(format!("{:.4}", s.0)), hex(s.1))).collect()
            };
            format!("draw:start-color=\"{}\" draw:end-color=\"{}\" draw:start-intensity=\"100%\" draw:end-intensity=\"100%\" draw:border=\"0%\"{}", hex(ends[0]), hex(ends[1]), if inner.is_empty() { "/>".into() } else { format!(">{inner}</draw:gradient>") })
        };
        let alpha = match p {
            Paint::None => {
                out.set(group, "draw:fill", "none");
                return;
            }
            Paint::Solid(c) => {
                out.set(group, "draw:fill", "solid");
                out.set(group, "draw:fill-color", hex(*c));
                f64::from(c[3]) / 255.0
            }
            Paint::Linear(v, a) => {
                let turn = (90.0 - f64::from(*a)).rem_euclid(360.0);
                let way = format!("draw:style=\"linear\" draw:angle=\"{}deg\"", trimmed(format!("{turn:.2}")));
                let n = self.entry(&format!("<draw:gradient draw:name=\"{{}}\" {way} {}", stops(v.clone())), "Lite_20_gradient_20_");
                veil = self.veil(v, &way);
                out.set(group, "draw:fill", "gradient");
                out.set(group, "draw:fill-gradient-name", n);
                share(v)
            }
            Paint::Radial(v) => {
                let back: Vec<(f32, Rgba)> = v.iter().rev().map(|s| (1.0 - s.0, s.1)).collect();
                let way = "draw:style=\"radial\" draw:cx=\"50%\" draw:cy=\"50%\"";
                veil = self.veil(&back, way);
                let n = self.entry(&format!("<draw:gradient draw:name=\"{{}}\" {way} {}", stops(back)), "Lite_20_gradient_20_");
                out.set(group, "draw:fill", "gradient");
                out.set(group, "draw:fill-gradient-name", n);
                share(v)
            }
            Paint::Picture { id, tile, alpha, .. } => {
                let Some(part) = self.picture(id) else {
                    out.set(group, "draw:fill", "none");
                    return;
                };
                let n = self.entry(&format!("<draw:fill-image draw:name=\"{{}}\" xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>", escape_attr(&part)), "Lite_20_picture_20_");
                out.set(group, "draw:fill", "bitmap");
                out.set(group, "draw:fill-image-name", n);
                out.set(group, "style:repeat", if tile.is_some() { "repeat" } else { "stretch" });
                if let (Some(t), Some(p)) = (tile, self.pics.get(id)) {
                    out.set(group, "draw:fill-image-width", cm(f64::from(p.width.max(1)) * 2540.0 / 96.0 * f64::from(t.0)));
                    out.set(group, "draw:fill-image-height", cm(f64::from(p.height.max(1)) * 2540.0 / 96.0 * f64::from(t.1)));
                }
                f64::from(*alpha)
            }
        };
        out.set(group, "draw:opacity", percent(alpha));
        out.set(group, "draw:opacity-name", veil.unwrap_or_default());
    }

    fn line(&mut self, base: Option<&Line>, now: Option<&Line>, out: &mut Props) {
        let Some(l) = now else {
            out.set(GRAPHIC, "draw:stroke", "none");
            return;
        };
        let differs = |f: &dyn Fn(&Line) -> bool| base.is_none_or(f);
        let width = f64::from(l.width) / self.unit;
        if differs(&|b| b.dash.is_empty() != l.dash.is_empty()) {
            out.set(GRAPHIC, "draw:stroke", if l.dash.is_empty() { "solid" } else { "dash" });
        }
        if differs(&|b| b.dash != l.dash) && !l.dash.is_empty() {
            let first = l.dash[0];
            let n = l.dash.chunks(2).take_while(|d| near(d[0], first)).count();
            let gap = l.dash.get(1).copied().unwrap_or(1.0);
            let more = l.dash.chunks(2).nth(n).map_or(String::new(), |d| format!(" draw:dots2=\"{}\" draw:dots2-length=\"{}\"", l.dash.len() / 2 - n, percent(f64::from(d[0]))));
            let xml = format!("<draw:stroke-dash draw:name=\"{{}}\" draw:style=\"{}\" draw:dots1=\"{n}\" draw:dots1-length=\"{}\"{more} draw:distance=\"{}\"/>", if l.round { "round" } else { "rect" }, percent(f64::from(first)), percent(f64::from(gap)));
            let name = self.entry(&xml, "Lite_20_dash_20_");
            out.set(GRAPHIC, "draw:stroke-dash", name);
        }
        if differs(&|b| !near(b.width, l.width)) {
            out.set(GRAPHIC, "svg:stroke-width", cm(width));
        }
        if differs(&|b| b.color != l.color) {
            out.set(GRAPHIC, "svg:stroke-color", hex(l.color));
            out.set(GRAPHIC, "svg:stroke-opacity", percent(f64::from(l.color[3]) / 255.0));
        }
        if differs(&|b| b.round != l.round) {
            out.set(GRAPHIC, "svg:stroke-linecap", if l.round { "round" } else { "butt" });
        }
        let ends = [(base.map(|b| b.head), l.head, ["draw:marker-start", "draw:marker-start-width", "draw:marker-start-center"]), (base.map(|b| b.tail), l.tail, ["draw:marker-end", "draw:marker-end-width", "draw:marker-end-center"])];
        for (was, tip, [name, wide, center]) in ends {
            if was == Some(tip) || (was.is_none() && base.is_some()) {
                continue;
            }
            let (n, view, d) = match tip.0 {
                Tip::None => {
                    out.set(GRAPHIC, name, "");
                    continue;
                }
                Tip::Triangle => ("Lite_20_triangle", "0 0 20 30", "M10 0l-10 30h20z"),
                Tip::Stealth => ("Lite_20_concave", "0 0 1131 1580", "M1013 1491l118 89-567-1580-564 1580 114-85 136-68 148-46 161-17 161 13 153 46z"),
                Tip::Diamond => ("Lite_20_diamond", "0 0 1000 1000", "M500 0l500 500-500 500-500-500z"),
                Tip::Oval => ("Lite_20_circle", "0 0 1000 1000", "M500 0c276 0 500 224 500 500s-224 500-500 500-500-224-500-500 224-500 500-500z"),
                Tip::Open => ("Lite_20_open", "0 0 1000 1000", "M500 0l500 870-130 130-370-650-370 650-130-130z"),
            };
            if self.names.insert(n.into()) {
                self.named.push(format!("<draw:marker draw:name=\"{n}\" svg:viewBox=\"{view}\" svg:d=\"{d}\"/>"));
            }
            out.set(GRAPHIC, name, n);
            out.set(GRAPHIC, wide, cm(width * f64::from(tip.1)));
            out.set(GRAPHIC, center, yes(matches!(tip.0, Tip::Oval | Tip::Diamond)));
        }
    }

    /// What the box of a text says; `boxed`: a text box, not a shape.
    fn room(&self, base: Option<&Body>, now: &Body, boxed: bool, cell: bool, out: &mut Props) {
        let differs = |f: &dyn Fn(&Body) -> bool| base.is_none_or(f);
        for (i, n) in ["fo:padding-left", "fo:padding-top", "fo:padding-right", "fo:padding-bottom"].into_iter().enumerate() {
            if differs(&|b| !near(b.inset[i], now.inset[i])) {
                out.set(GRAPHIC, n, self.cm(f64::from(now.inset[i])));
            }
        }
        if differs(&|b| b.valign != now.valign) {
            out.set(GRAPHIC, "draw:textarea-vertical-align", ["top", "middle", "bottom"][usize::from(now.valign).min(2)]);
        }
        if differs(&|b| b.turn != now.turn) {
            out.set(PARA, "style:writing-mode", match now.turn { 1 => "tb-rl", 3 => "bt-lr", _ => "lr-tb" });
        }
        if cell {
            return;
        }
        if differs(&|b| b.wrap != now.wrap) {
            if boxed {
                out.set(GRAPHIC, "draw:auto-grow-width", yes(!now.wrap));
            } else {
                out.set(GRAPHIC, "fo:wrap-option", if now.wrap { "wrap" } else { "no-wrap" });
            }
        }
        if differs(&|b| b.columns != now.columns || !near(b.gap, now.gap)) && (now.columns > 1 || base.is_some_and(|b| b.columns > 1)) {
            out.set(GRAPHIC, "columns/fo:column-count", now.columns.max(1).to_string());
            out.set(GRAPHIC, "columns/fo:column-gap", self.cm(f64::from(now.gap)));
        }
        if differs(&|b| (b.fit, b.scale, b.closer) != (now.fit, now.scale, now.closer)) {
            out.set(GRAPHIC, "draw:auto-grow-height", yes(now.fit == Fit::Grow));
            out.off(GRAPHIC, "style:shrink-to-fit");
            out.set(GRAPHIC, "draw:fit-to-size", if now.fit == Fit::Shrink { "shrink-to-fit" } else { "false" });
            if now.fit == Fit::Shrink && now.scale > 0.0 {
                out.set(GRAPHIC, "loext:fit-to-size-font-scale", percent(f64::from(now.scale)));
                out.set(GRAPHIC, "loext:fit-to-size-spacing", percent(1.0 - f64::from(now.closer)));
            }
        }
    }

    // ---------- Text ----------

    fn chars(&self, base: Option<&Chars>, now: &Chars) -> Props {
        let mut out = Props::default();
        let differs = |f: &dyn Fn(&Chars) -> bool| base.is_none_or(f);
        let mut each = |names: [&'static str; 3], v: String| names.into_iter().for_each(|n| out.set(TEXT, n, v.clone()));
        if differs(&|b| !near(b.size, now.size)) {
            each(["fo:font-size", "style:font-size-asian", "style:font-size-complex"], self.pt(now.size));
        }
        if differs(&|b| b.bold != now.bold) {
            each(["fo:font-weight", "style:font-weight-asian", "style:font-weight-complex"], if now.bold { "bold" } else { "normal" }.into());
        }
        if differs(&|b| b.italic != now.italic) {
            each(["fo:font-style", "style:font-style-asian", "style:font-style-complex"], if now.italic { "italic" } else { "normal" }.into());
        }
        if differs(&|b| b.underline != now.underline) {
            out.set(TEXT, "style:text-underline-style", if now.underline { "solid" } else { "none" });
            if now.underline {
                out.set(TEXT, "style:text-underline-width", "auto");
                out.set(TEXT, "style:text-underline-color", "font-color");
            }
        }
        if differs(&|b| b.strike != now.strike) {
            out.off(TEXT, "style:text-line-through-type");
            out.set(TEXT, "style:text-line-through-style", if now.strike { "solid" } else { "none" });
        }
        if differs(&|b| b.caps != now.caps) {
            out.set(TEXT, "fo:text-transform", if now.caps == 1 { "uppercase" } else { "none" });
            out.set(TEXT, "fo:font-variant", if now.caps == 2 { "small-caps" } else { "normal" });
        }
        if differs(&|b| !near(b.spacing, now.spacing)) {
            out.set(TEXT, "fo:letter-spacing", if near(now.spacing, 0.0) { "normal".into() } else { self.cm(f64::from(now.spacing)) });
        }
        if differs(&|b| (b.raise - now.raise).abs() > 0.001) {
            out.set(TEXT, "style:text-position", if now.raise.abs() < 0.001 { "0% 100%".into() } else { format!("{} 58%", percent(f64::from(now.raise))) });
        }
        if now.is_auto() {
            if differs(&|b| !b.is_auto()) {
                out.set(TEXT, "style:use-window-font-color", "true");
                for n in ["fo:color", "loext:opacity", "loext:theme-color", "loext:color-lum-mod", "loext:color-lum-off"] {
                    out.off(TEXT, n);
                }
            }
        } else if differs(&|b| b.color != now.color || b.is_auto()) {
            out.set(TEXT, "fo:color", hex(now.color));
            out.off(TEXT, "style:use-window-font-color");
            // A color of the theme would win over it.
            out.off(TEXT, "loext:theme-color");
            out.off(TEXT, "loext:color-lum-mod");
            out.off(TEXT, "loext:color-lum-off");
            out.set(TEXT, "loext:opacity", percent(f64::from(now.color[3]) / 255.0));
        }
        if differs(&|b| b.back != now.back) {
            out.set(TEXT, "fo:background-color", now.back.map_or("transparent".into(), hex));
        }
        if differs(&|b| b.font != now.font) && !now.font.is_empty() {
            out.off(TEXT, "style:font-name");
            out.off(TEXT, "style:font-family-generic");
            out.off(TEXT, "style:font-pitch");
            out.set(TEXT, "fo:font-family", if now.font.contains([' ', ',']) { format!("'{}'", now.font) } else { now.font.clone() });
        }
        out
    }

    /// A list style for paragraphs like `now` at `depth`, made from the one that was there,
    /// and the margin and first line the paragraphs need with it.
    fn list_style(&mut self, old: Option<(At<'a>, usize)>, was: Option<&Bullet>, now: &Para, depth: usize) -> (String, f32, f32) {
        let label = (-now.first).max(0.0);
        let space = (now.left - label).max(0.0);
        let (margin, first) = (now.left - label - space, now.first + label);
        let kept = old.and_then(|(l, d)| Some(l.x.whole(level_of(l, d)?).to_string())).filter(|_| was.zip(now.bullet.as_ref()).is_some_and(|(a, b)| a.mark == b.mark));
        let mut b = match (&now.bullet, &kept) {
            (Some(_), Some(raw)) => {
                let name = Xml::parse(raw).map(|x| x.name(0).to_string()).unwrap_or_default();
                Bit::of(raw, &name)
            }
            (Some(Bullet { mark: Mark::Count(kind, from), .. }), _) => {
                let mut b = Bit::of("", "text:list-level-style-number");
                let format = if kind.starts_with("alphaLc") { "a" } else if kind.starts_with("alphaUc") { "A" } else if kind.starts_with("romanLc") { "i" } else if kind.starts_with("romanUc") { "I" } else { "1" };
                b.attr("style:num-format", Some(format));
                let around = if kind.ends_with("ParenBoth") { ("(", ")") } else if kind.ends_with("ParenR") { ("", ")") } else if kind.ends_with("Plain") { ("", "") } else { ("", ".") };
                b.attr("style:num-prefix", Some(around.0).filter(|s| !s.is_empty()));
                b.attr("style:num-suffix", Some(around.1).filter(|s| !s.is_empty()));
                b.attr("text:start-value", Some(from.to_string().as_str()).filter(|_| *from > 1));
                b
            }
            (Some(Bullet { mark: Mark::Picture(id), size, .. }), _) if self.pics.contains_key(id) => {
                let mut b = Bit::of("", "text:list-level-style-image");
                let part = self.picture(id);
                for (n, v) in [("xlink:href", part.as_deref()), ("xlink:type", Some("simple")), ("xlink:show", Some("embed")), ("xlink:actuate", Some("onLoad"))] {
                    b.attr(n, v);
                }
                let h = if *size < 0.0 { -size } else { size * now.look_at(0).size };
                let wide = self.pics.get(id).map_or(1.0, |p| p.width.max(1) as f32 / p.height.max(1) as f32);
                let mut p = Bit::of("", "style:list-level-properties");
                p.attr("style:vertical-pos", Some("middle"));
                p.attr("style:vertical-rel", Some("line"));
                p.attr("fo:width", Some(&self.cm(f64::from(h * wide))));
                p.attr("fo:height", Some(&self.cm(f64::from(h))));
                b.set(&["style:list-level-properties"], &[TEXT], &p.done());
                b
            }
            (Some(m), _) => {
                let mut b = Bit::of("", "text:list-level-style-bullet");
                b.attr("text:bullet-char", Some(match &m.mark { Mark::Text(s) if !s.is_empty() => s, _ => "\u{2022}" }));
                b
            }
            (None, _) => {
                let mut b = Bit::of("", "text:list-level-style-number");
                b.attr("style:num-format", Some(""));
                b
            }
        };
        b.attr("text:level", Some(&depth.to_string()));
        let mut p = Bit::of(b.child(&["style:list-level-properties"]).unwrap_or_default(), "style:list-level-properties");
        for n in ["text:list-level-position-and-space-mode", "text:min-label-distance"] {
            p.attr(n, None);
        }
        p.set(&["style:list-level-label-alignment"], &[], "");
        p.attr("text:space-before", Some(&self.cm(f64::from(space))));
        p.attr("text:min-label-width", Some(&self.cm(f64::from(label))));
        b.set(&["style:list-level-properties"], &[TEXT], &p.done());
        if let Some(m) = now.bullet.as_ref().filter(|m| !matches!(m.mark, Mark::Picture(_)) && (kept.is_none() || was != Some(*m))) {
            let mut t = Bit::of(b.child(&[TEXT]).unwrap_or_default(), TEXT);
            t.attr("fo:color", m.color.map(hex).as_deref());
            t.attr("style:use-window-font-color", if m.color.is_some() { None } else { Some("true") });
            let size = if m.size < 0.0 { -m.size / now.look_at(0).size.max(1.0) } else if m.size == 0.0 { 1.0 } else { m.size };
            t.attr("fo:font-size", Some(&percent(f64::from(size))));
            if kept.is_none() && matches!(m.mark, Mark::Text(_)) {
                t.attr("fo:font-family", Some("'Liberation Sans'"));
            }
            b.set(&[TEXT], &[], &t.done());
        }
        let level = b.done();
        let mut l = old.map_or_else(|| Bit::of("", "text:list-style"), |(l, _)| Bit::of(l.x.whole(l.e), "text:list-style"));
        let depth_of = |s: &str| Xml::parse(s).filter(|x| !x.els.is_empty()).and_then(|x| x.attr(0, "text:level")?.parse::<usize>().ok()).unwrap_or(0);
        let at = l.kids().iter().position(|k| depth_of(&k.1) == depth).unwrap_or(l.kids().len());
        l.put(at, &level);
        l.attr("style:display-name", None);
        (self.named_style(l, "style:name", "liteL"), margin, first)
    }

    /// The list style around a paragraph of the file.
    fn list_at(&self, f: &Flow<'a>, path: &[(usize, usize)]) -> Option<At<'a>> {
        if path.is_empty() && !f.outline {
            return None;
        }
        path.iter().rev().find_map(|l| self.s.list(&f.x.attr(l.0, "text:style-name")?, false)).or_else(|| inner_list(&f.chain))
    }

    /// The letters of a paragraph; `whole`: with all their looks said outright.
    fn letters(&mut self, f: &Flow<'a>, base: &Body, was: Option<&Para>, now: &Para, whole: bool, once: bool, marks: &mut Marks) -> String {
        let x = f.x;
        let own = f.own.get(now.src).cloned().unwrap_or(0..0);
        let mut out = if once { marks.orphans(own.clone()) } else { String::new() };
        let looks: HashMap<usize, &Run> = base.paras.iter().flat_map(|p| &p.runs).map(|r| (r.src, r)).collect();
        // What stands around an empty paragraph's end.
        let spans = |last: Option<&Piece>| match last {
            Some(p) => p.stack.clone(),
            None => f.ps.get(now.src).map(|p| x.inside(*p).filter(|e| x.name(*e) == "text:span").collect()).unwrap_or_default(),
        };
        let mut open: Vec<(usize, String)> = Vec::new();
        let close = |out: &mut String, open: &mut Vec<(usize, String)>, to: usize| {
            while open.len() > to {
                let tag = open.pop().map(|o| o.1).unwrap_or_default();
                out.push_str(if tag.starts_with("<text:a") { "</text:a>" } else { "</text:span>" });
            }
        };
        let around = |me: &mut Self, stack: Vec<usize>, was: Option<&Chars>, look: &Chars| -> Vec<(usize, String)> {
            let mut stack = stack;
            let mut was = was.filter(|_| !whole);
            if !look.link && stack.iter().any(|e| x.name(*e) == "text:a") {
                stack.retain(|e| x.name(*e) != "text:a");
                was = None;
            }
            let mut v: Vec<(usize, String)> = stack.iter().map(|e| (*e, x.tag(*e).replace("/>", ">"))).collect();
            let props = me.chars(was, look);
            if props.0.is_empty() {
                return v;
            }
            match stack.last().filter(|e| x.name(**e) == "text:span") {
                Some(e) => {
                    let from = x.attr(*e, "text:style-name");
                    let n = me.derive("text", from.as_deref(), &props, None);
                    if let Some(l) = v.last_mut() {
                        l.1 = set_attr(&l.1, "text:style-name", n.as_deref());
                    }
                }
                None => {
                    let n = me.derive("text", None, &props, None).unwrap_or_default();
                    v.push((usize::MAX, format!("<text:span text:style-name=\"{n}\">")));
                }
            }
            v
        };
        let end = was.map(|w| &w.end);
        if now.runs.iter().all(|r| r.text.is_empty() && !r.field) {
            if whole || end != Some(&now.end) || own.is_empty() {
                let mut look = now.end.clone();
                look.link = false;
                let stack = spans(f.pieces.get(own.clone()).and_then(|p| p.last()));
                let v = around(self, stack, end, &look);
                v.iter().for_each(|s| out.push_str(&s.1));
                open = v;
                close(&mut out, &mut open, 0);
            }
            return out;
        }
        let mut space = true;
        for r in &now.runs {
            let piece = f.pieces.get(r.src).filter(|_| looks.contains_key(&r.src));
            let to = r.to.as_deref().filter(|_| piece.is_none());
            let mut v = match piece {
                Some(p) => around(self, p.stack.clone(), looks.get(&r.src).map(|r| &r.look), &r.look),
                // Typed where nothing was: like the paragraph's end.
                None if own.is_empty() => around(self, spans(None), end, &r.look),
                None => around(self, Vec::new(), None, &r.look),
            };
            if let Some(to) = to.filter(|_| !r.field && r.look.link) {
                v.insert(0, (usize::MAX - 1, format!("<text:a xlink:type=\"simple\" xlink:href=\"{}\">", escape_attr(&target(to)))));
            }
            let same = open.iter().zip(&v).take_while(|(a, b)| a == b).count();
            close(&mut out, &mut open, same);
            v[same..].iter().for_each(|s| out.push_str(&s.1));
            open = v;
            if let Some(raw) = piece.and_then(|p| p.field.as_ref()).filter(|_| r.field) {
                out.push_str(&marks.due(r.src));
                out.push_str(raw);
                space = false;
            } else if let Some(tag) = to.filter(|_| r.field).and_then(|t| Some(match t { "slidenum" => "text:page-number", "slidecount" => "text:page-count", "slidename" => "loext:page-name", "datetime" => "text:date", "time" => "text:time", _ => return None })) {
                out.push_str(&format!("<{tag}>{}</{tag}>", escape(&r.text)));
                space = false;
            } else {
                let mut some = String::new();
                for c in r.text.chars() {
                    if piece.is_some() {
                        let due = marks.due(r.src);
                        if !due.is_empty() {
                            put_text(&mut out, &std::mem::take(&mut some), &mut space);
                            out.push_str(&due);
                        }
                        *marks.passed.entry(r.src).or_insert(0) += 1;
                    }
                    some.push(c);
                }
                put_text(&mut out, &some, &mut space);
            }
            if piece.is_some() {
                out.push_str(&marks.due(r.src));
            }
        }
        close(&mut out, &mut open, 0);
        out
    }

    /// One paragraph: the lists it is in, and its element.
    #[allow(clippy::too_many_arguments)]
    fn paragraph(&mut self, f: &Flow<'a>, base: &Body, now: &Para, full: bool, used: usize, once: bool, marks: &mut Marks) -> (Vec<(List, Option<usize>)>, String) {
        let x = f.x;
        // Text typed into an empty place stands on what the place gives.
        let was = if now.src == NEW { base.paras.first().filter(|p| p.src == NEW && p.level == now.level) } else { base.paras.iter().find(|p| p.src == now.src) };
        let src = f.ps.get(now.src).copied();
        let path: &[(usize, usize)] = f.paths.get(now.src).map_or(&[], Vec::as_slice);
        let n = path.len();
        let old = || path.iter().enumerate().map(|(i, l)| (List::Old(l.0), Some(l.1).filter(|_| once || i + 1 < n))).collect::<Vec<_>>();
        if let (Some(p), false, true) = (src, full || used > 1, was == Some(now)) {
            return (old(), x.whole(p).into());
        }
        let level = was.map(|w| w.level) != Some(now.level);
        let whole = full || was.is_none() || level;
        let mut depth = if !level { n } else if n > 0 || now.level > 0 { usize::from(now.level) + 1 } else { 0 };
        if f.outline && n == 0 {
            depth = usize::from(now.level) + 1;
        }
        if now.bullet.is_some() {
            depth = depth.max(usize::from(now.level) + 1);
        }
        let from = self.list_at(f, path).map(|l| (l, n.max(1)));
        let give = from.map_or((0.0, 0.0, None), |(l, d)| room(l, d));
        let places = whole || was.is_none_or(|w| !near(w.left, now.left) || !near(w.first, now.first) || w.bullet != now.bullet);
        let mut fresh = depth > 0 && (depth != n && !(f.outline && n == 0 && !level) || was.is_none_or(|w| w.bullet != now.bullet) || (give.2.is_some() && places));
        let (space, label) = ((give.0 * self.unit) as f32, (give.1 * self.unit) as f32);
        let (mut left, mut first) = (now.left, now.first);
        if depth > 0 && !fresh && places {
            (left, first) = (now.left - space - label, now.first + label);
            // This would read as the same place said twice.
            fresh = (left - space - label).abs() < 0.5 && first < 0.0;
        }
        let lists = if fresh {
            let (name, l, i) = self.list_style(from, was.and_then(|w| w.bullet.as_ref()), now, depth);
            (left, first) = (l, i);
            vec![(List::New(name), None); depth]
        } else if n == 0 {
            vec![(List::New(String::new()), None); depth]
        } else {
            old()
        };
        let mut props = Props::default();
        let differs = |f: &dyn Fn(&Para) -> bool| whole || was.is_none_or(f);
        if differs(&|b| b.align != now.align) {
            props.set(PARA, "fo:text-align", ["left", "center", "right", "justify"][usize::from(now.align).min(3)]);
        }
        if places || fresh {
            props.set(PARA, "fo:margin-left", self.cm(f64::from(left)));
            props.set(PARA, "fo:text-indent", self.cm(f64::from(first)));
        }
        if differs(&|b| !near(b.right, now.right)) {
            props.set(PARA, "fo:margin-right", self.cm(f64::from(now.right)));
        }
        let size = now.look_at(0).size;
        let gap = |s: Space| self.cm(f64::from(match s { Space::Times(v) => v * size, Space::Exact(v) => v }));
        if differs(&|b| !space_near(b.before, now.before)) {
            props.set(PARA, "fo:margin-top", gap(now.before));
        }
        if differs(&|b| !space_near(b.after, now.after)) {
            props.set(PARA, "fo:margin-bottom", gap(now.after));
        }
        if differs(&|b| !space_near(b.line, now.line)) {
            props.set(PARA, "fo:line-height", match now.line { Space::Times(v) => percent(f64::from(v)), Space::Exact(v) => self.cm(f64::from(v)) });
        }
        let name = src.and_then(|p| x.attr(p, "text:style-name"));
        let style = self.derive("paragraph", name.as_deref(), &props, None);
        let mut tag = src.map_or("<text:p>".to_string(), |p| x.tag(p).replace("/>", ">"));
        if style.as_deref() != name.as_deref() {
            tag = set_attr(&tag, "text:style-name", style.as_deref());
        }
        if !once {
            tag = set_attr(&set_attr(&tag, "xml:id", None), "text:id", None);
        }
        let inner = self.letters(f, base, was, now, whole, once, marks);
        let close = if tag.starts_with("<text:h") { "</text:h>" } else { "</text:p>" };
        (lists, if inner.is_empty() { format!("{}/>", tag.trim_end_matches('>')) } else { format!("{tag}{inner}{close}") })
    }

    /// Paragraphs in their lists.
    fn blocks(x: &Xml, all: Vec<(Vec<(List, Option<usize>)>, String)>) -> String {
        let mut out = String::new();
        let mut open: Vec<(List, Option<usize>, bool)> = Vec::new();
        let (mut lists, mut items) = (HashSet::new(), HashSet::new());
        let end = |out: &mut String, o: &(List, Option<usize>, bool)| out.push_str(if o.2 { "</text:list-header>" } else { "</text:list-item>" });
        for (path, text) in all {
            let n = path.len();
            let same = open.iter().zip(&path).enumerate().take_while(|(i, (o, p))| o.0 == p.0 && match (&p.0, p.1) { (_, Some(k)) => o.1 == Some(k), (List::New(_), None) => i + 1 < n, _ => false }).count();
            while open.len() > same + 1 {
                if let Some(o) = open.pop() {
                    end(&mut out, &o);
                    out.push_str("</text:list>");
                }
            }
            let mut goes_on = false;
            if open.len() > same {
                goes_on = path.get(same).is_some_and(|p| p.0 == open[same].0);
                if let Some(o) = open.pop() {
                    end(&mut out, &o);
                    if !goes_on {
                        out.push_str("</text:list>");
                    }
                }
            }
            for (list, item) in path.into_iter().skip(same) {
                if !std::mem::take(&mut goes_on) {
                    match &list {
                        List::Old(l) if lists.insert(*l) => out.push_str(x.tag(*l)),
                        List::Old(l) => out.push_str(&set_attr(&set_attr(x.tag(*l), "xml:id", None), "text:continue-numbering", Some("true"))),
                        List::New(n) if n.is_empty() => out.push_str("<text:list>"),
                        List::New(n) => out.push_str(&format!("<text:list text:style-name=\"{n}\">")),
                    }
                }
                let raw = item.filter(|i| items.insert(*i));
                let head = raw.is_some_and(|i| x.name(i) == "text:list-header");
                out.push_str(raw.map_or("<text:list-item>", |i| x.tag(i)));
                open.push((list, item, head));
            }
            out.push_str(&text);
        }
        while let Some(o) = open.pop() {
            end(&mut out, &o);
            out.push_str("</text:list>");
        }
        out
    }

    /// The changes of the text in `e`. What to put there comes back when it had none.
    fn body(&mut self, f: &Flow<'a>, e: usize, base: &Body, now: &Body, full: bool, ed: &mut Edits) -> Option<String> {
        if !full && base.paras == now.paras {
            return None;
        }
        let x = f.x;
        let mut marks = Marks::of(f, now);
        let mut seen = HashSet::new();
        let mut uses: HashMap<usize, usize> = HashMap::new();
        now.paras.iter().for_each(|p| *uses.entry(p.src).or_insert(0) += 1);
        let all: Vec<_> = now.paras.iter().map(|p| self.paragraph(f, base, p, full, uses[&p.src], p.src == NEW || seen.insert(p.src), &mut marks)).collect();
        let Some((a, b)) = f.range(e) else {
            return Some(Self::blocks(x, all)).filter(|_| now.paras.len() > 1 || now.paras.iter().any(|p| !p.is_empty()) || full);
        };
        let kept = now.paras.len() == f.ps.len() && now.paras.iter().enumerate().all(|(i, p)| p.src == i) && all.iter().zip(&f.paths).all(|(a, p)| a.0.len() == p.len() && a.0.iter().zip(p).all(|(a, p)| a.0 == List::Old(p.0)));
        if kept {
            for (p, (_, s)) in f.ps.iter().zip(all) {
                if s != x.whole(*p) {
                    ed.put(x.range(*p).0, x.range(*p).1, s);
                }
            }
            return None;
        }
        // What stands between the paragraphs and is no text stays after them.
        let rest: String = x.children(e).filter(|c| x.range(*c).0 > a && x.range(*c).1 < b && !matches!(x.name(*c), "text:p" | "text:h" | "text:list" | "text:section")).map(|c| x.whole(c)).collect();
        ed.put(a, b, Self::blocks(x, all) + &rest);
        None
    }

    // ---------- Tables ----------

    fn cell_group(&self) -> &'static str {
        if self.s.content.src.contains("<loext:graphic-properties") || self.s.styles.src.contains("<loext:graphic-properties") { "loext:graphic-properties" } else { GRAPHIC }
    }

    fn cell_props(&mut self, base: Option<&Cell>, now: &Cell) -> Props {
        let mut out = Props::default();
        let group = self.cell_group();
        self.room(base.map(|b| &b.body), &now.body, true, true, &mut out);
        out.0.iter_mut().filter(|p| p.0 == GRAPHIC).for_each(|p| p.0 = group);
        if base.is_none_or(|b| b.fill != now.fill) {
            self.fill(&now.fill, group, &mut out);
        }
        for (i, n) in ["fo:border-left", "fo:border-right", "fo:border-top", "fo:border-bottom"].into_iter().enumerate() {
            if base.is_none_or(|b| b.edges[i] != now.edges[i]) {
                let v = now.edges[i].as_ref().map_or("none".into(), |l| {
                    format!("{} {} {}", self.pt(l.width), super::save_pptx::dashes(l), hex(l.color))
                });
                out.set(PARA, n, v);
            }
        }
        out
    }

    /// A cell of the file as it is now.
    #[allow(clippy::too_many_arguments)]
    fn cell(&mut self, x: &'a Xml<'a>, tc: usize, style: Option<&str>, was: &Cell, now: &Cell, full: bool, alone: bool, fresh: bool) -> String {
        let chain = self.s.chain("table-cell", style.unwrap_or("default"), false);
        let f = Flow::of(x, tc, chain);
        let mut ed = Edits::default();
        let add = self.body(&f, tc, &was.body, &now.body, full, &mut ed);
        let (a, b) = x.inner(tc);
        let mut inner = ed.outermost().apply_in(x.src, a, b).unwrap_or_else(|| x.text((a, b)).into());
        inner.push_str(&add.unwrap_or_default());
        let props = self.cell_props(Some(was).filter(|_| !full), now);
        let name = self.derive("table-cell", style, &props, None);
        let kind = if now.covered { "table:covered-table-cell" } else { "table:table-cell" };
        let own = x.name(tc);
        let mut tag = format!("<{kind}{}", &x.tag(tc)[1 + own.len()..]).trim_end_matches('>').trim_end_matches('/').to_string() + ">";
        if !props.0.is_empty() {
            tag = set_attr(&tag, "table:style-name", name.as_deref());
        }
        let many = |v: usize| (v > 1 && !now.covered).then(|| v.to_string());
        if (was.cols, was.rows, was.covered) != (now.cols, now.rows, now.covered) {
            let spans = [many(now.cols), many(now.rows)];
            // One says one when the other says more.
            let both = spans.iter().any(Option::is_some);
            for (n, v) in ["table:number-columns-spanned", "table:number-rows-spanned"].into_iter().zip(spans) {
                tag = set_attr(&tag, n, v.or(both.then(|| "1".into())).as_deref());
            }
        }
        if alone {
            tag = set_attr(&tag, "table:number-columns-repeated", None);
        }
        let out = if inner.is_empty() { format!("{}/>", tag.trim_end_matches('>')) } else { format!("{tag}{inner}</{kind}>") };
        if fresh { Self::without_ids(&out) } else { out }
    }

    fn new_cell(&mut self, q: &Cell) -> String {
        let kind = if q.covered { "table:covered-table-cell" } else { "table:table-cell" };
        let props = self.cell_props(None, q);
        let name = self.derive("table-cell", None, &props, None).unwrap_or_default();
        let mut tag = format!("<{kind} table:style-name=\"{name}\">");
        if !q.covered && (q.cols > 1 || q.rows > 1) {
            tag = set_attr(&set_attr(&tag, "table:number-columns-spanned", Some(&q.cols.max(1).to_string())), "table:number-rows-spanned", Some(&q.rows.max(1).to_string()));
        }
        format!("{tag}{}</{kind}>", self.new_text(&q.body, None, Vec::new(), false))
    }

    /// Text that is not in the file. `base`: what its place gives it.
    fn new_text(&mut self, now: &Body, base: Option<&Body>, chain: Vec<At<'a>>, outline: bool) -> String {
        let x = self.x;
        let f = Flow { x, ps: Vec::new(), paths: Vec::new(), pieces: Vec::new(), own: Vec::new(), chain, outline };
        let none = Body { paras: Vec::new(), ..Body::default() };
        let mut marks = Marks::default();
        let body = Body { paras: now.paras.iter().map(|p| Para { src: NEW, runs: p.runs.iter().map(|r| Run { src: NEW, field: r.field && r.to.is_some(), ..r.clone() }).collect(), ..p.clone() }).collect(), ..now.clone() };
        let all = body.paras.iter().map(|p| self.paragraph(&f, base.unwrap_or(&none), p, false, 1, true, &mut marks)).collect();
        Self::blocks(x, all)
    }

    fn sized(&mut self, family: &str, tag: &str, group: &'static str, name: &'static str, v: f32) -> String {
        let from = attrs(tag).find(|a| a.0 == "table:style-name").map(|a| unescape(a.1).into_owned());
        let mut p = Props::default();
        p.set(group, name, self.cm(f64::from(v)));
        if family == "table-row" {
            // Only one of the two says how high it is.
            p.off(group, if name == "style:row-height" { "style:min-row-height" } else { "style:row-height" });
        }
        let n = self.derive(family, from.as_deref(), &p, None);
        set_attr(tag, "table:style-name", n.as_deref())
    }

    fn table(&mut self, x: &'a Xml<'a>, tbl: usize, base: &Element, now: &Element, full: bool, ed: &mut Edits) {
        let (Some(was), Some(t)) = (base.more.as_ref().and_then(|m| m.table.as_ref()), now.more.as_ref().and_then(|m| m.table.as_ref())) else { return };
        let (w0, w1) = (Pptx::widths(base, was), Pptx::widths(now, t));
        let columns = was.cols.len() != t.cols.len() || was.cols.iter().zip(&t.cols).any(|(a, b)| a.1 != b.1) || w0.iter().zip(&w1).any(|(a, b)| !near(*a, *b));
        let layout = was.rows.len() != t.rows.len() || was.rows.iter().zip(&t.rows).any(|(a, b)| a.1 != b.1 || !near(a.0, b.0)) || was.cells.iter().zip(&t.cells).any(|(a, b)| a.len() != b.len() || a.iter().zip(b).any(|(a, b)| a.src != b.src));
        if !full && !columns && !layout && was.cells == t.cells {
            return;
        }
        const COLUMNS: [&str; 3] = ["table:table-columns", "table:table-header-columns", "table:table-column-group"];
        const ROWS: [&str; 3] = ["table:table-rows", "table:table-header-rows", "table:table-row-group"];
        let twice = |v: &mut dyn Iterator<Item = usize>| { let mut s = HashSet::new(); v.filter(|k| *k != NEW).any(|k| !s.insert(k)) };
        let shared = twice(&mut was.rows.iter().map(|r| r.1)) || twice(&mut was.cells.iter().flatten().map(|c| c.src));
        let column: Vec<Option<String>> = was.cols.iter().map(|c| (c.1 != NEW).then(|| x.attr(c.1, "table:default-cell-style-name").map(|v| v.into_owned())).flatten()).collect();
        let templated = x.attr(tbl, "table:template-name").is_some();
        // The style a cell of the file has, its own or that of its row or column.
        let style = |r: usize, c: usize| {
            let own = |e: usize, a: &str| (e != NEW).then(|| x.attr(e, a).map(|v| v.into_owned())).flatten();
            own(was.cells[r][c].src, "table:style-name").or_else(|| own(was.rows[r].1, "table:default-cell-style-name")).or_else(|| column.get(c).cloned().flatten()).or_else(|| (!templated).then(|| "default".to_string()).filter(|n| self.s.style("table-cell", n, false).is_some()))
        };
        let styles: Vec<Vec<Option<String>>> = (0..was.cells.len()).map(|r| (0..was.cells[r].len()).map(|c| style(r, c)).collect()).collect();
        if !columns && !layout && !shared {
            for (r, row) in t.cells.iter().enumerate() {
                for (c, q) in row.iter().enumerate() {
                    if q.src != NEW && (full || was.cells[r][c] != *q) {
                        let s = self.cell(x, q.src, styles[r][c].as_deref(), &was.cells[r][c], q, full, false, false);
                        ed.put(x.range(q.src).0, x.range(q.src).1, s);
                    }
                }
            }
            return;
        }
        // Its columns and rows are laid anew, from what there is.
        let mut out = String::new();
        for (i, c) in t.cols.iter().enumerate() {
            let tag = if c.1 == NEW { "<table:table-column/>".to_string() } else { set_attr(x.tag(c.1), "table:number-columns-repeated", None) };
            let same = c.1 != NEW && was.cols.iter().zip(&w0).any(|(w, v)| w.1 == c.1 && near(*v, w1[i]));
            let tag = if same { tag } else { self.sized("table-column", &tag, "style:table-column-properties", "style:column-width", w1[i]) };
            out.push_str(tag.trim_end_matches('>').trim_end_matches('/'));
            out.push_str("/>");
        }
        let (l0, l1) = (was.looks(), t.looks());
        let mut used = HashSet::new();
        for (r, row) in t.rows.iter().enumerate() {
            let old = was.rows.iter().find(|w| w.1 == row.1 && row.1 != NEW);
            let mut tag = if old.is_some() { set_attr(x.tag(row.1), "table:number-rows-repeated", None).replace("/>", ">") } else { "<table:table-row>".into() };
            if old.is_none_or(|w| !near(w.0, row.0)) {
                let name = old.and_then(|_| x.attr(row.1, "table:style-name")).filter(|n| { let c = self.s.chain("table-row", n, false); prop(&c, "style:row-height").is_none() && prop(&c, "style:min-row-height").is_some() });
                tag = self.sized("table-row", &tag, "style:table-row-properties", if name.is_some() { "style:min-row-height" } else { "style:row-height" }, row.0);
            }
            out.push_str(&tag);
            for (c, q) in t.cells[r].iter().enumerate() {
                let src = if q.src == NEW { q.like } else { q.src };
                // The same element may stand for many places: the nearest one.
                let from = |i: usize, j: usize| was.cells.get(i).and_then(|w| w.get(j)).is_some_and(|w| w.src == src && src != NEW);
                let place = if from(r, c) { Some((r, c)) } else { was.cells.iter().enumerate().flat_map(|(i, w)| (0..w.len()).map(move |j| (i, j))).filter(|p| from(p.0, p.1)).min_by_key(|p| p.0.abs_diff(r) + p.1.abs_diff(c)) };
                match place {
                    Some((i, j)) => {
                        let mut w = was.cells[i][j].clone();
                        if let (Some(a), Some(b)) = (l0.get(i).and_then(|l| l.get(j)), l1.get(r).and_then(|l| l.get(c))) {
                            w.restyled(a, b);
                        }
                        let first = used.insert(src);
                        // What a row or column gives its cells may not be here any more.
                        let s = self.cell(x, src, styles[i][j].as_deref(), &w, q, full, true, !first);
                        let name = styles[i][j].as_deref().filter(|_| !s.split('>').next().is_some_and(|t| t.contains(" table:style-name=")));
                        out.push_str(&name.map_or(s.clone(), |n| {
                            let end = s.find('>').map_or(s.len(), |e| e + 1);
                            set_attr(&s[..end], "table:style-name", Some(n)) + &s[end..]
                        }));
                    }
                    None => out.push_str(&self.new_cell(q)),
                }
            }
            out.push_str("</table:table-row>");
        }
        let mut own = x.children(tbl).filter(|c| matches!(x.name(*c), "table:table-column" | "table:table-row") || COLUMNS.contains(&x.name(*c)) || ROWS.contains(&x.name(*c)));
        match own.next() {
            Some(a) => {
                let b = own.last().unwrap_or(a);
                ed.put(x.range(a).0, x.range(b).1, out);
            }
            None => ed.insert(x.inner(tbl).1, out),
        }
    }

    // ---------- Objects ----------

    /// The attributes that say where a box is.
    fn spot(&self, tag: &str, b: [f64; 4], angle: f64) -> String {
        let mut tag = tag.to_string();
        let [x, y, w, h] = b.map(|v| v / self.unit);
        tag = set_attr(&set_attr(&tag, "svg:width", Some(&cm(w))), "svg:height", Some(&cm(h)));
        let turned = angle.rem_euclid(360.0).min(360.0 - angle.rem_euclid(360.0)) > 0.005;
        if !turned {
            tag = set_attr(&tag, "draw:transform", None);
            return set_attr(&set_attr(&tag, "svg:x", Some(&cm(x))), "svg:y", Some(&cm(y)));
        }
        let a = -angle.to_radians();
        let (sn, cs) = a.sin_cos();
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        let to = (cx - (cs * w / 2.0 + sn * h / 2.0), cy - (-sn * w / 2.0 + cs * h / 2.0));
        tag = set_attr(&set_attr(&tag, "svg:x", None), "svg:y", None);
        set_attr(&tag, "draw:transform", Some(&format!("rotate ({:.10}) translate ({} {})", a, cm(to.0), cm(to.1))))
    }

    fn ends(&self, tag: &str, e: &Element, angle: f64) -> String {
        let (sn, cs) = angle.to_radians().sin_cos();
        let (cx, cy) = (e.x + e.w / 2.0, e.y + e.h / 2.0);
        let turn = |x: f64, y: f64| [cx + cs * (x - cx) - sn * (y - cy), cy + sn * (x - cx) + cs * (y - cy)].map(|v| self.cm(v));
        let (a, b) = (turn(e.x, e.y), turn(e.x + e.w, e.y + e.h));
        let mut tag = set_attr(tag, "draw:transform", None);
        for (n, v) in [("svg:x1", &a[0]), ("svg:y1", &a[1]), ("svg:x2", &b[0]), ("svg:y2", &b[1])] {
            tag = set_attr(&tag, n, Some(v));
        }
        tag
    }

    /// `svg:d` in hundredths of a millimeter.
    fn drawing(&self, s: &Shape) -> String {
        let p = |v: f32| (f64::from(v) / self.unit).round() as i64;
        let mut out = String::new();
        for c in s.paths.iter().flat_map(|p| &p.cmds) {
            out.push_str(&match *c {
                Cmd::M(x, y) => format!("M{} {}", p(x), p(y)),
                Cmd::L(x, y) => format!("L{} {}", p(x), p(y)),
                Cmd::C(a, b, c, d, x, y) => format!("C{} {} {} {} {} {}", p(a), p(b), p(c), p(d), p(x), p(y)),
                Cmd::Z => "Z".into(),
            });
        }
        out
    }

    /// The file's form of a shape: the attributes and the element of a custom shape.
    fn form(&self, m: &More, w: f64, h: f64) -> String {
        // Text bent along the outline.
        let bent = if m.warp == "path" { " draw:text-path=\"true\" draw:text-path-mode=\"shape\" draw:text-path-scale=\"shape\"" } else { "" };
        let mirror = format!("{}{}{bent}", if m.flip.0 { " draw:mirror-horizontal=\"true\"" } else { "" }, if m.flip.1 { " draw:mirror-vertical=\"true\"" } else { "" });
        match &m.geo {
            Geo::Rect => return format!("<draw:enhanced-geometry svg:viewBox=\"0 0 21600 21600\"{mirror} draw:type=\"rectangle\" draw:enhanced-path=\"M 0 0 L 21600 0 21600 21600 0 21600 0 0 Z N\"/>"),
            Geo::Preset(n, _) if n == "ellipse" => return format!("<draw:enhanced-geometry svg:viewBox=\"0 0 21600 21600\" draw:glue-points=\"10800 0 3163 3163 0 10800 3163 18437 10800 21600 18437 18437 21600 10800 18437 3163\" draw:text-areas=\"3163 3163 18437 18437\"{mirror} draw:type=\"ellipse\" draw:enhanced-path=\"U 10800 10800 10800 10800 0 360 Z N\"/>"),
            _ => {}
        }
        let s = outline(m, w as f32, h as f32, self.unit);
        let p = |v: f32| (f64::from(v) / self.unit).round() as i64;
        let mut path = String::new();
        for o in &s.paths {
            for c in &o.cmds {
                path.push_str(&match *c {
                    Cmd::M(x, y) => format!("M {} {} ", p(x), p(y)),
                    Cmd::L(x, y) => format!("L {} {} ", p(x), p(y)),
                    Cmd::C(a, b, c, d, x, y) => format!("C {} {} {} {} {} {} ", p(a), p(b), p(c), p(d), p(x), p(y)),
                    Cmd::Z => "Z ".into(),
                });
            }
            if o.shade == Shade::None {
                path.push_str("F ");
            }
            if !o.stroke {
                path.push_str("S ");
            }
            path.push_str("N ");
        }
        let text = s.text.map(|t| { let v = t.map(p); format!(" draw:text-areas=\"{} {} {} {}\"", v[0], v[1], v[2], v[3]) }).unwrap_or_default();
        format!("<draw:enhanced-geometry svg:viewBox=\"0 0 {} {}\"{text}{mirror} draw:type=\"non-primitive\" draw:enhanced-path=\"{}\"/>", p(w as f32), p(h as f32), path.trim_end())
    }

    fn crop(&self, id: &str, c: [f32; 4]) -> Option<String> {
        let p = self.pics.get(id)?;
        let (dx, dy) = density(&p.bytes);
        let (w, h) = (f64::from(p.width) * 2540.0 / dx, f64::from(p.height) * 2540.0 / dy);
        let v = [f64::from(c[1]) * h, f64::from(c[2]) * w, f64::from(c[3]) * h, f64::from(c[0]) * w].map(cm);
        Some(format!("rect({}, {}, {}, {})", v[0], v[1], v[2], v[3]))
    }

    fn image(part: &str) -> String {
        format!("<draw:image xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>", escape_attr(part))
    }

    /// One object of the file as it is now.
    fn object(&mut self, x: &'a Xml<'a>, e: usize, p: &Element, q: &Element, full: bool) -> String {
        let (Some(was), Some(m)) = (p.more.clone(), q.more.clone()) else { return x.whole(e).into() };
        let own = x.name(e);
        let (mut name, mut tag) = (own.to_string(), x.tag(e).to_string());
        let mut ed = Edits::default();
        let mut add = String::new();
        let at = At { x, e };
        let chain = chain_of(self.s, at, false);
        let class = at.attr("presentation:class").is_some();

        // Where it is.
        let apart = |a: f64, b: f64| (a - b).abs() > 0.02;
        let size = apart(p.w, q.w) || apart(p.h, q.h);
        let turned = !near(was.angle, m.angle);
        let moved = size || turned || apart(p.x, q.x) || apart(p.y, q.y);
        if moved || full {
            let angle = f64::from(m.angle);
            match own {
                "draw:line" | "draw:connector" | "draw:measure" if DeckSlide::is_line(p) => {
                    tag = self.ends(&tag, q, angle);
                    if moved {
                        for n in ["draw:start-shape", "draw:end-shape", "draw:start-glue-point", "draw:end-glue-point", "svg:d", "svg:viewBox"] {
                            tag = set_attr(&tag, n, None);
                        }
                    }
                }
                "draw:connector" if !turned && moved => {
                    // Its ends and its way between them, in the new box.
                    let k = |a: f64, b: f64| if a.abs() > 1e-6 { b / a } else { 1.0 };
                    let (kx, ky) = (k(p.w, q.w), k(p.h, q.h));
                    for (n, from, to, k) in [("svg:x1", p.x, q.x, kx), ("svg:x2", p.x, q.x, kx), ("svg:y1", p.y, q.y, ky), ("svg:y2", p.y, q.y, ky)] {
                        let v = at.attr(n).and_then(|v| odp::length(&v)).unwrap_or(0.0) * self.unit;
                        tag = set_attr(&tag, n, Some(&self.cm(to + (v - from) * k)));
                    }
                    {
                        // The way is written in the page's own coordinates.
                        let mut s = outline(&m, q.w as f32, q.h as f32, self.unit);
                        let to = |x: &mut f32, y: &mut f32| (*x, *y) = (*x + q.x as f32, *y + q.y as f32);
                        for c in s.paths.iter_mut().flat_map(|p| &mut p.cmds) {
                            match c {
                                Cmd::M(x, y) | Cmd::L(x, y) => to(x, y),
                                Cmd::C(a, b, c, d, x, y) => {
                                    to(a, b);
                                    to(c, d);
                                    to(x, y);
                                }
                                Cmd::Z => {}
                            }
                        }
                        tag = set_attr(&set_attr(&tag, "svg:d", Some(&self.drawing(&s))), "svg:viewBox", Some(&format!("0 0 {} {}", (q.w / self.unit).round(), (q.h / self.unit).round())));
                    }
                    for n in ["draw:start-shape", "draw:end-shape", "draw:start-glue-point", "draw:end-glue-point"] {
                        tag = set_attr(&tag, n, None);
                    }
                }
                "draw:connector" if turned => {
                    // A turned one is no longer led from object to object.
                    name = "draw:path".into();
                    for n in ["draw:start-shape", "draw:end-shape", "draw:start-glue-point", "draw:end-glue-point", "svg:x1", "svg:x2", "svg:y1", "svg:y2", "draw:type", "draw:line-skew"] {
                        tag = set_attr(&tag, n, None);
                    }
                    let s = outline(&m, q.w as f32, q.h as f32, self.unit);
                    tag = set_attr(&set_attr(&tag, "svg:d", Some(&self.drawing(&s))), "svg:viewBox", Some(&format!("0 0 {} {}", (q.w / self.unit).round(), (q.h / self.unit).round())));
                    tag = self.spot(&tag, [q.x, q.y, q.w, q.h], angle);
                }
                "draw:connector" => {}
                _ => {
                    match at.attr("draw:transform") {
                        // Leans and scales stay when it only moves.
                        Some(t) if !size && !turned => tag = set_attr(&tag, "draw:transform", Some(&format!("{} translate ({} {})", t.trim(), self.cm(q.x - p.x), self.cm(q.y - p.y)))),
                        None if !turned && m.angle == 0.0 => {
                            for (n, a, b) in [("svg:x", p.x, q.x), ("svg:y", p.y, q.y), ("svg:width", p.w, q.w), ("svg:height", p.h, q.h)] {
                                if apart(a, b) {
                                    tag = set_attr(&tag, n, Some(&self.cm(b)));
                                }
                            }
                        }
                        _ => tag = self.spot(&tag, [q.x, q.y, q.w, q.h], angle),
                    }
                    if matches!(own, "draw:circle" | "draw:ellipse") && at.attr("svg:width").is_none() {
                        for n in ["svg:cx", "svg:cy", "svg:r", "svg:rx", "svg:ry"] {
                            tag = set_attr(&tag, n, None);
                        }
                        tag = self.spot(&tag, [q.x, q.y, q.w, q.h], angle);
                    }
                    if own == "draw:circle" && size {
                        name = "draw:ellipse".into();
                    }
                }
            }
            if class && moved {
                tag = set_attr(&tag, "presentation:user-transformed", Some("true"));
            }
        }

        // Its looks.
        let framed = own == "draw:frame";
        let picture = p.kind == "image";
        let mut props = Props::default();
        if m.fixed.is_empty() && m.table.is_none() {
            let line = DeckSlide::is_line(q);
            if was.fill != m.fill || (full && !line) {
                self.fill(&m.fill, GRAPHIC, &mut props);
            }
            if was.line != m.line || full {
                self.line(was.line.as_ref().filter(|_| !full), m.line.as_ref(), &mut props);
            }
            if let Some(b) = &m.body {
                self.room(was.body.as_ref().filter(|_| !full), b, framed, false, &mut props);
            }
            if picture && was.alpha != m.alpha {
                props.set(GRAPHIC, "draw:image-opacity", percent(f64::from(m.alpha)));
            }
            if picture && (was.crop != m.crop || p.src != q.src) {
                if let Some(c) = q.src.strip_prefix("media:").and_then(|id| self.crop(id, m.crop)) {
                    props.set(GRAPHIC, "fo:clip", c);
                }
            }
        }
        if was.flip != m.flip {
            if let Some(g) = x.child(e, "draw:enhanced-geometry") {
                let t = set_attr(x.tag(g), "draw:mirror-horizontal", m.flip.0.then_some("true"));
                ed.put(x.els[g].open.0, x.els[g].open.1, set_attr(&t, "draw:mirror-vertical", m.flip.1.then_some("true")));
            } else if picture {
                props.set(GRAPHIC, "style:mirror", match m.flip { (true, true) => "horizontal vertical", (true, _) => "horizontal", (_, true) => "vertical", _ => "none" });
            }
        }
        let (family, key) = if at.attr("presentation:style-name").is_some() { ("presentation", "presentation:style-name") } else { ("graphic", "draw:style-name") };
        let from = at.attr(key);
        // Places of another master's slide stand on its styles.
        let mut parent = None;
        let mut style = from.clone();
        if let (Some((a, b)), "presentation", Some(n)) = (&self.remaster, family, &from) {
            let other = |s: &str| s.strip_prefix(a.as_str()).and_then(|r| r.strip_prefix('-')).map(|r| format!("{b}-{r}")).filter(|s| self.s.style("presentation", s, false).is_some());
            match other(n) {
                Some(s) => style = Some(s),
                None => parent = self.s.style("presentation", n, false).and_then(|s| s.attr("style:parent-style-name")).and_then(|s| other(&s)),
            }
        }
        let new = self.derive(family, style.as_deref(), &props, parent.as_deref());
        if new != from {
            tag = set_attr(&tag, key, new.as_deref());
        }

        if p.alt != q.alt {
            let d = format!("<svg:desc>{}</svg:desc>", escape(&q.alt));
            match x.child(e, "svg:desc") {
                Some(c) => ed.put(x.range(c).0, x.range(c).1, d),
                None if x.is_empty(e) => add.push_str(&d),
                None => ed.insert(if framed { x.inner(e).1 } else { x.child(e, "svg:title").map_or(x.inner(e).0, |t| x.range(t).1) }, d),
            }
        }
        if picture && p.src != q.src {
            if let Some(part) = q.src.strip_prefix("media:").and_then(|id| self.picture(id)) {
                // The smaller copies of the old one go with it.
                for (i, c) in x.children(e).filter(|c| x.name(*c) == "draw:image").enumerate() {
                    ed.put(x.range(c).0, x.range(c).1, if i == 0 { Self::image(&part) } else { String::new() });
                }
            }
        }
        if let Some(t) = x.child(e, "table:table").filter(|_| m.table.is_some()) {
            self.table(x, t, p, q, full, &mut ed);
        }
        if let (Some(b), true) = (&m.body, m.fixed.is_empty()) {
            let none = Body { paras: Vec::new(), ..Body::default() };
            let a = was.body.as_ref().unwrap_or(&none);
            if framed {
                if let Some(c) = x.child(e, "draw:text-box") {
                    let mut f = Flow::of(x, c, chain);
                    f.outline = f.ps.is_empty() && m.holder.as_ref().is_some_and(|h| h.0 == "body");
                    let mut t = x.tag(c).to_string();
                    if apart(p.h, q.h) && x.attr(c, "fo:min-height").is_some() {
                        t = set_attr(&t, "fo:min-height", Some(&self.cm(q.h)));
                    }
                    match self.body(&f, c, a, b, full, &mut ed) {
                        Some(s) if x.is_empty(c) => ed.put(x.range(c).0, x.range(c).1, format!("{}{s}</draw:text-box>", t.replace("/>", ">"))),
                        s => {
                            if let Some(s) = s {
                                ed.insert(x.inner(c).1, s);
                            }
                            if t != x.tag(c) {
                                ed.put(x.els[c].open.0, x.els[c].open.1, t);
                            }
                        }
                    }
                }
            } else {
                let f = Flow::of(x, e, chain);
                if let Some(s) = self.body(&f, e, a, b, full, &mut ed) {
                    match x.child(e, "draw:enhanced-geometry") {
                        Some(g) => ed.insert(x.range(g).0, s),
                        None if x.is_empty(e) => add.push_str(&s),
                        None => ed.insert(x.inner(e).1, s),
                    }
                }
            }
            let (before, after) = (a.text().is_empty(), b.text().is_empty());
            if !after && at.attr("presentation:placeholder").is_some() {
                tag = set_attr(&tag, "presentation:placeholder", None);
            } else if after && !before && framed && class {
                tag = set_attr(&tag, "presentation:placeholder", Some("true"));
            }
        }
        let (a, b) = x.inner(e);
        let inner = ed.outermost().apply_in(x.src, a, b).unwrap_or_else(|| x.text((a, b)).into()) + &add;
        let open = format!("<{name}{}", &tag[1 + own.len()..]);
        let open = open.trim_end_matches('>').trim_end_matches('/');
        if inner.is_empty() { format!("{open}/>") } else { format!("{open}>{inner}</{name}>") }
    }

    /// An object that is not in the file.
    /// A chart as an object of its own: the element that shows it.
    fn chart(&mut self, c: &Chart, size: (f64, f64)) -> String {
        let name = self.free_object();
        let s = super::charts::object(c, &self.cm(size.0), &self.cm(size.1));
        self.parts.insert(format!("{name}/content.xml"), declare(&s).unwrap_or(s).into_bytes());
        self.files.push((format!("{name}/"), "application/vnd.oasis.opendocument.chart".into()));
        self.files.push((format!("{name}/content.xml"), "text/xml".into()));
        format!("<draw:object xlink:href=\"./{name}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>")
    }

    /// A name no object of the file has.
    fn free_object(&self) -> String {
        let n = (1..).find(|n| { let o = format!("Object {n}"); !self.parts.keys().any(|k| *k == o || k.starts_with(&format!("{o}/")) || *k == format!("ObjectReplacements/{o}")) && !self.files.iter().any(|f| f.0.starts_with(&o)) }).unwrap_or(1);
        format!("Object {n}")
    }

    /// What an object of another program holds, as a part or a folder of this file: the
    /// element that leads there.
    fn held(&mut self, from: &str) -> Option<String> {
        let element = |tag: &str, to: &str| format!("<draw:{tag} xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>", escape_attr(to));
        let parts = self.films?;
        let name = self.free_object();
        let data = match parts.get(from) {
            Some(d) => d.clone(),
            None => match embed::folder(parts, from) {
                Some(d) => d,
                None => return super::beyond(from).then(|| element("object", from)),
            },
        };
        let inner = embed::unstored(&data);
        if let Some((types, files)) = embed::unfolded(inner.as_deref().unwrap_or(&data), &name) {
            self.files.extend(types);
            self.parts.extend(files);
            return Some(element("object", &format!("./{name}")));
        }
        // The newer packages stand in a storage there.
        let data = if embed::is_storage(&data) { data } else { embed::stored(&data).unwrap_or(data) };
        self.files.push((name.clone(), "application/vnd.sun.star.oleobject".into()));
        self.parts.insert(name.clone(), data);
        Some(element("object-ole", &format!("./{name}")))
    }

    /// A film or a sound of the other file, in this one: where it is.
    fn brought(&mut self, from: &str) -> Option<String> {
        let name = from.rsplit(['/', '\\']).next()?;
        match self.films.and_then(|p| p.get(from)) {
            Some(data) => {
                let part = format!("Media/{name}");
                self.files.push((part.clone(), super::save_pptx::film_type(&name.rsplit_once('.').map_or("", |p| p.1).to_ascii_lowercase()).0.into()));
                self.parts.insert(part.clone(), data.clone());
                Some(part)
            }
            None => super::beyond(from).then(|| from.to_string()),
        }
    }

    /// The film or sound of an object: the element that plays it.
    fn film(&mut self, from: &str) -> Option<String> {
        let at = self.brought(from)?;
        Some(format!("<draw:plugin xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\" draw:mime-type=\"application/vnd.sun.star.media\"/>", escape_attr(&at)))
    }

    fn made(&mut self, e: &Element, look: Option<&Look>) -> String {
        let Some(m) = e.more.clone() else { return String::new() };
        let desc = if e.alt.is_empty() { String::new() } else { format!("<svg:desc>{}</svg:desc>", escape(&e.alt)) };
        let click = m.to.as_deref().map(|t| {
            let action = match t { "#next" => "next-page", "#prev" => "previous-page", "#first" => "first-page", "#last" => "last-page", "#end" => "stop", _ => "show" };
            let to = if action == "show" { format!(" xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onRequest\"", escape_attr(&target(t))) } else { String::new() };
            format!("<office:event-listeners><presentation:event-listener script:event-name=\"dom:click\" presentation:action=\"{action}\"{to}/></office:event-listeners>")
        }).unwrap_or_default();
        // Frames say it before their description, other objects after it.
        let framed_desc = format!("{click}{desc}");
        let desc = format!("{desc}{click}");
        let b = [e.x.min(e.x + e.w), e.y.min(e.y + e.h), e.w.abs(), e.h.abs()];
        let place = |me: &Self, name: &str, more: &str| me.spot(&format!("<{name}{more} draw:layer=\"layout\">"), b, f64::from(m.angle));
        if let (Some((kind, _)), Some(look)) = (&m.holder, look) {
            // A place of the layout: it says only what is its own.
            let (class, style) = match kind.as_str() { "title" => ("title", "title"), "subTitle" => ("subtitle", "subtitle"), _ => ("outline", "outline1") };
            let from = format!("{}-{style}", look.part);
            let chain = self.s.chain("presentation", &from, false);
            let base = look.holders.iter().find(|h| h.more.as_ref().is_some_and(|h| h.holder.as_ref().is_some_and(|h| h.0 == *kind))).and_then(|h| h.more.clone());
            let known = self.s.style("presentation", &from, false).is_some();
            // Without a style to stand on it says everything.
            let base = base.filter(|_| known);
            let empty = Body::default();
            let (now, was) = (m.body.as_ref().unwrap_or(&empty), base.as_ref().and_then(|b| b.body.as_ref()));
            let mut props = Props::default();
            if base.as_ref().is_none_or(|b| b.fill != m.fill) {
                self.fill(&m.fill, GRAPHIC, &mut props);
            }
            if base.as_ref().is_none_or(|b| b.line != m.line) {
                self.line(base.as_ref().and_then(|b| b.line.as_ref()), m.line.as_ref(), &mut props);
            }
            self.room(was, now, true, false, &mut props);
            if let (true, Some(p)) = (now.text().is_empty(), now.paras.first()) {
                // What will be typed there.
                let was = was.and_then(|b| b.paras.first());
                props.0.extend(self.chars(was.map(|p| &p.end), &p.end).0);
                let gap = |s: Space| self.cm(f64::from(match s { Space::Times(v) => v * p.end.size, Space::Exact(v) => v }));
                if was.is_none_or(|w| !near(w.left, p.left) || !near(w.first, p.first)) {
                    props.set(PARA, "fo:margin-left", self.cm(f64::from(p.left)));
                    props.set(PARA, "fo:text-indent", self.cm(f64::from(p.first)));
                }
                if was.is_none_or(|w| w.align != p.align) {
                    props.set(PARA, "fo:text-align", ["left", "center", "right", "justify"][usize::from(p.align).min(3)]);
                }
                if was.is_none_or(|w| !space_near(w.before, p.before)) {
                    props.set(PARA, "fo:margin-top", gap(p.before));
                }
                if was.is_none_or(|w| !space_near(w.after, p.after)) {
                    props.set(PARA, "fo:margin-bottom", gap(p.after));
                }
                if was.is_none_or(|w| !space_near(w.line, p.line)) {
                    props.set(PARA, "fo:line-height", match p.line { Space::Times(v) => percent(f64::from(v)), Space::Exact(v) => self.cm(f64::from(v)) });
                }
            }
            let name = self.derive("presentation", Some(&from).filter(|_| known).map(String::as_str), &props, None);
            let key = name.map(|n| format!(" presentation:style-name=\"{}\"", escape_attr(&n))).unwrap_or_default();
            let text = now.text();
            let tag = place(self, "draw:frame", &key);
            let tag = set_attr(&tag, "presentation:class", Some(class));
            if text.is_empty() {
                // Its bullet is in the style it stands on, or in an empty paragraph.
                let dot = |b: &Body| b.paras.first().and_then(|p| p.bullet.clone());
                let dotted = dot(now) != was.and_then(dot);
                let inner = if dotted { format!("<draw:text-box>{}</draw:text-box>", self.new_text(now, was, chain, class == "outline")) } else { "<draw:text-box/>".into() };
                return format!("{}{inner}{framed_desc}</draw:frame>", set_attr(&tag, "presentation:placeholder", Some("true")));
            }
            let inner = self.new_text(now, was, chain, class == "outline");
            return format!("{}<draw:text-box>{inner}</draw:text-box>{framed_desc}</draw:frame>", set_attr(&tag, "presentation:user-transformed", Some("true")));
        }
        let mut props = Props::default();
        let framed = matches!(e.kind.as_str(), "text" | "image" | "table");
        if m.table.is_none() {
            self.fill(&m.fill, GRAPHIC, &mut props);
            self.line(None, m.line.as_ref(), &mut props);
        }
        if let Some(b) = m.body.as_ref().filter(|_| m.table.is_none()) {
            self.room(None, b, framed, false, &mut props);
        }
        match &m.shadow {
            Some(s) => {
                props.set(GRAPHIC, "draw:shadow", "visible");
                props.set(GRAPHIC, "draw:shadow-offset-x", self.cm(f64::from(s.dx)));
                props.set(GRAPHIC, "draw:shadow-offset-y", self.cm(f64::from(s.dy)));
                props.set(GRAPHIC, "draw:shadow-color", hex(s.color));
                props.set(GRAPHIC, "draw:shadow-opacity", percent(f64::from(s.color[3]) / 255.0));
                props.set(GRAPHIC, "loext:shadow-blur", self.cm(f64::from(s.blur)));
            }
            None => props.set(GRAPHIC, "draw:shadow", "hidden"),
        }
        let id = e.src.strip_prefix("media:").filter(|_| e.kind == "image");
        if let Some(id) = id {
            props.set(GRAPHIC, "draw:image-opacity", percent(f64::from(m.alpha)));
            if m.flip != (false, false) {
                props.set(GRAPHIC, "style:mirror", match m.flip { (true, true) => "horizontal vertical", (true, _) => "horizontal", _ => "vertical" });
            }
            if m.crop != [0.0; 4] {
                if let Some(c) = self.crop(id, m.crop) {
                    props.set(GRAPHIC, "fo:clip", c);
                }
            }
        }
        let standard = Some("standard").filter(|n| self.s.style("graphic", n, false).is_some());
        let style = self.derive("graphic", standard, &props, None).unwrap_or_default();
        let key = format!(" draw:style-name=\"{style}\"");
        if let Some(t) = &m.table {
            let mut inner = String::new();
            for w in Pptx::widths(e, t) {
                inner.push_str(&self.sized("table-column", "<table:table-column/>", "style:table-column-properties", "style:column-width", w));
            }
            for (r, row) in t.rows.iter().enumerate() {
                inner.push_str(&self.sized("table-row", "<table:table-row>", "style:table-row-properties", "style:row-height", row.0));
                for q in &t.cells[r] {
                    inner.push_str(&self.new_cell(q));
                }
                inner.push_str("</table:table-row>");
            }
            let head = if e.header { " table:use-first-row-styles=\"true\"" } else { "" };
            return format!("{}<table:table{head}>{inner}</table:table>{framed_desc}</draw:frame>", place(self, "draw:frame", &key));
        }
        if let Some(c) = &m.chart {
            let object = self.chart(c, (b[2], b[3]));
            return format!("{}{object}{framed_desc}</draw:frame>", place(self, "draw:frame", &key));
        }
        if let Some(id) = id {
            let Some(part) = self.picture(id) else { return String::new() };
            let film = match (m.media.as_deref(), m.fixed.as_str()) {
                (Some(f), "media") => self.film(f),
                (Some(f), "object") => self.held(f),
                _ => None,
            }
            .unwrap_or_default();
            return format!("{}{film}{}{framed_desc}</draw:frame>", place(self, "draw:frame", &key), Self::image(&part));
        }
        let text = m.body.as_ref().map(|b| self.new_text(b, None, Vec::new(), false)).unwrap_or_default();
        if DeckSlide::is_line(e) {
            return format!("{}{desc}{text}</draw:line>", self.ends(&format!("<draw:line{key} draw:layer=\"layout\">"), e, f64::from(m.angle)));
        }
        if framed {
            return format!("{}<draw:text-box>{text}</draw:text-box>{framed_desc}</draw:frame>", place(self, "draw:frame", &key));
        }
        format!("{}{desc}{text}{}</draw:custom-shape>", place(self, "draw:custom-shape", &key), self.form(&m, e.w.abs(), e.h.abs()))
    }

    /// `text` without the names others know its elements by.
    fn without_ids(text: &str) -> String {
        const IDS: [&str; 7] = ["xml:id", "draw:id", "text:id", "draw:start-shape", "draw:end-shape", "draw:start-glue-point", "draw:end-glue-point"];
        let Some(x) = Xml::parse(text) else { return text.into() };
        let mut ed = Edits::default();
        for e in 0..x.els.len() {
            let tag = IDS.iter().fold(x.tag(e).to_string(), |t, n| set_attr(&t, n, None));
            if tag != x.tag(e) {
                ed.put(x.els[e].open.0, x.els[e].open.1, tag);
            }
        }
        ed.apply(text).unwrap_or_else(|| text.into())
    }

    /// Objects of their own (charts, formulas) for a copy of what shows them.
    fn own_objects(&mut self, text: &str) -> String {
        let Some(x) = Xml::parse(text) else { return text.into() };
        let mut to: BTreeMap<String, String> = BTreeMap::new();
        let mut ed = Edits::default();
        for e in (0..x.els.len()).filter(|e| matches!(x.name(*e), "draw:object" | "draw:object-ole" | "draw:image")) {
            let Some(href) = x.attr(e, "xlink:href") else { continue };
            let path = href.trim_start_matches("./").trim_end_matches('/').to_string();
            let name = path.rsplit('/').next().unwrap_or_default().to_string();
            let object = !path.starts_with("Pictures/") && (path.starts_with("ObjectReplacements/") || !path.contains('/'));
            if !object || name.is_empty() || !self.parts.keys().any(|k| *k == path || k.strip_prefix(&path).is_some_and(|r| r.starts_with('/'))) {
                continue;
            }
            let new = to.entry(name.clone()).or_insert_with(|| {
                let n = (1..).find(|n| { let o = format!("Object {n}"); !self.parts.keys().any(|k| *k == o || k.starts_with(&format!("{o}/")) || *k == format!("ObjectReplacements/{o}")) && !self.files.iter().any(|f| f.0.starts_with(&o)) }).unwrap_or(1);
                format!("Object {n}")
            }).clone();
            let target = format!("{}{new}", &path[..path.len() - name.len()]);
            let types = self.types();
            let all: Vec<(String, Vec<u8>)> = self.parts.iter().filter_map(|(k, d)| k.strip_prefix(&path).filter(|r| r.is_empty() || r.starts_with('/')).map(|r| (format!("{target}{r}"), d.clone()))).collect();
            self.parts.extend(all);
            for (k, t) in types {
                if let Some(r) = k.strip_prefix(&path).filter(|r| r.is_empty() || r.starts_with('/')) {
                    self.files.push((format!("{target}{r}"), t));
                }
            }
            ed.put(x.els[e].open.0, x.els[e].open.1, set_attr(x.tag(e), "xlink:href", Some(&format!("./{target}"))));
        }
        ed.apply(text).unwrap_or_else(|| text.into())
    }

    /// The files the package lists, with their types.
    fn types(&self) -> Vec<(String, String)> {
        let s = self.parts.get("META-INF/manifest.xml").map(|d| String::from_utf8_lossy(d).into_owned()).unwrap_or_default();
        let Some(x) = Xml::parse(&s) else { return Vec::new() };
        (0..x.els.len()).filter_map(|e| Some((x.attr(e, "manifest:full-path")?.into_owned(), x.attr(e, "manifest:media-type")?.into_owned()))).collect()
    }

    /// An object of the file once more, or on another slide.
    fn copy(&mut self, e: &Element, full: bool, list: &[usize]) -> Option<String> {
        let m = e.more.as_deref()?;
        let base = self.base;
        let was = base.slides.get(m.slide)?.elements.iter().find(|b| b.more.as_ref().is_some_and(|b| b.src == m.src))?;
        list.get(m.slide)?;
        let other = self.remaster.take();
        let s = self.object(self.x, m.src, was, e, full);
        self.remaster = other;
        let s = Self::without_ids(&s);
        Some(self.own_objects(&s))
    }

    // ---------- Slides ----------

    /// What a page says of itself: its ground, whether it hides, how it comes in.
    fn page_props(&mut self, was: Option<&DeckSlide>, now: &DeckSlide) -> Props {
        let mut out = Props::default();
        let (a, b) = (was.and_then(|w| w.more.clone()), now.more.clone().unwrap_or_default());
        if a.as_ref().is_none_or(|a| a.shapes != b.shapes) {
            out.set(PAGE, "presentation:background-objects-visible", yes(b.shapes));
        }
        if a.as_ref().map_or(b.ground.is_some(), |a| a.ground != b.ground) {
            match &b.ground {
                Some(g) => self.fill(g, PAGE, &mut out),
                None => out.off(PAGE, "draw:fill"),
            }
        }
        if a.is_none() {
            out.set(PAGE, "presentation:background-visible", "true");
            for (n, f) in ["presentation:display-footer", "presentation:display-date-time", "presentation:display-page-number"].into_iter().zip(&b.foot) {
                out.set(PAGE, n, yes(f.is_some()));
            }
        }
        if a.as_ref().map_or(b.hidden, |a| a.hidden != b.hidden) {
            out.set(PAGE, "presentation:visibility", if b.hidden { "hidden" } else { "visible" });
        }
        let c = change::wanted(b.change.as_deref(), &now.base.transition);
        if was.map_or("none", |w| w.base.transition.as_str()) != now.base.transition {
            for n in ["presentation:transition-style", "smil:direction", "smil:fadeColor"] {
                out.off(PAGE, n);
            }
            if c.kind.is_empty() {
                out.off(PAGE, "smil:type");
                out.off(PAGE, "smil:subtype");
                out.set(PAGE, "presentation:transition-style", "none");
            } else {
                out.set(PAGE, "presentation:transition-speed", change::speed(&c));
                out.set(PAGE, "smil:type", c.kind.as_str());
                out.set(PAGE, "smil:subtype", c.sub.as_str());
                if c.back {
                    out.set(PAGE, "smil:direction", "reverse");
                }
                if !c.color.is_empty() {
                    out.set(PAGE, "smil:fadeColor", c.color.as_str());
                }
            }
        }
        if let Some(s) = c.after.filter(|_| was.is_none()) {
            out.set(PAGE, "presentation:transition-type", "automatic");
            out.set(PAGE, "presentation:duration", change::duration(s));
        }
        out
    }

    fn master(&self, s: &DeckSlide) -> Option<String> {
        self.base.design.as_ref()?.looks.get(s.more.as_ref()?.look).map(|l| l.part.clone()).filter(|p| !p.is_empty())
    }

    /// Page `n` of the file as slide `i` has it.
    fn slide(&mut self, i: usize, n: usize, list: &[usize]) -> Option<String> {
        let x = self.x;
        let page = *list.get(n)?;
        let (base, now) = (self.base, self.now);
        let (was, s) = (base.slides.get(n)?, now.slides.get(i)?);
        let mut ed = Edits::default();
        let mut tag = x.tag(page).to_string();
        let props = self.page_props(Some(was), s);
        if !props.0.is_empty() {
            let from = x.attr(page, "draw:style-name");
            let n = self.derive("drawing-page", from.as_deref(), &props, None);
            tag = set_attr(&tag, "draw:style-name", n.as_deref());
        }
        // Programs go by the times of the change, where they are there.
        if was.base.transition != s.base.transition {
            if let Some(p) = change::filter(x, page) {
                let c = change::wanted(s.more.as_ref().and_then(|m| m.change.as_deref()), &s.base.transition);
                match x.children(p).find(|e| x.name(*e) == "anim:transitionFilter") {
                    Some(_) if c.kind.is_empty() && x.children(p).count() == 1 => ed.put(x.range(p).0, x.range(p).1, ""),
                    Some(f) => ed.put(x.range(f).0, x.range(f).1, change::odp_filter(&c)),
                    None => {}
                }
            }
        }
        let looks = |s: &DeckSlide| s.more.as_ref().map(|m| m.look);
        if looks(was) != looks(s) {
            tag = set_attr(&tag, "presentation:presentation-page-layout-name", None);
            let (a, b) = (self.master(was), self.master(s));
            if let (Some(a), Some(b)) = (a, b) {
                if a != b {
                    tag = set_attr(&tag, "draw:master-page-name", Some(&b));
                    self.remaster = Some((a, b));
                }
            }
        }
        let by: HashMap<usize, &Element> = was.elements.iter().filter_map(|e| Some((e.more.as_ref()?.src, e))).collect();
        let look = s.more.as_ref().and_then(|m| base.design.as_ref()?.looks.get(m.look));
        let mut used: HashSet<usize> = HashSet::new();
        let mut units: Vec<usize> = Vec::new();
        let mut added: Vec<(Option<usize>, String)> = Vec::new();
        for (k, e) in s.elements.iter().enumerate() {
            let Some(m) = e.more.as_deref() else { continue };
            let full = self.full.contains(&(i, k));
            if m.src != NEW && m.slide == n && by.contains_key(&m.src) && used.insert(m.src) {
                let was = by[&m.src];
                if full || was != e || (self.remaster.is_some() && x.attr(m.src, "presentation:style-name").is_some()) {
                    let t = self.object(x, m.src, was, e, full);
                    ed.put(x.range(m.src).0, x.range(m.src).1, t);
                }
                if !units.contains(&m.unit) {
                    units.push(m.unit);
                }
                continue;
            }
            let text = if m.src == NEW { None } else { self.copy(e, full, list) };
            let text = text.unwrap_or_else(|| self.made(e, look));
            added.push((units.last().copied(), text));
        }
        self.remaster = None;
        // A group goes with the last of what it holds.
        let mut off: HashSet<usize> = by.keys().copied().filter(|e| !used.contains(e)).collect();
        for e in off.clone() {
            let mut e = e;
            while matches!(x.name(x.els[e].parent), "draw:g" | "draw:a") && x.children(x.els[e].parent).filter(|c| is_shape(x, *c)).all(|c| off.contains(&c)) {
                e = x.els[e].parent;
                off.insert(e);
            }
        }
        for e in off {
            ed.put(x.range(e).0, x.range(e).1, "");
        }
        let mut last = String::new();
        if was.base.notes != s.base.notes {
            last = self.notes(page, n, &s.base.notes, &mut ed);
        }
        if x.is_empty(page) {
            let inner: String = added.iter().map(|a| a.1.as_str()).collect::<String>() + &last;
            return Some(if inner.is_empty() { tag } else { format!("{}{inner}</draw:page>", tag.replace("/>", ">")) });
        }
        ed.put(x.els[page].open.0, x.els[page].open.1, tag);
        // Before the steps and the notes.
        let head = x.children(page).find(|c| x.name(*c).starts_with("anim:") || x.name(*c) == "presentation:notes").map_or(x.inner(page).1, |c| x.range(c).0);
        let slots: Vec<usize> = x.children(page).filter(|c| units.contains(c)).collect();
        let put = |ed: &mut Edits, u: Option<usize>, t: &str| ed.insert(u.map_or(slots.first().map_or(head, |s| x.range(*s).0), |u| x.range(u).1), t);
        let (a, b) = x.range(page);
        let text = if slots == units {
            for (u, t) in &added {
                put(&mut ed, *u, t);
            }
            ed.insert(x.inner(page).1, last);
            ed.outermost().apply_in(x.src, a, b)?
        } else {
            // Another order: each place takes the object that is now there.
            let ed = ed.outermost();
            let mut moved = Edits::default();
            for (slot, u) in slots.iter().zip(&units) {
                let (a, b) = x.range(*u);
                let mut t = ed.within(a, b).apply_in(x.src, a, b)?;
                let end = t.find('>').map_or(t.len(), |e| e + 1);
                t = set_attr(&t[..end], "draw:z-index", None) + &t[end..];
                t.extend(added.iter().filter(|q| q.0 == Some(*u)).map(|q| q.1.as_str()));
                moved.put(x.range(*slot).0, x.range(*slot).1, t);
            }
            for (u, t) in added.iter().filter(|a| a.0.is_none()) {
                put(&mut moved, *u, t);
            }
            moved.insert(x.inner(page).1, last);
            let mut all = ed;
            all.append(moved);
            all.outermost().apply_in(x.src, a, b)?
        };
        Some(settled(x, page, &text))
    }

    /// The text under a page: what to add at its end when it has no place for one.
    fn notes(&mut self, page: usize, n: usize, text: &str, ed: &mut Edits) -> String {
        let x = self.x;
        if let Some((c, old)) = notes_of(x, page) {
            let f = Flow::of(x, c, Vec::new());
            let base = f.bare();
            let mut now = base.clone();
            now.retext(&super::save_pptx::broken(&base.text(), text));
            let frame = x.els[c].parent;
            // Of a place never filled only what is typed counts.
            if old.is_empty() && x.attr(frame, "presentation:placeholder").is_some() {
                let t = set_attr(x.tag(frame), "presentation:placeholder", None);
                ed.put(x.els[frame].open.0, x.els[frame].open.1, t);
            }
            let plain: String = text.split('\n').map(|l| { let mut o = String::new(); put_text(&mut o, l, &mut true); format!("<text:p>{o}</text:p>") }).collect();
            if f.ps.is_empty() {
                if x.is_empty(c) {
                    ed.put(x.range(c).0, x.range(c).1, format!("{}{plain}</draw:text-box>", x.tag(c).replace("/>", ">")));
                } else {
                    ed.insert(x.inner(c).1, plain);
                }
            } else {
                self.body(&f, c, &base, &now, false, ed);
            }
            return String::new();
        }
        if text.is_empty() {
            return String::new();
        }
        let y = self.s.styles;
        // Where the master has them.
        let master = x.attr(page, "draw:master-page-name").map(|m| m.into_owned()).unwrap_or_default();
        let all = self.new_notes(y, &master, n, text);
        match x.child(page, "presentation:notes") {
            Some(c) if !x.is_empty(c) => {
                // A page without a place for the text.
                let inner = Xml::parse(&all).and_then(|a| a.children(0).find(|c| a.name(*c) == "draw:frame").map(|c| a.whole(c).to_string())).unwrap_or_default();
                ed.insert(x.inner(c).1, inner);
                String::new()
            }
            Some(c) => {
                ed.put(x.range(c).0, x.range(c).1, all);
                String::new()
            }
            None => all,
        }
    }

    fn new_notes(&self, y: &Xml, master: &str, n: usize, text: &str) -> String {
        let notes = y.named("style:master-page").find(|m| y.attr(*m, "style:name").is_some_and(|v| v == master)).and_then(|m| y.child(m, "presentation:notes"));
        let of = |class: &str, name: &str, d: [&str; 4]| {
            let e = notes.and_then(|p| y.children(p).find(|c| y.name(*c) == name && y.attr(*c, "presentation:class").is_some_and(|v| v == class)));
            ["svg:x", "svg:y", "svg:width", "svg:height"].into_iter().zip(d).map(|(a, d)| format!(" {a}=\"{}\"", e.and_then(|e| y.attr(e, a)).map_or(d.to_string(), |v| escape_attr(&v).into_owned()))).collect::<String>()
        };
        let style = format!("{master}-notes");
        let style = if self.s.style("presentation", &style, false).is_some() { format!(" presentation:style-name=\"{}\"", escape_attr(&style)) } else { String::new() };
        let ps: String = text.split('\n').map(|l| { let mut o = String::new(); put_text(&mut o, l, &mut true); format!("<text:p>{o}</text:p>") }).collect();
        format!("<presentation:notes><draw:page-thumbnail draw:layer=\"layout\"{} draw:page-number=\"{}\" presentation:class=\"page\"/><draw:frame{style} draw:layer=\"layout\"{} presentation:class=\"notes\"><draw:text-box>{ps}</draw:text-box></draw:frame></presentation:notes>", of("page", "draw:page-thumbnail", ["3cm", "2.257cm", "14.8cm", "11.136cm"]), n + 1, of("notes", "draw:frame", ["2.1cm", "14.107cm", "16.799cm", "13.364cm"]))
    }

    /// A slide that is not in the file.
    fn new_slide(&mut self, i: usize, list: &[usize]) -> Option<String> {
        let now = self.now;
        let s = now.slides.get(i)?;
        let look = self.base.design.as_ref()?.looks.get(s.more.as_ref()?.look)?;
        let mut props = self.page_props(None, s);
        let change = change::wanted(s.more.as_ref().and_then(|m| m.change.as_deref()), &s.base.transition);
        let heard = change.sound.as_deref().and_then(|from| self.brought(from));
        if let Some(at) = &heard {
            props.set(PAGE, "presentation:sound", format!("<presentation:sound xlink:href=\"{}\" xlink:type=\"simple\" xlink:show=\"new\" xlink:actuate=\"onRequest\"/>", escape_attr(at)));
        }
        let style = self.derive("drawing-page", None, &props, None).unwrap_or_default();
        let mut shapes = String::new();
        let builds: &[Vec<(usize, Option<usize>)>] = s.more.as_ref().map_or(&[], |m| &m.builds);
        let moves = s.more.as_ref().and_then(|m| m.timing.clone());
        // What the steps act on has a name.
        let mut aims: Vec<Aim> = Vec::new();
        match &moves {
            Some(t) => timing::aims(&t.root, &mut aims),
            None => aims.extend(builds.iter().flatten().map(|b| Aim { what: b.0, para: b.1, group: false })),
        }
        aims.sort();
        aims.dedup();
        let mut ids: HashMap<Aim, String> = HashMap::new();
        let mut group = NEW;
        for (k, e) in s.elements.iter().enumerate() {
            let new = e.more.as_ref().is_none_or(|m| m.src == NEW);
            let full = self.full.contains(&(i, k));
            // A place of the layout stands by itself.
            let unit = e.more.as_ref().filter(|m| new && m.holder.is_none()).map_or(NEW, |m| m.unit);
            if unit != group {
                shapes.push_str(if group != NEW { "</draw:g>" } else { "" });
                match aims.iter().find(|a| a.group && a.what == unit) {
                    Some(a) => {
                        self.ids += 1;
                        let id = format!("liteid{}", self.ids);
                        shapes.push_str(&format!("<draw:g xml:id=\"{id}\" draw:id=\"{id}\">"));
                        ids.insert(*a, id);
                    }
                    None => shapes.push_str(if unit != NEW { "<draw:g>" } else { "" }),
                }
                group = unit;
            }
            let t = if new { None } else { self.copy(e, full, list) };
            let mut t = t.unwrap_or_else(|| self.made(e, Some(look)));
            for a in aims.iter().filter(|a| !a.group && a.what == k) {
                self.ids += 1;
                let id = format!("liteid{}", self.ids);
                if let Some(s) = marked(&t, a.para, &id) {
                    t = s;
                    ids.insert(*a, id);
                }
            }
            shapes.push_str(&t);
        }
        shapes.push_str(if group != NEW { "</draw:g>" } else { "" });
        for e in s.more.iter().flat_map(|m| &m.unseen) {
            shapes.push_str(&self.made(e, None).replacen(" draw:layer=\"layout\"", " draw:layer=\"layout\" draw:display=\"none\"", 1));
        }
        for c in s.more.iter().flat_map(|m| &m.comments) {
            let lines: String = c.text.split('\n').map(|l| format!("<text:p>{}</text:p>", escape(l))).collect();
            let date = if c.date.is_empty() { String::new() } else { format!("<dc:date>{}</dc:date>", escape(&c.date)) };
            shapes.push_str(&format!("<office:annotation svg:x=\"{}\" svg:y=\"{}\"><dc:creator>{}</dc:creator>{date}{lines}</office:annotation>", self.cm(c.x), self.cm(c.y), escape(&c.author)));
        }
        let times = match &moves {
            Some(t) => timing::odp(&t.root, &|a| ids.get(a).cloned(), &mut |from| self.brought(from)),
            None => steps(builds, &ids),
        };
        self.ids += 1;
        let id = format!("liteid{}", self.ids);
        let all = change::odp(&change, &id, heard.as_deref(), &times);
        let known = if all == times { String::new() } else { format!(" xml:id=\"{id}\" draw:id=\"{id}\"") };
        shapes.push_str(&all);
        let notes = if s.base.notes.is_empty() { String::new() } else { self.new_notes(self.s.styles, &look.part, i, &s.base.notes) };
        let name = self.free("page");
        let master = if look.part.is_empty() { String::new() } else { format!(" draw:master-page-name=\"{}\"", escape_attr(&look.part)) };
        Some(format!("<draw:page draw:name=\"{name}\" draw:style-name=\"{style}\"{master}{known}>{shapes}{notes}</draw:page>"))
    }

    /// The masters of a deck: the styles they stand on, what they need of their own, and
    /// the pages. A look is a master with places for a title and for text.
    fn masters(&mut self, d: &Design) -> (String, String, String) {
        let (mut named, mut pages) = (String::new(), String::new());
        for (i, l) in d.looks.iter().enumerate() {
            let master = format!("Master{}", i + 1);
            let place = |k: &[&str]| l.holders.iter().find(|h| h.more.as_ref().and_then(|m| m.holder.as_ref()).is_some_and(|h| k.contains(&h.0.as_str())));
            let (title, text, sub) = (place(&["title", "ctrTitle"]), place(&["body", "obj", ""]), place(&["subTitle"]));
            let plain = Element { more: Some(std::sync::Arc::new(More { body: Some(Body { paras: vec![Para { end: Chars { size: (18.0 * PT * self.unit) as f32, color: d.colors[0], font: d.fonts[1].clone(), ..Chars::default() }, ..Para::default() }], ..Body::default() }), ..More::default() })), ..Element::default() };
            let mut style = |me: &mut Self, name: String, parent: Option<String>, e: &Element, level: u8| {
                let m = e.more.clone().unwrap_or_default();
                let b = m.body.clone().unwrap_or_default();
                let mut p = Props::default();
                me.fill(&m.fill, GRAPHIC, &mut p);
                me.line(None, m.line.as_ref(), &mut p);
                me.room(None, &b, true, false, &mut p);
                let q = b.paras.first().cloned().unwrap_or_default();
                let mut look = q.end.clone();
                look.size *= [1.0, 0.9, 0.8, 0.75][usize::from(level).min(3)];
                p.0.extend(me.chars(None, &look).0);
                p.set(PARA, "fo:text-align", ["left", "center", "right", "justify"][usize::from(q.align).min(3)]);
                let mut b = Bit::of("", "style:style");
                b.attr("style:name", Some(&name));
                b.attr("style:family", Some("presentation"));
                b.attr("style:parent-style-name", parent.as_deref());
                for (g, n, v) in &p.0 {
                    Self::put(&mut b, g, n, v.as_deref());
                }
                named.push_str(&b.done());
            };
            style(self, format!("{master}-title"), None, title.unwrap_or(&plain), 0);
            style(self, format!("{master}-subtitle"), None, sub.or(text).unwrap_or(&plain), 0);
            for n in 0..9u8 {
                style(self, format!("{master}-outline{}", n + 1), (n > 0).then(|| format!("{master}-outline{n}")), text.or(sub).unwrap_or(&plain), n);
            }
            let mut p = Props::default();
            self.fill(if l.ground == Paint::None { &Paint::Solid([255; 4]) } else { &l.ground }, PAGE, &mut p);
            p.set(PAGE, "draw:background-size", "border");
            let page = self.derive("drawing-page", None, &p, None).unwrap_or_default();
            let mut shapes: String = l.shapes.iter().map(|e| self.made(e, None).replace("draw:layer=\"layout\"", "draw:layer=\"backgroundobjects\"")).collect();
            for (class, key, e) in [("title", "title", title), ("outline", "outline1", text.or(sub))] {
                let Some(e) = e else { continue };
                let tag = format!("<draw:frame presentation:style-name=\"{master}-{key}\" draw:layer=\"backgroundobjects\" presentation:class=\"{class}\" presentation:placeholder=\"true\">");
                shapes.push_str(&self.spot(&tag, [e.x, e.y, e.w, e.h], 0.0));
                shapes.push_str("<draw:text-box/></draw:frame>");
            }
            let name = l.name.split('\u{1f}').next().unwrap_or_default();
            pages.push_str(&format!("<style:master-page style:name=\"{master}\" style:display-name=\"{}\" style:page-layout-name=\"PM1\" draw:style-name=\"{page}\">{shapes}</style:master-page>", escape_attr(if name.is_empty() { &master } else { name })));
        }
        let own = std::mem::take(&mut self.styles).concat();
        (named, own, pages)
    }

    /// A page once more: names and ids of its own.
    fn page_copy(&mut self, text: &str) -> Option<String> {
        let text = self.own_objects(text);
        let x = Xml::parse(&text)?;
        const IDS: [&str; 4] = ["xml:id", "draw:id", "text:id", "form:id"];
        const REFS: [&str; 5] = ["smil:targetElement", "anim:targetElement", "draw:start-shape", "draw:end-shape", "draw:control"];
        let mut new: HashMap<String, String> = HashMap::new();
        for e in 0..x.els.len() {
            for (_, v, _) in attrs(x.tag(e)).filter(|a| IDS.contains(&a.0)) {
                let n = &mut self.ids;
                new.entry(unescape(v).into_owned()).or_insert_with(|| {
                    *n += 1;
                    format!("liteid{n}")
                });
            }
        }
        let mut ed = Edits::default();
        for e in 0..x.els.len() {
            let mut tag = x.tag(e).to_string();
            for (k, v, _) in attrs(x.tag(e)).filter(|a| IDS.contains(&a.0) || REFS.contains(&a.0)) {
                if let Some(n) = new.get(&*unescape(v)) {
                    tag = set_attr(&tag, k, Some(n));
                }
            }
            // What waits for something on the page, or for the page itself.
            for k in ["smil:begin", "smil:end"] {
                let v = x.attr(e, k).unwrap_or_default();
                if let Some(n) = v.split_once('.').and_then(|(id, event)| Some(format!("{}.{event}", new.get(id)?))) {
                    tag = set_attr(&tag, k, Some(&n));
                }
            }
            if e == 0 {
                let name = self.free("page");
                tag = set_attr(&tag, "draw:name", Some(&name));
            }
            if tag != x.tag(e) {
                ed.put(x.els[e].open.0, x.els[e].open.1, tag);
            }
        }
        ed.apply(&text)
    }

    fn all(mut self) -> Option<Parts> {
        let x = self.x;
        let list = pages(x);
        let (base, now) = (self.base, self.now);
        let mut taken = HashSet::new();
        let mut out: Vec<(Option<usize>, String)> = Vec::new();
        for (i, s) in now.slides.iter().enumerate() {
            let n = s.more.as_ref().map(|m| m.src).filter(|n| *n < list.len() && *n < base.slides.len());
            let text = match n {
                Some(n) if base.slides[n] == *s && !self.full.iter().any(|f| f.0 == i) => x.whole(list[n]).to_string(),
                Some(n) => self.slide(i, n, &list)?,
                None => self.new_slide(i, &list)?,
            };
            match n {
                Some(n) if taken.insert(n) => out.push((Some(n), text)),
                Some(_) => out.push((None, self.page_copy(&text)?)),
                None => out.push((None, text)),
            }
        }
        let body = x.child(0, "office:body").and_then(|b| x.child(b, "office:presentation"))?;
        let mut ed = Edits::default();
        if out.len() == list.len() && out.iter().enumerate().all(|(i, p)| p.0 == Some(i)) {
            for (p, (_, s)) in list.iter().zip(&out) {
                if s != x.whole(*p) {
                    ed.put(x.range(*p).0, x.range(*p).1, s.as_str());
                }
            }
        } else {
            let all: String = out.iter().enumerate().map(|(i, p)| if p.0 == Some(i) { p.1.clone() } else { numbered(&p.1, i) }).collect();
            match (list.first(), list.last()) {
                (Some(a), Some(b)) => ed.put(x.range(*a).0, x.range(*b).1, all),
                _ => ed.insert(x.child(body, "presentation:settings").map_or(x.inner(body).1, |c| x.range(c).0), all),
            }
        }
        // Shows of chosen slides lose the ones that are gone.
        let gone: HashSet<String> = (0..list.len()).filter(|n| !taken.contains(n)).filter_map(|n| x.attr(list[n], "draw:name")).map(|n| n.into_owned()).collect();
        for e in x.named("presentation:show").filter(|_| !gone.is_empty()) {
            let Some(v) = x.attr(e, "presentation:pages") else { continue };
            let left: Vec<&str> = v.split(',').filter(|p| !gone.contains(p.trim())).collect();
            if left.len() < v.split(',').count() {
                ed.put(x.els[e].open.0, x.els[e].open.1, set_attr(x.tag(e), "presentation:pages", Some(&left.join(","))));
            }
        }
        let styles: String = std::mem::take(&mut self.styles).concat();
        if !styles.is_empty() {
            match x.child(0, "office:automatic-styles") {
                Some(a) if !x.is_empty(a) => ed.insert(x.inner(a).1, styles),
                Some(a) => ed.put(x.range(a).0, x.range(a).1, format!("<office:automatic-styles>{styles}</office:automatic-styles>")),
                None => ed.insert(x.range(x.child(0, "office:body")?).0, format!("<office:automatic-styles>{styles}</office:automatic-styles>")),
            }
        }
        let content = declare(&ed.outermost().apply(x.src)?)?;
        let y = self.s.styles;
        if !self.named.is_empty() {
            let c = y.child(0, "office:styles")?;
            let named = self.named.concat();
            let s = if y.is_empty(c) { format!("{}<office:styles>{named}</office:styles>{}", &y.src[..y.range(c).0], &y.src[y.range(c).1..]) } else { format!("{}{named}{}", &y.src[..y.inner(c).0], &y.src[y.inner(c).0..]) };
            self.parts.insert("styles.xml".into(), declare(&s)?.into_bytes());
        }
        // Pictures and objects nothing shows any more.
        let refs = |s: &str| Xml::parse(s).map(|x| (0..x.els.len()).filter_map(|e| x.attr(e, "xlink:href")).map(|h| h.trim_start_matches("./").trim_end_matches('/').to_string()).collect::<HashSet<_>>()).unwrap_or_default();
        let (before, after, common) = (refs(x.src), refs(&content), refs(y.src));
        let lost: Vec<String> = before.into_iter().filter(|p| !after.contains(p) && !common.contains(p) && !p.is_empty() && !p.contains(':') && !p.starts_with('#')).collect();
        let dead = |k: &str| lost.iter().any(|p| k == p || k.strip_prefix(p.as_str()).is_some_and(|r| r.starts_with('/')));
        self.parts.retain(|k, _| !dead(k));
        if let Some(m) = self.parts.get("META-INF/manifest.xml").and_then(|d| String::from_utf8(d.clone()).ok()) {
            let mut s = m.clone();
            if let Some(q) = Xml::parse(&m).filter(|_| !lost.is_empty()) {
                let mut ed = Edits::default();
                for e in (0..q.els.len()).filter(|e| q.attr(*e, "manifest:full-path").is_some_and(|p| dead(p.trim_end_matches('/')))) {
                    ed.put(q.range(e).0, q.range(e).1, "");
                }
                s = ed.apply(&m)?;
            }
            let s = if self.files.is_empty() { s.into_bytes() } else { keep::manifest_add(s.as_bytes(), &self.files)? };
            self.parts.insert("META-INF/manifest.xml".into(), s);
        }
        self.parts.insert(MAIN.into(), content.into_bytes());
        Some(self.parts)
    }
}

/// A page with the picture of itself on its notes counted anew.
fn numbered(text: &str, i: usize) -> String {
    let Some(x) = Xml::parse(text) else { return text.into() };
    let mut ed = Edits::default();
    for e in x.named("draw:page-thumbnail") {
        if x.attr(e, "draw:page-number").is_some() {
            ed.put(x.els[e].open.0, x.els[e].open.1, set_attr(x.tag(e), "draw:page-number", Some(&(i + 1).to_string())));
        }
    }
    ed.apply(text).unwrap_or_else(|| text.into())
}

/// The new text of a page without the steps and the ends of connectors that led to what
/// is gone from it.
fn settled(old: &Xml, page: usize, text: &str) -> String {
    const IDS: [&str; 3] = ["xml:id", "draw:id", "text:id"];
    let Some(x) = Xml::parse(text) else { return text.into() };
    let ids = |x: &Xml, r: Range<usize>| r.flat_map(|e| IDS.iter().filter_map(|n| x.attr(e, n)).map(|v| v.into_owned()).collect::<Vec<_>>()).collect::<HashSet<String>>();
    let now = ids(&x, 0..x.els.len());
    let dead: HashSet<String> = ids(old, old.inside(page)).into_iter().filter(|i| !now.contains(i)).collect();
    if dead.is_empty() {
        return text.into();
    }
    let mut ed = Edits::default();
    for e in x.named("draw:connector") {
        let mut tag = x.tag(e).to_string();
        for (n, g) in [("draw:start-shape", "draw:start-glue-point"), ("draw:end-shape", "draw:end-glue-point")] {
            if x.attr(e, n).is_some_and(|v| dead.contains(&*v)) {
                tag = set_attr(&set_attr(&tag, n, None), g, None);
            }
        }
        if tag != x.tag(e) {
            ed.put(x.els[e].open.0, x.els[e].open.1, tag);
        }
    }
    let holds = |e: usize| matches!(x.name(e), "anim:par" | "anim:seq" | "anim:iterate");
    let mut out: HashSet<usize> = HashSet::new();
    for t in (0..x.els.len()).filter(|e| x.name(*e).starts_with("anim:")) {
        if !["smil:targetElement", "anim:targetElement"].iter().any(|n| x.attr(t, n).is_some_and(|v| dead.contains(&*v))) {
            continue;
        }
        // Up to the whole effect.
        let mut e = t;
        while x.attr(e, "presentation:preset-class").is_none() && holds(x.els[e].parent) && x.attr(x.els[e].parent, "presentation:node-type").is_none_or(|n| !matches!(&*n, "main-sequence" | "timing-root" | "interactive-sequence")) {
            e = x.els[e].parent;
        }
        out.insert(if x.attr(e, "presentation:preset-class").is_some() { e } else { t });
    }
    loop {
        let more: Vec<usize> = (0..x.els.len()).filter(|e| holds(*e) && !out.contains(e) && x.children(*e).next().is_some() && x.children(*e).all(|c| out.contains(&c))).collect();
        if more.is_empty() {
            break;
        }
        out.extend(more);
    }
    out.iter().for_each(|e| ed.put(x.range(*e).0, x.range(*e).1, ""));
    ed.outermost().apply(text).unwrap_or_else(|| text.into())
}

/// An empty .odp with the design of `st`, whose units are those of an .odp already.
pub fn template(st: &State, pics: &Pictures, title: &str, films: &Parts) -> Option<Parts> {
    let d = st.design.as_deref()?;
    let content = "<office:document-content office:version=\"1.3\"><office:automatic-styles></office:automatic-styles><office:body><office:presentation></office:presentation></office:body></office:document-content>";
    let bare = "<office:document-styles office:version=\"1.3\"><office:styles></office:styles></office:document-styles>";
    let (x, y) = (Xml::parse(content)?, Xml::parse(bare)?);
    let sheets = Sheets::new(&x, &y);
    let empty = State { theme: st.theme.clone(), slides: Vec::new(), design: st.design.clone() };
    let full = HashSet::new();
    let kind = "application/vnd.oasis.opendocument.presentation";
    let entry = |n: &str, t: &str| format!("<manifest:file-entry manifest:full-path=\"{n}\" manifest:media-type=\"{t}\"/>");
    let manifest = format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.3\">{}{}{}{}</manifest:manifest>", entry("/", kind), entry(MAIN, "text/xml"), entry("styles.xml", "text/xml"), entry("meta.xml", "text/xml"));
    let head = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
    let meta = declare(&format!("{head}<office:document-meta office:version=\"1.3\"><office:meta><meta:generator>Lite Impress</meta:generator><dc:title>{}</dc:title></office:meta></office:document-meta>", escape(title)))?;
    let parts: Parts = [("mimetype", kind.to_string()), (MAIN, format!("{head}{}", declare(content)?)), ("meta.xml", meta)].into_iter().map(|(n, s)| (n.to_string(), s.into_bytes())).collect();
    let mut s = Save { x: &x, s: &sheets, parts, base: &empty, now: &empty, pics, unit: d.unit, full: &full, made: HashMap::new(), styles: Vec::new(), named: Vec::new(), names: HashSet::new(), last: HashMap::new(), media: HashMap::new(), files: Vec::new(), ids: 0, remaster: None, films: Some(films) };
    let (named, own, pages) = s.masters(d);
    let entries = s.named.concat();
    let (w, h) = (cm(640.0 / d.unit), cm(d.height / d.unit));
    let side = if d.height > 640.0 { "portrait" } else { "landscape" };
    let layers: String = ["layout", "background", "backgroundobjects", "controls", "measurelines"].iter().map(|n| format!("<draw:layer draw:name=\"{n}\"/>")).collect();
    let styles = format!("{head}<office:document-styles office:version=\"1.3\"><office:styles>{entries}<style:style style:name=\"standard\" style:family=\"graphic\"><style:graphic-properties draw:stroke=\"none\" draw:fill=\"none\"/></style:style>{named}</office:styles><office:automatic-styles><style:page-layout style:name=\"PM1\"><style:page-layout-properties fo:margin-top=\"0cm\" fo:margin-bottom=\"0cm\" fo:margin-left=\"0cm\" fo:margin-right=\"0cm\" fo:page-width=\"{w}\" fo:page-height=\"{h}\" style:print-orientation=\"{side}\"/></style:page-layout>{own}</office:automatic-styles><office:master-styles><draw:layer-set>{layers}</draw:layer-set>{pages}</office:master-styles></office:document-styles>");
    let manifest = keep::manifest_add(manifest.as_bytes(), &s.files)?;
    let mut parts = s.parts;
    parts.insert("styles.xml".into(), declare(&styles)?.into_bytes());
    parts.insert("META-INF/manifest.xml".into(), manifest);
    Some(parts)
}

/// An address as an .odp writes it: slides go by the names new pages get.
fn target(to: &str) -> String {
    to.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()).map_or_else(|| to.to_string(), |n| format!("#page{}", n + 1))
}

/// The object `text` with the name `id` for a step to find it by, or its paragraph `part`.
fn marked(text: &str, part: Option<usize>, id: &str) -> Option<String> {
    let x = Xml::parse(text)?;
    let e = match part {
        None => 0,
        Some(n) => x.inside(0).filter(|e| matches!(x.name(*e), "text:p" | "text:h")).nth(n)?,
    };
    let tag = set_attr(&set_attr(x.tag(e), "xml:id", Some(id)), if part.is_some() { "text:id" } else { "draw:id" }, Some(id));
    let mut ed = Edits::default();
    ed.put(x.els[e].open.0, x.els[e].open.1, tag);
    ed.apply(text)
}

/// The steps of a new page: each click shows what it brings in.
fn steps(builds: &[Vec<(usize, Option<usize>)>], ids: &HashMap<Aim, String>) -> String {
    let mut out = String::new();
    for b in builds {
        let mut inner = String::new();
        for id in b.iter().filter_map(|b| ids.get(&Aim { what: b.0, para: b.1, group: false })) {
            let how = if inner.is_empty() { "on-click" } else { "with-previous" };
            inner.push_str(&format!("<anim:par smil:begin=\"0s\" smil:fill=\"hold\" presentation:node-type=\"{how}\" presentation:preset-class=\"entrance\" presentation:preset-id=\"ooo-entrance-appear\"><anim:set smil:begin=\"0s\" smil:dur=\"0.001s\" smil:fill=\"hold\" smil:targetElement=\"{id}\" smil:attributeName=\"visibility\" smil:to=\"visible\"/></anim:par>"));
        }
        if !inner.is_empty() {
            out.push_str(&format!("<anim:par smil:begin=\"next\" smil:fill=\"hold\"><anim:par smil:begin=\"0s\" smil:fill=\"hold\">{inner}</anim:par></anim:par>"));
        }
    }
    if out.is_empty() { out } else { format!("<anim:par presentation:node-type=\"timing-root\"><anim:seq presentation:node-type=\"main-sequence\">{out}</anim:seq></anim:par>") }
}

/// The file with the changes of `now`, and what did not come back as it is in `now`.
pub fn save(file: &[u8], old: &Parts, base: &State, now: &State, pics: &Pictures) -> Result<(Vec<u8>, Vec<(usize, usize, String)>), String> {
    save_with(file, old, base, now, pics, None)
}

/// The same, with the package the films of new objects are in.
pub fn save_with(file: &[u8], old: &Parts, base: &State, now: &State, pics: &Pictures, films: Option<&Parts>) -> Result<(Vec<u8>, Vec<(usize, usize, String)>), String> {
    if base.slides == now.slides {
        return Ok((file.to_vec(), Vec::new()));
    }
    let fail = || "the presentation could not be put together".to_string();
    let text = |n: &str| old.get(n).and_then(|d| std::str::from_utf8(d).ok()).map(|s| s.trim_start_matches('\u{feff}'));
    let content = text(MAIN).and_then(Xml::parse).ok_or_else(fail)?;
    let styles = text("styles.xml").and_then(Xml::parse).or_else(|| Xml::parse("<office:document-styles><office:styles/></office:document-styles>")).ok_or_else(fail)?;
    let sheets = Sheets::new(&content, &styles);
    let mut names = HashSet::new();
    for x in [&content, &styles] {
        for e in 0..x.els.len() {
            names.extend(attrs(x.tag(e)).filter(|a| matches!(a.0, "style:name" | "draw:name")).map(|a| unescape(a.1).into_owned()));
        }
    }
    let ids = content.src.matches("\"liteid").count();
    let unit = base.design.as_ref().map_or(1.0, |d| d.unit);
    let mut full = HashSet::new();
    let mut last = None;
    for _ in 0..2 {
        let s = Save { x: &content, s: &sheets, parts: old.clone(), base, now, pics, unit, full: &full, made: HashMap::new(), styles: Vec::new(), named: Vec::new(), names: names.clone(), last: HashMap::new(), media: HashMap::new(), files: Vec::new(), ids: ids * 1000, remaster: None, films };
        let parts = s.all().ok_or_else(fail)?;
        let mut back = Pictures::new();
        let r = odp::read(&parts, &mut back).ok_or_else(fail)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spaces_in_a_row_are_elements() {
        let mut out = String::new();
        let mut space = true;
        put_text(&mut out, " a  b &\tc", &mut space);
        put_text(&mut out, " ", &mut space);
        put_text(&mut out, "  d\u{b}", &mut space);
        assert_eq!(out, "<text:s/>a <text:s/>b &amp;<text:tab/>c <text:s text:c=\"2\"/>d<text:line-break/>");
    }

    #[test]
    fn lengths() {
        assert_eq!(cm(2540.0), "2.54cm");
        assert_eq!(cm(-0.01), "0cm");
        assert_eq!(cm(1000.0), "1cm");
        assert_eq!(percent(0.9234), "92.34%");
        assert_eq!(percent(1.0), "100%");
    }

    #[test]
    fn marks_go_with_their_letters() {
        let s = "<b><text:p>one <text:bookmark text:name=\"m\"/>two<text:span>x</text:span></text:p></b>";
        let x = Xml::parse(s).unwrap();
        let f = Flow::of(&x, 0, Vec::new());
        assert_eq!(f.pieces.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), ["one two", "x"]);
        let mut now = f.bare();
        now.retext("one and two");
        let mut m = Marks::of(&f, &now);
        // Where the letters around it still meet.
        assert_eq!(m.left[&0][0].0, 4);
        m.passed.insert(0, 4);
        assert_eq!(m.due(0), "<text:bookmark text:name=\"m\"/>");
    }

    #[test]
    fn steps_go_with_their_object() {
        let old = "<draw:page><a xml:id=\"a\"/><b xml:id=\"b\"/></draw:page>";
        let step = |t: &str| format!("<anim:par><anim:par presentation:preset-class=\"entrance\"><anim:set smil:targetElement=\"{t}\"/></anim:par></anim:par>");
        let page = |a: &str, steps: String| format!("<draw:page>{a}<b xml:id=\"b\"/><anim:par presentation:node-type=\"timing-root\"><anim:seq presentation:node-type=\"main-sequence\">{steps}</anim:seq></anim:par></draw:page>");
        let x = Xml::parse(old).unwrap();
        assert_eq!(settled(&x, 0, &page("", step("a") + &step("b"))), page("", step("b")));
        let all = settled(&x, 0, &page("", step("a")));
        assert_eq!(all, "<draw:page><b xml:id=\"b\"/></draw:page>");
    }
}
