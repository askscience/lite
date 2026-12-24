//! Pictures and shapes over the cells. Reading, painting and writing them is lite-impress's
//! work ([`lite_impress::floats`]); here is where they are on the sheets: found in the file,
//! anchored to cells ([`Float`]), and put into a workbook written in the other format.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use lite_calc_core::engine::{parse_ref, ref_name, Pos, MAX_COLS, MAX_ROWS};
use lite_calc_core::extras::Float;
use lite_calc_core::ods_chart::{self, Lines};
use lite_calc_core::ods_io;
use lite_calc_core::workbook::{unseen_rows, Sheet, Workbook, MAX_SHEETS};
use lite_impress::floats::{self, bounds, renamed, Drawn, Floats, PX};
use lite_office::keep::{self, Lost};
use lite_office::xml::{declare, set_attr, Xml};

use crate::doc::Format;
use crate::splice::{ods, xlsx};

type Parts = BTreeMap<String, Vec<u8>>;

// ---------- .xlsx ----------

/// Finds the pictures and shapes of an .xlsx and notes them on the sheets of `wb`, the
/// workbook read from it.
pub fn from_xlsx(bytes: &[u8], wb: &mut Workbook) -> Option<Floats> {
    // The names of the parts are in the file as they are.
    if !bytes.windows(12).any(|w| w.eq_ignore_ascii_case(b"xl/drawings/")) {
        return None;
    }
    let p = xlsx::spelled(keep::parts(bytes)?);
    let (mut list, mut found): (Vec<Drawn>, Vec<(usize, Float)>) = (Vec::new(), Vec::new());
    for (i, path) in xlsx::sheets(&p) {
        let Some(s) = wb.sheets.get(i) else { continue };
        let Some(part) = xlsx::rels(&p, &path).into_iter().find(|r| r.1.ends_with("/drawing")).map(|r| r.2) else { continue };
        let Some(src) = p.get(&part).and_then(|d| std::str::from_utf8(d).ok()) else { continue };
        let Some(x) = Xml::parse(src).filter(|x| !x.els.is_empty()) else { continue };
        for (n, el) in x.children(0).enumerate() {
            let charted = s.charts.iter().any(|c| c.origin.at == n + 1);
            if let Some((mut f, xml)) = anchored(&x, el, s, charted) {
                f.id = list.len();
                list.push(Drawn { part: part.clone(), xml });
                found.push((i, f));
            }
        }
    }
    if list.is_empty() {
        return None;
    }
    let out = floats::from_xlsx(&p, &list)?;
    noted(wb, found, &out);
    Some(out)
}

fn noted(wb: &mut Workbook, found: Vec<(usize, Float)>, all: &Floats) {
    for (i, f) in found {
        // Nothing of it was understood: the file keeps it.
        if all.st.slides.get(f.id).is_some_and(|s| !s.elements.is_empty()) {
            let s = &mut wb.sheets[i];
            // The sheet goes on until it shows it.
            let end = f.to.map_or(f.at, |t| t.0);
            s.lengthen(end.row + 2);
            s.cols = s.cols.max((end.col + 2).min(MAX_COLS));
            s.extras.floats.push(f);
        }
    }
}

fn local(x: &Xml, e: usize, name: &str) -> Option<usize> {
    x.children(e).find(|c| x.local(*c) == name)
}

