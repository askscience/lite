//! Writes the changes to a document into the .odt it was opened from: what was not
//! edited stays as it was, byte by byte.

use std::collections::{BTreeMap, HashMap, HashSet};

use lite_office::xml::{attrs, escape, set_attr, Edits, Xml, NONE};
use wordcraft_doc::para::{InlineObject, Paragraph, OBJ, PAGE_BREAK};
use wordcraft_doc::props::{CharProps, NumRef, ParaProps, VMerge};
use wordcraft_doc::section::{HeaderSet, SectionProps};
use wordcraft_doc::table::{Cell, Table};
use wordcraft_doc::{Block, Blocks, Document, StyleSheet};

use super::props::{self, cm, List};
use super::read::{style_name, Atom, Parts, Place, Read, CONTENT, STYLES};
use super::write::{letters, Gen};
use super::{cells, rows};
use crate::splice::diff::{self, units, Op};
use crate::splice::Lost;

type Done<T> = Result<T, Lost>;

fn no<T>(why: &'static str) -> Done<T> {
    if std::env::var_os("LITE_SPLICE_TRACE").is_some() {
        eprintln!("splice: {why}");
    }
    Err(Lost(why))
}

/// Paragraphs with a page break in their text become two: that is how the format says it.
/// Number 0 says "in no list": it stays with `zero`.
pub fn flat(d: &Document, zero: bool) -> Document {
    fn go(b: &Blocks, zero: bool) -> Blocks {
        let mut out = Vec::with_capacity(b.len());
        for x in b {
            match x.as_ref() {
                Block::Para(p) if p.text.contains(PAGE_BREAK) => {
                    let mut rest = p.clone();
                    let mut breaks = false;
                    while let Some(at) = rest.text.find(PAGE_BREAK) {
                        let Ok(mut tail) = rest.split_off(at) else { break };
                        let _ = tail.split_off(PAGE_BREAK.len_utf8()).map(|t| tail = t);
                        if breaks {
                            rest.props.page_break_before = Some(true);
                        }
                        // Nothing before the first break: the break is the paragraph's own.
                        if !rest.text.is_empty() || breaks {
                            out.push(std::sync::Arc::new(Block::Para(rest)));
                        }
                        breaks = true;
                        rest = tail;
                    }
                    rest.props.page_break_before = Some(true);
                    out.push(std::sync::Arc::new(Block::Para(rest)));
                }
                Block::Para(p) if !zero && p.props.numbering.is_some_and(|n| n.num == 0) => {
                    let mut p = p.clone();
                    p.props.numbering = None;
                    out.push(std::sync::Arc::new(Block::Para(p)));
                }
                Block::Table(t) if t.rows.iter().flat_map(|r| &r.cells).any(|c| has_break(&c.blocks, zero)) => {
                    let mut t = t.clone();
                    for c in t.rows.iter_mut().flat_map(|r| &mut r.cells) {
                        c.blocks = go(&c.blocks, zero);
                    }
                    out.push(std::sync::Arc::new(Block::Table(t)));
                }
                _ => out.push(x.clone()),
            }
        }
        out
    }
    fn has_break(b: &Blocks, zero: bool) -> bool {
        b.iter().any(|b| match b.as_ref() {
            Block::Para(p) => p.text.contains(PAGE_BREAK) || !zero && p.props.numbering.is_some_and(|n| n.num == 0),
            Block::Table(t) => t.rows.iter().flat_map(|r| &r.cells).any(|c| has_break(&c.blocks, zero)),
        })
    }
    let mut d = d.clone();
    if has_break(&d.body, zero) {
        d.body = go(&d.body, zero);
    }
    for (id, p) in &mut d.parts {
        if has_break(&p.blocks, zero) {
            p.blocks = go(&p.blocks, zero);
        }
        if let Some(q) = own_mark(*id, &p.blocks) {
            p.blocks[0] = std::sync::Arc::new(Block::Para(q));
        }
    }
    d
}

/// Puts `what` at the start of the first paragraph of `xml`.
fn into_first(xml: &mut String, what: &str) {
    let Some(at) = [xml.find("<text:p"), xml.find("<text:h")].into_iter().flatten().min() else { return };
    let Some(end) = xml[at..].find('>').map(|e| at + e) else { return };
    if xml[..end].ends_with('/') {
        let name = &xml[at + 1..at + 7];
        let close = format!(">{what}</{name}>");
        xml.replace_range(end - 1..=end, &close);
    } else {
        xml.insert_str(end + 1, what);
    }
}

/// Puts `what` in the first of the covered cells `xml`.
fn covering(xml: String, what: &str) -> String {
    const NONE: &str = "<table:covered-table-cell/>";
    if what.is_empty() {
        return xml;
    }
    xml.replacen(NONE, &format!("<table:covered-table-cell>{what}</table:covered-table-cell>"), 1)
}

/// The first paragraph of the note `id` without the note's own number, which the format
/// leaves to whoever shows it ([`super::numbered`]).
fn own_mark(id: u32, b: &Blocks) -> Option<Paragraph> {
    let p = b.first()?.as_para()?;
    let (off, _) = p.objects_with_offsets().find(|(_, o)| matches!(o, InlineObject::NoteRef { id: i, .. } if *i == id))?;
    let mut q = p.clone();
    let mut rest = q.split_off(off).ok()?;
    let mut tail = rest.split_off(OBJ.len_utf8()).ok()?;
    if off == 0 && tail.text.starts_with(' ') {
        tail = tail.split_off(1).ok()?;
    }
    q.text.push_str(&tail.text);
    q.runs.retain(|r| r.len > 0);
    q.runs.extend(tail.runs.into_iter().filter(|r| r.len > 0));
    q.objects.extend(tail.objects);
    // The same paragraph, for whoever looks up its place.
    (q.props, q.mark, q.section, q.rev) = (p.props.clone(), p.mark.clone(), p.section.clone(), p.rev);
    Some(q)
}

/// Where the paragraphs of the opened document are, by their revision number.
struct Places<'r> {
    of: HashMap<u64, &'r Place>,
    /// The part numbers of the opened document, by those of the file as read again.
    parts: HashMap<u32, u32>,
}

