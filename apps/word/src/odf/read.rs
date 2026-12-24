//! An .odt as a WordCraft document, with the place of every letter in the file.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use lite_office::xml::{chars, unescape, Xml, NONE};
use wordcraft_doc::numbering::{AbstractNum, Level, LevelSuffix, Num};
use wordcraft_doc::para::{Anchor, Float, FloatAlign, GroupChild, InlineObject, NoteKind, Paragraph, ShapeKind, Wrap, LINE_BREAK, OBJ};
use wordcraft_doc::props::{Align, CharProps, NumRef, ParaProps, RowProps, TableProps, TextColor, Underline, VAlign, VMerge};
use wordcraft_doc::section::{HeaderSet, Columns, NumFormat, SectionProps, SectionStart};
use wordcraft_doc::styles::{Style, StyleKind};
use wordcraft_doc::table::{Cell, Row, Table};
use wordcraft_doc::{Block, Blocks, Comment, Document, PartKind, Revision, RevisionKind, Run, StyleSheet};

use super::drawing;
use super::props::{self, length, Attrs};

pub type Parts = BTreeMap<String, Vec<u8>>;

pub const CONTENT: &str = "content.xml";
pub const STYLES: &str = "styles.xml";

/// A letter or object of the text in the file.
#[derive(Clone, Debug, PartialEq)]
pub struct Atom {
    pub from: usize,
    pub to: usize,
    /// Its place in the paragraph's text, in bytes.
    pub off: usize,
    pub len: usize,
    /// The element around it; `text`: letters in it, where more can go.
    pub parent: usize,
    pub text: bool,
}

/// Where a paragraph is.
#[derive(Clone, Debug)]
pub struct Place {
    pub part: &'static str,
    pub el: usize,
    pub atoms: Vec<Atom>,
}

pub struct Read {
    pub doc: Document,
    /// By the paragraph's revision number.
    pub places: HashMap<u64, Place>,
    /// The master page of every section, in order.
    pub masters: Vec<String>,
    /// Headers and footers the file does not have: a page without one after a page with
    /// one, which the document's sections would hand on.
    pub none: HashSet<u32>,
}

/// WordCraft's names for the styles it treats in a way of their own.
const NAMED: [(&str, &str); 12] = [
    ("Normal", "Standard"),
    ("Heading1", "Heading_20_1"),
    ("Heading2", "Heading_20_2"),
    ("Heading3", "Heading_20_3"),
    ("Heading4", "Heading_20_4"),
    ("Heading5", "Heading_20_5"),
    ("Heading6", "Heading_20_6"),
    ("Heading7", "Heading_20_7"),
    ("Heading8", "Heading_20_8"),
    ("Heading9", "Heading_20_9"),
    ("Title", "Title"),
    ("Subtitle", "Subtitle"),
];

/// WordCraft's id of a style of the file.
pub fn style_id(name: &str) -> String {
    match name {
        "Quotations" => "Quote".into(),
        n => NAMED.iter().find(|s| s.1 == n).map_or_else(|| n.to_string(), |s| s.0.to_string()),
    }
}

/// The name in the file of a style of WordCraft's.
pub fn style_name(id: &str) -> String {
    match id {
        "Quote" => "Quotations".into(),
        n => NAMED.iter().find(|s| s.0 == n).map_or_else(|| n.to_string(), |s| s.1.to_string()),
    }
}

/// A style as the file has it.
#[derive(Clone, Default)]
struct Kind {
    auto: bool,
    family: String,
    parent: Option<String>,
    display: Option<String>,
    master: Option<String>,
    list: Option<String>,
    outline: Option<u8>,
    para: ParaProps,
    chr: CharProps,
    /// `fo:font-size` in percent of the parent's.
    scale: Option<f32>,
    /// The attributes of the family's own properties (table, column, row, cell, graphic).
    own: Vec<(String, String)>,
    columns: Option<Columns>,
    break_after: bool,
}

impl Kind {
    fn get(&self, k: &str) -> Option<&str> {
        self.own.iter().find(|a| a.0 == k).map(|a| a.1.as_str())
    }

    fn len(&self, k: &str) -> Option<f32> {
        self.get(k).and_then(length)
    }
}

#[derive(Clone, Default)]
struct Layout {
    page: Vec<(String, String)>,
    header: f32,
    footer: f32,
    columns: Option<Columns>,
}

#[derive(Default)]
struct Styles {
    kinds: HashMap<(String, String), Kind>,
    order: Vec<(String, String)>,
    defaults: HashMap<String, Kind>,
    faces: HashMap<String, String>,
    lists: HashMap<String, Vec<Level>>,
    outline: Vec<Level>,
    layouts: HashMap<String, Layout>,
    /// Master page: its layout, the one after it, its element.
    masters: HashMap<String, (String, Option<String>, usize)>,
}

fn columns(x: &Xml, e: usize) -> Option<Columns> {
    let a = Attrs::of(x.tag(e));
    let count = a.get("fo:column-count")?.parse::<u32>().ok()?.clamp(1, 45);
    Some(Columns { count, space: a.len("fo:column-gap").unwrap_or(0.0).clamp(0.0, 1500.0), separator: x.child(e, "style:column-sep").is_some_and(|s| x.attr(s, "style:style").as_deref() != Some("none")), ..Default::default() })
}

fn number_format(v: &str) -> NumFormat {
    match v {
        "1" => NumFormat::Decimal,
        "a" => NumFormat::LowerLetter,
        "A" => NumFormat::UpperLetter,
        "i" => NumFormat::LowerRoman,
        "I" => NumFormat::UpperRoman,
        "" => NumFormat::None,
        _ => NumFormat::Decimal,
    }
}

impl Styles {
    fn read(&mut self, x: &Xml) {
        for e in 0..x.els.len() {
            let parent = x.els[e].parent;
            if parent == NONE {
                continue;
            }
            let auto = x.name(parent) == "office:automatic-styles";
            match x.name(e) {
                "style:font-face" => {
                    let a = Attrs::of(x.tag(e));
                    if let (Some(n), Some(f)) = (a.get("style:name"), a.get("svg:font-family").and_then(props::family)) {
                        self.faces.insert(n.into(), f);
                    }
                }
                "style:style" | "style:default-style" => {
                    let a = Attrs::of(x.tag(e));
                    let mut k = Kind {
                        auto,
                        family: a.get("style:family").unwrap_or("").into(),
                        parent: a.get("style:parent-style-name").filter(|p| !p.is_empty()).map(String::from),
                        display: a.get("style:display-name").map(|n| unescape(n).into_owned()),
                        master: a.get("style:master-page-name").map(String::from),
                        list: a.get("style:list-style-name").map(String::from),
                        outline: a.get("style:default-outline-level").and_then(|v| v.parse().ok()).filter(|n| (1..=9).contains(n)),
                        ..Default::default()
                    };
                    for c in x.children(e) {
                        match x.name(c) {
                            "style:paragraph-properties" => {
                                k.para = props::para(x, c);
                                k.break_after = x.attr(c, "fo:break-after").as_deref() == Some("page");
                            }
                            "style:text-properties" => {
                                k.scale = x.attr(c, "fo:font-size").and_then(|v| props::percent(&v));
                                k.chr = props::text(x.tag(c), &|n| self.faces.get(n).cloned(), None);
                            }
                            n if n.ends_with("-properties") => {
                                k.own.extend(lite_office::xml::attrs(x.tag(c)).map(|(n, v, _)| (n.to_string(), unescape(v).into_owned())));
                                k.columns = x.child(c, "style:columns").and_then(|c| columns(x, c));
                            }
                            _ => {}
                        }
                    }
                    if x.name(e) == "style:default-style" {
                        self.defaults.insert(k.family.clone(), k);
                    } else if let Some(n) = a.get("style:name") {
                        let key = (k.family.clone(), n.to_string());
                        self.order.push(key.clone());
                        self.kinds.insert(key, k);
                    }
                }
                "text:list-style" | "text:outline-style" => {
                    let levels = self.levels(x, e);
                    if x.name(e) == "text:outline-style" {
                        self.outline = levels;
                    } else if let Some(n) = x.attr(e, "style:name") {
                        self.lists.insert(n.into_owned(), levels);
                    }
                }
                "style:page-layout" => {
                    let mut l = Layout::default();
                    for c in x.children(e) {
                        match x.name(c) {
                            "style:page-layout-properties" => {
                                l.page = lite_office::xml::attrs(x.tag(c)).map(|(n, v, _)| (n.to_string(), unescape(v).into_owned())).collect();
                                l.columns = x.child(c, "style:columns").and_then(|c| columns(x, c));
                            }
                            n @ ("style:header-style" | "style:footer-style") => {
                                let h = x.child(c, "style:header-footer-properties").map_or(0.0, |p| {
                                    let a = Attrs::of(x.tag(p));
                                    a.len("svg:height").or(a.len("fo:min-height")).unwrap_or(0.0) + if a.get("svg:height").is_some() { 0.0 } else { a.len(if n == "style:header-style" { "fo:margin-bottom" } else { "fo:margin-top" }).unwrap_or(0.0) }
                                });
                                if n == "style:header-style" {
                                    l.header = h;
                                } else {
                                    l.footer = h;
                                }
                            }
                            _ => {}
                        }
                    }
                    if let Some(n) = x.attr(e, "style:name") {
                        self.layouts.insert(n.into_owned(), l);
                    }
                }
                "style:master-page" => {
                    if let Some(n) = x.attr(e, "style:name") {
                        self.masters.insert(n.into_owned(), (x.attr(e, "style:page-layout-name").unwrap_or_default().into_owned(), x.attr(e, "style:next-style-name").map(|v| v.into_owned()), e));
                    }
                }
                _ => {}
            }
        }
    }