/// The object of an anchor, in the names of a slide, and where it is.
fn anchored(x: &Xml, el: usize, s: &Sheet, charted: bool) -> Option<(Float, String)> {
    let mut object = x.children(el).find(|c| matches!(x.local(*c), "sp" | "pic" | "grpSp" | "graphicFrame" | "cxnSp"));
    if let Some(a) = local(x, el, "AlternateContent").filter(|_| object.is_none()) {
        // What every program can show, else what only some can.
        let of = |name: &str| local(x, a, name).and_then(|b| x.children(b).find(|c| x.local(*c) != "clientData"));
        object = of("Fallback").or_else(|| of("Choice"));
    }
    let object = object?;
    if charted && x.local(object) != "grpSp" {
        return None;
    }
    let props = x.inside(object).find(|c| x.local(*c) == "cNvPr");
    if props.and_then(|c| x.attr(c, "hidden")).is_some_and(|v| matches!(&*v, "1" | "true")) {
        return None;
    }
    let prefix = x.name(object).split_once(':').map_or("", |n| n.0);
    let mut xml = renamed(x, object, prefix, "p");
    if charted {
        // The chart in a group is one of the sheet's.
        let y = Xml::parse(&xml)?;
        let mut e = lite_office::xml::Edits::default();
        for c in y.inside(0).filter(|c| y.name(*c) == "p:graphicFrame" && y.inside(*c).any(|k| y.local(k) == "chart")) {
            e.put(y.range(c).0, y.range(c).1, "");
        }
        xml = e.apply(&xml)?;
    }
    let num = |e: usize, name: &str| local(x, e, name).and_then(|c| x.text(x.inner(c)).trim().parse::<i64>().ok()).unwrap_or(0);
    let corner = |name: &str| {
        let c = local(x, el, name)?;
        let at = Pos { row: num(c, "row").clamp(0, i64::from(MAX_ROWS) - 1) as u32 + 1, col: num(c, "col").clamp(0, i64::from(MAX_COLS) - 1) as u32 };
        Some((at, ((num(c, "colOff") as f64 / PX) as f32, (num(c, "rowOff") as f64 / PX) as f32)))
    };
    let of = |name: &str, a: &str| local(x, el, name).and_then(|c| x.attr(c, a)).and_then(|v| v.parse::<f64>().ok()).map_or(0.0, |v| (v / PX) as f32);
    let mut f = Float { at: Pos { row: 1, col: 0 }, ..Default::default() };
    let (left, top, w, h);
    if let Some((at, off)) = corner("from") {
        f.at = at;
        (left, top) = off;
        if let Some((to, off)) = corner("to") {
            f.to = Some((to, off));
            f.area = [left, top, 0.0, 0.0];
            f.measure(s);
            // The size it was drawn with: the cells of the file may be of another size here.
            (w, h) = floats::drawn(&xml).map_or(f.span, |d| (d.0 as f32, d.1 as f32));
            match x.attr(el, "editAs").as_deref() {
                Some("absolute") => (f.fixed, f.to) = (true, None),
                Some("oneCell") => f.to = None,
                _ => {}
            }
        } else {
            (w, h) = (of("ext", "cx"), of("ext", "cy"));
        }
    } else {
        (left, top, w, h) = (of("pos", "x"), of("pos", "y"), of("ext", "cx"), of("ext", "cy"));
        f.fixed = true;
    }
    f.area = [left, top, w.max(0.0), h.max(0.0)];
    let xml = floats::placed(&xml, f.area.map(f64::from));
    Some((f, xml))
}

// ---------- .ods ----------

/// The columns and rows of a table of an .ods, in the sizes they have in the file whether
/// or not they are set by hand.
pub struct Geo {
    pub cols: Lines,
    pub rows: Lines,
}

/// The widths and heights of the styles of a `content.xml`, by family and name.
pub type Sizes = HashMap<(bool, String), f32>;

pub fn sizes(x: &Xml) -> Sizes {
    let list = x.child(0, "office:automatic-styles").into_iter().flat_map(|l| x.children(l));
    list.filter_map(|s| {
        let rows = match &*x.attr(s, "style:family")? {
            "table-column" => false,
            "table-row" => true,
            _ => return None,
        };
        let v = x.inside(s).find_map(|c| x.attr(c, if rows { "style:row-height" } else { "style:column-width" }))?;
        Some(((rows, x.attr(s, "style:name")?.into_owned()), ods_chart::px(&v)?))
    })
    .collect()
}

fn many(x: &Xml, e: usize, key: &str) -> u32 {
    x.attr(e, key).and_then(|v| v.parse().ok()).unwrap_or(1).max(1)
}

impl Geo {
    pub fn of(x: &Xml, table: usize, sizes: &Sizes) -> Geo {
        let (mut cols, mut rows) = (Lines::new(ods_chart::COL), Lines::new(ods_chart::ROW));
        for e in x.inside(table) {
            let (row, list, times) = match x.name(e) {
                "table:table-column" => (false, &mut cols, "table:number-columns-repeated"),
                "table:table-row" => (true, &mut rows, "table:number-rows-repeated"),
                _ => continue,
            };
            let own = x.attr(e, "table:style-name").and_then(|n| sizes.get(&(row, n.into_owned()))).copied();
            let gone = x.attr(e, "table:visibility").is_some_and(|v| v != "visible");
            list.push(many(x, e, times), if gone { 0.0 } else { own.unwrap_or(list.each) });
        }
        Geo { cols, rows }
    }

