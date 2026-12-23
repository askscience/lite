//! Lists after a save. In an .odt a list is an element around its items, and whether it
//! goes on with another one is said by attributes; in the document every paragraph names
//! its list. This goes over the written file as it reads back and puts right what is not
//! as the document has it: which paragraphs are in one list, which in none although their
//! style is, and the numbers they show.

use std::collections::HashMap;

use lite_office::xml::{attrs, escape, set_attr, Xml};
use wordcraft_doc::numbering::{Counters, Num};
use wordcraft_doc::para::{InlineObject, Paragraph};
use wordcraft_doc::props::NumRef;
use wordcraft_doc::section::NumFormat;
use wordcraft_doc::{Block, Blocks, Document};

use super::read::{of_style, Parts, Read, CONTENT, OUTLINE, STYLES};
use super::save::{lists, Save};
use crate::splice::{patch::patch, Lost};

/// The list a paragraph shows a number or a bullet of.
pub fn shown(d: &Document, p: &Paragraph) -> Option<NumRef> {
    p.props.numbering.or_else(|| of_style(d, &p.props)).filter(|n| n.num != 0 && d.numbering.shows_label(n.num, n.level))
}

/// The same paragraphs in both documents, notes and boxes after the paragraph that has them.
/// The `bool` says that a paragraph is the text's own, not one of a note or a box.
type Pairs<'a> = Vec<(&'a Paragraph, &'a Paragraph, bool)>;

fn pairs<'a>(a: (&'a Document, &'a Blocks), b: (&'a Document, &'a Blocks), text: bool, deep: usize, out: &mut Pairs<'a>) -> bool {
    if a.1.len() != b.1.len() || deep > 12 {
        return false;
    }
    a.1.iter().zip(b.1).all(|(x, y)| match (x.as_ref(), y.as_ref()) {
        (Block::Para(p), Block::Para(q)) => {
            out.push((p, q, text));
            for (o, n) in p.objects.iter().zip(&q.objects) {
                let ids = match (o, n) {
                    (InlineObject::NoteRef { id: a, .. }, InlineObject::NoteRef { id: b, .. }) => (*a, *b),
                    (InlineObject::Shape { story: Some(a), .. }, InlineObject::Shape { story: Some(b), .. }) => (*a, *b),
                    _ => continue,
                };
                if let (Some(s), Some(t)) = (a.0.parts.get(&ids.0), b.0.parts.get(&ids.1)) {
                    let n = out.len();
                    if !pairs((a.0, &s.blocks), (b.0, &t.blocks), false, deep + 1, out) {
                        out.truncate(n);
                    }
                }
            }
            true
        }
        (Block::Table(p), Block::Table(q)) => {
            p.rows.len() == q.rows.len() && p.rows.iter().zip(&q.rows).all(|(r, s)| r.cells.len() == s.cells.len() && r.cells.iter().zip(&s.cells).all(|(c, d)| pairs((a.0, &c.blocks), (b.0, &d.blocks), text, deep + 1, out)))
        }
        _ => false,
    })
}