    fn levels(&self, x: &Xml, e: usize) -> Vec<Level> {
        let mut out: Vec<Level> = Vec::new();
        for c in x.children(e) {
            let a = Attrs::of(x.tag(c));
            let Some(n) = a.get("text:level").and_then(|v| v.parse::<usize>().ok()).filter(|n| (1..=9).contains(n)) else { continue };
            while out.len() < n {
                out.push(Level { format: NumFormat::None, text: String::new(), ..Default::default() });
            }
            let l = &mut out[n - 1];
            let (pre, post) = (a.get("style:num-prefix").map(unescape).unwrap_or_default(), a.get("style:num-suffix").map(unescape).unwrap_or_default());
            if x.name(c) == "text:list-level-style-bullet" || x.name(c) == "text:list-level-style-image" {
                l.format = NumFormat::Bullet;
                l.text = a.get("text:bullet-char").map_or("•".into(), |v| unescape(v).into_owned());
            } else {
                l.format = number_format(a.get("style:num-format").unwrap_or(""));
                l.start = a.get("text:start-value").and_then(|v| v.parse().ok()).unwrap_or(1);
                let shown = a.get("text:display-levels").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, n);
                l.text = if l.format == NumFormat::None { format!("{pre}{post}") } else { format!("{pre}{}{post}", (n + 1 - shown..=n).map(|k| format!("%{k}")).collect::<Vec<_>>().join(".")) };
            }
            l.suffix = LevelSuffix::Tab;
            for p in x.children(c) {
                match x.name(p) {
                    "style:list-level-properties" => {
                        let a = Attrs::of(x.tag(p));
                        l.align = match a.get("fo:text-align") {
                            Some("end" | "right") => Align::Right,
                            Some("center") => Align::Center,
                            _ => Align::Left,
                        };
                        let place = x.child(p, "style:list-level-label-alignment").map(|q| x.tag(q)).map(Attrs::of);
                        if let Some(b) = place.filter(|_| a.get("text:list-level-position-and-space-mode") == Some("label-alignment")) {
                            l.indent = b.len("fo:margin-left").unwrap_or(0.0);
                            l.hanging = -b.len("fo:text-indent").unwrap_or(0.0);
                            l.tab = b.len("text:list-tab-stop-position");
                            l.suffix = match b.get("text:label-followed-by") {
                                Some("space") => LevelSuffix::Space,
                                Some("nothing") => LevelSuffix::Nothing,
                                _ => LevelSuffix::Tab,
                            };
                        } else {
                            let wide = a.len("text:min-label-width").unwrap_or(0.0);
                            l.indent = a.len("text:space-before").unwrap_or(0.0) + wide;
                            l.hanging = wide;
                        }
                    }
                    "style:text-properties" => {
                        l.chr = props::text(x.tag(p), &|n| self.faces.get(n).cloned(), None);
                        l.chr.lang = None;
                    }
                    _ => {}
                }
            }
        }
        out
    }

    fn get(&self, family: &str, name: &str) -> Option<&Kind> {
        self.kinds.get(&(family.to_string(), name.to_string()))
    }

    /// `name` and what it is based on, itself first.
    fn chain(&self, family: &str, name: &str) -> Vec<(&str, &Kind)> {
        let mut out: Vec<(&str, &Kind)> = Vec::new();
        let mut next = self.kinds.get_key_value(&(family.to_string(), name.to_string()));
        while let Some((k, v)) = next {
            if out.len() > 16 || out.iter().any(|o| o.0 == k.1) {
                break;
            }
            out.push((&k.1, v));
            next = v.parent.as_ref().and_then(|p| self.kinds.get_key_value(&(family.to_string(), p.clone())));
        }
        out
    }

    /// The size text of a style has, percentages worked out.
    fn size(&self, family: &str, name: &str) -> f32 {
        let mut k = 1.0;
        for (_, s) in self.chain(family, name) {
            if let Some(v) = s.chr.size {
                return v * k;
            }
            k *= s.scale.unwrap_or(1.0);
        }
        self.defaults.get("paragraph").and_then(|d| d.chr.size).unwrap_or(12.0) * k
    }

    fn sheet(&self, sheet: &mut StyleSheet) {
        let base = self.defaults.get("paragraph").cloned().unwrap_or_default();
        sheet.default_para = base.para;
        sheet.default_para_present = true;
        sheet.default_chr = base.chr;
        sheet.default_chr.size = sheet.default_chr.size.or(Some(12.0));
        for (family, name) in &self.order {
            let k = &self.kinds[&(family.clone(), name.clone())];
            let kind = match family.as_str() {
                "paragraph" => StyleKind::Paragraph,
                "text" => StyleKind::Character,
                _ => continue,
            };
            if k.auto {
                continue;
            }
            let id = style_id(name);
            let was = sheet.get(&id).cloned();
            let mut para = k.para.clone();
            para.outline_level = k.outline.map(|n| n - 1).or(was.as_ref().and_then(|w| w.para.outline_level));
            let mut chr = k.chr.clone();
            if k.scale.is_some() {
                chr.size = Some(self.size(family, name));
            }
            sheet.upsert(Style {
                name: k.display.clone().unwrap_or_else(|| name.replace("_20_", " ")),
                kind,
                based_on: k.parent.as_deref().map(style_id),
                next: None,
                linked: None,
                para,
                chr,
                builtin: false,
                hidden: false,
                quick: kind == StyleKind::Paragraph,
                ..was.unwrap_or_else(|| Style { id: id.clone(), ..sheet.styles.first().cloned().unwrap_or_else(blank_style) })
            });
            if let Some(s) = sheet.get_mut(&id) {
                s.id = id.clone();
                s.priority = None;
            }
        }
        // A style the file does not define looks like the plain one.
        for s in &mut sheet.styles {
            if s.kind == StyleKind::Paragraph && !self.kinds.contains_key(&("paragraph".to_string(), style_name(&s.id))) && s.id != "Normal" {
                s.builtin = true;
            }
        }
    }
}

fn blank_style() -> Style {
    StyleSheet::builtin().styles.into_iter().next().expect("a style")
}

/// One paragraph being read.
struct Line {
    text: String,
    runs: Vec<Run>,
    objects: Vec<InlineObject>,
    atoms: Vec<Atom>,
    /// The last letter was white space, or there is none: more white space is nothing.
    gap: bool,
}

impl Line {
    fn put(&mut self, s: &str, c: &CharProps, from: usize, to: usize, parent: usize, text: bool) {
        if s.is_empty() {
            return;
        }
        self.atoms.push(Atom { from, to, off: self.text.len(), len: s.len(), parent, text });
        self.text.push_str(s);
        match self.runs.last_mut() {
            Some(r) if r.props == *c => r.len += s.len(),
            _ => self.runs.push(Run { len: s.len(), props: c.clone() }),
        }
    }

    fn object(&mut self, o: InlineObject, c: &CharProps, r: (usize, usize), parent: usize) {
        self.put("\u{FFFC}", c, r.0, r.1, parent, false);
        self.objects.push(o);
        self.gap = false;
    }
}

/// `b` over `a`: what it says wins.
fn over(a: &CharProps, b: &CharProps) -> CharProps {
    let mut o = a.clone();
    macro_rules! take { ($($f:ident),*) => { $( if b.$f.is_some() { o.$f = b.$f.clone(); } )* } }
    take!(style, font, size, size_cs, bold, bold_cs, italic_cs, italic, underline, underline_color, strike, double_strike, color, highlight, shading, vert_align, caps, small_caps, hidden, spacing, scale, outline, shadow, lang, font_cs, font_ea, kern, link, ins, del);
    if b.highlight.is_some() {
        o.shading = None;
    } else if b.shading.is_some() {
        o.highlight = None;
    }
    o
}

struct Region {
    kind: RevisionKind,
    rev: u32,
    /// A deletion's text, its paragraphs one after the other.
    text: String,
}

/// The list a paragraph is in by its style.
pub fn of_style(d: &Document, p: &ParaProps) -> Option<NumRef> {
    d.styles.chain(p.style.as_deref().unwrap_or("Normal")).iter().rev().find_map(|s| s.para.numbering)
}

/// The name of the chapters' numbering among the document's lists.
pub const OUTLINE: &str = "Outline numbers";

