//! Word's format, for [`super`]: where its paragraphs and their edges are.

use std::collections::BTreeMap;

use lite_office::xml::Xml;

use super::align::Site;

/// Inline elements whose content is the paragraph's own.
const THROUGH: [&str; 11] = ["w:hyperlink", "w:ins", "w:moveTo", "w:smartTag", "w:customXml", "w:sdt", "w:sdtContent", "w:dir", "w:bdo", "w:del", "w:moveFrom"];

/// The parts with text of the document's own.
pub fn is_story(name: &str) -> bool {
    let Some(n) = name.strip_prefix("word/").and_then(|n| n.strip_suffix(".xml")) else { return false };
    n == "document" || n == "footnotes" || n == "endnotes" || ["header", "footer"].iter().any(|k| n.strip_prefix(k).is_some_and(|r| r.chars().all(|c| c.is_ascii_digit())))
}

/// The XML that shows `text` between inline elements.
pub fn wrap(text: &str) -> String {
    format!("<w:r><w:t>{text}</w:t></w:r>")
}

/// What a run does to the fields around it: opens one, starts its result, closes one.
fn field_marks<'a>(x: &'a Xml, r: usize) -> impl Iterator<Item = (usize, char)> + 'a {
    x.inside(r).filter(|c| x.name(*c) == "w:fldChar").filter_map(|c| {
        Some((c, match x.attr(c, "w:fldCharType").as_deref() {
            Some("begin") => '(',
            Some("separate") => '|',
            Some("end") => ')',
            _ => return None,
        }))
    })
}

/// The fields that open here and close in a later paragraph: their result is ordinary
/// content. The others come out as one object.
fn long_fields(x: &Xml, p: usize) -> Vec<usize> {
    let mut open = Vec::new();
    for (c, m) in field_marks(x, p).filter(|(c, _)| x.above(*c, "w:p") == Some(p)) {
        match m {
            '(' => open.push(c),
            ')' => drop(open.pop()),
            _ => {}
        }
    }
    open
}

/// The state of a walk along a paragraph: the fields open that hide what is in them.
struct Walk {
    long: Vec<usize>,
    /// Whether each open field is a long one, and its result has started.
    open: Vec<(bool, bool)>,
}

impl Walk {
    fn hidden(&self) -> bool {
        self.open.iter().any(|(long, result)| !long || !result)
    }

    fn pass(&mut self, x: &Xml, r: usize) {
        for (c, m) in field_marks(x, r).collect::<Vec<_>>() {
            match m {
                '(' => self.open.push((self.long.contains(&c), false)),
                '|' => {
                    if let Some(l) = self.open.last_mut() {
                        l.1 = true;
                    }
                }
                _ => drop(self.open.pop()),
            }
        }
    }
}

fn edges(x: &Xml, e: usize, w: &mut Walk, out: &mut Vec<usize>) {
    for c in x.children(e) {
        let name = x.name(c);
        if matches!(name, "w:pPr" | "w:sdtPr" | "w:sdtEndPr" | "w:smartTagPr" | "w:customXmlPr") {
            continue;
        }
        let before = w.hidden();
        if !before {
            out.push(x.range(c).0);
        }
        if name == "w:r" {
            w.pass(x, c);
        } else if THROUGH.contains(&name) && name != "w:sdt" && !before {
            edges(x, c, w, out);
        } else if let Some(k) = x.child(c, "w:sdtContent").filter(|k| name == "w:sdt" && !before && x.child(*k, "w:r").is_some()) {
            edges(x, k, w, out);
        } else {
            for r in x.inside(c).filter(|r| x.name(*r) == "w:r") {
                w.pass(x, r);
            }
        }
        if !w.hidden() {
            out.push(x.range(c).1);
        }
    }
}

/// Where the changed paragraph goes.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// In its own place.
    Own,
    /// Into a second one.
    Copy,
    /// Into another one, and its own place goes.
    Moved,
}

pub fn sites(parts: &BTreeMap<String, Vec<u8>>) -> Option<Vec<Site>> {
    let mut out = Vec::new();
    for (name, data) in parts.iter().filter(|(n, _)| is_story(n)) {
        let src = std::str::from_utf8(data).ok()?;
        if super::align::holds_marks(src) {
            return None;
        }
        let x = Xml::parse(src)?;
        for p in x.named("w:p") {
            let mut e = Vec::new();
            // The start of the text: after the paragraph's properties.
            let start = x.child(p, "w:pPr").map_or(x.inner(p).0, |q| x.range(q).1);
            e.push(start);
            edges(&x, p, &mut Walk { long: long_fields(&x, p), open: Vec::new() }, &mut e);
            e.dedup();
            out.push(Site { part: name.clone(), el: p, edges: e });
        }
    }
    Some(out)
}

// ---------- Saving ----------

use std::collections::HashMap;
use std::sync::Arc;

use lite_office::keep;
use lite_office::xml::{attrs, escape, set_attr, Edits, NONE};
use wordcraft_doc::para::{InlineObject, Paragraph, OBJ};
use wordcraft_doc::props::{CharProps, Rgb, TextColor};
use wordcraft_doc::table::Table;
use wordcraft_doc::{Block, Blocks, Document, PartKind, Run};

use super::align::{self, count, each, para_mark, Map, EDGE};
use super::diff::{self, units, Op, Unit};
use super::patch::patch;
use super::Lost;

type Parts = BTreeMap<String, Vec<u8>>;

/// A color no text has, so the marks stay in runs of their own.
const MARK_INK: Rgb = Rgb(1, 2, 3);
/// Paragraph marks from here on name notes, headers and footers.
const PART_MARKS: usize = 100_000;

/// What the writer is asked to write, to take the XML from.
enum Ask {
    /// A piece of a paragraph, as inline XML.
    Inline(Paragraph),
    /// The properties of letters: `w:rPr`.
    Letters(CharProps),
    /// The properties of a paragraph, its mark and its section: `w:pPr`.
    Shape(Paragraph),
    /// A whole paragraph or table.
    Whole(Arc<Block>),
    /// Blocks one after the other, with what holds them together.
    Group(Blocks),
}

/// Answers come in the order of the questions: the change is worked out twice, first to
/// ask, then with the answers.
#[derive(Default)]
struct Writer {
    asked: Vec<Ask>,
    answers: Option<Vec<String>>,
    next: usize,
}

impl Writer {
    fn ask(&mut self, a: Ask) -> String {
        if let Some(all) = &self.answers {
            self.next += 1;
            return all.get(self.next - 1).cloned().unwrap_or_default();
        }
        self.asked.push(a);
        String::new()
    }
}

/// A letter or object of the text in the file.
#[derive(Clone, Debug)]
struct Atom {
    from: usize,
    to: usize,
    off: usize,
    len: usize,
    /// Inside a `w:t`, where more letters can go.
    text: Option<usize>,
    /// The `w:r` around it.
    run: Option<usize>,
}

pub struct Save<'a> {
    old: &'a Parts,
    base: &'a Document,
    now: &'a Document,
    map: &'a Map,
    ask: Writer,
    edits: BTreeMap<String, Edits>,
    /// Text boxes edited: their copy for old programs follows.
    boxes: Vec<(String, usize)>,
    /// Pieces came from the writer into these parts.
    src: HashMap<String, Arc<String>>,
    /// First paragraph of every story of `base`, by part number (0: the body).
    first: BTreeMap<u32, usize>,
    /// The edits of notes, boxes and headers, made before those of the text.
    inner: BTreeMap<String, Edits>,
    /// The paragraphs of `base` by their revision number.
    known: HashMap<u64, (usize, &'a Paragraph)>,
    /// And by their text, the first that has it.
    texts: HashMap<&'a str, (usize, &'a Paragraph)>,
}

fn trace(s: &str) {
    if std::env::var_os("LITE_SPLICE_TRACE").is_some() {
        eprintln!("splice: {s}");
    }
}

type Done<T> = Result<T, Lost>;

fn no<T>(why: &'static str) -> Done<T> {
    Err(Lost(why))
}

/// The text of `Unit`s as it goes in a `w:t` (`inside`) or in a run beside one.
fn letters(s: &str, inside: bool, deleted: bool) -> String {
    let (open, close) = if deleted { ("<w:delText xml:space=\"preserve\">", "</w:delText>") } else { ("<w:t xml:space=\"preserve\">", "</w:t>") };
    let mut out = String::new();
    let mut on = inside;
    let put = |out: &mut String, on: &mut bool, el: &str| {
        if std::mem::take(on) {
            out.push_str(close);
        }
        out.push_str(el);
    };
    for c in s.chars() {
        match c {
            '\t' => put(&mut out, &mut on, "<w:tab/>"),
            '\n' => put(&mut out, &mut on, "<w:br/>"),
            '\u{c}' => put(&mut out, &mut on, "<w:br w:type=\"page\"/>"),
            '\u{e}' => put(&mut out, &mut on, "<w:br w:type=\"column\"/>"),
            '\u{2011}' => put(&mut out, &mut on, "<w:noBreakHyphen/>"),
            '\u{ad}' => put(&mut out, &mut on, "<w:softHyphen/>"),
            c => {
                if !std::mem::replace(&mut on, true) {
                    out.push_str(open);
                }
                out.push_str(&escape(c.encode_utf8(&mut [0; 4])));
            }
        }
    }
    match (inside, on) {
        (true, false) => out.push_str(open),
        (false, true) => out.push_str(close),
        _ => {}
    }
    out
}

fn letter_of(x: &Xml, c: usize) -> Option<char> {
    Some(match x.name(c) {
        "w:tab" => '\t',
        "w:cr" => '\n',
        "w:br" => match x.attr(c, "w:type").as_deref() {
            Some("page") => '\u{c}',
            Some("column") => '\u{e}',
            _ => '\n',
        },
        "w:noBreakHyphen" => '\u{2011}',
        "w:softHyphen" => '\u{ad}',
        _ => return None,
    })
}

/// The atoms of the paragraph at `site`, and the elements that make no text.
fn atoms(x: &Xml, edges: &[usize], offs: &[usize], text: &str) -> (Vec<Atom>, Vec<usize>) {
    let mut out: Vec<Atom> = Vec::new();
    let mut silent = Vec::new();
    // Objects read before the paragraph's own text (a bookmark between paragraphs).
    if offs[0] > 0 {
        out.push(Atom { from: edges[0], to: edges[0], off: 0, len: offs[0], text: None, run: None });
    }
    for (e, o) in edges.windows(2).zip(offs.windows(2)) {
        // The element that starts at this edge.
        let at = x.els.partition_point(|el| el.open.0 < e[0]);
        let el = x.els.get(at).filter(|el| el.open.0 == e[0] && el.close.1 <= e[1]).map(|_| at);
        let piece = &text[o[0]..o[1]];
        if piece.is_empty() {
            if let Some(el) = el.filter(|el| x.range(*el).1 == e[1]) {
                silent.push(el);
            }
            continue;
        }
        // A field runs over several runs: it is one piece, in none of them.
        let run = el.filter(|el| x.name(*el) == "w:r" && x.range(*el).1 == e[1]);
        let found = run.and_then(|r| in_run(x, r, piece, o[0]));
        match found {
            Some(v) => out.extend(v),
            None => out.push(Atom { from: e[0], to: e[1], off: o[0], len: piece.len(), text: None, run }),
        }
    }
    let end = *offs.last().expect("an edge");
    if end < text.len() {
        let at = *edges.last().expect("an edge");
        out.push(Atom { from: at, to: at, off: end, len: text.len() - end, text: None, run: None });
    }
    (out, silent)
}

fn in_run(x: &Xml, r: usize, piece: &str, off: usize) -> Option<Vec<Atom>> {
    let mut want = piece.chars();
    let mut at = off;
    let mut out = Vec::new();
    for c in x.children(r) {
        let (from, to) = x.range(c);
        match x.name(c) {
            "w:rPr" => {}
            "w:t" | "w:delText" => {
                let (a, b) = x.inner(c);
                for (ch, f, t) in lite_office::xml::chars(x.text((a, b))) {
                    // A line end between tags is a space or nothing: such a run stays whole.
                    if want.next()? != ch {
                        return None;
                    }
                    out.push(Atom { from: a + f, to: a + t, off: at, len: ch.len_utf8(), text: Some(c), run: Some(r) });
                    at += ch.len_utf8();
                }
            }
            _ => {
                // An object is one letter; what makes none (a page break of the last
                // printing) stays with the letters around it.
                let l = match letter_of(x, c) {
                    Some(l) => l,
                    None if want.clone().next() == Some(OBJ) => OBJ,
                    None => continue,
                };
                if want.next()? != l {
                    return None;
                }
                out.push(Atom { from, to, off: at, len: l.len_utf8(), text: None, run: Some(r) });
                at += l.len_utf8();
            }
        }
    }
    want.next().is_none().then_some(out)
}

/// A paragraph of `p` from byte `a` to `b`: text, objects and formatting.
fn slice(p: &Paragraph, a: usize, b: usize) -> Paragraph {
    let mut q = Paragraph::new();
    q.text = p.text[a..b].to_string();
    for (r, props) in p.run_ranges() {
        let len = r.end.min(b).saturating_sub(r.start.max(a));
        if len > 0 {
            q.runs.push(Run { len, props: props.clone() });
        }
    }
    let skip = p.text[..a].chars().filter(|c| *c == OBJ).count();
    let n = q.text.chars().filter(|c| *c == OBJ).count();
    q.objects = p.objects.iter().skip(skip).take(n).cloned().collect();
    q
}

fn front(p: &mut Paragraph, s: &str) {
    p.text.insert_str(0, s);
    p.runs.insert(0, Run { len: s.len(), props: CharProps { color: Some(TextColor::Rgb(MARK_INK)), ..Default::default() } });
}

fn back(p: &mut Paragraph, s: &str) {
    p.text.push_str(s);
    p.runs.push(Run { len: s.len(), props: CharProps { color: Some(TextColor::Rgb(MARK_INK)), ..Default::default() } });
}

