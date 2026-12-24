//! Working out a workbook: what every cell comes to.
//!
//! Cells are kept by sheet and column, sorted by row, so a range is read without a look
//! at the cells that are not there (`A:N` costs what is in it). A formula is worked out
//! when something asks for it, after the ones it reads, with a stack of its own and not
//! the machine's: a chain of 10,000 never recurses, and one that comes back to itself is
//! `#CIRC!`, with everything that reads it. Ranges are read once for all the formulas
//! that share them, and looked up in by an index from the third time on.

use std::cell::{Cell, OnceCell, RefCell};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use crate::engine::{formula_pieces, parse_ref, parse_value, ref_name, ErrorKind, Expr, Key, Piece, Pos, Scope, Value, MAX_COLS, MAX_ROWS};
use crate::functions;

/// A name the workbook gives to cells, a value or a formula.
#[derive(Debug, Clone, PartialEq)]
pub struct Name {
    pub name: String,
    /// The sheet it is known on; everywhere when `None`.
    pub sheet: Option<String>,
    /// What it stands for, without `=`.
    pub body: String,
    /// The cell its references without `$` are written from: used elsewhere they are as far
    /// from there.
    pub base: Pos,
}

impl Name {
    /// A name whose references are written from A1.
    pub fn new(name: &str, sheet: Option<String>, body: String) -> Name {
        Name { name: name.into(), sheet, body, base: Pos { row: 1, col: 0 } }
    }
}

/// Formulas that read themselves are worked out again and again from what they were, when
/// the file asks for it.
#[derive(Debug, Clone, Default)]
pub struct Round {
    pub times: u32,
    /// It ends when no number changes by more.
    pub change: f64,
    /// What the formulas last came to, by sheet and cell.
    pub last: HashMap<(usize, String), Value>,
}

impl PartialEq for Round {
    fn eq(&self, o: &Round) -> bool {
        self.times == o.times && self.change == o.change
    }
}

/// A table of a sheet, for formulas like `SUM(Sales[Price])`.
#[derive(Debug, Clone, PartialEq)]
pub struct Table {
    pub name: String,
    pub sheet: String,
    /// All of it, with the headings and the totals.
    pub area: (crate::engine::Pos, crate::engine::Pos),
    pub head: bool,
    pub total: bool,
    /// Its own filter hides some of its rows.
    pub filtered: bool,
    pub columns: Vec<String>,
    /// How its cells look where they say nothing themselves.
    pub style: Option<std::sync::Arc<crate::banding::Style>>,
}

/// What the file says a formula comes to that this engine cannot read: it stands while
/// the cells it reads are what they were.
#[derive(Debug, Clone, PartialEq)]
pub struct Kept {
    pub raw: String,
    pub value: Value,
    /// The cells it read, as a number, once they are known.
    pub seen: Option<u64>,
}

/// An array formula that fills several cells: the others hold what it came to.
#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    /// The formula in the first cell, and what it was changed to since.
    pub raw: Vec<String>,
    pub rows: u32,
    pub cols: u32,
    /// The other cells and what they hold.
    pub held: Vec<(String, String)>,
}

pub struct Input<'a> {
    pub name: &'a str,
    pub cells: &'a BTreeMap<String, String>,
    /// By their first cell.
    pub arrays: Option<&'a BTreeMap<String, Area>>,
    pub kept: Option<&'a BTreeMap<String, Kept>>,
    /// Rows a filter hides, for `SUBTOTAL`.
    pub hidden: Option<&'a BTreeSet<u32>>,
    /// Rows hidden by hand.
    pub concealed: Option<&'a BTreeSet<u32>>,
    /// The digits after the point that numbers of a cell are cut to, when the workbook
    /// counts with what it shows.
    pub digits: Option<&'a dyn Fn(&str) -> Option<i32>>,
}

impl<'a> Input<'a> {
    pub fn new(name: &'a str, cells: &'a BTreeMap<String, String>) -> Input<'a> {
        Input { name, cells, arrays: None, kept: None, hidden: None, concealed: None, digits: None }
    }
}

pub struct Output {
    pub values: Vec<BTreeMap<String, Value>>,
    /// What the formulas with a kept value read: sheet, cell, number.
    pub seen: Vec<(usize, String, u64)>,
    /// Formulas read themselves, and were worked out again and again.
    pub rounds: bool,
}

pub(crate) static EMPTY: Value = Value::Empty;
pub(crate) static NOT_ONE: Value = Value::Error(ErrorKind::Value);
const NONE: u32 = u32::MAX;
/// Biggest range read cell by cell, in cells that may hold something.
const MAX_GRID: usize = 8_000_000;
/// How deep formulas asked for on the way (`INDIRECT`) go.
const MAX_NEST: u32 = 24;

struct Fx<'a> {
    key: Key,
    src: &'a str,
    slot: u32,
    busy: Cell<bool>,
    kept: Option<&'a Kept>,
    /// An array formula, and whether it fills other cells too.
    array: Option<bool>,
    /// One of the cells an array formula fills: which formula, which row and column of it.
    part: Option<(Key, usize, usize)>,
    digits: Option<i32>,
}

/// The cells array formulas fill, of those still as the file has them: their formula's
/// cell, their row and column in it.
pub fn filled<'a>(cells: &BTreeMap<String, String>, arrays: Option<&'a BTreeMap<String, Area>>) -> HashMap<&'a str, (crate::engine::Pos, usize, usize)> {
    let mut out = HashMap::new();
    for (first, a) in arrays.into_iter().flatten().filter(|(k, a)| cells.get(*k).is_some_and(|r| a.raw.contains(r))) {
        let Some(p) = parse_ref(first) else { continue };
        for (k, raw) in &a.held {
            if let Some(q) = parse_ref(k).filter(|q| q.row >= p.row && q.col >= p.col && cells.get(k) == Some(raw)) {
                out.insert(k.as_str(), (p, (q.row - p.row) as usize, (q.col - p.col) as usize));
            }
        }
    }
    out
}

/// The cells of the workbook: a place for each value, filled once.
pub struct Cells<'a> {
    /// By sheet: the columns that hold something, each with its rows and their places.
    sheets: Vec<Vec<(u32, Vec<(u32, u32)>)>>,
    slots: Vec<OnceCell<Value>>,
    of: Vec<u32>,
    fx: Vec<Fx<'a>>,
    /// By place, what the cells were, when formulas may read themselves.
    was: Option<Vec<Value>>,
    /// The last cell of what an array formula fills, by its own.
    ends: HashMap<Key, Key>,
}

impl<'a> Cells<'a> {
    fn new(input: &[Input<'a>]) -> Cells<'a> {
        let mut c = Cells { sheets: Vec::new(), slots: Vec::new(), of: Vec::new(), fx: Vec::new(), was: None, ends: HashMap::new() };
        for (si, s) in input.iter().enumerate() {
            let mut cols: BTreeMap<u32, Vec<(u32, u32)>> = BTreeMap::new();
            let filled = filled(s.cells, s.arrays);
            for (k, a) in s.arrays.into_iter().flatten().filter(|(k, a)| s.cells.get(*k).is_some_and(|r| a.raw.contains(r))) {
                if let Some(p) = parse_ref(k) {
                    c.ends.insert(Key::at(si as u16, p), Key { sheet: si as u16, row: p.row + a.rows.max(1) - 1, col: p.col + a.cols.max(1) - 1 });
                }
            }
            for (name, raw) in s.cells {
                let Some(p) = parse_ref(name) else { continue };
                let slot = c.slots.len() as u32;
                let text = raw.trim();
                if let Some((first, r, k)) = filled.get(name.as_str()) {
                    c.of.push(c.fx.len() as u32);
                    c.fx.push(Fx { key: Key::at(si as u16, p), src: raw, slot, busy: Cell::new(false), kept: None, array: None, part: Some((Key::at(si as u16, *first), *r, *k)), digits: None });
                    c.slots.push(OnceCell::new());
                } else if let Some(src) = text.strip_prefix('=') {
                    c.of.push(c.fx.len() as u32);
                    let kept = s.kept.and_then(|k| k.get(name)).filter(|k| k.raw == *raw);
                    let array = s.arrays.and_then(|a| a.get(name)).filter(|a| a.raw.contains(raw)).map(|a| !a.held.is_empty());
                    let digits = s.digits.and_then(|d| d(name));
                    c.fx.push(Fx { key: Key::at(si as u16, p), src, slot, busy: Cell::new(false), kept, array, part: None, digits });
                    c.slots.push(OnceCell::new());
                } else {
                    c.of.push(NONE);
                    let v = match (parse_value(raw), s.digits) {
                        (Value::Number(n), Some(d)) => Value::Number(d(name).map_or(n, |d| functions::round(n, f64::from(d), "ROUND"))),
                        (v, _) => v,
                    };
                    c.slots.push(OnceCell::from(v));
                }
                cols.entry(p.col).or_default().push((p.row, slot));
            }
            c.sheets.push(
                cols.into_iter()
                    .map(|(k, mut v)| {
                        v.sort_unstable();
                        (k, v)
                    })
                    .collect(),
            );
        }
        c
    }

    /// What a place holds; while it is worked out, what it held before.
    fn held(&self, slot: u32) -> &Value {
        self.slots[slot as usize].get().or_else(|| self.was.as_ref()?.get(slot as usize)).unwrap_or(&EMPTY)
    }

    fn slot(&self, k: Key) -> Option<u32> {
        let cols = self.sheets.get(k.sheet as usize)?;
        let rows = &cols[cols.binary_search_by_key(&k.col, |c| c.0).ok()?].1;
        rows.binary_search_by_key(&k.row, |r| r.0).ok().map(|i| rows[i].1)
    }

    /// The columns of a range that hold something, with the rows of it that do.
    fn within(&self, a: Key, b: Key) -> impl Iterator<Item = (u32, &[(u32, u32)])> + '_ {
        let cols = self.sheets.get(a.sheet as usize).map_or(&[][..], Vec::as_slice);
        let from = cols.partition_point(|c| c.0 < a.col);
        cols[from..].iter().take_while(move |c| c.0 <= b.col).map(move |(c, rows)| {
            let (x, y) = (rows.partition_point(|r| r.0 < a.row), rows.partition_point(|r| r.0 <= b.row));
            (*c, &rows[x..y])
        })
    }
}

/// How a value is looked up.
#[derive(PartialEq, Eq, Hash)]
pub(crate) enum Look {
    Num(u64),
    Text(String),
    Bool(bool),
}

impl Look {
    pub(crate) fn of(v: &Value) -> Option<Look> {
        Some(match v {
            Value::Number(n) => Look::Num(crate::engine::clean(*n).to_bits()),
            Value::Text(s) => Look::Text(s.to_lowercase()),
            Value::Bool(b) => Look::Bool(*b),
            _ => return None,
        })
    }
}

enum Vals<'s> {
    Seen(Vec<&'s Value>),
    Own(Vec<Value>),
}

/// The values of a range, or of a list worked out from one, row by row. It may be bigger
/// than what is held: the rest is empty.
pub struct Grid<'s> {
    pub rows: usize,
    pub cols: usize,
    /// The part held.
    pub used: (usize, usize),
    vals: Vals<'s>,
    /// The cells it is, when it is some.
    pub from: Option<(Key, Key)>,
    asked: Cell<u32>,
    index: OnceCell<HashMap<Look, Vec<u32>>>,
}