/// `parts`, read back as `back`, with the lists of `now`; `None` when they are right.
pub fn settle(parts: &Parts, back: &Read, now: &Document) -> Result<Option<Parts>, Lost> {
    let text = |n: &str| parts.get(n).and_then(|b| std::str::from_utf8(b).ok()).ok_or(Lost("a part is missing"));
    let (c, s) = (text(CONTENT)?, text(STYLES)?);
    let mut all = Pairs::new();
    if !pairs((now, &now.body), (&back.doc, &back.doc.body), true, 0, &mut all) {
        return Ok(None);
    }
    let (cx, sx) = (Xml::parse(c).ok_or(Lost("not well-formed"))?, Xml::parse(s).ok_or(Lost("not well-formed"))?);
    let mut w = Save::over(now, &cx, &sx);
    levels(&mut w, back, now, &all);
    let x = &cx;
    // The tags that change, by their element, and lists put around paragraphs.
    let mut tags: HashMap<usize, String> = HashMap::new();
    let put = |tags: &mut HashMap<usize, String>, e: usize, k: &str, v: Option<&str>| {
        let t = tags.entry(e).or_insert_with(|| x.tag(e).to_string());
        *t = set_attr(t, k, v);
    };
    // Lists of the document: the last element each is in. Of the file: which one each is.
    // And by the name of its style, the last list there was.
    let mut last: HashMap<u32, usize> = HashMap::new();
    let mut same: HashMap<u32, u32> = HashMap::new();
    let mut latest: HashMap<String, u32> = HashMap::new();
    let mut done: HashMap<usize, u32> = HashMap::new();
    let mut free = 1 + x.src.matches("\"lite-list").count();
    let mut wrong = false;
    for (p, q, _) in &all {
        let Some(pl) = back.places.get(&q.rev).filter(|p| p.part == CONTENT) else { continue };
        let (want, got) = (shown(now, p), shown(&back.doc, q));
        let head = x.name(pl.el) == "text:h";
        match (want, got) {
            (None, None) => {}
            (None, Some(g)) => {
                if !lists(x, pl.el).is_empty() || !matches!(x.name(pl.el), "text:p" | "text:h") {
                    continue;
                }
                wrong = true;
                if head && back.doc.numbering.abstract_of(g.num).is_some_and(|a| a.name.as_deref() == Some(OUTLINE)) {
                    put(&mut tags, pl.el, "text:is-list-header", Some("true"));
                    continue;
                }
                let s = listed(&mut w, pl.el, Some(""));
                put(&mut tags, pl.el, "text:style-name", Some(&s));
            }
            (Some(n), None) => {
                if head && x.attr(pl.el, "text:is-list-header").is_some() {
                    wrong = true;
                    put(&mut tags, pl.el, "text:is-list-header", None);
                } else if lists(x, pl.el).is_empty() && matches!(x.name(pl.el), "text:p" | "text:h") {
                    // Its style has the number here, and not in the file.
                    let around = w.content.gen.listed(n, "\u{1}", last.contains_key(&n.num));
                    if let Some((open, close)) = around.split_once('\u{1}') {
                        wrong = true;
                        let r = x.range(pl.el);
                        w.content.edits.insert(r.0, open);
                        w.content.edits.insert(r.1, close);
                        last.insert(n.num, usize::MAX);
                    }
                }
            }
            (Some(n), Some(g)) => {
                // The list that gives the number: one inside another without a style of its
                // own has the outer one's.
                let mut l = lists(x, pl.el).into_iter().filter(|e| x.name(*e) == "text:list").collect::<Vec<_>>();
                while l.len() > 1 && (x.attr(l[l.len() - 1], "text:style-name").is_none() || x.attr(l[l.len() - 1], "text:style-name") == x.attr(l[l.len() - 2], "text:style-name")) {
                    l.pop();
                }
                let Some(l) = l.last().copied() else {
                    // The number of its style: the same one?
                    let name = |d: &Document, n: u32| d.numbering.abstract_of(n).and_then(|a| a.name.clone());
                    let (a, b) = (name(now, n.num), name(&back.doc, g.num));
                    if a != b && a.is_some() && p.props.numbering.is_none() && matches!(x.name(pl.el), "text:p" | "text:h") && x.attr(pl.el, "text:style-name").is_some_and(|s| w.content.auto("paragraph", &s).is_some_and(|e| x.attr(e, "style:list-style-name").is_some())) {
                        wrong = true;
                        let s = listed(&mut w, pl.el, None);
                        put(&mut tags, pl.el, "text:style-name", Some(&s));
                    }
                    same.entry(g.num).or_insert(n.num);
                    continue;
                };
                let style = x.attr(l, "text:style-name").map(|v| v.into_owned()).unwrap_or_default();
                let known = same.get(&g.num).copied();
                let starts = x.above(pl.el, "text:list-item").is_some_and(|i| x.attr(i, "text:start-value").is_some());
                if known != Some(n.num) && !starts && !done.contains_key(&l) {
                    match last.get(&n.num) {
                        // It goes on with one before it.
                        Some(e) => {
                            wrong = true;
                            if *e == usize::MAX || latest.get(&style) == Some(&n.num) {
                                put(&mut tags, l, "text:continue-list", None);
                                put(&mut tags, l, "text:continue-numbering", Some("true"));
                            } else {
                                let id = match x.attr(*e, "xml:id") {
                                    Some(i) => i.into_owned(),
                                    None => tags.get(e).and_then(|t| attrs(t).find(|a| a.0 == "xml:id").map(|a| a.1.to_string())).unwrap_or_else(|| {
                                        let id = format!("lite-list{free}");
                                        free += 1;
                                        put(&mut tags, *e, "xml:id", Some(&id));
                                        id
                                    }),
                                };
                                put(&mut tags, l, "text:continue-numbering", None);
                                put(&mut tags, l, "text:continue-list", Some(&id));
                            }
                        }
                        // It is one of its own.
                        None if known.is_some() => {
                            wrong = true;
                            put(&mut tags, l, "text:continue-list", None);
                            put(&mut tags, l, "text:continue-numbering", None);
                        }
                        None => {}
                    }
                }
                if known.is_none() {
                    same.insert(g.num, n.num);
                }
                done.entry(l).or_insert(n.num);
                last.insert(n.num, l);
                latest.insert(style, n.num);
            }
        }
    }
    // The numbers, once the lists are the same.
    if !wrong {
        let mut numbers = back.doc.numbering.clone();
        let (mut a, mut b) = (Counters::default(), Counters::default());
        for (p, q, _) in all.iter().filter(|p| p.2) {
            let (Some(n), Some(g)) = (shown(now, p), shown(&back.doc, q)) else { continue };
            let level = usize::from(n.level.min(8));
            a.next_label(&now.numbering, n.num, n.level);
            b.next_label(&numbers, g.num, g.level);
            let (Some(v), Some(u)) = (a.values(&now.numbering, n.num), b.values(&numbers, g.num)) else { continue };
            let bullet = now.numbering.level(n.num, n.level).is_some_and(|l| l.format == NumFormat::Bullet);
            if n.level != g.level || bullet || v[level] == u[level] {
                continue;
            }
            let Some(pl) = back.places.get(&q.rev).filter(|p| p.part == CONTENT) else { continue };
            let value = v[level].to_string();
            match x.above(pl.el, "text:list-item").filter(|i| x.els[pl.el].parent == *i) {
                Some(i) => put(&mut tags, i, "text:start-value", Some(&value)),
                None if x.name(pl.el) == "text:h" => {
                    put(&mut tags, pl.el, "text:restart-numbering", Some("true"));
                    put(&mut tags, pl.el, "text:start-value", Some(&value));
                }
                None => continue,
            }
            // Those after it count from there.
            let (Some(id), Some(from)) = (numbers.nums.iter().map(|m| m.id).max(), numbers.num(g.num)) else { continue };
            let one = Num { id: id + 1, abstract_id: from.abstract_id, start_overrides: vec![(g.level, v[level])], ..Default::default() };
            numbers.nums.push(one);
            b.next_label(&numbers, id + 1, g.level);
        }
    }
    for (e, t) in tags {
        let (from, to) = x.els[e].open;
        if t != x.tag(e) {
            w.content.edits.put(from, to, t);
        }
    }
    w.finish(parts)
}

