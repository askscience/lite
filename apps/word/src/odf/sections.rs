//! Pages of different kinds in one document: an .odt hangs them on the first paragraph of
//! each, by the name of a master page. After a save this goes over the file and puts right
//! what is not as the document has it: sections that are new, gone, or no longer alike.

use lite_office::xml::{escape, set_attr, Xml, NONE};
use wordcraft_doc::section::{SectionProps, SectionStart};
use wordcraft_doc::{Block, Document};

use super::props::cm;
use super::read::{Parts, Read, CONTENT, STYLES};
use super::save::Save;
use crate::splice::Lost;

/// The sections with the headers they show: one without its own has the one before's.
pub fn each(d: &Document) -> Vec<SectionProps> {
    let mut out: Vec<SectionProps> = Vec::new();
    for (_, s) in d.sections() {
        let mut s = s.clone();
        if let Some(b) = out.last() {
            for (own, was) in [(&mut s.headers, b.headers), (&mut s.footers, b.footers)] {
                own.default = own.default.or(was.default);
                own.first = own.first.or(was.first);
                own.even = own.even.or(was.even);
            }
        }
        out.push(s);
    }
    out
}

/// What makes a section's page, as text to compare.
fn heads(d: &Document, s: &SectionProps) -> [String; 6] {
    let even = d.settings.even_odd_headers;
    let text = |id: Option<u32>, on: bool| {
        let mut t = String::new();
        if let Some(p) = id.filter(|_| on).and_then(|i| d.parts.get(&i)) {
            crate::splice::align::each(&p.blocks, &mut |p| t.push_str(p.text.trim()));
        }
        t
    };
    let (h, f, t) = (&s.headers, &s.footers, s.title_page);
    [text(h.default, true), text(h.even, even), text(h.first, t), text(f.default, true), text(f.even, even), text(f.first, t)]
}

/// Whether two sections' pages look the same.
fn alike(a: (&Document, &SectionProps), b: (&Document, &SectionProps)) -> bool {
    let (s, t) = (a.1, b.1);
    let near = |x: f32, y: f32, by: f32| (x - y).abs() <= by;
    let (h, k) = (heads(a.0, s), heads(b.0, t));
    // A header takes its room from the margin.
    let by = if h.iter().all(String::is_empty) { 1.5 } else { 40.0 };
    near(s.page_w, t.page_w, 1.5) && near(s.page_h, t.page_h, 1.5) && near(s.margin_left, t.margin_left, 1.5) && near(s.margin_right, t.margin_right, 1.5) && near(s.margin_top, t.margin_top, by) && near(s.margin_bottom, t.margin_bottom, by) && h == k
}

/// First block of every section, and whether it starts a page.
pub fn starts(d: &Document) -> Vec<(usize, bool)> {
    let all = d.sections();
    let mut at = 0;
    all.iter()
        .enumerate()
        .map(|(k, (end, s))| {
            let new = k == 0 || s.start != SectionStart::Continuous || (all[k - 1].1.page_w, all[k - 1].1.page_h) != (s.page_w, s.page_h);
            let from = std::mem::replace(&mut at, end + 1);
            (from, new)
        })
        .collect()
}