fn first_para(b: &mut Block) -> Option<&mut Paragraph> {
    match b {
        Block::Para(p) => Some(p),
        Block::Table(t) => first_para(Arc::make_mut(t.rows.first_mut()?.cells.first_mut()?.blocks.first_mut()?)),
    }
}

impl<'a> Save<'a> {
    pub fn new(old: &'a Parts, base: &'a Document, now: &'a Document, map: &'a Map) -> Save<'a> {
        let mut first = BTreeMap::from([(0, 0)]);
        let mut n = count(&base.body);
        for (id, p) in &base.parts {
            first.insert(*id, n);
            n += count(&p.blocks);
        }
        let (mut known, mut texts) = (HashMap::new(), HashMap::new());
        let mut n = 0;
        for story in align::stories(base) {
            each(story, &mut |p| {
                known.insert(p.rev, (n, p));
                texts.entry(p.text.as_str()).or_insert((n, p));
                n += 1;
            });
        }
        Save { old, base, now, map, ask: Writer::default(), edits: BTreeMap::new(), boxes: Vec::new(), src: HashMap::new(), first, known, texts, inner: BTreeMap::new() }
    }

    /// The parts with the changes in them. `Ok(None)`: nothing changed.
    pub fn run(mut self) -> Done<Option<Parts>> {
        self.change()?;
        let asked = std::mem::take(&mut self.ask.asked);
        let new = written(self.now, &asked)?;
        self.ask = Writer { answers: Some(new.answers.clone()), ..Default::default() };
        self.edits.clear();
        self.boxes.clear();
        self.change()?;
        self.finish(new)
    }

    fn source(&mut self, part: &str) -> Done<Arc<String>> {
        if let Some(s) = self.src.get(part) {
            return Ok(s.clone());
        }
        let Some(s) = self.old.get(part).and_then(|b| String::from_utf8(b.clone()).ok()) else { return no("a part is missing") };
        let s = Arc::new(s);
        self.src.insert(part.to_string(), s.clone());
        Ok(s)
    }

    fn edits(&mut self, part: &str) -> &mut Edits {
        self.edits.entry(part.to_string()).or_default()
    }

    fn change(&mut self) -> Done<()> {
        let (base, now) = (self.base, self.now);
        // Boxes first: a paragraph that moves takes them along as they are now.
        for (id, p) in &base.parts {
            let Some(q) = now.parts.get(id) else { continue };
            if p.kind == PartKind::Comment || p.kind != q.kind || p.blocks == q.blocks {
                continue;
            }
            self.story(&p.blocks, &q.blocks, self.first[id])?;
        }
        self.inner = self.edits.clone();
        self.story(&base.body, &now.body, 0)?;
        if base.last_section != now.last_section {
            let src = self.source("word/document.xml")?;
            let x = Xml::parse(&src).ok_or(Lost("not well-formed"))?;
            let shape = |s: &wordcraft_doc::section::SectionProps| {
                let mut p = Paragraph::new();
                p.section = Some(Box::new(bare_section(s)));
                Ask::Shape(p)
            };
            let sect = |v: String| Xml::parse(&v).and_then(|x| x.named("w:sectPr").next().map(|e| x.whole(e).to_string())).unwrap_or_default();
            let (was, new) = (sect(self.ask.ask(shape(&base.last_section))), sect(self.ask.ask(shape(&now.last_section))));
            let body = x.named("w:body").next().ok_or(Lost("no body"))?;
            let own = x.children(body).filter(|c| x.name(*c) == "w:sectPr").last();
            let heads = self.heads(&base.last_section, &now.last_section, own.map(|e| x.whole(e).to_string()).unwrap_or_default());
            match own {
                Some(e) => {
                    let new = patch(&heads, &was, &new);
                    let (a, b) = x.range(e);
                    self.edits("word/document.xml").put(a, b, new);
                }
                None => {
                    let at = x.inner(body).1;
                    self.edits("word/document.xml").insert(at, patch(&heads, &was, &new));
                }
            }
        }
        Ok(())
    }

    /// `own` (a `w:sectPr`) with the references to headers and footers that changed.
    fn heads(&mut self, was: &wordcraft_doc::section::SectionProps, now: &wordcraft_doc::section::SectionProps, own: String) -> String {
        let mut own = if own.is_empty() { "<w:sectPr></w:sectPr>".to_string() } else { own };
        // Room for something in `<w:sectPr/>`.
        if let Some(tag) = own.strip_suffix("/>").filter(|t| !t.contains('>')) {
            own = format!("{tag}></w:sectPr>");
        }
        for (tag, a, b) in [("w:headerReference", &was.headers, &now.headers), ("w:footerReference", &was.footers, &now.footers)] {
            for (kind, a, b) in [("default", a.default, b.default), ("first", a.first, b.first), ("even", a.even, b.even)] {
                if a == b {
                    continue;
                }
                let Some(x) = Xml::parse(&own) else { continue };
                let mut e = Edits::default();
                if let Some(r) = x.children(0).find(|c| x.name(*c) == tag && x.attr(*c, "w:type").as_deref() == Some(kind)) {
                    let (f, t) = x.range(r);
                    e.put(f, t, "");
                }
                if let Some(b) = b {
                    // The part's number stands in for its relationship until it has one.
                    e.insert(x.els[0].open.1, format!("<{tag} w:type=\"{kind}\" r:id=\"lite-part-{b}\"/>"));
                }
                own = e.apply(&own).unwrap_or(own.clone());
            }
        }
        own
    }

    fn story(&mut self, a: &Blocks, b: &Blocks, first: usize) -> Done<()> {
        if a.len() == b.len() && a.iter().zip(b).all(|(x, y)| diff::same_block(x, y)) {
            return Ok(());
        }
        // The part they are in: their first paragraph says.
        let n = count(a);
        let Some(site) = (first..first + n).find_map(|i| self.map.anchors[i].as_ref()).map(|a| &self.map.sites[a.site]) else {
            if first > 0 {
                return no("a story without a place");
            }
            // A body without a single paragraph.
            let src = self.source("word/document.xml")?;
            let x = Xml::parse(&src).ok_or(Lost("not well-formed"))?;
            let body = x.named("w:body").next().filter(|b| !x.is_empty(*b)).ok_or(Lost("no body"))?;
            let text = self.ask.ask(Ask::Group(b.clone()));
            self.edits("word/document.xml").insert(x.els[body].open.1, text);
            return Ok(());
        };
        let part = site.part.clone();
        let src = self.source(&part)?;
        let x = Xml::parse(&src).ok_or(Lost("not well-formed"))?;
        if let Some(t) = align::up(&x, site.el, &["w:txbxContent"]) {
            self.boxes.push((part.clone(), t));
        }
        self.blocks(&x, &part, a, b, first)
    }

    /// The element of an old block.
    fn block_el(&self, x: &Xml, b: &Block, first: usize) -> Done<usize> {
        let Some(a) = self.map.anchors.get(first).and_then(|a| a.as_ref()) else { return no("a paragraph without a place") };
        let el = self.map.sites[a.site].el;
        match b {
            Block::Para(_) => Ok(el),
            Block::Table(t) => {
                // Out through the tables that start in its first cell.
                let mut e = el;
                let mut t = Some(t);
                while let Some(u) = t {
                    e = x.above(e, "w:tbl").ok_or(Lost("a table without a place"))?;
                    t = u.rows.first().and_then(|r| r.cells.first()).and_then(|c| c.blocks.first()).and_then(|b| b.as_table());
                }
                Ok(e)
            }
        }
    }

    /// The changes between two lists of blocks. Where one cannot be placed exactly, the
    /// stretch around it is written anew, not the file.
    fn blocks(&mut self, x: &Xml, part: &str, a: &Blocks, b: &Blocks, first: usize) -> Done<()> {
        let (asked, next, edits, boxes) = (self.ask.asked.len(), self.ask.next, self.edits.clone(), self.boxes.len());
        let Err(why) = self.exact(x, part, a, b, first) else { return Ok(()) };
        self.ask.asked.truncate(asked);
        self.ask.next = next;
        self.edits = edits;
        self.boxes.truncate(boxes);
        trace(&format!("a stretch written anew: {}", why.0));
        self.coarse(x, part, a, b, first).map_err(|_| why)
    }

    fn coarse(&mut self, x: &Xml, part: &str, a: &Blocks, b: &Blocks, first: usize) -> Done<()> {
        let ops = diff::diff(a.len(), b.len(), |i, j| diff::same_block(&a[i], &b[j]));
        let (from, to) = (ops.iter().take_while(|o| matches!(o, Op::Same(..))).count(), ops.iter().rev().take_while(|o| matches!(o, Op::Same(..))).count());
        let (i, n) = (from, a.len() - to);
        let new: Blocks = b[from..b.len() - to].to_vec();
        if i >= n || new.is_empty() {
            return no("nothing to replace");
        }
        let start = |k: usize| first + a[..k].iter().map(|q| count(&vec![q.clone()])).sum::<usize>();
        let (l, r) = (self.block_el(x, &a[i], start(i))?, self.block_el(x, &a[n - 1], start(n - 1))?);
        // Up to where both are children of the same element.
        let chain = |mut e: usize| {
            let mut v = vec![e];
            while x.els[e].parent != NONE {
                e = x.els[e].parent;
                v.push(e);
            }
            v.reverse();
            v
        };
        let (cl, cr) = (chain(l), chain(r));
        let k = cl.iter().zip(&cr).take_while(|(a, b)| a == b).count().min(cl.len() - 1).min(cr.len() - 1);
        if cl[k..].iter().chain(&cr[k..]).any(|e| matches!(x.name(*e), "w:body" | "w:tc" | "w:tr" | "w:footnote" | "w:endnote" | "w:hdr" | "w:ftr" | "w:txbxContent")) {
            return no("blocks in two places");
        }
        let text = self.ask.ask(Ask::Group(new));
        self.edits(part).put(x.range(cl[k]).0, x.range(cr[k]).1, text);
        Ok(())
    }

    fn exact(&mut self, x: &Xml, part: &str, a: &Blocks, b: &Blocks, first: usize) -> Done<()> {
        let mut starts = Vec::with_capacity(a.len());
        let mut n = first;
        for q in a {
            starts.push(n);
            n += count(&vec![q.clone()]);
        }
        let ops = diff::blocks(a, b);
        // Where a new block goes: after the last old one met, or before the first.
        let mut at = match a.first() {
            Some(q) => x.range(self.block_el(x, q, starts[0])?).0,
            None => return no("an empty story"),
        };
        for (k, op) in ops.iter().enumerate() {
            match *op {
                Op::Same(i, _) => {
                    if let Ok(e) = self.block_el(x, &a[i], starts[i]) {
                        at = x.range(e).1;
                    }
                }
                Op::Del(i) => {
                    let r = x.range(self.block_el(x, &a[i], starts[i])?);
                    self.edits(part).put(r.0, r.1, "");
                    for m in self.more(starts[i], &a[i]) {
                        let r = x.range(m);
                        self.edits(part).put(r.0, r.1, "");
                    }
                    at = r.1;
                }
                Op::Pair(i, j) => {
                    let el = self.block_el(x, &a[i], starts[i])?;
                    at = x.range(el).1;
                    match (a[i].as_ref(), b[j].as_ref()) {
                        (Block::Para(p), Block::Para(q)) => {
                            let gone: Vec<(&Paragraph, usize)> = ops.iter().filter_map(|o| if let Op::Del(d) = o { a[*d].as_para().map(|p| (p, starts[*d])) } else { None }).collect();
                            let near = |o: &Op| if let Op::Del(d) = o { a[*d].as_para().map(|p| (p, starts[*d])) } else { None };
                            let beside: Vec<(&Paragraph, usize)> = ops[..k].iter().rev().map_while(near).chain(ops[k + 1..].iter().map_while(near)).collect();
                            if !self.join(x, part, p, starts[i], q, &beside)? {
                                self.para(x, part, p, starts[i], q, &gone)?;
                            }
                        }
                        (Block::Table(p), Block::Table(q)) => self.table(x, part, p, starts[i], q, el)?,
                        _ => {
                            let new = self.ask.ask(Ask::Whole(b[j].clone()));
                            let r = x.range(el);
                            self.edits(part).put(r.0, r.1, new);
                        }
                    }
                }
                Op::Ins(j) => {
                    let new = self.fresh(x, a, &starts, &ops, k, &b[j])?;
                    self.edits(part).insert(at, new);
                }
            }
        }
        Ok(())
    }

    fn more(&self, first: usize, b: &Block) -> Vec<usize> {
        match b {
            Block::Para(_) => self.map.anchors[first].iter().flat_map(|a| &a.more).map(|s| self.map.sites[*s].el).collect(),
            Block::Table(_) => Vec::new(),
        }
    }

    /// An element of the file, with what changed in the boxes in it.
    fn whole(&self, x: &Xml, e: usize) -> Done<String> {
        self.inside(x, e).apply_in(x.src, x.range(e).0, x.range(e).1).ok_or(Lost("overlapping changes"))
    }

    fn inside(&self, x: &Xml, e: usize) -> Edits {
        let (a, b) = x.range(e);
        let part = self.src.iter().find(|s| s.1.as_ptr() == x.src.as_ptr()).map(|s| s.0);
        part.and_then(|p| self.inner.get(p)).map(|i| i.within(a + 1, b - 1)).unwrap_or_default()
    }

    /// The file's own XML of a paragraph that stood somewhere else in the same part.
    fn moved(&mut self, x: &Xml, b: &Block) -> Option<Done<String>> {
        let q = b.as_para()?;
        let Some((i, _)) = self.known.get(&q.rev).filter(|k| k.1 == q) else {
            // Cut and pasted: the same letters, shaped anew where they differ.
            let (i, p) = *self.texts.get(q.text.as_str()).filter(|_| q.text.chars().any(char::is_alphanumeric) || !q.objects.is_empty())?;
            let a = self.map.anchors[i].as_ref().filter(|a| !a.offs.is_empty() && a.more.is_empty())?;
            self.src.get(&self.map.sites[a.site].part).filter(|s| s.as_ptr() == x.src.as_ptr())?;
            return Some(self.copy(x, p, i, q, false));
        };
        let site = &self.map.sites[self.map.anchors[*i].as_ref().filter(|a| a.more.is_empty())?.site];
        self.src.get(&site.part).filter(|s| s.as_ptr() == x.src.as_ptr())?;
        Some(self.whole(x, site.el))
    }

    /// The XML of a block that was not there, made from the file's own where it came from
    /// one: a block moved, a paragraph split, a new line after one that looks the same.
    fn fresh(&mut self, x: &Xml, a: &Blocks, starts: &[usize], ops: &[Op], k: usize, new: &Arc<Block>) -> Done<String> {
        for o in ops {
            if let Op::Del(i) = o {
                if diff::same_block(&a[*i], new) {
                    return self.whole(x, self.block_el(x, &a[*i], starts[*i])?);
                }
            }
        }
        if let Some(s) = self.moved(x, new) {
            return s;
        }
        let Block::Para(q) = new.as_ref() else { return Ok(self.ask.ask(Ask::Whole(new.clone()))) };
        // The old paragraph it has most of, among those that changed next to it.
        let mut near: Vec<usize> = Vec::new();
        for o in ops[..k].iter().rev().take_while(|o| !matches!(o, Op::Same(..))).chain(ops[k..].iter().take_while(|o| !matches!(o, Op::Same(..)))) {
            if let Op::Pair(i, _) | Op::Del(i) = o {
                near.push(*i);
            }
        }
        let found = near.iter().filter_map(|i| a[*i].as_para().map(|p| (diff::para_alike(p, q), *i))).filter(|(l, _)| *l > 0.0).max_by(|x, y| x.0.total_cmp(&y.0)).map(|x| x.1);
        // Else the one before, when it is shaped the same.
        let before = ops[..k].iter().rev().find_map(|o| if let Op::Same(i, _) | Op::Pair(i, _) | Op::Del(i) = o { Some(*i) } else { None });
        let src = found.or(before.filter(|i| a[*i].as_para().is_some_and(|p| p.props == q.props)));
        let Some(i) = src else { return Ok(self.ask.ask(Ask::Whole(new.clone()))) };
        let p = a[i].as_para().expect("a paragraph");
        match self.map.anchors[starts[i]].as_ref().filter(|a| !a.offs.is_empty()) {
            Some(_) => self.copy(x, p, starts[i], q, false),
            None => Ok(self.ask.ask(Ask::Whole(new.clone()))),
        }
    }

    /// Paragraph `q` as a changed copy of the file's paragraph `p`. `all`: `p` itself goes,
    /// so what makes no text (a comment's mark, the ends of a move) comes along.
    fn copy(&mut self, x: &Xml, p: &Paragraph, first: usize, q: &Paragraph, all: bool) -> Done<String> {
        let (site, offs) = {
            let a = self.map.anchors[first].as_ref().expect("a place");
            (&self.map.sites[a.site], a.offs.clone())
        };
        let mut e = Edits::default();
        self.inline(x, site, &offs, p, q, &[], if all { Way::Moved } else { Way::Copy }, &mut e)?;
        let (from, to) = x.range(site.el);
        let mut tag = x.tag(site.el).to_string();
        for k in ["w14:paraId", "w14:textId"] {
            tag = set_attr(&tag, k, None);
        }
        let (a, b) = x.els[site.el].open;
        if !x.is_empty(site.el) {
            e.put(a, b, tag);
        }
        e.append(self.inside(x, site.el));
        e.outermost().apply_in(x.src, from, to).ok_or(Lost("overlapping changes"))
    }

    /// `q` is `p` with letters of a paragraph that went (two joined): those come from the
    /// file as they are, with what this program does not know of them.
    fn join(&mut self, x: &Xml, part: &str, p: &Paragraph, first: usize, q: &Paragraph, beside: &[(&Paragraph, usize)]) -> Done<bool> {
        let place = |s: &Self, n: usize| s.map.anchors[n].as_ref().filter(|a| !a.offs.is_empty() && a.more.is_empty()).map(|a| a.site);
        let Some(site) = place(self, first).map(|s| self.map.sites[s].el).filter(|e| !x.is_empty(*e)) else { return Ok(false) };
        for (g, n) in beside {
            let Some(own) = place(self, *n).filter(|s| self.map.sites[*s].part == part) else { continue };
            let Some((cut, behind)) = diff::joined(p, g, q) else { continue };
            if x.is_empty(self.map.sites[own].el) {
                continue;
            }
            let (l, r) = (slice(q, 0, cut), slice(q, cut, q.text.len()));
            let (mine, mut theirs) = if behind { (l, r) } else { (r, l) };
            let mine = Paragraph { props: q.props.clone(), mark: q.mark.clone(), section: q.section.clone(), ..mine };
            (theirs.props, theirs.mark, theirs.section) = (g.props.clone(), g.mark.clone(), g.section.clone());
            let kept = (self.ask.asked.len(), self.ask.next, self.edits.clone(), self.boxes.len());
            let mut go = |s: &mut Self| -> Done<()> {
                let xml = s.copy(x, g, *n, &theirs, true)?;
                let y = Xml::parse(&xml).ok_or(Lost("a joined paragraph"))?;
                let from = y.child(0, "w:pPr").map_or(y.inner(0).0, |e| y.range(e).1);
                let inner = y.text((from, y.inner(0).1)).to_string();
                if behind {
                    s.para(x, part, p, first, &mine, &[])?;
                    s.edits(part).insert(x.els[site].close.0, inner);
                } else {
                    // It is the first of the two that goes on.
                    let first_tag = x.tag(s.map.sites[own].el).to_string();
                    let open = x.els[site].open;
                    if first_tag != x.tag(site) {
                        s.edits(part).put(open.0, open.1, first_tag);
                    }
                    s.edits(part).insert(x.child(site, "w:pPr").map_or(x.els[site].open.1, |e| x.range(e).1), inner);
                    s.para(x, part, p, first, &mine, &[])?;
                }
                Ok(())
            };
            if go(self).is_ok() {
                return Ok(true);
            }
            self.ask.asked.truncate(kept.0);
            self.ask.next = kept.1;
            self.edits = kept.2;
            self.boxes.truncate(kept.3);
        }
        Ok(false)
    }

    fn para(&mut self, x: &Xml, part: &str, p: &Paragraph, first: usize, q: &Paragraph, gone: &[(&Paragraph, usize)]) -> Done<()> {
        let a = self.map.anchors[first].as_ref().ok_or(Lost("a paragraph without a place"))?;
        let site = &self.map.sites[a.site];
        if a.offs.is_empty() {
            trace("a paragraph replaced whole");
            let new = self.ask.ask(Ask::Whole(Arc::new(Block::Para(q.clone()))));
            let r = x.range(site.el);
            let more: Vec<(usize, usize)> = a.more.iter().map(|m| x.range(self.map.sites[*m].el)).collect();
            self.edits(part).put(r.0, r.1, new);
            for m in more {
                self.edits(part).put(m.0, m.1, "");
            }
            return Ok(());
        }
        let offs = a.offs.clone();
        let mut e = Edits::default();
        self.inline(x, site, &offs, p, q, gone, Way::Own, &mut e)?;
        self.edits(part).append(e);
        Ok(())
    }

    /// The edits that turn the file's paragraph `p` into `q`. `copy`: into a second
    /// paragraph, which takes only the text's own elements along.
    #[allow(clippy::too_many_arguments)]
    fn inline(&mut self, x: &Xml, site: &super::align::Site, offs: &[usize], p: &Paragraph, q: &Paragraph, gone: &[(&Paragraph, usize)], way: Way, out: &mut Edits) -> Done<()> {
        let el = site.el;
        let copy = way != Way::Own;
        if x.is_empty(el) {
            let shape = self.shape(x, el, p, q).unwrap_or_default();
            let text = if q.text.is_empty() { String::new() } else { self.ask.ask(Ask::Inline(slice(q, 0, q.text.len()))) };
            let (a, b) = x.els[el].open;
            let mut tag = x.tag(el).to_string();
            if copy {
                tag = set_attr(&set_attr(&tag, "w14:paraId", None), "w14:textId", None);
            }
            out.put(a, b, format!("{}>{shape}{text}</{}>", tag.trim_end_matches('>').trim_end_matches('/').trim_end(), x.name(el)));
            return Ok(());
        }
        if let Some(n) = self.shape(x, el, p, q) {
            match x.child(el, "w:pPr") {
                Some(e) => out.put(x.range(e).0, x.range(e).1, n),
                None => out.insert(x.els[el].open.1, n),
            }
        }
        let (all, silent) = atoms(x, &site.edges, offs, &p.text);
        let (a, b) = (units(p), units(q));
        // The atom of every letter.
        let mut at: Vec<usize> = Vec::with_capacity(a.len());
        let mut k = 0;
        for u in &a {
            while k + 1 < all.len() && all[k].off + all[k].len <= u.off {
                k += 1;
            }
            at.push(k);
        }
        let whole = |s: &Atom| s.text.is_none() && s.len > 1 && p.text[s.off..s.off + s.len].chars().count() > 1;
        let mut ops = diff::diff(a.len(), b.len(), |i, j| diff::same_letter(&a[i], &b[j]));
        // A piece that cannot be cut goes or stays as one.
        let mut cut = vec![false; all.len()];
        for o in &ops {
            match *o {
                Op::Del(i) => cut[at[i]] = true,
                Op::Same(i, j) if a[i].props != b[j].props => cut[at[i]] |= whole(&all[at[i]]),
                _ => {}
            }
        }
        let mut last: Option<usize> = None;
        for o in &ops {
            match *o {
                Op::Same(i, _) => last = Some(i),
                Op::Ins(_) => {
                    if let Some(i) = last {
                        if at.get(i + 1) == Some(&at[i]) && whole(&all[at[i]]) {
                            cut[at[i]] = true;
                        }
                    }
                }
                Op::Del(i) => last = Some(i),
                _ => {}
            }
        }
        ops = ops
            .into_iter()
            .flat_map(|o| match o {
                Op::Same(i, j) if cut[at[i]] && whole(&all[at[i]]) => vec![Op::Del(i), Op::Ins(j)],
                o => vec![o],
            })
            .collect();
        // Letters whose link or tracked change differs are written anew: their wrapper is.
        // A field is one letter made of several runs: each of them takes the change.
        let of_runs = |u: &Unit, s: &Atom| u.ch == OBJ && s.len == OBJ.len_utf8() && s.from < s.to;
        ops = ops
            .into_iter()
            .flat_map(|o| match o {
                Op::Same(i, j) if !same_wrap(a[i].props, b[j].props) || (a[i].props != b[j].props && all[at[i]].run.is_none() && !of_runs(&a[i], &all[at[i]])) => vec![Op::Del(i), Op::Ins(j)],
                o => vec![o],
            })
            .collect();

        // A content control whose state changed (its placeholder went) stays the same one.
        let pick = |ops: &[Op], ins: bool| ops.iter().position(|o| match *o {
            Op::Del(i) if !ins => matches!(a[i].obj, Some(InlineObject::ControlStart { .. })),
            Op::Ins(j) if ins => matches!(b[j].obj, Some(InlineObject::ControlStart { .. })),
            _ => false,
        });
        while let (Some(k), Some(l)) = (pick(&ops, false), pick(&ops, true)) {
            let (Op::Del(i), Op::Ins(j)) = (ops[k], ops[l]) else { break };
            let s = &all[at[i]];
            let sdt = if s.from == s.to { x.above(el, "w:sdt") } else { Some(x.els.partition_point(|e| e.open.0 < s.from)).filter(|e| x.name(*e) == "w:sdt") };
            let Some(sdt) = sdt else { break };
            let state = |o: &InlineObject| {
                let mut p = Paragraph::with_text("\u{FFFC}x\u{FFFC}", Default::default());
                p.objects = vec![o.clone(), InlineObject::ControlEnd];
                Ask::Inline(p)
            };
            let of = |s: String| Xml::parse(&s).and_then(|x| x.named("w:sdtPr").next().map(|e| x.whole(e).to_string())).unwrap_or_default();
            let (was, now) = (of(self.ask.ask(state(a[i].obj.unwrap()))), of(self.ask.ask(state(b[j].obj.unwrap()))));
            if !copy {
                if let Some(e) = x.child(sdt, "w:sdtPr") {
                    out.put(x.range(e).0, x.range(e).1, patch(x.whole(e), &was, &now));
                }
            }
            ops[k.min(l)] = Op::Same(i, j);
            ops.remove(k.max(l));
        }
        // What stands beside the paragraph stays there when a paragraph next to it has it
        // now (a split, a join).
        let mut stays = Vec::new();
        for (k, o) in ops.iter().enumerate() {
            if let Op::Del(i) = *o {
                let s = &all[at[i]];
                if s.from == s.to && a[i].obj.is_some_and(|o| self.still(o)) {
                    stays.push(k);
                }
            }
        }
        for k in stays.into_iter().rev() {
            ops.remove(k);
        }
        // A content control goes with both its ends or not at all.
        let mut ends = (0, 0);
        for o in &ops {
            if let Op::Del(i) = *o {
                match a[i].obj {
                    Some(InlineObject::ControlStart { .. }) => ends.0 += 1,
                    Some(InlineObject::ControlEnd) => ends.1 += 1,
                    _ => {}
                }
            }
        }
        if ends.0 != ends.1 {
            return no("a content control cut in two");
        }
        if ops.iter().any(|o| matches!(o, Op::Del(i) if all[at[*i]].from == all[at[*i]].to)) {
            return no("a mark between paragraphs");
        }

        // The properties each letter kept has now, and where its run is cut for them.
        let mut rpr: HashMap<usize, String> = HashMap::new();
        let mut asked: Vec<(&CharProps, &CharProps, String, String)> = Vec::new();
        for o in &ops {
            if let Op::Same(i, j) = *o {
                if a[i].props == b[j].props {
                    continue;
                }
                let (was, now) = match asked.iter().find(|q| q.0 == a[i].props && q.1 == b[j].props) {
                    Some(q) => (q.2.clone(), q.3.clone()),
                    None => {
                        let was = self.ask.ask(Ask::Letters(a[i].props.clone()));
                        let now = self.ask.ask(Ask::Letters(b[j].props.clone()));
                        asked.push((a[i].props, b[j].props, was.clone(), now.clone()));
                        (was, now)
                    }
                };
                let s = &all[at[i]];
                let own = |run: usize| x.child(run, "w:rPr").map_or("", |r| x.whole(r));
                if let Some(run) = s.run {
                    rpr.insert(at[i], patch(own(run), &was, &now));
                    continue;
                }
                let first = x.els.partition_point(|e| e.open.0 < s.from);
                for run in (first..x.els.len()).take_while(|e| x.els[*e].open.0 < s.to).filter(|e| x.name(*e) == "w:r" && !x.is_empty(*e)) {
                    let new = patch(own(run), &was, &now);
                    match x.child(run, "w:rPr") {
                        Some(e) => out.put(x.range(e).0, x.range(e).1, new),
                        None => out.insert(x.els[run].open.1, new),
                    }
                }
            }
        }

        // Deletions: whole runs when nothing of theirs stays.
        let mut dead = vec![false; all.len()];
        let mut left: HashMap<usize, usize> = HashMap::new();
        for o in &ops {
            if let Op::Del(i) = o {
                dead[at[*i]] = true;
            }
        }
        for (i, s) in all.iter().enumerate() {
            if let Some(r) = s.run {
                *left.entry(r).or_default() += usize::from(!dead[i]);
            }
        }
        // New text goes in groups, each after the letters before it.
        let mut groups: Vec<(Option<usize>, usize, usize)> = Vec::new();
        let mut before: Option<usize> = None;
        for o in &ops {
            match *o {
                Op::Same(i, _) | Op::Del(i) => before = Some(i),
                Op::Ins(j) => match groups.last_mut() {
                    // Letters replaced one by one go in together.
                    Some(g) if g.2 == j && (g.0 == before || ((g.0.map_or(0, |i| i + 1))..=before.unwrap_or(0)).all(|i| dead.get(at[i]).copied().unwrap_or(false)) && before.is_some()) => g.2 = j + 1,
                    _ => groups.push((before, j, j + 1)),
                },
                Op::Pair(..) => {}
            }
        }
        let mut grown: Vec<usize> = Vec::new();
        let mut placed: Vec<(usize, String)> = Vec::new();
        let mut early: Vec<(usize, String)> = Vec::new();
        for (before, from, to) in groups {
            self.insert(x, el, &a, &at, &all, q, &b, before, from, to, gone, &rpr, &mut grown, &mut placed, &mut early)?;
        }
        // Text that goes on after a letter stays before any cut there.
        for (at, text) in early {
            out.insert(at, text);
        }
        // Cuts for formatting.
        let mut i = 0;
        while i < all.len() {
            let Some(run) = all[i].run else {
                i += 1;
                continue;
            };
            let mut n = i;
            while n < all.len() && all[n].run == Some(run) {
                n += 1;
            }
            let own = x.child(run, "w:rPr").map_or(String::new(), |r| x.whole(r).to_string());
            if left[&run] == 0 && !grown.contains(&run) {
                out.put(x.range(run).0, x.range(run).1, "");
                i = n;
                continue;
            }
            let look = |k: usize| rpr.get(&k).cloned().unwrap_or_else(|| own.clone());
            let live: Vec<usize> = (i..n).filter(|k| !dead[*k]).collect();
            if (i..n).any(|k| rpr.contains_key(&k)) {
                let first = live[0];
                let now = look(first);
                match x.child(run, "w:rPr") {
                    Some(r) => out.put(x.range(r).0, x.range(r).1, now),
                    None => out.insert(x.els[run].open.1, now),
                }
                for w in live.windows(2) {
                    let (l, m) = (look(w[0]), look(w[1]));
                    if l != m {
                        let text = all[w[1]].text;
                        let (close, open) = seam(x, run, text.filter(|t| all[w[0]].text == Some(*t)), &m);
                        // Between two `w:t` of the run the cut goes before the second.
                        let at = match text {
                            Some(t) if all[w[0]].text != Some(t) => x.range(t).0,
                            _ => all[w[1]].from,
                        };
                        out.insert(at, format!("{close}{open}"));
                        if let Some(t) = text {
                            placed.push((t, "\u{0}t".into()));
                        }
                    }
                }
            }
            for k in i..n {
                if dead[k] {
                    out.put(all[k].from, all[k].to, "");
                }
            }
            i = n;
        }
        for s in all.iter().enumerate().filter(|(k, s)| dead[*k] && s.run.is_none()).map(|x| x.1) {
            out.put(s.from, s.to, "");
        }
        if way == Way::Copy {
            for e in silent {
                out.put(x.range(e).0, x.range(e).1, "");
            }
        }
        let mut seen = Vec::new();
        for (at, text) in placed {
            if text.starts_with("\u{0}t") {
                // A `w:t` that keeps the spaces at its ends.
                if !seen.contains(&at) {
                    seen.push(at);
                    let tag = x.tag(at);
                    if x.attr(at, "xml:space").as_deref() != Some("preserve") {
                        out.put(x.els[at].open.0, x.els[at].open.1, set_attr(tag, "xml:space", Some("preserve")));
                    }
                }
            } else {
                out.insert(at, text);
            }
        }
        Ok(())
    }

    /// Whether the document has as many of an object as when it was opened.
    fn still(&self, o: &InlineObject) -> bool {
        let count = |d: &Document| {
            let mut n = 0;
            for s in align::stories(d) {
                each(s, &mut |p| n += p.objects.iter().filter(|x| *x == o).count());
            }
            n
        };
        count(self.now) >= count(self.base)
    }

    /// Puts letters `from..to` of `q` after letter `before` of `p`.
    #[allow(clippy::too_many_arguments)]
    fn insert(
        &mut self, x: &Xml, el: usize, a: &[Unit], at: &[usize], all: &[Atom], q: &Paragraph, b: &[Unit], before: Option<usize>, from: usize, to: usize, gone: &[(&Paragraph, usize)],
        rpr: &HashMap<usize, String>, grown: &mut Vec<usize>, placed: &mut Vec<(usize, String)>, early: &mut Vec<(usize, String)>,
    ) -> Done<()> {
        let end = |k: usize| b.get(k).map_or(q.text.len(), |u| u.off);
        // All of a paragraph that went (two joined): its own XML.
        for (g, first) in gone {
            let s = slice(q, b[from].off, end(to));
            if !g.text.is_empty() && s.text == g.text && s.runs == merged(&g.runs) && s.objects == g.objects {
                let anchor = self.map.anchors[*first].as_ref();
                if let Some(site) = anchor.filter(|a| a.more.is_empty()).map(|a| &self.map.sites[a.site]).filter(|s| self.map.sites[self.map.anchors[*first].as_ref().unwrap().site].part == s.part) {
                    let start = x.child(site.el, "w:pPr").map_or(x.inner(site.el).0, |r| x.range(r).1);
                    let inner = x.text((start, x.inner(site.el).1)).to_string();
                    self.place(x, el, a, at, all, b[from].props, before, inner, rpr, grown, placed);
                    return Ok(());
                }
            }
        }
        // Runs of the same formatting; an object takes the way through the writer.
        let mut i = from;
        while i < to {
            let mut n = i + 1;
            while n < to && b[n].props == b[i].props && b[n].obj.is_none() == b[i].obj.is_none() {
                n += 1;
            }
            let props = b[i].props;
            let text: String = q.text[b[i].off..end(n)].to_string();
            // Beside a letter that looks the same the text just goes there.
            let next = before.map_or(0, |k| k + 1);
            let host = [before.filter(|_| i == from).map(|k| (k, true)), (next < a.len() && n == to).then_some((next, false))]
                .into_iter()
                .flatten()
                .find(|(k, _)| a[*k].props == props && all[at[*k]].run.is_some() && (all[at[*k]].len == a[*k].ch.len_utf8()) && a[*k].obj.is_none() && !rpr.contains_key(&at[*k]) && in_plain_run(x, all[at[*k]].run.unwrap()));
            match host.filter(|_| b[i].obj.is_none()) {
                Some((k, after)) => {
                    let s = &all[at[k]];
                    let xml = letters(&text, s.text.is_some(), props.del.is_some());
                    if after { &mut *early } else { &mut *placed }.push((if after { s.to } else { s.from }, xml));
                    grown.push(s.run.unwrap());
                    if let Some(t) = s.text {
                        placed.push((t, "\u{0}t".into()));
                    }
                }
                None => {
                    let xml = self.ask.ask(Ask::Inline(slice(q, b[i].off, end(n))));
                    self.place(x, el, a, at, all, props, before, xml, rpr, grown, placed);
                }
            }
            i = n;
        }
        Ok(())
    }

    /// Inline XML after letter `before`, outside the runs and wrappers it does not share.
    #[allow(clippy::too_many_arguments)]
    fn place(
        &mut self, x: &Xml, el: usize, a: &[Unit], at: &[usize], all: &[Atom], props: &CharProps, before: Option<usize>, xml: String, rpr: &HashMap<usize, String>, grown: &mut Vec<usize>,
        placed: &mut Vec<(usize, String)>,
    ) {
        let mut next = before.map_or(0, |k| k + 1);
        // A piece that goes as one is behind all of its letters.
        while before.is_some_and(|k| at.get(next) == Some(&at[k])) {
            next += 1;
        }
        let (l, r) = (before.map(|k| &all[at[k]]), (next < a.len()).then(|| &all[at[next]]));
        let kept = |e: usize, host: &CharProps| match x.name(e) {
            "w:hyperlink" => host.link == props.link,
            "w:ins" | "w:moveTo" => host.ins == props.ins,
            "w:del" | "w:moveFrom" => host.del == props.del,
            _ => true,
        };
        // The path from the paragraph down to the letter's run.
        let path = |s: &Atom| {
            let mut v = Vec::new();
            let mut e = s.run.unwrap_or_else(|| x.els.partition_point(|q| q.open.0 < s.from).min(x.els.len() - 1));
            if s.run.is_none() {
                e = x.els[e].parent;
            }
            while e != el && e != NONE {
                v.push(e);
                e = x.els[e].parent;
            }
            v.reverse();
            v
        };
        match (l, r) {
            (Some(s), r) => {
                let way = path(s);
                let host = a[before.unwrap()].props;
                // Out of the run, and of the first wrapper the text does not belong to.
                let cut = way.iter().position(|e| Some(*e) == s.run || !kept(*e, host)).unwrap_or(way.len());
                let out = &way[cut..];
                if out.is_empty() {
                    placed.push((s.to, strip(&xml, &way, x)));
                    return;
                }
                let inside = r.is_some_and(|r| path(r).get(cut) == Some(&out[0]));
                if !inside {
                    // Everything after the letter in there is silent: it stays before.
                    placed.push((x.range(out[0]).1, strip(&xml, &way[..cut], x)));
                    return;
                }
                let r = r.unwrap();
                let run = r.run.filter(|q| s.run == Some(*q));
                let mut close = String::new();
                let mut open = String::new();
                if let Some(q) = run {
                    let look = rpr.get(&at[next]).cloned().unwrap_or_else(|| x.child(q, "w:rPr").map_or(String::new(), |r| x.whole(r).to_string()));
                    let (c, o) = seam(x, q, r.text.filter(|t| s.text == Some(*t)), &look);
                    (close, open) = (c, o);
                    grown.push(q);
                    if let Some(t) = r.text {
                        placed.push((t, "\u{0}t".into()));
                    }
                }
                for e in out.iter().rev().filter(|e| Some(**e) != run) {
                    close.push_str(&format!("</{}>", x.name(*e)));
                    open = format!("{}{open}", x.tag(*e));
                }
                let spot = match (run, r.text) {
                    (Some(_), Some(t)) if s.text != Some(t) => x.range(t).0,
                    (Some(_), _) => r.from,
                    // Between two runs of the same wrapper.
                    (None, _) => s.run.map_or(s.to, |q| x.range(q).1),
                };
                placed.push((spot, format!("{close}{}{open}", strip(&xml, &way[..cut], x))));
            }
            (None, Some(r)) => {
                let way = path(r);
                let host = a[next].props;
                let cut = way.iter().position(|e| Some(*e) == r.run || !kept(*e, host)).unwrap_or(way.len());
                let spot = way.get(cut).map_or(r.from, |e| x.range(*e).0);
                placed.push((spot, strip(&xml, &way[..cut], x)));
            }
            (None, None) => {
                placed.push((x.inner(el).1, xml));
            }
        }
    }

    /// The paragraph's own properties, when they changed.
    fn shape(&mut self, x: &Xml, el: usize, p: &Paragraph, q: &Paragraph) -> Option<String> {
        if p.props == q.props && p.mark == q.mark && p.section == q.section {
            return None;
        }
        let only = |p: &Paragraph| {
            let mut s = Paragraph::new();
            (s.props, s.mark, s.section) = (p.props.clone(), p.mark.clone(), p.section.as_ref().map(|s| Box::new(bare_section(s))));
            s.props.drop_cap = None;
            Ask::Shape(s)
        };
        let (was, now) = (self.ask.ask(only(p)), self.ask.ask(only(q)));
        let mut mine = x.child(el, "w:pPr").map_or(String::new(), |e| x.whole(e).to_string());
        if let (Some(a), Some(b)) = (&p.section, &q.section) {
            if let Some((f, t)) = Xml::parse(&mine).and_then(|m| m.child(0, "w:sectPr").map(|s| m.range(s))) {
                let s = self.heads(a, b, mine[f..t].to_string());
                mine.replace_range(f..t, &s);
            }
        }
        Some(patch(&mine, &was, &now))
    }

    fn table(&mut self, x: &Xml, part: &str, p: &Table, first: usize, q: &Table, el: usize) -> Done<()> {
        let own: Vec<usize> = rows(x, el);
        let cells: Vec<Vec<usize>> = own.iter().map(|r| cells_of(x, *r)).collect();
        let fits = own.len() == p.rows.len() && cells.iter().zip(&p.rows).all(|(c, r)| c.len() == r.cells.len());
        if !fits {
            return no("a table that does not line up");
        }
        let mut starts: Vec<Vec<usize>> = Vec::new();
        let mut n = first;
        for r in &p.rows {
            let mut v = Vec::with_capacity(r.cells.len());
            for c in &r.cells {
                v.push(n);
                n += count(&c.blocks);
            }
            starts.push(v);
        }
        // The whole table as the writer has it, before and after, only for what is asked of it.
        let shell = p.props != q.props || p.grid != q.grid;
        let ops = diff::pairs(diff::diff(p.rows.len(), q.rows.len(), |i, j| p.rows[i] == q.rows[j]), |i, j| row_alike(&p.rows[i], &q.rows[j]).max(if i == j && p.rows.len() == q.rows.len() { 0.2 } else { 0.0 }));
        let changed = ops.iter().any(|o| match *o {
            Op::Pair(i, j) => p.rows[i].props != q.rows[j].props || p.rows[i].cells.len() != q.rows[j].cells.len() || p.rows[i].cells.iter().zip(&q.rows[j].cells).any(|(a, b)| a.props != b.props),
            Op::Ins(_) => true,
            _ => false,
        });
        let (mut was, mut now) = (String::new(), String::new());
        if shell || changed {
            was = self.ask.ask(Ask::Whole(Arc::new(Block::Table(hollow(p)))));
            now = self.ask.ask(Ask::Whole(Arc::new(Block::Table(q.clone()))));
        }
        let (wx, nx) = (Xml::parse(&was).ok_or(Lost("a table"))?, Xml::parse(&now).ok_or(Lost("a table"))?);
        let get = |x: &Xml, i: usize, j: Option<usize>, name: &str| -> String {
            if x.els.is_empty() {
                return String::new();
            }
            let Some(r) = rows(x, 0).get(i).copied() else { return String::new() };
            let e = match j {
                None => Some(r),
                Some(j) => cells_of(x, r).get(j).copied(),
            };
            e.and_then(|e| x.child(e, name)).map_or(String::new(), |e| x.whole(e).to_string())
        };
        if shell {
            for (name, after) in [("w:tblPr", None), ("w:tblGrid", Some("w:tblPr"))] {
                let of = |x: &Xml| if x.els.is_empty() { String::new() } else { x.child(0, name).map_or(String::new(), |e| x.whole(e).to_string()) };
                let mine = x.child(el, name);
                let new = if name == "w:tblGrid" { if of(&wx) == of(&nx) { continue } else { of(&nx) } } else { patch(mine.map_or("", |e| x.whole(e)), &of(&wx), &of(&nx)) };
                match mine {
                    Some(e) => self.edits(part).put(x.range(e).0, x.range(e).1, new),
                    None => {
                        let at = after.and_then(|a| x.child(el, a)).map_or(x.els[el].open.1, |e| x.range(e).1);
                        self.edits(part).insert(at, new);
                    }
                }
            }
        }
        let mut at = own.first().map_or(x.inner(el).1, |r| x.range(*r).0);
        for (k, o) in ops.iter().enumerate() {
            match *o {
                Op::Same(i, _) => at = x.range(own[i]).1,
                Op::Del(i) => {
                    let r = x.range(own[i]);
                    self.edits(part).put(r.0, r.1, "");
                    at = r.1;
                }
                Op::Pair(i, j) => {
                    at = x.range(own[i]).1;
                    let (a, b) = (&p.rows[i], &q.rows[j]);
                    if a.props != b.props {
                        let mine = x.child(own[i], "w:trPr");
                        let new = patch(mine.map_or("", |e| x.whole(e)), &get(&wx, i, None, "w:trPr"), &get(&nx, j, None, "w:trPr"));
                        match mine {
                            Some(e) => self.edits(part).put(x.range(e).0, x.range(e).1, new),
                            None => {
                                let at = x.child(own[i], "w:tblPrEx").map_or(x.els[own[i]].open.1, |e| x.range(e).1);
                                self.edits(part).insert(at, new);
                            }
                        }
                    }
                    let cops = diff::pairs(diff::diff(a.cells.len(), b.cells.len(), |c, d| a.cells[c] == b.cells[d]), |c, d| cell_alike(&a.cells[c], &b.cells[d]));
                    let mut spot = cells[i].first().map_or(x.inner(own[i]).1, |c| x.range(*c).0);
                    for o in &cops {
                        match *o {
                            Op::Same(c, _) => spot = x.range(cells[i][c]).1,
                            Op::Del(c) => {
                                let r = x.range(cells[i][c]);
                                self.edits(part).put(r.0, r.1, "");
                                spot = r.1;
                            }
                            Op::Ins(d) => {
                                let new = rows(&nx, 0).get(j).and_then(|r| cells_of(&nx, *r).get(d).copied()).map_or(String::new(), |e| nx.whole(e).to_string());
                                self.edits(part).insert(spot, new);
                            }
                            Op::Pair(c, d) => {
                                let e = cells[i][c];
                                spot = x.range(e).1;
                                if a.cells[c].props != b.cells[d].props {
                                    let mine = x.child(e, "w:tcPr");
                                    let new = patch(mine.map_or("", |e| x.whole(e)), &get(&wx, i, Some(c), "w:tcPr"), &get(&nx, j, Some(d), "w:tcPr"));
                                    match mine {
                                        Some(m) => self.edits(part).put(x.range(m).0, x.range(m).1, new),
                                        None => self.edits(part).insert(x.els[e].open.1, new),
                                    }
                                }
                                self.blocks(x, part, &a.cells[c].blocks, &b.cells[d].blocks, starts[i][c])?;
                            }
                        }
                    }
                }
                Op::Ins(j) => {
                    // Like the row it was made after, with its own text.
                    let like = ops[..k].iter().rev().chain(&ops[k..]).find_map(|o| if let Op::Same(i, _) | Op::Pair(i, _) = o { Some(*i) } else { None });
                    let new = &q.rows[j];
                    let row = match like.filter(|i| p.rows[*i].cells.len() == new.cells.len() && p.rows[*i].cells.iter().zip(&new.cells).all(|(a, b)| a.props == b.props) && p.rows[*i].props == new.props) {
                        Some(i) => {
                            let mut e = Edits::default();
                            let mut tag = x.tag(own[i]).to_string();
                            for k in ["w14:paraId", "w14:textId"] {
                                tag = set_attr(&tag, k, None);
                            }
                            e.put(x.els[own[i]].open.0, x.els[own[i]].open.1, tag);
                            for (c, cell) in new.cells.iter().enumerate() {
                                let mut body = String::new();
                                for b in &cell.blocks {
                                    let old = p.rows[i].cells[c].blocks.first().and_then(|b| b.as_para().cloned());
                                    body.push_str(&match (b.as_ref(), old) {
                                        (Block::Para(q), Some(old)) if self.map.anchors[starts[i][c]].as_ref().is_some_and(|a| !a.offs.is_empty()) => self.copy(x, &old, starts[i][c], q, false)?,
                                        _ => self.ask.ask(Ask::Whole(b.clone())),
                                    });
                                }
                                let e0 = cells[i][c];
                                let from = x.child(e0, "w:tcPr").map_or(x.els[e0].open.1, |t| x.range(t).1);
                                e.put(from, x.inner(e0).1, body);
                            }
                            e.apply_in(x.src, x.range(own[i]).0, x.range(own[i]).1).ok_or(Lost("overlapping changes"))?
                        }
                        None => rows(&nx, 0).get(j).map_or(String::new(), |r| nx.whole(*r).to_string()),
                    };
                    self.edits(part).insert(at, row);
                }
            }
        }
        Ok(())
    }
}

