//! Changes written into an .xlsx.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::rc::Rc;

use lite_calc_core::engine::{self, Value};
use lite_calc_core::numfmt::NumFormat;
use lite_calc_core::workbook::{unseen_rows, CellFormat, Chart, Filter, Freeze, Sheet, Workbook, FONT as FONT_OWN, MAX_SHEETS};
use lite_calc_core::xlsx as xl;
use lite_office::xml::{escape, escape_attr, set_attr, unescape, Edits, Xml};

use lite_impress::floats::{ForXlsx, Made};

use super::{address, changes, charts, name, source, Cell, Changes, Parts, Why};

const BOOK: &str = "xl/workbook.xml";
const STYLES: &str = "xl/styles.xml";
const TYPES: &str = "[Content_Types].xml";
const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const MIME: &str = "application/vnd.openxmlformats-officedocument";
/// The children of a worksheet, in the order the format wants.
const SHEET: &[&str] = &[
    "sheetPr", "dimension", "sheetViews", "sheetFormatPr", "cols", "sheetData", "sheetCalcPr", "sheetProtection", "protectedRanges", "scenarios", "autoFilter", "sortState", "dataConsolidate", "customSheetViews", "mergeCells", "phoneticPr",
    "conditionalFormatting", "dataValidations", "hyperlinks", "printOptions", "pageMargins", "pageSetup", "headerFooter", "rowBreaks", "colBreaks", "customProperties", "cellWatches", "ignoredErrors", "smartTags", "drawing", "legacyDrawing",
    "legacyDrawingHF", "drawingHF", "picture", "oleObjects", "controls", "webPublishItems", "tableParts", "extLst",
];
const FONT: &[&str] = &["b", "i", "strike", "condense", "extend", "outline", "shadow", "u", "vertAlign", "sz", "color", "name", "family", "charset", "scheme"];
const BORDER: &[&str] = &["start", "end", "left", "right", "top", "bottom", "diagonal", "vertical", "horizontal"];
const BOOK_ORDER: &[&str] = &["fileVersion", "fileSharing", "workbookPr", "workbookProtection", "bookViews", "sheets", "functionGroups", "externalReferences", "definedNames", "calcPr", "oleSize", "customWorkbookViews", "pivotCaches"];

type Done<T> = Result<T, Why>;

fn text(p: &Parts, n: &str) -> Done<String> {
    p.get(n).and_then(|b| String::from_utf8(b.clone()).ok()).ok_or(Why("a part is missing"))
}

fn xml(s: &str) -> Done<Xml<'_>> {
    Xml::parse(s).ok_or(Why("not well-formed"))
}

fn kid(x: &Xml, e: usize, local: &str) -> Option<usize> {
    x.children(e).find(|c| x.local(*c) == local)
}

fn num(x: &Xml, e: usize, k: &str) -> Option<u32> {
    x.attr(e, k).and_then(|v| v.parse().ok())
}

/// `x:` of the names of a part, when it has one.
fn prefix(x: &Xml) -> String {
    x.name(0).rsplit_once(':').map_or(String::new(), |p| format!("{}:", p.0))
}

/// The element `src` (its root, `root`) with child `local` replaced by `new`, or without
/// it; a new one goes where `order` wants it.
fn with_child(src: &str, local: &str, new: Option<&str>, order: &[&str]) -> Done<String> {
    let x = xml(src)?;
    let mut e = Edits::default();
    let rank = |n: &str| order.iter().position(|o| *o == n);
    match (kid(&x, 0, local), new) {
        (Some(c), new) => {
            let r = x.range(c);
            e.put(r.0, r.1, new.unwrap_or(""));
        }
        (None, None) => return Ok(src.to_string()),
        (None, Some(new)) if x.is_empty(0) => {
            let tag = x.tag(0).trim_end_matches("/>").trim_end();
            let r = x.range(0);
            e.put(r.0, r.1, format!("{tag}>{new}</{}>", x.name(0)));
        }
        (None, Some(new)) => {
            let mine = rank(local);
            let at = x.children(0).filter(|c| rank(x.local(*c)) > mine).map(|c| x.range(c).0).next().unwrap_or(x.els[0].close.0);
            e.insert(at, new);
        }
    }
    e.apply(src).ok_or(Why("overlapping changes"))
}

/// `src` with the start tag of its root changed.
fn with_attrs(src: &str, list: &[(&str, Option<String>)]) -> Done<String> {
    let x = xml(src)?;
    let mut tag = x.tag(0).to_string();
    for (k, v) in list {
        tag = set_attr(&tag, k, v.as_deref());
    }
    let (a, b) = x.els[0].open;
    Ok(format!("{}{tag}{}", &src[..a], &src[b..]))
}

fn folder(part: &str) -> &str {
    part.rsplit_once('/').map_or("", |p| p.0)
}

fn rels_name(part: &str) -> String {
    let (dir, file) = part.rsplit_once('/').unwrap_or(("", part));
    if dir.is_empty() { format!("_rels/{file}.rels") } else { format!("{dir}/_rels/{file}.rels") }
}

fn resolve(dir: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut v: Vec<&str> = dir.split('/').filter(|p| !p.is_empty()).collect();
    for s in target.split('/') {
        match s {
            ".." => drop(v.pop()),
            "." | "" => {}
            s => v.push(s),
        }
    }
    v.join("/")
}

/// The relationships of a part: id, kind, part named (or the address, outside).
/// The parts with one spelling for each: the format does not mind the case of a name, so
/// a file may say `Sheet1.xml` here and `sheet1.xml` there.
pub fn spelled(mut p: Parts) -> Parts {
    let own: HashMap<String, String> = p.keys().map(|n| (n.to_ascii_lowercase(), n.clone())).collect();
    let list: Vec<String> = p.keys().filter(|n| n.ends_with(".rels")).cloned().collect();
    for r in &list {
        let Some(part) = r.strip_suffix(".rels").and_then(|n| n.rsplit_once("_rels/")).map(|(d, n)| format!("{d}{n}")) else { continue };
        // The list goes by the name of its part.
        if let Some(n) = own.get(&part.to_ascii_lowercase()).filter(|n| **n != part) {
            if let Some(d) = p.remove(r) {
                p.insert(rels_name(n), d);
            }
        }
    }
    for r in p.keys().filter(|n| n.ends_with(".rels")).cloned().collect::<Vec<_>>() {
        let (Some((d, _)), Ok(s)) = (r.rsplit_once("_rels/"), text(&p, &r)) else { continue };
        let Some(x) = Xml::parse(&s) else { continue };
        let mut e = Edits::default();
        for c in (0..x.els.len()).filter(|c| x.local(*c) == "Relationship" && x.attr(*c, "TargetMode").as_deref() != Some("External")) {
            let Some(t) = x.attr(c, "Target") else { continue };
            let full = resolve(d.trim_end_matches('/'), &t);
            if let Some(n) = own.get(&full.to_ascii_lowercase()).filter(|n| **n != full) {
                e.put(x.els[c].open.0, x.els[c].open.1, set_attr(x.tag(c), "Target", Some(&format!("/{n}"))));
            }
        }
        if let Some(s) = (!e.is_empty()).then(|| e.apply(&s)).flatten() {
            p.insert(r, s.into_bytes());
        }
    }
    p
}

pub fn rels(p: &Parts, part: &str) -> Vec<(String, String, String, bool)> {
    let Ok(s) = text(p, &rels_name(part)) else { return Vec::new() };
    let Some(x) = Xml::parse(&s) else { return Vec::new() };
    (0..x.els.len())
        .filter(|e| x.local(*e) == "Relationship")
        .filter_map(|e| {
            let out = x.attr(e, "TargetMode").as_deref() == Some("External");
            let t = x.attr(e, "Target")?;
            Some((x.attr(e, "Id")?.into_owned(), x.attr(e, "Type")?.into_owned(), if out { t.into_owned() } else { resolve(folder(part), &t) }, out))
        })
        .collect()
}

fn add_rel(p: &mut Parts, part: &str, kind: &str, target: &str) -> Done<String> {
    add_rel_to(p, part, kind, target, false)
}

