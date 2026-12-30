//! Cells as a person types and reads them (LiteAura's `web/sheet.js`): decimal
//! comma and `;` in the languages that write them, dates in the language's order,
//! and what a cell shows for its value and number format. What is stored stays the
//! same in every language.

use crate::engine::{self, Value};
use crate::numfmt::{self, NumFormat, Out, Words};

/// How a language writes numbers and dates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Locale {
    pub decimal: char,
    pub group: char,
    /// Between day, month and year; `ymd` puts the year first.
    date: char,
    order: Order,
    yes: &'static str,
    no: &'static str,
    words: Words,
    /// The workbook counts its dates from 1904.
    pub since_1904: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Order {
    Dmy,
    Mdy,
    Ymd,
}

const NARROW: char = '\u{202f}';
const NBSP: char = '\u{a0}';

impl Locale {
    /// For a language code; `yes` and `no` name TRUE and FALSE in it.
    pub fn of(lang: &str, yes: &'static str, no: &'static str) -> Locale {
        use Order::{Dmy, Mdy, Ymd};
        let (decimal, group, date, order) = match lang.split(['-', '_']).next().unwrap_or("en") {
            "en" => ('.', ',', '/', Mdy),
            "ga" | "mt" => ('.', ',', '/', Dmy),
            "fr" => (',', NARROW, '/', Dmy),
            "it" | "es" | "pt" | "el" => (',', '.', '/', Dmy),
            "nl" => (',', '.', '-', Dmy),
            "de" | "da" | "hr" | "ro" | "sl" => (',', '.', '.', Dmy),
            "hu" => (',', NBSP, '.', Ymd),
            "lt" | "sv" => (',', NBSP, '-', Ymd),
            _ => (',', NBSP, '.', Dmy),
        };
        Locale { decimal, group, date, order, yes, no, words: Words { decimal, group, date, ..Words::EN }, since_1904: false }
    }

    /// The names of months and days, whole and short, commas between them, from Monday.
    pub fn names(mut self, months: [&'static str; 2], days: [&'static str; 2]) -> Locale {
        if [months, days].concat().iter().zip([12, 12, 7, 7]).all(|(l, n)| l.split(',').count() == n) {
            self.words = Words { months: months[0], months_short: months[1], days: days[0], days_short: days[1], ..self.words };
        }
        self
    }

    fn grouped(&self, digits: &str) -> String {
        let (int, frac) = digits.split_once('.').unwrap_or((digits, ""));
        let mut out = String::with_capacity(digits.len() + 4);
        for (i, c) in int.chars().enumerate() {
            if i > 0 && (int.len() - i) % 3 == 0 {
                out.push(self.group);
            }
            out.push(c);
        }
        if !frac.is_empty() {
            out.push(self.decimal);
            out.push_str(frac);
        }
        out
    }

    /// A number with `decimals` decimals.
    pub fn fixed(&self, n: f64, decimals: usize, group: bool) -> String {
        let (int, frac) = numfmt::digits(n, decimals, 0);
        let s = format!("{}{}{frac}", if int.is_empty() { "0" } else { &int }, if decimals > 0 { "." } else { "" });
        let zero = s.bytes().all(|b| b == b'0' || b == b'.');
        let body = if group { self.grouped(&s) } else { s.replace('.', &self.decimal.to_string()) };
        if n < 0.0 && !zero {
            format!("-{body}")
        } else {
            body
        }
    }

    /// A plain number: up to ten decimals, very big and small ones with an exponent.
    pub fn number(&self, n: f64) -> String {
        if !n.is_finite() {
            return "#NUM!".into();
        }
        let a = n.abs();
        if a != 0.0 && !(1e-9..1e15).contains(&a) {
            let s = format!("{n:.6e}");
            let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
            return format!("{}E{e}", trim(m).replace('.', &self.decimal.to_string()));
        }
        // A number has fifteen digits to trust: what comes after is how it is stored.
        let whole = if a < 1.0 { 1 } else { a.log10() as usize + 1 };
        let s = format!("{a:.*}", 10.min(15usize.saturating_sub(whole)));
        let body = self.grouped(trim(&s));
        if n < 0.0 && body != "0" {
            format!("-{body}")
        } else {
            body
        }
    }