fn rows(x: &Xml, t: usize) -> Vec<usize> {
    under(x, t, "w:tr", &["w:sdt", "w:sdtContent", "w:customXml", "w:ins", "w:del"])
}

fn cells_of(x: &Xml, r: usize) -> Vec<usize> {
    under(x, r, "w:tc", &["w:sdt", "w:sdtContent", "w:customXml"])
}

fn under(x: &Xml, e: usize, name: &str, through: &[&str]) -> Vec<usize> {
    let mut out = Vec::new();
    // The first time round there is nothing to look at yet.
    if x.els.is_empty() {
        return out;
    }
    for c in x.children(e) {
        if x.name(c) == name {
            out.push(c);
        } else if through.contains(&x.name(c)) {
            out.extend(under(x, c, name, through));
        }
    }
    out
}

fn text_of(b: &Blocks) -> String {
    let mut s = String::new();
    each(b, &mut |p| s.push_str(&p.text));
    s
}

pub fn cell_alike(a: &wordcraft_doc::table::Cell, b: &wordcraft_doc::table::Cell) -> f32 {
    let (x, y) = (text_of(&a.blocks), text_of(&b.blocks));
    let most = x.chars().count().max(y.chars().count());
    if most == 0 {
        return if a.props == b.props { 1.0 } else { 0.6 };
    }
    let same = x.chars().zip(y.chars()).take_while(|(x, y)| x == y).count();
    0.2 + 0.8 * same as f32 / most as f32
}