fn add_rel_to(p: &mut Parts, part: &str, kind: &str, target: &str, outside: bool) -> Done<String> {
    let name = rels_name(part);
    let old = text(p, &name).unwrap_or_else(|_| "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"></Relationships>".into());
    let n = (1..).find(|n| !old.contains(&format!("\"rIdLite{n}\""))).unwrap_or(1);
    let id = format!("rIdLite{n}");
    let pre = prefix(&xml(&old)?);
    let new = format!("<{pre}Relationship Id=\"{id}\" Type=\"{}\" Target=\"{}{}\"{}/>", if kind.contains("://") { kind.to_string() } else { format!("{REL}/{kind}") }, if outside { "" } else { "/" }, escape_attr(target), if outside { " TargetMode=\"External\"" } else { "" });
    let s = put_last(&old, &new)?;
    p.insert(name, s.into_bytes());
    Ok(id)
}

fn drop_rel(p: &mut Parts, part: &str, id: &str) -> Done<()> {
    let name = rels_name(part);
    let s = text(p, &name)?;
    let x = xml(&s)?;
    let mut e = Edits::default();
    for r in (0..x.els.len()).filter(|e| x.attr(*e, "Id").as_deref() == Some(id)) {
        let r = x.range(r);
        e.put(r.0, r.1, "");
    }
    let s = e.apply(&s).ok_or(Why("overlapping changes"))?;
    p.insert(name, s.into_bytes());
    Ok(())
}

fn put_last(src: &str, new: &str) -> Done<String> {
    let x = xml(src)?;
    let mut e = Edits::default();
    if x.is_empty(0) {
        let r = x.range(0);
        e.put(r.0, r.1, format!("{}>{new}</{}>", x.tag(0).trim_end_matches("/>").trim_end(), x.name(0)));
    } else {
        e.insert(x.els[0].close.0, new);
    }
    e.apply(src).ok_or(Why("overlapping changes"))
}

fn add_type(p: &mut Parts, part: &str, mime: &str) -> Done<()> {
    let s = text(p, TYPES)?;
    let pre = prefix(&xml(&s)?);
    let s = put_last(&s, &format!("<{pre}Override PartName=\"/{}\" ContentType=\"{mime}\"/>", escape(part)))?;
    p.insert(TYPES.into(), s.into_bytes());
    Ok(())
}

fn free(p: &Parts, dir: &str, stem: &str, ext: &str) -> String {
    (1..).map(|n| format!("{dir}/{stem}{n}.{ext}")).find(|n| !p.contains_key(n)).unwrap_or_default()
}

// ---------- The workbook ----------

struct Entry {
    path: String,
    tag: String,
}

/// The sheets of the file as [`xl::import`] takes them, and the ones it does not.
fn entries(p: &Parts, book: &str) -> Done<Vec<(Option<usize>, Entry)>> {
    let x = xml(book)?;
    let sheets = kid(&x, 0, "sheets").ok_or(Why("no sheets"))?;
    let rels = rels(p, BOOK);
    let mut n = 0;
    Ok(x.children(sheets)
        .filter(|c| x.local(*c) == "sheet")
        .map(|c| {
            let id = lite_office::xml::attrs(x.tag(c)).find(|a| a.0.ends_with(":id")).map(|a| unescape(a.1).into_owned());
            let path = id.and_then(|id| rels.iter().find(|r| r.0 == id)).map(|r| r.2.clone()).unwrap_or_default();
            let seen = n < MAX_SHEETS && text(p, &path).is_ok_and(|s| xl::is_sheet(&s));
            n += usize::from(seen);
            (seen.then(|| n - 1), Entry { path, tag: x.whole(c).to_string() })
        })
        .collect())
}

/// The parts of the sheets, by their place in the workbook read from the file.
pub fn sheets(p: &Parts) -> Vec<(usize, String)> {
    text(p, BOOK).and_then(|b| entries(p, &b)).unwrap_or_default().into_iter().filter_map(|(i, e)| Some((i?, e.path))).collect()
}

pub fn save(mut p: Parts, base: &Workbook, now: &Workbook, was: &[BTreeMap<String, Value>], values: &[BTreeMap<String, Value>]) -> Done<Parts> {
    p = spelled(p);
    let mut book = text(&p, BOOK)?;
    for (i, path) in sheets(&p) {
        if text(&p, &path).is_ok_and(|s| xl::all_chart(&s)) && base.sheets.get(i).is_some_and(|_| unlike(base, now, i)) {
            book = with_cells(&mut p, &book, &path)?;
        }
    }
    p.insert(BOOK.into(), book.clone().into_bytes());
    let list = entries(&p, &book)?;
    let old: Vec<&Entry> = list.iter().filter(|e| e.0.is_some()).map(|e| &e.1).collect();
    if old.len() != base.sheets.len() {
        return Err(Why("sheets that do not line up"));
    }
    let before = reached(&p);
    let pre = prefix(&xml(&book)?);
    if !p.contains_key(STYLES) {
        p.insert(STYLES.into(), xl::Styles::new().xml().into_bytes());
        add_rel(&mut p, BOOK, "styles", STYLES)?;
        add_type(&mut p, STYLES, &format!("{MIME}.spreadsheetml.styles+xml"))?;
    }
    let sheet_src = text(&p, STYLES)?;
    let theme = rels(&p, BOOK).into_iter().find(|r| r.1.ends_with("/theme")).and_then(|r| text(&p, &r.2).ok()).map(|t| xl::Theme::read(&t)).unwrap_or_default();
    let mut looks = Looks::new(&sheet_src, theme, &old.iter().filter_map(|e| p.get(&e.path)).map(Vec::as_slice).collect::<Vec<_>>())?;
    let mut ids: Vec<u32> = list.iter().filter_map(|e| Xml::parse(&e.1.tag).and_then(|x| num(&x, 0, "sheetId"))).collect();
    // The sheets now: their tag in the workbook, and which of the old ones each is.
    let mut tags: Vec<(String, Option<usize>)> = Vec::new();
    let empty = (Sheet::default(), BTreeMap::new());
    let original: Vec<String> = old.iter().map(|e| text(&p, &e.path)).collect::<Done<_>>()?;
    let mut formulas = false;
    let forms = engine::Forms::new(now, false);
    for (j, s) in now.sheets.iter().enumerate() {
        let from = source(base, s);
        let new_tag = |p: &mut Parts, path: &str, ids: &mut Vec<u32>| -> Done<String> {
            add_type(p, path, &format!("{MIME}.spreadsheetml.worksheet+xml"))?;
            let id = add_rel(p, BOOK, "worksheet", path)?;
            let n = ids.iter().max().copied().unwrap_or(0) + 1;
            ids.push(n);
            Ok(format!("<{pre}sheet xmlns:r=\"{REL}\" name=\"{}\" sheetId=\"{n}\" r:id=\"{id}\"/>", escape(&s.name)))
        };
        let (path, src, tag) = match from {
            Some((i, false)) => {
                let tag = if base.sheets[i].name == s.name { old[i].tag.clone() } else { with_attrs(&old[i].tag, &[("name", Some(s.name.clone()))])? };
                (old[i].path.clone(), original[i].clone(), tag)
            }
            Some((i, true)) => {
                let path = free(&p, "xl/worksheets", "sheet", "xml");
                p.insert(path.clone(), Vec::new());
                let src = copied(&mut p, &old[i].path, &path, &original[i])?;
                let tag = new_tag(&mut p, &path, &mut ids)?;
                (path, src, tag)
            }
            None => {
                let path = free(&p, "xl/worksheets", "sheet", "xml");
                p.insert(path.clone(), Vec::new());
                let tag = new_tag(&mut p, &path, &mut ids)?;
                let src = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"{REL}\"><sheetData/></worksheet>");
                (path, src, tag)
            }
        };
        tags.push((tag, from.filter(|f| !f.1).map(|f| f.0)));
        let (a, v) = from.map_or((&empty.0, &empty.1), |(i, _)| (&base.sheets[i], &was[i]));
        if xl::all_chart(&src) {
            draw(&mut p, &path, a, s, false)?;
            continue;
        }
        let src = if from.is_some_and(|f| f.1) { own_sparks(&src, a, s)? } else { src };
        let ch = changes(a, s, v, &values[j]);
        formulas |= ch.content.iter().any(|c| [&a.cells, &s.cells].iter().any(|m| m.get(&name(*c)).is_some_and(|r| r.trim_start().starts_with('=')))) || !ch.value.is_empty();
        if !ch.look.is_empty() && looks.lettered.is_empty() {
            looks.lettered = Rc::new(lettered(&p));
        }
        let mut out = cells(&src, s, &ch, &values[j], (&forms, j), &mut looks)?;
        out = rows_of(&out, a, s, v, &values[j])?;
        if a.col_widths != s.col_widths || a.hidden_cols != s.hidden_cols {
            out = columns(&out, a, s)?;
        }
        if a.freeze != s.freeze {
            out = freeze(&out, s.freeze)?;
        }
        if a.filter != s.filter {
            out = filter(&out, a.filter.as_ref(), s, &values[j])?;
        }
        p.insert(path.clone(), out.into_bytes());
        draw(&mut p, &path, a, s, from.is_some_and(|f| f.1))?;
    }
    if let Some(s) = looks.finish()? {
        p.insert(STYLES.into(), s.into_bytes());
    }

    // The list of sheets; what this app does not show keeps its place at the end.
    let gone: Vec<usize> = (0..old.len()).filter(|i| !tags.iter().any(|t| t.1 == Some(*i))).collect();
    let was_at = |k: usize| list.iter().position(|e| e.0 == Some(k)).unwrap_or(k);
    let mut place: HashMap<usize, usize> = tags.iter().enumerate().filter_map(|(j, t)| Some((was_at(t.1?), j))).collect();
    let mut all: String = tags.iter().map(|t| t.0.as_str()).collect();
    for (n, (at, e)) in list.iter().enumerate().filter(|(_, e)| e.0.is_none()).enumerate() {
        all.push_str(&e.1.tag);
        place.insert(at, tags.len() + n);
    }
    let x = xml(&book)?;
    let sheets = kid(&x, 0, "sheets").ok_or(Why("no sheets"))?;
    let (a, b) = x.inner(sheets);
    let same = tags.len() == old.len() && tags.iter().enumerate().all(|(j, t)| t.1 == Some(j) && t.0 == old[j].tag);
    if !same {
        book = format!("{}{all}{}", &book[..a], &book[b..]);
    }
    for i in &gone {
        for r in rels(&p, BOOK).into_iter().filter(|r| r.2 == old[*i].path) {
            drop_rel(&mut p, BOOK, &r.0)?;
        }
    }
    let renamed: Vec<(String, Option<String>)> = tags.iter().zip(&now.sheets).filter_map(|(t, s)| Some((base.sheets[t.1?].name.clone(), Some(s.name.clone())))).filter(|r| Some(&r.0) != r.1.as_ref()).chain(gone.iter().map(|i| (base.sheets[*i].name.clone(), None))).collect();
    book = names(&book, &place, &renamed, now, base)?;
    if base.active != now.active || !same {
        book = view(&book, now.active)?;
        for (j, s) in now.sheets.iter().enumerate() {
            let path = match source(base, s) {
                Some((i, false)) => old[i].path.clone(),
                _ => continue,
            };
            let t = text(&p, &path)?;
            let new = selected(&t, j == now.active)?;
            p.insert(path, new.into_bytes());
        }
    }
    if formulas {
        // Excel works them out again itself when it opens the file.
        let x = xml(&book)?;
        let new = match kid(&x, 0, "calcPr") {
            Some(c) => with_attrs(x.whole(c), &[("fullCalcOnLoad", Some("1".into()))])?,
            None => format!("<{}calcPr fullCalcOnLoad=\"1\"/>", prefix(&x)),
        };
        book = with_child(&book, "calcPr", Some(&new), BOOK_ORDER)?;
    }
    // The order it worked them out in is another now.
    for r in rels(&p, BOOK).into_iter().filter(|r| r.1.ends_with("/calcChain") && (formulas || !gone.is_empty())) {
        drop_rel(&mut p, BOOK, &r.0)?;
    }
    p.insert(BOOK.into(), book.into_bytes());
    if !renamed.is_empty() {
        elsewhere(&mut p, &renamed)?;
    }
    // Parts nothing leads to any more.
    let after = reached(&p);
    for n in before.difference(&after) {
        p.remove(n);
        p.remove(&rels_name(n));
    }
    untyped(&mut p, &before.difference(&after).map(String::as_str).collect::<Vec<_>>())?;
    Ok(p)
}

/// Whether sheet `i` of the file, which is all chart, has become something else, or has a copy.
fn unlike(base: &Workbook, now: &Workbook, i: usize) -> bool {
    now.sheets.iter().any(|s| match source(base, s) {
        Some((k, copy)) if k == i => {
            let mut was = base.sheets[i].clone();
            (was.name, was.hidden) = (s.name.clone(), s.hidden);
            // What its chart shows is in a part of its own.
            if was.charts.len() == s.charts.len() {
                for (c, n) in was.charts.iter_mut().zip(&s.charts).filter(|(c, n)| (&c.anchor, c.width, c.height, c.origin.id) == (&n.anchor, n.width, n.height, n.origin.id)) {
                    c.clone_from(n);
                }
            }
            copy || was != *s
        }
        _ => false,
    })
}

/// Makes the sheet at `path`, which is all chart, one of cells with the chart on it, and
/// gives the workbook that has it.
fn with_cells(p: &mut Parts, book: &str, path: &str) -> Done<String> {
    let src = text(p, path)?;
    let x = xml(&src)?;
    let new = free(p, "xl/worksheets", "sheet", "xml");
    let drawing = kid(&x, 0, "drawing").and_then(|d| lite_office::xml::attrs(x.tag(d)).find(|a| a.0.ends_with(":id")).map(|a| a.1.to_string()));
    let body = drawing.as_ref().map_or(String::new(), |id| format!("<drawing r:id=\"{id}\"/>"));
    p.insert(new.clone(), format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"{REL}\"><sheetData/>{body}</worksheet>").into_bytes());
    if let Some(r) = p.remove(&rels_name(path)) {
        // The folder is another, as deep as the old one.
        p.insert(rels_name(&new), r);
    }
    // It begins at a cell now.
    for part in rels(p, &new).into_iter().filter(|r| r.1.ends_with("/drawing")).map(|r| r.2) {
        let s = text(p, &part)?;
        let x = xml(&s)?;
        let mut e = Edits::default();
        for a in x.children(0).filter(|a| x.local(*a) == "absoluteAnchor") {
            let pre = prefix(&x);
            let r = x.range(a);
            let mut inner = x.text(x.inner(a)).to_string();
            if let Some(q) = kid(&x, a, "pos") {
                inner = inner.replacen(x.whole(q), "", 1);
            }
            e.put(r.0, r.1, format!("<{pre}oneCellAnchor><{pre}from><{pre}col>0</{pre}col><{pre}colOff>0</{pre}colOff><{pre}row>0</{pre}row><{pre}rowOff>0</{pre}rowOff></{pre}from>{inner}</{pre}oneCellAnchor>"));
        }
        let s = e.apply(&s).ok_or(Why("overlapping changes"))?;
        p.insert(part, s.into_bytes());
    }
    add_type(p, &new, &format!("{MIME}.spreadsheetml.worksheet+xml"))?;
    let id = add_rel(p, BOOK, "worksheet", &new)?;
    let old = rels(p, BOOK).into_iter().find(|r| r.2 == path).ok_or(Why("a sheet of no workbook"))?.0;
    drop_rel(p, BOOK, &old)?;
    p.remove(path);
    untyped(p, &[path])?;
    let x = xml(book)?;
    let e = (0..x.els.len()).find(|e| x.local(*e) == "sheet" && lite_office::xml::attrs(x.tag(*e)).any(|a| a.0.ends_with(":id") && a.1 == old)).ok_or(Why("a sheet of no workbook"))?;
    let key = lite_office::xml::attrs(x.tag(e)).find(|a| a.0.ends_with(":id")).map(|a| a.0.to_string()).unwrap_or_default();
    let mut edits = Edits::default();
    edits.put(x.els[e].open.0, x.els[e].open.1, set_attr(x.tag(e), &key, Some(&id)));
    edits.apply(book).ok_or(Why("overlapping changes"))
}

