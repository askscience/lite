//! What the widgets of a board ([`crate::face`]) tell about the table at hand: its header,
//! its columns of numbers and what they come to, and what it would come to with other
//! numbers.

use std::collections::{BTreeMap, HashMap, HashSet};

use lite_calc_core::engine::{parse_ref, Pos, Value};
use lite_calc_core::xlsx;
use lite_ui::grid::Block;
use lite_ui::i18n;

use crate::doc::{key, Doc};

/// A column of numbers: what they come to, without the header and the row of totals.
#[derive(Clone, Debug, PartialEq)]
pub struct Column {
    pub at: usize,
    pub name: String,
    pub sum: f64,
    pub many: usize,
    /// Some of its numbers are typed, not worked out.
    pub typed: bool,
}

/// A moment that has a name and no numbers yet, after others that have them.
#[derive(Clone, Debug, PartialEq)]
pub struct Gap {
    pub name: String,
    /// Its cells, each with the three before it that say what it may be, and what that is.
    pub cells: Vec<GapCell>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct GapCell {
    pub at: (usize, usize),
    /// The nearest one: it has the look of the number.
    pub like: (usize, usize),
    pub formula: String,
    pub value: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Facts {
    /// The document as it was: its revision, the sheet, how many rows do not show.
    pub key: (u64, usize, usize),
    pub table: Block,
    /// The first row names the columns, the last one has their totals.
    pub head: bool,
    pub foot: bool,
    /// The last column has the totals of the rows.
    pub side: bool,
    /// The column that names the rows.
    pub label: Option<usize>,
    pub columns: Vec<Column>,
    /// The names of the columns, or those of the rows, are moments one after the other.
    pub across: bool,
    pub down: bool,
    /// What the whole table comes to: read at every drawing, worked out once.
    pub all: f64,
}

impl Gap {
    /// Nothing may be written in these cells; `back` is the way to the ones before.
    fn of(d: &Doc, name: String, at: impl Iterator<Item = (usize, usize)>, back: (usize, usize)) -> Option<Gap> {
        let mut cells = Vec::new();
        for (r, c) in at {
            if !d.raw(r, c).is_empty() {
                return None;
            }
            let from = |n: usize| (r - back.0 * n, c - back.1 * n);
            let v: Vec<f64> = (1..=3).map(from).filter_map(|(r, c)| if let Some(Value::Number(n)) = d.value(r, c) { Some(*n) } else { None }).collect();
            if v.len() == 3 {
                let (a, b) = (from(3), from(1));
                cells.push(GapCell { at: (r, c), like: b, formula: format!("=AVERAGE({}:{})", key(a.0, a.1), key(b.0, b.1)), value: v.iter().sum::<f64>() / 3.0 });
            }
        }
        (!cells.is_empty()).then_some(Gap { name, cells })
    }
}

fn is_sum(raw: &str) -> bool {
    raw.trim_start().starts_with('=') && raw.to_ascii_uppercase().contains("SUM(")
}

/// The cells around (r, c) that hold something, without a gap.
fn around(full: &HashSet<(usize, usize)>, (r, c): (usize, usize)) -> Block {
    let mut b = Block { r0: r, c0: c, r1: r, c1: c };
    loop {
        let was = b;
        let row = |b: &Block, r: usize| (b.c0.saturating_sub(1)..=b.c1 + 1).any(|c| full.contains(&(r, c)));
        while b.r0 > 0 && row(&b, b.r0 - 1) {
            b.r0 -= 1;
        }
        while row(&b, b.r1 + 1) {
            b.r1 += 1;
        }
        let col = |b: &Block, c: usize| (b.r0.saturating_sub(1)..=b.r1 + 1).any(|r| full.contains(&(r, c)));
        while b.c0 > 0 && col(&b, b.c0 - 1) {
            b.c0 -= 1;
        }
        while col(&b, b.c1 + 1) {
            b.c1 += 1;
        }
        if b == was {
            return b;
        }
    }
}

/// Whether `s` is a month, a day of the week, a quarter or a year.
pub fn is_time(s: &str) -> bool {
    let s = s.trim().to_lowercase();
    if s.len() == 4 && s.parse::<u32>().is_ok_and(|y| (1900..2100).contains(&y)) {
        return true;
    }
    let word = s.trim_end_matches(|c: char| c.is_ascii_digit() || matches!(c, ' ' | '.' | '/' | '-' | '\''));
    if word == "q" && s.len() == 2 {
        return true;
    }
    !word.is_empty() && ["months", "monthsShort", "weekdays", "weekdaysShort"].iter().any(|k| i18n::tn("lite.office", k).split(',').any(|n| n.trim().trim_end_matches('.').to_lowercase() == word))
}

fn in_time<'a>(names: impl Iterator<Item = &'a str>) -> bool {
    let v: Vec<bool> = names.take(24).map(is_time).collect();
    let n = v.iter().filter(|t| **t).count();
    n >= 2 && n * 3 >= v.len() * 2
}

impl Facts {
    /// Before anything was read.
    pub fn none() -> Facts {
        Facts { key: (u64::MAX, 0, 0), ..Facts::default() }
    }

