//! Number formats: the structured model a cell carries (`NumFormat`), the
//! spreadsheet format codes `.xlsx` and `TEXT()` speak (`#,##0.00`,
//! `0.0%`, `dd/mm/yyyy`), and date serials.
//!
//! Dates are numbers, as in every spreadsheet: days since 1899-12-30 (so
//! 1 is 1899-12-31 and 45000 is 2023-03-15), the time of day the fraction.
//! The window, `.xlsx` and `.ods` all read them that way.

use serde::{Deserialize, Serialize};

/// How a cell shows its number. `kind` is one of `general`, `number`,
/// `percent`, `currency`, `date`, `time`, `datetime`, `text`; `code` keeps a
/// format code imported from a file that the model does not describe, so it
/// is written back unchanged.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NumFormat {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decimals: Option<u8>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub thousands: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

pub const KINDS: &[&str] = &["general", "number", "percent", "currency", "date", "time", "datetime", "text"];

impl NumFormat {
    pub fn is_date_like(&self) -> bool {
        matches!(self.kind.as_str(), "date" | "time" | "datetime")
    }

    /// The format code for `.xlsx` (and the `.ods` style builder).
    pub fn code(&self) -> String {
        if let Some(c) = &self.code {
            if !c.is_empty() {
                return c.clone();
            }
        }
        let decimals = |d: Option<u8>, default: u8| {
            let d = d.unwrap_or(default).min(10) as usize;
            if d == 0 { String::new() } else { format!(".{}", "0".repeat(d)) }
        };
        match self.kind.as_str() {
            "number" => format!("{}{}", if self.thousands { "#,##0" } else { "0" }, decimals(self.decimals, 2)),
            "percent" => format!("0{}%", decimals(self.decimals, 0)),
            "currency" => {
                let sym = self.symbol.clone().unwrap_or_else(|| "€".into());
                let body = format!("#,##0{}", decimals(self.decimals, 2));
                if sym == "€" {
                    format!("{body} \"€\"")
                } else {
                    format!("\"{sym}\"{body}")
                }
            }
            "date" => "yyyy-mm-dd".into(),
            "time" => "hh:mm:ss".into(),
            "datetime" => "yyyy-mm-dd hh:mm".into(),
            "text" => "@".into(),
            _ => "General".into(),
        }
    }

    /// The model for a format code read from a file: what it can describe
    /// (decimals, grouping, percent, a currency sign, dates and times), with
    /// the code itself kept when the model would not write it back the same.
    pub fn from_code(code: &str) -> Option<NumFormat> {
        let c = code.trim();
        if c.is_empty() || c.eq_ignore_ascii_case("general") {
            return None;
        }
        if c == "@" {
            return Some(NumFormat { kind: "text".into(), ..Default::default() });
        }
        let first = split_sections(c).into_iter().next().unwrap_or_default();
        let plain = strip_literals(&first);
        let lower = plain.to_ascii_lowercase();
        let has_date = lower.contains('y') || lower.contains('d');
        let has_time = lower.contains('h') || lower.contains('s');
        if has_date || has_time {
            let kind = match (has_date, has_time) {
                (true, true) => "datetime",
                (true, false) => "date",
                _ => "time",
            };
            return Some(NumFormat { kind: kind.into(), code: Some(c.to_string()), ..Default::default() });
        }
        if !plain.contains('0') && !plain.contains('#') {
            return None;
        }
        let decimals = plain
            .split_once('.')
            .map(|(_, d)| d.chars().take_while(|ch| matches!(ch, '0' | '#')).count() as u8)
            .unwrap_or(0);
        let thousands = plain.contains(',');
        let symbol = ["€", "$", "£", "¥"].iter().find(|s| first.contains(*s)).map(|s| s.to_string());
        let mut nf = if plain.contains('%') {
            NumFormat { kind: "percent".into(), decimals: Some(decimals), ..Default::default() }
        } else if let Some(sym) = symbol {
            NumFormat { kind: "currency".into(), decimals: Some(decimals), thousands: true, symbol: Some(sym), ..Default::default() }
        } else {
            NumFormat { kind: "number".into(), decimals: Some(decimals), thousands, ..Default::default() }
        };
        if nf.code() != c {
            nf.code = Some(c.to_string());
        }
        Some(nf)
    }
}