/// The parts one gets to from the package's own relationships.
fn reached(p: &Parts) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut next: Vec<String> = rels(p, "").into_iter().filter(|r| !r.3).map(|r| r.2).collect();
    while let Some(n) = next.pop() {
        if p.contains_key(&n) && out.insert(n.clone()) {
            next.extend(rels(p, &n).into_iter().filter(|r| !r.3).map(|r| r.2));
        }
    }
    out
}

/// Takes the parts that are gone off the list of types.
fn untyped(p: &mut Parts, gone: &[&str]) -> Done<()> {
    let s = text(p, TYPES)?;
    let x = xml(&s)?;
    let mut e = Edits::default();
    for c in (0..x.els.len()).filter(|c| x.local(*c) == "Override") {
        let Some(n) = x.attr(c, "PartName") else { continue };
        let n = n.trim_start_matches('/');
        // Zip names are compared without case.
        if gone.iter().any(|k| k.eq_ignore_ascii_case(n)) {
            let r = x.range(c);
            e.put(r.0, r.1, "");
        }
    }
    if !e.is_empty() {
        let s = e.apply(&s).ok_or(Why("overlapping changes"))?;
        p.insert(TYPES.into(), s.into_bytes());
    }
    Ok(())
}

/// The sparklines of a copied sheet draw its own cells.
fn own_sparks(src: &str, a: &Sheet, b: &Sheet) -> Done<String> {
    let x = xml(src)?;
    let to = [(a.name.clone(), Some(b.name.clone()))];
    let mut e = Edits::default();
    for g in (0..x.els.len()).filter(|g| x.local(*g) == "sparkline") {
        if let Some(f) = kid(&x, g, "f") {
            let (l, r) = x.inner(f);
            e.put(l, r, refs(x.text((l, r)), &to));
        }
    }
    e.apply(src).ok_or(Why("overlapping changes"))
}

/// The sheet `src` at `from` copied to `to`, with the parts of its own. Pivot tables stay
/// with the original: the copy has what they show.
fn copied(p: &mut Parts, from: &str, to: &str, src: &str) -> Done<String> {
    let mut out = src.to_string();
    let list = rels(p, from);
    if list.is_empty() {
        return selected(&out, false);
    }
    let own = text(p, &rels_name(from))?;
    let mut rel = String::new();
    let x = xml(&own)?;
    for e in (0..x.els.len()).filter(|e| x.local(*e) == "Relationship") {
        let Some(r) = x.attr(e, "Id").and_then(|id| list.iter().find(|r| r.0 == id)) else { continue };
        if r.3 || !p.contains_key(&r.2) {
            rel.push_str(x.whole(e));
            continue;
        }
        if r.1.ends_with("/pivotTable") || r.1.ends_with("/slicer") || r.1.ends_with("/timeline") {
            continue;
        }
        let new = deep(p, &r.2, 0)?;
        if r.1.ends_with("/table") {
            table_names(p, &new)?;
        }
        rel.push_str(&set_attr(x.whole(e), "Target", Some(&format!("/{new}"))));
    }
    let rel = format!("{}{rel}{}", &own[..x.inner(0).0], &own[x.inner(0).1..]);
    p.insert(rels_name(to), rel.into_bytes());
    // Slicers belong to one sheet.
    let x = xml(&out)?;
    let mut e = Edits::default();
    for c in (0..x.els.len()).filter(|c| x.local(*c) == "ext" && x.inside(*c).any(|k| matches!(x.local(k), "slicerList" | "timelineRefs"))) {
        let r = x.range(c);
        e.put(r.0, r.1, "");
    }
    out = e.apply(&out).ok_or(Why("overlapping changes"))?;
    selected(&out, false)
}

/// A copy of a part with the parts it needs; pictures and the like are shared.
fn deep(p: &mut Parts, part: &str, depth: usize) -> Done<String> {
    if depth > 6 || !part.ends_with(".xml") && !part.ends_with(".vml") && !part.ends_with(".bin") {
        return Ok(part.to_string());
    }
    let (dir, file) = (folder(part).to_string(), part.rsplit('/').next().unwrap_or(part));
    let (stem, ext) = file.rsplit_once('.').unwrap_or((file, "xml"));
    let new = free(p, &dir, &format!("{}_", stem.trim_end_matches(|c: char| c.is_ascii_digit())), ext);
    let data = p[part].clone();
    p.insert(new.clone(), data);
    let types = text(p, TYPES)?;
    let x = xml(&types)?;
    let mime = (0..x.els.len()).find(|e| x.attr(*e, "PartName").is_some_and(|n| n.trim_start_matches('/').eq_ignore_ascii_case(part))).and_then(|e| x.attr(e, "ContentType")).map(|m| m.into_owned());
    if let Some(m) = mime {
        add_type(p, &new, &m)?;
    }
    if let Ok(own) = text(p, &rels_name(part)) {
        let x = xml(&own)?;
        let mut e = Edits::default();
        for c in (0..x.els.len()).filter(|c| x.local(*c) == "Relationship" && x.attr(*c, "TargetMode").as_deref() != Some("External")) {
            let Some(t) = x.attr(c, "Target") else { continue };
            let t = resolve(&dir, &t);
            if !p.contains_key(&t) {
                continue;
            }
            let t = deep(p, &t, depth + 1)?;
            let (a, b) = x.els[c].open;
            e.put(a, b, set_attr(x.tag(c), "Target", Some(&format!("/{t}"))));
        }
        let own = e.apply(&own).ok_or(Why("overlapping changes"))?;
        p.insert(rels_name(&new), own.into_bytes());
    }
    Ok(new)
}

/// A copied table needs a number and a name of its own.
fn table_names(p: &mut Parts, part: &str) -> Done<()> {
    let mut ids = Vec::new();
    let mut names = Vec::new();
    for (n, d) in p.iter().filter(|(n, _)| n.starts_with("xl/tables/") && n.ends_with(".xml") && *n != part) {
        let _ = n;
        if let Some(x) = std::str::from_utf8(d).ok().and_then(Xml::parse) {
            ids.extend(num(&x, 0, "id"));
            names.extend(x.attr(0, "displayName").map(|n| n.to_lowercase()));
        }
    }
    let s = text(p, part)?;
    let x = xml(&s)?;
    let stem = x.attr(0, "displayName").map_or("Table".to_string(), |n| n.into_owned());
    let new = (2..).map(|n| format!("{stem}_{n}")).find(|n| !names.contains(&n.to_lowercase())).unwrap_or(stem);
    let s = with_attrs(&s, &[("id", Some((ids.iter().max().unwrap_or(&0) + 1).to_string())), ("name", Some(new.clone())), ("displayName", Some(new))])?;
    p.insert(part.into(), s.into_bytes());
    Ok(())
}

/// Defined names: they follow their sheet's place and name.
fn names(book: &str, place: &HashMap<usize, usize>, renamed: &[(String, Option<String>)], now: &Workbook, base: &Workbook) -> Done<String> {
    let x = xml(book)?;
    let pre = prefix(&x);
    let mut out = String::new();
    let mut open = format!("<{pre}definedNames>");
    if let Some(d) = kid(&x, 0, "definedNames") {
        open = x.tag(d).trim_end_matches("/>").trim_end_matches('>').to_string() + ">";
        for c in x.children(d) {
            let mut tag = x.tag(c).to_string();
            let own = num(&x, c, "localSheetId").map(|n| n as usize);
            if x.attr(c, "name").as_deref() == Some("_xlnm._FilterDatabase") && own.is_some_and(|n| place.get(&n).is_none_or(|j| now.sheets.get(*j).is_some_and(|s| source(base, s).is_some_and(|(i, _)| base.sheets[i].filter != s.filter)))) {
                continue;
            }
            match own.map(|n| (n, place.get(&n))) {
                Some((_, None)) => continue,
                Some((n, Some(j))) if n != *j => tag = set_attr(&tag, "localSheetId", Some(&j.to_string())),
                _ => {}
            }
            let body = refs(x.text(x.inner(c)), renamed);
            out.push_str(&if x.is_empty(c) { tag } else { format!("{tag}{body}</{}>", x.name(c)) });
        }
    }
    for (j, s) in now.sheets.iter().enumerate() {
        let had = source(base, s).filter(|f| !f.1).map(|f| base.sheets[f.0].filter.clone());
        if had.as_ref() == Some(&s.filter) {
            continue;
        }
        if let Some((a, b)) = s.filter.as_ref().and_then(|f| engine::parse_range(&f.range, s.rows)) {
            let abs = |c: engine::Pos| format!("${}${}", engine::col_name(c.col), c.row);
            out.push_str(&format!("<{pre}definedName name=\"_xlnm._FilterDatabase\" localSheetId=\"{j}\" hidden=\"1\">{}!{}:{}</{pre}definedName>", escape(&engine::quote_sheet(&s.name)), abs(a), abs(b)));
        }
    }
    let new = (!out.is_empty()).then(|| format!("{open}{out}</{pre}definedNames>"));
    match kid(&x, 0, "definedNames") {
        Some(d) if new.is_none() && x.children(d).next().is_none() => Ok(book.to_string()),
        Some(d) if new.as_deref() == Some(x.whole(d)) => Ok(book.to_string()),
        None if new.is_none() => Ok(book.to_string()),
        _ => with_child(book, "definedNames", new.as_deref(), BOOK_ORDER),
    }
}

/// XML text with the references to renamed sheets changed.
fn refs(s: &str, renamed: &[(String, Option<String>)]) -> String {
    if !s.contains('!') {
        return s.to_string();
    }
    let mut f = format!("={}", unescape(s));
    let was = f.clone();
    for (a, b) in renamed {
        f = engine::rename_sheet_in_formula(&f, a, b.as_deref());
    }
    if f == was { s.to_string() } else { escape(&f[1..]).into_owned() }
}

