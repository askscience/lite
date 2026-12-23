//! Where each paragraph of an opened document sits in the file it came from.
//!
//! The reader is not asked how it maps XML to text: a copy of the file gets marker
//! characters (one that names the paragraph, one at every edge between inline
//! elements), the same reader reads it, and where the markers come out in the text
//! says which bytes made which letters. A paragraph whose text differs from the one
//! opened, or whose markers got lost, has no edges: it can only be kept or replaced
//! whole.

use std::collections::BTreeMap;

use lite_office::xml::{Edits, Xml, NONE};
use wordcraft_doc::para::{InlineObject, Paragraph, OBJ};
use wordcraft_doc::{Block, Blocks, Document};

/// Marks an edge between inline elements.
pub const EDGE: char = '\u{10FFFC}';
const PARA: u32 = 0xF0000;
/// Private planes 15 and 16, less the last characters.
const PARAS: usize = 0x1FFF0;

/// The character that names paragraph `i`.
pub fn para_mark(i: usize) -> Option<char> {
    if i >= PARAS {
        return None;
    }
    // Each plane ends with two code points that are no characters.
    char::from_u32(PARA + i as u32 + if i >= 0xFFFE { 2 } else { 0 })
}

pub fn mark_of(c: char) -> Option<usize> {
    let n = (c as u32).checked_sub(PARA)?;
    if c == EDGE {
        return None;
    }
    let i = if n >= 0x10000 { n - 2 } else { n } as usize;
    (i < PARAS).then_some(i)
}

/// A paragraph in the file.
#[derive(Clone, Debug)]
pub struct Site {
    pub part: String,
    pub el: usize,
    /// Byte positions in the part between inline elements, first to last.
    pub edges: Vec<usize>,
}

/// A paragraph of the model and its place: `offs[i]` is the text offset at `edges[i]`.
#[derive(Clone, Debug)]
pub struct Anchor {
    pub site: usize,
    /// More paragraphs of the file read as part of this one (a drop cap's letter).
    pub more: Vec<usize>,
    /// Empty when the edges could not be placed.
    pub offs: Vec<usize>,
}

/// Everything known about where the opened document came from.
pub struct Map {
    pub sites: Vec<Site>,
    /// One for each paragraph of the model, in [`each`]'s order.
    pub anchors: Vec<Option<Anchor>>,
}

/// The stories of a document in a fixed order: the body, then the parts.
pub fn stories(d: &Document) -> impl Iterator<Item = &Blocks> {
    std::iter::once(&d.body).chain(d.parts.values().map(|p| &p.blocks))
}

pub fn each<'a>(blocks: &'a Blocks, f: &mut dyn FnMut(&'a Paragraph)) {
    for b in blocks {
        match b.as_ref() {
            Block::Para(p) => f(p),
            Block::Table(t) => t.rows.iter().flat_map(|r| &r.cells).for_each(|c| each(&c.blocks, f)),
        }
    }
}

pub fn count(blocks: &Blocks) -> usize {
    let mut n = 0;
    each(blocks, &mut |_| n += 1);
    n
}

/// Whether the text already holds one of the marker characters.
pub fn holds_marks(xml: &str) -> bool {
    xml.chars().any(|c| c as u32 >= PARA) || xml.contains("&#x10FFF") || xml.contains("&#xF")
}

/// Puts the markers of `sites` into the parts. `mark(xml, el, text)` is the XML that shows
/// `text` at a place inline in paragraph `el`.
pub fn mark(parts: &mut BTreeMap<String, Vec<u8>>, sites: &[Site], wrap: impl Fn(&str) -> String) -> Option<()> {
    let mut names: Vec<&str> = sites.iter().map(|s| s.part.as_str()).collect();
    names.dedup();
    for name in names {
        let src = String::from_utf8(parts.get(name)?.clone()).ok()?;
        let x = Xml::parse(&src)?;
        let mut e = Edits::default();
        for (i, s) in sites.iter().enumerate().filter(|(_, s)| s.part == name) {
            let first = format!("{}{EDGE}", para_mark(i)?);
            if x.is_empty(s.el) {
                let tag = x.tag(s.el);
                let (a, b) = x.els[s.el].open;
                e.put(a, b, format!("{}>{}</{}>", tag.trim_end_matches('>').trim_end_matches('/').trim_end(), wrap(&first), x.name(s.el)));
                continue;
            }
            for (k, at) in s.edges.iter().enumerate() {
                e.insert(*at, wrap(if k == 0 { &first } else { "\u{10FFFC}" }));
            }
        }
        let out = e.apply(&src)?;
        parts.insert(name.to_string(), out.into_bytes());
    }
    Some(())
}