impl<'s> Grid<'s> {
    pub fn own(rows: usize, cols: usize, vals: Vec<Value>) -> Grid<'s> {
        debug_assert_eq!(rows * cols, vals.len());
        Grid { rows, cols, used: (rows, cols), vals: Vals::Own(vals), from: None, asked: Cell::new(0), index: OnceCell::new() }
    }

    pub fn size(&self) -> usize {
        self.rows * self.cols
    }

    pub fn held(&self) -> usize {
        self.used.0 * self.used.1
    }

    /// The `i`th value held.
    pub fn at(&self, i: usize) -> &Value {
        match &self.vals {
            Vals::Seen(v) => v.get(i).copied().unwrap_or(&EMPTY),
            Vals::Own(v) => v.get(i).unwrap_or(&EMPTY),
        }
    }

    /// `None` outside.
    pub fn get(&self, r: usize, c: usize) -> Option<&Value> {
        if r >= self.rows || c >= self.cols {
            None
        } else if r >= self.used.0 || c >= self.used.1 {
            Some(&EMPTY)
        } else {
            Some(self.at(r * self.used.1 + c))
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Value> + '_ {
        (0..self.held()).map(|i| self.at(i))
    }

    /// The first row or column with it, and all of them: where `key` is. `None`: it has to
    /// be looked for.
    pub(crate) fn find(&self, key: &Look) -> Option<&[u32]> {
        if self.held() < 24 {
            return None;
        }
        let n = self.asked.get();
        self.asked.set(n.saturating_add(1));
        if n < 2 {
            return None;
        }
        let index = self.index.get_or_init(|| {
            let mut m: HashMap<Look, Vec<u32>> = HashMap::new();
            for (i, v) in self.iter().enumerate() {
                if let Some(k) = Look::of(v) {
                    m.entry(k).or_default().push(i as u32);
                }
            }
            m
        });
        Some(index.get(key).map_or(&[], Vec::as_slice))
    }
}

/// What an argument is.
pub enum Arg<'s> {
    /// `IF(a,,b)`: nothing was written.
    Missing,
    Val(Value),
    /// One cell: text in it is not a number written into the call.
    Cell(&'s Value, Key),
    Range(Rc<Grid<'s>>),
}

impl<'s> Arg<'s> {
    /// As one value; a range of several is none.
    pub fn one(&self) -> &Value {
        match self {
            Arg::Missing => &EMPTY,
            Arg::Val(v) => v,
            Arg::Cell(v, _) => v,
            Arg::Range(g) if g.size() == 1 => g.get(0, 0).unwrap_or(&EMPTY),
            Arg::Range(_) => &NOT_ONE,
        }
    }

    pub fn several(&self) -> Option<&Rc<Grid<'s>>> {
        match self {
            Arg::Range(g) if g.size() != 1 => Some(g),
            _ => None,
        }
    }

    pub fn grid(&self) -> Rc<Grid<'s>> {
        match self {
            Arg::Range(g) => g.clone(),
            Arg::Cell(v, k) => Rc::new(Grid { from: Some((*k, *k)), vals: Vals::Seen(vec![v]), ..Grid::own(1, 1, vec![Value::Empty]) }),
            a => Rc::new(Grid::own(1, 1, vec![a.one().clone()])),
        }
    }

    pub fn each(&self, f: &mut dyn FnMut(&Value)) {
        match self {
            Arg::Range(g) => g.iter().for_each(f),
            a => f(a.one()),
        }
    }
}

impl From<Value> for Arg<'_> {
    fn from(v: Value) -> Self {
        Arg::Val(v)
    }
}

struct Frame {
    fx: u32,
    expr: Result<Rc<Expr>, ErrorKind>,
    refs: Vec<(Key, Key)>,
    /// The range looked at, the column in it, the row in that.
    at: (usize, usize, usize),
    round: bool,
}

pub struct Eval<'s> {
    c: &'s Cells<'s>,
    scope: &'s Scope<'s>,
    hidden: Vec<Option<&'s BTreeSet<u32>>>,
    concealed: Vec<Option<&'s BTreeSet<u32>>>,
    grids: RefCell<HashMap<(Key, Key), Rc<Grid<'s>>>>,
    held: Cell<usize>,
    /// Ranges whose formulas are all worked out, and whether one of them goes round.
    done: RefCell<HashMap<(Key, Key), bool>>,
    nest: Cell<u32>,
    /// The cell worked out, and how many calls deep.
    pub at: Cell<Key>,
    pub deep: Cell<u32>,
    pub now: f64,
    dice: Cell<u64>,
    seen: RefCell<Vec<(usize, String, u64)>>,
    /// What array formulas that fill several cells came to.
    lists: RefCell<HashMap<Key, Rc<Grid<'s>>>>,
    /// A formula came back to itself.
    round: Cell<bool>,
}

/// Every cell a formula reads: single ones and ranges.
pub(crate) fn collect(e: &Expr, out: &mut Vec<(Key, Key)>) {
    match e {
        Expr::Ref(p) => out.push((*p, *p)),
        Expr::Range(a, b) => out.push(square(*a, *b)),
        Expr::Neg(x) | Expr::Percent(x) | Expr::One(x) => collect(x, out),
        Expr::Bin(_, a, b) | Expr::Span(a, b) | Expr::Shared(a, b) => {
            collect(a, out);
            collect(b, out);
        }
        Expr::Areas(v) => v.iter().for_each(|x| collect(x, out)),
        Expr::Call(name, args) => {
            // These ask where cells are, not what is in them.
            let place = |i: usize| i == 0 && matches!(name.as_str(), "ROW" | "COLUMN" | "ROWS" | "COLUMNS" | "OFFSET" | "ISFORMULA") || crate::more::asks_place(name, args, i);
            args.iter().enumerate().filter(|(i, a)| !(matches!(a, Expr::Ref(_) | Expr::Range(..)) && place(*i))).for_each(|(_, a)| collect(a, out));
        }
        _ => {}
    }
}

/// Its upper left and lower right cell.
pub(crate) fn square(a: Key, b: Key) -> (Key, Key) {
    (Key { sheet: a.sheet, row: a.row.min(b.row), col: a.col.min(b.col) }, Key { sheet: a.sheet, row: a.row.max(b.row), col: a.col.max(b.col) })
}

/// The cells two squares share.
pub(crate) fn overlap(x: (Key, Key), y: (Key, Key)) -> Option<(Key, Key)> {
    let a = Key { row: x.0.row.max(y.0.row), col: x.0.col.max(y.0.col), ..x.0 };
    let b = Key { row: x.1.row.min(y.1.row), col: x.1.col.min(y.1.col), ..x.0 };
    (x.0.sheet == y.0.sheet && a.row <= b.row && a.col <= b.col).then_some((a, b))
}

/// Whether this engine knows all that is in a formula.
pub(crate) fn known(e: &Expr) -> bool {
    match e {
        Expr::Error(ErrorKind::Name) | Expr::Gone => false,
        Expr::Neg(x) | Expr::Percent(x) | Expr::One(x) => known(x),
        Expr::Bin(_, a, b) | Expr::Span(a, b) | Expr::Shared(a, b) => known(a) && known(b),
        // Those that take several as one had them each; the rest is worked out elsewhere.
        Expr::Areas(_) => false,
        Expr::Call(n, args) if n == "AREAS" && matches!(args[..], [Expr::Areas(_)]) => true,
        Expr::Call(n, args) => functions::knows(n) && crate::more::answers(n, args) && args.iter().all(known),
        _ => true,
    }
}