/// `parts`, read back as `back`, with the sections of `now`; `None` when they are right.
pub fn settle(parts: &Parts, back: &Read, now: &Document) -> Result<Option<Parts>, Lost> {
    if back.doc.body.len() != now.body.len() {
        return Ok(None);
    }
    let (want, got) = (each(now), each(&back.doc));
    let (from, was) = (starts(now), starts(&back.doc));
    let ends: Vec<usize> = now.sections().iter().map(|s| s.0).collect();
    // The section of the file a block is in.
    let of = |i: usize| was.iter().rposition(|s| s.0 <= i).unwrap_or(0);
    let columns = |s: &SectionProps| s.columns.count.max(1);
    let right = want.len() == got.len() && from == was && want.iter().zip(&got).zip(&from).all(|((w, g), f)| (!f.1 || alike((now, w), (&back.doc, g))) && columns(w) == columns(g));
    if right || want.len() == 1 && got.len() == 1 && alike((now, &want[0]), (&back.doc, &got[0])) {
        return Ok(None);
    }
    let text = |n: &str| parts.get(n).and_then(|b| std::str::from_utf8(b).ok()).ok_or(Lost("a part is missing"));
    let (c, s) = (text(CONTENT)?, text(STYLES)?);
    let (cx, sx) = (Xml::parse(c).ok_or(Lost("not well-formed"))?, Xml::parse(s).ok_or(Lost("not well-formed"))?);
    let mut w = Save::over(now, &cx, &sx);
    let place = |i: usize| -> Option<usize> {
        let mut el = None;
        let mut block = vec![back.doc.body.get(i)?.clone()];
        while let Some(b) = block.pop() {
            match b.as_ref() {
                Block::Para(p) => {
                    el = back.places.get(&p.rev).filter(|p| p.part == CONTENT).map(|p| p.el);
                    break;
                }
                Block::Table(t) => block.extend(t.rows.first()?.cells.first()?.blocks.first().cloned()),
            }
        }
        let table = matches!(back.doc.body[i].as_ref(), Block::Table(_));
        el.and_then(|mut e| {
            // The outermost table around it.
            while let Some(t) = cx.above(e, "table:table").filter(|_| table) {
                e = t;
            }
            Some(e)
        })
    };
    let mut made: Vec<(usize, String)> = Vec::new();
    let mut on: Vec<(usize, String)> = Vec::new();
    for (k, s) in want.iter().enumerate().filter(|(k, _)| from[*k].1 && from[*k].0 < now.body.len()) {
        let known = (0..got.len()).find(|j| alike((now, s), (&back.doc, &got[*j]))).map(|j| back.masters[j].clone());
        let known = known.or_else(|| made.iter().find(|m| alike((now, s), (now, &want[m.0]))).map(|m| m.1.clone()));
        let name = match known {
            Some(n) => n,
            None => {
                let n = page(&mut w, now, s)?;
                made.push((k, n.clone()));
                n
            }
        };
        on.push((from[k].0, name));
    }
    for (j, (i, new)) in was.iter().enumerate().filter(|(_, s)| s.1) {
        if *new && *i < now.body.len() && !on.iter().any(|o| o.0 == *i) && j > 0 {
            on.push((*i, String::new()));
        }
    }
    for (i, name) in on {
        let j = of(i);
        let there = was[j] == (i, true);
        if there && back.masters[j] == name {
            continue;
        }
        let e = place(i).ok_or(Lost("a section without a place"))?;
        let (family, key) = if cx.name(e) == "table:table" { ("table", "table:style-name") } else { ("paragraph", "text:style-name") };
        let old = cx.attr(e, key).map(|v| v.into_owned());
        let auto = old.as_deref().and_then(|n| w.content.auto(family, n));
        let (mut head, mut body) = (String::new(), String::new());
        match auto {
            Some(a) => {
                for (k, v, _) in lite_office::xml::attrs(cx.tag(a)) {
                    if !matches!(k, "style:name" | "style:family" | "style:master-page-name") {
                        head.push_str(&format!(" {k}=\"{v}\""));
                    }
                }
                body = cx.text(cx.inner(a)).to_string();
            }
            None => {
                if let Some(n) = &old {
                    head = format!(" style:parent-style-name=\"{}\"", escape(n));
                }
            }
        }
        head.push_str(&format!(" style:master-page-name=\"{}\"", escape(&name)));
        let style = w.content.gen.style(family, &head, &body);
        let (f, t) = cx.els[e].open;
        w.content.edits.put(f, t, set_attr(cx.tag(e), key, Some(&style)));
    }
    // Columns within a page.
    for (k, s) in want.iter().enumerate().filter(|(k, s)| columns(s) > 1 && !from[*k].1 && from[*k].0 < now.body.len()) {
        if columns(&got[of(from[k].0)]) == columns(s) {
            continue;
        }
        let top = |i: usize| {
            let mut e = place(i)?;
            while cx.els[e].parent != NONE && cx.name(cx.els[e].parent) != "office:text" {
                e = cx.els[e].parent;
            }
            Some(e)
        };
        let (Some(a), Some(z)) = (top(from[k].0), top(ends[k])) else { return Err(Lost("a section without a place")) };
        let look = format!("<style:section-properties text:dont-balance-text-columns=\"false\">{}</style:section-properties>", cols(s));
        let style = w.content.gen.style("section", "", &look);
        w.content.edits.insert(cx.range(a).0, format!("<text:section text:style-name=\"{style}\" text:name=\"{style}\">"));
        w.content.edits.insert(cx.range(z).1, "</text:section>");
    }
    w.finish(parts)
}