    pub fn date(&self, n: f64) -> String {
        numfmt::since_1904(self.since_1904);
        let (y, m, d) = numfmt::ymd_from_serial(n);
        let s = self.date;
        match self.order {
            Order::Dmy => format!("{d:02}{s}{m:02}{s}{y:04}"),
            Order::Mdy => format!("{m:02}{s}{d:02}{s}{y:04}"),
            Order::Ymd => format!("{y:04}{s}{m:02}{s}{d:02}"),
        }
    }

    /// A number under a cell's format; `None` when the format says nothing about it.
    pub fn with_format(&self, n: f64, f: &NumFormat) -> Option<String> {
        self.under(n, f).map(|o| o.text)
    }

    fn under(&self, n: f64, f: &NumFormat) -> Option<Out> {
        if let Some(c) = f.code.as_deref().filter(|c| !c.is_empty()) {
            numfmt::since_1904(self.since_1904);
            return Some(numfmt::show(n, c, &self.words));
        }
        let dec = |d: u8| f.decimals.unwrap_or(d).min(10) as usize;
        let text = match f.kind.as_str() {
            "number" => self.fixed(n, dec(2), f.thousands),
            "percent" => format!("{}%", self.fixed(n * 100.0, dec(0), true)),
            "currency" => {
                let sym = f.symbol.as_deref().unwrap_or("€");
                let body = self.fixed(n.abs(), dec(2), true);
                let sign = if n < 0.0 { "-" } else { "" };
                if sym == "€" {
                    format!("{sign}{body} €")
                } else {
                    format!("{sign}{sym}{body}")
                }
            }
            "date" => self.date(n),
            "time" => {
                let (h, m, s) = numfmt::hms_from_serial(n);
                format!("{h:02}:{m:02}:{s:02}")
            }
            "datetime" => {
                let (h, m, _) = numfmt::hms_from_serial(n);
                format!("{} {h:02}:{m:02}", self.date(n))
            }
            _ => return None,
        };
        Some(Out { text, ..Out::default() })
    }

    /// What a cell shows.
    pub fn shown(&self, raw: &str, value: Option<&Value>, num: Option<&NumFormat>) -> String {
        self.seen(raw, value, num).text
    }

    /// What a cell shows, with what its format says of the color and of filling the cell.
    pub fn seen(&self, raw: &str, value: Option<&Value>, num: Option<&NumFormat>) -> Out {
        let plain = |text: String| Out { text, ..Out::default() };
        if raw.is_empty() {
            return Out::default();
        }
        let typed = raw.strip_prefix('\'').unwrap_or(raw);
        let code = num.and_then(|f| f.code.as_deref()).filter(|c| !c.is_empty());
        if num.is_some_and(|f| f.kind == "text") && code.is_none() {
            return plain(typed.to_string());
        }
        if let (Some(Value::Number(n)), Some(f)) = (value, num) {
            if let Some(s) = self.under(*n, f) {
                return s;
            }
        }
        let formula = raw.trim_start().starts_with('=');
        let as_text = |t: String| code.and_then(|c| numfmt::show_text(&t, c)).unwrap_or_else(|| plain(t));
        match value {
            Some(Value::Bool(b)) => as_text((if *b { self.yes } else { self.no }).to_string()),
            Some(Value::Number(n)) if formula => plain(self.number(*n)),
            Some(Value::Text(t)) if code.is_some() => as_text(if formula { t.clone() } else { typed.to_string() }),
            Some(Value::Number(_)) | None if !formula => plain(self.plain(typed)),
            Some(Value::Empty) | None => Out::default(),
            Some(v) => plain(v.to_text()),
        }
    }

    /// A typed number in the language: `1000000` as `1.000.000`, `2.50` as `2,50`.
    fn plain(&self, text: &str) -> String {
        let Some((lead, digits, tail)) = decorated(text) else { return text.to_string() };
        let Some(n) = canonical(digits, '.').or_else(|| canonical(digits, self.decimal)) else { return text.to_string() };
        // A leading zero (a postcode, a code) is not a quantity.
        if n.len() > 1 && n.starts_with('0') && n.as_bytes()[1].is_ascii_digit() {
            return text.to_string();
        }
        format!("{lead}{}{tail}", self.grouped(&n))
    }

    /// What was typed, as it is stored.
    pub fn stored(&self, input: &str) -> String {
        let s = input.trim();
        if s.starts_with('=') {
            return self.formula_in(s);
        }
        match decorated(s) {
            Some((lead, digits, tail)) => match canonical(digits, self.decimal) {
                Some(n) => format!("{lead}{n}{tail}").trim().to_string(),
                None => s.to_string(),
            },
            None => s.to_string(),
        }
    }