    /// The same with the sizes set on `s` now.
    pub fn now(&self, s: &Sheet) -> Geo {
        Geo { cols: self.cols.with(&Lines::cols_of(s)), rows: self.rows.with(&Lines::rows_of(s, &s.hidden_rows)) }
    }

    /// How far cell `p` is from the corner of the sheet.
    pub fn corner(&self, p: Pos) -> (f32, f32) {
        (self.cols.start(p.col), self.rows.start(p.row - 1))
    }

    /// The cell a point of the sheet is in, and where in it.
    pub fn cell(&self, x: f32, y: f32) -> (Pos, (f32, f32)) {
        let (c, r) = (self.cols.find(x), self.rows.find(y));
        (Pos { row: r.0.min(MAX_ROWS - 1) + 1, col: c.0.min(MAX_COLS - 1) }, (c.1, r.1))
    }
}

/// The tables of a `content.xml` that are sheets here.
pub fn tables(x: &Xml) -> Vec<usize> {
    let Some(book) = (0..x.els.len()).find(|e| x.name(*e) == "office:spreadsheet") else { return Vec::new() };
    x.children(book).filter(|c| x.name(*c) == "table:table" && !x.attr(*c, "table:name").is_some_and(|n| ods_io::outside(&n))).take(MAX_SHEETS).collect()
}

/// What lies over a table: each object, and the cell it is in unless it is on the sheet.
fn over(x: &Xml, table: usize) -> Vec<(usize, Option<Pos>)> {
    let drawn = |e: &usize| x.name(*e).starts_with("draw:") || x.name(*e).starts_with("dr3d:");
    let mut out: Vec<(usize, Option<Pos>)> = x.child(table, "table:shapes").into_iter().flat_map(|s| x.children(s)).filter(drawn).map(|e| (e, None)).collect();
    let mut row = 1u32;
    for r in x.inside(table).filter(|e| x.name(*e) == "table:table-row") {
        let mut col = 0u32;
        for c in x.children(r) {
            if row <= MAX_ROWS && col < MAX_COLS {
                out.extend(x.children(c).filter(drawn).map(|e| (e, Some(Pos { row, col }))));
            }
            col = col.saturating_add(many(x, c, "table:number-columns-repeated"));
        }
        row = row.saturating_add(many(x, r, "table:number-rows-repeated"));
    }
    out
}

/// The frames of a table as [`ods_chart::read`] counts them.
pub fn frames(x: &Xml, table: usize) -> Vec<usize> {
    let mut out: Vec<usize> = Vec::new();
    for e in x.inside(table).filter(|e| x.name(*e) == "draw:frame") {
        if out.last().is_none_or(|l| e >= x.els[*l].after) {
            out.push(e);
        }
    }
    out
}

/// Puts the charts read from an .ods on the cells they are over in the file.
pub fn charts(p: &Parts, wb: &mut Workbook) {
    if wb.sheets.iter().all(|s| s.charts.is_empty()) {
        return;
    }
    let Some(x) = p.get("content.xml").and_then(|d| std::str::from_utf8(d).ok()).and_then(Xml::parse) else { return };
    let sizes = sizes(&x);
    for (table, s) in tables(&x).into_iter().zip(&mut wb.sheets).filter(|t| !t.1.charts.is_empty()) {
        let (geo, all, frames) = (Geo::of(&x, table, &sizes), over(&x, table), frames(&x, table));
        for c in &mut s.charts {
            let Some(f) = c.origin.at.checked_sub(1).and_then(|n| frames.get(n)) else { continue };
            let Some((o, cell)) = all.iter().find(|(o, _)| (*o..x.els[*o].after).contains(f)) else { continue };
            let from = cell.map_or((0.0, 0.0), |p| geo.corner(p));
            let get = |n: &str| x.attr(*f, n).or_else(|| x.attr(*o, n)).and_then(|v| ods_chart::px(&v)).unwrap_or(0.0);
            // Rounded lengths may end just before the cell that is meant.
            c.anchor = ref_name(geo.cell(from.0 + get("svg:x") + 2.0, from.1 + get("svg:y") + 2.0).0);
        }
    }
}