struct Reader<'a> {
    parts: &'a Parts,
    st: Styles,
    doc: Document,
    places: HashMap<u64, Place>,
    part: &'static str,
    /// List style and running list: its number.
    nums: HashMap<String, u32>,
    regions: HashMap<String, Region>,
    inserting: Vec<(String, u32)>,
    comments: HashMap<String, u32>,
    /// The master page in force, and whether its first page is behind.
    master: Option<String>,
    /// The master pages of the paragraphs that end a section.
    ends: HashMap<u64, String>,
    break_next: bool,
    last_num: HashMap<String, u32>,
    /// Lists another one goes on with later (`text:continue-list`): their number, once read.
    resumed: HashMap<String, Option<u32>>,
    boxes: usize,
    /// Drawings on the page, for the next paragraph to hold.
    loose: Vec<(InlineObject, Atom)>,
}

#[derive(Clone, Default)]
struct ListAt {
    style: Option<String>,
    num: Option<u32>,
    level: u8,
    /// The number belongs to the first paragraph of an item only.
    used: bool,
}

/// The element with the text. Some versions of LibreOffice wrote its name wrong
/// (`office:texture-mode`), and open such a file themselves.
pub fn body_of(x: &Xml) -> Option<usize> {
    x.named("office:text").next().filter(|e| x.els[*e].parent != NONE).or_else(|| {
        let b = x.named("office:body").next()?;
        x.children(b).find(|e| x.children(*e).any(|c| matches!(x.name(c), "text:p" | "text:h" | "text:list")))
    })
}

pub fn read(parts: &Parts) -> Option<Read> {
    let content = std::str::from_utf8(parts.get(CONTENT)?).ok()?;
    let x = Xml::parse(content)?;
    let styles = parts.get(STYLES).and_then(|b| std::str::from_utf8(b).ok()).unwrap_or("<x/>");
    let sx = Xml::parse(styles)?;
    let mut st = Styles::default();
    st.read(&sx);
    // The header's own automatic styles have the same names as the text's: apart.
    let mut head = Styles::default();
    head.read(&sx);
    st.kinds.retain(|_, k| !k.auto);
    st.order.clear();
    st.order.extend(head.order.iter().filter(|k| !head.kinds[*k].auto).cloned());
    st.read(&x);
    let mut doc = Document::new();
    doc.body.clear();
    st.sheet(&mut doc.styles);
    doc.settings.default_tab = st.defaults.get("paragraph").and_then(|_| tab_distance(&sx)).unwrap_or(35.45);
    let mut r = Reader { parts, st, doc, places: HashMap::new(), part: CONTENT, nums: HashMap::new(), regions: HashMap::new(), inserting: Vec::new(), comments: HashMap::new(), ends: HashMap::new(), master: None, break_next: false, last_num: HashMap::new(), resumed: x.named("text:list").filter_map(|l| x.attr(l, "text:continue-list")).map(|n| (n.into_owned(), None)).collect(), boxes: 0, loose: Vec::new() };
    meta(parts, &mut r.doc);
    let text = body_of(&x)?;
    if let Some(t) = x.child(text, "text:tracked-changes") {
        r.changes(&x, t);
    }
    r.outline();
    r.numbered_styles();
    let mut body = r.blocks(&x, text, &mut ListAt::default());
    // Drawings with no paragraph after them.
    if !r.loose.is_empty() {
        let mut p = Paragraph::new();
        let mut atoms = Vec::new();
        for (o, a) in std::mem::take(&mut r.loose) {
            atoms.push(Atom { off: p.text.len(), ..a });
            p.text.push(OBJ);
            p.objects.push(o);
        }
        p.runs.push(Run { len: p.text.len(), props: CharProps::default() });
        r.places.insert(p.rev, Place { part: CONTENT, el: text, atoms });
        body.push(Arc::new(Block::Para(p)));
    }
    r.doc.body = body;
    // The pages, with the headers of the style sheet.
    let master = r.master.clone().filter(|m| r.st.masters.contains_key(m)).unwrap_or_else(|| "Standard".into());
    let at = std::mem::replace(&mut r.st, head);
    r.part = STYLES;
    let (masters, none) = r.sections(&sx, master);
    r.st = at;
    r.doc.ensure_nonempty();
    Some(Read { doc: r.doc, places: r.places, masters, none })
}

fn tab_distance(x: &Xml) -> Option<f32> {
    x.named("style:default-style").filter(|e| x.attr(*e, "style:family").as_deref() == Some("paragraph")).find_map(|e| x.child(e, "style:paragraph-properties")).and_then(|p| x.attr(p, "style:tab-stop-distance")).and_then(|v| length(&v)).filter(|v| *v > 1.0)
}

fn meta(parts: &Parts, doc: &mut Document) {
    let Some(x) = parts.get("meta.xml").and_then(|b| std::str::from_utf8(b).ok()).and_then(Xml::parse) else { return };
    let get = |n: &str| x.named(n).next().map(|e| unescape(x.text(x.inner(e))).into_owned()).unwrap_or_default();
    let c = &mut doc.core;
    c.title = get("dc:title");
    c.subject = get("dc:subject");
    c.creator = get("meta:initial-creator");
    c.last_modified_by = get("dc:creator");
    c.description = get("dc:description");
    c.created = get("meta:creation-date");
    c.modified = get("dc:date");
}

/// What a field shows, when it is not worked out from the document.
fn plain(x: &Xml, e: usize) -> String {
    let mut out = String::new();
    let mut at = x.inner(e).0;
    let add = |out: &mut String, a: usize, b: usize| {
        for (c, ..) in chars(x.text((a, b))) {
            if !c.is_whitespace() {
                out.push(c);
            } else if !out.ends_with(' ') && !out.is_empty() {
                out.push(' ');
            }
        }
    };
    for c in x.children(e) {
        add(&mut out, at, x.range(c).0);
        at = x.range(c).1;
        match x.name(c) {
            "text:s" => out.push_str(&" ".repeat(x.attr(c, "text:c").and_then(|v| v.parse().ok()).unwrap_or(1usize).min(500))),
            "text:tab" => out.push('\t'),
            "text:line-break" => out.push('\n'),
            "office:annotation" | "text:note" | "text:ruby-text" => {}
            n => {
                if matches!(n, "text:p" | "text:h") && !out.is_empty() {
                    out.push('\n');
                }
                out.push_str(&plain(x, c));
            }
        }
    }
    add(&mut out, at, x.inner(e).1);
    out
}