    /// Those of the table around `at`; of the first one when that cell stands alone.
    pub fn of(d: &Doc, at: (usize, usize), hidden: &std::collections::BTreeSet<u32>) -> Facts {
        let key_now = (d.rev(), d.wb.active, hidden.len());
        let sheet = d.sheet();
        let full: HashSet<(usize, usize)> = sheet.cells.iter().filter(|c| !c.1.is_empty()).filter_map(|c| parse_ref(c.0)).map(|p| (p.row as usize - 1, p.col as usize)).collect();
        let mut t = around(&full, at);
        if t.is_cell() {
            let Some(first) = full.iter().min().copied() else { return Facts { key: key_now, table: t, ..Facts::default() } };
            t = around(&full, first);
        }
        // A side that only the empty cell pressed reaches is none.
        while t.c0 < t.c1 && !(t.r0..=t.r1).any(|r| full.contains(&(r, t.c0))) {
            t.c0 += 1;
        }
        while t.c0 < t.c1 && !(t.r0..=t.r1).any(|r| full.contains(&(r, t.c1))) {
            t.c1 -= 1;
        }
        while t.r0 < t.r1 && !(t.c0..=t.c1).any(|c| full.contains(&(t.r0, c))) {
            t.r0 += 1;
        }
        while t.r0 < t.r1 && !(t.c0..=t.c1).any(|c| full.contains(&(t.r1, c))) {
            t.r1 -= 1;
        }
        // Read once: a table of thousands of rows is asked for its cells many times over.
        let value: HashMap<(usize, usize), &Value> = d.values[d.wb.active].iter().filter_map(|(k, v)| parse_ref(k).map(|p| ((p.row as usize - 1, p.col as usize), v))).filter(|v| t.contains(v.0 .0, v.0 .1)).collect();
        let number = |r: usize, c: usize| if let Some(Value::Number(n)) = value.get(&(r, c)) { Some(*n) } else { None };
        let words = |r: usize, c: usize| matches!(value.get(&(r, c)), Some(Value::Text(s)) if !s.is_empty());
        let rows = || (t.r0 + 1..=t.r1).filter(|r| !hidden.contains(&(*r as u32 + 1)));
        let nums: Vec<usize> = (t.c0..=t.c1).filter(|c| (t.r0 + 1..=t.r1).any(|r| number(r, *c).is_some()) && (t.r0 + 1..=t.r1).filter(|r| words(*r, *c)).count() * 2 < t.r1 - t.r0 + 1).collect();
        let year = |r: usize, c: usize| number(r, c).is_some_and(|n| (1900.0..2100.0).contains(&n) && n.fract() == 0.0);
        let bare = |c: usize| number(t.r0, c).is_none();
        let head = !nums.is_empty() && nums.iter().all(|c| bare(*c) || year(t.r0, *c)) && ((t.c0..=t.c1).any(|c| words(t.r0, c)) || nums.iter().all(|c| year(t.r0, *c)));
        let first = t.r0 + usize::from(head);
        let raw = |r: usize, c: usize| d.raw(r, c);
        let foot = t.r1 > first + 1 && !nums.is_empty() && nums.iter().all(|c| raw(t.r1, *c).starts_with('=')) && nums.iter().any(|c| is_sum(raw(t.r1, *c)) && !is_sum(raw(t.r1 - 1, *c)));
        let last = t.r1 - usize::from(foot);
        let side = nums.len() > 2 && nums.last().is_some_and(|c| is_sum(raw(first, *c))) && nums[..nums.len() - 1].iter().any(|c| !raw(first, *c).starts_with('='));
        let label = (t.c0..=t.c1).find(|c| !nums.contains(c) && (first..=last).any(|r| words(r, *c)));
        let columns: Vec<Column> = nums
            .iter()
            .map(|&c| {
                let (mut sum, mut many, mut typed) = (0.0, 0, false);
                for r in rows().filter(|r| (first..=last).contains(r)).chain((!head).then_some(t.r0)) {
                    if let Some(n) = number(r, c) {
                        sum += n;
                        many += 1;
                        typed |= !raw(r, c).starts_with('=');
                    }
                }
                // A year is no number of a thousand and more.
                let own = match number(t.r0, c).filter(|_| year(t.r0, c)) {
                    _ if !head => String::new(),
                    Some(n) => n.to_string(),
                    None => d.text(d.wb.active, &key(t.r0, c)),
                };
                let name = if own.is_empty() { i18n::tf("plugin.calc.sort.column", &[("column", &lite_calc_core::engine::col_name(c as u32))]) } else { own };
                Column { at: c, name, sum, many, typed }
            })
            .collect();
        let across = in_time(columns.iter().map(|c| c.name.as_str()));
        let names: Vec<String> = label.map(|c| (first..=last).take(24).map(|r| d.text(d.wb.active, &key(r, c))).collect()).unwrap_or_default();
        let mut f = Facts { key: key_now, table: t, head, foot, side, label, columns, across, down: in_time(names.iter().map(String::as_str)), all: 0.0 };
        f.all = f.whole(&d.values[d.wb.active]);
        f
    }