/// A paragraph style like the one of `p`, with another list style: `Some("")` none at all,
/// `None` what the style it is based on has.
fn listed(w: &mut Save, p: usize, list: Option<&str>) -> String {
    let x = w.content.x;
    let old = x.attr(p, "text:style-name").map(|v| v.into_owned());
    let (mut more, mut body) = (String::new(), String::new());
    match old.as_deref().and_then(|n| w.content.auto("paragraph", n)) {
        Some(a) => {
            more = attrs(x.tag(a)).filter(|a| !matches!(a.0, "style:name" | "style:family" | "style:list-style-name")).map(|(k, v, _)| format!(" {k}=\"{v}\"")).collect();
            body = x.text(x.inner(a)).to_string();
        }
        None => {
            if let Some(n) = &old {
                more = format!(" style:parent-style-name=\"{}\"", escape(n));
            }
        }
    }
    let list = list.map(|l| format!(" style:list-style-name=\"{}\"", escape(l))).unwrap_or_default();
    w.content.gen.style("paragraph", &format!("{more}{list}"), &body)
}

/// List styles whose look was changed in the document.
fn levels(w: &mut Save, back: &Read, now: &Document, all: &Pairs) {
    let mut seen: Vec<String> = Vec::new();
    for (p, q, _) in all {
        let (Some(n), Some(g)) = (shown(now, p), shown(&back.doc, q)) else { continue };
        let (Some(a), Some(b)) = (now.numbering.abstract_of(n.num), back.doc.numbering.abstract_of(g.num)) else { continue };
        let Some(name) = b.name.clone().filter(|k| k != OUTLINE && a.name.as_ref() == Some(k) && !seen.contains(k)) else { continue };
        seen.push(name.clone());
        for part in [&mut w.content, &mut w.styles] {
            let x = part.x;
            let Some(s) = x.named("text:list-style").find(|e| x.attr(*e, "style:name").as_deref() == Some(name.as_str())) else { continue };
            for k in 0..9u8 {
                let (Some(is), Some(was)) = (now.numbering.level(n.num, k), back.doc.numbering.level(g.num, k)) else { continue };
                let (is, was) = (super::write::level(is, k + 1), super::write::level(was, k + 1));
                let at = (k + 1).to_string();
                let Some(own) = x.children(s).find(|c| x.attr(*c, "text:level").as_deref() == Some(at.as_str())).filter(|_| is != was) else { continue };
                let kind = |t: &str| t.split_whitespace().next().unwrap_or("").to_string();
                let r = x.range(own);
                part.edits.put(r.0, r.1, if kind(&is) == format!("<{}", x.name(own)) { patch(x.whole(own), &was, &is) } else { is });
            }
            break;
        }
    }
}