    /// What was typed into a cell with a format: a date cell takes dates, a percent
    /// cell percents, a text cell text.
    pub fn stored_as(&self, input: &str, num: Option<&NumFormat>) -> String {
        let s = input.trim();
        let Some(f) = num.filter(|_| !s.is_empty() && !s.starts_with('=')) else { return self.stored(input) };
        match f.kind.as_str() {
            "text" => {
                if matches!(engine::parse_value(s), Value::Text(_)) {
                    s.to_string()
                } else {
                    format!("'{s}")
                }
            }
            "date" | "time" | "datetime" => self.parse_date(s).map(engine::format_number).unwrap_or_else(|| self.stored(input)),
            "percent" if !s.ends_with('%') => {
                let n = self.stored(s);
                if matches!(engine::parse_value(&n), Value::Number(_)) {
                    format!("{n}%")
                } else {
                    n
                }
            }
            _ => self.stored(input),
        }
    }

    /// A stored value as it is edited.
    pub fn editable(&self, stored: &str, value: Option<&Value>, num: Option<&NumFormat>) -> String {
        if stored.trim_start().starts_with('=') {
            return self.formula_out(stored.trim());
        }
        if let (Some(Value::Number(n)), Some(f)) = (value, num) {
            if f.is_date_like() {
                return self.moment(*n, f);
            }
        }
        if self.decimal != ',' {
            return stored.to_string();
        }
        match decorated(stored) {
            Some((lead, digits, tail)) if digits.bytes().all(|b| b.is_ascii_digit() || b == b'.') && digits.matches('.').count() <= 1 => format!("{lead}{}{tail}", digits.replace('.', ",")),
            _ => stored.to_string(),
        }
    }

    /// A date or time in full, the way [`Self::parse_date`] reads it: what a format leaves
    /// out would be lost by editing the cell.
    fn moment(&self, n: f64, f: &NumFormat) -> String {
        let ms = ((n - n.floor()) * 86_400_000.0).round() as u64;
        let (day, ms) = (n.floor() + (ms / 86_400_000) as f64, ms % 86_400_000);
        let secs = ms / 1000;
        let goes_on = f.kind == "time" && f.code.as_deref().is_some_and(|c| numfmt::sections(c).0.iter().any(|s| s.toks.iter().any(|t| matches!(t, numfmt::Tok::Date { whole: true, .. }))));
        let clock = |h: u64| {
            let part = if ms % 1000 > 0 { format!(".{:03}", ms % 1000) } else { String::new() };
            let short = f.kind == "datetime" && secs % 60 == 0 && part.is_empty();
            format!("{h:02}:{:02}{}{part}", secs / 60 % 60, if short { String::new() } else { format!(":{:02}", secs % 60) })
        };
        match f.kind.as_str() {
            _ if n < 0.0 => self.number(n),
            "time" if day == 0.0 || goes_on => clock(day as u64 * 24 + secs / 3600),
            "date" if ms == 0 => self.date(day),
            _ => format!("{} {}", self.date(day), clock(secs / 3600)),
        }
    }

    /// A date or time typed in the language's order (ISO dates too), as a serial.
    pub fn parse_date(&self, s: &str) -> Option<f64> {
        numfmt::since_1904(self.since_1904);
        let (day, time) = match s.split_once([' ', 'T']) {
            Some((d, t)) => (d, t.trim()),
            None if s.contains(':') => ("", s),
            None => (s, ""),
        };
        let mut serial = 0.0;
        if !time.is_empty() {
            let (time, part) = match time.split_once(['.', self.decimal]) {
                Some((t, p)) if t.matches(':').count() == 2 && !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (t, format!("0.{p}").parse().unwrap_or(0.0)),
                _ => (time, 0.0),
            };
            let p: Vec<u32> = time.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
            let (h, m, sec) = match p[..] {
                [h, m] => (h, m, 0),
                [h, m, s] => (h, m, s),
                _ => return None,
            };
            // More than a day of hours is a time that goes on.
            if h > if day.is_empty() { 99_999 } else { 23 } || m > 59 || sec > 59 {
                return None;
            }
            serial = (f64::from(h * 3600 + m * 60 + sec) + part) / 86400.0;
        }
        if day.is_empty() {
            return (!time.is_empty()).then_some(serial);
        }
        let p: Vec<i64> = day.trim_end_matches('.').split(['/', '.', '-']).map(|x| x.trim().parse().ok()).collect::<Option<_>>()?;
        let [a, b, c] = p[..] else { return None };
        let (y, m, d) = if day.find(['/', '.', '-']) == Some(4) {
            (a, b, c)
        } else if self.order == Order::Mdy && day.contains('/') {
            (c, a, b)
        } else {
            (c, b, a)
        };
        let y = if y < 100 { y + 2000 } else { y };
        if !(1..=12).contains(&m) || !(1..=31).contains(&d) {
            return None;
        }
        let n = numfmt::serial_from_ymd(y, m, d);
        (numfmt::ymd_from_serial(n) == (y, m as u32, d as u32)).then_some(n + serial)
    }