    pub fn first(&self) -> usize {
        self.table.r0 + usize::from(self.head)
    }

    /// The last row that is no total.
    pub fn last(&self) -> usize {
        self.table.r1 - usize::from(self.foot)
    }

    /// The column of numbers looked at: the one of the cell, else the last.
    pub fn column(&self, c: usize) -> Option<&Column> {
        self.columns.iter().find(|x| x.at == c).or(self.columns.last())
    }

    /// The first moment without numbers, when the three before it have theirs: what it may
    /// come to is their average.
    pub fn gap(&self, d: &Doc) -> Option<Gap> {
        let t = self.table;
        // A year is a number, too: as it was written, without marks between its digits.
        let named = |r: usize, c: usize| if matches!(d.value(r, c), Some(Value::Number(_))) && is_time(d.raw(r, c)) { d.raw(r, c).to_string() } else { d.text(d.wb.active, &key(r, c)) };
        let time = |r: usize, c: usize| Some(named(r, c)).filter(|s| is_time(s));
        let lines = self.first()..=self.last();
        if self.head && lines.clone().count() > 0 {
            for c in t.c0 + 3..=t.c1 {
                let Some(name) = time(t.r0, c).filter(|_| (1..=3).all(|n| time(t.r0, c - n).is_some())) else { continue };
                if let Some(g) = Gap::of(d, name, lines.clone().map(|r| (r, c)), (0, 1)) {
                    return Some(g);
                }
            }
        }
        let l = self.label?;
        (self.first() + 3..=self.last()).find_map(|r| {
            let name = time(r, l).filter(|_| (1..=3).all(|n| time(r - n, l).is_some()))?;
            Gap::of(d, name, (t.c0..=t.c1).filter(|c| *c != l).map(|c| (r, c)), (1, 0))
        })
    }

    /// The columns whose numbers can be tried.
    pub fn tried(&self) -> impl Iterator<Item = &Column> {
        self.columns.iter().filter(|c| c.typed && !(self.side && Some(c.at) == self.columns.last().map(|l| l.at)))
    }

    /// Where a filter goes: the header and the rows, the totals stay.
    pub fn filtered(&self) -> (Pos, Pos) {
        let t = self.table;
        (Pos { row: t.r0 as u32 + 1, col: t.c0 as u32 }, Pos { row: self.last() as u32 + 1, col: t.c1 as u32 })
    }

    /// What the whole table comes to, by the totals it has.
    pub fn whole(&self, values: &BTreeMap<String, Value>) -> f64 {
        let n = |r: usize, c: usize| if let Some(Value::Number(n)) = values.get(&key(r, c)) { *n } else { 0.0 };
        let col = |c: usize| if self.foot { n(self.table.r1, c) } else { (self.first()..=self.last()).map(|r| n(r, c)).sum() };
        match self.columns.last().filter(|_| self.side) {
            Some(c) => col(c.at),
            None => self.columns.iter().map(|c| col(c.at)).sum(),
        }
    }

    /// The typed numbers with each column `c` by `what[c]` percent more.
    pub fn changed(&self, d: &Doc, what: &BTreeMap<usize, i32>) -> Vec<(usize, usize, f64)> {
        let mut out = Vec::new();
        for (&c, &by) in what.iter().filter(|w| *w.1 != 0) {
            for r in self.first()..=self.last() {
                if let (Some(Value::Number(n)), false) = (d.value(r, c), d.raw(r, c).starts_with('=')) {
                    out.push((r, c, (n * (1.0 + f64::from(by) / 100.0) * 100.0).round() / 100.0));
                }
            }
        }
        out
    }