impl<'s> Eval<'s> {
    /// A number from 0 to 1 that nobody expects.
    pub fn roll(&self) -> f64 {
        let mut x = self.dice.get();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.dice.set(x);
        (x >> 11) as f64 / (1u64 << 53) as f64
    }

    pub fn is_hidden(&self, k: Key) -> bool {
        self.hidden.get(k.sheet as usize).copied().flatten().is_some_and(|h| h.contains(&k.row))
    }

    pub fn is_concealed(&self, k: Key) -> bool {
        self.concealed.get(k.sheet as usize).copied().flatten().is_some_and(|h| h.contains(&k.row))
    }

    /// What a formula without its `=` comes to at a cell that does not hold it; it reads
    /// lists as array formulas do.
    pub(crate) fn work_out(&self, src: &str, at: Key) -> Value {
        let e = match crate::engine::parse_formula(src, at, self.scope) {
            Ok(e) => e,
            Err(k) => return Value::Error(k),
        };
        let was = (self.at.replace(at), self.deep.replace(1));
        let v = match self.eval(&e) {
            Arg::Range(g) => g.get(0, 0).unwrap_or(&EMPTY).clone(),
            a => a.one().clone(),
        };
        self.at.set(was.0);
        self.deep.set(was.1);
        v
    }

    /// The list a formula comes to, with its rows and columns.
    pub(crate) fn work_out_list(&self, src: &str, at: Key) -> Option<(usize, usize, Vec<Value>)> {
        let e = crate::engine::parse_formula(src, at, self.scope).ok()?;
        let was = (self.at.replace(at), self.deep.replace(1));
        let v = self.eval(&e);
        self.at.set(was.0);
        self.deep.set(was.1);
        let Arg::Range(g) = v else { return None };
        (g.held() <= 100_000).then(|| (g.used.0, g.used.1, g.iter().cloned().map(shown).collect()))
    }

    /// All a formula comes to, when it is several cells or values.
    pub(crate) fn work_out_all(&self, src: &str, at: Key, most: usize) -> Vec<Value> {
        let Ok(e) = crate::engine::parse_formula(src, at, self.scope) else { return Vec::new() };
        let was = (self.at.replace(at), self.deep.replace(1));
        let mut out = Vec::new();
        self.eval(&e).each(&mut |v| {
            if out.len() < most {
                out.push(v.clone());
            }
        });
        self.at.set(was.0);
        self.deep.set(was.1);
        out
    }