impl<'r> Places<'r> {
    fn find(base: &Document, read: &'r Read) -> Places<'r> {
        let mut p = Places { of: HashMap::new(), parts: HashMap::new() };
        p.blocks(base, read, &base.body, &read.doc.body);
        for (a, b) in base.sections().iter().zip(read.doc.sections()) {
            p.heads(base, read, &a.1.headers, &b.1.headers);
            p.heads(base, read, &a.1.footers, &b.1.footers);
        }
        p
    }

    fn heads(&mut self, base: &Document, read: &'r Read, a: &HeaderSet, b: &HeaderSet) {
        for (a, b) in [(a.default, b.default), (a.first, b.first), (a.even, b.even)] {
            if let (Some(a), Some(b)) = (a, b) {
                self.part(base, read, a, b);
            }
        }
    }

    fn part(&mut self, base: &Document, read: &'r Read, a: u32, b: u32) {
        if self.parts.insert(a, b).is_none() {
            if let (Some(x), Some(y)) = (base.parts.get(&a), read.doc.parts.get(&b)) {
                self.blocks(base, read, &x.blocks, &y.blocks);
            }
        }
    }

    fn blocks(&mut self, base: &Document, read: &'r Read, a: &Blocks, b: &Blocks) {
        let alike = |x: &Block, y: &Block| match (x, y) {
            (Block::Para(x), Block::Para(y)) => x.text == y.text,
            (Block::Table(x), Block::Table(y)) => x.rows.len() == y.rows.len(),
            _ => false,
        };
        for o in diff::diff(a.len(), b.len(), |i, j| alike(&a[i], &b[j])) {
            let Op::Same(i, j) = o else { continue };
            match (a[i].as_ref(), b[j].as_ref()) {
                (Block::Para(x), Block::Para(y)) => {
                    if let Some(at) = read.places.get(&y.rev) {
                        self.of.insert(x.rev, at);
                    }
                    for (o, n) in x.objects.iter().zip(&y.objects) {
                        match (o, n) {
                            (InlineObject::NoteRef { id: a, .. }, InlineObject::NoteRef { id: b, .. }) => self.part(base, read, *a, *b),
                            (InlineObject::CommentStart { id: a }, InlineObject::CommentStart { id: b }) => {
                                if let (Some(a), Some(b)) = (base.comments.get(a), read.doc.comments.get(b)) {
                                    self.part(base, read, a.part, b.part);
                                }
                            }
                            _ => {
                                for (a, b) in super::drawing::pairs(o, n) {
                                    self.part(base, read, a, b);
                                }
                            }
                        }
                    }
                }
                (Block::Table(x), Block::Table(y)) => {
                    for (r, s) in x.rows.iter().zip(&y.rows) {
                        for (c, d) in r.cells.iter().zip(&s.cells) {
                            self.blocks(base, read, &c.blocks, &d.blocks);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

/// A part of the file and what changes in it.
pub struct Part<'a> {
    name: &'static str,
    pub x: &'a Xml<'a>,
    pub edits: Edits,
    pub gen: Gen<'a>,
}

pub struct Save<'a> {
    base: &'a Document,
    now: &'a Document,
    places: Places<'a>,
    pub content: Part<'a>,
    pub styles: Part<'a>,
    /// Comments that changed without their text's place changing.
    touched: HashSet<u32>,
    masters: &'a [String],
    /// Headers the opened document has and its file has not.
    none: HashSet<u32>,
    /// Page layouts and master pages changed already: two sections can be on one.
    laid: HashSet<(usize, &'static str)>,
    /// What goes into master pages with nothing in them, by its place there.
    bare: BTreeMap<usize, BTreeMap<usize, String>>,
    /// The paragraphs of `base` by their revision number.
    known: HashMap<u64, &'a Paragraph>,
    /// And by their text, the first that has it.
    texts: HashMap<&'a str, &'a Paragraph>,
    /// The paragraphs that are still there.
    there: HashSet<u64>,
    /// The edits of notes, boxes and headers, made before those of the text.
    inner: HashMap<&'static str, Edits>,
}

/// The package with the changes, or `None` when there are none.
pub fn save(old: &Parts, base: &Document, now: &Document, read: &Read) -> Done<Option<Parts>> {
    let text = |n: &str| old.get(n).and_then(|b| std::str::from_utf8(b).ok()).ok_or(Lost("a part is missing"));
    let (c, s) = (text(CONTENT)?, text(STYLES)?);
    let (cx, sx) = (Xml::parse(c).ok_or(Lost("not well-formed"))?, Xml::parse(s).ok_or(Lost("not well-formed"))?);
    let mut content = Part { name: CONTENT, x: &cx, edits: Edits::default(), gen: Gen::new(now, "Lw", &[c, s]) };
    let styles = Part { name: STYLES, x: &sx, edits: Edits::default(), gen: Gen::new(now, "Mw", &[c, s]) };
    content.gen.known_lists = known_lists(&cx, &sx);
    let mut touched = HashSet::new();
    for (id, a) in &base.comments {
        let b = now.comments.get(id);
        if b.is_none_or(|b| b.resolved != a.resolved) || now.comments.iter().any(|(k, c)| c.parent == Some(*id) && !base.comments.contains_key(k)) {
            touched.insert(*id);
        }
    }
    let places = Places::find(base, read);
    let mut known: Vec<(&InlineObject, &str)> = Vec::new();
    for story in crate::splice::align::stories(base) {
        crate::splice::align::each(story, &mut |p| {
            let Some(pl) = places.of.get(&p.rev) else { return };
            let src = if pl.part == CONTENT { c } else { s };
            for (off, o) in p.objects_with_offsets() {
                // Notes and boxes only while their text is the file's.
                let same = match o {
                    InlineObject::Shape { .. } | InlineObject::Group { .. } => super::drawing::stories(o).iter().all(|id| base.parts.get(id).map(|p| &p.blocks) == now.parts.get(id).map(|p| &p.blocks)),
                    InlineObject::NoteRef { id, .. } => base.parts.get(id).map(|p| &p.blocks) == now.parts.get(id).map(|p| &p.blocks),
                    InlineObject::Image { .. } | InlineObject::Graphic { .. } | InlineObject::Opaque { .. } | InlineObject::Field { .. } => true,
                    _ => false,
                };
                if let Some(a) = pl.atoms.iter().find(|a| a.off == off).filter(|_| same) {
                    known.push((o, &src[a.from..a.to]));
                }
            }
        });
    }
    content.gen.known = known;
    let mut known: HashMap<u64, &Paragraph> = HashMap::new();
    let mut texts: HashMap<&str, &Paragraph> = HashMap::new();
    let mut there = HashSet::new();
    for story in crate::splice::align::stories(now) {
        crate::splice::align::each(story, &mut |p| {
            there.insert(p.rev);
        });
    }
    for story in crate::splice::align::stories(base) {
        crate::splice::align::each(story, &mut |p| {
            known.insert(p.rev, p);
            texts.entry(p.text.as_str()).or_insert(p);
        });
    }
    let none: HashSet<u32> = places.parts.iter().filter(|p| read.none.contains(p.1)).map(|p| *p.0).collect();
    let mut w = Save { base, now, places, content, styles, touched, masters: &read.masters, none, laid: HashSet::new(), bare: BTreeMap::new(), known, texts, there, inner: HashMap::new() };
    // Notes and boxes first: a paragraph that moves takes them along as they are now.
    for (id, p) in &base.parts {
        let Some(q) = now.parts.get(id) else { continue };
        if p.blocks != q.blocks && p.kind == q.kind && !w.none.contains(id) {
            w.story(&p.blocks, &q.blocks)?;
        }
    }
    for k in [CONTENT, STYLES] {
        let e = w.part(k).edits.clone();
        w.inner.insert(k, e);
    }
    w.story(&base.body, &now.body)?;
    w.comments()?;
    w.pages()?;
    w.sheet()?;
    w.finish(old)
}

/// The change that takes a list of attributes to another, on a start tag.
fn retag(tag: &str, was: &List, now: &List) -> String {
    let mut t = tag.to_string();
    for (k, v) in now.iter().filter(|a| !was.contains(a)) {
        t = set_attr(&t, k, Some(v));
    }
    for (k, _) in was.iter().filter(|a| !now.iter().any(|b| b.0 == a.0)) {
        t = set_attr(&t, k, None);
    }
    // One value for all sides gives way to the sides.
    for (all, side) in [("fo:margin", "fo:margin-"), ("fo:border", "fo:border-"), ("fo:padding", "fo:padding-")] {
        let Some(v) = attrs(&t).find(|a| a.0 == all).map(|a| a.1.to_string()) else { continue };
        if now.iter().any(|a| a.0.starts_with(side) && !was.contains(a)) {
            t = set_attr(&t, all, None);
            for s in ["top", "left", "bottom", "right"] {
                let k = format!("{side}{s}");
                if !attrs(&t).any(|a| a.0 == k) {
                    t = set_attr(&t, &k, Some(&v));
                }
            }
        }
    }
    t
}

fn sides(p: &ParaProps) -> ParaProps {
    ParaProps { style: None, numbering: None, outline_level: None, ..p.clone() }
}

/// `new` without the lists that lost all their items.
fn filled(old: &Xml, new: String) -> String {
    let hollow = |x: &Xml| x.named("text:list").filter(|e| x.children(*e).next().is_none()).collect::<Vec<_>>();
    if !hollow(old).is_empty() {
        return new;
    }
    let Some(x) = Xml::parse(&new) else { return new };
    let mut e = Edits::default();
    for l in hollow(&x) {
        e.put(x.range(l).0, x.range(l).1, "");
    }
    if e.is_empty() {
        return new;
    }
    e.apply(&new).unwrap_or(new)
}

impl<'a> Save<'a> {
    /// A file just written, for [`super::sections`] to go over.
    pub fn over(now: &'a Document, c: &'a Xml<'a>, s: &'a Xml<'a>) -> Save<'a> {
        let part = |name, x, prefix| {
            let mut gen = Gen::new(now, prefix, &[c.src, s.src]);
            gen.known_lists = known_lists(c, s);
            Part { name, x, edits: Edits::default(), gen }
        };
        Save { base: now, now, places: Places { of: HashMap::new(), parts: HashMap::new() }, content: part(CONTENT, c, "Ls"), styles: part(STYLES, s, "Ms"), touched: HashSet::new(), masters: &[], none: HashSet::new(), laid: HashSet::new(), bare: BTreeMap::new(), known: HashMap::new(), texts: HashMap::new(), there: HashSet::new(), inner: HashMap::new() }
    }
}

impl<'a> Part<'a> {
    pub fn auto(&self, family: &str, name: &str) -> Option<usize> {
        let x = self.x;
        let list = x.named("office:automatic-styles").next()?;
        x.children(list).find(|e| x.name(*e) == "style:style" && x.attr(*e, "style:name").as_deref() == Some(name) && x.attr(*e, "style:family").as_deref() == Some(family))
    }

    /// A style like the file's `name` with some of its properties changed.
    fn like(&mut self, family: &'static str, name: Option<&str>, element: &str, was: &List, now: &List, inner: Option<(&str, Option<String>)>, page: bool) -> String {
        let x = self.x;
        let Some(e) = name.and_then(|n| self.auto(family, n)) else {
            let parent = name.map_or(String::new(), |n| format!(" style:parent-style-name=\"{}\"", escape(n)));
            let a = retag(&format!("<{element}>"), &Vec::new(), &now.iter().filter(|a| !was.contains(a)).cloned().collect());
            let body = format!("{a}{}</{element}>", inner.and_then(|i| i.1).unwrap_or_default());
            return self.gen.style(family, &parent, &body);
        };
        let mut head = String::new();
        for (k, v, _) in attrs(x.tag(e)) {
            // A copy does not start the page the first one starts.
            if !matches!(k, "style:name" | "style:family") && !(page && k == "style:master-page-name") {
                head.push_str(&format!(" {k}=\"{v}\""));
            }
        }
        let mut body = String::new();
        let mut found = false;
        for c in x.children(e) {
            if x.name(c) != element {
                body.push_str(x.whole(c));
                continue;
            }
            found = true;
            let mut tag = retag(x.tag(c), was, now);
            if page {
                tag = set_attr(&set_attr(&tag, "style:page-number", None), "fo:break-before", now.iter().find(|a| a.0 == "fo:break-before").map(|a| a.1.as_str()));
            }
            let tag = tag.trim_end_matches('>').trim_end_matches('/').trim_end().to_string();
            let mut rest: String = x.children(c).filter(|k| inner.as_ref().is_none_or(|i| x.name(*k) != i.0)).map(|k| x.whole(k)).collect();
            if let Some((_, Some(t))) = &inner {
                rest.insert_str(0, t);
            }
            body.push_str(&format!("{tag}>{rest}</{element}>"));
        }
        if !found && !now.is_empty() || !found && inner.as_ref().is_some_and(|i| i.1.is_some()) {
            let a = retag(&format!("<{element}>"), &Vec::new(), now);
            body.insert_str(0, &format!("{a}{}</{element}>", inner.and_then(|i| i.1).unwrap_or_default()));
        }
        self.gen.style(family, &head, &body)
    }
}

/// The list styles of the file, by name.
fn known_lists(c: &Xml, s: &Xml) -> Vec<String> {
    [c, s].iter().flat_map(|x| x.named("text:list-style").filter_map(|e| x.attr(e, "style:name")).map(|v| v.into_owned()).collect::<Vec<_>>()).collect()
}

/// A paragraph cut in pieces: from where to where each goes, and which piece this is.
#[derive(Clone)]
struct Cut {
    pieces: std::rc::Rc<Vec<(usize, usize)>>,
    k: usize,
}

impl Cut {
    /// Whether what stands at `off` and shows nothing goes with this piece. What ends
    /// something stays with the letters before it, what starts something goes with those after.
    fn has(&self, off: usize, starts: bool) -> bool {
        let k = if starts { self.pieces.iter().rposition(|p| p.0 <= off) } else { self.pieces.iter().position(|p| off <= p.1) };
        k == Some(self.k)
    }
}

/// New paragraphs that are pieces of an old one: by the number of the new block, the old
/// one and the cut.
fn cuts(a: &Blocks, b: &Blocks, ops: &[Op], moved: &HashMap<usize, usize>) -> HashMap<usize, (usize, Cut)> {
    let mut out = HashMap::new();
    for (k, o) in ops.iter().enumerate() {
        let Op::Pair(i, j) = *o else { continue };
        let Some(p) = a[i].as_para() else { continue };
        let new = |o: &Op| match o {
            Op::Ins(j) if !moved.contains_key(j) && b[*j].as_para().is_some() => Some(*j),
            _ => None,
        };
        let mut all: Vec<usize> = ops[..k].iter().rev().map_while(new).collect();
        all.reverse();
        all.push(j);
        all.extend(ops[k + 1..].iter().map_while(new));
        let text = |j: usize| b[j].as_para().map_or("", |q| q.text.as_str());
        // As it was, cut only.
        let mut at = 0;
        let mut pieces = Vec::new();
        for j in &all {
            if p.text[at..].starts_with(text(*j)) {
                pieces.push((at, at + text(*j).len()));
                at += text(*j).len();
            }
        }
        if all.len() < 2 || pieces.len() != all.len() || at != p.text.len() {
            // Cut in two, and edited where it was cut.
            pieces.clear();
            let pairs: Vec<Vec<usize>> = all.windows(2).filter(|w| w.contains(&j)).map(<[usize]>::to_vec).collect();
            for two in pairs {
                let (l, r) = (text(two[0]), text(two[1]));
                let head: usize = p.text.chars().zip(l.chars()).take_while(|(a, b)| a == b).map(|c| c.0.len_utf8()).sum();
                let tail: usize = p.text.chars().rev().zip(r.chars().rev()).take_while(|(a, b)| a == b).map(|c| c.0.len_utf8()).sum();
                if head > 0 && tail > 0 && head + tail >= p.text.len() {
                    pieces = vec![(0, head), (head, p.text.len())];
                    all = two;
                    break;
                }
            }
        }
        let pieces = std::rc::Rc::new(pieces);
        for (k, j) in all.iter().enumerate().filter(|_| pieces.len() > 1) {
            out.insert(*j, (i, Cut { pieces: pieces.clone(), k }));
        }
    }
    out
}

fn is_list(n: &str) -> bool {
    matches!(n, "text:list" | "text:list-item" | "text:list-header")
}

/// The lists around an element, outermost first.
pub fn lists(x: &Xml, e: usize) -> Vec<usize> {
    let mut v = Vec::new();
    let mut p = x.els[e].parent;
    while p != NONE && is_list(x.name(p)) {
        v.push(p);
        p = x.els[p].parent;
    }
    v.reverse();
    v
}

/// Leaves the elements that end right after `at`, from the inside out.
fn climb(x: &Xml, at: &mut usize, open: &mut Vec<usize>) {
    while let Some(e) = open.last().copied() {
        if !x.text((*at, x.inner(e).1)).trim().is_empty() {
            break;
        }
        *at = x.range(e).1;
        open.pop();
    }
}

impl<'a> Save<'a> {
    fn part(&mut self, name: &str) -> &mut Part<'a> {
        if name == CONTENT {
            &mut self.content
        } else {
            &mut self.styles
        }
    }

    fn place(&self, p: &Paragraph) -> Option<&'a Place> {
        self.places.of.get(&p.rev).copied()
    }

    fn story(&mut self, a: &Blocks, b: &Blocks) -> Done<()> {
        if self.touched.is_empty() && a.len() == b.len() && a.iter().zip(b).all(|(x, y)| diff::same_block(x, y)) {
            return Ok(());
        }
        let mut first = None;
        crate::splice::align::each(a, &mut |p| first = first.or(self.place(p).map(|p| p.part)));
        let Some(part) = first else {
            if a == b {
                return Ok(());
            }
            return no("a story without a place");
        };
        self.blocks(part, a, b)
    }

    fn element(&self, x: &Xml, b: &Block) -> Option<usize> {
        match b {
            Block::Para(p) => self.place(p).map(|p| p.el),
            Block::Table(t) => {
                let mut e = None;
                for c in t.rows.iter().flat_map(|r| &r.cells) {
                    let mut found = None;
                    crate::splice::align::each(&c.blocks, &mut |p| found = found.or(self.place(p).map(|p| p.el)));
                    // Out through the tables inside this one.
                    let deep = c.blocks.iter().find_map(|b| b.as_table()).is_some();
                    if let Some(f) = found {
                        e = x.above(f, "table:table");
                        if !deep {
                            break;
                        }
                    }
                }
                let mut e = e?;
                // The one whose rows are these.
                while rows(x, e).len() != t.rows.len() {
                    e = x.above(e, "table:table")?;
                }
                Some(e)
            }
        }
    }

    fn blocks(&mut self, part: &'static str, a: &Blocks, b: &Blocks) -> Done<()> {
        let x = if part == CONTENT { self.content.x } else { self.styles.x };
        let ops = diff::blocks(a, b);
        // A paragraph that goes into a list, or out of one, goes to another place.
        let mut moved: HashMap<usize, usize> = HashMap::new();
        let mut list: Vec<Op> = Vec::with_capacity(ops.len());
        for o in ops {
            match o {
                Op::Pair(i, j) => {
                    let apart = match (a[i].as_para(), b[j].as_para()) {
                        (Some(p), Some(q)) => p.props.numbering != q.props.numbering,
                        (None, None) => false,
                        _ => true,
                    };
                    if apart {
                        moved.insert(j, i);
                        list.extend([Op::Del(i), Op::Ins(j)]);
                    } else {
                        list.push(o);
                    }
                }
                o => list.push(o),
            }
        }
        // What goes, with the list items and lists that are empty without it.
        let mut dead: HashSet<usize> = HashSet::new();
        for o in &list {
            if let Op::Del(i) = o {
                match self.element(x, &a[*i]) {
                    Some(mut e) => {
                        dead.insert(e);
                        while x.els[e].parent != NONE && is_list(x.name(x.els[e].parent)) && x.children(x.els[e].parent).all(|c| dead.contains(&c)) {
                            e = x.els[e].parent;
                            dead.insert(e);
                        }
                    }
                    None => return no("a paragraph without a place"),
                }
            }
        }
        // A list that starts at a number does so with the next item when the first goes.
        for e in dead.iter().filter(|e| x.name(**e) == "text:list-item") {
            let (Some(v), up) = (x.attr(*e, "text:start-value"), x.els[*e].parent) else { continue };
            if dead.contains(&up) {
                continue;
            }
            if let Some(n) = x.children(up).skip_while(|c| c != e).find(|c| !dead.contains(c)).filter(|n| x.name(*n) == "text:list-item" && x.attr(*n, "text:start-value").is_none()) {
                let (a, b) = x.els[n].open;
                self.part(part).edits.put(a, b, set_attr(x.tag(n), "text:start-value", Some(&v)));
            }
        }
        let top = |e: usize| {
            let mut e = e;
            while x.els[e].parent != NONE && dead.contains(&x.els[e].parent) {
                e = x.els[e].parent;
            }
            e
        };
        for e in &dead {
            if top(*e) == *e {
                let r = x.range(*e);
                self.part(part).edits.put(r.0, r.1, "");
            }
        }
        let unseen = self.unseen(x, a, &list, &moved);
        let cuts = cuts(a, b, &list, &moved);
        // New blocks stand after the last old one, or before the first.
        let mut before: Option<(usize, Option<NumRef>)> = None;
        let mut run: Option<NumRef> = None;
        // New blocks between the same two old ones: where, the lists open there, the text.
        let mut held: Option<(usize, Vec<usize>, String)> = None;
        for (k, o) in list.iter().enumerate() {
            if !matches!(o, Op::Ins(_)) {
                if let Some((at, open, text)) = held.take() {
                    self.part(part).edits.insert(at, between(x, &open, &text));
                }
            }
            match *o {
                Op::Same(i, _) => {
                    if let Some(e) = self.element(x, &a[i]) {
                        before = Some((e, a[i].as_para().and_then(|p| p.props.numbering)));
                        run = None;
                    }
                }
                Op::Del(i) => {
                    if let Some(e) = self.element(x, &a[i]) {
                        // A place that stays: after its own list item when that goes too.
                        before = Some((e, a[i].as_para().and_then(|p| p.props.numbering)));
                        run = None;
                    }
                }
                Op::Pair(i, j) => {
                    let Some(e) = self.element(x, &a[i]) else { return no("a paragraph without a place") };
                    match (a[i].as_ref(), b[j].as_ref()) {
                        (Block::Para(p), Block::Para(q)) => {
                            let near = |o: &Op| if let Op::Del(d) = o { a[*d].as_para() } else { None };
                            let beside: Vec<&Paragraph> = list[..k].iter().rev().map_while(near).chain(list[k + 1..].iter().map_while(near)).collect();
                            if cuts.contains_key(&j) || !self.join(part, p, q, &beside) {
                                self.para(part, p, q, cuts.get(&j).map(|c| &c.1))?;
                            }
                        }
                        (Block::Table(p), Block::Table(q)) => {
                            let kept = self.part(part).edits.clone();
                            if self.table(part, p, q, e).is_err() {
                                // Its cells do not line up any more: written anew.
                                let g = self.part(part);
                                g.edits = kept;
                                let new = g.gen.table(q);
                                let r = x.range(e);
                                g.edits.put(r.0, r.1, new);
                            }
                        }
                        _ => return no("a paragraph and a table"),
                    }
                    before = Some((e, a[i].as_para().and_then(|p| p.props.numbering)));
                    run = None;
                }
                Op::Ins(j) => {
                    let mut new = match (cuts.get(&j), b[j].as_para()) {
                        (Some((i, cut)), Some(q)) if a[*i].as_para().is_some_and(|p| self.place(p).is_some_and(|pl| pl.part == part)) => self.copy(part, a[*i].as_para().expect("a paragraph"), q, true, Some(cut))?,
                        _ => self.fresh(part, x, a, &list, k, &b[j], moved.get(&j).copied())?,
                    };
                    if let Some(u) = unseen.get(&k).filter(|u| !new.contains(u.as_str())) {
                        into_first(&mut new, u);
                    }
                    let num = b[j].as_para().and_then(|p| p.props.numbering);
                    if held.is_some() {
                        let text = self.listed(part, num, &new, run.is_some_and(|r| Some(r.num) == num.map(|n| n.num)));
                        if let Some(h) = &mut held {
                            h.2.push_str(&text);
                        }
                        run = num;
                        continue;
                    }
                    let (at, text) = match before {
                        Some((e, was)) => {
                            let t = top(e);
                            let item = lists(x, t).last().copied();
                            // Another item of the list the one before is in.
                            let same = num.is_some() && num == was && lists(x, e).iter().any(|l| x.name(*l) == "text:list-item");
                            if same && (dead.contains(&t) && x.name(t) == "text:list-item" || item.is_some_and(|i| x.name(i) == "text:list-item")) {
                                let i = if x.name(t) == "text:list-item" { t } else { item.expect("an item") };
                                (x.range(i).1, format!("<text:list-item>{new}</text:list-item>"))
                            } else {
                                let mut at = x.range(t).1;
                                let mut open = lists(x, t);
                                climb(x, &mut at, &mut open);
                                let text = self.listed(part, num, &new, run.is_some_and(|r| Some(r.num) == num.map(|n| n.num)));
                                held = Some((at, open, text));
                                run = num;
                                continue;
                            }
                        }
                        None => {
                            // Before everything there was.
                            let Some(e) = a.iter().find_map(|q| self.element(x, q)) else { return no("nothing to go by") };
                            let t = top(e);
                            let out = lists(x, t).first().copied().unwrap_or(t);
                            (x.range(out).0, self.listed(part, num, &new, run.is_some_and(|r| Some(r.num) == num.map(|n| n.num))))
                        }
                    };
                    run = num;
                    self.part(part).edits.insert(at, text);
                }
            }
        }
        if let Some((at, open, text)) = held {
            self.part(part).edits.insert(at, between(x, &open, &text));
        }
        Ok(())
    }

    /// Paragraphs that go and look empty, but hold what a page does not show (variables,
    /// marks): merged cells drop them. The number of the new block that takes it, and what.
    fn unseen(&self, x: &Xml, a: &Blocks, list: &[Op], moved: &HashMap<usize, usize>) -> HashMap<usize, String> {
        let mut out: HashMap<usize, String> = HashMap::new();
        for (k, o) in list.iter().enumerate() {
            let Op::Del(i) = o else { continue };
            let Some(p) = a[*i].as_para().filter(|p| p.text.is_empty() && p.objects.is_empty()) else { continue };
            let Some(e) = self.place(p).map(|pl| pl.el).filter(|e| x.children(*e).next().is_some()) else { continue };
            if moved.values().any(|m| m == i) {
                continue;
            }
            let gap = |o: &&(usize, &Op)| !matches!(o.1, Op::Same(..) | Op::Pair(..));
            let ops: Vec<(usize, &Op)> = list.iter().enumerate().collect();
            let new = |o: &&(usize, &Op)| matches!(o.1, Op::Ins(_));
            let to = ops[k..].iter().take_while(gap).find(new).or_else(|| ops[..k].iter().rev().take_while(gap).find(new));
            if let Some((n, _)) = to {
                let r = x.inner(e);
                out.entry(*n).or_default().push_str(&x.src[r.0..r.1]);
            }
        }
        out
    }

    /// The paragraphs of a cell that look empty but hold something, as the file has them.
    fn unseen_in(&self, x: &Xml, c: &Cell) -> String {
        let empty = c.blocks.iter().filter_map(|b| b.as_para()).filter(|p| p.text.is_empty() && p.objects.is_empty());
        let own = empty.filter_map(|p| self.place(p)).map(|p| p.el).filter(|e| x.children(*e).next().is_some());
        own.map(|e| &x.src[x.range(e).0..x.range(e).1]).collect()
    }

    fn listed(&mut self, part: &str, n: Option<NumRef>, xml: &str, goes_on: bool) -> String {
        match n {
            Some(n) => self.part(part).gen.listed(n, xml, goes_on),
            None => xml.to_string(),
        }
    }

    /// A new block, made from the file's own where it came from one.
    #[allow(clippy::too_many_arguments)]
    fn fresh(&mut self, part: &'static str, x: &Xml<'a>, a: &Blocks, ops: &[Op], k: usize, new: &std::sync::Arc<Block>, from: Option<usize>) -> Done<String> {
        for o in ops {
            if let Op::Del(i) = o {
                if diff::same_block(&a[*i], new) {
                    if let Some(e) = self.element(x, &a[*i]) {
                        return self.whole(part, x, e);
                    }
                }
            }
        }
        // The one that was here, before another with the same letters.
        let own = from.and_then(|i| a[i].as_para()).filter(|p| self.place(p).is_some());
        if let (Some(p), Some(q)) = (own.filter(|p| new.as_para().is_some_and(|q| q.text == p.text)), new.as_para()) {
            return self.copy(part, p, q, false, None);
        }
        if let Some(s) = self.moved(part, new) {
            return s;
        }
        let Block::Para(q) = new.as_ref() else { return Ok(self.part(part).gen.block(new)) };
        if let Some(p) = own {
            return self.copy(part, p, q, false, None);
        }
        let near = |o: &Op| match o {
            Op::Pair(i, _) | Op::Del(i) => a[*i].as_para().map(|p| (diff::para_alike(p, q), *i)),
            _ => None,
        };
        let found = ops[..k].iter().rev().take_while(|o| !matches!(o, Op::Same(..))).chain(ops[k..].iter().take_while(|o| !matches!(o, Op::Same(..)))).filter_map(near).filter(|(l, _)| *l > 0.03).max_by(|x, y| x.0.total_cmp(&y.0)).map(|x| x.1);
        let before = ops[..k].iter().rev().find_map(|o| if let Op::Same(i, _) | Op::Pair(i, _) | Op::Del(i) = o { Some(*i) } else { None });
        let src = found.or(before.filter(|i| a[*i].as_para().is_some_and(|p| p.props == q.props)));
        match src.and_then(|i| a[i].as_para()).filter(|p| self.place(p).is_some()) {
            Some(p) => self.copy(part, p, q, true, None),
            None => Ok(self.part(part).gen.block(new)),
        }
    }

    /// An element of the file, with what changed in the notes and boxes in it.
    fn whole(&self, part: &'static str, x: &Xml, e: usize) -> Done<String> {
        let r = x.range(e);
        self.inner.get(part).map(|i| i.within(r.0 + 1, r.1 - 1)).unwrap_or_default().apply_in(x.src, r.0, r.1).ok_or(Lost("overlapping changes"))
    }

    /// A paragraph that stood somewhere else in the same part, as the file has it.
    fn moved(&mut self, part: &'static str, b: &Block) -> Option<Done<String>> {
        let q = b.as_para()?;
        // Cut and pasted it is another one with the same letters.
        let p = self.known.get(&q.rev).filter(|p| **p == q).or_else(|| self.texts.get(q.text.as_str()).filter(|_| q.text.chars().any(char::is_alphanumeric) || !q.objects.is_empty())).copied()?;
        self.place(p).filter(|pl| pl.part == part && pl.atoms.iter().all(|a| a.from >= self.part(part).x.range(pl.el).0))?;
        Some(self.copy(part, p, q, self.there.contains(&p.rev), None))
    }

    /// `q` as a changed copy of the file's `p`; `again`: `p` stays too.
    fn copy(&mut self, part: &'static str, p: &Paragraph, q: &Paragraph, again: bool, cut: Option<&Cut>) -> Done<String> {
        let pl = self.place(p).ok_or(Lost("a paragraph without a place"))?;
        if pl.part != part {
            return Ok(self.part(part).gen.paragraph(q));
        }
        let kept = std::mem::take(&mut self.part(part).edits);
        let done = self.inline(pl, p, q, again, cut);
        let g = self.part(part);
        let mut mine = std::mem::replace(&mut g.edits, kept);
        done?;
        let r = g.x.range(pl.el);
        mine.append(self.inner.get(part).map(|e| e.within(r.0 + 1, r.1 - 1)).unwrap_or_default());
        let g = self.part(part);
        mine.outermost().apply_in(g.x.src, r.0, r.1).ok_or(Lost("overlapping changes"))
    }

    /// `q` is `p` with letters of a paragraph that went (two joined): those come from the
    /// file as they are, with what this program does not know of them.
    fn join(&mut self, part: &'static str, p: &Paragraph, q: &Paragraph, beside: &[&Paragraph]) -> bool {
        let x = self.part(part).x;
        let own = |s: &Self, p: &Paragraph| s.place(p).filter(|pl| pl.part == part && matches!(x.name(pl.el), "text:p" | "text:h") && !x.is_empty(pl.el) && pl.atoms.iter().all(|a| a.from >= x.range(pl.el).0)).map(|pl| pl.el);
        let Some(el) = own(self, p) else { return false };
        for g in beside {
            if own(self, g).is_none() {
                continue;
            }
            let Some((cut, behind)) = diff::joined(p, g, q) else { continue };
            // What a paragraph's own style says of its letters does not come along.
            let (mp, mg) = (props::text_attrs(&p.mark), props::text_attrs(&g.mark));
            if mp != mg && !mp.is_empty() {
                continue;
            }
            let (l, r) = (slice(q, 0, cut), slice(q, cut, q.text.len()));
            let (mine, mut theirs) = if behind { (l, r) } else { (r, l) };
            let mine = Paragraph { props: q.props.clone(), mark: q.mark.clone(), section: q.section.clone(), ..mine };
            (theirs.props, theirs.mark, theirs.section) = (g.props.clone(), g.mark.clone(), g.section.clone());
            let kept = self.part(part).edits.clone();
            let go = |s: &mut Self| -> Done<()> {
                let xml = s.copy(part, g, &theirs, false, None)?;
                let y = Xml::parse(&xml).ok_or(Lost("a joined paragraph"))?;
                let mut inner = y.text(y.inner(0)).to_string();
                if mp != mg {
                    if let Some(n) = s.part(part).gen.text_style(&g.mark) {
                        inner = format!("<text:span text:style-name=\"{}\">{inner}</text:span>", escape(&n));
                    }
                }
                if behind {
                    s.para(part, p, &mine, None)?;
                    s.part(part).edits.insert(x.els[el].close.0, inner);
                } else {
                    s.part(part).edits.insert(x.els[el].open.1, inner);
                    s.para(part, p, &mine, None)?;
                }
                Ok(())
            };
            if go(self).is_ok() {
                return true;
            }
            self.part(part).edits = kept;
        }
        false
    }

    fn para(&mut self, part: &'static str, p: &Paragraph, q: &Paragraph, cut: Option<&Cut>) -> Done<()> {
        let pl = self.place(p).ok_or(Lost("a paragraph without a place"))?;
        if pl.part != part {
            return no("a paragraph in another part");
        }
        self.inline(pl, p, q, false, cut)
    }

    /// The start tag the paragraph has now, when it is another.
    fn open(&mut self, pl: &Place, p: &Paragraph, q: &Paragraph, again: bool, plain: bool) -> Option<(String, &'static str)> {
        let g = self.part(pl.part);
        let x = g.x;
        let name = x.attr(pl.el, "text:style-name").map(|v| v.into_owned());
        let auto = name.as_deref().and_then(|n| g.auto("paragraph", n));
        // A copy of the paragraph that starts a page of its own does not start another.
        let page = again && auto.is_some_and(|e| x.attr(e, "style:master-page-name").is_some_and(|m| !m.is_empty()) || x.child(e, "style:paragraph-properties").is_some_and(|c| x.attr(c, "fo:break-before").is_some_and(|b| b != "auto")) && q.props.page_break_before != Some(true));
        let (w, n) = (sides(&p.props), sides(&q.props));
        let style = p.props.style != q.props.style || p.props.outline_level != q.props.outline_level;
        if w == n && !style && !page {
            return None;
        }
        if style {
            // The text's own look came from the automatic style: it goes along, unless
            // nothing has it any more.
            let text = auto.and_then(|e| x.child(e, "style:text-properties")).map_or("", |c| if plain { "" } else { x.whole(c) });
            let mut own = q.props.clone();
            own.numbering = None;
            let t = g.gen.open(&own, text);
            return Some(t);
        }
        let tabs = (w.tabs != n.tabs).then(|| ("style:tab-stops", props::tabs_xml(&n)));
        let new = g.like("paragraph", name.as_deref().or(Some("Standard")), "style:paragraph-properties", &props::para_attrs(&w), &props::para_attrs(&n), tabs, page);
        let tag = set_attr(x.tag(pl.el), "text:style-name", Some(&new));
        let kind = if x.name(pl.el) == "text:h" { "text:h" } else { "text:p" };
        Some((tag.trim_end_matches('>').trim_end_matches('/').trim_end().to_string() + ">", kind))
    }

    /// The edits that turn the file's paragraph `p` into `q`. `again`: into a second one.
    /// `cut`: `q` is a piece of it.
    fn inline(&mut self, pl: &'a Place, p: &Paragraph, q: &Paragraph, again: bool, cut: Option<&Cut>) -> Done<()> {
        let x = if pl.part == CONTENT { self.content.x } else { self.styles.x };
        let el = pl.el;
        if x.name(el) == "office:text" {
            // Only drawings on the page: the text gets a paragraph of its own.
            let mut own = Paragraph { objects: Vec::new(), text: String::new(), runs: Vec::new(), ..q.clone() };
            for (r, c) in q.run_ranges() {
                let t: String = q.text[r].chars().filter(|c| *c != OBJ).collect();
                if !t.is_empty() {
                    own.runs.push(wordcraft_doc::Run { len: t.len(), props: c.clone() });
                    own.text.push_str(&t);
                }
            }
            let g = self.part(pl.part);
            let xml = g.gen.paragraph(&own);
            g.edits.insert(x.els[el].close.0, xml);
            return Ok(());
        }
        // What the paragraph's automatic style gives its letters, when a new style took it off.
        let own = p.mark.clone();
        let has = |c: &CharProps| props::text_attrs(&own).iter().any(|a| props::text_attrs(c).contains(a));
        let plain = p.props.style != q.props.style && !q.runs.iter().any(|r| r.len > 0 && has(&r.props));
        let open = self.open(pl, p, q, again, plain);
        let base = look(&self.now.styles, &q.props);
        // Drawings on the page that the paragraph holds stand before it in the file.
        let lead = pl.atoms.iter().take_while(|s| s.from < x.range(el).0).count();
        if x.is_empty(el) {
            let kept = p.objects.iter().take(lead).zip(&q.objects).take_while(|(a, b)| a == b).count();
            let mut own = q.clone();
            for _ in 0..kept {
                // Wherever among the letters it is now.
                if let Some(i) = own.text.find(OBJ) {
                    let mut tail = own.split_off(i).map_err(|_| Lost("a cut out of place"))?;
                    let rest = tail.split_off(OBJ.len_utf8()).map_err(|_| Lost("a cut out of place"))?;
                    own.text.push_str(&rest.text);
                    own.runs.extend(rest.runs);
                    own.objects.extend(rest.objects);
                }
            }
            let g = self.part(pl.part);
            if !again {
                for s in &pl.atoms[kept..lead] {
                    g.edits.put(s.from, s.to, "");
                }
            }
            let body = g.gen.inline(&own, None, None);
            let (tag, name) = open.unwrap_or_else(|| (x.tag(el).trim_end_matches('>').trim_end_matches('/').trim_end().to_string() + ">", if x.name(el) == "text:h" { "text:h" } else { "text:p" }));
            let tag = if again { set_attr(&tag, "xml:id", None) } else { tag };
            let r = x.range(el);
            g.edits.put(r.0, r.1, format!("{tag}{body}</{name}>"));
            return Ok(());
        }
        let mut out = Edits::default();
        if open.is_some() || again && x.attr(el, "xml:id").is_some() {
            let (tag, name) = open.unwrap_or_else(|| (x.tag(el).to_string(), if x.name(el) == "text:h" { "text:h" } else { "text:p" }));
            let tag = if again { set_attr(&tag, "xml:id", None) } else { tag };
            let e = &x.els[el];
            out.put(e.open.0, e.open.1, tag);
            if name != x.name(el) {
                out.put(e.close.0, e.close.1, format!("</{name}>"));
            }
        }
        let all: &[Atom] = &pl.atoms;
        let (a, b) = (units(p), units(q));
        let mut at: Vec<usize> = Vec::with_capacity(a.len());
        let mut k = 0;
        for u in &a {
            while k + 1 < all.len() && all[k].off + all[k].len <= u.off {
                k += 1;
            }
            at.push(k);
        }
        if a.len() > at.len() || (!a.is_empty() && all.is_empty()) {
            return no("letters without a place");
        }
        let many = |s: &Atom| p.text[s.off..s.off + s.len].chars().count() > 1;
        let mut ops = diff::diff(a.len(), b.len(), |i, j| diff::same_letter(&a[i], &b[j]));
        // A piece that cannot be cut goes or stays as one.
        let mut whole = vec![false; all.len()];
        let mut last: Option<usize> = None;
        for o in &ops {
            match *o {
                Op::Del(i) => {
                    whole[at[i]] |= many(&all[at[i]]) && a[i].props.del.is_none();
                    last = Some(i);
                }
                Op::Same(i, _) => last = Some(i),
                Op::Ins(_) => {
                    if let Some(i) = last.filter(|i| at.get(i + 1) == Some(&at[*i]) && a[*i].props.del.is_none()) {
                        whole[at[i]] = true;
                    }
                }
                Op::Pair(..) => {}
            }
        }
        // A drawing on the page that another paragraph holds now stays where it is.
        if lead > 0 {
            let now = self.now;
            ops.retain(|o| match *o {
                Op::Del(i) if at[i] < lead => !a[i].obj.is_some_and(|o| {
                    let mut any = false;
                    crate::splice::align::each(&now.body, &mut |p| any |= p.objects.contains(o));
                    any
                }),
                _ => true,
            });
        }
        // Text a tracked change deleted is one piece in the file: it stays while any of it does.
        let mut left: HashSet<usize> = HashSet::new();
        for o in &ops {
            if let Op::Same(i, _) = *o {
                if a[i].props.del.is_some() {
                    left.insert(at[i]);
                }
            }
        }
        ops.retain(|o| !matches!(*o, Op::Del(i) if left.contains(&at[i])) && !matches!(*o, Op::Ins(j) if b[j].props.del.is_some()));
        ops = ops
            .into_iter()
            .flat_map(|o| match o {
                Op::Same(i, j) if whole[at[i]] || a[i].props.link != b[j].props.link => vec![Op::Del(i), Op::Ins(j)],
                o => vec![o],
            })
            .collect();

        let mut dead = vec![false; all.len()];
        for o in &ops {
            if let Op::Del(i) = o {
                dead[at[*i]] = true;
            }
        }
        // Groups of new letters, each after the old ones before it.
        let mut groups: Vec<(Option<usize>, usize, usize)> = Vec::new();
        let mut before: Option<usize> = None;
        for o in &ops {
            match *o {
                Op::Same(i, _) => before = Some(i),
                Op::Del(i) => {
                    // Letters replaced one by one: the new ones go in together, first.
                    if !groups.last().is_some_and(|g| g.2 > g.1 && g.0.map_or(0, |i| i + 1) <= i && (g.0.map_or(0, |i| i + 1)..=i).all(|k| dead[at[k]])) {
                        before = Some(i);
                    }
                }
                Op::Ins(j) => match groups.last_mut() {
                    Some(g) if g.2 == j && (g.0 == before || g.0.is_none() && before.is_none()) => g.2 = j + 1,
                    _ => groups.push((before, j, j + 1)),
                },
                Op::Pair(..) => {}
            }
        }
        let end = |k: usize| b.get(k).map_or(q.text.len(), |u| u.off);
        let mut grown: Vec<usize> = Vec::new();
        let mut spots: Vec<(usize, String)> = Vec::new();
        // The look the file's own spans give once the style's is off.
        let left = |c: &CharProps| if plain { without(c, &own) } else { c.clone() };
        let changed: HashSet<usize> = ops.iter().filter_map(|o| if let Op::Same(i, j) = *o { (left(a[i].props) != *b[j].props).then_some(i) } else { None }).collect();
        for (before, from, to) in groups {
            // Never outside the paragraph.
            let before = before.filter(|k| at[*k] >= lead);
            let mut next = before.map_or(0, |k| k + 1).max(at.iter().take_while(|k| **k < lead).count());
            while before.is_some_and(|k| at.get(next) == Some(&at[k])) {
                next += 1;
            }
            // Beside a letter that looks the same the text just goes there.
            let same = b[from..to].iter().all(|u| u.props == b[from].props && u.obj.is_none());
            let host = [before.map(|k| (k, true)), (next < a.len()).then_some((next, false))].into_iter().flatten().find(|(k, _)| {
                let s = &all[at[*k]];
                same && a[*k].props == b[from].props && s.text && !changed.contains(k)
            });
            let (prev, foll) = (from.checked_sub(1).map(|k| b[k].ch), b.get(to).map(|u| u.ch));
            if let Some((k, after)) = host {
                let s = &all[at[k]];
                let xml = letters(&q.text[b[from].off..end(to)], prev, foll);
                spots.push((if after { s.to } else { s.from }, xml));
                grown.push(s.parent);
                continue;
            }
            let piece = slice(q, b[from].off, end(to));
            let xml = self.part(pl.part).gen.inline(&piece, prev, foll);
            // Out of the spans and links it does not belong in.
            let link = &b[from].props.link;
            let (mut spot, s) = match (before, a.get(next)) {
                (Some(k), _) => (all[at[k]].to, Some((k, true))),
                (None, Some(_)) => (all[at[next]].from, Some((next, false))),
                (None, None) => (x.inner(el).0, None),
            };
            let mut close = String::new();
            let mut again_open = String::new();
            if let Some((k, after)) = s {
                let mut way = Vec::new();
                let mut e = all[at[k]].parent;
                while e != el && e != NONE {
                    way.push(e);
                    e = x.els[e].parent;
                }
                way.reverse();
                let cut = way.iter().position(|e| match x.name(*e) {
                    "text:span" => true,
                    "text:a" => a[k].props.link != *link,
                    _ => false,
                });
                let mut open: Vec<usize> = cut.map_or(Vec::new(), |c| way[c..].to_vec());
                if after {
                    climb(x, &mut spot, &mut open);
                } else {
                    while let Some(e) = open.last().copied().filter(|e| x.inner(*e).0 == spot) {
                        spot = x.range(e).0;
                        open.pop();
                    }
                }
                for e in open.iter().rev() {
                    close.push_str(&format!("</{}>", x.name(*e)));
                    grown.push(*e);
                }
                again_open = open.iter().map(|e| x.tag(*e)).collect();
                let kept = way.iter().any(|e| x.name(*e) == "text:a" && cut.is_none_or(|c| !way[c..].contains(e)));
                let xml = if kept { bare(&xml) } else { xml.clone() };
                spots.push((spot, format!("{close}{xml}{again_open}")));
                continue;
            }
            spots.push((spot, format!("{close}{xml}{again_open}")));
        }

        // Another look for letters that stay: a span around them, in their own element.
        let mut i = 0;
        while i < ops.len() {
            let Op::Same(l, j) = ops[i] else {
                i += 1;
                continue;
            };
            if left(a[l].props) == *b[j].props {
                i += 1;
                continue;
            }
            let (from, parent) = (l, all[at[l]].parent);
            let mut to = l;
            let mut k = i + 1;
            while k < ops.len() {
                match ops[k] {
                    Op::Same(m, n) if all[at[m]].parent == parent && a[m].props == a[l].props && b[n].props == b[j].props => to = m,
                    Op::Del(_) => {}
                    _ => break,
                }
                k += 1;
            }
            let (mut w, mut n) = (left(a[l].props), b[j].props.clone());
            for c in [&mut w, &mut n] {
                (c.link, c.ins, c.del, c.fmt_change) = (None, None, None, None);
            }
            let list = props::text_change(&w, &n, &base);
            let named = (w.style != n.style).then(|| n.style.as_deref().map(style_name)).flatten();
            let g = self.part(pl.part);
            let style = match (list.is_empty(), named) {
                (true, None) => None,
                (true, Some(s)) => Some(s),
                (false, s) => {
                    let body = retag("<style:text-properties/>", &Vec::new(), &list);
                    Some(g.gen.style("text", &s.map_or(String::new(), |s| format!(" style:parent-style-name=\"{}\"", escape(&s))), &body))
                }
            };
            if let Some(s) = style {
                out.insert(all[at[from]].from, format!("<text:span text:style-name=\"{}\">", escape(&s)));
                // Before what comes in after it at the same place.
                out.insert(all[at[to]].to, "</text:span>");
                grown.push(parent);
            }
            i = k.max(i + 1);
        }

        // Letters that go, and the spans with nothing left in them.
        let mut gone: Vec<(usize, usize)> = all.iter().zip(&dead).enumerate().filter(|(k, (_, d))| **d && !(again && *k < lead)).map(|(_, (s, _))| (s.from, s.to)).collect();
        let mut silent: Vec<usize> = Vec::new();
        for e in x.inside(el).filter(|e| !matches!(x.name(*e), "text:span" | "text:a" | "text:meta" | "text:ruby" | "text:ruby-base")) {
            let r = x.range(e);
            let hidden = all.iter().any(|s| s.from <= r.0 && r.1 <= s.to);
            let inner = silent.iter().any(|s| x.range(*s).0 <= r.0 && r.1 <= x.range(*s).1);
            if !hidden && !inner {
                silent.push(e);
            }
        }
        // They stay with this paragraph, or with the piece they stood in.
        let stays = |e: usize| match cut {
            Some(c) => c.has(all.iter().find(|s| s.from >= x.range(e).0).map_or(p.text.len(), |s| s.off), x.name(e).ends_with("-start")),
            None => !again,
        };
        gone.extend(silent.iter().filter(|e| !stays(**e)).map(|e| x.range(*e)));
        for e in x.inside(el).filter(|e| matches!(x.name(*e), "text:span" | "text:a")) {
            let r = x.range(e);
            let mut mine = all.iter().zip(&dead).filter(|(s, _)| r.0 <= s.from && s.to <= r.1).peekable();
            let quiet = !silent.iter().any(|s| stays(*s) && r.0 <= x.range(*s).0 && x.range(*s).1 <= r.1);
            let had = mine.peek().is_some();
            if mine.all(|(_, d)| *d) && (had || again) && quiet && !grown.iter().any(|g| *g == e || x.range(*g).0 >= r.0 && x.range(*g).1 <= r.1) {
                gone.push(r);
            }
        }
        // Spaces that met each other, or an edge, are spelled out.
        let mut prev: Option<char> = None;
        for (k, o) in ops.iter().enumerate() {
            match *o {
                Op::Same(i, j) => {
                    let s = &all[at[i]];
                    if a[i].ch == ' ' && s.text {
                        let next = b.get(j + 1).map(|u| u.ch);
                        let was_next = a.get(i + 1).map(|u| u.ch);
                        let lost = prev.is_none_or(|p| p == ' ') && i.checked_sub(1).map(|k| a[k].ch) != prev;
                        let ends = next.is_none() && was_next.is_some();
                        if lost || ends {
                            gone.push((s.from, s.to));
                            spots.push((s.from, "<text:s/>".into()));
                        }
                    }
                    let _ = k;
                    prev = Some(b[j].ch);
                }
                Op::Ins(j) => prev = Some(b[j].ch),
                _ => {}
            }
        }
        gone.sort_unstable_by_key(|r| (r.0, usize::MAX - r.1));
        let mut done = 0;
        for (f, t) in gone {
            if t > done {
                out.put(f, t, "");
                done = t;
            }
        }
        for (at, s) in spots {
            out.insert(at, s);
        }
        self.part(pl.part).edits.append(out);
        Ok(())
    }

    fn table(&mut self, part: &'static str, p: &Table, q: &Table, el: usize) -> Done<()> {
        let x = if part == CONTENT { self.content.x } else { self.styles.x };
        let own = rows(x, el);
        let line: Vec<Vec<usize>> = cells(x, &own);
        if own.len() != p.rows.len() || !line.iter().zip(&p.rows).all(|(c, r)| c.len() == r.cells.len()) {
            return no("a table that does not line up");
        }
        if p.grid != q.grid {
            let cols: Vec<usize> = x.inside(el).filter(|c| x.name(*c) == "table:table-column" && x.above(*c, "table:table") == Some(el)).collect();
            let (Some(a), Some(z)) = (cols.first(), cols.last()) else { return no("a table without columns") };
            if x.els[*a].parent != x.els[*z].parent {
                return no("columns in groups");
            }
            let g = self.part(part);
            let new: String = q.grid.iter().map(|w| g.gen.column(*w)).collect();
            g.edits.put(x.range(*a).0, x.range(*z).1, new);
        }
        if p.props.width != q.props.width || p.props.align != q.props.align || p.props.indent != q.props.indent || (p.grid.iter().sum::<f32>() - q.grid.iter().sum::<f32>()).abs() > 0.5 {
            let list = |t: &Table| -> List {
                let mut l: List = vec![("style:width", cm(t.grid.iter().sum()))];
                l.extend(t.props.align.map(|a| ("table:align", match a {
                    wordcraft_doc::props::Align::Center => "center",
                    wordcraft_doc::props::Align::Right => "right",
                    _ => "margins",
                }.to_string())));
                l.extend(t.props.indent.map(|v| ("fo:margin-left", cm(v))));
                l
            };
            let name = x.attr(el, "table:style-name").map(|v| v.into_owned());
            let g = self.part(part);
            let new = g.like("table", name.as_deref(), "style:table-properties", &list(p), &list(q), None, false);
            let (a, b) = x.els[el].open;
            g.edits.put(a, b, set_attr(x.tag(el), "table:style-name", Some(&new)));
        }
        let ops = diff::pairs(diff::diff(p.rows.len(), q.rows.len(), |i, j| p.rows[i] == q.rows[j]), |i, j| crate::splice::docx::row_alike(&p.rows[i], &q.rows[j]).max(if i == j && p.rows.len() == q.rows.len() { 0.2 } else { 0.0 }));
        let (reach_was, reach) = (super::write::reaches(p), super::write::reaches(q));
        let mut at = own.first().map_or(x.inner(el).1, |r| x.range(r.0).0);
        for (k, o) in ops.iter().enumerate() {
            match *o {
                Op::Same(i, j) => {
                    at = x.range(own[i].0).1;
                    // The same cells, over more or fewer rows.
                    for (c, e) in line[i].iter().enumerate().filter(|(c, _)| reach_was[i][*c] != reach[j][*c]) {
                        let (f, t) = x.els[*e].open;
                        self.part(part).edits.put(f, t, spanned(x.tag(*e), q.rows[j].cells[c].span(), reach[j][c]));
                    }
                }
                Op::Del(i) => {
                    let r = x.range(own[i].0);
                    self.part(part).edits.put(r.0, r.1, "");
                    at = r.1;
                }
                Op::Pair(i, j) => {
                    let (a, b) = (&p.rows[i], &q.rows[j]);
                    let e = own[i].0;
                    at = x.range(e).1;
                    if a.props != b.props {
                        let name = x.attr(e, "table:style-name").map(|v| v.into_owned());
                        let g = self.part(part);
                        let new = g.like("table-row", name.as_deref(), "style:table-row-properties", &Gen::row_attrs(&a.props), &Gen::row_attrs(&b.props), None, false);
                        let (f, t) = x.els[e].open;
                        g.edits.put(f, t, set_attr(x.tag(e), "table:style-name", Some(&new)));
                    }
                    let cops = diff::pairs(diff::diff(a.cells.len(), b.cells.len(), |c, d| a.cells[c] == b.cells[d]), |c, d| crate::splice::docx::cell_alike(&a.cells[c], &b.cells[d]));
                    let mut spot = line[i].first().map_or(x.inner(e).1, |c| x.range(*c).0);
                    // What the cells that go hold and a page does not show: it stays in the
                    // cells the merged one covers.
                    let mut loose: String = cops.iter().filter_map(|o| if let Op::Del(c) = o { Some(self.unseen_in(x, &a.cells[*c])) } else { None }).collect();
                    for (n, o) in cops.iter().enumerate() {
                        match *o {
                            Op::Del(c) => {
                                let r = (x.range(line[i][c]).0, after_cell(x, line[i][c], a.cells[c].span()));
                                self.part(part).edits.put(r.0, r.1, "");
                                spot = r.1;
                            }
                            Op::Ins(d) => {
                                let like = cops[..n].iter().rev().chain(&cops[n..]).find_map(|o| if let Op::Same(c, _) | Op::Pair(c, _) = o { Some(*c) } else { None });
                                let new = self.cell(part, x, &b.cells[d], reach[j][d], like.map(|c| (&a.cells[c], line[i][c])))?;
                                self.part(part).edits.insert(spot, new);
                            }
                            Op::Same(c, d) | Op::Pair(c, d) => {
                                let (old, new, e) = (&a.cells[c], &b.cells[d], line[i][c]);
                                let end = after_cell(x, e, old.span());
                                spot = end;
                                let hidden = (x.name(e) == "table:covered-table-cell", reach[j][d] == 0);
                                if hidden.0 != hidden.1 {
                                    // A cell another one reaches into now, or no more.
                                    let mut xml = self.cell(part, x, new, reach[j][d], None)?;
                                    if hidden.1 {
                                        xml = covering(xml, &(self.unseen_in(x, old) + &std::mem::take(&mut loose)));
                                    }
                                    self.part(part).edits.put(x.range(e).0, end, xml);
                                    continue;
                                }
                                if old.span() != new.span() {
                                    let had = x.range(e).1;
                                    let xml = match new.span().checked_sub(old.span()) {
                                        Some(more) => x.src[had..end].to_string() + &covering("<table:covered-table-cell/>".repeat(more), &std::mem::take(&mut loose)),
                                        None => "<table:covered-table-cell/>".repeat(new.span() - 1),
                                    };
                                    self.part(part).edits.put(had, end, xml);
                                }
                                if hidden.1 {
                                    continue;
                                }
                                let mut tag = x.tag(e).to_string();
                                let (w, n) = (Gen::cell_attrs(&old.props), Gen::cell_attrs(&new.props));
                                if w != n {
                                    let name = x.attr(e, "table:style-name").map(|v| v.into_owned());
                                    let g = self.part(part);
                                    let s = g.like("table-cell", name.as_deref(), "style:table-cell-properties", &w, &n, None, false);
                                    tag = set_attr(&tag, "table:style-name", Some(&s));
                                }
                                if old.span() != new.span() || reach_was[i][c] != reach[j][d] {
                                    tag = spanned(&tag, new.span(), reach[j][d]);
                                }
                                let empty = old.blocks != new.blocks && x.children(e).next().is_none();
                                if empty {
                                    // Nothing was in it.
                                    let g = self.part(part);
                                    let body = g.gen.blocks(&new.blocks);
                                    let r = x.range(e);
                                    let tag = tag.trim_end_matches('>').trim_end_matches('/').trim_end();
                                    g.edits.put(r.0, r.1, format!("{tag}>{body}</{}>", x.name(e)));
                                    continue;
                                }
                                if tag != x.tag(e) {
                                    let (f, t) = x.els[e].open;
                                    self.part(part).edits.put(f, t, tag);
                                }
                                if old.blocks != new.blocks {
                                    self.blocks(part, &old.blocks, &new.blocks)?;
                                }
                            }
                        }
                    }
                }
                Op::Ins(j) => {
                    let new = &q.rows[j];
                    let like = ops[..k].iter().rev().chain(&ops[k..]).find_map(|o| if let Op::Same(i, _) | Op::Pair(i, _) = o { Some(*i) } else { None });
                    let Some(i) = like else { return no("a row like no other") };
                    let mut row = x.tag(own[i].0).to_string();
                    for (c, cell) in new.cells.iter().enumerate() {
                        let beside = p.rows[i].cells.get(c).filter(|o| o.props.vmerge == VMerge::None).map(|o| (o, line[i][c]));
                        row.push_str(&self.cell(part, x, cell, reach[j][c], beside)?);
                    }
                    row.push_str("</table:table-row>");
                    // A row after the heading is not one of the heading's.
                    if x.name(own[i].1) == "table:table-header-rows" && !new.props.header && ops[..k].iter().rev().any(|o| matches!(o, Op::Same(n, _) | Op::Pair(n, _) if *n == i)) {
                        at = x.range(own[i].1).1;
                    }
                    self.part(part).edits.insert(at, row);
                }
            }
        }
        Ok(())
    }

    /// A new cell over `rows` rows, looking like the file's one beside it, with the cells
    /// it covers in its row.
    fn cell(&mut self, part: &'static str, x: &Xml<'a>, c: &Cell, rows: usize, like: Option<(&Cell, usize)>) -> Done<String> {
        if rows == 0 {
            return Ok("<table:covered-table-cell/>".repeat(c.span()));
        }
        let mut body = String::new();
        let old = like.and_then(|(o, _)| o.blocks.first().and_then(|b| b.as_para()).cloned());
        for b in &c.blocks {
            body.push_str(&match (b.as_ref(), &old) {
                (Block::Para(q), Some(p)) if self.place(p).is_some_and(|pl| pl.part == part) && p.props.numbering == q.props.numbering && q.props.numbering.is_none() => self.copy(part, p, q, true, None)?,
                (Block::Para(q), _) if q.props.numbering.is_some() => self.part(part).gen.blocks(&vec![b.clone()]),
                _ => match self.moved(part, b) {
                    Some(s) => s?,
                    None => self.part(part).gen.block(b),
                },
            });
        }
        let open = match like.filter(|(o, e)| Gen::cell_attrs(&o.props) == Gen::cell_attrs(&c.props) && x.name(*e) == "table:table-cell") {
            Some((_, e)) => {
                // Its look, not its value or formula.
                let mut t = x.tag(e).trim_end_matches('>').trim_end_matches('/').trim_end().to_string() + ">";
                for k in ["office:value", "office:date-value", "office:time-value", "office:boolean-value", "office:string-value", "table:formula", "table:number-columns-repeated"] {
                    t = set_attr(&t, k, None);
                }
                spanned(&set_attr(&t, "office:value-type", Some("string")), c.span(), rows)
            }
            None => self.part(part).gen.cell_open(&c.props, rows),
        };
        Ok(format!("{open}{body}</table:table-cell>{}", "<table:covered-table-cell/>".repeat(c.span() - 1)))
    }

    /// Comments that went, were answered or are done.
    fn comments(&mut self) -> Done<()> {
        if self.touched.is_empty() {
            return Ok(());
        }
        // Where each one is: its element and the end of its range.
        let mut found: Vec<(u32, &'a Place, usize, usize)> = Vec::new();
        let base = self.base;
        for s in crate::splice::align::stories(base) {
            crate::splice::align::each(s, &mut |p| {
                let Some(pl) = self.places.of.get(&p.rev) else { return };
                for u in units(p) {
                    if let Some(InlineObject::CommentStart { id }) = u.obj {
                        if let Some(a) = pl.atoms.iter().find(|a| a.off == u.off) {
                            found.push((*id, pl, a.from, a.to));
                        }
                    }
                }
            });
        }
        let touched: Vec<u32> = self.touched.iter().copied().collect();
        for id in touched {
            let Some((_, pl, from, to)) = found.iter().find(|f| f.0 == id).copied() else { continue };
            let g = self.part(pl.part);
            let x = g.x;
            let e = x.els.partition_point(|e| e.open.0 < from);
            if x.els.get(e).is_none_or(|q| q.open.0 != from) || x.name(e) != "office:annotation" {
                continue;
            }
            let name = x.attr(e, "office:name").map(|v| v.into_owned());
            let Some(now) = self.now.comments.get(&id) else {
                // Its mark may be in a stretch that went already.
                let still = |d: &Document| {
                    let mut any = false;
                    crate::splice::align::each(&d.body, &mut |p| any |= p.objects.iter().any(|o| matches!(o, InlineObject::CommentStart { id: i } if *i == id)));
                    any
                };
                if still(self.now) {
                    let g = self.part(pl.part);
                    g.edits.put(from, to, "");
                    if let Some(end) = name.and_then(|n| x.named("office:annotation-end").find(|e| x.attr(*e, "office:name").as_deref() == Some(&n))) {
                        let r = x.range(end);
                        g.edits.put(r.0, r.1, "");
                    }
                }
                continue;
            };
            let mut tag = x.tag(e).to_string();
            let g = self.part(pl.part);
            let name = match name {
                Some(n) => n,
                None => {
                    let n = g.gen.comment_name(id);
                    tag = set_attr(&tag, "office:name", Some(&n));
                    n
                }
            };
            g.gen.comments.insert(id, name.clone());
            tag = set_attr(&tag, "loext:resolved", now.resolved.then_some("true"));
            if tag != x.tag(e) {
                let (a, b) = x.els[e].open;
                g.edits.put(a, b, tag);
            }
            let replies: Vec<u32> = self.now.comments.iter().filter(|(k, c)| c.parent == Some(id) && !self.base.comments.contains_key(k)).map(|(k, _)| *k).collect();
            let g = self.part(pl.part);
            let new: String = replies.iter().map(|r| g.gen.annotation(*r)).collect();
            if !new.is_empty() {
                let at = x.named("office:annotation-end").find(|e| x.attr(*e, "office:name").as_deref() == Some(&name)).map_or(to, |e| x.range(e).1);
                g.edits.insert(at, new);
            }
        }
        Ok(())
    }

    /// The pages: paper, margins, and headers that are new or gone. Sections on one master
    /// page change together; what does not fit that is for [`super::sections`].
    fn pages(&mut self) -> Done<()> {
        let (a, b) = (super::sections::each(self.base), super::sections::each(self.now));
        if a.len() != b.len() || a.len() != self.masters.len() {
            return Ok(());
        }
        let real = |s: &mut SectionProps, all: bool, none: &HashSet<u32>, base: &Document, now: &Document| {
            for set in [&mut s.headers, &mut s.footers] {
                for id in [&mut set.default, &mut set.first, &mut set.even] {
                    if id.is_some_and(|i| none.contains(&i) && (all || base.parts.get(&i).map(|p| &p.blocks) == now.parts.get(&i).map(|p| &p.blocks))) {
                        *id = None;
                    }
                }
            }
        };
        // What goes on on a page has the page it is on.
        let on = super::sections::starts(self.base);
        let mut seen: Vec<&String> = Vec::new();
        for m in self.masters {
            if seen.contains(&m) {
                continue;
            }
            seen.push(m);
            let mine: Vec<(SectionProps, SectionProps)> = (0..a.len())
                .filter(|k| self.masters[*k] == *m && on[*k].1)
                .map(|k| {
                    let (mut x, mut y) = (a[k].clone(), b[k].clone());
                    real(&mut x, true, &self.none, self.base, self.now);
                    real(&mut y, false, &self.none, self.base, self.now);
                    // Columns and starts are the sections' own.
                    (y.start, y.columns) = (x.start, x.columns.clone());
                    (x, y)
                })
                .collect();
            let Some((x, y)) = mine.iter().find(|p| p.0 != p.1) else { continue };
            let same = |s: &SectionProps, t: &SectionProps| SectionProps { start: t.start, columns: t.columns.clone(), ..s.clone() } == *t;
            if mine.iter().all(|p| same(&p.1, y)) {
                self.page(m, x, y)?;
            }
        }
        for (e, parts) in std::mem::take(&mut self.bare) {
            let x = self.styles.x;
            let tag = x.tag(e).trim_end_matches('>').trim_end_matches('/').trim_end();
            let r = x.range(e);
            self.styles.edits.put(r.0, r.1, format!("{tag}>{}</style:master-page>", parts.into_values().collect::<String>()));
        }
        Ok(())
    }

    fn page(&mut self, name: &str, a: &SectionProps, b: &SectionProps) -> Done<()> {
        let x = self.styles.x;
        let by = |n: &str| x.named("style:master-page").find(|e| x.attr(*e, "style:name").as_deref() == Some(n));
        let Some(mut master) = by(name).or_else(|| by("Standard")).or_else(|| x.named("style:master-page").next()) else { return no("no page to change") };
        let lead = master;
        if a.title_page || b.title_page {
            if let Some(n) = x.attr(master, "style:next-style-name").and_then(|n| by(&n)) {
                master = n;
            }
        }
        for m in if lead == master { vec![master] } else { vec![lead, master] } {
            let Some(l) = x.attr(m, "style:page-layout-name").and_then(|n| x.named("style:page-layout").find(|e| x.attr(*e, "style:name").as_deref() == Some(n.as_ref()))) else { continue };
            if !self.laid.insert((l, "")) {
                continue;
            }
            let Some(p) = x.child(l, "style:page-layout-properties") else { continue };
            let list = |s: &SectionProps, head: (f32, f32)| -> List {
                vec![
                    ("fo:page-width", cm(s.page_w)),
                    ("fo:page-height", cm(s.page_h)),
                    ("style:print-orientation", if s.landscape { "landscape" } else { "portrait" }.into()),
                    ("fo:margin-top", cm((s.margin_top - head.0).max(0.0))),
                    ("fo:margin-bottom", cm((s.margin_bottom - head.1).max(0.0))),
                    ("fo:margin-left", cm(s.margin_left)),
                    ("fo:margin-right", cm(s.margin_right)),
                ]
            };
            // The header stands between the page's margin and the text's.
            let head = (a.margin_top - a.header, a.margin_bottom - a.footer);
            let (w, mut n) = (list(a, head), list(b, head));
            for (k, was, now) in [("style:header-style", &a.headers, &b.headers), ("style:footer-style", &a.footers, &b.footers)] {
                if was.default.is_none() && now.default.is_some() && x.child(l, k).is_none_or(|e| x.is_empty(e)) {
                    let (side, gap) = if k == "style:header-style" { ("fo:margin-bottom", "fo:margin-top") } else { ("fo:margin-top", "fo:margin-bottom") };
                    let xml = format!("<{k}><style:header-footer-properties fo:min-height=\"0.6cm\" {side}=\"0.5cm\" fo:margin-left=\"0cm\" fo:margin-right=\"0cm\"/></{k}>");
                    match x.child(l, k) {
                        Some(e) => self.styles.edits.put(x.range(e).0, x.range(e).1, xml),
                        None => self.styles.edits.insert(x.range(x.child(l, "style:header-style").unwrap_or(p)).1, xml),
                    }
                    // The text keeps its place: the header takes from the margin.
                    let whole = if k == "style:header-style" { b.margin_top } else { b.margin_bottom };
                    if let Some(v) = n.iter_mut().find(|v| v.0 == gap) {
                        v.1 = cm((whole - 31.2).max(whole * 0.4));
                    }
                }
            }
            let tag = retag(x.tag(p), &w, &n);
            if tag != x.tag(p) {
                let (f, t) = x.els[p].open;
                self.styles.edits.put(f, t, tag);
            }
        }
        // Headers that are new, or gone.
        const ORDER: [&str; 6] = ["style:header", "style:header-left", "style:header-first", "style:footer", "style:footer-left", "style:footer-first"];
        for (name, was, now) in [
            (ORDER[0], a.headers.default, b.headers.default),
            (ORDER[1], a.headers.even, b.headers.even),
            (ORDER[2], a.headers.first, b.headers.first),
            (ORDER[3], a.footers.default, b.footers.default),
            (ORDER[4], a.footers.even, b.footers.even),
            (ORDER[5], a.footers.first, b.footers.first),
        ] {
            let on = if name.ends_with("first") && lead != master { lead } else { master };
            // On a first page of its own the header is a plain one.
            let name = match name {
                "style:header-first" if on != master => ORDER[0],
                "style:footer-first" if on != master => ORDER[3],
                n => n,
            };
            let old = x.child(on, name);
            if was == now || !self.laid.insert((on, name)) {
                continue;
            }
            match (was, now) {
                (None, Some(id)) => {
                    let blocks = self.now.parts.get(&id).map(|p| p.blocks.clone()).unwrap_or_default();
                    let body = self.styles.gen.blocks(&blocks);
                    let xml = format!("<{name}>{body}</{name}>");
                    let place = ORDER.iter().position(|o| *o == name).unwrap_or(0);
                    if let Some(e) = old {
                        self.styles.edits.put(x.range(e).0, x.range(e).1, xml);
                    } else if x.is_empty(on) {
                        self.bare.entry(on).or_default().insert(place, xml);
                    } else {
                        let at = x.children(on).find(|c| ORDER.iter().position(|o| *o == x.name(*c)).is_none_or(|p| p > place)).map_or(x.inner(on).1, |c| x.range(c).0);
                        self.styles.edits.insert(at, xml);
                    }
                }
                (Some(_), None) => {
                    if let Some(e) = old {
                        self.styles.edits.put(x.range(e).0, x.range(e).1, "");
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Named styles that changed, or are used and missing.
    fn sheet(&mut self) -> Done<()> {
        let (a, b) = (&self.base.styles, &self.now.styles);
        let x = self.styles.x;
        let Some(list) = x.named("office:styles").next() else { return no("no styles") };
        let find = |family: &str, name: &str| x.children(list).find(|e| x.name(*e) == "style:style" && x.attr(*e, "style:name").as_deref() == Some(name) && x.attr(*e, "style:family").as_deref() == Some(family));
        let mut new = String::new();
        if a != b {
            let plain = |s: &StyleSheet| wordcraft_doc::styles::Style { para: s.default_para.clone(), chr: s.default_chr.clone(), ..s.styles.first().cloned().expect("a style") };
            if a.default_chr != b.default_chr || a.default_para != b.default_para {
                if let Some(e) = x.children(list).find(|e| x.name(*e) == "style:default-style" && x.attr(*e, "style:family").as_deref() == Some("paragraph")) {
                    self.restyle(e, &plain(a), &plain(b));
                }
            }
            for s in &b.styles {
                let family = match s.kind {
                    wordcraft_doc::styles::StyleKind::Paragraph => "paragraph",
                    wordcraft_doc::styles::StyleKind::Character => "text",
                    _ => continue,
                };
                let was = a.get(&s.id);
                if was.is_some_and(|w| w.para == s.para && w.chr == s.chr && w.based_on == s.based_on) {
                    continue;
                }
                match find(family, &style_name(&s.id)) {
                    Some(e) => {
                        let blank = wordcraft_doc::styles::Style { para: ParaProps::default(), chr: CharProps::default(), ..s.clone() };
                        self.restyle(e, was.unwrap_or(&blank), s);
                    }
                    None => new.push_str(&named(s, family)),
                }
            }
        }
        // Styles the new pieces name.
        let mut need: HashSet<String> = HashSet::new();
        crate::splice::align::stories(self.now).for_each(|s| {
            crate::splice::align::each(s, &mut |p| {
                need.extend(p.props.style.clone());
                need.extend(p.runs.iter().filter_map(|r| r.props.style.clone()));
            });
        });
        for n in &need {
            // With what they are based on.
            for s in b.chain(n) {
                let family = if s.kind == wordcraft_doc::styles::StyleKind::Character { "text" } else { "paragraph" };
                let name = style_name(&s.id);
                if s.kind != wordcraft_doc::styles::StyleKind::Table && find(family, &name).is_none() && !new.contains(&format!("<style:style style:name=\"{}\" ", escape(&name))) {
                    new.push_str(&named(s, family));
                }
            }
        }
        for (name, xml) in [
            ("Footnote", "<style:style style:name=\"Footnote\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"extra\"><style:paragraph-properties fo:margin-left=\"0.6cm\" fo:margin-right=\"0cm\" fo:text-indent=\"-0.6cm\"/><style:text-properties fo:font-size=\"10pt\" style:font-size-asian=\"10pt\" style:font-size-complex=\"10pt\"/></style:style>"),
            ("Endnote", "<style:style style:name=\"Endnote\" style:family=\"paragraph\" style:parent-style-name=\"Standard\" style:class=\"extra\"><style:paragraph-properties fo:margin-left=\"0.6cm\" fo:margin-right=\"0cm\" fo:text-indent=\"-0.6cm\"/><style:text-properties fo:font-size=\"10pt\" style:font-size-asian=\"10pt\" style:font-size-complex=\"10pt\"/></style:style>"),
        ] {
            let made = [&self.content, &self.styles].iter().any(|p| p.gen.made.iter().any(|m| m.1.contains(&format!("\"{name}\"")))) || self.content.gen_uses(name);
            if made && find("paragraph", name).is_none() && !new.contains(&format!("style:name=\"{name}\"")) {
                new.push_str(xml);
            }
        }
        if !new.is_empty() {
            if x.is_empty(list) {
                let r = x.range(list);
                self.styles.edits.put(r.0, r.1, format!("<office:styles>{new}</office:styles>"));
            } else {
                self.styles.edits.insert(x.els[list].close.0, new);
            }
        }
        Ok(())
    }

    fn restyle(&mut self, e: usize, was: &wordcraft_doc::styles::Style, now: &wordcraft_doc::styles::Style) {
        let x = self.styles.x;
        let tabs = was.para.tabs != now.para.tabs;
        let mut missing = String::new();
        for (name, w, n) in [("style:paragraph-properties", props::para_attrs(&was.para), props::para_attrs(&now.para)), ("style:text-properties", props::text_attrs(&was.chr), props::text_attrs(&now.chr))] {
            let stops = (tabs && name == "style:paragraph-properties").then(|| props::tabs_xml(&now.para).unwrap_or_default());
            if w == n && stops.is_none() {
                continue;
            }
            match x.child(e, name) {
                Some(c) => {
                    let mut tag = retag(x.tag(c), &w, &n);
                    // A size in percent, or a named font, gives way to what was chosen.
                    if n.iter().any(|a| a.0 == "fo:font-family" && !w.contains(a)) {
                        tag = set_attr(&tag, "style:font-name", None);
                    }
                    let (f, t) = x.els[c].open;
                    match stops {
                        None => self.styles.edits.put(f, t, tag),
                        Some(s) => {
                            let rest: String = x.children(c).filter(|k| x.name(*k) != "style:tab-stops").map(|k| x.whole(k)).collect();
                            let r = x.range(c);
                            self.styles.edits.put(r.0, r.1, format!("{}>{s}{rest}</{name}>", tag.trim_end_matches('>').trim_end_matches('/').trim_end()));
                        }
                    }
                }
                None => missing.push_str(&format!("{}{}</{name}>", retag(&format!("<{name}>"), &Vec::new(), &n), stops.unwrap_or_default())),
            }
        }
        let mut tag = x.tag(e).to_string();
        if was.based_on != now.based_on {
            tag = set_attr(&tag, "style:parent-style-name", now.based_on.as_deref().map(style_name).as_deref());
        }
        let (f, t) = x.els[e].open;
        if x.is_empty(e) && !missing.is_empty() {
            self.styles.edits.put(f, t, format!("{}>{missing}</{}>", tag.trim_end_matches('>').trim_end_matches('/').trim_end(), x.name(e)));
        } else {
            if tag != x.tag(e) {
                self.styles.edits.put(f, t, tag);
            }
            if !missing.is_empty() {
                self.styles.edits.insert(x.els[e].open.1, missing);
            }
        }
    }

    pub fn finish(mut self, old: &Parts) -> Done<Option<Parts>> {
        let core = self.base.core != self.now.core;
        if self.content.edits.is_empty() && self.styles.edits.is_empty() && !core {
            return Ok(None);
        }
        let mut out = old.clone();
        let mut pictures = Vec::new();
        for p in [&mut self.content, &mut self.styles] {
            let made = p.gen.styles();
            let mut edits = std::mem::take(&mut p.edits);
            if !made.is_empty() {
                let x = p.x;
                match x.named("office:automatic-styles").next() {
                    Some(e) if x.is_empty(e) => {
                        let r = x.range(e);
                        edits.put(r.0, r.1, format!("<office:automatic-styles>{made}</office:automatic-styles>"));
                    }
                    Some(e) => edits.insert(x.els[e].close.0, made),
                    None => {
                        let before = x.named(if p.name == CONTENT { "office:body" } else { "office:master-styles" }).next().ok_or(Lost("no place for styles"))?;
                        edits.insert(x.range(before).0, format!("<office:automatic-styles>{made}</office:automatic-styles>"));
                    }
                }
            }
            pictures.append(&mut p.gen.pictures);
            if edits.is_empty() {
                continue;
            }
            let text = edits.outermost().apply(p.x.src).ok_or(Lost("overlapping changes"))?;
            let text = filled(p.x, text);
            out.insert(p.name.to_string(), lite_office::xml::declare(&text).ok_or(Lost("not well-formed"))?.into_bytes());
        }
        let mut fresh = Vec::new();
        for (name, key) in pictures {
            if let (false, Some(d)) = (out.contains_key(&name), self.now.media.get(&key)) {
                out.insert(name.clone(), d.as_ref().clone());
                fresh.push(name);
            }
        }
        if core {
            if let Some(m) = old.get("meta.xml").and_then(|b| std::str::from_utf8(b).ok()) {
                if let Some(n) = title(m, &self.base.core.title, &self.now.core.title) {
                    out.insert("meta.xml".into(), n.into_bytes());
                }
            }
        }
        if !fresh.is_empty() {
            let name = "META-INF/manifest.xml";
            let m = out.get(name).and_then(|b| std::str::from_utf8(b).ok()).ok_or(Lost("no manifest"))?;
            let at = m.rfind("</").ok_or(Lost("no manifest"))?;
            let kind = |n: &str| match n.rsplit('.').next().unwrap_or("") {
                "jpg" => "image/jpeg",
                "gif" => "image/gif",
                "bmp" => "image/bmp",
                "tif" => "image/tiff",
                "webp" => "image/webp",
                _ => "image/png",
            };
            let add: String = fresh.iter().map(|n| format!("<manifest:file-entry manifest:full-path=\"{n}\" manifest:media-type=\"{}\"/>", kind(n))).collect();
            let m = format!("{}{add}{}", &m[..at], &m[at..]);
            out.insert(name.into(), m.into_bytes());
        }
        Ok(Some(out))
    }
}

impl Part<'_> {
    fn gen_uses(&self, name: &str) -> bool {
        format!("{:?}", self.edits).contains(&format!("text:style-name=\\\"{name}\\\""))
    }
}

/// Text put where lists are open: they end before it and go on after it.
fn between(x: &Xml, open: &[usize], text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    let close: String = open.iter().rev().map(|e| format!("</{}>", x.name(*e))).collect();
    let again: String = open
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let t = set_attr(x.tag(*e), "xml:id", None);
            if i == 0 && x.name(*e) == "text:list" { set_attr(&t, "text:continue-numbering", Some("true")) } else { t }
        })
        .collect();
    format!("{close}{text}{again}")
}

/// A cell's tag, over `cols` columns and `rows` rows.
fn spanned(tag: &str, cols: usize, rows: usize) -> String {
    let one = cols < 2 && rows < 2;
    let n = |v: usize| (!one).then(|| v.max(1).to_string());
    let t = set_attr(tag, "table:number-columns-spanned", n(cols).as_deref());
    set_attr(&t, "table:number-rows-spanned", n(rows).as_deref())
}

fn after_cell(x: &Xml, c: usize, wide: usize) -> usize {
    // Past the cells it covers in its row.
    let mut end = x.range(c).1;
    let mut left = wide.saturating_sub(1);
    let row = x.els[c].parent;
    for k in x.children(row).filter(|k| *k > c) {
        if left == 0 || x.name(k) != "table:covered-table-cell" {
            break;
        }
        end = x.range(k).1;
        left -= 1;
    }
    end
}

/// Without the link around it: it goes inside one.
fn bare(xml: &str) -> String {
    let whole = format!("<x>{xml}</x>");
    let Some(f) = Xml::parse(&whole) else { return xml.to_string() };
    let mut e = Edits::default();
    for c in f.children(0).filter(|c| f.name(*c) == "text:a") {
        e.put(f.els[c].open.0, f.els[c].open.1, "");
        e.put(f.els[c].close.0, f.els[c].close.1, "");
    }
    e.apply_in(&whole, 3, whole.len() - 4).unwrap_or_else(|| xml.to_string())
}

/// `c` less what `own` says the same.
fn without(c: &CharProps, own: &CharProps) -> CharProps {
    let mut o = c.clone();
    macro_rules! drop_same { ($($f:ident),*) => { $( if own.$f.is_some() && o.$f == own.$f { o.$f = None; } )* } }
    drop_same!(font, font_cs, font_ea, size, size_cs, bold, bold_cs, italic, italic_cs, underline, underline_color, strike, double_strike, color, highlight, shading, vert_align, caps, small_caps, hidden, spacing, scale, outline, shadow, lang);
    o
}

/// How the paragraph's style makes text look.
fn look(s: &StyleSheet, p: &ParaProps) -> CharProps {
    let mut c = s.default_chr.clone();
    for k in s.chain(p.style.as_deref().unwrap_or("Normal")) {
        c.overlay(&k.chr);
    }
    c
}

/// A paragraph of `p` from byte `a` to `b`: text, objects and formatting.
pub fn slice(p: &Paragraph, a: usize, b: usize) -> Paragraph {
    let mut q = Paragraph::new();
    q.text = p.text[a..b].to_string();
    for (r, props) in p.run_ranges() {
        let len = r.end.min(b).saturating_sub(r.start.max(a));
        if len > 0 {
            q.runs.push(wordcraft_doc::Run { len, props: props.clone() });
        }
    }
    let skip = p.text[..a].chars().filter(|c| *c == OBJ).count();
    let n = q.text.chars().filter(|c| *c == OBJ).count();
    q.objects = p.objects.iter().skip(skip).take(n).cloned().collect();
    q
}

/// A named style.
pub fn named(s: &wordcraft_doc::styles::Style, family: &str) -> String {
    let name = style_name(&s.id);
    let shown = if s.name.is_empty() || s.name == name { String::new() } else { format!(" style:display-name=\"{}\"", escape(&s.name)) };
    let parent = s.based_on.as_deref().map(style_name).or_else(|| (family == "paragraph" && name != "Standard").then(|| "Standard".into())).filter(|p| *p != name);
    let level = s.para.outline_level.filter(|l| *l < 9).map_or(String::new(), |l| format!(" style:default-outline-level=\"{}\"", l + 1));
    let para = retag("<style:paragraph-properties>", &Vec::new(), &props::para_attrs(&s.para));
    let tabs = props::tabs_xml(&s.para).unwrap_or_default();
    let text = retag("<style:text-properties/>", &Vec::new(), &props::text_attrs(&s.chr));
    format!(
        "<style:style style:name=\"{}\" style:family=\"{family}\"{shown}{}{level} style:class=\"text\">{}{text}</style:style>",
        escape(&name),
        parent.map_or(String::new(), |p| format!(" style:parent-style-name=\"{}\"", escape(&p))),
        if family == "paragraph" { format!("{para}{tabs}</style:paragraph-properties>") } else { String::new() }
    )
}

fn title(meta: &str, was: &str, now: &str) -> Option<String> {
    if was == now {
        return None;
    }
    let x = Xml::parse(meta)?;
    let mut e = Edits::default();
    match x.named("dc:title").next() {
        Some(t) => e.put(x.range(t).0, x.range(t).1, format!("<dc:title>{}</dc:title>", escape(now))),
        None => {
            let m = x.named("office:meta").next().filter(|m| !x.is_empty(*m))?;
            e.insert(x.els[m].open.1, format!("<dc:title>{}</dc:title>", escape(now)));
        }
    }
    e.apply(meta)
}