    /// What the table would come to with those numbers.
    pub fn outcome(&self, d: &Doc, what: &BTreeMap<usize, i32>) -> f64 {
        if !d.wb.sheets.iter().any(|s| s.cells.values().any(|c| c.starts_with('='))) {
            // Nothing is worked out from these numbers: the difference is all there is to know.
            return self.all + self.changed(d, what).iter().map(|(r, c, n)| n - if let Some(Value::Number(was)) = d.value(*r, *c) { *was } else { 0.0 }).sum::<f64>();
        }
        let mut wb = d.wb.clone();
        let i = wb.active;
        for (r, c, n) in self.changed(d, what) {
            wb.sheets[i].cells.insert(key(r, c), xlsx::value_text(&Value::Number(n)));
        }
        wb.settle().get(i).map_or(0.0, |v| self.whole(v))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use lite_calc_core::workbook::{Sheet, Workbook};

    fn doc(rows: &[&[&str]]) -> Doc {
        let mut s = Sheet::named("One");
        for (r, row) in rows.iter().enumerate() {
            for (c, v) in row.iter().enumerate().filter(|v| !v.1.is_empty()) {
                s.cells.insert(key(r, c), v.to_string());
            }
        }
        Doc::new(Workbook { sheets: vec![s], ..Default::default() }, "", lite_calc_core::locale::Locale::of("en", "TRUE", "FALSE"))
    }

    #[test]
    fn a_month_without_numbers_waits_for_a_decision() {
        i18n::load("calc", include_str!("../i18n/en.json"));
        lite_office::load_strings();
        let d = doc(&[&["", "2021", "2022", "2023", "2024"], &["Rent", "10", "20", "30", ""], &["Food", "1", "1", "4", ""], &["New", "", "", "7", ""]]);
        let f = Facts::of(&d, (1, 1), &Default::default());
        let g = f.gap(&d).unwrap();
        assert_eq!((g.name.as_str(), g.cells.len()), ("2024", 2));
        assert_eq!((g.cells[1].at, g.cells[1].formula.as_str(), g.cells[1].value), ((2, 4), "=AVERAGE(B3:D3)", 2.0));
        // The rows are the moments, one is without.
        let d = doc(&[&["Year", "Rent"], &["2021", "10"], &["2022", "20"], &["2023", "30"], &["2024", ""]]);
        let f = Facts { label: Some(0), ..Facts::of(&d, (1, 1), &Default::default()) };
        assert_eq!(f.gap(&d).unwrap().cells[0].formula, "=AVERAGE(B2:B4)");
        // Something is written, or there are too few before it.
        let d = doc(&[&["", "2021", "2022", "2023", "2024"], &["Rent", "10", "20", "30", "5"], &["Food", "1", "1", "4", ""]]);
        assert_eq!(Facts::of(&d, (1, 1), &Default::default()).gap(&d), None);
        let d = doc(&[&["", "2023", "2024"], &["Rent", "10", ""]]);
        assert_eq!(Facts::of(&d, (1, 1), &Default::default()).gap(&d), None);
    }

    #[test]
    fn a_table_tells_its_totals() {
        let d = doc(&[&["", "2024", "2025", "Total"], &["Rent", "10", "20", "=SUM(B2:C2)"], &["Food", "5", "6", "=SUM(B3:C3)"], &["All", "=SUM(B2:B3)", "=SUM(C2:C3)", "=SUM(D2:D3)"]]);
        let f = Facts::of(&d, (1, 1), &Default::default());
        assert!(f.head && f.foot && f.side && f.across && !f.down, "{f:?}");
        assert_eq!(f.label, Some(0));
        assert_eq!(f.columns.iter().map(|c| c.sum).collect::<Vec<_>>(), [15.0, 26.0, 41.0]);
        assert_eq!(f.whole(&d.values[0]), 41.0);
        assert_eq!(f.tried().map(|c| c.at).collect::<Vec<_>>(), [1, 2]);
        // Ten percent more in 2025.
        assert_eq!(f.outcome(&d, &BTreeMap::from([(2, 10)])), 43.6);
        assert_eq!(f.last(), 2);
        // A cell beside nothing: the first table of the sheet.
        assert_eq!(Facts::of(&d, (30, 9), &Default::default()).table, f.table);
        // A row that does not show does not count.
        assert_eq!(Facts::of(&d, (1, 1), &[2].into()).columns[0].sum, 5.0);
    }

    #[test]
    fn an_empty_sheet_and_words_have_none() {
        let f = Facts::of(&doc(&[]), (0, 0), &Default::default());
        assert!(f.columns.is_empty() && f.tried().next().is_none());
        assert!(Facts::of(&doc(&[&["a", "b"], &["c", "d"]]), (0, 0), &Default::default()).columns.is_empty());
        // Numbers without a header.
        let f = Facts::of(&doc(&[&["1", "2"], &["3", "4"]]), (0, 0), &Default::default());
        assert!(!f.head);
        assert_eq!(f.columns.iter().map(|c| c.sum).collect::<Vec<_>>(), [4.0, 6.0]);
    }
}
