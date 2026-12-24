//! Saving a workbook into the file it came from: the workbook as opened (`base`) is
//! compared with the one now, and only what differs is written, in place, into the
//! file's own XML. Everything this app does not know (merged cells, conditional
//! formats, pivot tables, macros, themes, printer settings) stays as it was, byte for
//! byte. The result is read back and compared before it is used.

pub mod ods;
pub mod xlsx;

use std::collections::{BTreeMap, BTreeSet, HashMap};

use lite_calc_core::engine::{self, Value};
use lite_calc_core::workbook::{Chart, Sheet, Workbook};
use lite_calc_core::{ods_io, xlsx as xl};
use lite_office::keep;

use crate::doc::{read, Format};

pub type Parts = BTreeMap<String, Vec<u8>>;

/// Why a change could not be placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Why(pub &'static str);

/// Row (from 1) and column (from 0).
pub type Cell = (u32, u32);

/// The cells of a sheet that differ.
#[derive(Default)]
pub struct Changes {
    pub content: BTreeSet<Cell>,
    pub look: BTreeSet<Cell>,
    /// Formulas that are the same and come out as something else now.
    pub value: BTreeSet<Cell>,
}

impl Changes {
    pub fn all(&self) -> BTreeSet<Cell> {
        self.content.iter().chain(&self.look).chain(&self.value).copied().collect()
    }
}

/// `file`, which was read as `base`, with what makes it `now`; and the workbook the new
/// file reads as. `None`: nothing differs.
pub fn save(file: &[u8], base: &Workbook, now: &Workbook, format: Format) -> Result<Option<(Vec<u8>, Workbook)>, Why> {
    if base == now && base.sheets.iter().zip(&now.sheets).all(|(a, b)| a.origin.id == b.origin.id) {
        return Ok(None);
    }
    let parts = keep::parts(file).ok_or(Why("no package"))?;
    let (was, values) = (base.evaluate(), now.evaluate());
    let base = followed(base, now);
    let out = match format {
        Format::Xlsx => xlsx::save(parts, &base, now, &was, &values)?,
        _ => ods::save(parts, &base, now, &was, &values)?,
    };
    let old = keep::parts(file).ok_or(Why("no package"))?;
    if let Some(n) = out.iter().find(|(n, b)| (n.ends_with(".xml") || n.ends_with(".rels")) && old.get(*n) != Some(b) && !b.is_empty() && !xl::reads(b)) {
        trace(&format!("not well-formed: {}", n.0));
        return Err(Why("a part that does not read"));
    }
    drop(old);
    let bytes = keep::rewrite(file, &out).ok_or(Why("no package"))?;
    let mut back = read(&bytes, format).ok_or(Why("not readable"))?;
    unseen(&mut back, &base, now);
    match differs(&back, now, &values, format) {
        Some(w) => {
            trace(&format!("read back: {w}"));
            Err(Why("something else when read back"))
        }
        None => Ok(Some((bytes, back))),
    }
}

/// `base` with its formulas after the sheets that `now` renamed or dropped: those are
/// changed in the file by name, not written again.
fn followed(base: &Workbook, now: &Workbook) -> Workbook {
    let mut b = base.clone();
    for s in &base.sheets {
        let new = now.sheets.iter().find(|n| n.origin.id == s.origin.id).map(|n| n.name.as_str());
        if new == Some(s.name.as_str()) {
            continue;
        }
        b.sheets.iter_mut().for_each(|t| t.follow(&s.name, new));
        b.charts_follow(&s.name, new);
    }
    b
}

pub fn trace(s: &str) {
    if std::env::var_os("LITE_SPLICE_TRACE").is_some() {
        eprintln!("splice: {s}");
    }
}

/// Which sheet of `base` a sheet of `now` is, and whether it is a copy of it.
pub fn source(base: &Workbook, s: &Sheet) -> Option<(usize, bool)> {
    let find = |id: u64| (id != 0).then(|| base.sheets.iter().position(|b| b.origin.id == id)).flatten();
    find(s.origin.id).map(|i| (i, false)).or_else(|| find(s.origin.of).map(|i| (i, true)))
}