    /// The formula in a cell, without `=`.
    pub fn formula(&self, k: Key) -> Option<&'s str> {
        let i = self.c.of[self.c.slot(k)? as usize];
        (i != NONE).then(|| self.c.fx[i as usize].src)
    }

    pub fn sheet(&self, name: &str) -> Option<u16> {
        self.scope.sheets.get(&name.to_lowercase()).copied()
    }

    pub fn sheets(&self) -> usize {
        self.scope.titles.iter().filter(|t| !t.contains('[')).count()
    }

    pub fn sheet_name(&self, sheet: u16) -> &str {
        self.scope.titles.get(sheet as usize).map_or("", String::as_str)
    }

    /// A reference written as text.
    pub fn read(&self, text: &str) -> Option<(Key, Key)> {
        let e = crate::engine::parse_formula(text.trim().trim_start_matches('='), self.at.get(), self.scope).ok()?;
        self.place(&e)
    }

    /// The last cell of what the array formula at `k` fills.
    pub fn end(&self, k: Key) -> Option<Key> {
        self.c.ends.get(&k).copied()
    }

    pub fn cell(&self, k: Key) -> &'s Value {
        let Some(s) = self.c.slot(k) else { return &EMPTY };
        if self.c.slots[s as usize].get().is_none() {
            let f = self.c.of[s as usize];
            if f != NONE {
                self.work(f);
            }
        }
        self.c.held(s)
    }

    pub fn range(&self, a: Key, b: Key) -> Arg<'s> {
        let (a, b) = square(a, b);
        if let Some(g) = self.grids.borrow().get(&(a, b)) {
            return Arg::Range(g.clone());
        }
        // As far as anything is held.
        let (mut row, mut col) = (0, 0);
        for (c, rows) in self.c.within(a, b) {
            if let Some(r) = rows.last() {
                row = row.max(r.0 - a.row + 1);
                col = c - a.col + 1;
            }
        }
        let used = (row as usize, col as usize);
        if used.0 * used.1 > MAX_GRID {
            return Arg::Val(Value::Error(ErrorKind::Num));
        }
        let mut vals: Vec<&'s Value> = vec![&EMPTY; used.0 * used.1];
        for (c, rows) in self.c.within(a, b) {
            for (r, s) in rows {
                let i = self.c.of[*s as usize];
                if i != NONE && self.c.slots[*s as usize].get().is_none() {
                    self.work(i);
                }
                vals[(r - a.row) as usize * used.1 + (c - a.col) as usize] = self.c.held(*s);
            }
        }
        let g = Rc::new(Grid {
            rows: (b.row - a.row + 1) as usize,
            cols: (b.col - a.col + 1) as usize,
            used,
            vals: Vals::Seen(vals),
            from: Some((a, b)),
            asked: Cell::new(0),
            index: OnceCell::new(),
        });
        let mut grids = self.grids.borrow_mut();
        self.held.set(self.held.get() + g.held());
        if self.held.get() > MAX_GRID / 4 {
            grids.clear();
            self.held.set(g.held());
        }
        grids.insert((a, b), g.clone());
        Arg::Range(g)
    }

    /// The cells an expression stands for.
    pub(crate) fn place(&self, e: &Expr) -> Option<(Key, Key)> {
        match e {
            Expr::Ref(k) => Some((*k, *k)),
            Expr::Range(a, b) => Some(square(*a, *b)),
            Expr::Span(a, b) => {
                let ((a, b), (c, d)) = (self.place(a)?, self.place(b)?);
                let (low, high) = (square(a, c).0, square(b, d).1);
                Some((low, high))
            }
            Expr::Shared(a, b) => overlap(self.place(a)?, self.place(b)?),
            Expr::Call(..) | Expr::One(_) => match self.eval(e) {
                Arg::Cell(_, k) => Some((k, k)),
                Arg::Range(g) => g.from,
                _ => None,
            },
            _ => None,
        }
    }

    pub(crate) fn eval(&self, e: &Expr) -> Arg<'s> {
        match e {
            Expr::Missing => Arg::Missing,
            Expr::Num(n) => Value::Number(*n).into(),
            Expr::Str(s) => Value::Text(s.clone()).into(),
            Expr::Bool(b) => Value::Bool(*b).into(),
            Expr::Error(k) => Value::Error(*k).into(),
            Expr::Gone => Value::Error(ErrorKind::Ref).into(),
            Expr::Ref(k) => Arg::Cell(self.cell(*k), *k),
            Expr::Range(a, b) => self.range(*a, *b),
            Expr::Span(..) => match self.place(e) {
                Some((a, b)) => self.range(a, b),
                None => Value::Error(ErrorKind::Ref).into(),
            },
            Expr::Shared(a, b) => match (self.place(a), self.place(b)) {
                (Some(x), Some(y)) => overlap(x, y).map_or(Value::Error(ErrorKind::Null).into(), |(a, b)| if a == b { Arg::Cell(self.cell(a), a) } else { self.range(a, b) }),
                _ => Value::Error(ErrorKind::Ref).into(),
            },
            Expr::Areas(_) => Value::Error(ErrorKind::Value).into(),
            Expr::One(x) => self.mine(self.eval(x)),
            Expr::List(rows, cols, v) => Arg::Range(Rc::new(Grid::own(*rows, *cols, v.clone()))),
            Expr::Neg(x) => self.over(&[self.near(x)], |v| functions::num(v[0]).map(|n| Value::Number(-n))),
            Expr::Percent(x) => self.over(&[self.near(x)], |v| functions::num(v[0]).map(|n| Value::Number(n / 100.0))),
            Expr::Bin(op, a, b) => self.over(&[self.near(a), self.near(b)], |v| functions::binary(op, v[0], v[1])),
            Expr::Call(name, args) => {
                self.deep.set(self.deep.get() + 1);
                let out = functions::call(self, name, args).unwrap_or_else(|k| Value::Error(k).into());
                self.deep.set(self.deep.get() - 1);
                out
            }
        }
    }

    /// An operand. Outside of functions a column stands for its cell in this row, a row
    /// for its cell in this column.
    fn near(&self, e: &Expr) -> Arg<'s> {
        let v = self.eval(e);
        if self.deep.get() > 0 || v.several().is_none_or(|g| g.from.is_none()) { v } else { self.mine(v) }
    }

    /// Of several cells the one in this row or column, `#VALUE!` when there is none; of a
    /// list the first.
    fn mine(&self, v: Arg<'s>) -> Arg<'s> {
        let Some(g) = v.several() else { return v };
        let Some((a, b)) = g.from else { return g.get(0, 0).unwrap_or(&EMPTY).clone().into() };
        let at = self.at.get();
        if a.col == b.col && (a.row..=b.row).contains(&at.row) {
            let k = Key { row: at.row, ..a };
            return Arg::Cell(self.cell(k), k);
        }
        if a.row == b.row && (a.col..=b.col).contains(&at.col) {
            let k = Key { col: at.col, ..a };
            return Arg::Cell(self.cell(k), k);
        }
        Value::Error(ErrorKind::Value).into()
    }

    /// `f` of single values; over lists, of every place in them.
    pub fn over(&self, args: &[Arg<'s>], f: impl Fn(&[&Value]) -> Result<Value, ErrorKind>) -> Arg<'s> {
        let ok = |v: &[&Value]| f(v).unwrap_or_else(Value::Error);
        let lists: Vec<&Rc<Grid>> = args.iter().filter_map(Arg::several).collect();
        if lists.is_empty() {
            let v: Vec<&Value> = args.iter().map(Arg::one).collect();
            return ok(&v).into();
        }
        // One row or column stands beside every other one.
        let rows = lists.iter().map(|g| if g.rows == 1 { 1 } else { g.used.0.max(1) }).max().unwrap_or(1);
        let cols = lists.iter().map(|g| if g.cols == 1 { 1 } else { g.used.1.max(1) }).max().unwrap_or(1);
        if rows * cols > MAX_GRID {
            return Value::Error(ErrorKind::Num).into();
        }
        let mut out = Vec::with_capacity(rows * cols);
        let na = Value::Error(ErrorKind::NA);
        let mut v: Vec<&Value> = Vec::with_capacity(args.len());
        for r in 0..rows {
            for c in 0..cols {
                v.clear();
                v.extend(args.iter().map(|a| match a.several() {
                    Some(g) => g.get(if g.rows == 1 { 0 } else { r }, if g.cols == 1 { 0 } else { c }).unwrap_or(&na),
                    None => a.one(),
                }));
                out.push(ok(&v));
            }
        }
        Arg::Range(Rc::new(Grid::own(rows, cols, out)))
    }

    /// The next formula a frame waits for.
    fn waits(&self, f: &mut Frame) -> Option<u32> {
        while let Some(&(a, b)) = f.refs.get(f.at.0) {
            let one = a == b;
            if !one {
                if let Some(round) = self.done.borrow().get(&(a, b)) {
                    f.round |= *round;
                    f.at = (f.at.0 + 1, 0, 0);
                    continue;
                }
            }
            let mut round = false;
            for (n, (_, rows)) in self.c.within(a, b).enumerate().skip(f.at.1) {
                let from = if n == f.at.1 { f.at.2 } else { 0 };
                for (m, (_, s)) in rows.iter().enumerate().skip(from) {
                    let i = self.c.of[*s as usize];
                    if i == NONE {
                        continue;
                    }
                    match self.c.slots[*s as usize].get() {
                        None if self.c.was.is_some() && self.c.fx[i as usize].busy.get() => self.round.set(true),
                        None => {
                            f.at = (f.at.0, n, m);
                            return Some(i);
                        }
                        Some(Value::Error(ErrorKind::Circ)) => round = true,
                        _ => {}
                    }
                }
            }
            f.round |= round;
            if !one {
                self.done.borrow_mut().insert((a, b), f.round);
            }
            f.at = (f.at.0 + 1, 0, 0);
        }
        None
    }

    fn frame(&self, i: u32) -> Frame {
        let fx = &self.c.fx[i as usize];
        fx.busy.set(true);
        if let Some((k, ..)) = fx.part {
            return Frame { fx: i, expr: Err(ErrorKind::Value), refs: vec![(k, k)], at: (0, 0, 0), round: false };
        }
        let expr = crate::engine::parse_formula(fx.src, fx.key, self.scope).map(Rc::new);
        let mut refs = Vec::new();
        if let Ok(e) = &expr {
            collect(e, &mut refs);
            // `B2#` reads all that B2 fills.
            if !self.c.ends.is_empty() && (fx.src.contains('#') || fx.src.contains("ANCHOR")) {
                refs.iter_mut().filter(|r| r.0 == r.1).for_each(|r| r.1 = self.end(r.0).unwrap_or(r.1));
            }
        }
        if fx.kept.is_some() && !expr.as_ref().is_ok_and(|e| known(e)) {
            self.words(fx, &mut refs);
            // The cell itself is asked where it is or how it looks, not what it holds.
            let own = |(a, b): &(Key, Key)| a.sheet == fx.key.sheet && (a.row..=b.row).contains(&fx.key.row) && (a.col..=b.col).contains(&fx.key.col);
            refs.retain(|r| !own(r));
        }
        Frame { fx: i, expr, refs, at: (0, 0, 0), round: false }
    }

    /// The cells a formula names that could not be read.
    fn words(&self, fx: &Fx, out: &mut Vec<(Key, Key)>) {
        let list = formula_pieces(fx.src);
        let mut last: Option<Key> = None;
        for (n, p) in list.iter().enumerate() {
            let Piece::Ref { sheet, word } = p else { continue };
            let s = match sheet {
                Some(s) => self.sheet(s),
                None => Some(fx.key.sheet),
            };
            let joined = n > 0 && matches!(&list[n - 1], Piece::Text(t) if t == ":");
            let col = crate::engine::parse_col(word);
            let k = match (parse_ref(word), col, s) {
                (Some(p), _, Some(sheet)) => Key { sheet, row: p.row, col: p.col },
                (None, Some(col), Some(sheet)) => Key { sheet, row: if joined { MAX_ROWS } else { 1 }, col },
                _ => {
                    last = None;
                    continue;
                }
            };
            // The other end is of a sheet that is not there.
            if joined && last.is_none() {
                continue;
            }
            match last.filter(|_| joined) {
                Some(a) => {
                    out.pop();
                    out.push(square(a, Key { sheet: a.sheet, ..k }));
                }
                None => out.push((k, k)),
            }
            last = Some(k);
        }
    }

    /// Works out a formula and all it reads.
    fn work(&self, i: u32) {
        if self.c.fx[i as usize].busy.get() || self.nest.get() >= MAX_NEST {
            // It is being worked out: it reads itself on the way.
            return;
        }
        self.nest.set(self.nest.get() + 1);
        let mut stack = vec![self.frame(i)];
        while let Some(top) = stack.last_mut() {
            let next = self.waits(top);
            let fx = &self.c.fx[top.fx as usize];
            let slot = &self.c.slots[fx.slot as usize];
            match next {
                Some(j) if self.c.fx[j as usize].busy.get() => {
                    let _ = slot.set(Value::Error(ErrorKind::Circ));
                }
                Some(j) => {
                    let f = self.frame(j);
                    stack.push(f);
                    continue;
                }
                None if top.round => {
                    let _ = slot.set(Value::Error(ErrorKind::Circ));
                }
                None => {
                    let v = match (self.result(fx, &top.expr, &top.refs), fx.digits) {
                        (Value::Number(n), Some(d)) => Value::Number(functions::round(n, f64::from(d), "ROUND")),
                        (v, _) => v,
                    };
                    let _ = slot.set(v);
                }
            }
            fx.busy.set(false);
            stack.pop();
        }
        self.nest.set(self.nest.get() - 1);
    }

    fn result(&self, fx: &Fx, expr: &Result<Rc<Expr>, ErrorKind>, refs: &[(Key, Key)]) -> Value {
        if let Some((first, r, c)) = fx.part {
            // Without its formula's list it is what the file says.
            return match self.lists.borrow().get(&first) {
                Some(g) => shown(g.get(if g.rows == 1 { 0 } else { r }, if g.cols == 1 { 0 } else { c }).cloned().unwrap_or(Value::Error(ErrorKind::NA))),
                None => parse_value(fx.src),
            };
        }
        if let Some(k) = fx.kept.filter(|_| !expr.as_ref().is_ok_and(|e| known(e))) {
            let mut h = std::hash::DefaultHasher::new();
            for (a, b) in refs {
                for (c, rows) in self.c.within(*a, *b) {
                    for (r, s) in rows {
                        (c, r).hash(&mut h);
                        match self.c.held(*s) {
                            Value::Number(n) => n.to_bits().hash(&mut h),
                            v => v.to_text().hash(&mut h),
                        }
                    }
                }
            }
            let now = h.finish();
            self.seen.borrow_mut().push((fx.key.sheet as usize, ref_name(crate::engine::Pos { row: fx.key.row, col: fx.key.col }), now));
            if k.seen.is_none_or(|s| s == now) {
                return k.value.clone();
            }
        }
        let e = match expr {
            Ok(e) => e.clone(),
            Err(k) => return Value::Error(*k),
        };
        let was = (self.at.replace(fx.key), self.deep.replace(u32::from(fx.array.is_some())));
        let v = self.near(&e);
        if fx.array == Some(true) {
            self.lists.borrow_mut().insert(fx.key, v.grid());
        }
        let blocked = fx.array != Some(true) && fx.kept.is_some_and(|k| k.value == Value::Error(ErrorKind::Spill));
        let v = match v {
            Arg::Range(g) if blocked && g.size() > 1 => Value::Error(ErrorKind::Spill),
            // Several values are not one: a list has its first one here.
            Arg::Range(g) => g.get(0, 0).unwrap_or(&EMPTY).clone(),
            a => a.one().clone(),
        };
        self.at.set(was.0);
        self.deep.set(was.1);
        shown(v)
    }
}

/// What a formula came to as its cell has it.
fn shown(v: Value) -> Value {
    match v {
        Value::Number(n) if !n.is_finite() => Value::Error(ErrorKind::Num),
        Value::Number(n) => Value::Number(crate::engine::clean(n)),
        // A reference to an empty cell is 0.
        Value::Empty => Value::Number(0.0),
        v => v,
    }
}

/// Now as a date serial, in local time.
fn now_serial() -> f64 {
    use chrono::{Datelike, Timelike};
    let t = chrono::Local::now();
    crate::numfmt::serial_from_ymd(t.year() as i64, t.month() as i64, t.day() as i64) + (t.num_seconds_from_midnight() as f64) / 86_400.0
}

fn new_eval<'s>(cells: &'s Cells<'s>, scope: &'s Scope<'s>, input: &[Input<'s>]) -> Eval<'s> {
    Eval {
        c: cells,
        scope,
        hidden: input.iter().map(|s| s.hidden).collect(),
        concealed: input.iter().map(|s| s.concealed).collect(),
        grids: Default::default(),
        held: Cell::new(0),
        done: Default::default(),
        nest: Cell::new(0),
        at: Cell::new(Key { sheet: 0, row: 1, col: 0 }),
        deep: Cell::new(0),
        now: now_serial(),
        dice: Cell::new(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(7, |d| d.as_nanos() as u64) | 1),
        seen: Default::default(),
        lists: Default::default(),
        round: Cell::new(false),
    }
}