/// A format's sections (`pos;neg;zero;text`), split outside quotes.
fn split_sections(code: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    let mut chars = code.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                quoted = !quoted;
                out.last_mut().unwrap().push(c);
            }
            '\\' if !quoted => {
                out.last_mut().unwrap().push(c);
                if let Some(n) = chars.next() {
                    out.last_mut().unwrap().push(n);
                }
            }
            ';' if !quoted => out.push(String::new()),
            _ => out.last_mut().unwrap().push(c),
        }
    }
    out
}

/// The placeholders of a section without quoted text, escapes and brackets.
fn strip_literals(section: &str) -> String {
    let mut out = String::new();
    let mut chars = section.chars();
    let mut quoted = false;
    let mut bracket = false;
    while let Some(c) = chars.next() {
        if quoted {
            if c == '"' {
                quoted = false;
            }
            continue;
        }
        if bracket {
            if c == ']' {
                bracket = false;
            }
            continue;
        }
        match c {
            '"' => quoted = true,
            '[' => bracket = true,
            '\\' | '_' | '*' => {
                chars.next();
            }
            _ => out.push(c),
        }
    }
    out
}

/* ── dates ──────────────────────────────────────────────────── */

/// Days from 1970-01-01 to a civil date (proleptic Gregorian).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil date of a day count from 1970-01-01.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Day 0 of the serial (1899-12-30) counted from 1970-01-01.
const SERIAL_EPOCH: i64 = -25_569;

/// A date as a serial; months and days out of range roll over (`DATE(2026,
/// 13, 1)` is 2027-01-01, day 0 the last day of the month before).
pub fn serial_from_ymd(y: i64, m: i64, d: i64) -> f64 {
    let total = y * 12 + (m - 1);
    let (y, m) = (total.div_euclid(12), total.rem_euclid(12) + 1);
    (days_from_civil(y, m, 1) + (d - 1) - SERIAL_EPOCH) as f64
}

pub fn ymd_from_serial(serial: f64) -> (i64, u32, u32) {
    civil_from_days(serial.floor() as i64 + SERIAL_EPOCH)
}

/// Hours, minutes, seconds of a serial's fraction (rounded to the second).
pub fn hms_from_serial(serial: f64) -> (u32, u32, u32) {
    let secs = ((serial - serial.floor()) * 86_400.0).round() as u32 % 86_400;
    (secs / 3600, secs / 60 % 60, secs % 60)
}

/// What comes before `AM` or `PM`, and whether it is `PM`.
fn half_of_day(s: &str) -> Option<(&str, bool)> {
    let at = s.len().checked_sub(2).filter(|a| s.is_char_boundary(*a))?;
    let late = match s[at..].to_ascii_uppercase().as_str() {
        "AM" => false,
        "PM" => true,
        _ => return None,
    };
    let rest = s[..at].trim_end();
    rest.ends_with(|c: char| c.is_ascii_digit()).then_some((rest, late))
}

/// `2026-03-15`, `2026-03-15 14:30`, `15/03/2026`, `14:30`, `14:30:05`
/// as a serial; None for anything else.
pub fn parse_date_text(s: &str) -> Option<f64> {
    let s = s.trim();
    // `6:45 PM`, `4PM`
    if let Some((rest, late)) = half_of_day(s) {
        let (day, time) = match rest.rsplit_once(' ') {
            Some((d, t)) if d.contains(['-', '/']) => (parse_date_text(d)?, t),
            _ => (0.0, rest),
        };
        let (h, tail) = time.split_once(':').unwrap_or((time, "0"));
        let h = h.trim().parse::<u32>().ok().filter(|h| (1..=12).contains(h))?;
        return Some(day + parse_date_text(&format!("{}:{tail}", h % 12 + if late { 12 } else { 0 }))?);
    }
    let (date_part, time_part) = match s.split_once(' ') {
        Some((d, t)) if d.contains(['-', '/']) => (Some(d), Some(t)),
        _ if s.contains(':') && !s.contains(['-', '/']) => (None, Some(s)),
        _ => (Some(s), None),
    };
    let mut serial = 0.0;
    if let Some(d) = date_part {
        let parts: Vec<&str> = d.split(['-', '/', '.']).collect();
        if parts.len() != 3 || !parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
            return None;
        }
        let n: Vec<i64> = parts.iter().map(|p| p.parse().unwrap_or(0)).collect();
        let (y, m, day) = if parts[0].len() == 4 { (n[0], n[1], n[2]) } else if parts[2].len() == 4 { (n[2], n[1], n[0]) } else { return None };
        if !(1..=12).contains(&m) || !(1..=31).contains(&day) {
            return None;
        }
        serial = serial_from_ymd(y, m, day);
    }
    if let Some(t) = time_part {
        let parts: Vec<&str> = t.split(':').collect();
        if !(2..=3).contains(&parts.len()) {
            return None;
        }
        let n: Vec<f64> = parts.iter().map(|p| p.trim().parse::<f64>()).collect::<Result<_, _>>().ok()?;
        if n[0] >= 24.0 || n[1] >= 60.0 || n.get(2).copied().unwrap_or(0.0) >= 60.0 {
            return None;
        }
        serial += (n[0] * 3600.0 + n[1] * 60.0 + n.get(2).copied().unwrap_or(0.0)) / 86_400.0;
    }
    Some(serial)
}