/// References in what this app does not model: charts, conditional formats, checks,
/// pivot sources, links.
fn elsewhere(p: &mut Parts, renamed: &[(String, Option<String>)]) -> Done<()> {
    let list: Vec<String> = p.keys().filter(|n| n.starts_with("xl/") && n.ends_with(".xml") && *n != BOOK && *n != STYLES && !n.contains("sharedStrings")).cloned().collect();
    for n in list {
        let Ok(s) = text(p, &n) else { continue };
        let Some(x) = Xml::parse(&s) else { continue };
        let mut e = Edits::default();
        for c in 0..x.els.len() {
            let local = x.local(c);
            let formula = match local {
                "formula" | "formula1" | "formula2" | "sqref" | "f" => true,
                _ => false,
            };
            if formula && x.children(c).next().is_none() {
                let (a, b) = x.inner(c);
                let new = refs(x.text((a, b)), renamed);
                if new != x.text((a, b)) {
                    e.put(a, b, new);
                }
            }
            let key = match local {
                "worksheetSource" => "sheet",
                "hyperlink" => "location",
                _ => continue,
            };
            let Some(v) = x.attr(c, key) else { continue };
            let new = if key == "sheet" { renamed.iter().find(|r| r.0.eq_ignore_ascii_case(&v)).and_then(|r| r.1.clone()) } else { Some(unescape(&refs(&escape(&v), renamed)).into_owned()) };
            if let Some(new) = new.filter(|n| *n != v) {
                let (a, b) = x.els[c].open;
                e.put(a, b, set_attr(x.tag(c), key, Some(&new)));
            }
        }
        if !e.is_empty() {
            let s = e.apply(&s).ok_or(Why("overlapping changes"))?;
            p.insert(n, s.into_bytes());
        }
    }
    Ok(())
}

/// The sheet shown.
fn view(book: &str, active: usize) -> Done<String> {
    let x = xml(book)?;
    let pre = prefix(&x);
    let set = |v: Option<&str>| -> Done<String> {
        let list = [("activeTab", (active > 0).then(|| active.to_string())), ("firstSheet", None)];
        v.map_or_else(|| with_attrs(&format!("<{pre}workbookView/>"), &list), |v| with_attrs(v, &list))
    };
    let new = match kid(&x, 0, "bookViews") {
        Some(b) => {
            let Some(v) = kid(&x, b, "workbookView") else { return Ok(book.to_string()) };
            let (r, whole) = (x.range(v), x.range(b));
            format!("{}{}{}", &book[whole.0..r.0], set(Some(x.whole(v)))?, &book[r.1..whole.1])
        }
        None => format!("<{pre}bookViews>{}</{pre}bookViews>", set(None)?),
    };
    with_child(book, "bookViews", Some(&new), BOOK_ORDER)
}

fn selected(s: &str, on: bool) -> Done<String> {
    let x = xml(s)?;
    let mut e = Edits::default();
    if let Some(v) = kid(&x, 0, "sheetViews") {
        for c in x.children(v).filter(|c| x.local(*c) == "sheetView") {
            let new = set_attr(x.tag(c), "tabSelected", on.then_some("1"));
            if new != x.tag(c) {
                e.put(x.els[c].open.0, x.els[c].open.1, new);
            }
        }
    }
    e.apply(s).ok_or(Why("overlapping changes"))
}

// ---------- Cells ----------

/// The children of a new or changed cell and its kind.
/// `array`: the cells an array formula fills.
fn content(pre: &str, raw: &str, array: Option<&str>, value: Option<&Value>) -> (Option<&'static str>, String) {
    let t = raw.trim();
    if t.starts_with('=') {
        let (kind, v) = result(pre, value);
        let more = array.map_or(String::new(), |a| format!(" t=\"array\" ref=\"{a}\""));
        return (kind, format!("<{pre}f{more}>{}</{pre}f>{v}", escape(&xl::formula_out(t))));
    }
    match engine::parse_value(raw) {
        Value::Number(n) => (None, format!("<{pre}v>{}</{pre}v>", engine::format_number(n))),
        Value::Bool(b) => (Some("b"), format!("<{pre}v>{}</{pre}v>", u8::from(b))),
        Value::Text(s) => (Some("inlineStr"), format!("<{pre}is><{pre}t xml:space=\"preserve\">{}</{pre}t></{pre}is>", escape(&clean(&s)))),
        Value::Error(e) => (Some("e"), format!("<{pre}v>{}</{pre}v>", e.file_code())),
        Value::Empty => (None, String::new()),
    }
}

/// Without what XML has no place for.
fn clean(s: &str) -> String {
    s.chars().filter(|c| *c >= ' ' || matches!(c, '\n' | '\t')).collect()
}

fn result(pre: &str, value: Option<&Value>) -> (Option<&'static str>, String) {
    let (k, v) = match value {
        Some(Value::Number(n)) => (None, engine::format_number(*n)),
        Some(Value::Bool(b)) => (Some("b"), u8::from(*b).to_string()),
        Some(Value::Error(e)) => (Some("e"), e.file_code().to_string()),
        Some(Value::Text(s)) => (Some("str"), escape(&clean(s)).into_owned()),
        _ => return (None, String::new()),
    };
    (k, format!("<{pre}v>{v}</{pre}v>"))
}

/// The shared texts made of pieces that look a way of their own.
fn lettered(p: &Parts) -> HashSet<u32> {
    let Some(x) = p.iter().find(|(n, _)| n.starts_with("xl/") && n.ends_with("sharedStrings.xml")).and_then(|(_, b)| std::str::from_utf8(b).ok()).and_then(Xml::parse) else { return HashSet::new() };
    x.children(0).filter(|e| x.local(*e) == "si").enumerate().filter(|(_, e)| kid(&x, *e, "r").is_some()).map(|(i, _)| i as u32).collect()
}

fn cells(src: &str, b: &Sheet, ch: &Changes, values: &BTreeMap<String, Value>, forms: (&engine::Forms, usize), looks: &mut Looks) -> Done<String> {
    let all = ch.all();
    if all.is_empty() {
        return Ok(src.to_string());
    }
    let src = &numbered(src)?;
    let x = xml(src)?;
    let pre = prefix(&x);
    let data = kid(&x, 0, "sheetData").ok_or(Why("no cells"))?;
    // Where rows and cells are.
    let mut rows: BTreeMap<u32, usize> = BTreeMap::new();
    let mut at: BTreeMap<Cell, usize> = BTreeMap::new();
    let mut next = 1;
    for r in x.children(data).filter(|r| x.local(*r) == "row") {
        let n = num(&x, r, "r").unwrap_or(next);
        next = n + 1;
        rows.insert(n, r);
        let mut col = 0;
        for c in x.children(r).filter(|c| x.local(*c) == "c") {
            let p = x.attr(c, "r").and_then(|v| address(&v)).unwrap_or((n, col));
            col = p.1 + 1;
            // The last one counts when a file has two.
            at.insert(p, c);
        }
    }
    let filled = lite_calc_core::eval::filled(&b.cells, Some(&b.arrays.0));
    // Formulas several cells share: when the one that holds it changes, every other gets its own.
    let f_of = |c: usize| kid(&x, c, "f");
    let mut alone: BTreeSet<Cell> = BTreeSet::new();
    let mut plain: BTreeSet<Cell> = BTreeSet::new();
    for c in &ch.content {
        let Some(f) = at.get(c).and_then(|e| f_of(*e)) else { continue };
        match x.attr(f, "t").as_deref() {
            Some("shared") if !x.text(x.inner(f)).trim().is_empty() => {
                let si = x.attr(f, "si");
                alone.extend(at.iter().filter(|(p, _)| !ch.content.contains(p)).filter(|(_, e)| f_of(**e).is_some_and(|g| x.attr(g, "t").as_deref() == Some("shared") && x.attr(g, "si") == si)).map(|(p, _)| *p));
            }
            _ => {}
        }
    }
    // A cell inside an array formula's area is a cell of its own once it is changed: the
    // formula stays with its first cell.
    for (p, e) in &at {
        let Some(f) = f_of(*e).filter(|f| x.attr(*f, "t").as_deref() == Some("array")) else { continue };
        let Some((lo, hi)) = x.attr(f, "ref").and_then(|r| { let (a, b) = r.split_once(':')?; Some((address(a)?, address(b)?)) }) else { continue };
        if ch.content.iter().any(|c| c != p && (lo.0..=hi.0).contains(&c.0) && (lo.1..=hi.1).contains(&c.1)) && !ch.content.contains(p) {
            plain.insert(*p);
        }
    }
    let own = looks.lettered.clone();
    let mut edits = Edits::default();
    let mut fresh: BTreeMap<u32, BTreeMap<u32, String>> = BTreeMap::new();
    let cols = kid(&x, 0, "cols").map(|c| x.children(c).filter_map(|c| Some((num(&x, c, "min")?, num(&x, c, "max")?, num(&x, c, "style").unwrap_or(0)))).collect::<Vec<_>>()).unwrap_or_default();
    for p in all.iter().chain(&alone).chain(&plain).copied().collect::<BTreeSet<Cell>>() {
        let key = name(p);
        let raw = b.cells.get(&key).map(String::as_str).unwrap_or("");
        let (out, array) = xl::written(b, forms.0, forms.1, &key, raw, values, &filled);
        let array = array.map(|(r, c)| if (r, c) == (1, 1) { key.clone() } else { format!("{key}:{}", name((p.0 + r - 1, p.1 + c - 1))) });
        let old = at.get(&p).copied();
        // Letters that looked as the whole cell does go on doing so.
        let pieces = |e: usize| match x.attr(e, "t").as_deref() {
            Some("s") => kid(&x, e, "v").and_then(|v| x.text(x.inner(v)).trim().parse::<u32>().ok()).is_some_and(|i| own.contains(&i)),
            Some("inlineStr") => kid(&x, e, "is").is_some_and(|i| kid(&x, i, "r").is_some()),
            _ => false,
        };
        let changed = ch.content.contains(&p) || ch.look.contains(&p) && b.letters(&key).is_none() && old.is_some_and(pieces);
        // The look: the cell's own, else what its row or column gives.
        let was = old.map(|e| num(&x, e, "s").unwrap_or(0));
        let given = {
            let row = rows.get(&p.0).filter(|r| matches!(x.attr(**r, "customFormat").as_deref(), Some("1" | "true"))).and_then(|r| num(&x, *r, "s"));
            row.or_else(|| cols.iter().find(|c| (c.0..=c.1).contains(&(p.1 + 1))).map(|c| c.2)).unwrap_or(0)
        };
        let mut style = was.unwrap_or(given);
        if ch.look.contains(&p) || old.is_none() && changed {
            let mut want = b.look(&key).cloned().unwrap_or_default();
            if want.num.is_none() && changed {
                want.num = xl::implied_format(raw);
            }
            style = looks.of(style, &want)?;
        }
        let lettered = b.letters(&key).filter(|_| changed).map(|l| (Some("inlineStr"), format!("<{pre}is>{}</{pre}is>", lite_calc_core::rich::xlsx(&l, &looks.font, &pre))));
        let s_attr = |tag: &str| if was == Some(style) || was.is_none() && style == 0 { tag.to_string() } else { set_attr(tag, "s", Some(&style.to_string())) };
        let Some(e) = old else {
            let (kind, body) = lettered.clone().unwrap_or_else(|| content(&pre, &out, array.as_deref(), values.get(&key)));
            if body.is_empty() && style == given {
                continue;
            }
            let mut tag = format!("<{pre}c r=\"{key}\">");
            tag = s_attr(&tag);
            if let Some(k) = kind {
                tag = set_attr(&tag, "t", Some(k));
            }
            fresh.entry(p.0).or_default().insert(p.1, format!("{tag}{body}</{pre}c>"));
            continue;
        };
        let mut tag = s_attr(x.tag(e));
        let rest: String = x.children(e).filter(|c| !matches!(x.local(*c), "f" | "v" | "is")).map(|c| x.whole(c)).collect();
        let body = if changed {
            let (kind, body) = lettered.unwrap_or_else(|| content(&pre, &out, array.as_deref(), values.get(&key)));
            // A formula that takes the room it needs goes on doing so.
            if array.is_none() {
                tag = set_attr(&tag, "cm", None);
            }
            tag = set_attr(&set_attr(&tag, "t", kind), "vm", None);
            if body.is_empty() && rest.is_empty() && looks.have(style).is_empty() && looks.have(given).is_empty() && !lite_office::xml::attrs(&tag).any(|a| a.0 != "r") {
                let r = x.range(e);
                edits.put(r.0, r.1, "");
                continue;
            }
            body
        } else if alone.contains(&p) || plain.contains(&p) || ch.value.contains(&p) {
            let v = if ch.value.contains(&p) {
                let (kind, v) = result(&pre, values.get(&key));
                tag = set_attr(&tag, "t", kind);
                // Which error it was, or what a picture in the cell shows.
                if !matches!(values.get(&key), Some(Value::Error(engine::ErrorKind::Spill))) {
                    tag = set_attr(&tag, "vm", None);
                }
                v
            } else {
                kid(&x, e, "v").map_or(String::new(), |v| x.whole(v).to_string())
            };
            let f = if alone.contains(&p) {
                format!("<{pre}f>{}</{pre}f>", escape(&xl::formula_out(&out)))
            } else {
                let f = f_of(e).map_or(String::new(), |f| x.whole(f).to_string());
                if plain.contains(&p) { with_attrs(&f, &[("ref", Some(key.clone()))])? } else { f }
            };
            f + &v
        } else {
            // Only its look.
            if tag != x.tag(e) {
                edits.put(x.els[e].open.0, x.els[e].open.1, tag);
            }
            continue;
        };
        let r = x.range(e);
        let new = if body.is_empty() && rest.is_empty() { tag.trim_end_matches('>').trim_end_matches('/').trim_end().to_string() + "/>" } else { format!("{}>{body}{rest}</{}>", tag.trim_end_matches('>').trim_end_matches('/').trim_end(), x.name(e)) };
        edits.put(r.0, r.1, new);
    }
    let mut whole = String::new();
    let mut open = false;
    for (r, cells) in &fresh {
        match rows.get(r) {
            Some(e) if x.is_empty(*e) => {
                let g = x.range(*e);
                let list: String = cells.values().map(String::as_str).collect();
                edits.put(g.0, g.1, format!("{}>{list}</{}>", spans(x.tag(*e), cells).trim_end_matches("/>").trim_end(), x.name(*e)));
            }
            Some(e) => {
                for (c, s) in cells {
                    let next = at.range((*r, *c)..).next().filter(|n| n.0 .0 == *r).map(|n| *n.1);
                    edits.insert(next.map_or(x.els[*e].close.0, |n| x.range(n).0), s.clone());
                }
                let tag = spans(x.tag(*e), cells);
                if tag != x.tag(*e) {
                    edits.put(x.els[*e].open.0, x.els[*e].open.1, tag);
                }
            }
            None => {
                let list: String = cells.values().map(String::as_str).collect();
                let row = format!("<{pre}row r=\"{r}\">{list}</{pre}row>");
                match rows.range(r..).next() {
                    Some((_, n)) => edits.insert(x.range(*n).0, row),
                    None if x.is_empty(data) => {
                        whole.push_str(&row);
                        open = true;
                    }
                    None => edits.insert(x.els[data].close.0, row),
                }
            }
        }
    }
    if open {
        let r = x.range(data);
        edits.put(r.0, r.1, format!("{}>{whole}</{}>", x.tag(data).trim_end_matches("/>").trim_end(), x.name(data)));
    }
    // The area in use.
    if let (Some(d), Some(c)) = (kid(&x, 0, "dimension"), grown(&x, &ch.content)) {
        edits.put(x.els[d].open.0, x.els[d].open.1, set_attr(x.tag(d), "ref", Some(&c)));
    }
    edits.apply(src).ok_or(Why("overlapping changes"))
}