impl Reader<'_> {
    fn changes(&mut self, x: &Xml, t: usize) {
        for c in x.children(t).filter(|c| x.name(*c) == "text:changed-region") {
            let Some(id) = x.attr(c, "xml:id").or_else(|| x.attr(c, "text:id")) else { continue };
            for k in x.children(c) {
                let kind = match x.name(k) {
                    "text:insertion" => RevisionKind::Insert,
                    "text:deletion" => RevisionKind::Delete,
                    _ => continue,
                };
                let of = |n: &str| x.inside(k).find(|e| x.name(*e) == n).map(|e| unescape(x.text(x.inner(e))).into_owned()).unwrap_or_default();
                self.doc.revisions.push(Revision { kind, author: of("dc:creator"), date: of("dc:date"), move_name: None });
                let text: Vec<String> = x.children(k).filter(|e| matches!(x.name(*e), "text:p" | "text:h")).map(|e| plain(x, e)).collect();
                self.regions.insert(id.to_string(), Region { kind, rev: self.doc.revisions.len() as u32 - 1, text: text.join("\n") });
            }
        }
    }

    /// Numbered headings.
    fn outline(&mut self) {
        let levels = std::mem::take(&mut self.st.outline);
        if !levels.iter().any(|l| l.format != NumFormat::None) {
            return;
        }
        let num = self.list(levels, Some(OUTLINE));
        for n in 1..=9u8 {
            if let Some(s) = self.doc.styles.get_mut(&format!("Heading{n}")) {
                s.para.numbering = Some(NumRef { num, level: n - 1 });
            }
        }
    }

    /// Styles whose paragraphs are in a list.
    fn numbered_styles(&mut self) {
        let of: Vec<(String, String)> = self.st.order.iter().filter(|k| k.0 == "paragraph").filter_map(|k| Some((k.1.clone(), self.st.kinds.get(k).filter(|s| !s.auto)?.list.clone()?))).collect();
        for (name, list) in of {
            let id = style_id(&name);
            if self.doc.styles.get(&id).is_none_or(|s| s.para.numbering.is_some()) {
                continue;
            }
            let num = if list.is_empty() { Some(0) } else { self.start_list(&list, true) };
            if let (Some(num), Some(s)) = (num, self.doc.styles.get_mut(&id)) {
                s.para.numbering = Some(NumRef { num, level: 0 });
            }
        }
    }

    fn list(&mut self, mut levels: Vec<Level>, name: Option<&str>) -> u32 {
        while levels.len() < 9 {
            levels.push(levels.last().cloned().unwrap_or_default());
        }
        let id = self.doc.numbering.abstracts.iter().map(|a| a.id + 1).max().unwrap_or(0);
        self.doc.numbering.abstracts.push(AbstractNum { id, name: name.map(String::from), levels, ..Default::default() });
        self.another(id)
    }

    fn another(&mut self, id: u32) -> u32 {
        let num = self.doc.numbering.nums.iter().map(|n| n.id + 1).max().unwrap_or(1);
        self.doc.numbering.nums.push(Num { id: num, abstract_id: id, ..Default::default() });
        num
    }

    /// A list that starts with this style: a number of its own, or the one it goes on with.
    fn start_list(&mut self, style: &str, goes_on: bool) -> Option<u32> {
        if let Some(n) = self.last_num.get(style).filter(|_| goes_on) {
            return Some(*n);
        }
        let num = match self.nums.get(style) {
            Some(a) => {
                let a = *a;
                let n = self.another(a);
                // It starts again.
                let starts: Vec<(u8, u32)> = self.doc.numbering.abstracts.iter().find(|x| x.id == a).map(|x| x.levels.iter().enumerate().take(1).map(|(i, l)| (i as u8, l.start)).collect()).unwrap_or_default();
                if let Some(l) = self.doc.numbering.nums.last_mut() {
                    l.start_overrides = starts;
                }
                n
            }
            None => {
                let levels = self.st.lists.get(style)?.clone();
                let n = self.list(levels, Some(style));
                let a = self.doc.numbering.nums.last()?.abstract_id;
                self.nums.insert(style.into(), a);
                n
            }
        };
        self.last_num.insert(style.into(), num);
        Some(num)
    }

    fn blocks(&mut self, x: &Xml, e: usize, at: &mut ListAt) -> Blocks {
        let mut out: Blocks = Vec::new();
        for c in x.children(e) {
            match x.name(c) {
                "text:p" | "text:h" => {
                    let p = self.para(x, c, at);
                    // A page of another kind starts a section.
                    let master = self.master_of(x, c);
                    if let Some(m) = master {
                        match &self.master {
                            None if out.is_empty() => self.master = Some(m),
                            now => {
                                let old = now.clone().unwrap_or_else(|| "Standard".into());
                                if let Some(Block::Para(q)) = out.last_mut().map(Arc::make_mut) {
                                    if q.section.is_none() {
                                        let mut s = self.section(&old);
                                        s.start = SectionStart::NextPage;
                                        q.section = Some(Box::new(s));
                                        self.ends.insert(q.rev, old);
                                    }
                                }
                                self.master = Some(m);
                            }
                        }
                    }
                    out.push(Arc::new(Block::Para(p)));
                }
                "text:list" => {
                    let style = x.attr(c, "text:style-name").map(|v| v.into_owned()).or_else(|| at.style.clone());
                    let nested = at.style.is_some();
                    let goes_on = x.attr(c, "text:continue-numbering").as_deref() == Some("true") || x.attr(c, "text:continue-list").is_some();
                    let known = |k: &str| x.attr(c, k).filter(|n| self.resumed.contains_key(n.as_ref())).map(|n| n.into_owned());
                    let (before, own) = (known("text:continue-list").and_then(|n| self.resumed[&n]), known("xml:id"));
                    let num = match &style {
                        _ if before.is_some() => {
                            if let (Some(s), Some(n)) = (&style, before) {
                                self.last_num.insert(s.clone(), n);
                            }
                            before
                        }
                        // One that goes on after others have started counts on its own.
                        Some(s) if own.is_some() && !goes_on && !nested => self.st.lists.get(s).cloned().map(|l| {
                            let n = self.list(l, Some(s));
                            self.last_num.insert(s.clone(), n);
                            n
                        }),
                        _ if nested && x.attr(c, "text:style-name").is_none_or(|s| Some(s.as_ref()) == at.style.as_deref()) => at.num,
                        Some(s) => self.start_list(s, goes_on),
                        None => None,
                    };
                    if let (Some(id), Some(n)) = (own, num) {
                        self.resumed.insert(id, Some(n));
                    }
                    let level = if nested { at.level + 1 } else { 0 };
                    let mut first = !nested && !goes_on && before.is_none();
                    for i in x.children(c).filter(|i| matches!(x.name(*i), "text:list-item" | "text:list-header")) {
                        let mut num = num;
                        if let (Some(v), Some(n)) = (x.attr(i, "text:start-value").and_then(|v| v.parse::<u32>().ok()), num) {
                            if let Some(a) = self.doc.numbering.nums.iter().find(|m| m.id == n).map(|m| m.abstract_id) {
                                let m = self.another(a);
                                self.doc.numbering.nums.last_mut().expect("a list").start_overrides = vec![(level.min(8), v)];
                                num = Some(m);
                                // The items after it count on from there.
                                if let Some(m) = self.doc.numbering.nums.iter_mut().find(|m| m.id == n).filter(|_| first) {
                                    m.start_overrides.clear();
                                }
                            }
                        }
                        first = false;
                        let mut inner = ListAt { style: style.clone().or(Some(String::new())), num, level: level.min(8), used: x.name(i) == "text:list-header" };
                        out.extend(self.blocks(x, i, &mut inner));
                    }
                }
                "table:table" => {
                    if let Some(t) = self.table(x, c, 0) {
                        out.push(Arc::new(Block::Table(t)));
                    }
                }
                "text:section" => {
                    let cols = x.attr(c, "text:style-name").and_then(|s| self.st.get("section", &s).and_then(|k| k.columns.clone())).filter(|c| c.count > 1);
                    let mut inner = self.blocks(x, c, at);
                    if let Some(cols) = cols.filter(|_| x.name(e) == "office:text") {
                        let master = self.master.clone().unwrap_or_else(|| "Standard".into());
                        let page = self.section(&master);
                        for b in [out.last(), inner.last()].into_iter().flatten() {
                            if let Some(q) = b.as_para().filter(|q| q.section.is_none()) {
                                self.ends.insert(q.rev, master.clone());
                            }
                        }
                        if let Some(Block::Para(q)) = out.last_mut().map(Arc::make_mut) {
                            q.section.get_or_insert_with(|| Box::new(SectionProps { start: SectionStart::Continuous, ..page.clone() }));
                        }
                        if let Some(Block::Para(q)) = inner.last_mut().map(Arc::make_mut) {
                            q.section.get_or_insert_with(|| Box::new(SectionProps { start: SectionStart::Continuous, columns: cols, ..page }));
                        }
                    }
                    out.extend(inner);
                }
                "text:numbered-paragraph" => {
                    let mut inner = ListAt { style: x.attr(c, "text:style-name").map(|v| v.into_owned()), ..Default::default() };
                    inner.level = x.attr(c, "text:level").and_then(|v| v.parse::<u8>().ok()).unwrap_or(1).clamp(1, 9) - 1;
                    inner.num = inner.style.clone().and_then(|s| self.start_list(&s, true));
                    out.extend(self.blocks(x, c, &mut inner));
                }
                "text:table-of-content" | "text:illustration-index" | "text:table-index" | "text:object-index" | "text:user-index" | "text:alphabetical-index" | "text:bibliography" | "text:index-body" | "text:index-title" | "office:change-info" => {
                    if x.name(c) != "office:change-info" {
                        out.extend(self.blocks(x, c, at));
                    }
                }
                "draw:frame" | "draw:custom-shape" | "draw:rect" | "draw:ellipse" | "draw:circle" | "draw:line" | "draw:g" | "draw:connector" | "draw:path" | "draw:polygon" | "draw:polyline" => {
                    // Anchored to the page: the next paragraph holds it.
                    if let Some(o) = self.drawing(x, c) {
                        let r = x.range(c);
                        self.loose.push((o, Atom { from: r.0, to: r.1, off: 0, len: OBJ.len_utf8(), parent: e, text: false }));
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn master_of(&self, x: &Xml, e: usize) -> Option<String> {
        let name = x.attr(e, "text:style-name")?;
        self.st.chain("paragraph", &name).into_iter().find_map(|(_, k)| k.master.clone()).filter(|m| !m.is_empty() && self.st.masters.contains_key(m))
    }

    /// The paragraph style's named one, and what its automatic one says on top.
    fn shape(&self, name: Option<&str>) -> (Option<String>, ParaProps, CharProps, Option<String>) {
        let mut para = ParaProps::default();
        let mut chr = CharProps::default();
        let mut list = None;
        let Some(name) = name else { return (None, para, chr, None) };
        let mut style = None;
        for (n, k) in self.st.chain("paragraph", name) {
            list = list.or(k.list.clone());
            if !k.auto {
                style = Some(style_id(n));
                break;
            }
            para = k.para.clone();
            chr = k.chr.clone();
            if k.scale.is_some() {
                chr.size = Some(self.st.size("paragraph", name));
            }
        }
        (style.filter(|s| s != "Normal"), para, chr, list)
    }

    fn para(&mut self, x: &Xml, e: usize, at: &mut ListAt) -> Paragraph {
        let name = x.attr(e, "text:style-name");
        let (style, mut props, base, list) = self.shape(name.as_deref());
        let auto = name.as_deref().and_then(|n| self.st.get("paragraph", n)).is_some_and(|k| k.auto);
        props.style = style;
        if x.name(e) == "text:h" {
            let level = x.attr(e, "text:outline-level").and_then(|v| v.parse::<u8>().ok()).unwrap_or(1).clamp(1, 9);
            let id = format!("Heading{level}");
            let known = props.style.as_deref().is_some_and(|s| self.doc.styles.chain(s).iter().any(|k| k.para.outline_level == Some(level - 1)));
            if !known {
                if props.style.is_none() {
                    props.style = Some(id);
                } else {
                    props.outline_level = Some(level - 1);
                }
            }
        }
        if at.style.is_some() {
            if !at.used {
                if let Some(n) = at.num {
                    props.numbering = Some(NumRef { num: n, level: at.level });
                }
                at.used = true;
            } else if let Some(l) = at.num.and_then(|n| self.doc.numbering.level(n, at.level)) {
                // Further paragraphs of an item stand under its text.
                props.indent_left = props.indent_left.or(Some(l.indent));
                props.indent_first = props.indent_first.or(Some(0.0));
            }
            // The list says where its text goes, unless the paragraph's own style does.
            if !auto {
                props.indent_left = props.indent_left.filter(|_| props.numbering.is_none());
            }
        } else {
            let head = x.name(e) == "text:h";
            let of = if head || list.is_some() { of_style(&self.doc, &props).filter(|n| n.num != 0) } else { None };
            match (list, of) {
                (Some(l), of) if !l.is_empty() && !head => {
                    if let Some(n) = self.start_list(&l, true).filter(|n| of.map(|o| o.num) != Some(*n)) {
                        props.numbering = Some(NumRef { num: n, level: 0 });
                    }
                }
                // Out of the list its style is in, or a chapter without a number.
                (Some(l), Some(_)) if l.is_empty() => props.numbering = Some(NumRef { num: 0, level: 0 }),
                (_, Some(_)) if head && x.attr(e, "text:is-list-header").as_deref() == Some("true") => props.numbering = Some(NumRef { num: 0, level: 0 }),
                // A chapter that starts at a number.
                (_, Some(o)) if head && (x.attr(e, "text:restart-numbering").as_deref() == Some("true") || x.attr(e, "text:start-value").is_some()) => {
                    let v = x.attr(e, "text:start-value").and_then(|v| v.parse::<u32>().ok()).or_else(|| self.doc.numbering.level(o.num, o.level).map(|l| l.start)).unwrap_or(1);
                    if let Some(a) = self.doc.numbering.nums.iter().find(|m| m.id == o.num).map(|m| m.abstract_id) {
                        let m = self.another(a);
                        self.doc.numbering.nums.last_mut().expect("a list").start_overrides = vec![(o.level, v)];
                        props.numbering = Some(NumRef { num: m, level: o.level });
                    }
                }
                _ => {}
            }
        }
        if std::mem::take(&mut self.break_next) {
            props.page_break_before = Some(true);
        }
        if name.as_deref().map(|n| self.st.chain("paragraph", n)).is_some_and(|c| c.iter().any(|k| k.1.break_after)) {
            self.break_next = true;
        }
        let mut line = Line { text: String::new(), runs: Vec::new(), objects: Vec::new(), atoms: Vec::new(), gap: true };
        for (o, a) in std::mem::take(&mut self.loose) {
            line.object(o, &CharProps::default(), (a.from, a.to), a.parent);
            line.gap = true;
        }
        self.inline(x, e, &base, &mut line);
        let mut p = Paragraph::new();
        (p.text, p.runs, p.objects, p.props) = (line.text, line.runs, line.objects, props);
        p.mark = CharProps { ins: None, del: None, ..base };
        self.places.insert(p.rev, Place { part: self.part, el: e, atoms: line.atoms });
        p
    }

    fn revised(&self, c: &CharProps) -> CharProps {
        let mut c = c.clone();
        c.ins = self.inserting.last().map(|i| i.1);
        c
    }

    fn inline(&mut self, x: &Xml, e: usize, c: &CharProps, l: &mut Line) {
        let mut at = x.inner(e).0;
        for k in x.children(e) {
            self.letters(x, e, (at, x.range(k).0), c, l);
            at = x.range(k).1;
            self.element(x, e, k, c, l);
        }
        self.letters(x, e, (at, x.inner(e).1), c, l);
    }

    fn letters(&self, x: &Xml, e: usize, r: (usize, usize), c: &CharProps, l: &mut Line) {
        if r.0 >= r.1 {
            return;
        }
        let c = self.revised(c);
        let mut it = chars(x.text(r)).peekable();
        while let Some((ch, a, mut b)) = it.next() {
            if matches!(ch, ' ' | '\t' | '\n' | '\r') {
                while let Some((_, _, z)) = it.next_if(|n| matches!(n.0, ' ' | '\t' | '\n' | '\r')) {
                    b = z;
                }
                if !std::mem::replace(&mut l.gap, true) {
                    l.put(" ", &c, r.0 + a, r.0 + b, e, true);
                }
            } else {
                l.gap = false;
                l.put(ch.encode_utf8(&mut [0; 4]), &c, r.0 + a, r.0 + b, e, true);
            }
        }
    }

    fn char_style(&self, name: &str) -> CharProps {
        let mut out = CharProps::default();
        for (n, k) in self.st.chain("text", name) {
            if !k.auto {
                out.style = Some(style_id(n));
                break;
            }
            out = k.chr.clone();
        }
        out
    }

    /// `c` without what the named style of `s`, inside it, says itself.
    fn under(&self, c: &CharProps, s: &CharProps) -> CharProps {
        let mut out = c.clone();
        if let Some(n) = &s.style {
            let mut k = CharProps::default();
            self.doc.styles.chain(n).iter().for_each(|t| k = over(&k, &t.chr));
            macro_rules! drop { ($($f:ident),*) => { $( if k.$f.is_some() { out.$f = None; } )* } }
            drop!(font, size, size_cs, bold, bold_cs, italic_cs, italic, underline, underline_color, strike, double_strike, color, highlight, shading, vert_align, caps, small_caps, hidden, spacing, scale, outline, shadow, lang, font_cs, font_ea, kern);
        }
        out
    }

    fn element(&mut self, x: &Xml, e: usize, k: usize, c: &CharProps, l: &mut Line) {
        let r = x.range(k);
        let rc = self.revised(c);
        match x.name(k) {
            "text:span" => {
                let s = x.attr(k, "text:style-name").map(|n| self.char_style(&n)).unwrap_or_default();
                let c = self.under(c, &s);
                self.inline(x, k, &over(&c, &s), l);
            }
            "text:a" => {
                let name = x.attr(k, "text:style-name").map(|n| n.into_owned()).unwrap_or_else(|| "Internet_20_link".into());
                let mut s = self.char_style(&name);
                if s == CharProps::default() {
                    (s.underline, s.color) = (Some(Underline::Single), Some(TextColor::Rgb(wordcraft_doc::props::Rgb(0, 0, 238))));
                }
                s.link = x.attr(k, "xlink:href").map(|v| v.into_owned()).filter(|v| !v.is_empty());
                self.inline(x, k, &over(c, &s), l);
            }
            "text:meta" | "text:meta-field" | "text:ruby" | "text:ruby-base" => self.inline(x, k, c, l),
            "text:s" => {
                let n = x.attr(k, "text:c").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).min(2000);
                l.put(&" ".repeat(n), &rc, r.0, r.1, e, false);
                l.gap = false;
            }
            "text:tab" => {
                l.put("\t", &rc, r.0, r.1, e, false);
                l.gap = false;
            }
            "text:line-break" => {
                l.put(&LINE_BREAK.to_string(), &rc, r.0, r.1, e, false);
                l.gap = false;
            }
            "text:soft-page-break" | "text:ruby-text" | "text:toc-mark" | "text:toc-mark-start" | "text:toc-mark-end" | "text:alphabetical-index-mark" | "text:alphabetical-index-mark-start" | "text:alphabetical-index-mark-end" | "text:user-index-mark" | "text:reference-mark" | "text:reference-mark-start"
            | "text:reference-mark-end" | "text:hidden-paragraph" | "text:variable-decls" | "text:sequence-decls" => {}
            "text:note" => {
                let kind = if x.attr(k, "text:note-class").as_deref() == Some("endnote") { NoteKind::Endnote } else { NoteKind::Footnote };
                let body = x.child(k, "text:note-body").map(|b| self.blocks(x, b, &mut ListAt::default())).unwrap_or_default();
                let body = if body.is_empty() { vec![wordcraft_doc::para_block(Paragraph::new())] } else { body };
                let id = self.doc.add_part(if kind == NoteKind::Endnote { PartKind::Endnote } else { PartKind::Footnote }, body);
                // The mark's own: the note's number style is not the text's.
                let custom = x.child(k, "text:note-citation").and_then(|c| x.attr(c, "text:label")).map(|v| v.into_owned()).unwrap_or_default();
                let mut m = rc;
                m.vert_align = m.vert_align.or(Some(wordcraft_doc::props::VertAlign::Superscript));
                l.object(InlineObject::NoteRef { kind, id, custom }, &m, r, e);
            }
            "office:annotation" => {
                let of = |n: &str| x.child(k, n).map(|e| unescape(x.text(x.inner(e))).into_owned()).unwrap_or_default();
                let author = of("dc:creator");
                let mut body: Blocks = Vec::new();
                let boxed = self.blocks(x, k, &mut ListAt::default());
                body.extend(boxed);
                if body.is_empty() {
                    body.push(wordcraft_doc::para_block(Paragraph::new()));
                }
                let part = self.doc.add_part(PartKind::Comment, body);
                let id = self.doc.comments.keys().next_back().map_or(1, |i| i + 1);
                let name = x.attr(k, "office:name").map(|v| v.into_owned()).unwrap_or_default();
                let parent = x.attr(k, "loext:parent-name").and_then(|p| self.comments.get(p.as_ref()).copied());
                let initials = ["meta:creator-initials", "loext:sender-initials"].iter().map(|n| of(n)).find(|v| !v.is_empty()).unwrap_or_else(|| author.split_whitespace().filter_map(|w| w.chars().next()).collect());
                self.doc.comments.insert(id, Comment { author, initials, date: of("dc:date"), parent, resolved: x.attr(k, "loext:resolved").as_deref() == Some("true"), part, durable_id: None, date_utc: None });
                if !name.is_empty() {
                    self.comments.insert(name.clone(), id);
                }
                l.object(InlineObject::CommentStart { id }, c, r, e);
                // Without an end it is about this place.
                let ends = !name.is_empty() && x.src.contains(&format!("<office:annotation-end office:name=\"{name}\""));
                if !ends {
                    l.objects.push(InlineObject::CommentEnd { id });
                    l.text.push(OBJ);
                    let n = OBJ.len_utf8();
                    if let Some(a) = l.atoms.last_mut() {
                        a.len += n;
                    }
                    if let Some(q) = l.runs.last_mut() {
                        q.len += n;
                    }
                }
            }
            "office:annotation-end" => {
                if let Some(id) = x.attr(k, "office:name").and_then(|n| self.comments.get(n.as_ref()).copied()) {
                    l.object(InlineObject::CommentEnd { id }, c, r, e);
                }
            }
            "text:bookmark-start" | "text:bookmark-end" | "text:bookmark" => {
                let name = x.attr(k, "text:name").map(|v| v.into_owned()).unwrap_or_default();
                let gap = l.gap;
                if x.name(k) != "text:bookmark-end" {
                    l.object(InlineObject::BookmarkStart { name: name.clone() }, c, r, e);
                }
                if x.name(k) == "text:bookmark-end" {
                    l.object(InlineObject::BookmarkEnd { name }, c, r, e);
                }
                l.gap = gap;
            }
            "text:change-start" => {
                if let Some((id, g)) = x.attr(k, "text:change-id").and_then(|i| self.regions.get(i.as_ref()).map(|g| (i.into_owned(), g))) {
                    if g.kind == RevisionKind::Insert {
                        self.inserting.push((id, g.rev));
                    }
                }
            }
            "text:change-end" => {
                if let Some(id) = x.attr(k, "text:change-id") {
                    self.inserting.retain(|i| i.0 != id);
                }
            }
            "text:change" => {
                if let Some(g) = x.attr(k, "text:change-id").and_then(|i| self.regions.get(i.as_ref())).filter(|g| g.kind == RevisionKind::Delete && !g.text.is_empty()) {
                    let mut d = c.clone();
                    d.del = Some(g.rev);
                    let text = g.text.clone();
                    l.put(&text, &d, r.0, r.1, e, false);
                }
            }
            "text:page-number" => l.object(InlineObject::Field { instr: "PAGE".into(), result: plain(x, k), locked: false, dirty: false, code: false, form: String::new() }, &rc, r, e),
            "text:page-count" => l.object(InlineObject::Field { instr: "NUMPAGES".into(), result: plain(x, k), locked: false, dirty: false, code: false, form: String::new() }, &rc, r, e),
            n if n.starts_with("draw:") || n.starts_with("dr3d:") => {
                if let Some(o) = self.drawing(x, k) {
                    l.object(o, &rc, r, e);
                }
            }
            _ => {
                // A field, or something of another program: what it shows.
                let shown = plain(x, k);
                if !shown.is_empty() {
                    l.object(InlineObject::Opaque { format: "odt".into(), xml: x.whole(k).to_string(), text: shown }, &rc, r, e);
                }
            }
        }
    }

    fn picture(&mut self, href: &str) -> Option<String> {
        let name = unescape(href).trim_start_matches("./").trim_end_matches('/').to_string();
        let data = self.parts.get(&name)?;
        let ext = match image::guess_format(data) {
            Ok(image::ImageFormat::Png) => "png",
            Ok(image::ImageFormat::Jpeg) => "jpeg",
            Ok(image::ImageFormat::Gif) => "gif",
            Ok(image::ImageFormat::Bmp) => "bmp",
            Ok(image::ImageFormat::Tiff) => "tiff",
            Ok(image::ImageFormat::WebP) => "webp",
            _ => name.rsplit_once('.').map(|e| e.1).filter(|e| matches!(e.to_ascii_lowercase().as_str(), "svg" | "emf" | "wmf"))?,
        };
        Some(self.doc.add_media(data.clone(), ext))
    }

    /// A frame or shape. What is not drawn as it looks keeps its place and its text.
    fn drawing(&mut self, x: &Xml, e: usize) -> Option<InlineObject> {
        // A link around it.
        if x.name(e) == "draw:a" {
            let inner = x.children(e).find(|c| x.name(*c).starts_with("draw:") && x.name(*c) != "draw:a")?;
            return self.drawing(x, inner);
        }
        let a = Attrs::of(x.tag(e));
        let style = a.get("draw:style-name").map(|s| self.st.chain("graphic", s).into_iter().map(|k| k.1.clone()).collect::<Vec<_>>()).unwrap_or_default();
        let look = |k: &str| style.iter().find_map(|s| s.get(k).map(String::from));
        let (mut w, mut h) = (a.len("svg:width").unwrap_or(0.0), a.len("svg:height").unwrap_or(0.0));
        let (mut px, mut py) = (a.len("svg:x").unwrap_or(0.0), a.len("svg:y").unwrap_or(0.0));
        if let (Some(x1), Some(y1), Some(x2), Some(y2)) = (a.len("svg:x1"), a.len("svg:y1"), a.len("svg:x2"), a.len("svg:y2")) {
            (px, py, w, h) = (x1.min(x2), y1.min(y2), (x2 - x1).abs(), (y2 - y1).abs());
        }
        let anchor = a.get("text:anchor-type").unwrap_or("paragraph");
        let mut float = Float::default();
        if let Some((x, y, rot)) = a.get("draw:transform").and_then(|t| drawing::unturned(t, w, h)) {
            (px, py, float.rot) = (x, y, rot);
        }
        // A line from the right to the left, or up.
        let ends = |k: &str| a.len(&format!("svg:{k}1")).zip(a.len(&format!("svg:{k}2"))).is_some_and(|v| v.0 > v.1);
        (float.flip_h, float.flip_v) = (ends("x"), ends("y"));
        if anchor != "as-char" {
            float.wrap = match (look("style:wrap").as_deref(), look("style:run-through").as_deref()) {
                (Some("none"), _) => Wrap::TopAndBottom,
                (Some("run-through"), Some("background")) => Wrap::BehindText,
                (Some("run-through"), _) => Wrap::InFrontOfText,
                _ => Wrap::Square,
            };
            float.h_rel = match look("style:horizontal-rel").as_deref() {
                Some(v) if v.starts_with("page-content") => Anchor::Margin,
                Some(v) if v.starts_with("page") => Anchor::Page,
                _ => Anchor::Column,
            };
            float.v_rel = match look("style:vertical-rel").as_deref() {
                Some("page-content") => Anchor::Margin,
                Some("page") => Anchor::Page,
                _ if anchor == "page" => Anchor::Page,
                _ => Anchor::Paragraph,
            };
            float.h_align = match look("style:horizontal-pos").as_deref() {
                Some("center") => Some(FloatAlign::Center),
                Some("right") => Some(FloatAlign::End),
                Some("left") => Some(FloatAlign::Start),
                _ => None,
            };
            float.v_align = match look("style:vertical-pos").as_deref() {
                Some("middle") if float.v_rel != Anchor::Paragraph => Some(FloatAlign::Center),
                Some("bottom") if float.v_rel != Anchor::Paragraph => Some(FloatAlign::End),
                Some("top") => Some(FloatAlign::Start),
                _ => None,
            };
            (float.x, float.y) = (px, py);
            float.dist = look("fo:margin-left").or(look("fo:margin")).and_then(|v| length(&v)).unwrap_or(0.0).max(0.0);
            float.z = a.get("draw:z-index").and_then(|v| v.parse().ok()).unwrap_or(0);
        }
        let alt = ["svg:title", "svg:desc"].iter().find_map(|n| x.child(e, n)).map(|c| plain(x, c)).unwrap_or_default();
        if x.name(e) == "draw:g" {
            float.alt.text = alt;
            return self.group(x, e, float);
        }
        let fill = match look("draw:fill").as_deref() {
            Some("none") => None,
            _ => look("draw:fill-color").or(look("fo:background-color")).and_then(|v| props::color(&v)),
        };
        let line = match look("draw:stroke").as_deref() {
            Some("none") => None,
            Some(_) => Some(look("svg:stroke-color").and_then(|v| props::color(&v)).unwrap_or(wordcraft_doc::props::Rgb(0, 0, 0))),
            None => look("fo:border").and_then(|v| props::border(&v, 0.0)).map(|b| b.color.unwrap_or(wordcraft_doc::props::Rgb(0, 0, 0))),
        };
        let wide = look("svg:stroke-width").and_then(|v| length(&v)).or_else(|| look("fo:border").and_then(|v| props::border(&v, 0.0)).map(|b| b.width)).unwrap_or(0.75).max(0.25);
        // The first way of showing it that can be shown.
        for c in x.children(e) {
            match x.name(c) {
                "draw:image" => {
                    if let Some(media) = x.attr(c, "xlink:href").and_then(|h| self.picture(&h)) {
                        let (w, h) = if w > 0.0 && h > 0.0 { (w, h) } else { (w.max(72.0), h.max(72.0)) };
                        return Some(InlineObject::Image { media, w, h, alt, float, crop: [0.0; 4], ole: None });
                    }
                }
                "draw:text-box" => {
                    h = h.max(x.attr(c, "fo:min-height").and_then(|v| length(&v)).unwrap_or(0.0));
                    return Some(self.boxed(x, c, ShapeKind::TextBox, (w, h), float, fill, line, wide));
                }
                _ => {}
            }
        }
        let geometry = x.child(e, "draw:enhanced-geometry").map(|g| Attrs::of(x.tag(g)));
        let view = a.get("svg:viewBox").unwrap_or_default();
        let mut free = match (x.name(e), &geometry) {
            ("draw:polygon" | "draw:polyline", _) => a.get("draw:points").and_then(|p| drawing::polygon(p, view, x.name(e) == "draw:polygon")),
            ("draw:path", _) => a.get("svg:d").and_then(|d| drawing::outline(d, view, false)),
            (_, Some(g)) => g.get("draw:enhanced-path").and_then(|d| drawing::outline(d, g.get("svg:viewBox").unwrap_or("0 0 21600 21600"), true)),
            _ => None,
        };
        if let Some(g) = &geometry {
            let on = |k: &str| g.get(k) == Some("true");
            (float.flip_h, float.flip_v) = (on("draw:mirror-horizontal"), on("draw:mirror-vertical"));
        }
        let kind = match x.name(e) {
            "draw:ellipse" | "draw:circle" => ShapeKind::Ellipse,
            "draw:line" | "draw:connector" | "draw:measure" => ShapeKind::Line,
            "draw:custom-shape" => match geometry.as_ref().and_then(|g| g.get("draw:type")) {
                Some("ellipse") => ShapeKind::Ellipse,
                Some("round-rectangle") => ShapeKind::RoundedRectangle,
                Some("diamond" | "flowchart-decision") => ShapeKind::Diamond,
                Some("isosceles-triangle") => ShapeKind::Triangle,
                Some("right-triangle") => ShapeKind::RightTriangle,
                Some("right-arrow") => ShapeKind::Arrow,
                Some("left-arrow") => ShapeKind::ArrowLeft,
                Some("up-arrow") => ShapeKind::ArrowUp,
                Some("down-arrow") => ShapeKind::ArrowDown,
                Some("star5") => ShapeKind::Star,
                Some("heart") => ShapeKind::Heart,
                Some("flowchart-or") => ShapeKind::FlowchartOr,
                Some("rectangle") | None => ShapeKind::Rectangle,
                _ if free.is_some() => ShapeKind::Freeform,
                _ => ShapeKind::Rectangle,
            },
            _ if free.is_some() => ShapeKind::Freeform,
            "draw:rect" => ShapeKind::Rectangle,
            // A frame around something not shown, or a drawing of its own geometry.
            _ => {
                if w <= 0.0 && h <= 0.0 {
                    return None;
                }
                return Some(InlineObject::Shape { kind: ShapeKind::Rectangle, w, h, fill: None, stroke: Some(wordcraft_doc::props::Rgb(160, 160, 160)), stroke_width: 0.5, float, story: None, freeform: None, effects: Default::default(), extra: Default::default() });
            }
        };
        if kind != ShapeKind::Freeform {
            free = None;
        }
        let part = |k: &str| look(k).and_then(|v| v.strip_suffix('%').and_then(|v| v.parse::<f32>().ok())).map(|v| (v / 100.0).clamp(0.0, 1.0));
        if let (Some(f), Some(v)) = (&mut free, part("svg:stroke-opacity")) {
            f.alpha = v;
        }
        let clear = part("draw:opacity").map_or(0.0, |v| 1.0 - v);
        float.alt.text = alt;
        let mut o = self.boxed(x, e, kind, (w, h), float, fill.or((kind != ShapeKind::Line && look("draw:fill").is_none()).then_some(wordcraft_doc::props::Rgb(114, 159, 207))), line.or(look("draw:stroke").is_none().then_some(wordcraft_doc::props::Rgb(52, 101, 164))), wide);
        if let InlineObject::Shape { freeform, fill, .. } = &mut o {
            *freeform = free.map(Arc::new);
            if let Some(wordcraft_doc::fill::Fill::Solid { transparency, .. }) = fill {
                *transparency = clear;
            }
        }
        Some(o)
    }

    /// The drawings of a group, those of groups in it too, in a frame around them all.
    fn group(&mut self, x: &Xml, e: usize, mut float: Float) -> Option<InlineObject> {
        let mut leaves = Vec::new();
        let mut next: Vec<usize> = x.children(e).collect();
        next.reverse();
        while let Some(c) = next.pop() {
            match x.name(c) {
                "draw:g" => {
                    let at = next.len();
                    next.extend(x.children(c));
                    next[at..].reverse();
                }
                n if n.starts_with("draw:") || n.starts_with("dr3d:") => leaves.push(c),
                _ => {}
            }
        }
        leaves.truncate(wordcraft_doc::para::MAX_GROUP_CHILDREN);
        let mut children: Vec<GroupChild> = Vec::new();
        for c in leaves {
            let Some(mut obj) = self.drawing(x, c) else { continue };
            let Some(f) = obj.float_mut() else { continue };
            let at = (std::mem::take(&mut f.x), std::mem::take(&mut f.y));
            f.wrap = Wrap::Inline;
            children.push(GroupChild { x: at.0, y: at.1, obj });
        }
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        for c in &children {
            let (w, h, _) = c.obj.frame()?;
            b = [b[0].min(c.x), b[1].min(c.y), b[2].max(c.x + w), b[3].max(c.y + h)];
        }
        if children.is_empty() {
            return None;
        }
        for c in &mut children {
            (c.x, c.y) = (c.x - b[0], c.y - b[1]);
        }
        if float.wrap != Wrap::Inline {
            (float.x, float.y) = (b[0], b[1]);
        }
        let (w, h) = ((b[2] - b[0]).max(1.0), (b[3] - b[1]).max(1.0));
        Some(InlineObject::Group { w, h, float, ch_w: w, ch_h: h, children, canvas: None })
    }

    #[allow(clippy::too_many_arguments)]
    fn boxed(&mut self, x: &Xml, e: usize, kind: ShapeKind, size: (f32, f32), float: Float, fill: Option<wordcraft_doc::props::Rgb>, stroke: Option<wordcraft_doc::props::Rgb>, stroke_width: f32) -> InlineObject {
        let mut story = None;
        if self.boxes < 4 {
            self.boxes += 1;
            let b = self.blocks(x, e, &mut ListAt::default());
            self.boxes -= 1;
            let any = b.iter().any(|b| b.as_para().is_none_or(|p| !p.text.is_empty()));
            if kind == ShapeKind::TextBox || any {
                let b = if b.is_empty() { vec![wordcraft_doc::para_block(Paragraph::new())] } else { b };
                story = Some(self.doc.add_part(PartKind::TextBox, b));
            }
        }
        InlineObject::Shape { kind, w: size.0.max(1.0), h: size.1.max(if kind == ShapeKind::Line { 0.0 } else { 1.0 }), fill: fill.map(|color| wordcraft_doc::fill::Fill::Solid { color, transparency: 0.0 }), stroke, stroke_width, float, story, freeform: None, effects: Default::default(), extra: Default::default() }
    }

    fn table(&mut self, x: &Xml, t: usize, depth: usize) -> Option<Table> {
        let _ = depth;
        let mut out = Table::default();
        let look = x.attr(t, "table:style-name").and_then(|s| self.st.get("table", &s).cloned()).unwrap_or_default();
        let mut widths: Vec<Option<f32>> = Vec::new();
        for c in x.inside(t).filter(|c| x.name(*c) == "table:table-column" && x.above(*c, "table:table") == Some(t)) {
            let n = x.attr(c, "table:number-columns-repeated").and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).clamp(1, 63);
            let w = x.attr(c, "table:style-name").and_then(|s| self.st.get("table-column", &s).and_then(|k| k.len("style:column-width")));
            widths.extend(std::iter::repeat_n(w, n));
        }
        widths.truncate(63);
        let total = look.len("style:width").filter(|w| *w > 0.0);
        let known: f32 = widths.iter().flatten().sum();
        let free = widths.iter().filter(|w| w.is_none()).count().max(1);
        let each = ((total.unwrap_or(451.0) - known) / free as f32).max(20.0);
        out.grid = widths.iter().map(|w| w.unwrap_or(each).clamp(1.0, 4000.0)).collect();
        out.props = TableProps { width: total.or(Some(out.grid.iter().sum())), fixed: true, cell_margins: Some([0.0; 4]), ..Default::default() };
        out.props.align = match look.get("table:align") {
            Some("center") => Some(Align::Center),
            Some("right") => Some(Align::Right),
            _ => None,
        };
        out.props.indent = look.len("fo:margin-left").filter(|v| *v != 0.0 && out.props.align.is_none());
        let rows = super::rows(x, t);
        let cells = super::cells(x, &rows);
        for ((r, _), cells) in rows.into_iter().zip(cells) {
            let k = x.attr(r, "table:style-name").and_then(|s| self.st.get("table-row", &s).cloned()).unwrap_or_default();
            let mut row = Row::default();
            row.props = RowProps { height: k.len("style:row-height").or(k.len("style:min-row-height")), cant_split: k.get("fo:keep-together") == Some("always"), header: x.name(x.els[r].parent) == "table:table-header-rows", ..Default::default() };
            if row.props.height.is_some() {
                row.props.height_rule = if k.get("style:row-height").is_some() { wordcraft_doc::props::HeightRule::Exact } else { wordcraft_doc::props::HeightRule::AtLeast };
            }
            for c in cells {
                let col: usize = row.cells.iter().map(|c| c.span()).sum();
                let mut cell = Cell::empty();
                let covered = x.name(c) == "table:covered-table-cell";
                cell.props.span = x.attr(c, "table:number-columns-spanned").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1).clamp(1, 63);
                if covered {
                    cell.props.vmerge = VMerge::Continue;
                    cell.props.span = out.rows.last().and_then(|p: &Row| {
                        let mut at = 0;
                        p.cells.iter().find(|c| {
                            let was = at;
                            at += c.span();
                            was == col
                        }).map(|c| c.props.span)
                    }).unwrap_or(1);
                } else if x.attr(c, "table:number-rows-spanned").and_then(|v| v.parse::<u32>().ok()).unwrap_or(1) > 1 {
                    cell.props.vmerge = VMerge::Restart;
                }
                let k = x.attr(c, "table:style-name").map(|s| self.st.chain("table-cell", &s).into_iter().map(|k| k.1.clone()).collect::<Vec<_>>()).unwrap_or_default();
                let own: Vec<(String, String)> = k.iter().rev().flat_map(|k| k.own.clone()).collect();
                let get = |n: &str| own.iter().rev().find(|a| a.0 == n).map(|a| a.1.as_str());
                let tag = own.iter().fold("<a".to_string(), |s, (k, v)| lite_office::xml::set_attr(&format!("{s}>"), k, Some(v)).trim_end_matches('>').to_string());
                let a = Attrs::of(&tag);
                cell.props.borders = props::borders(&a);
                cell.props.shading = get("fo:background-color").and_then(props::color);
                cell.props.valign = match get("style:vertical-align") {
                    Some("middle") => Some(VAlign::Center),
                    Some("bottom") => Some(VAlign::Bottom),
                    Some("top") => Some(VAlign::Top),
                    _ => None,
                };
                let pad = a.len("fo:padding").unwrap_or(0.0);
                let side = |n: &str| a.len(&format!("fo:padding-{n}")).unwrap_or(pad);
                cell.props.margins = Some([side("top"), side("left"), side("bottom"), side("right")]);
                let w: f32 = out.grid.iter().skip(col).take(cell.span()).sum();
                cell.props.width = (w > 0.0).then_some(w);
                let b = self.blocks(x, c, &mut ListAt::default());
                if !b.is_empty() {
                    cell.blocks = b;
                }
                row.cells.push(cell);
            }
            if row.cells.is_empty() {
                row.cells.push(Cell::empty());
            }
            out.rows.push(row);
        }
        (!out.rows.is_empty()).then_some(out)
    }

    /// The page of a master page, without its headers.
    fn section(&self, master: &str) -> SectionProps {
        let mut s = SectionProps::default();
        let Some(l) = self.st.masters.get(master).and_then(|m| self.st.layouts.get(&m.0)) else {
            (s.page_w, s.page_h) = (595.3, 841.9);
            return s;
        };
        let get = |k: &str| l.page.iter().find(|a| a.0 == k).and_then(|a| length(&a.1));
        s.page_w = get("fo:page-width").filter(|v| *v > 50.0).unwrap_or(595.3);
        s.page_h = get("fo:page-height").filter(|v| *v > 50.0).unwrap_or(841.9);
        s.landscape = s.page_w > s.page_h;
        let all = get("fo:margin").unwrap_or(56.7);
        let side = |k: &str| get(k).unwrap_or(all).max(0.0);
        (s.header, s.footer) = (side("fo:margin-top"), side("fo:margin-bottom"));
        s.margin_top = s.header + l.header;
        s.margin_bottom = s.footer + l.footer;
        (s.margin_left, s.margin_right) = (side("fo:margin-left"), side("fo:margin-right"));
        if let Some(c) = &l.columns {
            s.columns = c.clone();
        }
        s.page_num_format = l.page.iter().find(|a| a.0 == "style:num-format").map_or(NumFormat::Decimal, |a| number_format(&a.1));
        s
    }

    /// Every section gets the page it is on, with its headers. `last`: the last one's.
    fn sections(&mut self, x: &Xml, last: String) -> (Vec<String>, HashSet<u32>) {
        let mut known: HashMap<String, SectionProps> = HashMap::new();
        let (mut masters, mut none) = (Vec::new(), HashSet::new());
        let mut body = std::mem::take(&mut self.doc.body);
        let mut before = (HeaderSet::default(), HeaderSet::default());
        let ends: Vec<Option<usize>> = body.iter().enumerate().filter(|(_, b)| b.as_para().is_some_and(|p| p.section.is_some())).map(|(i, _)| Some(i)).chain([None]).collect();
        for at in ends {
            let master = at.and_then(|i| self.ends.get(&body[i].as_para()?.rev).cloned()).unwrap_or_else(|| last.clone());
            let mut s = match known.get(&master) {
                Some(s) => s.clone(),
                None => {
                    let s = self.page(x, &master);
                    known.insert(master.clone(), s.clone());
                    s
                }
            };
            masters.push(master);
            // None of its own means the section before's here: an empty one says none.
            for (set, was, kind) in [(&mut s.headers, &before.0, PartKind::Header), (&mut s.footers, &before.1, PartKind::Footer)] {
                for (own, old) in [(&mut set.default, was.default), (&mut set.even, was.even), (&mut set.first, was.first.filter(|_| s.title_page))] {
                    if own.is_none() && old.is_some() {
                        let id = self.doc.add_part(kind, vec![wordcraft_doc::para_block(Paragraph::new())]);
                        none.insert(id);
                        *own = Some(id);
                    }
                }
            }
            before = (s.headers, s.footers);
            match at.map(|i| Arc::make_mut(&mut body[i])) {
                Some(Block::Para(p)) => {
                    if let Some(o) = &mut p.section {
                        s.start = o.start;
                        if s.start == SectionStart::Continuous {
                            s.columns = o.columns.clone();
                        }
                        **o = s;
                    }
                }
                _ => self.doc.last_section = s,
            }
        }
        self.doc.body = body;
        (masters, none)
    }

    /// The page of a master page.
    fn page(&mut self, x: &Xml, master: &str) -> SectionProps {
        let mut s = self.section(master);
        // Columns belong to the sections they came from.
        let story = |r: &mut Self, m: usize, name: &str, kind: PartKind| -> Option<u32> {
            let h = x.child(m, name).filter(|h| x.attr(*h, "style:display").as_deref() != Some("false"))?;
            let b = r.blocks(x, h, &mut ListAt::default());
            (!b.is_empty()).then(|| r.doc.add_part(kind, b))
        };
        let Some((_, next, e)) = self.st.masters.get(master).cloned() else {
            return s;
        };
        // A first page of its own is a master page that another follows.
        let after = next.filter(|n| n != master).and_then(|n| self.st.masters.get(&n).cloned().map(|m| (n, m)));
        if let Some((n, m)) = after {
            let first = (story(self, e, "style:header", PartKind::Header), story(self, e, "style:footer", PartKind::Footer));
            s = self.section(&n);
            (s.headers.first, s.footers.first) = first;
            s.title_page = true;
            s.headers.default = story(self, m.2, "style:header", PartKind::Header);
            s.footers.default = story(self, m.2, "style:footer", PartKind::Footer);
            s.headers.even = story(self, m.2, "style:header-left", PartKind::Header);
            s.footers.even = story(self, m.2, "style:footer-left", PartKind::Footer);
        } else {
            s.headers.default = story(self, e, "style:header", PartKind::Header);
            s.footers.default = story(self, e, "style:footer", PartKind::Footer);
            s.headers.even = story(self, e, "style:header-left", PartKind::Header);
            s.footers.even = story(self, e, "style:footer-left", PartKind::Footer);
            s.headers.first = story(self, e, "style:header-first", PartKind::Header).or(story(self, e, "loext:header-first", PartKind::Header));
            s.footers.first = story(self, e, "style:footer-first", PartKind::Footer).or(story(self, e, "loext:footer-first", PartKind::Footer));
            s.title_page = s.headers.first.is_some() || s.footers.first.is_some();
        }
        if s.headers.even.is_some() || s.footers.even.is_some() {
            self.doc.settings.even_odd_headers = true;
        }
        s
    }
}