    fn formula_in(&self, src: &str) -> String {
        let comma = self.decimal == ',';
        map_formula(
            src,
            |s, i| {
                let mut j = i;
                while j < s.len() && (s[j].is_ascii_digit() || s[j] == '.') {
                    j += 1;
                }
                let mut text: String = s[i..j].iter().collect();
                if comma && s.get(j) == Some(&',') && s.get(j + 1).is_some_and(char::is_ascii_digit) && !text.contains('.') {
                    let mut k = j + 1;
                    while k < s.len() && s[k].is_ascii_digit() {
                        k += 1;
                    }
                    text.push('.');
                    text.extend(&s[j + 1..k]);
                    j = k;
                }
                (text, j)
            },
            |c| if c == ';' { ',' } else { c },
        )
    }

    fn formula_out(&self, src: &str) -> String {
        if self.decimal != ',' {
            return src.to_string();
        }
        map_formula(
            src,
            |s, i| {
                let mut j = i;
                while j < s.len() && (s[j].is_ascii_digit() || s[j] == '.') {
                    j += 1;
                }
                (s[i..j].iter().collect::<String>().replace('.', ","), j)
            },
            |c| if c == ',' { ';' } else { c },
        )
    }
}

fn trim(s: &str) -> &str {
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.')
    } else {
        s
    }
}

/// Walks a formula outside its strings, sheet names and words.
fn map_formula(src: &str, number: impl Fn(&[char], usize) -> (String, usize), other: impl Fn(char) -> char) -> String {
    let s: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    while i < s.len() {
        let c = s[i];
        if c == '"' || c == '\'' {
            let mut j = i + 1;
            while j < s.len() {
                if s[j] == c {
                    if s.get(j + 1) == Some(&c) {
                        j += 2;
                        continue;
                    }
                    j += 1;
                    break;
                }
                j += 1;
            }
            out.extend(&s[i..j]);
            i = j;
        } else if c.is_alphabetic() || c == '_' || c == '$' {
            let mut j = i;
            while j < s.len() && (s[j].is_alphanumeric() || matches!(s[j], '_' | '$' | '.')) {
                j += 1;
            }
            out.extend(&s[i..j]);
            i = j;
        } else if c.is_ascii_digit() {
            let (t, j) = number(&s, i);
            out.push_str(&t);
            i = j;
        } else {
            out.push(other(c));
            i += 1;
        }
    }
    out
}

/// A number with what may stand around it: sign, currency, percent.
fn decorated(s: &str) -> Option<(&str, &str, &str)> {
    let from = s.find(|c: char| c.is_ascii_digit())?;
    let to = s.rfind(|c: char| c.is_ascii_digit())? + 1;
    let (lead, digits, tail) = (&s[..from], &s[from..to], &s[to..]);
    let money = |c: char| "€$£¥".contains(c);
    let ok_lead = lead.chars().all(|c| c.is_whitespace() || money(c) || c == '+' || c == '-') && lead.chars().filter(|c| "+-".contains(*c)).count() <= 1 && lead.chars().filter(|c| money(*c)).count() <= 1;
    let ok_tail = tail.chars().all(|c| c.is_whitespace() || money(c) || c == '%') && tail.chars().filter(|c| !c.is_whitespace()).count() <= 2;
    let ok = digits.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | ' ' | NBSP | NARROW | '\''));
    (ok_lead && ok_tail && ok).then_some((lead, digits, tail))
}