/// The sheet with every row and cell saying where it is; some programs leave that out.
fn numbered(src: &str) -> Done<String> {
    let x = xml(src)?;
    let Some(data) = kid(&x, 0, "sheetData") else { return Ok(src.to_string()) };
    let mut e = Edits::default();
    let mut next = 1;
    for r in x.children(data).filter(|r| x.local(*r) == "row") {
        let own = num(&x, r, "r");
        let n = own.unwrap_or(next);
        next = n + 1;
        if own.is_none() {
            e.put(x.els[r].open.0, x.els[r].open.1, set_attr(x.tag(r), "r", Some(&n.to_string())));
        }
        let mut col = 0;
        for c in x.children(r).filter(|c| x.local(*c) == "c") {
            let own = x.attr(c, "r").and_then(|v| address(&v));
            let p = own.unwrap_or((n, col));
            col = p.1 + 1;
            if own.is_none() {
                e.put(x.els[c].open.0, x.els[c].open.1, set_attr(x.tag(c), "r", Some(&name(p))));
            }
        }
    }
    if e.is_empty() { Ok(src.to_string()) } else { e.apply(src).ok_or(Why("overlapping changes")) }
}

/// A row says which columns it goes over, as a hint: not when that is no longer so.
fn spans(tag: &str, cells: &BTreeMap<u32, String>) -> String {
    let Some(s) = lite_office::xml::attrs(tag).find(|a| a.0 == "spans").map(|a| a.1.to_string()) else { return tag.to_string() };
    let ok = s.split_once(':').and_then(|(a, b)| Some((a.parse::<u32>().ok()?, b.parse::<u32>().ok()?))).is_some_and(|(a, b)| cells.keys().all(|c| (a..=b).contains(&(c + 1))));
    if ok { tag.to_string() } else { set_attr(tag, "spans", None) }
}

fn grown(x: &Xml, new: &BTreeSet<Cell>) -> Option<String> {
    let d = kid(x, 0, "dimension")?;
    let r = x.attr(d, "ref")?;
    let (a, b) = r.split_once(':').unwrap_or((&r, &r));
    let (mut a, mut b) = (address(a)?, address(b)?);
    let was = (a, b);
    for c in new {
        a = (a.0.min(c.0), a.1.min(c.1));
        b = (b.0.max(c.0), b.1.max(c.1));
    }
    (was != (a, b)).then(|| if a == b { name(a) } else { format!("{}:{}", name(a), name(b)) })
}

/// Row heights, and the rows a changed filter hides.
fn rows_of(src: &str, a: &Sheet, b: &Sheet, was: &BTreeMap<String, Value>, values: &BTreeMap<String, Value>) -> Done<String> {
    let mut want: BTreeMap<u32, (Option<Option<u32>>, Option<bool>)> = BTreeMap::new();
    for k in a.row_heights.keys().chain(b.row_heights.keys()) {
        if a.row_heights.get(k) != b.row_heights.get(k) {
            want.entry(k.parse().unwrap_or(0)).or_default().0 = Some(b.row_heights.get(k).copied());
        }
    }
    if a.filter != b.filter || a.hidden_rows != b.hidden_rows {
        let (x, y) = (unseen_rows(a, was), unseen_rows(b, values));
        for r in x.symmetric_difference(&y) {
            want.entry(*r).or_default().1 = Some(y.contains(r));
        }
    }
    want.remove(&0);
    if want.is_empty() && b.hidden_rest.is_none() {
        return Ok(src.to_string());
    }
    let src = &numbered(src)?;
    let x = xml(src)?;
    let pre = prefix(&x);
    let data = kid(&x, 0, "sheetData").ok_or(Why("no cells"))?;
    let mut at: BTreeMap<u32, usize> = BTreeMap::new();
    let mut next = 1;
    for r in x.children(data).filter(|r| x.local(*r) == "row") {
        let n = num(&x, r, "r").unwrap_or(next);
        next = n + 1;
        at.entry(n).or_insert(r);
    }
    // Where all rows that are not named are hidden, one that is there now says so itself.
    let hidden = if b.hidden_rest.is_some() { unseen_rows(b, values) } else { BTreeSet::new() };
    let away = |r: u32| hidden.contains(&r) || b.hidden_rest.is_some_and(|from| r >= from);
    if b.hidden_rest.is_some() {
        for (n, r) in &at {
            let says = x.attr(*r, "hidden").is_some_and(|h| matches!(&*h, "1" | "true"));
            if !says && hidden.contains(n) {
                want.entry(*n).or_default().1 = Some(true);
            }
        }
    }
    let mut e = Edits::default();
    let mut all = String::new();
    for (r, (h, hide)) in want {
        let set = |tag: &str| {
            let mut t = tag.to_string();
            if let Some(h) = h {
                t = set_attr(&t, "ht", h.map(|h| engine::format_number((h as f64 * 0.75 * 100.0).round() / 100.0)).as_deref());
                t = set_attr(&t, "customHeight", h.map(|_| "1"));
            }
            if let Some(on) = hide {
                t = set_attr(&t, "hidden", on.then_some("1"));
            }
            t
        };
        match at.get(&r) {
            Some(c) => e.put(x.els[*c].open.0, x.els[*c].open.1, set(x.tag(*c))),
            None => {
                // Without a say of its own it was hidden with the others.
                let mut row = set(&format!("<{pre}row r=\"{r}\"/>"));
                if hide.is_none() && away(r) {
                    row = set_attr(&row, "hidden", Some("1"));
                }
                match at.range(r..).next() {
                    Some((_, n)) => e.insert(x.range(*n).0, row),
                    None if x.is_empty(data) => all.push_str(&row),
                    None => e.insert(x.els[data].close.0, row),
                }
            }
        }
    }
    if !all.is_empty() {
        let r = x.range(data);
        e.put(r.0, r.1, format!("{}>{all}</{}>", x.tag(data).trim_end_matches("/>").trim_end(), x.name(data)));
    }
    e.apply(src).ok_or(Why("overlapping changes"))
}