/// The same for an .ods, from its parts.
pub fn from_ods(p: &Parts, wb: &mut Workbook) -> Option<Floats> {
    let src = p.get("content.xml").and_then(|d| std::str::from_utf8(d).ok())?;
    if !src.contains("<draw:") && !src.contains("<dr3d:") {
        return None;
    }
    let x = Xml::parse(src)?;
    let sizes = sizes(&x);
    let (mut list, mut found) = (Vec::new(), Vec::new());
    let mut on_sheet: Vec<(usize, Geo)> = Vec::new();
    // Which is over which: the file lists them cell by cell.
    let mut order: Vec<i64> = Vec::new();
    for (i, table) in tables(&x).into_iter().enumerate().take(wb.sheets.len()) {
        let frames = frames(&x, table);
        let charted: Vec<usize> = wb.sheets[i].charts.iter().filter_map(|c| frames.get(c.origin.at.checked_sub(1)?).copied()).collect();
        let all = over(&x, table);
        if all.iter().any(|o| o.1.is_none()) {
            on_sheet.push((i, Geo::of(&x, table, &sizes)));
        }
        for (e, cell) in all.into_iter().filter(|o| !charted.contains(&o.0)) {
            let from = x.range(e).0;
            let mut xml = x.whole(e).to_string();
            for f in charted.iter().rev().filter(|f| x.inside(e).contains(f)) {
                let r = x.range(*f);
                xml.replace_range(r.0 - from..r.1 - from, "");
            }
            let end = |k: &str| x.attr(e, k).and_then(|v| ods_chart::px(&v)).unwrap_or(0.0);
            let to = x.attr(e, "table:end-cell-address").and_then(|a| parse_ref(&a.rsplit('.').next()?.replace('$', ""))).filter(|_| cell.is_some());
            found.push((i, Float { id: list.len(), at: cell.unwrap_or(Pos { row: 1, col: 0 }), to: to.map(|t| (t, (end("table:end-x"), end("table:end-y")))), fixed: cell.is_none(), ..Default::default() }));
            list.push(xml);
            order.push(x.attr(e, "draw:z-index").and_then(|v| v.trim().parse().ok()).unwrap_or(i64::MAX));
        }
    }
    if list.is_empty() {
        return None;
    }
    let out = floats::from_ods(p, &list)?;
    for (i, f) in &mut found {
        let Some(b) = bounds(&out.st.slides[f.id]).map(|b| b.map(|v| v as f32)) else { continue };
        f.area = b;
        if let Some((_, geo)) = on_sheet.iter().find(|g| f.fixed && g.0 == *i) {
            // It stays with the cells it is over: rows may be of another height here.
            let (at, off) = geo.cell(b[0], b[1]);
            (f.at, f.area) = (at, [off.0 + b[0].min(0.0), off.1 + b[1].min(0.0), b[2], b[3]]);
        }
        f.measure(&wb.sheets[*i]);
    }
    found.sort_by_key(|(i, f)| (*i, order[f.id]));
    noted(wb, found, &out);
    Some(out)
}

// ---------- Written ----------