/* ── format codes (TEXT) ────────────────────────────────────── */

const MONTHS: [&str; 12] = [
    "January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December",
];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

/// A number shown through a format code, as `TEXT(n, code)` does.
pub fn format_with_code(n: f64, code: &str) -> String {
    let sections = split_sections(code);
    let (section, value, sign) = if n < 0.0 && sections.len() > 1 {
        (sections[1].clone(), -n, "")
    } else if n == 0.0 && sections.len() > 2 {
        (sections[2].clone(), n, "")
    } else {
        (sections[0].clone(), n.abs(), if n < 0.0 { "-" } else { "" })
    };
    if section.trim().eq_ignore_ascii_case("general") || section.trim().is_empty() {
        return format!("{sign}{}", crate::engine::format_number(value));
    }
    let lower = strip_literals(&section).to_ascii_lowercase();
    if lower.contains('y') || lower.contains('d') || lower.contains('h') || lower.contains('s') {
        return format!("{sign}{}", format_date(value, &section));
    }
    format!("{sign}{}", format_numeric(value, &section))
}

enum Piece {
    Lit(String),
    Tok(String),
}

/// A section as literal text and format tokens.
fn pieces(section: &str, token_chars: &[char]) -> Vec<Piece> {
    let chars: Vec<char> = section.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '"' => {
                let mut s = String::new();
                i += 1;
                while i < chars.len() && chars[i] != '"' {
                    s.push(chars[i]);
                    i += 1;
                }
                i += 1;
                out.push(Piece::Lit(s));
            }
            '\\' => {
                if let Some(n) = chars.get(i + 1) {
                    out.push(Piece::Lit(n.to_string()));
                }
                i += 2;
            }
            '_' | '*' => i += 2,
            '[' => {
                let end = chars[i..].iter().position(|ch| *ch == ']').map(|p| i + p).unwrap_or(chars.len());
                let inner: String = chars[i + 1..end.min(chars.len())].iter().collect();
                // `[$€-410]`: the currency sign; colours and conditions drop.
                if let Some(rest) = inner.strip_prefix('$') {
                    out.push(Piece::Lit(rest.split('-').next().unwrap_or("").to_string()));
                }
                i = end + 1;
            }
            _ if token_chars.contains(&c.to_ascii_lowercase()) => {
                let lc = c.to_ascii_lowercase();
                let mut s = String::new();
                while i < chars.len() && chars[i].to_ascii_lowercase() == lc {
                    s.push(lc);
                    i += 1;
                }
                out.push(Piece::Tok(s));
            }
            // The part of a second.
            '.' if token_chars.contains(&'s') && chars.get(i + 1) == Some(&'0') && matches!(out.last(), Some(Piece::Tok(t)) if t.starts_with('s')) => {
                let n = chars[i + 1..].iter().take_while(|c| **c == '0').count();
                out.push(Piece::Tok(format!(".{}", "0".repeat(n))));
                i += n + 1;
            }
            _ => {
                // AM/PM and A/P.
                let rest: String = chars[i..].iter().take(5).collect::<String>().to_ascii_uppercase();
                if rest.starts_with("AM/PM") {
                    out.push(Piece::Tok("ampm".into()));
                    i += 5;
                } else if rest.starts_with("A/P") {
                    out.push(Piece::Tok("ap".into()));
                    i += 3;
                } else {
                    out.push(Piece::Lit(c.to_string()));
                    i += 1;
                }
            }
        }
    }
    out
}