pub fn row_alike(a: &wordcraft_doc::table::Row, b: &wordcraft_doc::table::Row) -> f32 {
    if a.cells.is_empty() || b.cells.is_empty() {
        return 0.1;
    }
    let same = a.cells.iter().filter(|c| b.cells.contains(c)).count();
    let base = same as f32 / a.cells.len().max(b.cells.len()) as f32;
    let text: f32 = a.cells.iter().zip(&b.cells).map(|(a, b)| cell_alike(a, b)).sum::<f32>() / a.cells.len().max(b.cells.len()) as f32;
    // An empty new row is not a changed old one.
    if b.cells.iter().all(|c| text_of(&c.blocks).is_empty()) && !a.cells.iter().all(|c| text_of(&c.blocks).is_empty()) && same == 0 {
        return 0.0;
    }
    base.max(text)
}

/// A table with its cells' text left out: only its properties are asked for.
fn hollow(t: &Table) -> Table {
    let mut t = t.clone();
    for c in t.rows.iter_mut().flat_map(|r| &mut r.cells) {
        c.blocks = vec![wordcraft_doc::para_block(Paragraph::new())];
    }
    t
}

/// A section without its headers: those are put in by [`Save::heads`].
fn bare_section(s: &wordcraft_doc::section::SectionProps) -> wordcraft_doc::section::SectionProps {
    let mut s = s.clone();
    s.headers = Default::default();
    s.footers = Default::default();
    s
}