/// `wb` with its pictures and shapes as a file of the format, and what does not go there.
pub fn write(wb: &Workbook, all: &Floats, format: Format) -> Result<(Vec<u8>, Vec<Lost>), String> {
    let values = wb.evaluate();
    let hidden: Vec<BTreeSet<u32>> = wb.sheets.iter().zip(&values).map(|(s, v)| unseen_rows(s, v)).collect();
    let list: Vec<(usize, &Float)> = wb.sheets.iter().enumerate().flat_map(|(i, s)| s.extras.floats.iter().map(move |f| (i, f))).collect();
    if list.is_empty() {
        return Ok((crate::doc::plain(wb, format)?, Vec::new()));
    }
    // One that is in hidden cells has the size it had.
    let place = |(i, f): &(usize, &Float)| f.now(&wb.sheets[*i], &hidden[*i]).unwrap_or(f.area).map(f64::from);
    let fail = || "the pictures could not be put into the file".to_string();
    match format {
        Format::Xlsx => {
            let made = all.for_xlsx(&list.iter().map(|f| (f.1.id, place(f))).collect::<Vec<_>>()).ok_or_else(fail)?;
            let mut p = keep::parts(&crate::doc::plain(wb, format)?).ok_or_else(fail)?;
            for (i, s) in wb.sheets.iter().enumerate().filter(|s| !s.1.extras.floats.is_empty()) {
                let geo = Geo { cols: Lines::new(ods_chart::COL).with(&Lines::cols_of(s)), rows: Lines::new(ods_chart::ROW).with(&Lines::rows_of(s, &hidden[i])) };
                let mut anchors = Vec::new();
                for (f, objects) in list.iter().zip(&made.objects).filter(|f| f.0 .0 == i) {
                    // One that begins in a hidden cell stays with it.
                    let below = !f.1.fixed && (hidden[i].contains(&f.1.at.row) || s.hidden_cols.contains(&f.1.at.col));
                    let gone = f.1.now(s, &hidden[i]).is_none();
                    let (x, y) = geo.corner(f.1.at);
                    for m in objects {
                        let b = m.place.map(|v| v as f32);
                        let from = if gone || below && b[0] >= 0.0 && b[1] >= 0.0 { (f.1.at, (b[0], b[1])) } else { geo.cell(x + b[0], y + b[1]) };
                        let to = f.1.to.filter(|_| gone).unwrap_or_else(|| geo.cell(x + b[0] + b[2], y + b[1] + b[3]));
                        anchors.push((anchor(f.1, from, to, (b[2], b[3])), m));
                    }
                }
                xlsx::floats(&mut p, i, &anchors).map_err(|w| w.0.to_string())?;
            }
            xlsx::float_parts(&mut p, &made).map_err(|w| w.0.to_string())?;
            Ok((keep::write_package(&p).ok_or_else(fail)?, made.lost))
        }
        Format::Ods => {
            let geo: Vec<Geo> = wb.sheets.iter().zip(&hidden).map(|(s, h)| Geo { cols: Lines::new(ods_chart::COL).with(&Lines::cols_of(s)), rows: Lines::new(ods_chart::ROW).with(&Lines::rows_of(s, h)) }).collect();
            let boxes: Vec<(usize, [f64; 4])> = list
                .iter()
                .map(|l| {
                    let (mut b, at) = (place(l), geo[l.0].corner(l.1.at));
                    if l.1.fixed {
                        (b[0], b[1]) = (b[0] + f64::from(at.0), b[1] + f64::from(at.1));
                    }
                    (l.1.id, b)
                })
                .collect();
            let made = all.for_ods(&boxes).ok_or_else(fail)?;
            let mut wb = wb.clone();
            for (n, (((i, f), (_, b)), xml)) in list.iter().zip(&boxes).zip(&made.objects).enumerate() {
                let mut xml = xml.clone();
                if let Some(tag) = Xml::parse(&xml).filter(|x| x.els.first().is_some_and(|r| r.after == x.els.len())).map(|x| x.tag(0).to_string()) {
                    xml = xml.replacen(&tag, &set_attr(&tag, "draw:z-index", Some(&n.to_string())), 1);
                }
                if let Some(to) = f.to {
                    let (at, b) = (geo[*i].corner(f.at), b.map(|v| v as f32));
                    let gone = f.now(&wb.sheets[*i], &hidden[*i]).is_none();
                    let (p, off) = if gone { to } else { geo[*i].cell(at.0 + b[0] + b[2], at.1 + b[1] + b[3]) };
                    if let Some(tag) = Xml::parse(&xml).filter(|x| x.els.first().is_some_and(|r| r.after == x.els.len())).map(|x| x.tag(0).to_string()) {
                        let mut new = set_attr(&tag, "table:end-cell-address", Some(&ods_chart::address(&wb.sheets[*i].name, p)));
                        for (k, v) in [("table:end-x", off.0), ("table:end-y", off.1)] {
                            new = set_attr(&new, k, Some(&ods::inch(v)));
                        }
                        xml = xml.replacen(&tag, &new, 1);
                    }
                }
                let key = if f.fixed { String::new() } else { ref_name(f.at) };
                wb.sheets[*i].extras.drawn.entry(key).or_default().push_str(&xml);
            }
            let mut p = keep::parts(&crate::doc::plain(&wb, format)?).ok_or_else(fail)?;
            for (part, end, more) in [("content.xml", "</office:automatic-styles>", &made.own), ("styles.xml", "</office:styles>", &made.named)] {
                let s = p.get(part).and_then(|d| std::str::from_utf8(d).ok()).ok_or_else(fail)?;
                let s = declare(&s.replacen(end, &format!("{more}{end}"), 1)).ok_or_else(fail)?;
                p.insert(part.into(), s.into_bytes());
            }
            p.extend(made.parts);
            for (name, mime) in &made.types {
                ods::listed(&mut p, name, mime).map_err(|w| w.0.to_string())?;
            }
            Ok((keep::write_package(&p).ok_or_else(fail)?, made.lost))
        }
        Format::Csv => Ok((crate::doc::plain(wb, format)?, Vec::new())),
    }
}