/// The digits as typed, as `1234.50`; `None` when they are not one number.
fn canonical(part: &str, decimal: char) -> Option<String> {
    let by_three = |s: &str, mark: &[char]| {
        let mut p = s.split(mark);
        let first = p.next().unwrap_or("");
        let rest: Vec<&str> = p.collect();
        !rest.is_empty() && (1..=3).contains(&first.len()) && rest.iter().all(|r| r.len() == 3)
    };
    let spaces = [' ', NBSP, NARROW, '\''];
    let int_part = part.split(['.', ',']).next().unwrap_or("");
    if part.contains(spaces) && !by_three(int_part, &spaces) {
        return None;
    }
    let s: String = part.chars().filter(|c| !spaces.contains(c)).collect();
    let dec = if decimal == ',' { ',' } else { '.' };
    let other = if dec == ',' { '.' } else { ',' };
    let split = |s: &str, m: char| {
        let mut p = s.split(m);
        match (p.next(), p.next(), p.next()) {
            (Some(a), Some(b), None) => Some((a.to_string(), b.to_string())),
            _ => None,
        }
    };
    let (int, frac) = if s.contains(dec) {
        let (int, frac) = split(&s, dec)?;
        if frac.contains(other) || (int.contains(other) && !by_three(&int, &[other])) {
            return None;
        }
        (int.replace(other, ""), Some(frac))
    } else if by_three(&s, &[other]) {
        (s.replace(other, ""), None)
    } else if s.contains(other) {
        let (int, frac) = split(&s, other)?;
        (int, Some(frac))
    } else {
        (s, None)
    };
    Some(match frac {
        Some(f) => format!("{}.{f}", if int.is_empty() { "0" } else { &int }),
        None => int,
    })
}

/// Rows of cells as other programs exchange them: tabs, quotes around a cell with
/// tabs, quotes or line breaks.
pub fn to_tsv(rows: &[Vec<String>]) -> String {
    let cell = |s: &String| if s.contains(['\t', '\n', '"']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.clone() };
    rows.iter().map(|r| r.iter().map(cell).collect::<Vec<_>>().join("\t")).collect::<Vec<_>>().join("\n")
}