fn format_date(serial: f64, section: &str) -> String {
    let ps = pieces(section, &['y', 'm', 'd', 'h', 's']);
    let ampm = ps.iter().any(|p| matches!(p, Piece::Tok(t) if t == "ampm" || t == "ap"));
    // `ss.000`: as many places as are asked are shown, and the rest is rounded.
    let places = ps.iter().filter_map(|p| if let Piece::Tok(t) = p { t.strip_prefix('.').map(str::len) } else { None }).max().unwrap_or(0).min(9);
    let unit = 86_400.0 * 10f64.powi(places as i32);
    let serial = if places > 0 { (serial * unit).round() / unit } else { serial };
    let (y, mo, d) = ymd_from_serial(serial);
    let (h, mi, s, part) = if places > 0 {
        // In the units shown: a time is not rounded up to the next second.
        let n = ((serial - serial.floor()) * unit).round() as u64;
        let ten = 10u64.pow(places as u32);
        let s = n / ten % 86_400;
        ((s / 3600) as u32, (s / 60 % 60) as u32, (s % 60) as u32, format!("{:0places$}", n % ten))
    } else {
        let (h, mi, s) = hms_from_serial(serial);
        (h, mi, s, String::new())
    };
    let weekday = (serial.floor() as i64 + 6).rem_euclid(7) as usize; // serial 1 was a Sunday
    let mut out = String::new();
    for (idx, p) in ps.iter().enumerate() {
        match p {
            Piece::Lit(l) => out.push_str(l),
            Piece::Tok(t) => {
                let minutes = t.starts_with('m') && t.len() <= 2 && {
                    let before = ps[..idx].iter().rev().find_map(|q| match q { Piece::Tok(x) => Some(x.as_str()), _ => None });
                    let after = ps[idx + 1..].iter().find_map(|q| match q { Piece::Tok(x) => Some(x.as_str()), _ => None });
                    before.is_some_and(|b| b.starts_with('h')) || after.is_some_and(|a| a.starts_with('s'))
                };
                let text = match t.as_str() {
                    "yyyy" | "yyy" => format!("{y:04}"),
                    "yy" | "y" => format!("{:02}", y.rem_euclid(100)),
                    "m" if minutes => mi.to_string(),
                    "mm" if minutes => format!("{mi:02}"),
                    "m" => mo.to_string(),
                    "mm" => format!("{mo:02}"),
                    "mmm" => MONTHS[(mo - 1) as usize][..3].to_string(),
                    "mmmmm" => MONTHS[(mo - 1) as usize][..1].to_string(),
                    t2 if t2.starts_with("mmmm") => MONTHS[(mo - 1) as usize].to_string(),
                    "d" => d.to_string(),
                    "dd" => format!("{d:02}"),
                    "ddd" => DAYS[weekday][..3].to_string(),
                    t2 if t2.starts_with("dddd") => DAYS[weekday].to_string(),
                    "h" | "hh" => {
                        let hh = if ampm { (h + 11) % 12 + 1 } else { h };
                        if t == "hh" { format!("{hh:02}") } else { hh.to_string() }
                    }
                    t2 if t2.starts_with('.') => format!(".{}", &part[..(t2.len() - 1).min(places)]),
                    "s" => s.to_string(),
                    "ss" => format!("{s:02}"),
                    "ampm" => if h < 12 { "AM".into() } else { "PM".into() },
                    "ap" => if h < 12 { "A".into() } else { "P".into() },
                    other => other.to_string(),
                };
                out.push_str(&text);
            }
        }
    }
    out
}

fn format_numeric(value: f64, section: &str) -> String {
    let ps = pieces(section, &['0', '#', '?', ',', '.', '%']);
    // The placeholder run: every token between the first and last one,
    // literals in it are kept in place after the number.
    let mut pattern = String::new();
    let mut prefix = String::new();
    let mut suffix = String::new();
    let mut seen_token = false;
    for p in &ps {
        match p {
            Piece::Tok(t) => {
                if t.chars().all(|c| c == '%') {
                    suffix.push_str(t);
                    pattern.push_str(t);
                } else if t.chars().all(|c| c == ',') && !seen_token {
                    prefix.push_str(t);
                } else {
                    seen_token = true;
                    pattern.push_str(t);
                }
            }
            Piece::Lit(l) => {
                if seen_token { suffix.push_str(l) } else { prefix.push_str(l) }
            }
        }
    }
    let percents = pattern.matches('%').count() as i32;
    let digits: String = pattern.chars().filter(|c| *c != '%').collect();
    let (int_pat, frac_pat) = match digits.split_once('.') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (digits.clone(), String::new()),
    };
    // Trailing commas scale by a thousand each.
    let scale_commas = int_pat.len() - int_pat.trim_end_matches(',').len();
    let int_core = int_pat.trim_end_matches(',');
    let grouping = int_core.contains(',');
    let min_int = int_core.chars().filter(|c| *c == '0').count();
    let max_frac = frac_pat.chars().filter(|c| matches!(c, '0' | '#' | '?')).count();
    let min_frac = frac_pat.chars().filter(|c| *c == '0').count();
    let v = value * 100f64.powi(percents) / 1000f64.powi(scale_commas as i32);
    let rounded = format!("{:.*}", max_frac, v);
    let (int_s, frac_s) = match rounded.split_once('.') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => (rounded.clone(), String::new()),
    };
    let mut int_s = int_s.trim_start_matches('0').to_string();
    while int_s.len() < min_int {
        int_s.insert(0, '0');
    }
    if grouping {
        int_s = group_thousands(&int_s);
    }
    let mut frac_s = frac_s;
    while frac_s.len() > min_frac && frac_s.ends_with('0') {
        frac_s.pop();
    }
    let number = if frac_s.is_empty() {
        if frac_pat.is_empty() || int_s.is_empty() && min_frac == 0 { int_s.clone() } else { format!("{int_s}.") }
    } else {
        format!("{int_s}.{frac_s}")
    };
    let number = if number.ends_with('.') && min_frac == 0 { number.trim_end_matches('.').to_string() } else { number };
    let number = if number.is_empty() { "0".into() } else { number };
    format!("{prefix}{number}{suffix}")
}