/// The charts that were in `old` and are in `new`, as pairs of places; `copy`: `new` is a
/// copy of that sheet.
pub fn charts(old: &[Chart], new: &[Chart], copy: bool) -> HashMap<usize, usize> {
    let mut out = HashMap::new();
    for (j, c) in new.iter().enumerate() {
        let id = if copy { c.origin.of } else { c.origin.id };
        if let Some(i) = old.iter().position(|o| id != 0 && o.origin.id == id) {
            out.insert(j, i);
        }
    }
    out
}

/// A cell's address, over the whole of what the formats allow.
pub fn address(s: &str) -> Option<Cell> {
    let s = s.replace('$', "");
    let n = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    if n == 0 || n > 3 {
        return None;
    }
    let col = s[..n].bytes().fold(0u32, |a, b| a * 26 + u32::from(b.to_ascii_uppercase() - b'A' + 1)) - 1;
    s[n..].parse::<u32>().ok().filter(|r| *r > 0).map(|r| (r, col))
}

pub fn name(c: Cell) -> String {
    format!("{}{}", engine::col_name(c.1), c.0)
}

pub fn changes(a: &Sheet, b: &Sheet, was: &BTreeMap<String, Value>, now: &BTreeMap<String, Value>) -> Changes {
    let mut c = Changes::default();
    for k in a.cells.keys().chain(b.cells.keys()) {
        if a.cells.get(k) != b.cells.get(k) {
            c.content.extend(address(k));
        } else if was.get(k) != now.get(k) {
            c.value.extend(address(k));
        }
    }
    for k in a.formats.keys().chain(b.formats.keys()) {
        if a.look(k) != b.look(k) {
            c.look.extend(address(k));
        }
    }
    // A look for the whole cell wins over that of its letters.
    for k in a.rich.keys().chain(b.rich.keys()) {
        if a.letters(k) != b.letters(k) {
            c.content.extend(address(k));
        }
    }
    // A number typed as `10%` brings its format.
    for k in c.content.clone() {
        let n = name(k);
        if b.look(&n).is_none_or(|f| f.num.is_none()) && b.cells.get(&n).is_some_and(|r| xl::implied_format(r).is_some()) {
            c.look.insert(k);
        }
    }
    c
}

/// A cell's text as the file will give it back.
fn settled(raw: &str, format: Format) -> String {
    if raw.trim_start().starts_with('=') {
        return if format == Format::Xlsx { xl::formula_in(&xl::formula_out(raw)) } else { ods_io::from_openformula(&ods_io::to_openformula(raw)) };
    }
    match engine::parse_value(raw) {
        Value::Number(n) => engine::format_number(n),
        Value::Bool(b) => if b { "TRUE" } else { "FALSE" }.into(),
        Value::Text(s) => xl::text_cell(&s),
        Value::Error(e) if format == Format::Ods => format!("={}", e.code()),
        Value::Error(e) => e.code().into(),
        Value::Empty => String::new(),
    }
}

/// Drops from `back` what the file has had all along and `now` never showed: a row that was
/// one of a long run of empty ones has its own height once something is in it.
fn unseen(back: &mut Workbook, base: &Workbook, now: &Workbook) {
    for (s, n) in back.sheets.iter_mut().zip(&now.sheets) {
        let old = source(base, n).map(|f| &base.sheets[f.0]);
        // A column that comes or goes has a width there.
        s.col_widths.retain(|k, _| {
            let gone = |s: &Sheet| k.parse().is_ok_and(|c: u32| s.hidden_cols.contains(&c));
            n.col_widths.contains_key(k) || !old.is_some_and(|o| !o.col_widths.contains_key(k) && gone(o) != gone(n))
        });
        s.row_heights.retain(|k, _| n.row_heights.contains_key(k) || old.is_some_and(|o| o.row_heights.contains_key(k)));
    }
}