pub fn from_tsv(text: &str) -> Vec<Vec<String>> {
    let text = text.replace("\r\n", "\n");
    let mut rows = vec![vec![String::new()]];
    let mut chars = text.trim_end_matches('\n').chars().peekable();
    let mut quoted = false;
    while let Some(c) = chars.next() {
        let cell = rows.last_mut().and_then(|r| r.last_mut()).expect("a cell");
        match c {
            '"' if quoted => {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    cell.push('"');
                } else {
                    quoted = false;
                }
            }
            '"' if cell.is_empty() => quoted = true,
            '\t' if !quoted => rows.last_mut().expect("a row").push(String::new()),
            '\n' if !quoted => rows.push(vec![String::new()]),
            c => cell.push(c),
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn it() -> Locale {
        Locale::of("it", "VERO", "FALSO")
    }
    fn en() -> Locale {
        Locale::of("en", "TRUE", "FALSE")
    }

    #[test]
    fn typing_in_italian() {
        let l = it();
        for (typed, stored) in [("2,50", "2.50"), ("1.000", "1000"), ("1.20", "1.20"), ("€ 1.234,5", "€ 1234.5"), ("10,5%", "10.5%"), ("333 1234567", "333 1234567"), ("1 000", "1000"), ("ciao", "ciao"), ("-3,1", "-3.1"), ("1,2,3", "1,2,3")] {
            assert_eq!(l.stored(typed), stored, "{typed}");
        }
        assert_eq!(l.stored("=ROUND(B5;1,22)+SOMMA(A1:A3)&\"a;b,c\""), "=ROUND(B5,1.22)+SOMMA(A1:A3)&\"a;b,c\"");
        assert_eq!(l.editable("=ROUND(B5,1.22)", None, None), "=ROUND(B5;1,22)");
        assert_eq!(l.editable("2.50", None, None), "2,50");
        assert_eq!(en().stored("1,234.50"), "1234.50");
        assert_eq!(en().stored("=SUM(A1,2)"), "=SUM(A1,2)");
    }

    #[test]
    fn what_cells_show() {
        let l = it();
        let n = |v: f64| Value::Number(v);
        assert_eq!(l.shown("1000000", Some(&n(1e6)), None), "1.000.000");
        assert_eq!(l.shown("2.50", Some(&n(2.5)), None), "2,50");
        assert_eq!(l.shown("=1/3", Some(&n(1.0 / 3.0)), None), "0,3333333333");
        assert_eq!(l.shown("007", Some(&n(7.0)), None), "007");
        assert_eq!(l.shown("'12", Some(&Value::Text("12".into())), None), "12");
        assert_eq!(l.shown("=A1", Some(&Value::Bool(true)), None), "VERO");
        let f = |k: &str, d| NumFormat { kind: k.into(), decimals: d, thousands: true, ..Default::default() };
        assert_eq!(l.shown("=x", Some(&n(-1234.5)), Some(&f("currency", None))), "-1.234,50 €");
        assert_eq!(l.shown("0.5", Some(&n(0.5)), Some(&f("percent", Some(1)))), "50,0%");
        assert_eq!(en().number(1e20), "1E20");
        assert_eq!(l.number(-0.00000000001), "-1E-11");
    }

    #[test]
    fn codes_in_the_language() {
        let l = it().names(["gennaio,febbraio,marzo,aprile,maggio,giugno,luglio,agosto,settembre,ottobre,novembre,dicembre", "gen,feb,mar,apr,mag,giu,lug,ago,set,ott,nov,dic"], ["lunedì,martedì,mercoledì,giovedì,venerdì,sabato,domenica", "lun,mar,mer,gio,ven,sab,dom"]);
        let f = |c: &str| NumFormat::from_code(c).unwrap();
        let n = |v: f64| Value::Number(v);
        for (v, c, s) in [(-1234.5, "#,##0.00_);[Red]\\(#,##0.00\\)", "(1.234,50)"), (45000.0, "dddd d mmmm yyyy", "mercoledì 15 marzo 2023"), (45000.0, "[$-409]ddd d-mmm-yy", "Wed 15-Mar-23"), (0.5, "# ?/?", " 1/2"), (1e6, "0.00E+00", "1,00E+06")] {
            assert_eq!(l.shown("=x", Some(&n(v)), Some(&f(c))), s, "{c}");
        }
        assert_eq!(l.seen("=x", Some(&n(-1.0)), Some(&f("0;[Red]-0"))).color.as_deref(), Some("#ff0000"));
        assert_eq!(l.shown("abc", Some(&Value::Text("abc".into())), Some(&f("0;-0;0;\"<\"@\">\""))), "<abc>");
        assert_eq!(l.shown("=x", Some(&Value::Bool(true)), Some(&f("0.00"))), "VERO");
        assert_eq!((l.fixed(2.5, 0, false), l.fixed(1.005, 2, false), l.fixed(-0.001, 2, false)), ("3".into(), "1,01".into(), "0,00".into()));
        // Editing keeps what the format does not show.
        for (v, c) in [(3.5, "[h]:mm"), (45000.75, "d-mmm"), (0.25, "h:mm"), (45000.0, "mmm-yy"), (45000.25, "h:mm")] {
            let e = l.editable(&v.to_string(), Some(&n(v)), Some(&f(c)));
            assert_eq!(l.stored_as(&e, Some(&f(c))), v.to_string(), "{e}");
        }
        let old = Locale { since_1904: true, ..l };
        assert_eq!((old.date(0.0), old.parse_date("02/01/1904")), ("01/01/1904".into(), Some(1.0)));
        assert_eq!(l.date(0.0), "30/12/1899");
    }

    #[test]
    fn dates_both_ways() {
        let l = it();
        let f = NumFormat { kind: "date".into(), ..Default::default() };
        let s = l.stored_as("21/12/2026", Some(&f));
        let n: f64 = s.parse().unwrap();
        assert_eq!(l.with_format(n, &f).unwrap(), "21/12/2026");
        assert_eq!(l.editable(&s, Some(&Value::Number(n)), Some(&f)), "21/12/2026");
        assert_eq!(en().parse_date("12/21/2026"), Some(n));
        assert_eq!(en().parse_date("2026-12-21"), Some(n));
        assert_eq!(l.parse_date("31/02/2026"), None);
        assert_eq!(l.parse_date("12:00"), Some(0.5));
        assert_eq!(Locale::of("hu", "", "").with_format(n, &f).unwrap(), "2026.12.21");
        let p = NumFormat { kind: "percent".into(), ..Default::default() };
        assert_eq!(l.stored_as("12,5", Some(&p)), "12.5%");
        let t = NumFormat { kind: "text".into(), ..Default::default() };
        assert_eq!(l.stored_as("0123", Some(&t)), "'0123");
    }

    #[test]
    fn tsv_both_ways() {
        let rows = vec![vec!["a".to_string(), "b\"c\nd".into()], vec!["".into(), "1\t2".into()]];
        assert_eq!(from_tsv(&to_tsv(&rows)), rows);
        assert_eq!(from_tsv("1\t2\r\n3\t4\r\n"), vec![vec!["1", "2"], vec!["3", "4"]]);
    }
}