fn group_thousands(int: &str) -> String {
    let bytes: Vec<char> = int.chars().collect();
    let mut out = String::new();
    for (i, c) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(*c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serials_round_trip() {
        assert_eq!(serial_from_ymd(2023, 3, 15), 45000.0);
        assert_eq!(serial_from_ymd(1900, 3, 1), 61.0);
        assert_eq!(ymd_from_serial(45000.0), (2023, 3, 15));
        assert_eq!(serial_from_ymd(2026, 13, 1), serial_from_ymd(2027, 1, 1));
        assert_eq!(serial_from_ymd(2026, 3, 0), serial_from_ymd(2026, 2, 28));
        assert_eq!(hms_from_serial(45000.75), (18, 0, 0));
        assert_eq!(parse_date_text("2023-03-15"), Some(45000.0));
        assert_eq!(parse_date_text("15/03/2023"), Some(45000.0));
        assert_eq!(parse_date_text("12:00"), Some(0.5));
        assert_eq!(parse_date_text("hello"), None);
    }

    #[test]
    fn codes_format_numbers_and_dates() {
        assert_eq!(format_with_code(1234.567, "#,##0.00"), "1,234.57");
        assert_eq!(format_with_code(0.256, "0.0%"), "25.6%");
        assert_eq!(format_with_code(5.0, "0.00"), "5.00");
        assert_eq!(format_with_code(-5.0, "0"), "-5");
        assert_eq!(format_with_code(3.5, "\"€ \"#,##0.00"), "€ 3.50");
        assert_eq!(format_with_code(0.5, "#.##"), ".5");
        assert_eq!(format_with_code(45000.0, "dd/mm/yyyy"), "15/03/2023");
        assert_eq!(format_with_code(45000.0, "yyyy-mm-dd"), "2023-03-15");
        assert_eq!(format_with_code(45000.0, "mmmm d, yyyy"), "March 15, 2023");
        assert_eq!(format_with_code(45000.0, "ddd"), "Wed");
        assert_eq!(format_with_code(0.6041666666, "hh:mm"), "14:30");
        assert_eq!(format_with_code(0.6041666666, "h:mm AM/PM"), "2:30 PM");
        assert_eq!(format_with_code(-3.0, "0;(0)"), "(3)");
        assert_eq!(format_with_code(1234.5, "[$€-410] #,##0.00"), "€ 1,234.50");
    }

    #[test]
    fn codes_read_into_the_model() {
        let nf = NumFormat::from_code("#,##0.00").unwrap();
        assert_eq!((nf.kind.as_str(), nf.decimals, nf.thousands, nf.code.clone()), ("number", Some(2), true, None));
        assert_eq!(NumFormat::from_code("0%").unwrap().kind, "percent");
        assert_eq!(NumFormat::from_code("dd/mm/yyyy").unwrap().kind, "date");
        assert_eq!(NumFormat::from_code("h:mm").unwrap().kind, "time");
        assert_eq!(NumFormat::from_code("General"), None);
        let cur = NumFormat::from_code("#,##0.00 \"€\"").unwrap();
        assert_eq!((cur.kind.as_str(), cur.symbol.as_deref(), cur.code.clone()), ("currency", Some("€"), None));
        assert_eq!(NumFormat { kind: "percent".into(), decimals: Some(1), ..Default::default() }.code(), "0.0%");
    }
}