/// Compares the document as opened with the marked copy read the same way.
pub fn map(sites: Vec<Site>, opened: &Document, marked: &Document) -> Map {
    let mut anchors = Vec::new();
    let mut taken = vec![false; sites.len()];
    // The marked stories by the paragraph names they hold: a part number may differ.
    let a: Vec<&Blocks> = stories(opened).collect();
    let b: Vec<&Blocks> = stories(marked).collect();
    for (k, story) in a.iter().enumerate() {
        let mut want: Vec<&Paragraph> = Vec::new();
        each(story, &mut |p| want.push(p));
        let mut have: Vec<&Paragraph> = Vec::new();
        if let Some(m) = b.get(k) {
            each(m, &mut |p| have.push(p));
        }
        let same = want.len() == have.len();
        for (i, p) in want.iter().enumerate() {
            let found = have.get(i).filter(|_| same).and_then(|m| anchor(p, m, &sites));
            let found = found.filter(|f| !std::mem::replace(&mut taken[f.site], true));
            anchors.push(found);
        }
    }
    Map { sites, anchors }
}

fn anchor(p: &Paragraph, m: &Paragraph, sites: &[Site]) -> Option<Anchor> {
    let mut names = m.text.chars().filter_map(mark_of).filter(|s| *s < sites.len());
    let site = names.next()?;
    let more: Vec<usize> = names.collect();
    let mut offs = Vec::new();
    let mut n = 0;
    for c in m.text.chars() {
        if c == EDGE {
            offs.push(n);
        } else if mark_of(c).is_none() {
            n += c.len_utf8();
        }
    }
    // What stands beside the paragraph (bookmarks, a control's ends) may be read into it in
    // one and not in the other: the text between the edges is what has to be the same.
    let plain: String = m.text.chars().filter(|c| *c != EDGE && mark_of(*c).is_none()).collect();
    let mut shifted = false;
    if let (true, Some(&lo), Some(&hi)) = (more.is_empty() && plain != p.text, offs.first(), offs.last()) {
        let own = |t: &str, o: &[InlineObject], a: usize, b: usize| {
            let k = t[..a].matches(OBJ).count();
            o.iter().skip(k).take(t[a..b].matches(OBJ).count()).map(std::mem::discriminant).collect::<Vec<_>>()
        };
        let moved = |by: isize| {
            let (a, b) = (lo.checked_add_signed(by)?, hi.checked_add_signed(by)?);
            (p.text.get(a..b)? == &plain[lo..hi] && own(&p.text, &p.objects, a, b) == own(&plain, &m.objects, lo, hi)).then_some(by)
        };
        if let Some(by) = moved(p.text.len() as isize - n as isize).or_else(|| moved(0)) {
            offs.iter_mut().for_each(|o| *o = o.saturating_add_signed(by));
            (n, shifted) = (p.text.len(), true);
        }
    }
    let same = more.is_empty() && n == p.text.len() && (plain == p.text || shifted);
    if !same || offs.len() != sites[site].edges.len() || !loose(&p.text, &offs) {
        if std::env::var_os("LITE_SPLICE_TRACE").is_some() {
            eprintln!("splice: no edges, {} of {}, {n} of {}, more {more:?}\n  {:?}\n  {:?}", offs.len(), sites[site].edges.len(), p.text.len(), p.text.chars().take(80).collect::<String>(), m.text.chars().take(120).collect::<String>());
        }
        offs.clear();
    }
    Some(Anchor { site, more, offs })
}

/// Whether all text lies between the edges. What is read into the paragraph from beside
/// it (bookmarks, the ends of a content control) are objects.
fn loose(text: &str, offs: &[usize]) -> bool {
    let only = |s: &str| s.chars().all(|c| c == wordcraft_doc::para::OBJ);
    matches!((offs.first(), offs.last()), (Some(a), Some(b)) if only(&text[..*a]) && only(&text[*b..]))
}

/// The first element named one of `names` at or above `e`.
pub fn up(x: &Xml, e: usize, names: &[&str]) -> Option<usize> {
    let mut e = e;
    while e != NONE {
        if names.contains(&x.name(e)) {
            return Some(e);
        }
        e = x.els[e].parent;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_are_characters() {
        for i in [0, 1, 0xFFFD, 0xFFFE, 0xFFFF, PARAS - 1] {
            let c = para_mark(i).unwrap();
            assert_eq!(mark_of(c), Some(i));
            assert!(c != EDGE && (c as u32) & 0xFFFE != 0xFFFE, "{i}");
        }
        assert_eq!((para_mark(PARAS), mark_of(EDGE), mark_of('a')), (None, None, None));
    }
}