fn same_wrap(a: &CharProps, b: &CharProps) -> bool {
    a.link == b.link && a.ins == b.ins && a.del == b.del
}

fn merged(runs: &[Run]) -> Vec<Run> {
    let mut out: Vec<Run> = Vec::new();
    for r in runs.iter().filter(|r| r.len > 0) {
        match out.last_mut() {
            Some(l) if l.props == r.props => l.len += r.len,
            _ => out.push(r.clone()),
        }
    }
    out
}

/// Whether text can go in this run: one of plain letters.
fn in_plain_run(x: &Xml, r: usize) -> bool {
    x.children(r).all(|c| matches!(x.name(c), "w:rPr" | "w:t" | "w:delText" | "w:lastRenderedPageBreak") || letter_of(x, c).is_some())
}

/// What ends run `r` in the middle of its text, and starts it again with `rpr`.
fn seam(x: &Xml, r: usize, text: Option<usize>, rpr: &str) -> (String, String) {
    let t = text.map(|t| x.name(t));
    let close = format!("{}</w:r>", t.map_or(String::new(), |t| format!("</{t}>")));
    let open = format!("{}{rpr}{}", x.tag(r), t.map_or(String::new(), |t| format!("<{t} xml:space=\"preserve\">")));
    (close, open)
}

/// The writer's inline XML without the wrappers it is already in.
fn strip(xml: &str, way: &[usize], x: &Xml) -> String {
    let mut out = xml.to_string();
    for e in way {
        let name = x.name(*e);
        if !matches!(name, "w:hyperlink" | "w:ins" | "w:del" | "w:moveTo" | "w:moveFrom") {
            continue;
        }
        let whole = format!("<x>{out}</x>");
        let Some(f) = Xml::parse(&whole) else { return out };
        let kind = match name {
            "w:moveTo" => "w:ins",
            "w:moveFrom" => "w:del",
            n => n,
        };
        let mut ed = Edits::default();
        for c in f.children(0).filter(|c| f.name(*c) == kind) {
            ed.put(f.els[c].open.0, f.els[c].open.1, "");
            ed.put(f.els[c].close.0, f.els[c].close.1, "");
        }
        out = ed.apply_in(&whole, 3, whole.len() - 4).unwrap_or(out);
    }
    out
}

/// What the writer made: the pieces asked for, and the parts they came from.
struct New {
    answers: Vec<String>,
    parts: Parts,
    /// The note ids in the new parts, by the document's part number.
    notes: HashMap<(bool, String), u32>,
    /// The header and footer files, by part number.
    heads: HashMap<u32, String>,
}