/// Runs `f` with a workbook whose values are known, to work out more formulas with them.
/// `only`: the one sheet they read.
pub(crate) fn with_values<T>(wb: &crate::workbook::Workbook, values: &[BTreeMap<String, Value>], only: Option<usize>, f: impl FnOnce(&Eval) -> T) -> T {
    let none = BTreeMap::new();
    let input: Vec<Input> = wb.sheets.iter().enumerate().map(|(i, s)| Input { arrays: Some(&s.arrays.0).filter(|a| !a.is_empty()), concealed: Some(&s.hidden_rows).filter(|h| !h.is_empty()), ..Input::new(&s.name, if only.is_none_or(|o| o == i) { &s.cells } else { &none }) }).collect();
    let cells = Cells::new(&input);
    let mut slot = 0;
    for (i, s) in input.iter().enumerate() {
        for k in s.cells.keys().filter(|k| parse_ref(k).is_some()) {
            if cells.of[slot] != NONE {
                let _ = cells.slots[slot].set(values.get(i).and_then(|v| v.get(k)).cloned().unwrap_or(Value::Empty));
            }
            slot += 1;
        }
    }
    let scope = Scope::new(input.iter().map(|s| s.name), &wb.names, &wb.tables);
    f(&new_eval(&cells, &scope, &input))
}

/// What every cell of every sheet comes to, one map a sheet. `round`: what formulas that
/// read themselves start from.
pub fn evaluate(input: &[Input], names: &[Name], tables: &[Table], round: Option<&Round>) -> Output {
    let scope = Scope::new(input.iter().map(|s| s.name), names, tables);
    let mut cells = Cells::new(input);
    let own = |k: &str| k.to_uppercase().replace('$', "");
    if let Some(r) = round {
        let places = input.iter().enumerate().flat_map(|(i, s)| s.cells.keys().filter(|k| parse_ref(k).is_some()).map(move |k| (i, k)));
        cells.was = Some(places.map(|(i, k)| r.last.get(&(i, own(k))).cloned().unwrap_or(Value::Empty)).collect());
    }
    let (start, mut left) = (std::time::Instant::now(), round.map_or(0, |r| r.times));
    let (seen, rounds) = loop {
        let ev = new_eval(&cells, &scope, input);
        for i in 0..cells.fx.len() {
            if cells.slots[cells.fx[i].slot as usize].get().is_none() {
                ev.work(i as u32);
            }
        }
        let (seen, again) = (ev.seen.take(), ev.round.get());
        drop(ev);
        left = left.saturating_sub(1);
        // Never so long that the window waits for it.
        let (Some(r), true) = (round, again && left > 0 && start.elapsed().as_millis() < 1500) else { break (seen, again) };
        let Some(was) = &mut cells.was else { break (seen, again) };
        let mut moved = false;
        for f in &cells.fx {
            let now = cells.slots[f.slot as usize].take().unwrap_or(Value::Empty);
            let old = &mut was[f.slot as usize];
            moved |= match (&*old, &now) {
                (Value::Number(a), Value::Number(b)) => (a - b).abs() > r.change,
                (a, b) => a != b,
            };
            *old = now;
        }
        if !moved {
            // As they are.
            for f in &cells.fx {
                let _ = cells.slots[f.slot as usize].set(was[f.slot as usize].clone());
            }
            break (seen, again);
        }
    };
    let mut out: Vec<BTreeMap<String, Value>> = Vec::with_capacity(input.len());
    let mut slots = cells.slots.into_iter();
    for s in input {
        // In the order they were read in.
        out.push(s.cells.keys().filter(|k| parse_ref(k).is_some()).map(|k| (own(k), slots.next().and_then(OnceCell::into_inner).unwrap_or(Value::Error(ErrorKind::Circ)))).collect());
    }
    Output { values: out, seen, rounds }
}

