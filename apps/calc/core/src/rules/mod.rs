//! Conditional formats: what a cell looks like because of what is in it. A sheet keeps
//! its rules, first the one that counts first; [`judge`] works out the cells of a part of
//! a sheet, once its values are known.

pub mod ods;
pub(crate) mod xlsx;

use std::collections::{BTreeMap, HashMap};

use chrono::{Datelike, Duration, NaiveDate};

use crate::engine::{self, Key, Pos, Value};
use crate::eval::{self, Eval, Look};
use crate::functions;
use crate::workbook::{Borders, CellFormat, Sheet, Workbook};
use crate::numfmt::NumFormat;

/// What a rule changes of a cell's look.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Dress {
    pub b: Option<bool>,
    pub i: Option<bool>,
    pub u: Option<bool>,
    pub s: Option<bool>,
    pub color: Option<String>,
    pub fill: Option<String>,
    pub border: Option<Borders>,
    pub num: Option<NumFormat>,
    pub size: Option<f32>,
    pub font: Option<String>,
}

impl Dress {
    pub fn of(f: &CellFormat) -> Dress {
        let on = |b: bool| b.then_some(true);
        Dress { b: on(f.b), i: on(f.i), u: on(f.u), s: on(f.s), color: f.color.clone(), fill: f.fill.clone(), border: f.border.clone(), num: f.num.clone(), size: f.size, font: f.font.clone() }
    }

    /// Takes from a rule that counts less what this one says nothing about.
    pub(crate) fn under(&mut self, o: &Dress) {
        self.b = self.b.or(o.b);
        self.i = self.i.or(o.i);
        self.u = self.u.or(o.u);
        self.s = self.s.or(o.s);
        self.size = self.size.or(o.size);
        fn text<T: Clone>(a: &mut Option<T>, b: &Option<T>) {
            if a.is_none() {
                a.clone_from(b);
            }
        }
        text(&mut self.color, &o.color);
        text(&mut self.fill, &o.fill);
        text(&mut self.border, &o.border);
        text(&mut self.num, &o.num);
        text(&mut self.font, &o.font);
    }