fn written(now: &Document, asked: &[Ask]) -> Done<New> {
    if asked.len() >= PART_MARKS {
        return no("too many changes");
    }
    let mut d = now.clone();
    let mut body: Blocks = Vec::new();
    for (i, a) in asked.iter().enumerate() {
        let m = para_mark(i).expect("a mark").to_string();
        let b = match a {
            Ask::Inline(p) => {
                let mut p = p.clone();
                front(&mut p, &format!("{m}{EDGE}"));
                back(&mut p, &EDGE.to_string());
                Block::Para(p)
            }
            Ask::Letters(c) => {
                let mut p = Paragraph::with_text("x", c.clone());
                front(&mut p, &format!("{m}{EDGE}"));
                Block::Para(p)
            }
            Ask::Shape(p) => {
                let mut p = p.clone();
                front(&mut p, &m);
                Block::Para(p)
            }
            Ask::Whole(b) => {
                let mut b = b.as_ref().clone();
                front(first_para(&mut b).ok_or(Lost("a block without text"))?, &m);
                b
            }
            Ask::Group(all) => {
                let mut all = all.clone();
                let b = Arc::make_mut(all.first_mut().ok_or(Lost("no blocks"))?);
                front(first_para(b).ok_or(Lost("a block without text"))?, &m);
                body.extend(all);
                // The next one starts here.
                body.push(wordcraft_doc::para_block(Paragraph::with_text("\u{10FFFC}", Default::default())));
                continue;
            }
        };
        body.push(Arc::new(b));
    }
    if body.is_empty() {
        body.push(wordcraft_doc::para_block(Paragraph::new()));
    }
    // The sections, so that their headers are written.
    each(&now.body, &mut |p| {
        if p.section.is_some() {
            let mut q = Paragraph::new();
            q.section = p.section.clone();
            body.push(wordcraft_doc::para_block(q));
        }
    });
    d.body = body;
    for (id, p) in d.parts.iter_mut().filter(|(_, p)| matches!(p.kind, PartKind::Footnote | PartKind::Endnote | PartKind::Header | PartKind::Footer)) {
        let Some(m) = para_mark(PART_MARKS + *id as usize) else { continue };
        if let Some(q) = p.blocks.first_mut().and_then(|b| first_para(Arc::make_mut(b))) {
            front(q, &m.to_string());
        }
    }
    let bytes = wordcraft_docx::write(&d).map_err(|_| Lost("the writer refused"))?;
    let mut parts = keep::parts(&bytes).ok_or(Lost("no package"))?;
    let main = parts.get("word/document.xml").and_then(|b| String::from_utf8(b.clone()).ok()).ok_or(Lost("no document"))?;
    let main = tokens(&main, "word/document.xml", &note_ids(&parts))?;
    let x = Xml::parse(&main).ok_or(Lost("not well-formed"))?;
    let mut answers = vec![String::new(); asked.len()];
    let mut found = 0;
    let body = x.named("w:body").next().ok_or(Lost("no body"))?;
    for t in x.named("w:t") {
        let text = x.text(x.inner(t));
        let Some(i) = text.chars().next().and_then(align::mark_of).filter(|i| *i < asked.len()) else { continue };
        let Some(run) = x.above(t, "w:r") else { continue };
        let Some(p) = x.above(run, "w:p") else { continue };
        found += 1;
        answers[i] = match &asked[i] {
            Ask::Inline(_) => {
                let end = x.inside(p).filter(|e| x.name(*e) == "w:t" && x.text(x.inner(*e)) == EDGE.to_string()).filter_map(|e| x.above(e, "w:r")).last().ok_or(Lost("a piece without an end"))?;
                if x.els[end].parent != p || x.els[run].parent != p {
                    return no("a piece in a wrapper");
                }
                x.text((x.range(run).1, x.range(end).0)).to_string()
            }
            Ask::Letters(_) => x.inside(p).filter(|e| x.name(*e) == "w:r" && *e != run).find_map(|r| Some(x.child(r, "w:rPr").map_or(String::new(), |e| x.whole(e).to_string()))).unwrap_or_default(),
            Ask::Shape(_) => x.child(p, "w:pPr").map_or(String::new(), |e| x.whole(e).to_string()),
            Ask::Group(_) => {
                let mut top = p;
                while x.els[top].parent != body && x.els[top].parent != NONE {
                    top = x.els[top].parent;
                }
                let end = x.children(body).filter(|c| *c > top).find(|c| x.name(*c) == "w:p" && x.inside(*c).any(|t| x.name(t) == "w:t" && x.text(x.inner(t)) == "\u{10FFFC}") && !x.inside(*c).any(|t| x.name(t) == "w:pPr")).ok_or(Lost("a stretch without an end"))?;
                let r = x.range(run);
                format!("{}{}", &main[x.range(top).0..r.0], &main[r.1..x.range(end).0])
            }
            Ask::Whole(_) => {
                let mut top = p;
                while x.els[top].parent != body && x.els[top].parent != NONE {
                    top = x.els[top].parent;
                }
                let r = x.range(run);
                let (a, b) = x.range(top);
                format!("{}{}", &main[a..r.0], &main[r.1..b])
            }
        };
    }
    if found != asked.len() {
        return no("a piece the writer left out");
    }
    // Notes and headers say which they are by the same marks, which go again.
    let mut notes = HashMap::new();
    let mut heads = HashMap::new();
    let names: Vec<String> = parts.keys().filter(|n| is_story(n) && *n != "word/document.xml").cloned().collect();
    for name in names {
        let Some(src) = String::from_utf8(parts[&name].clone()).ok() else { continue };
        let Some(x) = Xml::parse(&src) else { continue };
        let mut e = Edits::default();
        for t in x.named("w:t") {
            let Some(id) = x.text(x.inner(t)).chars().next().and_then(align::mark_of).and_then(|i| i.checked_sub(PART_MARKS)) else { continue };
            let Some(run) = x.above(t, "w:r") else { continue };
            e.put(x.range(run).0, x.range(run).1, "");
            let foot = name.ends_with("footnotes.xml");
            match x.above(t, if foot { "w:footnote" } else { "w:endnote" }) {
                Some(n) => drop(notes.insert((foot, x.attr(n, "w:id").unwrap_or_default().into_owned()), id as u32)),
                None => drop(heads.insert(id as u32, name.clone())),
            }
        }
        if let Some(s) = e.apply(&src) {
            parts.insert(name, s.into_bytes());
        }
    }
    Ok(New { answers, parts, notes, heads })
}

/// The part number of each note in the writer's files, by the mark it carries.
fn note_ids(parts: &Parts) -> HashMap<(bool, String), u32> {
    let mut out = HashMap::new();
    for (name, foot) in [("word/footnotes.xml", true), ("word/endnotes.xml", false)] {
        let Some(x) = parts.get(name).and_then(|b| std::str::from_utf8(b).ok()).and_then(Xml::parse) else { continue };
        for t in x.named("w:t") {
            let Some(id) = x.text(x.inner(t)).chars().next().and_then(align::mark_of).and_then(|i| i.checked_sub(PART_MARKS)) else { continue };
            if let Some(n) = x.above(t, if foot { "w:footnote" } else { "w:endnote" }) {
                out.insert((foot, x.attr(n, "w:id").unwrap_or_default().into_owned()), id as u32);
            }
        }
    }
    out
}

/// The writer's ids under names of their own, so that they cannot be taken for the file's.
fn tokens(xml: &str, part: &str, notes: &HashMap<(bool, String), u32>) -> Done<String> {
    let x = Xml::parse(xml).ok_or(Lost("not well-formed"))?;
    let mut e = Edits::default();
    for i in 0..x.els.len() {
        let name = x.name(i);
        let tag = x.tag(i);
        let mut new: Option<String> = None;
        for (k, v, _) in attrs(tag) {
            let set = |new: &mut Option<String>, v: String| *new = Some(set_attr(new.as_deref().unwrap_or(tag), k, Some(&v)));
            if k.starts_with("r:") && v.starts_with("rId") {
                set(&mut new, format!("lite-rel:{part}:{v}"));
            } else if k == "w:id" && matches!(name, "w:footnoteReference" | "w:endnoteReference") {
                let foot = name == "w:footnoteReference";
                if let Some(n) = notes.get(&(foot, v.to_string())) {
                    set(&mut new, format!("lite-note:{}:{n}", if foot { "f" } else { "e" }));
                }
            } else if (k == "w:id" && matches!(name, "w:bookmarkStart" | "w:bookmarkEnd")) || (k == "id" && name == "wp:docPr") {
                if let Ok(n) = v.parse::<u32>() {
                    set(&mut new, (n % 100_000 + 700_000).to_string());
                }
            }
        }
        if let Some(n) = new {
            e.put(x.els[i].open.0, x.els[i].open.1, n);
        }
    }
    e.apply(xml).ok_or(Lost("overlapping changes"))
}

fn rels_of(part: &str) -> String {
    let (dir, name) = part.rsplit_once('/').unwrap_or(("", part));
    format!("{dir}{}_rels/{name}.rels", if dir.is_empty() { "" } else { "/" })
}

/// A relationship: id, type, target, whether it leaves the file.
type Rel = (String, String, String, bool);

fn rels(parts: &Parts, part: &str) -> Vec<Rel> {
    let Some(x) = parts.get(&rels_of(part)).and_then(|b| std::str::from_utf8(b).ok()).and_then(Xml::parse) else { return Vec::new() };
    (0..x.els.len())
        .filter(|e| x.local(*e) == "Relationship")
        .map(|e| {
            let a = |n| x.attr(e, n).unwrap_or_default().into_owned();
            (a("Id"), a("Type"), a("Target"), a("TargetMode") == "External")
        })
        .collect()
}

/// The part a target names, seen from `part`.
fn target(part: &str, t: &str) -> String {
    if let Some(t) = t.strip_prefix('/') {
        return t.to_string();
    }
    let mut dir: Vec<&str> = part.split('/').collect();
    dir.pop();
    for s in t.split('/') {
        match s {
            "." => {}
            ".." => drop(dir.pop()),
            s => dir.push(s),
        }
    }
    dir.join("/")
}

/// The last word of a relationship's type: strict and transitional files differ before it.
fn kind(t: &str) -> &str {
    t.rsplit('/').next().unwrap_or(t)
}

/// Adds what the changed parts need to a package.
struct Merge<'n> {
    out: Parts,
    new: &'n Parts,
    copied: HashMap<String, String>,
    fresh: usize,
}

