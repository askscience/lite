//! What a sheet has on its cells besides values and looks: notes, links, and what may be
//! typed in them. They are read, shown, and written into the other format.

pub(crate) mod ods;
pub mod sparks;
pub(crate) mod xlsx;

use std::collections::{BTreeMap, BTreeSet};

use crate::engine::{self, parse_range, Key, Pos, Value};
use crate::eval;
use crate::functions;
use crate::ods_chart::{self, Lines};
use crate::rules::{compare, corner, Is};
use crate::workbook::{split_sheet, Sheet, Workbook, MAX_CELL_VALUE_LEN};

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Note {
    pub author: String,
    /// As the file has it: `2024-05-01T10:00:00`.
    pub date: String,
    pub text: String,
    /// It shows without being pointed at.
    pub shown: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub from: Pos,
    pub to: Pos,
    /// A web address, a file, or `#Sheet!A1` for a place in the workbook.
    pub target: String,
    pub tip: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Whole,
    Decimal,
    Date,
    Time,
    /// How many letters a text has.
    Length,
}

/// What a cell takes.
#[derive(Debug, Clone, PartialEq)]
pub enum What {
    Any,
    Number(Kind, Is, Vec<String>),
    List(Vec<String>),
    /// What a formula comes to, mostly some cells.
    From(String),
    /// Whatever makes this true.
    Formula(String),
}

/// What happens with something else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alert {
    Stop,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Check {
    pub ranges: Vec<(Pos, Pos)>,
    /// The cell its formulas are written for.
    pub base: Pos,
    pub what: What,
    pub blank: bool,
    /// The cell offers the list.
    pub arrow: bool,
    /// Nothing happens when `None`.
    pub alert: Option<Alert>,
    /// Title and text of what is said then, and of what is said before.
    pub error: (String, String),
    pub hint: (String, String),
}

/// A picture or a shape over the cells. What it is, only the app knows.
#[derive(Debug, Clone, PartialEq)]
pub struct Float {
    pub id: usize,
    /// The cell it is anchored to, and its box from the corner of that, in pixels.
    pub at: Pos,
    pub area: [f32; 4],
    /// The cell its other corner is in and where in it, for one that grows with the cells.
    pub to: Option<(Pos, (f32, f32))>,
    /// What there was between the two when it had this size.
    pub span: (f32, f32),
    /// It is on the sheet, wherever the cells go.
    pub fixed: bool,
}

impl Default for Float {
    fn default() -> Float {
        Float { id: 0, at: Pos { row: 1, col: 0 }, area: [0.0; 4], to: None, span: (0.0, 0.0), fixed: false }
    }
}

impl Float {
    /// From its corner to the other one, by the cells they are in.
    pub fn reach(&self, s: &Sheet, hidden: &BTreeSet<u32>) -> (f32, f32) {
        let Some((to, off)) = self.to else { return (0.0, 0.0) };
        let (c, r) = (Lines::new(ods_chart::COL).with(&Lines::cols_of(s)), Lines::new(ods_chart::ROW).with(&Lines::rows_of(s, hidden)));
        let (row, end) = (self.at.row.max(1) - 1, to.row.max(1) - 1);
        // No further into a cell than it goes.
        let along = |l: &Lines, a: u32, x: f32, b: u32, y: f32| l.start(b) + y.min(l.size(b)) - l.start(a) - x.min(l.size(a));
        (along(&c, self.at.col, self.area[0], to.col, off.0).max(0.0), along(&r, row, self.area[1], end, off.1).max(0.0))
    }

    /// Notes how far apart its corners are in the file, where some rows may be hidden.
    pub fn measure(&mut self, s: &Sheet) {
        let (seen, all) = (self.reach(s, &s.hidden_rows), self.reach(s, &BTreeSet::new()));
        let one = |seen: f32, all: f32| if seen > 0.5 { seen } else { all };
        self.span = (one(seen.0, all.0), one(seen.1, all.1));
    }

