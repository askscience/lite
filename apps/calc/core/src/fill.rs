//! Filling cells by dragging a corner: what a line of cells goes on with. Numbers with
//! one step between them go on by that step, dates by days or whole months, names of
//! days and months in their order, a text that ends in a number by that number; anything
//! else repeats.

use crate::engine::{format_number, Value};
use crate::locale::Locale;
use crate::numfmt::{civil_from_days, days_from_civil, serial_from_ymd, ymd_from_serial};

/// A cell the series goes on from.
pub struct Source<'a> {
    pub raw: &'a str,
    pub value: Option<&'a Value>,
    /// What one step is when there is only this cell: a day for a date, an hour for a time,
    /// 0 for a plain number.
    pub unit: f64,
}

/// What a new cell gets: the source it is like (its format, its formula moved), and its own
/// text when it goes on from there.
#[derive(Debug, Clone, PartialEq)]
pub struct Next {
    pub from: usize,
    pub text: Option<String>,
}

#[derive(Clone, PartialEq, Debug)]
enum Kind {
    Number,
    Percent,
    Serial,
    /// A date written as text: ISO, or in the language's order.
    Day(bool),
    /// What comes before the number, and how many digits it has at least.
    Tail(String, usize),
    /// A list of names and how the word is written.
    Word(usize, Case),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Case {
    Low,
    First,
    Up,
}

fn case(s: &str) -> Case {
    if s.chars().count() > 1 && s.chars().all(|c| !c.is_lowercase()) {
        Case::Up
    } else if s.starts_with(char::is_uppercase) {
        Case::First
    } else {
        Case::Low
    }
}

fn cased(s: &str, c: Case) -> String {
    match c {
        Case::Up => s.to_uppercase(),
        Case::Low => s.to_lowercase(),
        Case::First => {
            let mut it = s.chars();
            it.next().map(|f| f.to_uppercase().chain(it.flat_map(char::to_lowercase)).collect()).unwrap_or_default()
        }
    }
}

/// What a cell is in a series and where it stands in it.
fn read(s: &Source, loc: &Locale, lists: &[Vec<String>]) -> Option<(Kind, f64)> {
    let raw = s.raw.trim();
    if raw.is_empty() || raw.starts_with('=') || raw.starts_with('\'') {
        return None;
    }
    match s.value {
        Some(Value::Number(n)) => {
            if s.unit > 0.0 {
                return Some((Kind::Serial, *n));
            }
            if raw.parse::<f64>().is_ok() {
                return Some((Kind::Number, *n));
            }
            return raw.strip_suffix('%').filter(|r| r.trim().parse::<f64>().is_ok()).map(|_| (Kind::Percent, *n * 100.0));
        }
        Some(Value::Text(_)) => {}
        _ => return None,
    }
    for (i, l) in lists.iter().enumerate() {
        if let Some(n) = l.iter().position(|w| w.to_lowercase() == raw.to_lowercase()) {
            return Some((Kind::Word(i, case(raw)), n as f64));
        }
    }
    if let Some(n) = loc.parse_date(raw).filter(|n| n.fract() == 0.0) {
        for iso in [true, false] {
            if day(n, iso, loc) == raw {
                return Some((Kind::Day(iso), n));
            }
        }
        return None;
    }
    let head = raw.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &raw[head.len()..];
    if digits.is_empty() || digits.len() > 15 || head.ends_with(['.', ',']) {
        return None;
    }
    Some((Kind::Tail(head.to_string(), if digits.starts_with('0') { digits.len() } else { 1 }), digits.parse().ok()?))
}

fn day(n: f64, iso: bool, loc: &Locale) -> String {
    if iso {
        let (y, m, d) = ymd_from_serial(n);
        format!("{y:04}-{m:02}-{d:02}")
    } else {
        loc.date(n)
    }
}

fn write(kind: &Kind, n: f64, loc: &Locale, lists: &[Vec<String>]) -> String {
    match kind {
        Kind::Number | Kind::Serial => format_number(crate::engine::clean(n)),
        Kind::Percent => format!("{}%", format_number(crate::engine::clean(n))),
        Kind::Day(iso) => day(n, *iso, loc),
        Kind::Tail(head, wide) => format!("{head}{:0wide$}", n.abs() as u64, wide = *wide),
        Kind::Word(l, c) => {
            let l = &lists[*l];
            cased(&l[(n as i64).rem_euclid(l.len() as i64) as usize], *c)
        }
    }
}

/// `n` whole months after the date `from`; the last day of a shorter month when it has no
/// such day.
fn months(from: f64, n: i64) -> f64 {
    let (y, m, d) = ymd_from_serial(from);
    let all = y * 12 + i64::from(m) - 1 + n;
    let (y, m) = (all.div_euclid(12), all.rem_euclid(12) + 1);
    let last = civil_from_days(days_from_civil(if m == 12 { y + 1 } else { y }, if m == 12 { 1 } else { m + 1 }, 1) - 1).2;
    serial_from_ymd(y, m, i64::from(d.min(last))) + from.fract()
}

/// Two cells that can stand in one series.
fn alike(a: &Kind, b: &Kind) -> bool {
    match (a, b) {
        (Kind::Tail(a, _), Kind::Tail(b, _)) => a == b,
        _ => a == b,
    }
}

/// The next `n` cells after `src`, which is in the order of the drag; `back` when that is
/// up or to the left. `other` does the opposite of what one cell would do: a number counts,
/// a series repeats.
pub fn fill(src: &[Source], n: usize, back: bool, other: bool, loc: &Locale, lists: &[Vec<String>]) -> Vec<Next> {
    if src.is_empty() {
        return Vec::new();
    }
    let len = src.len();
    let one = if back { -1.0 } else { 1.0 };
    let mut items: Vec<Option<(Kind, f64)>> = src.iter().map(|s| read(s, loc, lists)).collect();
    // `10` after `09` has two digits because the other one does.
    let wide = items.iter().filter_map(|i| if let Some((Kind::Tail(_, w), _)) = i { Some(*w) } else { None }).max();
    if let (Some(wide), Some((Kind::Tail(_, w), _))) = (wide, items[0].as_mut()) {
        *w = wide;
    }
    let step = |i: usize| -> f64 {
        match &items[i] {
            Some((Kind::Number | Kind::Percent, _)) => if other { one } else { 0.0 },
            Some((Kind::Serial, _)) => if other { 0.0 } else { one * src[i].unit },
            Some(_) => if other { 0.0 } else { one },
            None => 0.0,
        }
    };
    // All of one kind, evenly apart: one series.
    let line: Option<Vec<f64>> = match &items[0] {
        Some((k, _)) if len > 1 && !other => items.iter().map(|x| x.as_ref().filter(|x| alike(&x.0, k)).map(|x| x.1)).collect(),
        _ => None,
    };
    let even = line.as_ref().and_then(|v| {
        let around = match &items[0] {
            Some((Kind::Word(l, _), _)) => Some(lists[*l].len() as f64),
            _ => None,
        };
        let apart = |a: f64, b: f64| around.map_or(b - a, |n| (b - a).rem_euclid(n));
        let d = apart(v[0], v[1]);
        v.windows(2).all(|w| (apart(w[0], w[1]) - d).abs() <= 1e-9 * d.abs().max(w[1].abs()).max(1e-300)).then_some(d)
    });
    let monthly = line.as_ref().filter(|_| src[0].unit >= 1.0 || matches!(items[0], Some((Kind::Day(_), _)))).and_then(|v| {
        let at = |x: f64| { let (y, m, _) = ymd_from_serial(x); y * 12 + i64::from(m) };
        let d = at(v[1]) - at(v[0]);
        (d != 0 && v.iter().enumerate().all(|(i, x)| (months(v[0], d * i as i64) - x).abs() < 1e-9)).then_some(d)
    });
    (0..n)
        .map(|k| {
            let from = k % len;
            let i = (len + k) as i64;
            let text = match (&items[0], &line, monthly, even) {
                (Some((kind, first)), Some(_), Some(d), _) => Some(write(kind, months(*first, d * i), loc, lists)),
                (Some((kind, first)), Some(_), _, Some(d)) => Some(write(kind, first + d * i as f64, loc, lists)),
                _ => items[from].as_ref().and_then(|(kind, at)| {
                    let s = step(from);
                    (s != 0.0 && (len == 1 || !matches!(kind, Kind::Number | Kind::Percent))).then(|| write(kind, at + s * (k / len + 1) as f64, loc, lists))
                }),
            };
            Next { from, text }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::parse_value;

    fn go(cells: &[&str], unit: f64, n: usize, back: bool, other: bool) -> Vec<String> {
        let loc = Locale::of("it", "VERO", "FALSO");
        let lists = [["lunedì", "martedì", "mercoledì", "giovedì", "venerdì", "sabato", "domenica"].map(String::from).to_vec()];
        let values: Vec<Value> = cells.iter().map(|c| parse_value(c)).collect();
        let src: Vec<Source> = cells.iter().zip(&values).map(|(raw, v)| Source { raw, value: Some(v), unit }).collect();
        fill(&src, n, back, other, &loc, &lists).into_iter().map(|x| x.text.unwrap_or_else(|| format!("<{}>", cells[x.from]))).collect()
    }

    #[test]
    fn numbers_go_on_by_their_step() {
        assert_eq!(go(&["1", "2"], 0.0, 3, false, false), ["3", "4", "5"]);
        assert_eq!(go(&["0.1", "0.2", "0.3"], 0.0, 2, false, false), ["0.4", "0.5"]);
        assert_eq!(go(&["10%", "15%"], 0.0, 2, false, false), ["20%", "25%"]);
        // Upwards the cells come in the order of the drag.
        assert_eq!(go(&["5", "7"], 0.0, 2, true, false), ["9", "11"]);
        // One number repeats, or counts when asked to.
        assert_eq!(go(&["7"], 0.0, 2, false, false), ["<7>", "<7>"]);
        assert_eq!(go(&["7"], 0.0, 2, false, true), ["8", "9"]);
        assert_eq!(go(&["7"], 0.0, 2, true, true), ["6", "5"]);
        // No one step: the cells repeat.
        assert_eq!(go(&["1", "2", "9"], 0.0, 4, false, false), ["<1>", "<2>", "<9>", "<1>"]);
        assert_eq!(go(&["1", "2"], 0.0, 2, false, true), ["<1>", "<2>"]);
    }

    #[test]
    fn dates_go_on_by_days_and_months() {
        let d = |y, m, d| format_number(serial_from_ymd(y, m, d));
        assert_eq!(go(&[&d(2026, 12, 30)], 1.0, 3, false, false), [d(2026, 12, 31), d(2027, 1, 1), d(2027, 1, 2)]);
        assert_eq!(go(&[&d(2026, 1, 31), &d(2026, 2, 28)], 1.0, 2, false, false), [d(2026, 3, 31), d(2026, 4, 30)]);
        assert_eq!(go(&[&d(2026, 1, 1), &d(2026, 1, 8)], 1.0, 1, false, false), [d(2026, 1, 15)]);
        assert_eq!(go(&["2026-02-28"], 0.0, 1, false, false), ["2026-03-01"]);
        assert_eq!(go(&["31/12/2026"], 0.0, 1, false, false), ["01/01/2027"]);
        assert_eq!(go(&[&d(2026, 12, 30)], 1.0, 1, false, true), [format!("<{}>", d(2026, 12, 30))]);
    }

    #[test]
    fn names_and_numbered_texts() {
        assert_eq!(go(&["Sabato"], 0.0, 3, false, false), ["Domenica", "Lunedì", "Martedì"]);
        assert_eq!(go(&["lunedì"], 0.0, 1, true, false), ["domenica"]);
        assert_eq!(go(&["venerdì", "domenica"], 0.0, 2, false, false), ["martedì", "giovedì"]);
        assert_eq!(go(&["Item 09"], 0.0, 2, false, false), ["Item 10", "Item 11"]);
        assert_eq!(go(&["Item 10", "Item 09"], 0.0, 1, true, false), ["Item 08"]);
        assert_eq!(go(&["Q1", "Q3"], 0.0, 1, false, false), ["Q5"]);
        assert_eq!(go(&["=A1+1"], 0.0, 1, false, false), ["<=A1+1>"]);
        // Mixed cells: each goes its own way.
        assert_eq!(go(&["Item 1", "5", "x"], 0.0, 4, false, false), ["Item 2", "<5>", "<x>", "Item 3"]);
        assert_eq!(go(&["", "3"], 0.0, 2, false, false), ["<>", "<3>"]);
    }
}