impl Merge<'_> {
    fn add_rel(&mut self, part: &str, ty: &str, t: &str, external: bool) -> Done<String> {
        if let Some(r) = rels(&self.out, part).into_iter().find(|r| kind(&r.1) == kind(ty) && r.3 == external && if external { r.2 == t } else { target(part, &r.2) == target(part, t) }) {
            return Ok(r.0);
        }
        self.fresh += 1;
        let taken = rels(&self.out, part);
        let mut id = format!("rIdLite{}", self.fresh);
        while taken.iter().any(|r| r.0 == id) {
            self.fresh += 1;
            id = format!("rIdLite{}", self.fresh);
        }
        let name = rels_of(part);
        let src = match self.out.get(&name) {
            Some(b) => String::from_utf8(b.clone()).map_err(|_| Lost("relationships that are not text"))?,
            None => "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>".to_string(),
        };
        let x = Xml::parse(&src).filter(|x| !x.els.is_empty()).ok_or(Lost("not well-formed"))?;
        let pre = x.name(0).rsplit_once(':').map_or(String::new(), |p| format!("{}:", p.0));
        let el = format!("<{pre}Relationship Id=\"{id}\" Type=\"{}\" Target=\"{}\"{}/>", escape(ty), escape(t), if external { " TargetMode=\"External\"" } else { "" });
        let mut e = Edits::default();
        if x.is_empty(0) {
            e.put(x.els[0].open.0, x.els[0].open.1, format!("{}>{el}</{}>", x.tag(0).trim_end_matches('>').trim_end_matches('/').trim_end(), x.name(0)));
        } else {
            e.insert(x.els[0].close.0, el);
        }
        let s = e.apply(&src).ok_or(Lost("overlapping changes"))?;
        self.out.insert(name, s.into_bytes());
        Ok(id)
    }

    /// The content type of a part of the writer's, put into the package for `name`.
    fn content_type(&mut self, from: &str, name: &str) -> Done<()> {
        const TYPES: &str = "[Content_Types].xml";
        let ext = |n: &str| n.rsplit_once('.').map_or(String::new(), |e| e.1.to_ascii_lowercase());
        let read = |p: &Parts, name: &str| -> (Option<String>, Option<String>) {
            let Some(x) = p.get(TYPES).and_then(|b| std::str::from_utf8(b).ok()).and_then(Xml::parse) else { return (None, None) };
            let own = (0..x.els.len()).find(|e| x.local(*e) == "Override" && x.attr(*e, "PartName").is_some_and(|n| n.trim_start_matches('/').eq_ignore_ascii_case(name))).and_then(|e| x.attr(e, "ContentType").map(|c| c.into_owned()));
            let all = (0..x.els.len()).find(|e| x.local(*e) == "Default" && x.attr(*e, "Extension").is_some_and(|n| n.eq_ignore_ascii_case(&ext(name)))).and_then(|e| x.attr(e, "ContentType").map(|c| c.into_owned()));
            (own, all)
        };
        let (own, all) = read(self.new, from);
        let Some(want) = own.or(all) else { return Ok(()) };
        let (have, any) = read(&self.out, name);
        if have.or(any).as_deref() == Some(&want) {
            return Ok(());
        }
        let src = self.out.get(TYPES).and_then(|b| String::from_utf8(b.clone()).ok()).ok_or(Lost("no content types"))?;
        let x = Xml::parse(&src).filter(|x| !x.els.is_empty()).ok_or(Lost("not well-formed"))?;
        let pre = x.name(0).rsplit_once(':').map_or(String::new(), |p| format!("{}:", p.0));
        let mut e = Edits::default();
        e.insert(x.els[0].close.0, format!("<{pre}Override PartName=\"/{}\" ContentType=\"{}\"/>", escape(name), escape(&want)));
        let s = e.apply(&src).ok_or(Lost("overlapping changes"))?;
        self.out.insert(TYPES.into(), s.into_bytes());
        Ok(())
    }

    /// Takes a part of the writer's over, with what it points to; its name in the package.
    fn copy(&mut self, from: &str) -> Done<String> {
        if let Some(n) = self.copied.get(from) {
            return Ok(n.clone());
        }
        let Some(data) = self.new.get(from).cloned() else { return no("a part the writer left out") };
        let points = rels(self.new, from);
        if points.is_empty() && self.out.get(from) == Some(&data) {
            self.copied.insert(from.into(), from.into());
            return Ok(from.into());
        }
        let mut name = from.to_string();
        let mut n = 1;
        while self.out.contains_key(&name) {
            n += 1;
            let (stem, ext) = from.rsplit_once('.').unwrap_or((from, "bin"));
            name = format!("{stem}-lite{n}.{ext}");
        }
        self.copied.insert(from.into(), name.clone());
        self.out.insert(name.clone(), data);
        self.content_type(from, &name)?;
        // Its own relationships keep their ids; what they point to comes along.
        if let Some(r) = self.new.get(&rels_of(from)) {
            let src = String::from_utf8(r.clone()).map_err(|_| Lost("relationships that are not text"))?;
            let x = Xml::parse(&src).ok_or(Lost("not well-formed"))?;
            let mut e = Edits::default();
            for i in (0..x.els.len()).filter(|e| x.local(*e) == "Relationship" && x.attr(*e, "TargetMode").as_deref() != Some("External")) {
                let t = target(from, &x.attr(i, "Target").unwrap_or_default());
                let to = self.copy(&t)?;
                e.put(x.els[i].open.0, x.els[i].open.1, set_attr(x.tag(i), "Target", Some(&format!("/{to}"))));
            }
            let s = e.apply(&src).ok_or(Lost("overlapping changes"))?;
            self.out.insert(rels_of(&name), s.into_bytes());
        }
        Ok(name)
    }

    /// The writer's part of a kind the main part points to, in place of the file's.
    fn swap(&mut self, ty: &str) -> Done<()> {
        const MAIN: &str = "word/document.xml";
        let theirs = rels(self.new, MAIN).into_iter().find(|r| kind(&r.1) == ty);
        let own = rels(&self.out, MAIN).into_iter().find(|r| kind(&r.1) == ty);
        let Some(t) = theirs else {
            return Ok(());
        };
        let from = target(MAIN, &t.2);
        match own {
            Some(o) => {
                let name = target(MAIN, &o.2);
                self.out.remove(&name);
                self.out.remove(&rels_of(&name));
                self.copied.remove(&from);
                let now = self.copy(&from)?;
                if now != name {
                    let data = self.out.remove(&now).unwrap_or_default();
                    self.out.insert(name.clone(), data);
                    if let Some(r) = self.out.remove(&rels_of(&now)) {
                        self.out.insert(rels_of(&name), r);
                    }
                }
            }
            None => {
                let now = self.copy(&from)?;
                self.add_rel(MAIN, &t.1, now.strip_prefix("word/").unwrap_or(&now), false)?;
            }
        }
        Ok(())
    }

    /// Gives the ids of [`tokens`] their place in `part`.
    fn settle(&mut self, part: &str, mut xml: String, notes: &mut dyn FnMut(&mut Self, bool, u32) -> Done<String>, heads: &HashMap<u32, String>) -> Done<String> {
        while let Some(i) = xml.find("lite-rel:") {
            let end = i + xml[i..].find('"').ok_or(Lost("a broken id"))?;
            let token = xml[i..end].to_string();
            let (from, id) = token["lite-rel:".len()..].rsplit_once(':').ok_or(Lost("a broken id"))?;
            let r = rels(self.new, from).into_iter().find(|r| r.0 == id).ok_or(Lost("a relationship the writer left out"))?;
            let t = if r.3 {
                r.2.clone()
            } else {
                let name = self.copy(&target(from, &r.2))?;
                match name.strip_prefix("word/") {
                    Some(n) => n.to_string(),
                    None => format!("/{name}"),
                }
            };
            let id = self.add_rel(part, &r.1, &t, r.3)?;
            xml = xml.replace(&format!("\"{token}\""), &format!("\"{id}\""));
        }
        while let Some(i) = xml.find("\"lite-part-") {
            let end = i + 1 + xml[i + 1..].find('"').ok_or(Lost("a broken id"))?;
            let n: u32 = xml[i + 11..end].parse().map_err(|_| Lost("a broken id"))?;
            let from = heads.get(&n).ok_or(Lost("a header the writer left out"))?.clone();
            let name = self.copy(&from)?;
            let ty = format!("http://schemas.openxmlformats.org/officeDocument/2006/relationships/{}", if from.contains("footer") { "footer" } else { "header" });
            let id = self.add_rel(part, &ty, name.strip_prefix("word/").unwrap_or(&name), false)?;
            xml.replace_range(i + 1..end, &id);
        }
        while let Some(i) = xml.find("\"lite-note:") {
            let end = i + 1 + xml[i + 1..].find('"').ok_or(Lost("a broken id"))?;
            let foot = xml[i + 11..].starts_with('f');
            let n: u32 = xml[i + 13..end].parse().map_err(|_| Lost("a broken id"))?;
            let id = notes(self, foot, n)?;
            xml.replace_range(i + 1..end, &id);
        }
        Ok(xml)
    }
}

/// Declares in `xml`'s root the prefixes it uses and `like` (the writer's root) declares.
fn declare(xml: &str, like: &str) -> Done<String> {
    let x = Xml::parse(xml).filter(|x| !x.els.is_empty()).ok_or(Lost("not well-formed"))?;
    let l = Xml::parse(like).filter(|x| !x.els.is_empty()).ok_or(Lost("not well-formed"))?;
    let words = matches!(x.local(0), "document" | "hdr" | "ftr" | "footnotes" | "endnotes" | "comments" | "styles" | "numbering");
    if words && (!x.name(0).starts_with("w:") || x.attr(0, "xmlns:w").is_none()) {
        return no("another prefix for Word's names");
    }
    let mut used: Vec<&str> = Vec::new();
    for e in 0..x.els.len() {
        for n in std::iter::once(x.name(e)).chain(attrs(x.tag(e)).map(|a| a.0)) {
            if let Some((p, _)) = n.split_once(':') {
                if p != "xmlns" && !used.contains(&p) {
                    used.push(p);
                }
            }
        }
    }
    let mut tag = x.tag(0).to_string();
    let skip = l.attr(0, "mc:Ignorable").map(|v| v.into_owned()).unwrap_or_default();
    let mut ignore: Vec<String> = x.attr(0, "mc:Ignorable").map(|v| v.split_whitespace().map(String::from).collect()).unwrap_or_default();
    let had = ignore.len();
    for p in used {
        let key = format!("xmlns:{p}");
        if x.attr(0, &key).is_some() {
            continue;
        }
        let Some(uri) = l.attr(0, &key) else { continue };
        tag = set_attr(&tag, &key, Some(&uri));
        if skip.split_whitespace().any(|s| s == p) && !ignore.iter().any(|s| s == p) {
            ignore.push(p.to_string());
        }
    }
    if ignore.len() > had {
        if !tag.contains("xmlns:mc=") {
            tag = set_attr(&tag, "xmlns:mc", Some("http://schemas.openxmlformats.org/markup-compatibility/2006"));
        }
        tag = set_attr(&tag, "mc:Ignorable", Some(&ignore.join(" ")));
    }
    if tag == x.tag(0) {
        return Ok(xml.to_string());
    }
    Ok(format!("{}{tag}{}", &xml[..x.els[0].open.0], &xml[x.els[0].open.1..]))
}

/// Changes the children of a part's root one by one: those named alike by `key`.
fn merge_list(own: &str, was: &str, now: &str, key: impl Fn(&Xml, usize) -> String, before: &dyn Fn(&str) -> &'static [&'static str]) -> Done<String> {
    let (o, w, n) = (Xml::parse(own).ok_or(Lost("not well-formed"))?, Xml::parse(was).ok_or(Lost("not well-formed"))?, Xml::parse(now).ok_or(Lost("not well-formed"))?);
    let list = |x: &Xml| -> Vec<(String, usize)> { if x.els.is_empty() { Vec::new() } else { x.children(0).map(|c| (key(x, c), c)).collect() } };
    let (lo, lw, ln) = (list(&o), list(&w), list(&n));
    let mut e = Edits::default();
    let find = |l: &[(String, usize)], k: &str| l.iter().find(|x| x.0 == k).map(|x| x.1);
    for (k, c) in &ln {
        let a = find(&lw, k).map_or(String::new(), |c| w.whole(c).to_string());
        let b = n.whole(*c).to_string();
        if a == b {
            continue;
        }
        match find(&lo, k) {
            Some(m) => {
                let (f, t) = o.range(m);
                e.put(f, t, patch(o.whole(m), &a, &b));
            }
            None => {
                let names = before(n.name(*c));
                let at = o.children(0).find(|c| names.contains(&o.name(*c))).map_or(o.els[0].close.0, |c| o.range(c).0);
                e.insert(at, b);
            }
        }
    }
    for (k, _) in &lw {
        if find(&ln, k).is_none() {
            if let Some(m) = find(&lo, k) {
                let (f, t) = o.range(m);
                e.put(f, t, "");
            }
        }
    }
    e.apply(own).ok_or(Lost("overlapping changes"))
}

impl Save<'_> {
    fn finish(mut self, new: New) -> Done<Option<Parts>> {
        let (base, now) = (self.base, self.now);
        let comments = base.comments != now.comments || base.comments.values().any(|c| base.parts.get(&c.part).map(|p| &p.blocks) != now.parts.get(&c.part).map(|p| &p.blocks));
        let looks = base.styles != now.styles;
        let lists = base.numbering != now.numbering;
        let sets = base.settings != now.settings;
        let core = base.core != now.core;
        if self.edits.is_empty() && !comments && !looks && !lists && !sets && !core {
            return Ok(None);
        }
        // Text boxes have a second copy for programs of before 2010.
        for (part, t) in std::mem::take(&mut self.boxes) {
            let src = self.source(&part)?;
            let x = Xml::parse(&src).ok_or(Lost("not well-formed"))?;
            let Some(alt) = x.above(t, "mc:AlternateContent") else { continue };
            let Some(choice) = x.above(t, "mc:Choice") else { continue };
            let nth = x.inside(choice).filter(|e| x.name(*e) == "w:txbxContent" && *e < t).count();
            let Some(copy) = x.child(alt, "mc:Fallback").and_then(|f| x.inside(f).filter(|e| x.name(*e) == "w:txbxContent").nth(nth)) else { continue };
            let (a, b) = x.inner(t);
            if let Some(text) = self.edits(&part).within(a, b).apply_in(&src, a, b) {
                let (a, b) = x.inner(copy);
                self.edits(&part).put(a, b, text);
            }
        }
        let mut m = Merge { out: self.old.clone(), new: &new.parts, copied: HashMap::new(), fresh: 0 };
        const MAIN: &str = "word/document.xml";
        let like = String::from_utf8(new.parts[MAIN].clone()).map_err(|_| Lost("no document"))?;
        // New notes go into the file's list of them.
        let mut noted: HashMap<(bool, u32), String> = HashMap::new();
        let mut more: BTreeMap<String, String> = BTreeMap::new();
        let map = self.map;
        let first = self.first.clone();
        let old = self.old;
        let new_notes = &new.notes;
        let mut notes = |m: &mut Merge, foot: bool, n: u32| -> Done<String> {
            if let Some(id) = noted.get(&(foot, n)) {
                return Ok(id.clone());
            }
            let tag = if foot { "w:footnote" } else { "w:endnote" };
            let name = if foot { "word/footnotes.xml" } else { "word/endnotes.xml" };
            // One of the file's: its paragraphs say where it is.
            if let Some(site) = base.parts.get(&n).and_then(|_| first.get(&n)).and_then(|i| map.anchors.get(*i)).and_then(|a| a.as_ref()).map(|a| &map.sites[a.site]) {
                let src = old.get(&site.part).and_then(|b| std::str::from_utf8(b).ok()).ok_or(Lost("no notes"))?;
                let x = Xml::parse(src).ok_or(Lost("not well-formed"))?;
                if let Some(e) = x.above(site.el, tag) {
                    let id = x.attr(e, "w:id").unwrap_or_default().into_owned();
                    noted.insert((foot, n), id.clone());
                    return Ok(id);
                }
            }
            let theirs = new_notes.iter().find(|(k, v)| k.0 == foot && **v == n).map(|(k, _)| k.1.clone()).ok_or(Lost("a note the writer left out"))?;
            let src = m.new.get(name).and_then(|b| String::from_utf8(b.clone()).ok()).ok_or(Lost("no notes"))?;
            if !m.out.contains_key(name) {
                // The first note: the writer's file with its separators only.
                let x = Xml::parse(&src).ok_or(Lost("not well-formed"))?;
                let mut e = Edits::default();
                for c in x.children(0).filter(|c| x.attr(*c, "w:type").is_none()) {
                    e.put(x.range(c).0, x.range(c).1, "");
                }
                let empty = e.apply(&src).ok_or(Lost("overlapping changes"))?;
                m.out.insert(name.into(), empty.into_bytes());
                m.content_type(name, name)?;
                let r = rels(m.new, MAIN).into_iter().find(|r| target(MAIN, &r.2) == name).ok_or(Lost("no notes"))?;
                m.add_rel(MAIN, &r.1, &r.2, false)?;
            }
            let src = tokens(&src, name, new_notes)?;
            let x = Xml::parse(&src).ok_or(Lost("not well-formed"))?;
            let e = x.children(0).find(|c| x.name(*c) == tag && x.attr(*c, "w:id").as_deref() == Some(&theirs)).ok_or(Lost("a note the writer left out"))?;
            let have = m.out.get(name).and_then(|b| String::from_utf8(b.clone()).ok()).ok_or(Lost("no notes"))?;
            let text = more.entry(name.to_string()).or_default();
            let top = Xml::parse(&have).map(|x| x.children(0).filter_map(|c| x.attr(c, "w:id")?.parse::<i64>().ok()).max().unwrap_or(0)).unwrap_or(0);
            let id = (top + 1 + noted.len() as i64).to_string();
            let own = x.whole(e);
            text.push_str(&own.replacen(x.tag(e), &set_attr(x.tag(e), "w:id", Some(&id)), 1));
            noted.insert((foot, n), id.clone());
            Ok(id)
        };
        for (part, e) in std::mem::take(&mut self.edits) {
            let src = self.source(&part)?;
            let xml = e.outermost().apply(&src).ok_or(Lost("overlapping changes"))?;
            if let (Some(d), true) = (std::env::var_os("LITE_SPLICE_DUMP"), Xml::parse(&xml).is_none()) {
                let _ = std::fs::write(d, &xml);
            }
            let xml = declare(&xml, &like)?;
            let xml = m.settle(&part, xml, &mut notes, &new.heads)?;
            m.out.insert(part, xml.into_bytes());
        }
        // Notes whose mark is gone go too.
        let refs = |d: &Document| -> Vec<u32> {
            let mut v = Vec::new();
            for s in align::stories(d) {
                each(s, &mut |p| v.extend(p.objects.iter().filter_map(|o| if let InlineObject::NoteRef { id, .. } = o { Some(*id) } else { None })));
            }
            v
        };
        let (had, has) = (refs(base), refs(now));
        let gone: Vec<u32> = had.into_iter().filter(|i| !has.contains(i)).collect();
        for n in gone {
            let Some(site) = self.first.get(&n).and_then(|i| map.anchors.get(*i)).and_then(|a| a.as_ref()).map(|a| &map.sites[a.site]) else { continue };
            let src = old.get(&site.part).and_then(|b| std::str::from_utf8(b).ok()).ok_or(Lost("no notes"))?;
            let x = Xml::parse(src).ok_or(Lost("not well-formed"))?;
            if let Some(e) = x.above(site.el, "w:footnote").or_else(|| x.above(site.el, "w:endnote")) {
                let id = x.attr(e, "w:id").unwrap_or_default().into_owned();
                let tag = x.name(e);
                let cur = String::from_utf8(m.out[&site.part].clone()).map_err(|_| Lost("no notes"))?;
                let y = Xml::parse(&cur).ok_or(Lost("not well-formed"))?;
                let found = y.children(0).find(|c| y.name(*c) == tag && y.attr(*c, "w:id").as_deref() == Some(&id));
                if let Some(e) = found {
                    let mut ed = Edits::default();
                    ed.put(y.range(e).0, y.range(e).1, "");
                    let s = ed.apply(&cur).ok_or(Lost("overlapping changes"))?;
                    m.out.insert(site.part.clone(), s.into_bytes());
                }
            }
        }
        for (name, text) in more {
            let cur = String::from_utf8(m.out[&name].clone()).map_err(|_| Lost("no notes"))?;
            let at = cur.rfind("</").ok_or(Lost("no notes"))?;
            let xml = declare(&format!("{}{text}{}", &cur[..at], &cur[at..]), &like)?;
            let xml = m.settle(&name, xml, &mut |_, _, _| no("a note in a note"), &new.heads)?;
            m.out.insert(name, xml.into_bytes());
        }
        if comments {
            if now.comments.is_empty() {
                drop_comments(&mut m.out)?;
            } else {
                m.comments(base, now, &new.heads, &like)?;
            }
        }
        if looks || lists {
            let was = written(base, &[])?;
            if looks {
                m.merge("styles", &was.parts, |x, c| format!("{} {}", x.name(c), x.attr(c, "w:styleId").unwrap_or_default()), &|_| &[])?;
            }
            if lists {
                m.merge("numbering", &was.parts, |x, c| format!("{} {}", x.name(c), x.attr(c, "w:numId").or_else(|| x.attr(c, "w:abstractNumId")).unwrap_or_default()), &|n| if n == "w:abstractNum" { &["w:num", "w:numIdMacAtCleanup"] } else { &["w:numIdMacAtCleanup"] })?;
            }
        }
        if sets {
            m.swap("settings")?;
        }
        if core {
            if let Some(c) = new.parts.get("docProps/core.xml") {
                m.out.insert("docProps/core.xml".into(), c.clone());
            }
        }
        Ok(Some(m.out))
    }
}