    /// Its box as the cells are now; `None` when they are all hidden.
    pub fn now(&self, s: &Sheet, hidden: &BTreeSet<u32>) -> Option<[f32; 4]> {
        let mut b = self.area;
        if self.to.is_some() {
            let now = self.reach(s, hidden);
            for (i, (was, now)) in [(self.span.0, now.0), (self.span.1, now.1)].into_iter().enumerate() {
                if was > 0.5 {
                    if now < 0.5 {
                        return None;
                    }
                    b[i + 2] *= now / was;
                }
            }
        }
        Some(b)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Extras {
    pub notes: BTreeMap<String, Note>,
    pub links: Vec<Link>,
    pub checks: Vec<Check>,
    pub floats: Vec<Float>,
    pub sparks: Vec<sparks::Sparks>,
    /// Shapes as an .ods has them, for the cells to be written with them; those without a
    /// cell are over the sheet.
    pub drawn: BTreeMap<String, String>,
}

fn holds(r: &(Pos, Pos), p: Pos) -> bool {
    (r.0.row..=r.1.row).contains(&p.row) && (r.0.col..=r.1.col).contains(&p.col)
}

impl Extras {
    pub fn is_empty(&self) -> bool {
        self.notes.is_empty() && self.links.is_empty() && self.checks.is_empty() && self.sparks.is_empty()
    }

    /// Whether a cell has a sparkline.
    pub fn spark(&self, p: Pos) -> bool {
        self.sparks.iter().any(|s| s.list.iter().any(|l| l.0 == p))
    }

    pub fn link(&self, p: Pos) -> Option<&Link> {
        self.links.iter().find(|l| holds(&(l.from, l.to), p))
    }

    pub fn check(&self, p: Pos) -> Option<&Check> {
        self.checks.iter().find(|c| c.ranges.iter().any(|r| holds(r, p)))
    }

    /// Links to places and formulas after the sheet `old` was renamed, or deleted.
    pub fn follow(&mut self, old: &str, new: Option<&str>) {
        self.sparks.iter_mut().for_each(|s| s.follow(old, new));
        for l in self.links.iter_mut().filter(|l| l.target.starts_with('#')) {
            let f = engine::rename_sheet_in_formula(&format!("={}", &l.target[1..]), old, new);
            l.target = format!("#{}", &f[1..]);
        }
        for c in &mut self.checks {
            for f in c.what.formulas() {
                *f = engine::rename_sheet_in_formula(f, old, new);
            }
        }
    }
}

impl What {
    pub(crate) fn formulas(&mut self) -> Vec<&mut String> {
        match self {
            What::Number(_, _, f) => f.iter_mut().collect(),
            What::From(f) | What::Formula(f) => vec![f],
            What::Any | What::List(_) => Vec::new(),
        }
    }
}

impl Check {
    /// A formula of it as a cell has it.
    fn at(&self, f: &str, p: Pos) -> String {
        engine::shift_formula(f, i64::from(p.row) - i64::from(self.base.row), i64::from(p.col) - i64::from(self.base.col))
    }

    /// The same with formulas written for the upper left corner.
    fn cornered(&self) -> Check {
        let mut c = self.clone();
        c.base = corner(&c.ranges);
        for f in c.what.formulas() {
            *f = self.at(f, c.base);
        }
        c
    }

    pub fn lists(&self) -> bool {
        matches!(self.what, What::List(_) | What::From(_))
    }
}

/// The sheet and the cells a formula is, when it is nothing but cells or a name for them.
fn cells_of(wb: &Workbook, si: usize, f: &str) -> Option<(usize, Pos, Pos)> {
    let body = f.strip_prefix('=')?.trim();
    let named = wb.names.iter().find(|n| n.name.eq_ignore_ascii_case(body) && n.sheet.as_ref().is_none_or(|s| *s == wb.sheets[si].name));
    let (on, range) = split_sheet(named.map_or(body, |n| n.body.trim()));
    let s = match on {
        Some(n) => wb.sheets.iter().position(|s| s.name.eq_ignore_ascii_case(&n))?,
        None => si,
    };
    let (a, b) = parse_range(&range.replace('$', ""), engine::MAX_ROWS)?;
    Some((s, a, b))
}

/// The cells a link inside the workbook leads to (its target after the `#`).
pub fn place(wb: &Workbook, si: usize, target: &str) -> Option<(usize, Pos, Pos)> {
    cells_of(wb, si, &format!("={target}"))
}

/// One thing a list offers: its value, and the cell it is in.
pub type Choice = (Value, Option<(usize, String)>);

/// What the list of a cell offers.
pub fn choices(wb: &Workbook, values: &[BTreeMap<String, Value>], si: usize, p: Pos) -> Vec<Choice> {
    const MOST: usize = 5000;
    let Some(c) = wb.sheets.get(si).and_then(|s| s.extras.check(p)) else { return Vec::new() };
    match &c.what {
        What::List(l) => l.iter().map(|t| (engine::parse_value(t), None)).collect(),
        What::From(f) => {
            let f = c.at(f, p);
            if let Some((s, a, b)) = cells_of(wb, si, &f) {
                let (hi, right) = wb.sheets[s].used_extent();
                let all = (a.row..=b.row.min(hi)).flat_map(|row| (a.col..=b.col.min(right.saturating_sub(1))).map(move |col| engine::ref_name(Pos { row, col })));
                return all.filter_map(|k| Some((values.get(s)?.get(&k)?.clone(), Some((s, k))))).filter(|v| v.0 != Value::Empty).take(MOST).collect();
            }
            eval::with_values(wb, values, None, |ev| ev.work_out_all(&f[1..], Key::at(si as u16, p), MOST)).into_iter().filter(|v| *v != Value::Empty).map(|v| (v, None)).collect()
        }
        _ => Vec::new(),
    }
}

/// Whether a cell takes what is typed in it. Emptying it is always right, and a formula is
/// not looked into.
pub fn takes(wb: &Workbook, values: &[BTreeMap<String, Value>], si: usize, p: Pos, raw: &str) -> bool {
    let Some(c) = wb.sheets.get(si).and_then(|s| s.extras.check(p)) else { return true };
    if raw.trim().is_empty() || raw.trim_start().starts_with('=') {
        return true;
    }
    crate::numfmt::since_1904(wb.date1904);
    let v = engine::parse_value(raw);
    let work = |wb: &Workbook, values: &[BTreeMap<String, Value>], f: &str| {
        let f = c.at(f, p);
        eval::with_values(wb, values, None, |ev| ev.work_out(&f[1..], Key::at(si as u16, p)))
    };
    match &c.what {
        What::Any => true,
        What::Number(kind, is, f) => {
            let v = match (kind, &v) {
                (Kind::Length, v) => Value::Number(v.to_text().chars().count() as f64),
                (_, Value::Number(_)) => v,
                _ => return false,
            };
            let whole = matches!(&v, Value::Number(n) if n.fract() == 0.0);
            let with: Vec<Value> = f.iter().map(|f| work(wb, values, f)).collect();
            // Against a cell with nothing in it everything is right.
            (*kind != Kind::Whole || whole) && (with.iter().any(|w| matches!(w, Value::Error(_))) || compare(*is, &v, &with))
        }
        What::List(_) | What::From(_) => {
            let list = choices(wb, values, si, p);
            let same = |a: &Value| *a == v || a.to_text().to_lowercase() == v.to_text().to_lowercase();
            list.is_empty() || list.iter().any(|c| same(&c.0))
        }
        What::Formula(f) => {
            let (mut wb, mut values) = (wb.clone(), values.to_vec());
            let key = engine::ref_name(p);
            wb.sheets[si].cells.insert(key.clone(), raw.to_string());
            if let Some(m) = values.get_mut(si) {
                m.insert(key, v);
            }
            functions::truth(&work(&wb, &values, f)).unwrap_or(false)
        }
    }
}

/// A text of a file, as long as a cell may be.
fn short(s: &str) -> String {
    s.chars().take(MAX_CELL_VALUE_LEN).collect()
}

/// How it is said that a sheet has these, to the AI.
pub fn to_json(s: &Sheet) -> Option<serde_json::Value> {
    use serde_json::json;
    let range = |a: &Pos, b: &Pos| if a == b { engine::ref_name(*a) } else { format!("{}:{}", engine::ref_name(*a), engine::ref_name(*b)) };
    let mut m = serde_json::Map::new();
    if !s.extras.notes.is_empty() {
        m.insert("notes".into(), s.extras.notes.iter().map(|(k, n)| (k.clone(), if n.author.is_empty() { json!(n.text) } else { json!({ "author": n.author, "text": n.text }) })).collect::<serde_json::Map<_, _>>().into());
    }
    if !s.extras.links.is_empty() {
        m.insert("links".into(), s.extras.links.iter().map(|l| (range(&l.from, &l.to), json!(l.target))).collect::<serde_json::Map<_, _>>().into());
    }
    let list: Vec<_> = s
        .extras
        .checks
        .iter()
        .filter(|c| c.what != What::Any)
        .map(|c| {
            let what = match &c.what {
                What::Any => json!(null),
                What::List(l) => json!({ "list": l }),
                What::From(f) => json!({ "list": f }),
                What::Formula(f) => json!({ "formula": f }),
                What::Number(k, is, f) => json!({ "kind": format!("{k:?}").to_lowercase(), "is": format!("{is:?}").to_lowercase(), "than": f }),
            };
            json!({ "ranges": c.ranges.iter().map(|r| range(&r.0, &r.1)).collect::<Vec<_>>(), "takes": what })
        })
        .collect();
    if !list.is_empty() {
        m.insert("validation".into(), list.into());
    }
    (!m.is_empty()).then(|| m.into())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn sample() -> Workbook {
        let mut wb = Workbook::default();
        let at = |row, col| Pos { row, col };
        let s = &mut wb.sheets[0];
        for (k, v) in [("A1", "a page"), ("A2", "red"), ("A3", "green"), ("B1", "3"), ("C1", "7"), ("C2", "a place")] {
            s.cells.insert(k.into(), v.into());
        }
        s.extras.notes.insert("A1".into(), Note { author: "Ada".into(), date: String::new(), text: "two  lines\nof <text>".into(), shown: false });
        s.extras.notes.insert("D9".into(), Note { text: "on an empty cell".into(), shown: true, ..Default::default() });
        s.extras.links = vec![
            Link { from: at(1, 0), to: at(1, 0), target: "https://example.org/?a=1&b=2".into(), tip: "there".into() },
            Link { from: at(2, 2), to: at(2, 2), target: "#Sheet1!B1".into(), tip: String::new() },
        ];
        let check = |a, b, what| Check { ranges: vec![(a, b)], base: a, what, blank: true, arrow: true, alert: Some(Alert::Stop), error: ("No".into(), "Not that one".into()), hint: (String::new(), String::new()) };
        s.extras.checks = vec![
            check(at(1, 1), at(3, 1), What::Number(Kind::Whole, Is::Between, vec!["=1".into(), "=$C$1".into()])),
            check(at(5, 0), at(9, 0), What::From("=$A$2:$A$3".into())),
            Check { hint: ("Yes".into(), "or no".into()), alert: Some(Alert::Warning), ..check(at(2, 3), at(1_048_576, 3), What::List(vec!["yes".into(), "no never".into()])) },
            check(at(5, 1), at(5, 1), What::Formula("=B5>B1".into())),
            check(at(6, 1), at(6, 1), What::Number(Kind::Length, Is::AtMost, vec!["=4".into()])),
            Check { alert: None, blank: false, error: Default::default(), ..check(at(7, 1), at(7, 2), What::Number(Kind::Decimal, Is::More, vec!["=B$1".into()])) },
        ];
        wb
    }

    #[test]
    fn cells_take_what_they_are_told_to() {
        let wb = sample();
        let v = wb.evaluate();
        let ok = |k: &str, raw: &str| takes(&wb, &v, 0, engine::parse_ref(k).unwrap(), raw);
        for (k, yes, no) in [("B2", "7", "8"), ("B3", "", "2.5"), ("A5", "Red", "blue"), ("D70000", "yes", "maybe"), ("B5", "4", "2"), ("B6", "four", "fives"), ("C7", "8", "word"), ("A1", "whatever", "")] {
            assert!(ok(k, yes), "{k} {yes}");
            assert!(no.is_empty() || !ok(k, no), "{k} {no}");
        }
        assert_eq!(choices(&wb, &v, 0, Pos { row: 6, col: 0 }).len(), 2);
        assert_eq!(choices(&wb, &v, 0, Pos { row: 6, col: 3 })[1].0, Value::Text("no never".into()));
        assert_eq!(place(&wb, 0, "Sheet1!$B$1:C2"), Some((0, Pos { row: 1, col: 1 }, Pos { row: 2, col: 2 })));
        assert_eq!(place(&wb, 0, "Gone!B1"), None);
    }

    #[test]
    fn they_follow_a_sheet() {
        let mut wb = sample();
        wb.sheets[0].extras.follow("Sheet1", Some("My data"));
        assert_eq!(wb.sheets[0].extras.links[1].target, "#'My data'!B1");
        wb.sheets[0].extras.follow("My data", None);
        assert_eq!(wb.sheets[0].extras.links[1].target, "##REF!");
    }
}