/// What of `now` the file does not give back.
fn differs(back: &Workbook, now: &Workbook, values: &[BTreeMap<String, Value>], format: Format) -> Option<String> {
    let names = |w: &Workbook| w.sheets.iter().map(|s| s.name.clone()).collect::<Vec<_>>();
    if names(back) != names(now) {
        return Some(format!("sheets {:?}", names(back)));
    }
    for ((a, b), values) in back.sheets.iter().zip(&now.sheets).zip(values) {
        let (has, mut want) = (a.hidden_to(b.rows), b.hidden_to(a.rows));
        let missing = !want.is_subset(&has);
        want.extend(lite_calc_core::workbook::hidden_rows(b, values));
        if a.hidden_cols != b.hidden_cols || missing || !has.is_subset(&want) || a.hidden_rest.is_some() != b.hidden_rest.is_some() {
            return Some(format!("{}: hidden {:?} {:?} for {:?} {:?}", b.name, a.hidden_rows, a.hidden_cols, b.hidden_rows, b.hidden_cols));
        }
        let filled = lite_calc_core::eval::filled(&b.cells, Some(&b.arrays.0));
        for k in a.cells.keys().chain(b.cells.keys()) {
            // What an array formula fills has its value of now.
            let blank = || values.get(k).is_none_or(|v| v.to_text().is_empty());
            if filled.contains_key(k.as_str()) && a.cells.get(k).map_or_else(blank, |v| !v.starts_with('=') || v.starts_with("=#")) {
                continue;
            }
            let (x, y) = (a.cells.get(k).map_or("", String::as_str), b.cells.get(k).map_or("", String::as_str));
            // A formula that would damage the file is text in it.
            let told = format == Format::Xlsx && y.trim_start().starts_with('=') && x.strip_prefix('\'') == Some(y);
            if x != y && !told && x != settled(y, format) && format_free(x) != format_free(&settled(y, format)) {
                return Some(format!("{}!{k}: {x:?} for {y:?}", b.name));
            }
        }
        for k in a.formats.keys().chain(b.formats.keys()) {
            let (x, y) = (a.look(k), b.look(k));
            if x == y && (y.is_some_and(|f| f.num.is_some()) || b.cells.get(k).is_none_or(|r| xl::implied_format(r).is_none())) {
                continue;
            }
            let (x, mut y) = (a.look(k).cloned().unwrap_or_default(), b.look(k).cloned().unwrap_or_default());
            if y.num.is_none() {
                y.num = b.cells.get(k).and_then(|r| xl::implied_format(r));
            }
            if x != y && !same_look(&x, &y) {
                return Some(format!("{}!{k}: {x:?} for {y:?}", b.name));
            }
        }
        if let Some(k) = a.rich.keys().chain(b.rich.keys()).find(|k| a.letters(k) != b.letters(k)) {
            return Some(format!("{}!{k}: letters {:?} for {:?}", b.name, a.letters(k), b.letters(k)));
        }
        if a.rules.len() != b.rules.len() {
            return Some(format!("{}: {} conditional formats for {}", b.name, a.rules.len(), b.rules.len()));
        }
        if a.extras.sparks != b.extras.sparks {
            return Some(format!("{}: sparklines {:?} now {:?}", b.name, a.extras.sparks, b.extras.sparks));
        }
        if a.extras.notes.len() != b.extras.notes.len() || a.extras.checks.len() != b.extras.checks.len() {
            return Some(format!("{}: {} notes, {} checks for {}, {}", b.name, a.extras.notes.len(), a.extras.checks.len(), b.extras.notes.len(), b.extras.checks.len()));
        }
        if a.freeze != b.freeze {
            return Some(format!("{}: {:?}", b.name, a.freeze));
        }
        if a.filter != b.filter && !same_filter(a, b, values) {
            return Some(format!("{}: {:?} for {:?}", b.name, a.filter, b.filter));
        }
        let near = |x: &BTreeMap<String, u32>, y: &BTreeMap<String, u32>| x.keys().chain(y.keys()).all(|k| x.get(k).zip(y.get(k)).is_some_and(|(x, y)| x.abs_diff(*y) <= 1));
        if !near(&a.col_widths, &b.col_widths) || !near(&a.row_heights, &b.row_heights) {
            return Some(format!("{}: sizes {:?} {:?} for {:?} {:?}", b.name, a.col_widths, a.row_heights, b.col_widths, b.row_heights));
        }
        let mut left: Vec<&Chart> = a.charts.iter().collect();
        for c in &b.charts {
            let Some(i) = left.iter().position(|x| x.kind == c.kind && x.title == c.title && (x.source.eq_ignore_ascii_case(&c.source) && used(x, a) == used(c, b) || lines(x).is_some_and(|l| Some(l) == lines(c)))) else { return Some(format!("{}: chart {c:?} in {left:?}", b.name)) };
            left.remove(i);
        }
        if !left.is_empty() {
            return Some(format!("{}: {} charts too many", b.name, left.len()));
        }
    }
    None
}