/// The id Word links a comment's extras by: its last paragraph's.
fn last_id(x: &Xml, e: usize) -> Option<(usize, Option<String>)> {
    let p = x.inside(e).filter(|c| x.name(*c) == "w:p").last()?;
    Some((p, x.attr(p, "w14:paraId").map(|v| v.into_owned())))
}

impl Merge<'_> {
    fn text(&self, name: &str) -> Done<String> {
        self.out.get(name).and_then(|b| String::from_utf8(b.clone()).ok()).ok_or(Lost("a part that is not text"))
    }

    /// The comments that are new, changed or gone; the others stay as they are.
    fn comments(&mut self, base: &Document, now: &Document, heads: &HashMap<u32, String>, like: &str) -> Done<()> {
        const MAIN: &str = "word/document.xml";
        let own = rels(&self.out, MAIN).into_iter().find(|r| kind(&r.1) == "comments").map(|r| target(MAIN, &r.2)).filter(|n| self.out.contains_key(n));
        let Some(own) = own else {
            for ty in ["comments", "commentsExtended", "commentsIds", "commentsExtensible", "people"] {
                self.swap(ty)?;
            }
            return Ok(());
        };
        let same = |id: &u32| match (base.comments.get(id), now.comments.get(id)) {
            (Some(a), Some(b)) => a == b && base.parts.get(&a.part).map(|p| &p.blocks) == now.parts.get(&b.part).map(|p| &p.blocks),
            _ => false,
        };
        let theirs = self.new.get("word/comments.xml").and_then(|b| String::from_utf8(b.clone()).ok()).ok_or(Lost("comments the writer left out"))?;
        let theirs = tokens(&theirs, "word/comments.xml", &HashMap::new())?;
        let n = Xml::parse(&theirs).ok_or(Lost("not well-formed"))?;
        let src = self.text(&own)?;
        let o = Xml::parse(&src).ok_or(Lost("not well-formed"))?;
        let find = |x: &Xml, id: u32| x.children(0).find(|c| x.name(*c) == "w:comment" && x.attr(*c, "w:id").and_then(|v| v.parse::<u32>().ok()) == Some(id));
        let mut e = Edits::default();
        // The writer's paragraph ids, and what they are in the file.
        let mut ids: HashMap<String, String> = HashMap::new();
        let mut fresh: Vec<String> = Vec::new();
        for id in now.comments.keys() {
            let mine = find(&o, *id);
            let c = find(&n, *id).ok_or(Lost("a comment the writer left out"))?;
            let (np, nid) = last_id(&n, c).ok_or(Lost("a comment without text"))?;
            let nid = nid.unwrap_or_default();
            let had = mine.and_then(|m| last_id(&o, m)).and_then(|(p, i)| Some((p, i?)));
            let keep = had.as_ref().map_or(nid.clone(), |h| h.1.clone());
            ids.insert(nid.clone(), keep.clone());
            if let (Some(m), true) = (mine, same(id)) {
                if had.is_none() {
                    if let Some((p, _)) = last_id(&o, m) {
                        e.put(o.els[p].open.0, o.els[p].open.1, set_attr(o.tag(p), "w14:paraId", Some(&keep)));
                    }
                }
                continue;
            }
            let text = n.whole(c).replacen(n.tag(np), &set_attr(n.tag(np), "w14:paraId", Some(&keep)), 1);
            match mine {
                Some(m) => e.put(o.range(m).0, o.range(m).1, text),
                None => {
                    e.insert(o.els[0].close.0, text);
                }
            }
            fresh.push(nid);
        }
        let mut gone: Vec<String> = Vec::new();
        for id in base.comments.keys().filter(|i| !now.comments.contains_key(i)) {
            if let Some(m) = find(&o, *id) {
                gone.extend(last_id(&o, m).and_then(|x| x.1));
                e.put(o.range(m).0, o.range(m).1, "");
            }
        }
        let xml = declare(&e.apply(&src).ok_or(Lost("overlapping changes"))?, like)?;
        let xml = self.settle(&own, xml, &mut |_, _, _| no("a note in a comment"), heads)?;
        self.out.insert(own, xml.into_bytes());

        // Threads and states, then Word's lasting ids, then who wrote them.
        let mut lasting: Vec<String> = Vec::new();
        for (ty, key) in [("commentsExtended", "paraId"), ("commentsIds", "paraId"), ("commentsExtensible", "durableId"), ("people", "author")] {
            let Some(t) = rels(self.new, MAIN).into_iter().find(|r| kind(&r.1) == ty) else { continue };
            let name = target(MAIN, &t.2);
            let Some(theirs) = self.new.get(&name).and_then(|b| String::from_utf8(b.clone()).ok()) else { continue };
            let n = Xml::parse(&theirs).filter(|x| !x.els.is_empty()).ok_or(Lost("not well-formed"))?;
            let get = |x: &Xml, c: usize, k: &str| attrs(x.tag(c)).find(|a| a.0.rsplit(':').next() == Some(k)).map(|a| (a.0.to_string(), a.1.to_string()));
            // An entry with the file's paragraph ids.
            let local = |c: usize| {
                let mut tag = n.tag(c).to_string();
                for k in ["paraId", "paraIdParent"] {
                    if let Some((full, v)) = get(&n, c, k) {
                        if let Some(to) = ids.get(&v) {
                            tag = set_attr(&tag, &full, Some(to));
                        }
                    }
                }
                n.whole(c).replacen(n.tag(c), &tag, 1)
            };
            let own = rels(&self.out, MAIN).into_iter().find(|r| kind(&r.1) == ty).map(|r| target(MAIN, &r.2)).filter(|n| self.out.contains_key(n));
            let Some(own) = own else {
                self.swap(ty)?;
                if ty != "people" && ty != "commentsExtensible" {
                    let body: String = n.children(0).map(local).collect();
                    let whole = format!("{}{body}{}", &theirs[..n.els[0].open.1], &theirs[n.els[0].close.0..]);
                    self.out.insert(name, whole.into_bytes());
                }
                continue;
            };
            let src = self.text(&own)?;
            let o = Xml::parse(&src).filter(|x| !x.els.is_empty()).ok_or(Lost("not well-formed"))?;
            let mut e = Edits::default();
            let at = |v: &str| o.children(0).find(|c| get(&o, *c, key).is_some_and(|a| a.1.eq_ignore_ascii_case(v)));
            let mut add = String::new();
            for c in n.children(0) {
                let Some((_, v)) = get(&n, c, key) else { continue };
                let wanted = match ty {
                    "commentsExtensible" => lasting.contains(&v),
                    "people" => true,
                    _ => fresh.contains(&v),
                };
                if !wanted {
                    continue;
                }
                let text = local(c);
                if ty == "commentsIds" {
                    lasting.extend(get(&n, c, "durableId").map(|a| a.1));
                }
                let mine = if matches!(ty, "commentsExtended" | "commentsIds") { ids.get(&v).cloned().unwrap_or(v) } else { v };
                match at(&mine) {
                    // Only the thread's state changes in an entry that is there.
                    Some(m) if ty == "commentsExtended" => e.put(o.range(m).0, o.range(m).1, patch(o.whole(m), "", &text)),
                    Some(_) => {}
                    None => add.push_str(&text),
                }
            }
            for g in &gone {
                if let Some(m) = at(g).filter(|_| ty != "people" && ty != "commentsExtensible") {
                    e.put(o.range(m).0, o.range(m).1, "");
                }
            }
            if o.is_empty(0) {
                let tag = o.tag(0).trim_end_matches('>').trim_end_matches('/').trim_end();
                e.put(o.els[0].open.0, o.els[0].open.1, format!("{tag}>{add}</{}>", o.name(0)));
            } else {
                e.insert(o.els[0].close.0, add);
            }
            let out = declare(&e.apply(&src).ok_or(Lost("overlapping changes"))?, &theirs)?;
            self.out.insert(own, out.into_bytes());
        }
        Ok(())
    }

    /// Merges the writer's changes to a list part (styles, numbering) into the file's.
    fn merge(&mut self, ty: &str, was: &Parts, key: impl Fn(&Xml, usize) -> String, before: &dyn Fn(&str) -> &'static [&'static str]) -> Done<()> {
        const MAIN: &str = "word/document.xml";
        let own = rels(&self.out, MAIN).into_iter().find(|r| kind(&r.1) == ty);
        let Some(own) = own.map(|r| target(MAIN, &r.2)).filter(|n| self.out.contains_key(n)) else { return self.swap(ty) };
        let name = format!("word/{ty}.xml");
        let get = |p: &Parts, n: &str| p.get(n).and_then(|b| String::from_utf8(b.clone()).ok());
        let now = get(self.new, &name).ok_or(Lost("a list the writer left out"))?;
        let was = get(was, &name).unwrap_or_else(|| "<x></x>".into());
        let xml = merge_list(&get(&self.out, &own).ok_or(Lost("a list that is not text"))?, &was, &now, key, before)?;
        let xml = declare(&xml, &now)?;
        self.out.insert(own, xml.into_bytes());
        Ok(())
    }
}

/// Without comments the file has no parts for them.
fn drop_comments(out: &mut Parts) -> Done<()> {
    const MAIN: &str = "word/document.xml";
    for r in rels(out, MAIN).into_iter().filter(|r| matches!(kind(&r.1), "comments" | "commentsExtended" | "commentsIds" | "commentsExtensible")) {
        let name = target(MAIN, &r.2);
        out.remove(&name);
        out.remove(&rels_of(&name));
        for (list, attribute, value) in [(rels_of(MAIN), "Id", r.0.clone()), ("[Content_Types].xml".to_string(), "PartName", format!("/{name}"))] {
            let Some(src) = out.get(&list).and_then(|b| String::from_utf8(b.clone()).ok()) else { continue };
            let x = Xml::parse(&src).ok_or(Lost("not well-formed"))?;
            let mut e = Edits::default();
            for i in (0..x.els.len()).filter(|i| x.attr(*i, attribute).as_deref() == Some(&value)) {
                e.put(x.range(i).0, x.range(i).1, "");
            }
            let s = e.apply(&src).ok_or(Lost("overlapping changes"))?;
            out.insert(list, s.into_bytes());
        }
    }
    Ok(())
}