    pub fn on(&self, f: &mut CellFormat) {
        f.b = self.b.unwrap_or(f.b);
        f.i = self.i.unwrap_or(f.i);
        f.u = self.u.unwrap_or(f.u);
        f.s = self.s.unwrap_or(f.s);
        f.size = self.size.or(f.size);
        if self.color.is_some() {
            f.color.clone_from(&self.color);
        }
        if self.fill.is_some() {
            f.fill.clone_from(&self.fill);
        }
        if self.num.is_some() {
            f.num.clone_from(&self.num);
        }
        if self.font.is_some() {
            f.font.clone_from(&self.font);
        }
        if let Some(b) = &self.border {
            let own = f.border.take().unwrap_or_default();
            f.border = Some(Borders { top: b.top.clone().or(own.top), right: b.right.clone().or(own.right), bottom: b.bottom.clone().or(own.bottom), left: b.left.clone().or(own.left) });
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Is {
    Equal,
    Other,
    Less,
    More,
    AtMost,
    AtLeast,
    Between,
    Outside,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Words {
    Has,
    HasNot,
    Begins,
    Ends,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Least,
    Most,
    /// The least one, or 0 when that is less.
    AutoLeast,
    AutoMost,
    Number,
    Percent,
    Percentile,
    Formula,
}

/// A place on a scale: a number, or how it is found.
#[derive(Debug, Clone, PartialEq)]
pub struct Stop {
    pub at: Mark,
    /// A number, or a formula with its `=`.
    pub value: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Bars {
    pub from: Stop,
    pub to: Stop,
    pub color: String,
    /// Of numbers under 0, when it is another.
    pub negative: Option<String>,
    pub axis: Option<String>,
    /// Where 0 is: by the numbers, in the middle, or no numbers under 0 are told apart.
    pub origin: Origin,
    pub gradient: bool,
    pub values: bool,
    /// The shortest and the longest, in percent of the cell.
    pub lengths: (u32, u32),
    pub leftward: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    Auto,
    Middle,
    None,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Icons {
    /// As files name it: `3Arrows`.
    pub set: String,
    /// Where each picture begins, and whether that number is in it.
    pub stops: Vec<(Stop, bool)>,
    pub reverse: bool,
    pub values: bool,
    /// Pictures of other sets, one for each place.
    pub own: Vec<(String, u8)>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Test {
    /// The cell against one formula or two.
    Cell(Is, Vec<String>),
    Formula(String),
    Top { count: u32, percent: bool, low: bool },
    Average { above: bool, equal: bool, spread: u32 },
    /// More than once, or only once.
    Repeated(bool),
    Text(Words, String),
    Blank(bool),
    Wrong(bool),
    /// As `.xlsx` files call it: `lastWeek`.
    Period(String),
    Scale(Vec<(Stop, String)>),
    Bars(Bars),
    Icons(Icons),
}

/// What a cell that matches a rule has to do with the rules after it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    /// They add what this one leaves open.
    More,
    /// Only scales, bars and pictures still count.
    Pictures,
    Nothing,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    pub ranges: Vec<(Pos, Pos)>,
    /// The cell its formulas are written for.
    pub base: Pos,
    pub test: Test,
    pub dress: Dress,
    pub then: Then,
}

/// The upper left corner of all of them.
pub(crate) fn corner(ranges: &[(Pos, Pos)]) -> Pos {
    Pos { row: ranges.iter().map(|r| r.0.row).min().unwrap_or(1), col: ranges.iter().map(|r| r.0.col).min().unwrap_or(0) }
}

impl Rule {
    /// Its formulas, each with a `=`; plain numbers are not.
    pub(crate) fn formulas(&mut self) -> Vec<&mut String> {
        let mut out: Vec<&mut String> = match &mut self.test {
            Test::Cell(_, f) => f.iter_mut().collect(),
            Test::Formula(f) | Test::Text(_, f) => vec![f],
            Test::Scale(s) => s.iter_mut().map(|s| &mut s.0.value).collect(),
            Test::Bars(b) => vec![&mut b.from.value, &mut b.to.value],
            Test::Icons(i) => i.stops.iter_mut().map(|s| &mut s.0.value).collect(),
            _ => Vec::new(),
        };
        out.retain(|f| f.starts_with('='));
        out
    }

    /// The same with formulas written for the upper left corner.
    pub(crate) fn cornered(&self) -> Rule {
        let mut r = self.clone();
        let to = corner(&r.ranges);
        let (dr, dc) = (i64::from(to.row) - i64::from(r.base.row), i64::from(to.col) - i64::from(r.base.col));
        for f in r.formulas() {
            *f = engine::shift_formula(f, dr, dc);
        }
        r.base = to;
        r
    }
}

/// A bar in a cell: from where to where, as parts of its width.
#[derive(Debug, Clone, PartialEq)]
pub struct Bar {
    pub from: f32,
    pub to: f32,
    /// Where 0 is, when there are numbers on both sides of it.
    pub axis: Option<(f32, String)>,
    pub color: String,
    pub gradient: bool,
}

/// What the rules make of a cell.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Verdict {
    pub dress: Dress,
    pub bar: Option<Bar>,
    /// A set of pictures and which one.
    pub icon: Option<(String, u8)>,
    /// The value itself does not show.
    pub bare: bool,
}

/// The numbers a rule compares with.
struct Facts {
    /// All numbers in its cells, the least first.
    numbers: Vec<f64>,
    often: HashMap<Look, u32>,
    mean: f64,
    spread: f64,
    stops: Vec<Option<f64>>,
}

fn stop(ev: &Eval, base: Key, s: &Stop, n: &[f64]) -> Option<f64> {
    let (least, most) = (n.first().copied(), n.last().copied());
    let own = || -> Option<f64> {
        if s.value.starts_with('=') { functions::num(&ev.work_out(&s.value[1..], base)).ok() } else { s.value.trim().parse().ok() }
    };
    match s.at {
        Mark::Least => least,
        Mark::Most => most,
        Mark::AutoLeast => least.map(|v| v.min(0.0)),
        Mark::AutoMost => most.map(|v| v.max(0.0)),
        Mark::Number | Mark::Formula => own(),
        Mark::Percent => Some(least? + (most? - least?) * own()?.clamp(0.0, 100.0) / 100.0),
        Mark::Percentile => (!n.is_empty()).then(|| own()).flatten().map(|k| functions::percentile(n, k.clamp(0.0, 100.0) / 100.0)),
    }
}

impl Facts {
    fn of(ev: &Eval, sheet: u16, r: &Rule) -> Facts {
        let mut f = Facts { numbers: Vec::new(), often: HashMap::new(), mean: 0.0, spread: 0.0, stops: Vec::new() };
        let asks = matches!(r.test, Test::Top { .. } | Test::Average { .. } | Test::Repeated(_) | Test::Scale(_) | Test::Bars(_) | Test::Icons(_));
        if !asks {
            return f;
        }
        let repeated = matches!(r.test, Test::Repeated(_));
        for (a, b) in &r.ranges {
            ev.range(Key::at(sheet, *a), Key::at(sheet, *b)).each(&mut |v| {
                if repeated {
                    if let Some(l) = Look::of(v) {
                        *f.often.entry(l).or_default() += 1;
                    }
                } else if let Value::Number(n) = v {
                    f.numbers.push(*n);
                }
            });
        }
        f.numbers.sort_by(f64::total_cmp);
        if let (Test::Average { .. }, false) = (&r.test, f.numbers.is_empty()) {
            let n = f.numbers.len() as f64;
            f.mean = f.numbers.iter().sum::<f64>() / n;
            f.spread = (f.numbers.iter().map(|v| (v - f.mean).powi(2)).sum::<f64>() / n).sqrt();
        }
        let stops: Vec<&Stop> = match &r.test {
            Test::Scale(s) => s.iter().map(|s| &s.0).collect(),
            Test::Bars(b) => vec![&b.from, &b.to],
            Test::Icons(i) => i.stops.iter().map(|s| &s.0).collect(),
            _ => Vec::new(),
        };
        f.stops = stops.iter().map(|s| stop(ev, Key::at(sheet, r.base), s, &f.numbers)).collect();
        f
    }
}

/// A formula at one cell after another: worked out again only where it says something else.
struct Moving<'r> {
    src: &'r str,
    by_row: bool,
    by_col: bool,
    known: HashMap<(i64, i64), Value>,
}

impl<'r> Moving<'r> {
    fn new(src: &'r str) -> Moving<'r> {
        let up = src.to_uppercase();
        Moving { src, by_row: up.contains("ROW(") || engine::shift_formula(src, 1, 0) != src, by_col: up.contains("COLUMN(") || engine::shift_formula(src, 0, 1) != src, known: HashMap::new() }
    }

    fn at(&mut self, ev: &Eval, base: Pos, k: Key) -> &Value {
        let by = (if self.by_row { i64::from(k.row) - i64::from(base.row) } else { 0 }, if self.by_col { i64::from(k.col) - i64::from(base.col) } else { 0 });
        self.known.entry(by).or_insert_with(|| ev.work_out(&engine::shift_formula(self.src, by.0, by.1)[1..], k))
    }
}

fn day(serial: f64) -> Option<NaiveDate> {
    let (y, m, d) = crate::numfmt::ymd_from_serial(serial.floor());
    NaiveDate::from_ymd_opt(y as i32, m as u32, d as u32)
}

/// Whether a day is in a stretch of time around today; weeks begin on Sunday.
fn within(d: NaiveDate, today: NaiveDate, period: &str) -> bool {
    let week = |by: i64| {
        let first = today - Duration::days(i64::from(today.weekday().num_days_from_sunday()) - 7 * by);
        d >= first && d < first + Duration::days(7)
    };
    let month = |by: i32| d.year() * 12 + d.month0() as i32 == today.year() * 12 + today.month0() as i32 + by;
    match period {
        "today" => d == today,
        "yesterday" => d == today - Duration::days(1),
        "tomorrow" => d == today + Duration::days(1),
        "last7Days" => d <= today && d > today - Duration::days(7),
        "thisWeek" => week(0),
        "lastWeek" => week(-1),
        "nextWeek" => week(1),
        "thisMonth" => month(0),
        "lastMonth" => month(-1),
        "nextMonth" => month(1),
        "thisYear" => d.year() == today.year(),
        "lastYear" => d.year() == today.year() - 1,
        "nextYear" => d.year() == today.year() + 1,
        _ => false,
    }
}

pub(crate) fn compare(is: Is, v: &Value, with: &[Value]) -> bool {
    let test = |op: &str, a: &Value, b: &Value| matches!(functions::binary(op, a, b), Ok(Value::Bool(true)));
    let Some(a) = with.first() else { return false };
    let between = |b: &Value| {
        let (lo, hi) = if test(">", a, b) { (b, a) } else { (a, b) };
        test(">=", v, lo) && test("<=", v, hi)
    };
    match is {
        Is::Equal => test("=", v, a),
        Is::Other => test("<>", v, a),
        Is::Less => test("<", v, a),
        Is::More => test(">", v, a),
        Is::AtMost => test("<=", v, a),
        Is::AtLeast => test(">=", v, a),
        Is::Between => with.get(1).is_some_and(between),
        Is::Outside => !matches!(v, Value::Error(_)) && with.get(1).is_some_and(|b| !between(b)),
    }
}

fn mix(a: &str, b: &str, k: f64) -> String {
    let n = |c: &str| u32::from_str_radix(c.trim_start_matches('#'), 16).unwrap_or(0);
    let (a, b) = (n(a), n(b));
    let part = |s: u32| (f64::from(a >> s & 255) * (1.0 - k) + f64::from(b >> s & 255) * k).round() as u32;
    format!("#{:02x}{:02x}{:02x}", part(16), part(8), part(0))
}

fn scaled(v: f64, stops: &[Option<f64>], colors: &[(Stop, String)]) -> Option<String> {
    let at: Vec<(f64, &str)> = stops.iter().zip(colors).filter_map(|(n, c)| Some(((*n)?, c.1.as_str()))).collect();
    let (first, last) = (at.first()?, at.last()?);
    if v <= first.0 {
        return Some(first.1.into());
    }
    let next = at.windows(2).find(|w| v <= w[1].0);
    Some(next.map_or(last.1.into(), |w| mix(w[0].1, w[1].1, if w[1].0 > w[0].0 { (v - w[0].0) / (w[1].0 - w[0].0) } else { 1.0 })))
}

fn bar(v: f64, stops: &[Option<f64>], b: &Bars) -> Option<Bar> {
    let (lo, hi) = ((*stops.first()?)?, (*stops.get(1)?)?);
    let (lo, hi) = (lo.min(hi), hi.max(lo));
    let reach = f64::from(b.lengths.1.min(100)) / 100.0;
    let color = if v < 0.0 && b.origin != Origin::None { b.negative.clone() } else { None }.unwrap_or_else(|| b.color.clone());
    let (from, to, axis) = if b.origin != Origin::None && lo < 0.0 {
        let zero = match b.origin {
            Origin::Middle => 0.5,
            _ if hi <= 0.0 => 1.0,
            _ => -lo / (hi - lo),
        };
        let long = if v < 0.0 { -(v / lo).min(1.0) * zero } else if hi > 0.0 { (v / hi).min(1.0) * (1.0 - zero) } else { 0.0 };
        let end = zero + long * reach;
        (zero.min(end), zero.max(end), Some(zero))
    } else {
        let part = if hi > lo { ((v - lo) / (hi - lo)).clamp(0.0, 1.0) } else if v >= hi { 1.0 } else { 0.0 };
        let least = f64::from(b.lengths.0.min(100)) / 100.0;
        (0.0, least + (reach - least).max(0.0) * part, None)
    };
    let (from, to) = if b.leftward { (1.0 - to, 1.0 - from) } else { (from, to) };
    let axis = axis.map(|z| (if b.leftward { 1.0 - z } else { z } as f32, b.axis.clone().unwrap_or_else(|| "#000000".into())));
    Some(Bar { from: from as f32, to: to as f32, axis, color, gradient: b.gradient })
}

/// What the rules of sheet `si` say of the cells from `a` to `b`; cells no rule changes
/// are not in it.
pub fn judge(wb: &Workbook, values: &[BTreeMap<String, Value>], si: usize, (a, b): (Pos, Pos)) -> HashMap<(u32, u32), Verdict> {
    let mut out: HashMap<(u32, u32), Verdict> = HashMap::new();
    let Some(sheet) = wb.sheets.get(si) else { return out };
    let part = |r: &(Pos, Pos)| -> Option<(Pos, Pos)> {
        let p = (Pos { row: r.0.row.max(a.row), col: r.0.col.max(a.col) }, Pos { row: r.1.row.min(b.row), col: r.1.col.min(b.col) });
        (p.0.row <= p.1.row && p.0.col <= p.1.col).then_some(p)
    };
    let live: Vec<&Rule> = sheet.rules.iter().filter(|r| r.ranges.iter().any(|r| part(r).is_some())).collect();
    if live.is_empty() {
        return out;
    }
    crate::numfmt::since_1904(wb.date1904);
    let today = chrono::Local::now().date_naive();
    // The other sheets are only read when a rule may look at them.
    let far = live.iter().any(|r| (*r).clone().formulas().iter().any(|f| f.contains(['!', '[']) || !wb.names.is_empty() || f.to_uppercase().contains("INDIRECT")));
    eval::with_values(wb, values, (!far).then_some(si), |ev| {
        let mut over: HashMap<(u32, u32), Then> = HashMap::new();
        for r in live {
            let facts = Facts::of(ev, si as u16, r);
            let picture = matches!(r.test, Test::Scale(_) | Test::Bars(_) | Test::Icons(_));
            let own: Vec<&str> = match &r.test {
                Test::Cell(_, f) => f.iter().map(String::as_str).collect(),
                Test::Formula(f) | Test::Text(_, f) => vec![f.as_str()],
                _ => Vec::new(),
            };
            let mut formulas: Vec<Moving> = own.into_iter().map(Moving::new).collect();
            for (a, b) in r.ranges.iter().filter_map(part) {
                for row in a.row..=b.row {
                    for col in a.col..=b.col {
                        match over.get(&(row, col)) {
                            Some(Then::Nothing) => continue,
                            Some(Then::Pictures) if !picture => continue,
                            _ => {}
                        }
                        let k = Key { sheet: si as u16, row, col };
                        let v = ev.cell(k);
                        let number = if let Value::Number(n) = v { Some(*n) } else { None };
                        let with: Vec<Value> = formulas.iter_mut().map(|f| f.at(ev, r.base, k).clone()).collect();
                        let hit = match &r.test {
                            Test::Cell(is, _) if wb.apart && matches!((v, with.first()), (Value::Text(_), Some(Value::Number(_))) | (Value::Number(_), Some(Value::Text(_)))) => *is == Is::Other,
                            Test::Cell(is, _) => compare(*is, v, &with),
                            Test::Formula(_) => with.first().is_some_and(|v| functions::truth(v).unwrap_or(false)),
                            Test::Top { count, percent, low } => {
                                let n = &facts.numbers;
                                let many = if *percent { n.len() * (*count).min(100) as usize / 100 } else { *count as usize }.clamp(1, n.len().max(1));
                                number.is_some_and(|v| if *low { v <= n[many - 1] } else { v >= n[n.len() - many] })
                            }
                            Test::Average { above, equal, spread } => number.is_some_and(|v| {
                                let line = facts.mean + facts.spread * f64::from(*spread) * if *above { 1.0 } else { -1.0 };
                                let same = (v - line).abs() <= 1e-9 * line.abs().max(1e-3);
                                if same { *equal } else { (v > line) == *above }
                            }),
                            Test::Repeated(more) => Look::of(v).and_then(|l| facts.often.get(&l)).is_some_and(|n| (*n > 1) == *more),
                            Test::Text(words, _) => {
                                let (t, w) = (v.to_text().to_lowercase(), with.first().map(|v| v.to_text().to_lowercase()).unwrap_or_default());
                                !matches!(v, Value::Error(_))
                                    && match words {
                                        Words::Has => t.contains(&w),
                                        Words::HasNot => !t.contains(&w),
                                        Words::Begins => t.starts_with(&w),
                                        Words::Ends => t.ends_with(&w),
                                    }
                            }
                            Test::Blank(yes) => !matches!(v, Value::Error(_)) && v.to_text().trim().is_empty() == *yes,
                            Test::Wrong(yes) => matches!(v, Value::Error(_)) == *yes,
                            Test::Period(p) => number.and_then(day).is_some_and(|d| within(d, today, p)),
                            Test::Scale(_) | Test::Bars(_) | Test::Icons(_) => number.is_some(),
                        };
                        if !hit {
                            continue;
                        }
                        let found = out.entry((row, col)).or_default();
                        match (&r.test, number) {
                            (Test::Scale(colors), Some(n)) => {
                                if let Some(c) = scaled(n, &facts.stops, colors).filter(|_| found.dress.fill.is_none()) {
                                    found.dress.fill = Some(c);
                                }
                            }
                            (Test::Bars(b), Some(n)) => {
                                if found.bar.is_none() {
                                    found.bar = bar(n, &facts.stops, b);
                                    found.bare |= !b.values;
                                }
                            }
                            (Test::Icons(i), Some(n)) => {
                                if found.icon.is_none() {
                                    let at = i.stops.iter().zip(&facts.stops).rposition(|((_, with), s)| s.is_some_and(|s| if *with { n >= s } else { n > s })).unwrap_or(0);
                                    let at = if i.reverse { i.stops.len() - 1 - at } else { at };
                                    found.icon = Some(i.own.get(at).cloned().unwrap_or((i.set.clone(), at as u8))).filter(|i| i.0 != "NoIcons");
                                    found.bare |= !i.values;
                                }
                            }
                            _ => found.dress.under(&r.dress),
                        }
                        if r.then != Then::More {
                            over.insert((row, col), r.then);
                        }
                    }
                }
            }
        }
    });
    out
}

/// The workbook with rules that say in a file of the other kind what they say here:
/// programs of .ods files (`ods`) never find text more than a number, the others always do.
pub(crate) fn spoken(wb: &Workbook, ods: bool) -> Option<Workbook> {
    let unlike = |r: &Rule| matches!(r.test, Test::Cell(Is::More | Is::AtLeast | Is::Outside, _));
    if wb.apart == ods || !wb.sheets.iter().any(|s| s.rules.iter().any(unlike)) {
        return None;
    }
    let values = wb.evaluate();
    let mut out = wb.clone();
    for (s, v) in out.sheets.iter_mut().zip(&values) {
        for r in s.rules.iter_mut().filter(|r| unlike(r)) {
            // Only where there is text to tell apart, if only the empty one of a formula.
            let text = v.iter().any(|(k, v)| matches!(v, Value::Text(_)) && engine::parse_ref(k).is_some_and(|p| r.ranges.iter().any(|(a, b)| (a.row..=b.row).contains(&p.row) && (a.col..=b.col).contains(&p.col))));
            if let Some(f) = Some(r.base).filter(|_| text).and_then(|b| ods::asked(r, b, wb.apart)) {
                r.test = Test::Formula(format!("={f}"));
            }
        }
    }
    Some(out)
}

impl Workbook {
    /// Its rules as a file of the kind it goes into now says them.
    pub fn speak(&mut self, ods: bool) {
        if let Some(w) = spoken(self, ods) {
            for (s, w) in self.sheets.iter_mut().zip(w.sheets) {
                s.rules = w.rules;
            }
        }
        self.apart = ods;
    }
}

/// The rules of a sheet after the sheet `old` was renamed, or deleted.
pub(crate) fn follow(s: &mut Sheet, old: &str, new: Option<&str>) {
    for r in &mut s.rules {
        for f in r.formulas() {
            *f = engine::rename_sheet_in_formula(f, old, new);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::parse_range;

    fn range(s: &str) -> (Pos, Pos) {
        parse_range(s, engine::MAX_ROWS).unwrap()
    }

    fn rule(at: &str, test: Test, fill: &str) -> Rule {
        let ranges = vec![range(at)];
        Rule { base: ranges[0].0, ranges, test, dress: Dress { fill: Some(fill.into()), ..Default::default() }, then: Then::More }
    }

    fn at(at: Mark, value: &str) -> Stop {
        Stop { at, value: value.into() }
    }

    pub(crate) fn sample() -> Workbook {
        let mut w = Workbook::default();
        let cells = [("A1", "1"), ("A2", "5"), ("A3", "9"), ("A4", "-3"), ("B1", "Tea"), ("B2", "green tea"), ("B3", "=1/0"), ("B5", "Tea"), ("C1", "=A1*2"), ("C2", "10")];
        w.sheets[0].cells = cells.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let text = |s: &str| format!("=\"{s}\"");
        w.sheets[0].rules = vec![
            rule("A1:A4", Test::Cell(Is::Between, vec!["=9".into(), "=4".into()]), "#110000"),
            rule("C3:C4", Test::Formula("=$A3>0".into()), "#220000"),
            Rule { then: Then::Nothing, ..rule("B1:B5", Test::Text(Words::Begins, text("tea")), "#330000") },
            rule("B1:B5", Test::Repeated(true), "#440000"),
            rule("B1:B5", Test::Text(Words::Has, "=B$1".into()), "#550000"),
            rule("B1:B5", Test::Blank(true), "#660000"),
            rule("B1:B5", Test::Wrong(true), "#770000"),
            rule("C1:C2", Test::Average { above: true, equal: false, spread: 0 }, "#880000"),
            rule("C1:C2", Test::Top { count: 1, percent: false, low: true }, "#990000"),
            Rule { dress: Dress::default(), ..rule("A1:A4", Test::Scale(vec![(at(Mark::Least, ""), "#000000".into()), (at(Mark::Percentile, "50"), "#808080".into()), (at(Mark::Number, "9"), "#ffffff".into())]), "") },
            Rule {
                dress: Dress::default(),
                ..rule(
                    "A1:A4",
                    Test::Bars(Bars { from: at(Mark::AutoLeast, ""), to: at(Mark::AutoMost, ""), color: "#638ec6".into(), negative: Some("#ff0000".into()), axis: Some("#000000".into()), origin: Origin::Auto, gradient: false, values: true, lengths: (0, 100), leftward: false }),
                    "",
                )
            },
            Rule { dress: Dress::default(), ..rule("A1:A4", Test::Icons(Icons { set: "3Arrows".into(), stops: vec![(at(Mark::Percent, "0"), true), (at(Mark::Percent, "33"), true), (at(Mark::Formula, "=C$1*4"), false)], reverse: false, values: false, own: Vec::new() }), "") },
        ];
        w
    }

    #[test]
    fn text_is_no_number_in_one_kind_of_file() {
        let mut w = Workbook { apart: true, ..Default::default() };
        for (k, v) in [("A1", "Total"), ("A2", "7"), ("A3", "-7"), ("C1", "=IF(1>2,1,\"\")")] {
            w.sheets[0].cells.insert(k.into(), v.into());
        }
        w.sheets[0].rules = vec![rule("A1:A5", Test::Cell(Is::More, vec!["=3".into()]), "#110000"), rule("C1:C2", Test::Cell(Is::More, vec!["=3".into()]), "#220000")];
        let empty = |w: &Workbook| judge(w, &w.evaluate(), 0, (Pos { row: 1, col: 2 }, Pos { row: 1, col: 2 })).contains_key(&(1, 2));
        let hit = |w: &Workbook| {
            let v = judge(w, &w.evaluate(), 0, (Pos { row: 1, col: 0 }, Pos { row: 9, col: 1 }));
            (1..6).filter(|r| v.contains_key(&(*r, 0))).collect::<Vec<u32>>()
        };
        assert_eq!(hit(&w), [2]);
        let x = crate::xlsx::import(&crate::xlsx::export(&w).unwrap()).unwrap();
        assert_eq!((x.apart, hit(&x), empty(&w), empty(&x)), (false, vec![2], false, false));
        w.apart = false;
        assert_eq!(hit(&w), [1, 2]);
        let o = crate::ods_io::import(&crate::ods_io::export(&w).unwrap()).unwrap();
        assert_eq!((o.apart, hit(&o), empty(&w), empty(&o)), (true, vec![1, 2], true, true));
    }

    #[test]
    fn rules_say_how_cells_look() {
        let w = sample();
        let v = judge(&w, &w.evaluate(), 0, range("A1:C9"));
        let fill = |k: &str| engine::parse_ref(k).and_then(|p| v.get(&(p.row, p.col))).and_then(|v| v.dress.fill.clone()).unwrap_or_default();
        assert_eq!((fill("A2"), fill("A3")), ("#110000".into(), "#110000".into()));
        // The scale: least -3, median 3, then 9.
        assert_eq!((fill("A4"), fill("A1")), ("#000000".into(), "#555555".into()));
        assert_eq!((fill("B1"), fill("B5")), ("#330000".into(), "#330000".into()));
        assert_eq!((fill("B2"), fill("B3"), fill("B4")), ("#550000".into(), "#770000".into(), "#660000".into()));
        assert_eq!((fill("C3"), fill("C4")), ("#220000".into(), String::new()));
        assert_eq!((fill("C2"), fill("C1")), ("#880000".into(), "#990000".into()));
        let one = |row| &v[&(row, 0)];
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        let b = one(3).bar.clone().unwrap();
        assert!(near(b.from, 0.25) && near(b.to, 1.0) && near(b.axis.unwrap().0, 0.25));
        let b = one(4).bar.clone().unwrap();
        assert!(near(b.from, 0.0) && near(b.to, 0.25) && b.color == "#ff0000");
        assert_eq!([1, 2, 3, 4].map(|r| one(r).icon.clone().unwrap().1), [1, 1, 2, 0]);
        assert!(one(1).bare);
    }

    #[test]
    fn days_are_found_around_today() {
        let d = |m, d| NaiveDate::from_ymd_opt(2026, m, d).unwrap();
        let today = d(1, 7);
        for (day, period, yes) in [(d(1, 4), "thisWeek", true), (d(1, 3), "thisWeek", false), (d(1, 3), "lastWeek", true), (d(1, 11), "nextWeek", true), (d(1, 1), "last7Days", true), (d(2, 28), "nextMonth", true), (d(1, 31), "thisMonth", true), (NaiveDate::from_ymd_opt(2025, 12, 1).unwrap(), "lastMonth", true)] {
            assert_eq!(within(day, today, period), yes, "{day} {period}");
        }
    }
}