fn columns(src: &str, old: &Sheet, now: &Sheet) -> Done<String> {
    let (a, b) = (&old.col_widths, &now.col_widths);
    let flips: Vec<String> = old.hidden_cols.symmetric_difference(&now.hidden_cols).map(u32::to_string).collect();
    let x = xml(src)?;
    let pre = prefix(&x);
    let mut list: Vec<(u32, u32, String)> = kid(&x, 0, "cols").map(|c| x.children(c).filter_map(|c| Some((num(&x, c, "min")?, num(&x, c, "max")?, x.tag(c).trim_end_matches("/>").trim_end_matches('>').to_string() + "/>"))).collect()).unwrap_or_default();
    for k in a.keys().chain(b.keys()).chain(&flips).collect::<BTreeSet<_>>() {
        let flip = flips.contains(k);
        if a.get(k) == b.get(k) && !flip {
            continue;
        }
        let c = k.parse::<u32>().map_err(|_| Why("a column"))? + 1;
        let i = list.iter().position(|l| (l.0..=l.1).contains(&c));
        let set = |tag: &str| {
            let t = if flip { set_attr(tag, "hidden", now.hidden_cols.contains(&(c - 1)).then_some("1")) } else { tag.to_string() };
            if a.get(k) == b.get(k) && lite_office::xml::attrs(&t).any(|a| a.0 == "width" && a.1.parse::<f64>().is_ok_and(|w| w > 0.0)) {
                return t;
            }
            let t = set_attr(&t, "width", Some(&b.get(k).map_or(9.140625, |w| xl::px_to_width(*w)).to_string()));
            set_attr(&set_attr(&t, "customWidth", b.get(k).map(|_| "1")), "bestFit", None)
        };
        match i {
            Some(i) => {
                let (lo, hi, tag) = list.remove(i);
                let mut new = Vec::new();
                if lo < c {
                    new.push((lo, c - 1, tag.clone()));
                }
                new.push((c, c, set(&tag)));
                if hi > c {
                    new.push((c + 1, hi, tag));
                }
                list.splice(i..i, new);
            }
            None => {
                let i = list.iter().position(|l| l.0 > c).unwrap_or(list.len());
                if b.contains_key(k) || flip {
                    list.insert(i, (c, c, set(&format!("<{pre}col/>"))));
                }
            }
        }
    }
    let s: String = list.iter().map(|(a, b, t)| set_attr(&set_attr(t, "min", Some(&a.to_string())), "max", Some(&b.to_string()))).collect();
    with_child(src, "cols", (!s.is_empty()).then(|| format!("<{pre}cols>{s}</{pre}cols>")).as_deref(), SHEET)
}

fn freeze(src: &str, f: Freeze) -> Done<String> {
    let x = xml(src)?;
    let pre = prefix(&x);
    let pane = match (f.rows > 0, f.cols > 0) {
        (true, true) => "bottomRight",
        (true, false) => "bottomLeft",
        _ => "topRight",
    };
    let new = (f != Freeze::default()).then(|| {
        let mut t = format!("<{pre}pane/>");
        for (k, v) in [("xSplit", f.cols), ("ySplit", f.rows)] {
            t = set_attr(&t, k, (v > 0).then(|| v.to_string()).as_deref());
        }
        for (k, v) in [("topLeftCell", name((f.rows + 1, f.cols))), ("activePane", pane.to_string()), ("state", "frozen".to_string())] {
            t = set_attr(&t, k, Some(&v));
        }
        t
    });
    let views = kid(&x, 0, "sheetViews");
    let view = views.and_then(|v| kid(&x, v, "sheetView"));
    let Some((vs, v)) = views.zip(view) else {
        let s = format!("<{pre}sheetViews><{pre}sheetView workbookViewId=\"0\">{}</{pre}sheetView></{pre}sheetViews>", new.unwrap_or_default());
        return with_child(src, "sheetViews", Some(&s), SHEET);
    };
    // One selection for the pane that has the keys; the others go with the old panes.
    let mut kids = new.unwrap_or_default();
    let mut one = false;
    for c in x.children(v) {
        match x.local(c) {
            "pane" => {}
            "selection" if one => {}
            "selection" => {
                one = true;
                kids.push_str(&with_attrs(x.whole(c), &[("pane", (f != Freeze::default()).then(|| pane.to_string()))])?);
            }
            _ => kids.push_str(x.whole(c)),
        }
    }
    let (r, w) = (x.range(v), x.range(vs));
    let tag = x.tag(v).trim_end_matches('>').trim_end_matches('/').trim_end();
    let s = format!("{}{tag}>{kids}</{}>{}", &src[w.0..r.0], x.name(v), &src[r.1..w.1]);
    with_child(src, "sheetViews", Some(&s), SHEET)
}

fn filter(src: &str, a: Option<&Filter>, s_now: &Sheet, values: &BTreeMap<String, Value>) -> Done<String> {
    let (b, max) = (s_now.filter.as_ref(), s_now.rows);
    let x = xml(src)?;
    let pre = prefix(&x);
    let Some((f, (lo, hi))) = b.and_then(|f| Some((f, engine::parse_range(&f.range, max)?))) else { return with_child(src, "autoFilter", None, SHEET) };
    let old = kid(&x, 0, "autoFilter");
    let same_start = a.and_then(|a| engine::parse_range(&a.range, max)).is_some_and(|r| r.0.col == lo.col);
    let mut s = old.map_or(format!("<{pre}autoFilter>"), |o| x.tag(o).trim_end_matches("/>").trim_end_matches('>').to_string() + ">");
    s = set_attr(&s, "ref", Some(&format!("{}:{}", engine::ref_name(lo), engine::ref_name(hi))));
    for c in lo.col..=hi.col {
        let letter = engine::col_name(c);
        let new = f.columns.get(&letter);
        let own = old.filter(|_| same_start).and_then(|o| x.children(o).find(|k| x.local(*k) == "filterColumn" && num(&x, *k, "colId") == Some(c - lo.col)));
        if let (Some(o), true) = (own, a.and_then(|a| a.columns.get(&letter)) == new) {
            s.push_str(x.whole(o));
            continue;
        }
        let Some(n) = new else { continue };
        let body = if let Some(v) = &n.values {
            xl::filter_list(&pre, s_now, values, c, v)
        } else if let Some(c) = &n.condition {
            xl::filter_asked(&pre, c, n.second.as_ref())
        } else {
            continue;
        };
        s.push_str(&format!("<{pre}filterColumn colId=\"{}\">{body}</{pre}filterColumn>", c - lo.col));
    }
    s.push_str(&format!("</{}>", old.map_or(format!("{pre}autoFilter"), |o| x.name(o).to_string())));
    with_child(src, "autoFilter", Some(&s), SHEET)
}

// ---------- Looks ----------

/// The file's cell formats, and the ones added.
struct Looks<'a> {
    src: &'a str,
    x: Xml<'a>,
    pre: String,
    have: Vec<CellFormat>,
    /// The font of cells that name none.
    font: (String, f32),
    /// New fonts, fills, borders, number formats, cell formats.
    new: [Vec<String>; 5],
    made: HashMap<(u32, String), u32>,
    /// How long the lists would have to be for all that is asked of them.
    ends: [usize; 5],
    /// The texts of the file whose letters have looks of their own.
    lettered: Rc<HashSet<u32>>,
}

/// One more than the biggest cell format a sheet names.
fn last_look(sheet: &[u8]) -> usize {
    let mut most = 0;
    let mut at = 0;
    while let Some(p) = sheet[at..].windows(4).position(|w| w == b" s=\"") {
        at += p + 4;
        let n = sheet[at..].iter().take(6).take_while(|b| b.is_ascii_digit()).fold(0usize, |n, b| n * 10 + usize::from(b - b'0'));
        most = most.max(n + 1);
    }
    most
}

/// The element itself of one wrapped in alternatives for newer programs.
fn plain(s: &str) -> String {
    let Some(x) = Xml::parse(s).filter(|x| x.local(0) == "AlternateContent") else { return s.to_string() };
    kid(&x, 0, "Fallback").or_else(|| kid(&x, 0, "Choice")).and_then(|k| x.children(k).next()).map_or(s.to_string(), |k| x.whole(k).to_string())
}

const LISTS: [&str; 5] = ["fonts", "fills", "borders", "numFmts", "cellXfs"];