/// An anchor around an object, which goes between the two texts.
fn anchor(f: &Float, from: (Pos, (f32, f32)), to: (Pos, (f32, f32)), size: (f32, f32)) -> (String, &'static str) {
    let emu = |v: f32| (f64::from(v) * PX).round().max(0.0) as i64;
    let corner = |name: &str, (p, off): (Pos, (f32, f32))| format!("<xdr:{name}><xdr:col>{}</xdr:col><xdr:colOff>{}</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>{}</xdr:rowOff></xdr:{name}>", p.col, emu(off.0), p.row - 1, emu(off.1));
    if f.to.is_some() || f.fixed {
        let how = if f.fixed { " editAs=\"absolute\"" } else { "" };
        (format!("<xdr:twoCellAnchor{how}>{}{}", corner("from", from), corner("to", to)), "</xdr:twoCellAnchor>")
    } else {
        (format!("<xdr:oneCellAnchor>{}<xdr:ext cx=\"{}\" cy=\"{}\"/>", corner("from", from), emu(size.0), emu(size.1)), "</xdr:oneCellAnchor>")
    }
}

/// What of a picture or shape is not the same in another workbook: for tests.
#[cfg(test)]
pub fn same((a, s, all): (&Float, &Sheet, &Floats), (b, t, other): (&Float, &Sheet, &Floats)) -> Option<String> {
    if a.fixed != b.fixed || a.to.is_some() != b.to.is_some() {
        return Some(format!("how it is anchored: {a:?} now {b:?}"));
    }
    // The same place can be told from more than one cell.
    let place = |f: &Float, s: &Sheet| {
        let (c, r) = (Lines::new(ods_chart::COL).with(&Lines::cols_of(s)), Lines::new(ods_chart::ROW).with(&Lines::rows_of(s, &s.hidden_rows)));
        [c.start(f.at.col) + f.area[0], r.start(f.at.row.max(1) - 1) + f.area[1], f.area[2], f.area[3]]
    };
    if place(a, s).iter().zip(place(b, t)).any(|(x, y)| (x - y).abs() > 1.5 + x.abs() / 1000.0) {
        return Some(format!("where it is: {a:?} now {b:?}"));
    }
    floats::told((all, a.id), (other, b.id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{full, load, read as read_book, Format};
    use lite_calc_core::workbook::Chart;

    const SHAPES: &str = r#"<table:shapes><draw:custom-shape draw:style-name="gr1" svg:x="2.5in" svg:y="2.6in" svg:width="1in" svg:height="0.5in"><text:p>Over the sheet</text:p><draw:enhanced-geometry svg:viewBox="0 0 21600 21600" draw:type="rectangle" draw:enhanced-path="M 0 0 L 21600 0 21600 21600 0 21600 0 0 Z N"/></draw:custom-shape></table:shapes>"#;
    const IN_CELL: &str = r#"<draw:custom-shape draw:style-name="gr1" table:end-cell-address="Sheet1.C4" table:end-x="0.5in" table:end-y="0.1in" svg:x="0.25in" svg:y="0.05in" svg:width="2in" svg:height="0.6in"><text:p>In a cell</text:p><draw:enhanced-geometry svg:viewBox="0 0 21600 21600" draw:type="rectangle" draw:enhanced-path="M 0 0 L 21600 0 21600 21600 0 21600 0 0 Z N"/></draw:custom-shape>"#;

    fn sample() -> Vec<u8> {
        let mut wb = Workbook::default();
        let s = &mut wb.sheets[0];
        s.cells.insert("A1".into(), "1".into());
        s.cells.insert("A2".into(), "2".into());
        s.charts.push(Chart { id: "c".into(), range: "A1:A2".into(), anchor: "F9".into(), ..Default::default() });
        s.extras.drawn.insert("B2".into(), IN_CELL.into());
        s.extras.drawn.insert(String::new(), SHAPES.trim_start_matches("<table:shapes>").trim_end_matches("</table:shapes>").into());
        let mut p = keep::parts(&crate::doc::plain(&wb, Format::Ods).unwrap()).unwrap();
        let style = r##"<style:style style:name="gr1" style:family="graphic"><style:graphic-properties draw:fill="solid" draw:fill-color="#ff8800" draw:stroke="none"/></style:style></office:automatic-styles>"##;
        let c = String::from_utf8(p["content.xml"].clone()).unwrap().replacen("</office:automatic-styles>", style, 1);
        p.insert("content.xml".into(), declare(&c).unwrap().into_bytes());
        keep::write_package(&p).unwrap()
    }

    #[test]
    fn shapes_go_from_one_format_to_the_other_and_back() {
        let l = load("a.ods", sample()).unwrap();
        let all = l.floats.unwrap();
        let s = &l.wb.sheets[0];
        assert_eq!((s.charts.len(), s.charts[0].anchor.as_str(), s.extras.floats.len()), (1, "F9", 2));
        let (over, within) = (&s.extras.floats[0], &s.extras.floats[1]);
        assert!(over.fixed && over.at == Pos { row: 9, col: 2 }, "{over:?}");
        assert!((over.area[0] - 20.0).abs() < 0.5 && (over.area[1] - 9.6).abs() < 0.5, "{over:?}");
        assert_eq!((within.at, within.to.map(|t| t.0)), (Pos { row: 2, col: 1 }, Some(Pos { row: 4, col: 2 })));
        assert!((within.area[2] - 192.0).abs() < 0.5, "{within:?}");
        // Out to .xlsx and back from there.
        let mut from = (l.wb.clone(), all);
        for format in [Format::Xlsx, Format::Ods] {
            let bytes = full(&from.0, Some(&from.1), format).unwrap();
            let l = load(&format!("b.{}", format.ext()), bytes).unwrap();
            let again = l.floats.unwrap();
            assert_eq!(l.wb.sheets[0].charts[0].anchor, "F9");
            for (a, b) in from.0.sheets[0].extras.floats.iter().zip(&l.wb.sheets[0].extras.floats) {
                assert_eq!(same((a, &from.0.sheets[0], &from.1), (b, &l.wb.sheets[0], &again)), None, "{format:?}");
            }
            from = (l.wb, again);
        }
    }

    #[test]
    fn a_shape_grows_with_its_cells_and_hides_with_them() {
        let mut l = load("a.ods", sample()).unwrap();
        let s = &mut l.wb.sheets[0];
        let f = s.extras.floats[1].clone();
        let was = f.now(s, &BTreeSet::new()).unwrap();
        s.col_widths.insert("1".into(), 310);
        let now = f.now(s, &BTreeSet::new()).unwrap();
        assert!(now[2] > was[2] * 1.9 && now[3] == was[3], "{was:?} {now:?}");
        s.hidden_cols.extend([1, 2]);
        assert_eq!(f.now(s, &BTreeSet::new()), None);
        // A change of the workbook keeps them.
        assert_eq!(read_book(&full(&l.wb, l.floats.as_ref(), Format::Xlsx).unwrap(), Format::Xlsx).unwrap().sheets[0].cells["A2"], "2");
    }

    #[test]
    fn cells_are_found_by_the_sizes_of_the_file() {
        let x = Xml::parse(r#"<c><office:automatic-styles><style:style style:name="c" style:family="table-column"><style:table-column-properties style:column-width="1in"/></style:style><style:style style:name="r" style:family="table-row"><style:table-row-properties style:row-height="0.25in"/></style:style></office:automatic-styles><office:spreadsheet><table:table><table:table-column table:style-name="c" table:number-columns-repeated="3"/><table:table-row table:style-name="r" table:number-rows-repeated="100"><table:table-cell/></table:table-row></table:table></office:spreadsheet></c>"#).unwrap();
        let geo = Geo::of(&x, tables(&x)[0], &sizes(&x));
        assert_eq!(geo.cell(100.0, 245.0), (Pos { row: 11, col: 1 }, (4.0, 5.0)));
        assert_eq!(geo.corner(Pos { row: 11, col: 1 }), (96.0, 240.0));
        let mut s = Sheet::default();
        s.row_heights.insert("2".into(), 48);
        assert_eq!(geo.now(&s).corner(Pos { row: 11, col: 1 }), (96.0, 264.0));
    }
}