fn cols(s: &SectionProps) -> String {
    let c = &s.columns;
    if c.count < 2 {
        return String::new();
    }
    format!("<style:columns fo:column-count=\"{}\" fo:column-gap=\"{}\">{}</style:columns>", c.count, cm(c.space), if c.separator { "<style:column-sep style:width=\"0.002cm\" style:color=\"#000000\" style:height=\"100%\" style:style=\"solid\"/>" } else { "" })
}

/// A master page for `s`, with its headers; its name.
fn page(w: &mut Save, now: &Document, s: &SectionProps) -> Result<String, Lost> {
    let x = w.styles.x;
    let mut n = 1;
    while x.src.contains(&format!("\"LitePage{n}\"")) || w.styles.edits.contains(&format!("\"LitePage{n}\"")) {
        n += 1;
    }
    let name = format!("LitePage{n}");
    let even = now.settings.even_odd_headers;
    let mut head = String::new();
    let mut room = [false; 2];
    for (side, set, tag) in [(0, &s.headers, "style:header"), (1, &s.footers, "style:footer")] {
        for (id, more, on) in [(set.default, "", true), (set.even, "-left", even), (set.first, "-first", s.title_page)] {
            let Some(p) = id.filter(|_| on).and_then(|i| now.parts.get(&i)) else {
                if more == "-first" && on && set.default.is_some() {
                    head.push_str(&format!("<{tag}-first><text:p/></{tag}-first>"));
                }
                continue;
            };
            room[side] = true;
            let body = w.styles.gen.blocks(&p.blocks);
            // The first one stands on the plain one.
            if more != "" && set.default.is_none() && !head.contains(&format!("<{tag}>")) {
                head.push_str(&format!("<{tag}><text:p/></{tag}>"));
            }
            head.push_str(&format!("<{tag}{more}>{body}</{tag}{more}>"));
        }
    }
    let (top, end) = (if room[0] { s.header.min(s.margin_top) } else { s.margin_top }, if room[1] { s.footer.min(s.margin_bottom) } else { s.margin_bottom });
    let style = |on: bool, all: f32, edge: f32, tag: &str, gap: &str| {
        if !on {
            return format!("<style:{tag}-style/>");
        }
        let h = (all - edge).max(14.0);
        format!("<style:{tag}-style><style:header-footer-properties fo:min-height=\"{}\" fo:margin-left=\"0cm\" fo:margin-right=\"0cm\" {gap}=\"0cm\"/></style:{tag}-style>", cm(h))
    };
    let layout = format!(
        "<style:page-layout style:name=\"{name}L\"><style:page-layout-properties fo:page-width=\"{}\" fo:page-height=\"{}\" style:num-format=\"1\" style:print-orientation=\"{}\" fo:margin-top=\"{}\" fo:margin-bottom=\"{}\" fo:margin-left=\"{}\" fo:margin-right=\"{}\">{}</style:page-layout-properties>{}{}</style:page-layout>",
        cm(s.page_w), cm(s.page_h), if s.page_w > s.page_h { "landscape" } else { "portrait" }, cm(top), cm(end), cm(s.margin_left), cm(s.margin_right), cols(s),
        style(room[0], s.margin_top, top, "header", "fo:margin-bottom"),
        style(room[1], s.margin_bottom, end, "footer", "fo:margin-top"),
    );
    let master = format!("<style:master-page style:name=\"{name}\" style:page-layout-name=\"{name}L\">{head}</style:master-page>");
    w.styles.gen.raw(layout);
    let list = x.named("office:master-styles").next().filter(|e| !x.is_empty(*e)).ok_or(Lost("no place for a page"))?;
    w.styles.edits.insert(x.els[list].close.0, master);
    Ok(name)
}