impl<'a> Looks<'a> {
    fn new(src: &'a str, theme: xl::Theme, sheets: &[&[u8]]) -> Done<Looks<'a>> {
        let x = xml(src)?;
        let pre = prefix(&x);
        // What is asked for past the end of a list looks like nothing: it must not become
        // what is put there now.
        let most = |k: &str| (0..x.els.len()).filter_map(|e| num(&x, e, k)).max().map_or(0, |n| n as usize + 1);
        let ends = [most("fontId"), most("fillId"), most("borderId"), 0, sheets.iter().map(|s| last_look(s)).max().unwrap_or(0)];
        // The first ones are what a cell without a look has; two fills are set.
        let ends = [ends[0].max(1), ends[1].max(2), ends[2].max(1), 0, ends[4].max(1)].map(|n| n.min(65_000));
        Ok(Looks { ends, src, have: xl::read_styles(src, &theme), font: xl::default_font(src).unwrap_or((FONT_OWN.0.into(), FONT_OWN.1)), pre, x, new: Default::default(), made: HashMap::new(), lettered: Default::default() })
    }

    fn have(&self, xf: u32) -> CellFormat {
        self.have.get(xf as usize).cloned().unwrap_or_default()
    }

    fn list(&self, k: usize) -> Vec<String> {
        let old = kid(&self.x, 0, LISTS[k]).map(|l| self.x.children(l).map(|c| self.x.whole(c).to_string()).collect::<Vec<_>>()).unwrap_or_default();
        old.into_iter().chain(self.new[k].iter().cloned()).collect()
    }

    /// The place of `s` in a list, put there if it is new.
    fn add(&mut self, k: usize, s: String) -> usize {
        let mut all = self.list(k);
        all.iter().position(|a| *a == s).unwrap_or_else(|| {
            self.pad(k, &mut all);
            self.new[k].push(s);
            all.len()
        })
    }

    /// The format of a cell without a look, whose font need not be the first one.
    fn bare(&self) -> String {
        let font = kid(&self.x, 0, "cellStyleXfs").and_then(|l| self.x.children(l).next()).and_then(|e| num(&self.x, e, "fontId")).unwrap_or(0);
        format!("<{}xf numFmtId=\"0\" fontId=\"{font}\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>", self.pre)
    }

    fn pad(&mut self, k: usize, all: &mut Vec<String>) {
        let none = match k {
            0 => format!("<{0}font><{0}sz val=\"11\"/><{0}name val=\"Calibri\"/></{0}font>", self.pre),
            1 => format!("<{0}fill><{0}patternFill patternType=\"none\"/></{0}fill>", self.pre),
            2 => format!("<{}border/>", self.pre),
            4 => self.bare(),
            _ => return,
        };
        while all.len() < self.ends[k] {
            let one = if k == 1 && all.len() == 1 { none.replace("none", "gray125") } else { none.clone() };
            all.push(one.clone());
            self.new[k].push(one);
        }
    }

    /// A cell format like `xf` that looks like `want`: what this app does not know of it stays.
    fn of(&mut self, xf: u32, want: &CellFormat) -> Done<u32> {
        let have = self.have(xf);
        if have == *want {
            return Ok(xf);
        }
        let key = (xf, format!("{want:?}"));
        if let Some(n) = self.made.get(&key) {
            return Ok(*n);
        }
        let pre = self.pre.clone();
        let xfs = self.list(4);
        let mut out = xfs.get(xf as usize).map(|s| plain(s)).unwrap_or_else(|| self.bare());
        let id = |s: &str, k: &str| Xml::parse(s).and_then(|x| num(&x, 0, k)).unwrap_or(0) as usize;
        if (have.b, have.i, have.u, have.s, &have.color, have.size, &have.font) != (want.b, want.i, want.u, want.s, &want.color, want.size, &want.font) {
            let mut f = self.list(0).get(id(&out, "fontId")).map(|s| plain(s)).unwrap_or_else(|| format!("<{pre}font/>"));
            for (n, was, on) in [("b", have.b, want.b), ("i", have.i, want.i), ("strike", have.s, want.s), ("u", have.u, want.u)] {
                if was != on {
                    f = with_child(&f, n, on.then(|| format!("<{pre}{n}/>")).as_deref(), FONT)?;
                }
            }
            if have.color != want.color {
                f = with_child(&f, "color", want.color.as_ref().map(|c| format!("<{pre}color rgb=\"FF{}\"/>", c.trim_start_matches('#').to_uppercase())).as_deref(), FONT)?;
            }
            if have.size != want.size {
                f = with_child(&f, "sz", Some(&format!("<{pre}sz val=\"{}\"/>", want.size.unwrap_or(self.font.1))), FONT)?;
            }
            if have.font != want.font {
                f = with_child(&f, "name", Some(&format!("<{pre}name val=\"{}\"/>", escape(want.font.as_deref().unwrap_or(&self.font.0)))), FONT)?;
                // These say which one it was.
                for k in ["scheme", "family", "charset"] {
                    f = with_child(&f, k, None, FONT)?;
                }
            }
            let n = self.add(0, f);
            out = with_attrs(&out, &[("fontId", Some(n.to_string())), ("applyFont", Some("1".into()))])?;
        }
        if have.fill != want.fill {
            let n = match &want.fill {
                Some(c) => self.add(1, format!("<{pre}fill><{pre}patternFill patternType=\"solid\"><{pre}fgColor rgb=\"FF{}\"/><{pre}bgColor indexed=\"64\"/></{pre}patternFill></{pre}fill>", c.trim_start_matches('#').to_uppercase())),
                None => 0,
            };
            out = with_attrs(&out, &[("fillId", Some(n.to_string())), ("applyFill", Some("1".into()))])?;
        }
        if have.border != want.border {
            let mut b = self.list(2).get(id(&out, "borderId")).map(|s| plain(s)).unwrap_or_else(|| format!("<{pre}border/>"));
            let (h, w) = (have.border.clone().unwrap_or_default(), want.border.clone().unwrap_or_default());
            for (n, was, now) in [("left", h.left, w.left), ("right", h.right, w.right), ("top", h.top, w.top), ("bottom", h.bottom, w.bottom)] {
                if was != now {
                    b = with_child(&b, n, Some(&now.map_or(format!("<{pre}{n}/>"), |s| format!("<{pre}{n}{}</{pre}{n}>", xl::border_body(&s, &pre)))), BORDER)?;
                }
            }
            let n = self.add(2, b);
            out = with_attrs(&out, &[("borderId", Some(n.to_string())), ("applyBorder", Some("1".into()))])?;
        }
        if have.num != want.num {
            let n = self.number(want.num.as_ref());
            out = with_attrs(&out, &[("numFmtId", Some(n.to_string())), ("applyNumberFormat", Some("1".into()))])?;
        }
        if (&have.align, &have.valign, have.wrap, have.turn, have.indent) != (&want.align, &want.valign, want.wrap, want.turn, want.indent) {
            let x = xml(&out)?;
            let mut al = kid(&x, 0, "alignment").map_or(format!("<{pre}alignment/>"), |a| x.whole(a).to_string());
            if have.align != want.align {
                al = with_attrs(&al, &[("horizontal", want.align.clone())])?;
            }
            if have.valign != want.valign {
                al = with_attrs(&al, &[("vertical", want.valign.as_deref().map(|v| if v == "middle" { "center" } else { v }.to_string()))])?;
            }
            if have.wrap != want.wrap {
                al = with_attrs(&al, &[("wrapText", want.wrap.then(|| "1".to_string()))])?;
            }
            if have.turn != want.turn {
                al = with_attrs(&al, &[("textRotation", xl::rotation(want.turn))])?;
            }
            if have.indent != want.indent {
                al = with_attrs(&al, &[("indent", (want.indent > 0).then(|| want.indent.to_string()))])?;
                if want.align.is_none() && want.indent > 0 {
                    al = with_attrs(&al, &[("horizontal", Some("left".into()))])?;
                }
            }
            out = with_attrs(&with_child(&out, "alignment", Some(&al), &["alignment", "protection", "extLst"])?, &[("applyAlignment", Some("1".into()))])?;
        }
        if (have.unlocked, have.formula_hidden) != (want.unlocked, want.formula_hidden) {
            out = with_attrs(&with_child(&out, "protection", Some(&xl::protection(want, &pre)), &["alignment", "protection", "extLst"])?, &[("applyProtection", Some("1".into()))])?;
        }
        let mut xfs = xfs;
        self.pad(4, &mut xfs);
        let n = xfs.len() as u32;
        self.new[4].push(out);
        while self.have.len() <= n as usize {
            self.have.push(CellFormat::default());
        }
        self.have[n as usize] = want.clone();
        self.made.insert(key, n);
        Ok(n)
    }

    fn number(&mut self, f: Option<&NumFormat>) -> u32 {
        let Some(f) = f else { return 0 };
        let mut s = xl::Styles::new();
        let n = s.num_fmt_id(f);
        if n < 164 {
            return n;
        }
        let code = f.code();
        let mut most = 163;
        for s in self.list(3) {
            let Some(x) = Xml::parse(&s) else { continue };
            let id = num(&x, 0, "numFmtId").unwrap_or(0);
            if x.attr(0, "formatCode").as_deref() == Some(code.as_str()) {
                return id;
            }
            most = most.max(id);
        }
        self.new[3].push(format!("<{}numFmt numFmtId=\"{}\" formatCode=\"{}\"/>", self.pre, most + 1, escape(&code)));
        most + 1
    }

    fn finish(self) -> Done<Option<String>> {
        if self.new.iter().all(Vec::is_empty) {
            return Ok(None);
        }
        const ORDER: &[&str] = &["numFmts", "fonts", "fills", "borders", "cellStyleXfs", "cellXfs", "cellStyles", "dxfs", "tableStyles", "colors", "extLst"];
        let mut out = self.src.to_string();
        for (k, name) in LISTS.iter().enumerate().filter(|(k, _)| !self.new[*k].is_empty()) {
            let n = self.list(k).len();
            let new = self.new[k].concat();
            let x = &self.x;
            let list = match kid(x, 0, name) {
                Some(l) => {
                    let inner = x.text(x.inner(l));
                    format!("{}>{}{new}</{}>", set_attr(x.tag(l), "count", Some(&n.to_string())).trim_end_matches('>').trim_end_matches('/').trim_end(), if x.is_empty(l) { "" } else { inner }, x.name(l))
                }
                None => format!("<{0}{name} count=\"{n}\">{new}</{0}{name}>", self.pre),
            };
            out = with_child(&out, name, Some(&list), ORDER)?;
        }
        Ok(Some(out))
    }
}

// ---------- Charts ----------

const DRAWING: &str = "xmlns:xdr=\"http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"";
const PX: i64 = 9525;

/// An empty drawing for a sheet that has none.
fn new_drawing(p: &mut Parts, sheet: &str) -> Done<String> {
    let d = free(p, "xl/drawings", "drawing", "xml");
    p.insert(d.clone(), format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<xdr:wsDr {DRAWING}></xdr:wsDr>").into_bytes());
    add_type(p, &d, &format!("{MIME}.drawing+xml"))?;
    let id = add_rel(p, sheet, "drawing", &d)?;
    let s = text(p, sheet)?;
    let new = format!("<{}drawing xmlns:r=\"{REL}\" r:id=\"{id}\"/>", prefix(&xml(&s)?));
    let s = with_child(&s, "drawing", Some(&new), SHEET)?;
    p.insert(sheet.into(), s.into_bytes());
    Ok(d)
}

/// Puts pictures and shapes on sheet `n` of a file this app wrote: each with the text of
/// its anchor, before and after it.
pub fn floats(p: &mut Parts, n: usize, list: &[((String, &str), &Made)]) -> Done<()> {
    let sheet = sheets(p).into_iter().find(|s| s.0 == n).map(|s| s.1).ok_or(Why("a sheet without a part"))?;
    let part = match rels(p, &sheet).into_iter().find(|r| r.1.ends_with("/drawing")) {
        Some(r) => r.2,
        None => new_drawing(p, &sheet)?,
    };
    let mut all = String::new();
    for ((before, after), m) in list {
        let mut ids = HashMap::new();
        for (id, r) in &m.rels {
            ids.insert(id.as_str(), add_rel_to(p, &part, &r.kind, &r.path, r.outside)?);
        }
        let x = xml(&m.xml)?;
        let mut e = Edits::default();
        for c in 0..x.els.len() {
            let mut tag = x.tag(c).to_string();
            for (k, v, _) in lite_office::xml::attrs(x.tag(c)).filter(|a| a.0.starts_with("r:")) {
                if let Some(new) = ids.get(v) {
                    tag = set_attr(&tag, k, Some(new));
                }
            }
            if tag != x.tag(c) {
                e.put(x.els[c].open.0, x.els[c].open.1, tag);
            }
        }
        // The names it uses go with it.
        let before = before.replacen('>', &format!(" {DRAWING} xmlns:r=\"{REL}\">"), 1);
        all.push_str(&format!("{before}{}<xdr:clientData/>{after}", e.apply(&m.xml).ok_or(Why("overlapping changes"))?));
    }
    // Under the charts, which are drawn later.
    let src = text(p, &part)?;
    let at = xml(&src)?.els[0].open.1;
    p.insert(part, format!("{}{all}{}", &src[..at], &src[at..]).into_bytes());
    Ok(())
}

/// The parts those lead to.
pub fn float_parts(p: &mut Parts, made: &ForXlsx) -> Done<()> {
    p.extend(made.parts.iter().map(|(n, d)| (n.clone(), d.clone())));
    for (n, mime) in &made.types {
        add_type(p, n, mime)?;
    }
    let s = text(p, TYPES)?;
    let known = s.to_lowercase();
    let more: String = made.defaults.iter().filter(|d| !known.contains(&format!("extension=\"{}\"", d.0.to_lowercase()))).map(|(e, mime)| format!("<Default Extension=\"{}\" ContentType=\"{}\"/>", escape_attr(e), escape_attr(mime))).collect();
    let at = xml(&s)?.els[0].open.1;
    p.insert(TYPES.into(), format!("{}{more}{}", &s[..at], &s[at..]).into_bytes());
    Ok(())
}

fn draw(p: &mut Parts, sheet: &str, a: &Sheet, b: &Sheet, copy: bool) -> Done<()> {
    let pairs = charts(&a.charts, &b.charts, copy);
    let gone: Vec<usize> = (0..a.charts.len()).filter(|i| !pairs.values().any(|v| v == i)).collect();
    let moved: Vec<(usize, usize)> = pairs.iter().map(|(j, i)| (*i, *j)).filter(|(i, j)| Chart { id: String::new(), ..a.charts[*i].clone() } != Chart { id: String::new(), ..b.charts[*j].clone() } || copy).collect();
    let new: Vec<usize> = (0..b.charts.len()).filter(|j| !pairs.contains_key(j)).collect();
    if gone.is_empty() && moved.is_empty() && new.is_empty() {
        return Ok(());
    }
    let s = text(p, sheet)?;
    let x = xml(&s)?;
    let own = kid(&x, 0, "drawing").and_then(|d| lite_office::xml::attrs(x.tag(d)).find(|a| a.0.ends_with(":id")).map(|a| a.1.to_string()));
    let part = own.and_then(|id| rels(p, sheet).into_iter().find(|r| r.0 == id)).map(|r| r.2);
    let part = match part {
        Some(d) => d,
        None if new.is_empty() => return Err(Why("a chart without a drawing")),
        None => new_drawing(p, sheet)?,
    };
    let src = text(p, &part)?;
    let x = xml(&src)?;
    let anchors: Vec<usize> = x.children(0).collect();
    let anchor = |i: usize| a.charts[i].origin.at.checked_sub(1).and_then(|n| anchors.get(n).copied()).ok_or(Why("a chart without a place"));
    let chart_id = |e: usize| x.inside(e).find(|c| x.local(*c) == "chart").and_then(|c| lite_office::xml::attrs(x.tag(c)).find(|a| a.0.ends_with(":id")).map(|a| a.1.to_string()));
    let list = rels(p, &part);
    let mut e = Edits::default();
    for i in gone {
        let el = anchor(i)?;
        let r = x.range(el);
        e.put(r.0, r.1, "");
        if let Some(id) = chart_id(el) {
            drop_rel(p, &part, &id)?;
        }
    }
    for (i, j) in moved {
        let (old, new, el) = (&a.charts[i], &b.charts[j], anchor(i)?);
        if (&old.anchor, old.width, old.height) != (&new.anchor, new.width, new.height) {
            place(&x, el, old, new, b, &mut e)?;
        }
        let id = chart_id(el).ok_or(Why("a chart without a part"))?;
        let path = list.iter().find(|r| r.0 == id).map(|r| r.2.clone()).ok_or(Why("a chart without a part"))?;
        let mut c = rechart(&text(p, &path)?, old, new, a, b)?;
        if copy {
            // The copy shows its own cells.
            let x = xml(&c)?;
            let mut e = Edits::default();
            let to = [(a.name.clone(), Some(b.name.clone()))];
            for f in (0..x.els.len()).filter(|f| x.local(*f) == "f") {
                let (l, r) = x.inner(f);
                e.put(l, r, refs(x.text((l, r)), &to));
            }
            c = e.apply(&c).ok_or(Why("overlapping changes"))?;
        }
        p.insert(path, c.into_bytes());
    }
    let (mut from, mut ids) = (String::new(), (0..x.els.len()).filter(|c| x.local(*c) == "cNvPr").filter_map(|c| num(&x, c, "id")).max().unwrap_or(1));
    for j in new {
        let c = &b.charts[j];
        let path = free(p, "xl/charts", "chart", "xml");
        p.insert(path.clone(), xl::chart_xml(b, c).into_bytes());
        add_type(p, &path, &format!("{MIME}.drawingml.chart+xml"))?;
        let id = add_rel(p, &part, "chart", &path)?;
        ids += 1;
        let at = address(&c.anchor).unwrap_or((2, 4));
        from.push_str(&format!(
            "<xdr:oneCellAnchor {DRAWING}><xdr:from><xdr:col>{}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx=\"{}\" cy=\"{}\"/><xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{ids}\" name=\"Chart {ids}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr><xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm><a:graphic><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"><c:chart xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\" xmlns:r=\"{REL}\" r:id=\"{id}\"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:oneCellAnchor>",
            at.1, at.0 - 1, c.width as i64 * PX, c.height as i64 * PX
        ));
    }
    let mut out = e.apply(&src).ok_or(Why("overlapping changes"))?;
    if !from.is_empty() {
        out = put_last(&out, &from)?;
    }
    p.insert(part, out.into_bytes());
    Ok(())
}

/// Moves and sizes a drawing's frame.
fn place(x: &Xml, el: usize, old: &Chart, new: &Chart, s: &Sheet, e: &mut Edits) -> Done<()> {
    let set = |e: &mut Edits, at: usize, n: &str, v: i64| {
        if let Some(c) = kid(x, at, n) {
            let (a, b) = x.inner(c);
            e.put(a, b, v.to_string());
        }
    };
    let get = |at: usize, n: &str| kid(x, at, n).and_then(|c| x.text(x.inner(c)).trim().parse::<i64>().ok()).unwrap_or(0);
    let from = kid(x, el, "from").ok_or(Why("a chart without a place"))?;
    let at = address(&new.anchor).unwrap_or((2, 4));
    if old.anchor != new.anchor {
        for (n, v) in [("col", at.1 as i64), ("colOff", 0), ("row", at.0 as i64 - 1), ("rowOff", 0)] {
            set(e, from, n, v);
        }
    }
    if let Some(c) = kid(x, el, "ext") {
        let t = set_attr(&set_attr(x.tag(c), "cx", Some(&(new.width as i64 * PX).to_string())), "cy", Some(&(new.height as i64 * PX).to_string()));
        e.put(x.els[c].open.0, x.els[c].open.1, t);
    }
    if let Some(to) = kid(x, el, "to") {
        if (old.width, old.height) == (new.width, new.height) {
            // As many cells over and down as it moved.
            let o = address(&old.anchor).unwrap_or((2, 4));
            set(e, to, "col", (get(to, "col") + at.1 as i64 - o.1 as i64).max(at.1 as i64));
            set(e, to, "row", (get(to, "row") + at.0 as i64 - o.0 as i64).max(at.0 as i64));
            return Ok(());
        }
        // The cell its other corner falls in, by the sizes the reader counts with.
        let (mut w, mut h, mut c, mut r) = (new.width as i64, new.height as i64, at.1, at.0);
        let wide = |c: u32| s.col_widths.get(&c.to_string()).map_or(110, |w| *w as i64);
        while w >= wide(c) {
            w -= wide(c);
            c += 1;
        }
        while h >= 30 {
            h -= 30;
            r += 1;
        }
        for (n, v) in [("col", c as i64), ("colOff", w * PX), ("row", r as i64 - 1), ("rowOff", h * PX)] {
            set(e, to, n, v);
        }
    }
    Ok(())
}

const NAMES: [(&str, &str); 2] = [("xmlns:c", "http://schemas.openxmlformats.org/drawingml/2006/chart"), ("xmlns:a", "http://schemas.openxmlformats.org/drawingml/2006/main")];

/// A chart's part with another title, another range or another kind.
fn rechart(src: &str, old: &Chart, new: &Chart, was: &Sheet, now: &Sheet) -> Done<String> {
    let mut out = src.to_string();
    if old.title != new.title {
        let x = xml(&out)?;
        let c = kid(&x, 0, "chart").ok_or(Why("not a chart"))?;
        let title = kid(&x, c, "title");
        let texts: Vec<usize> = title.map(|t| x.inside(t).filter(|e| x.name(*e) == "a:t").collect()).unwrap_or_default();
        let mut e = Edits::default();
        if let (Some(t), false) = (texts.first(), new.title.is_empty()) {
            for (n, t) in texts.iter().enumerate() {
                let (a, b) = x.inner(*t);
                e.put(a, b, if n == 0 { escape(&new.title).into_owned() } else { String::new() });
            }
            let _ = t;
        } else {
            let made = xl::chart_xml(now, new);
            let m = xml(&made)?;
            let mc = kid(&m, 0, "chart").ok_or(Why("not a chart"))?;
            let fresh = kid(&m, mc, "title").map_or("", |t| m.whole(t));
            // Its names are declared where it stands.
            let fresh = if fresh.is_empty() { String::new() } else { with_attrs(fresh, &NAMES.map(|(k, v)| (k, Some(v.to_string()))))? };
            let fresh = fresh.as_str();
            match title {
                Some(t) => {
                    let r = x.range(t);
                    e.put(r.0, r.1, fresh);
                }
                None => e.insert(x.els[c].open.1, fresh),
            }
            if let Some(d) = kid(&x, c, "autoTitleDeleted") {
                let r = x.range(d);
                e.put(r.0, r.1, set_attr(x.tag(d), "val", Some(if new.title.is_empty() { "1" } else { "0" })));
            }
        }
        out = e.apply(&out).ok_or(Why("overlapping changes"))?;
    }
    let shape = |c: &Chart, s: &Sheet| xl::chart_refs(c, s.rows).map(|r| (c.kind.clone(), c.header, r.categories.is_some(), r.series.len()));
    if (&old.range, &old.source, &old.kind, old.header, old.labels) == (&new.range, &new.source, &new.kind, new.header, new.labels) {
        return Ok(out);
    }
    let x = xml(&out)?;
    let c = kid(&x, 0, "chart").ok_or(Why("not a chart"))?;
    let plot = kid(&x, c, "plotArea").ok_or(Why("not a chart"))?;
    let sers: Vec<usize> = x.inside(plot).filter(|e| x.local(*e) == "ser").collect();
    let mut e = Edits::default();
    match (shape(old, was) == shape(new, now), xl::chart_refs(new, now.rows)) {
        (true, Some(r)) if sers.len() == r.series.len() => {
            // The same lines of other cells: they keep their looks.
            let q = engine::quote_sheet(new.on(&now.name));
            let abs = |p: engine::Pos| format!("${}${}", engine::col_name(p.col), p.row);
            for (s, (n, v)) in sers.iter().zip(&r.series) {
                let mut set = |part: &str, to: String| {
                    let Some(f) = kid(&x, *s, part).and_then(|k| x.inside(k).find(|e| x.local(*e) == "f")) else { return };
                    let (a, b) = x.inner(f);
                    e.put(a, b, escape(&to).into_owned());
                    // The numbers it kept are other ones.
                    for c in x.children(x.els[f].parent).filter(|c| matches!(x.local(*c), "numCache" | "strCache" | "multiLvlStrCache")) {
                        let r = x.range(c);
                        e.put(r.0, r.1, "");
                    }
                };
                if let Some(n) = n {
                    set("tx", format!("{q}!{}", abs(*n)));
                }
                if let Some((a, b)) = r.categories {
                    set("cat", format!("{q}!{}:{}", abs(a), abs(b)));
                    set("xVal", format!("{q}!{}:{}", abs(a), abs(b)));
                }
                set("val", format!("{q}!{}:{}", abs(v.0), abs(v.1)));
                set("yVal", format!("{q}!{}:{}", abs(v.0), abs(v.1)));
            }
        }
        _ => {
            // Another drawing: the frame, the title and the legend stay.
            let made = xl::chart_xml(now, new);
            let m = xml(&made)?;
            let mp = kid(&m, 0, "chart").and_then(|c| kid(&m, c, "plotArea")).ok_or(Why("not a chart"))?;
            let r = x.range(plot);
            let mut fresh = m.whole(mp).to_string();
            if new.range.is_empty() {
                // Its cells are of another file, or gone: its lines stay, without looks of the old kind.
                if let (Some(a), Some(b)) = (fresh.find("<c:ser>"), fresh.rfind("</c:ser>")) {
                    fresh.replace_range(a..b + "</c:ser>".len(), "");
                }
                let mut own = String::new();
                for s in &sers {
                    own.push_str("<c:ser>");
                    for n in ["idx", "order", "tx", "spPr"] {
                        own.push_str(kid(&x, *s, n).map_or("", |k| x.whole(k)));
                    }
                    // Points have another word for the same cells.
                    for (n, other, to) in if new.kind == "scatter" { [("xVal", "cat", "xVal"), ("yVal", "val", "yVal")] } else { [("cat", "xVal", "cat"), ("val", "yVal", "val")] } {
                        if let Some(k) = kid(&x, *s, n).or_else(|| kid(&x, *s, other)) {
                            let (a, b) = x.inner(k);
                            own.push_str(&format!("<c:{to}>{}</c:{to}>", &out[a..b]));
                        }
                    }
                    own.push_str("</c:ser>");
                }
                let at = fresh.find("<c:varyColors").and_then(|p| fresh[p..].find("/>").map(|e| p + e + 2)).ok_or(Why("not a chart"))?;
                fresh.insert_str(at, &own);
            }
            let whole = with_attrs(&fresh, &NAMES.map(|(k, v)| (k, Some(v.to_string()))))?;
            e.put(r.0, r.1, whole);
        }
    }
    e.apply(&out).ok_or(Why("overlapping changes"))
}