/// The cells of each line of a chart, where the file says them line by line.
fn lines(c: &Chart) -> Option<Vec<[Option<&lite_calc_core::chart::Cells>; 3]>> {
    Some(c.look()?.lines.iter().map(|l| [l.name.as_ref(), l.places.as_ref(), l.numbers.as_ref()]).collect())
}

/// The cells a chart takes its names and numbers from.
fn used(c: &Chart, s: &Sheet) -> Option<(u32, u32, u32, u32)> {
    let r = xl::chart_refs(c, s.rows)?;
    let all = r.categories.into_iter().chain(r.series.iter().map(|s| s.1)).chain(r.series.iter().filter_map(|s| s.0.map(|n| (n, n))));
    all.fold(None, |b: Option<(u32, u32, u32, u32)>, (lo, hi)| {
        let b = b.unwrap_or((lo.row, lo.col, hi.row, hi.col));
        Some((b.0.min(lo.row), b.1.min(lo.col), b.2.max(hi.row), b.3.max(hi.col)))
    })
}

/// Without the spaces and dollar signs an engine may write its own way.
fn format_free(s: &str) -> String {
    if s.starts_with('=') { s.chars().filter(|c| !c.is_whitespace() && *c != '@').collect::<String>().to_uppercase() } else { s.to_string() }
}

/// Number formats have several ways to say one thing.
fn same_look(a: &lite_calc_core::workbook::CellFormat, b: &lite_calc_core::workbook::CellFormat) -> bool {
    let code = |f: &lite_calc_core::workbook::CellFormat| f.num.as_ref().filter(|n| n.kind != "general").map(|n| n.code());
    let rest = |f: &lite_calc_core::workbook::CellFormat| lite_calc_core::workbook::CellFormat { num: None, ..f.clone() };
    // A code may be written another way: what it makes in the file tells.
    let style = |f: &lite_calc_core::workbook::CellFormat| f.num.as_ref().filter(|n| n.kind != "general").map(|n| lite_calc_core::ods_io::OdsStyles::data_xml("n", n));
    rest(a) == rest(b) && (code(a) == code(b) || style(a) == style(b))
}

fn same_filter(a: &Sheet, b: &Sheet, values: &BTreeMap<String, Value>) -> bool {
    let (Some(x), Some(y)) = (&a.filter, &b.filter) else { return false };
    let range = |r: &str, s: &Sheet| engine::parse_range(r, s.rows);
    let live = |f: &lite_calc_core::workbook::Filter| f.columns.iter().filter(|c| c.1.values.is_some() || c.1.condition.is_some()).map(|c| (c.0.clone(), c.1.clone())).collect::<Vec<_>>();
    // A value no row has any more is not looked for.
    let some = |col: &str, v: &String| {
        let (Some((lo, hi)), Some(col)) = (range(&y.range, b), lite_calc_core::workbook::col_index(col)) else { return false };
        (lo.row + 1..=hi.row).any(|row| lite_calc_core::workbook::filter_text(values.get(&engine::ref_name(engine::Pos { row, col }))) == *v)
    };
    // Values that show the same are one in the file.
    let alike = |(p, q): (&(String, _), &(String, _))| {
        let (c, d): (&lite_calc_core::workbook::FilterCol, &lite_calc_core::workbook::FilterCol) = (&p.1, &q.1);
        let held = match (&c.values, &d.values) {
            (Some(c), Some(d)) => d.iter().all(|v| c.contains(v) || !some(&q.0, v)),
            (c, d) => c.is_none() && d.is_none(),
        };
        p.0 == q.0 && held && c.condition == d.condition && c.second == d.second
    };
    let (p, q) = (live(x), live(y));
    range(&x.range, a) == range(&y.range, b) && p.len() == q.len() && p.iter().zip(&q).all(alike)
}