/// Whether `k` can be a cell.
pub(crate) fn on_sheet(row: i64, col: i64) -> bool {
    (1..=MAX_ROWS as i64).contains(&row) && (0..MAX_COLS as i64).contains(&col)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbook::{Cached, Filter, FilterCol, Sheet, Workbook};

    fn sheet(name: &str, cells: &[(&str, &str)]) -> Sheet {
        Sheet { name: name.into(), cells: cells.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), ..Default::default() }
    }

    fn name(name: &str, sheet: Option<&str>, body: &str) -> Name {
        Name::new(name, sheet.map(String::from), body.into())
    }

    fn all(w: &Workbook, sheet: usize) -> Vec<String> {
        let v = &w.evaluate()[sheet];
        w.sheets[sheet].cells.iter().filter(|(_, v)| v.starts_with('=')).map(|(k, _)| format!("{k} {}", v[k].to_text())).collect()
    }

    fn at(w: &Workbook, cell: &str) -> String {
        w.evaluate()[0][cell].to_text()
    }

    #[test]
    fn a_plain_formula_of_a_file_takes_one_of_several() {
        let mut w = Workbook { sheets: vec![sheet("One", &[("A1", "-1"), ("A2", "-2"), ("A3", "-3"), ("B9", "7")])], names: vec![name("All", None, "One!$A$1:$A$3")], ..Default::default() };
        let forms = |w: &Workbook, raw: &str, ods: bool| crate::engine::Forms::new(w, ods).read(raw, 0, parse_ref("C2").unwrap());
        for (file, here) in [
            ("=ABS(A1:A3)", "=ABS(@A1:A3)"),
            ("=SUM(A1:A3*2)", "=SUM(@A1:A3*2)"),
            ("=SUM(-One!A1:A3)", "=SUM(-@One!A1:A3)"),
            ("=IF((A1:A3)>1,1,0)", "=IF(@(A1:A3)>1,1,0)"),
            ("=VLOOKUP(A1:A3,A:B,2,FALSE)", "=VLOOKUP(@A1:A3,A:B,2,FALSE)"),
            ("=ABS(All)", "=ABS(@All)"),
            ("=SUM(ROW(A1:A3))", "=SUM(ROW(A1:A3))"),
            ("=SUM(ROW(A1:A3)*1)", "=SUM(@ROW(A1:A3)*1)"),
            ("=SUM(A1:A3)", "=SUM(A1:A3)"),
            ("=A1:A3*2", "=A1:A3*2"),
            ("=SUMPRODUCT(ABS(A1:A3)*(A1:A3>1))", "=SUMPRODUCT(ABS(A1:A3)*(A1:A3>1))"),
            ("=SUMPRODUCT(IF(A1:A3>1,A1:A3))", "=SUMPRODUCT(IF(@A1:A3>1,A1:A3))"),
            ("=LOOKUP(2,1/(A1:A3=-1),A1:A3)", "=LOOKUP(2,1/(A1:A3=-1),A1:A3)"),
        ] {
            assert_eq!(forms(&w, file, false).as_deref().unwrap_or(file), here);
            // And back: only what works on a list is an array formula there.
            assert_eq!(crate::engine::Forms::new(&w, false).write(here, 0, parse_ref("C2").unwrap()), (file.to_string(), false), "{here}");
        }
        assert_eq!(forms(&w, "=MATCH(1,A1:A3*1,0)", false).as_deref(), Some("=MATCH(1,@A1:A3*1,0)"));
        assert_eq!(forms(&w, "=MATCH(1,A1:A3*1,0)", true), None);
        let write = |w: &Workbook, raw: &str| crate::engine::Forms::new(w, false).write(raw, 0, parse_ref("C2").unwrap());
        assert_eq!(write(&w, "=SUM(A1:A3*2)"), ("=SUM(A1:A3*2)".to_string(), true));
        assert_eq!(write(&w, "=SUM(@A1:A3)"), ("=SUM(SINGLE(A1:A3))".to_string(), true));
        assert_eq!(write(&w, "=@A1:A3"), ("=A1:A3".to_string(), false));
        assert_eq!(crate::engine::with_ones("SUM(SINGLE(A1:A3),MYSINGLE(1),SINGLE(\")\"))"), "SUM(@A1:A3,MYSINGLE(1),@\")\")");
        for (k, f, v) in [("C2", "=ABS(@A1:A3)", "2"), ("C3", "=SUM(ABS(A1:A3))", "6"), ("C1", "=SUM(@A1:A3*2)", "-2"), ("C5", "=ABS(@A1:A3)", "#VALUE!"), ("D1", "=SUM(@A1:A3,B9)", "6"), ("D2", "=A1:A3", "-2")] {
            w.sheets[0].cells.insert(k.into(), f.into());
            assert_eq!(at(&w, k), v, "{k} {f}");
        }
    }

    #[test]
    fn a_list_without_room_says_so() {
        let mut w = Workbook::default();
        for (k, v) in [("A1", "3"), ("A2", "1"), ("C1", "=SORT(A1:A2)"), ("C2", "7")] {
            w.sheets[0].cells.insert(k.into(), v.into());
        }
        w.sheets[0].arrayed(vec![(parse_ref("C1").unwrap(), 1, 1)]);
        assert_eq!(at(&w, "C1"), "1");
        w.sheets[0].kept.0.insert("C1".into(), Kept { raw: "=SORT(A1:A2)".into(), value: Value::Error(ErrorKind::Spill), seen: None });
        assert_eq!(at(&w, "C1"), "#SPILL!");
        assert_eq!(at(&crate::ods_io::import(&crate::ods_io::export(&w).unwrap()).unwrap(), "C1"), "#SPILL!");
    }

    #[test]
    fn what_a_formula_fills_is_named_by_its_first_cell() {
        let mut w = Workbook::default();
        for (k, v) in [("A1", "3"), ("A2", "1"), ("A3", "2"), ("C1", "=SORT(A1:A3)"), ("C2", "1"), ("C3", "2"), ("E1", "=SUM(C1#)"), ("E2", "=ROWS(C1#)"), ("E3", "=SUM(ABS(C1#*2))"), ("E4", "=SUM(A1#)"), ("E5", "=INDEX(C1#,3)")] {
            w.sheets[0].cells.insert(k.into(), v.into());
        }
        w.sheets[0].arrayed(vec![(parse_ref("C1").unwrap(), 3, 1)]);
        for (k, v) in [("E1", "6"), ("E2", "3"), ("E3", "12"), ("E4", "#REF!"), ("E5", "3")] {
            assert_eq!(at(&w, k), v, "{k}");
        }
        let write = |ods: bool, raw: &str| crate::engine::Forms::new(&w, ods).write(raw, 0, parse_ref("G1").unwrap()).0;
        assert_eq!(write(false, "=SUM(C1#)"), "=SUM(C1#)");
        assert_eq!(write(true, "=SUM(C1#)"), "=SUM($C$1:$C$3)");
        for bytes in [crate::xlsx::export(&w).unwrap(), crate::ods_io::export(&w).unwrap()] {
            let back = if bytes.windows(12).any(|b| b == b"opendocument") { crate::ods_io::import(&bytes) } else { crate::xlsx::import(&bytes) }.unwrap();
            for (k, v) in [("E1", "6"), ("E2", "3"), ("E3", "12"), ("E5", "3")] {
                assert_eq!(at(&back, k), v, "{k}: {}", back.sheets[0].cells[k]);
            }
        }
    }

    #[test]
    fn an_array_formula_fills_its_cells() {
        let mut s = sheet("One", &[("A1", "1"), ("A2", "2"), ("A3", "3"), ("B1", "=A1:A3*10"), ("B2", "20"), ("B3", "30"), ("C1", "=SUM(B1:B3)"), ("D1", "=A1:A2")]);
        s.arrayed(vec![(parse_ref("B1").unwrap(), 3, 1)]);
        let mut w = Workbook { sheets: vec![s], ..Default::default() };
        let list = |w: &Workbook| ["B1", "B2", "B3", "C1"].map(|k| at(w, k));
        assert_eq!(list(&w), ["10", "20", "30", "60"]);
        w.sheets[0].cells.insert("A3".into(), "4".into());
        assert_eq!(list(&w), ["10", "20", "40", "70"]);
        for (file, read) in [(crate::xlsx::export(&w).unwrap(), crate::xlsx::import as fn(&[u8]) -> Result<Workbook, String>), (crate::ods_io::export(&w).unwrap(), crate::ods_io::import)] {
            let mut back = read(&file).unwrap();
            assert_eq!(list(&back), ["10", "20", "40", "70"]);
            assert_eq!(back.sheets[0].array_at("B1"), Some((3, 1)));
            assert_eq!(back.sheets[0].array_at("D1"), None);
            back.sheets[0].cells.insert("A3".into(), "5".into());
            assert_eq!(list(&back), ["10", "20", "50", "80"]);
            // One of them typed over is its own; the others go on.
            back.sheets[0].cells.insert("B2".into(), "0".into());
            assert_eq!(list(&back), ["10", "0", "50", "60"]);
            back.rename_sheet(0, "Other").unwrap();
            assert_eq!(list(&back), ["10", "0", "50", "60"]);
        }
    }

    /// The workbook, and what it is after a turn through either kind of file.
    fn turns(w: &Workbook) -> [Workbook; 3] {
        [w.clone(), crate::xlsx::import(&crate::xlsx::export(w).unwrap()).unwrap(), crate::ods_io::import(&crate::ods_io::export(w).unwrap()).unwrap()]
    }

    #[test]
    fn circles_are_worked_out_when_the_file_says_so() {
        let mut w = Workbook { sheets: vec![sheet("One", &[("A1", "100"), ("A2", "=A1+A3"), ("A3", "=A2*0.1")])], ..Default::default() };
        assert_eq!(at(&w, "A2"), "#CIRC!");
        w.round = Some(Round { times: 100, change: 1e-9, ..Default::default() });
        for w in turns(&w) {
            let n: f64 = at(&w, "A2").parse().unwrap();
            assert!((n - 1000.0 / 9.0).abs() < 1e-6, "{n}");
        }
    }

    #[test]
    fn numbers_count_as_they_show_when_the_file_says_so() {
        let mut s = sheet("One", &[("A1", "1.24"), ("A2", "1.24"), ("A3", "=A1+A2"), ("A4", "=A1*2")]);
        for k in ["A1", "A2", "A4"] {
            s.formats.insert(k.into(), crate::workbook::CellFormat { num: Some(crate::numfmt::NumFormat { kind: "number".into(), decimals: Some(1), ..Default::default() }), ..Default::default() }.into());
        }
        let mut w = Workbook { sheets: vec![s], ..Default::default() };
        assert_eq!(at(&w, "A3"), "2.48");
        w.as_shown = true;
        for w in turns(&w) {
            assert_eq!((at(&w, "A3"), at(&w, "A4")), ("2.4".into(), "2.4".into()));
        }
    }

    #[test]
    fn names_move_with_the_cell_that_asks() {
        // Written from C2: the cell to the left of the one that asks.
        let left = Name { base: parse_ref("C2").unwrap(), ..Name::new("Left", None, "One!B2".into()) };
        let w = Workbook { sheets: vec![sheet("One", &[("A5", "7"), ("B5", "=Left*2"), ("D1", "3"), ("E1", "=Left"), ("G1", "=TAX2020")])], names: vec![left, Name::new("TAX2020", None, "0.2".into())], ..Default::default() };
        for w in turns(&w) {
            assert_eq!(["B5", "E1", "G1"].map(|k| at(&w, k)), ["14", "3", "0.2"]);
        }
    }

    #[test]
    fn lists_where_one_value_is_asked() {
        let mut w = Workbook { sheets: vec![sheet("One", &[("A1", "a"), ("A2", "b"), ("A3", "a"), ("B1", "1"), ("B2", "2"), ("B3", "4")]), sheet("Two", &[("A1", "9")])], ..Default::default() };
        for (f, want) in [
            ("=SUM(COUNTIFS(A1:A3,{\"a\",\"b\"}))", "3"),
            ("=SUM(SUMIFS(B1:B3,A1:A3,{\"a\";\"x\"}))", "5"),
            ("=SUM(SUBTOTAL(9,OFFSET(B1,{0;2},0)))", "5"),
            ("=INDIRECT(\"Two.A1\")", "9"),
            ("=INDIRECT(\"Two!A1\")", "9"),
            ("=SUM(LARGE(B1:B3,{1,2}))", "6"),
            ("=LOOKUP(2,{5,2,9,1},{\"x\",\"y\",\"z\",\"w\"})", "y"),
            ("=MODE({3;1;1;3;2})", "3"),
        ] {
            w.sheets[0].cells.insert("D1".into(), f.into());
            assert_eq!(at(&w, "D1"), want, "{f}");
        }
    }

    #[test]
    fn totals_leave_out_what_a_table_hides() {
        let mut s = sheet("S", &[("A1", "n"), ("A2", "1"), ("A3", "2"), ("A4", "4"), ("C9", "=SUBTOTAL(9,A2:A4)")]);
        s.hidden_rows.insert(3);
        let table = |filtered: bool| Table { name: "T".into(), sheet: "S".into(), area: (parse_ref("A1").unwrap(), parse_ref("A4").unwrap()), head: true, total: false, filtered, columns: vec!["n".into()], style: None };
        let w = |f: bool| Workbook { sheets: vec![s.clone()], tables: vec![table(f)], ..Default::default() };
        assert_eq!((at(&w(false), "C9"), at(&w(true), "C9")), ("7".into(), "5".into()));
    }

    /// As a file of another program may have it: a filter besides the one of the sheet.
    #[test]
    fn totals_leave_out_what_any_filter_of_a_file_hides() {
        let mut s = sheet("S", &[("A1", "n"), ("A2", "1"), ("A3", "2"), ("A4", "4"), ("C9", "=SUBTOTAL(9,A2:A4)")]);
        s.hidden_rows.extend([3, 4]);
        s.sifted.insert(3);
        let w = Workbook { sheets: vec![s], ..Default::default() };
        assert_eq!(at(&w, "C9"), "5");
        let back = crate::ods_io::import(&crate::ods_io::export(&w).unwrap()).unwrap();
        assert_eq!((back.sheets[0].hidden_rows.clone(), back.sheets[0].sifted.clone()), ([3, 4].into(), [3].into()));
        assert_eq!(at(&back, "C9"), "5");
    }

    /// The file has yesterday's values: what its filter shows then it shows now.
    #[test]
    fn a_filter_goes_with_the_values_of_formulas() {
        let mut s = sheet("S", &[("A1", "n"), ("A2", "=1+1"), ("A3", "=2+2"), ("A4", "7")]);
        for (k, raw, v) in [("A2", "=1+1", 1.0), ("A3", "=2+2", 3.0)] {
            s.kept.0.insert(k.into(), Kept { raw: raw.into(), value: Value::Number(v), seen: None });
        }
        s.filter = Some(Filter { range: "A1:A4".into(), columns: [("A".to_string(), FilterCol { values: Some(vec!["3".into(), "7".into()]), ..Default::default() })].into() });
        let mut w = Workbook { sheets: vec![s], ..Default::default() };
        w.meet_filters();
        assert_eq!(w.sheets[0].filter.as_ref().unwrap().columns["A"].values, Some(vec!["4".into(), "7".into()]));
    }

    #[test]
    fn lists_come_out_of_lists() {
        let cells = [("A1", "Name"), ("B1", "City"), ("C1", "Sum"), ("A2", "Mia"), ("B2", "Rome"), ("C2", "3"), ("A3", "Ada"), ("B3", "Oslo"), ("C3", "1"), ("A4", "Bo"), ("B4", "rome"), ("C4", "2"), ("E1", "City"), ("E2", "Rome"), ("E4", "=SUM(C2:C4)")];
        let mut w = Workbook { sheets: vec![sheet("One", &cells), sheet("Other one", &[("A1", "x")])], ..Default::default() };
        let list = |w: &Workbook, f: &str| -> String {
            let v = crate::more::spread(w, &w.evaluate(), 0, parse_ref("H1").unwrap(), f).unwrap();
            v.2.chunks(v.1 as usize).map(|r| r.iter().map(Value::to_text).collect::<Vec<_>>().join(",")).collect::<Vec<_>>().join(";")
        };
        for (f, want) in [
            ("=SORT(A2:C4)", "Ada,Oslo,1;Bo,rome,2;Mia,Rome,3"),
            ("=SORT(A2:C4,3,-1)", "Mia,Rome,3;Bo,rome,2;Ada,Oslo,1"),
            ("=SORTBY(A2:A4,C2:C4,-1)", "Mia;Bo;Ada"),
            ("=UNIQUE(B2:B4)", "Rome;Oslo"),
            ("=UNIQUE(B2:B4,FALSE,TRUE)", "Oslo"),
            ("=FILTER(A2:C4,C2:C4>1)", "Mia,Rome,3;Bo,rome,2"),
            ("=TRANSPOSE(A2:C3)", "Mia,Ada;Rome,Oslo;3,1"),
            ("=MMULT({1,2;3,4},{5;6})", "17;39"),
            ("=MINVERSE({2,0;0,4})", "0.5,0;0,0.25"),
            ("=FREQUENCY(C2:C4,{1;2})", "1;1;1"),
            ("=SEQUENCE(2,3,10,5)", "10,15,20;25,30,35"),
            ("=TREND({1;2;3},{1;2;3},{4;5})", "4;5"),
            ("=LINEST({1;3;5},{0;1;2})", "2,1"),
            ("=VSTACK(A2:B2,C2)", "Mia,Rome;3,#N/A"),
            ("=TAKE(A1:C4,-1,2)", "Bo,rome"),
            ("=DROP(A1:C4,3)", "Bo,rome,2"),
            ("=CHOOSECOLS(A2:C3,-1,1)", "3,Mia;1,Ada"),
            ("=TOROW(A2:B3)", "Mia,Rome,Ada,Oslo"),
            ("=WRAPROWS({1,2,3},2,0)", "1,2;3,0"),
            ("=TEXTSPLIT(\"a,b;c\",\",\",\";\",FALSE,0,\"-\")", "a,b;c,-"),
        ] {
            assert_eq!(list(&w, f), want, "{f}");
        }
        assert_eq!(crate::more::spread(&w, &w.evaluate(), 0, parse_ref("H1").unwrap(), "=SUM(A1:A3)"), None);
        for (f, want) in [
            ("=DSUM(A1:C4,\"Sum\",E1:E2)", "5"),
            ("=DCOUNTA(A1:C4,1,E1:E2)", "2"),
            ("=SUM(FREQUENCY(\"\",{1;2}))", "#VALUE!"),
            ("=DGET(A1:C4,\"Name\",E1:E2)", "#NUM!"),
            ("=CELL(\"address\",B2)", "$B$2"),
            ("=CELL(\"address\",'Other one'!A1)", "'Other one'!$A$1"),
            ("=CELL(\"type\",Z9)&CELL(\"type\",A1)&CELL(\"type\",C2)", "blv"),
            ("=FORMULATEXT(E4)", "=SUM(C2:C4)"),
            ("=SHEETS()&SHEET('Other one'!A1)&SHEET(\"one\")", "221"),
            ("=ISREF(A1)&ISREF(1)", "TRUEFALSE"),
            ("=ERROR.TYPE(1/0)&ERROR.TYPE(#NULL!)", "21"),
            ("=ISO.CEILING(1.2)&ISLEAPYEAR(DATE(2024,1,1))&CEILING(5,Z9)", "210"),
            ("=SUMXMY2(A2:A4,B2:B4)", "#DIV/0!"),
            ("=MINVERSE({1,2})", "#VALUE!"),
            ("=SUMPRODUCT(A2:A2,C2:C2)", "#VALUE!"),
            ("=MODE(1,1,\"1\")", "#VALUE!"),
            ("=SUM(TRANSPOSE(C2:C4)*{1,10,100})", "213"),
            ("=TEXTBEFORE(\"a-b-c\",\"-\",-1)&TEXTAFTER(\"a-b-c\",\"-\")", "a-bb-c"),
            ("=ROUND(T.TEST({1;2;3;4},{2;4;5;9},1,1),6)", "0.03159"),
            ("=ROUND(XIRR({-100;110},{0;365}),9)", "0.1"),
            ("=NETWORKDAYS.INTL(DATE(2026,12,1),DATE(2026,12,31),\"0000011\")", "23"),
            ("=TEXT(WORKDAY.INTL(DATE(2026,12,24),1,11),\"yyyy-mm-dd\")", "2026-12-25"),
            ("=DOLLAR(-1234.567)", "($1,234.57)"),
            ("=NUMBERVALUE(\"1.234,5\",\",\",\".\")", "1234.5"),
            ("=PERCENTILE.EXC({1;2;3},0.5)&AGGREGATE(18,6,C2:C4,0.5)", "22"),
            ("=ROUND(SKEW({3;4;5;2;3;4;5;6;4;7}),6)&\" \"&ROUND(KURT({3;4;5;2;3;4;5;6;4;7}),6)", "0.359543 -0.1518"),
        ] {
            w.sheets[0].cells.insert("H1".into(), f.into());
            assert_eq!(at(&w, "H1"), want, "{f}");
        }
        // And in files, where some have other names.
        for f in ["=NORMSDIST(1)", "=FDIST(1,2,3)", "=T.DIST(1,2,TRUE)", "=FORMULATEXT(A1)", "=ROT13(\"a\")", "=BINOM.DIST.RANGE(9,0.5,2)", "=SORT(A1:A9)", "=ERFC.PRECISE(1)"] {
            assert_eq!(crate::ods_io::from_openformula(&crate::ods_io::to_openformula(f)), f);
            assert_eq!(crate::xlsx::formula_in(&crate::xlsx::formula_out(f)), f);
        }
        assert_eq!(crate::ods_io::from_openformula("of:=FDIST([.A1];8;12;0)+LEGACY.FDIST(1;2;3)"), "=F.DIST(A1,8,12,0)+FDIST(1,2,3)");
    }

    #[test]
    fn values_as_other_programs_have_them() {
        let t = [("A1", "1"), ("A2", "3"), ("A3", "5"), ("A4", "x"), ("A5", "7"), ("B1", "#N/A"), ("B2", "#DIV/0!"), ("B3", "'#N/A")];
        for (f, v) in [
            ("=B1", "#N/A"),
            ("=COUNTIF(B1:B3,NA())", "1"),
            ("=COUNTIF(B1:B3,1/0)", "1"),
            ("=ISTEXT(B3)", "TRUE"),
            ("=MATCH(6,A1:A5)", "3"),
            ("=MATCH(8,A1:A5)", "5"),
            ("=VLOOKUP(0,A1:A5,1)", "#N/A"),
            ("=LOOKUP(2,1/(A1:A5>2),A1:A5)", "7"),
            ("=SUM()", "0"),
            ("=AVERAGE()", "#DIV/0!"),
            ("=IF(A1)", "TRUE"),
            ("=INDIRECT(\"R2C1\",FALSE)", "3"),
            ("=INDIRECT(\"R[-8]C[-2]\",FALSE)", "1"),
            ("=SUM(INDIRECT(\"One!R1C1:R3C1\",FALSE))", "9"),
            ("=INDIRECT(\"R0C1\",FALSE)", "#REF!"),
            ("=\"6:45 PM\"*96", "75"),
            ("=\"12 AM\"+0", "0"),
            ("=HOUR(\"2024-03-05 4PM\")", "16"),
            ("=ISOWEEKNUM(45298)", "1"),
            ("=ISOWEEKNUM(45298,1)", "2"),
            ("=WEEKNUM(45298,150)", "1"),
            ("=TEXT(0.00321341,\"hh:mm:ss.000\")", "00:04:37.639"),
            ("=TEXT(0.5,\"hh:mm:ss\")", "12:00:00"),
            ("=AVERAGEA(1,\"3\")", "2"),
            ("=AVERAGEA(1,\"x\")", "#VALUE!"),
            ("=AVERAGEA(A3:A4)", "2.5"),
        ] {
            let mut s = sheet("One", &t);
            s.cells.insert("C9".into(), f.into());
            assert_eq!(at(&Workbook { sheets: vec![s], ..Default::default() }, "C9"), v, "{f}");
        }
        use crate::ods_io::{from_openformula, to_openformula};
        assert_eq!(from_openformula("of:=CEILING([.A1];2)+COM.MICROSOFT.FLOOR([.A1];2)"), "=CEILING.MATH(A1,2)+FLOOR(A1,2)");
        assert_eq!(from_openformula(&to_openformula("=CEILING(A1,2)+FLOOR.MATH(A1,2)")), "=CEILING(A1,2)+FLOOR.MATH(A1,2)");
    }

    #[test]
    fn names_stand_for_cells_values_and_formulas() {
        let mut w = Workbook {
            sheets: vec![sheet("One", &[("A1", "2"), ("A2", "3"), ("B1", "=Total*Rate"), ("B2", "=Own"), ("B3", "=Two!Own"), ("B4", "=Round"), ("B5", "=nothing")]), sheet("Two", &[("A1", "7")])],
            names: vec![name("Total", None, "SUM(One!$A$1:$A$2)"), name("Rate", None, "0.1"), name("Own", None, "One!$A$1"), name("Own", Some("Two"), "Two!$A$1"), name("Round", None, "Round+1")],
            ..Default::default()
        };
        assert_eq!(all(&w, 0), ["B1 0.5", "B2 2", "B3 7", "B4 #NAME?", "B5 #NAME?"]);
        w.rename_sheet(0, "First one").unwrap();
        w.rename_sheet(1, "2nd").unwrap();
        assert_eq!(all(&w, 0), ["B1 0.5", "B2 2", "B3 7", "B4 #NAME?", "B5 #NAME?"]);
        w.delete_sheet(1).unwrap();
        assert_eq!(w.names.len(), 4);
    }

    #[test]
    fn tables_are_read_by_their_columns() {
        let t = Table { name: "Sales".into(), sheet: "S".into(), area: (parse_ref("A1").unwrap(), parse_ref("C4").unwrap()), head: true, total: true, filtered: false, columns: vec!["Item".into(), "Q1".into(), "To [EU]".into()], style: None };
        let w = Workbook {
            sheets: vec![sheet("S", &[
                ("A1", "Item"), ("B1", "Q1"), ("C1", "To [EU]"), ("A2", "a"), ("B2", "2"), ("C2", "20"), ("A3", "b"), ("B3", "3"), ("C3", "=Sales[[#This Row],[Q1]]*10"), ("B4", "=SUBTOTAL(109,[Q1])"),
                ("E3", "=Sales[@Q1]"), ("E5", "=SUM(Sales[Q1])"), ("E6", "=SUM(Sales[To '[EU']])"), ("E7", "=Sales[[#Headers],[Q1]]"), ("E8", "=ROWS(Sales[#All])"), ("E9", "=SUM(Sales[[Q1]:[To '[EU']]])"), ("F1", "=Sales[Gone]"),
            ])],
            tables: vec![t],
            ..Default::default()
        };
        assert_eq!(all(&w, 0), ["B4 5", "C3 30", "E3 3", "E5 5", "E6 50", "E7 Q1", "E8 4", "E9 55", "F1 #REF!"]);
        assert_eq!(crate::engine::shift_formula("=Sales[Q1]+B2", 1, 0), "=Sales[Q1]+B3");
        assert_eq!(crate::engine::rename_sheet_in_formula("=[1]S!A1+S!A1", "S", Some("T")), "='[1]S'!A1+T!A1");
    }

    #[test]
    fn whole_columns_spans_and_lists() {
        let w = Workbook {
            sheets: vec![sheet("S", &[
                ("A1", "1"), ("A2", "2"), ("A1048576", "4"), ("XFD1", "9"), ("B1", "=SUM(A:A)"), ("B2", "=SUM(XFD:XFD)"), ("B3", "=SUM($1:1)-B1-C1"), ("C1", "=SUM(A1:INDEX(A:A,2))"), ("C2", "=SUM({1,2;3,4})"), ("C3", "=SUM(OFFSET(A1,0,0,2):A2)"), ("C4", "=IF(FALSE,1,)"), ("C5", "=#REF!+1"),
            ])],
            ..Default::default()
        };
        // B3 reads itself nowhere: its row is the first.
        assert_eq!(all(&w, 0), ["B1 7", "B2 9", "B3 10", "C1 3", "C2 10", "C3 3", "C4 0", "C5 #REF!"]);
    }

    #[test]
    fn circles_are_told_and_long_chains_are_not() {
        let mut cells: Vec<(String, String)> = (2..=20_000).map(|r| (format!("A{r}"), format!("=A{}+1", r - 1))).collect();
        cells.extend([("A1".into(), "1".into()), ("B1".into(), "=B2".into()), ("B2".into(), "=SUM(B1:B1)".into()), ("B3".into(), "=B1+1".into()), ("C1".into(), "=INDIRECT(\"C1\")".into())]);
        let s = Sheet { cells: cells.into_iter().collect(), ..Default::default() };
        let v = Workbook { sheets: vec![s], ..Default::default() }.evaluate().remove(0);
        assert_eq!(v["A20000"], Value::Number(20_000.0));
        for k in ["B1", "B2", "B3"] {
            assert_eq!(v[k], Value::Error(ErrorKind::Circ), "{k}");
        }
        assert!(v.contains_key("C1"));
    }

    #[test]
    fn what_the_file_says_stands_until_its_cells_change() {
        let mut s = sheet("S", &[("A1", "1"), ("A2", "=NOBODYKNOWS(A1:A1)"), ("A3", "=A2+1")]);
        s.kept = Cached([("A2".to_string(), Kept { raw: "=NOBODYKNOWS(A1:A1)".into(), value: Value::Number(41.0), seen: None }), ("A3".to_string(), Kept { raw: "=A2+1".into(), value: Value::Number(5.0), seen: None })].into(), false);
        let mut w = Workbook { sheets: vec![s], ..Default::default() };
        assert_eq!(w.settle()[0]["A3"], Value::Number(42.0), "what this engine knows is worked out");
        assert_eq!(w.sheets[0].kept.0.len(), 1);
        w.sheets[0].cells.insert("B1".into(), "5".into());
        assert_eq!(w.settle()[0]["A2"], Value::Number(41.0));
        w.sheets[0].cells.insert("A1".into(), "2".into());
        assert_eq!(w.settle()[0]["A2"], Value::Error(ErrorKind::Name));
        w.sheets[0].cells.insert("A1".into(), "1".into());
        assert_eq!(w.settle()[0]["A2"], Value::Number(41.0));
    }

    #[test]
    fn subtotals_leave_out_what_the_filter_hides() {
        let mut s = sheet("S", &[("A1", "Kind"), ("B1", "Kg"), ("A2", "x"), ("B2", "1"), ("A3", "y"), ("B3", "2"), ("A4", "x"), ("B4", "4"), ("D1", "=SUBTOTAL(9,B2:B4)"), ("D2", "=SUM(B2:B4)")]);
        s.filter = Some(Filter { range: "A1:B4".into(), columns: [("A".to_string(), FilterCol { values: Some(vec!["x".into()]), ..Default::default() })].into() });
        assert_eq!(all(&Workbook { sheets: vec![s], ..Default::default() }, 0), ["D1 5", "D2 7"]);
    }

    /// Lookups in a long list do not go through it for every formula.
    #[test]
    fn many_lookups_are_quick() {
        let mut s = Sheet::default();
        for r in 1..=20_000 {
            s.cells.insert(format!("A{r}"), format!("k{r}"));
            s.cells.insert(format!("B{r}"), r.to_string());
            s.cells.insert(format!("D{r}"), format!("=VLOOKUP(\"k{}\",A:B,2,FALSE)+COUNTIF(A:A,\"k{r}\")", 20_001 - r));
        }
        let t = std::time::Instant::now();
        let v = Workbook { sheets: vec![s], ..Default::default() }.evaluate().remove(0);
        assert_eq!((&v["D1"], &v["D20000"]), (&Value::Number(20_001.0), &Value::Number(2.0)));
        assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
    }

    #[test]
    fn where_cells_are_is_no_circle() {
        let w = Workbook { sheets: vec![sheet("S", &[("A1", "=COLUMNS(A1:C5)"), ("B2", "=ROW(A1:B9)"), ("C3", "=SUM(OFFSET(C3,1,0,2,1))"), ("C4", "2"), ("C5", "3"), ("D1", "=ROWS(D1:D4)+COLUMN(D1)")])], ..Default::default() };
        let v = w.evaluate().remove(0);
        for (k, n) in [("A1", 3.0), ("B2", 1.0), ("C3", 5.0), ("D1", 8.0)] {
            assert_eq!(v[k], Value::Number(n), "{k}");
        }
    }
}
