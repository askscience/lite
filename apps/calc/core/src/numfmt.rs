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

    /// The digits after the point of the numbers it shows; `None` when it shows all of them.
    pub fn digits(&self) -> Option<i32> {
        let code = match self.kind.as_str() {
            "number" | "percent" | "currency" => self.code(),
            _ => return None,
        };
        let first = code.split(';').next().unwrap_or("");
        let mut bare = String::new();
        let (mut quoted, mut meant) = (false, false);
        for c in first.chars() {
            match c {
                _ if std::mem::take(&mut meant) => {}
                '"' => quoted = !quoted,
                '\\' | '_' | '*' if !quoted => meant = true,
                c if !quoted => bare.push(c),
                _ => {}
            }
        }
        if bare.contains(['E', 'e', '/', '@']) || !bare.contains(['0', '#', '?']) || bare.to_lowercase().contains("general") {
            return None;
        }
        let after = bare.split_once('.').map_or(0, |p| p.1.chars().take_while(|c| matches!(c, '0' | '#' | '?')).count() as i32);
        Some(after + 2 * bare.matches('%').count() as i32)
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
        // A space at an end is part of what is shown.
        let c = code;
        if c.trim().is_empty() || c.trim().eq_ignore_ascii_case("general") {
            return None;
        }
        if c.trim() == "@" {
            return Some(NumFormat { kind: "text".into(), ..Default::default() });
        }
        let source = split_sections(c).into_iter().next().unwrap_or_default();
        let first = Section::read(&source);
        let kept = |kind: &str| Some(NumFormat { kind: kind.into(), code: Some(c.to_string()), ..Default::default() });
        if first.dated() {
            let (mut day, mut time) = (false, false);
            for (i, t) in first.toks.iter().enumerate() {
                if let Tok::Date { of, .. } = t {
                    let clock = matches!(of, 'h' | 's') || (*of == 'm' && first.minutes(i));
                    time |= clock;
                    day |= !clock;
                }
            }
            return kept(match (day, time) {
                (true, true) => "datetime",
                (true, false) => "date",
                _ => "time",
            });
        }
        let has = |f: fn(&Tok) -> bool| first.toks.iter().any(f);
        if !has(|t| matches!(t, Tok::Digit(_))) || has(|t| matches!(t, Tok::Exp { .. } | Tok::Slash)) {
            return kept("number");
        }
        let decimals = first.toks.iter().skip_while(|t| !matches!(t, Tok::Dot)).filter(|t| matches!(t, Tok::Digit(_))).count() as u8;
        let symbol = ["€", "$", "£", "¥"].iter().find(|s| first.toks.iter().any(|t| matches!(t, Tok::Lit(l) | Tok::Sign(l) if l.contains(**s)))).map(|s| s.to_string());
        let mut nf = if has(|t| matches!(t, Tok::Percent)) {
            NumFormat { kind: "percent".into(), decimals: Some(decimals), ..Default::default() }
        } else if let Some(sym) = symbol {
            NumFormat { kind: "currency".into(), decimals: Some(decimals), thousands: true, symbol: Some(sym), ..Default::default() }
        } else {
            NumFormat { kind: "number".into(), decimals: Some(decimals), thousands: has(|t| matches!(t, Tok::Comma)), ..Default::default() }
        };
        if nf.code() != c {
            nf.code = Some(c.to_string());
        }
        Some(nf)
    }

    /// The same format with a decimal more or less, its code too.
    pub fn with_decimals(&self, more: bool) -> NumFormat {
        if let Some(c) = self.code.as_deref().filter(|c| !c.is_empty()) {
            let new = split_sections(c).iter().map(|s| Section::read(s).decimals(s, more)).collect::<Vec<_>>().join(";");
            return NumFormat::from_code(&new).unwrap_or_else(|| self.clone());
        }
        let kind = if matches!(self.kind.as_str(), "number" | "percent" | "currency") { self.kind.clone() } else { "number".into() };
        let now = self.decimals.unwrap_or(if kind == "percent" { 0 } else { 2 });
        NumFormat { kind, decimals: Some(if more { (now + 1).min(10) } else { now.saturating_sub(1) }), ..self.clone() }
    }
}

/* ── format codes ───────────────────────────────────────────── */

/// The codes the numbers of `.xlsx` stand for without being written there. Those that
/// follow the language of who reads (14 and 22) are not codes here.
pub const BUILT_IN: [(u32, &str); 31] = [
    (1, "0"),
    (2, "0.00"),
    (3, "#,##0"),
    (4, "#,##0.00"),
    (5, "\"$\"#,##0_);\\(\"$\"#,##0\\)"),
    (6, "\"$\"#,##0_);[Red]\\(\"$\"#,##0\\)"),
    (7, "\"$\"#,##0.00_);\\(\"$\"#,##0.00\\)"),
    (8, "\"$\"#,##0.00_);[Red]\\(\"$\"#,##0.00\\)"),
    (9, "0%"),
    (10, "0.00%"),
    (11, "0.00E+00"),
    (12, "# ?/?"),
    (13, "# ??/??"),
    (15, "d-mmm-yy"),
    (16, "d-mmm"),
    (17, "mmm-yy"),
    (18, "h:mm AM/PM"),
    (19, "h:mm:ss AM/PM"),
    (20, "h:mm"),
    (37, "#,##0_);(#,##0)"),
    (38, "#,##0_);[Red](#,##0)"),
    (39, "#,##0.00_);(#,##0.00)"),
    (40, "#,##0.00_);[Red](#,##0.00)"),
    (41, "_(* #,##0_);_(* \\(#,##0\\);_(* \"-\"_);_(@_)"),
    (42, "_(\"$\"* #,##0_);_(\"$\"* \\(#,##0\\);_(\"$\"* \"-\"_);_(@_)"),
    (43, "_(* #,##0.00_);_(* \\(#,##0.00\\);_(* \"-\"??_);_(@_)"),
    (44, "_(\"$\"* #,##0.00_);_(\"$\"* \\(#,##0.00\\);_(\"$\"* \"-\"??_);_(@_)"),
    (45, "mm:ss"),
    (46, "[h]:mm:ss"),
    (47, "mm:ss.0"),
    (48, "##0.0E+0"),
];

/// The colors a code names by number.
pub(crate) const PALETTE: [u32; 56] = [
    0x000000, 0xffffff, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00, 0xff00ff, 0x00ffff, 0x800000, 0x008000, 0x000080, 0x808000, 0x800080, 0x008080, 0xc0c0c0, 0x808080, 0x9999ff, 0x993366, 0xffffcc, 0xccffff, 0x660066, 0xff8080, 0x0066cc,
    0xccccff, 0x000080, 0xff00ff, 0xffff00, 0x00ffff, 0x800080, 0x800000, 0x008080, 0x0000ff, 0x00ccff, 0xccffff, 0xccffcc, 0xffff99, 0x99ccff, 0xff99cc, 0xcc99ff, 0xffcc99, 0x3366ff, 0x33cccc, 0x99cc00, 0xffcc00, 0xff9900, 0xff6600,
    0x666699, 0x969696, 0x003366, 0x339966, 0x003300, 0x333300, 0x993300, 0x993366, 0x333399, 0x333333,
];
const COLORS: [&str; 8] = ["Black", "White", "Red", "Green", "Blue", "Yellow", "Magenta", "Cyan"];

/// `Red`, `Color10` as a color.
fn color_of(name: &str) -> Option<u32> {
    let n = name.trim();
    if let Some(i) = COLORS.iter().position(|c| c.eq_ignore_ascii_case(n)) {
        return Some(PALETTE[i]);
    }
    let head = n.get(..5).filter(|h| h.eq_ignore_ascii_case("color"))?;
    let i: usize = n[head.len()..].trim().parse().ok()?;
    PALETTE.get(i.checked_sub(1)?).copied()
}

/// The name a code has for a color, the nearest one when it has none for it.
pub fn color_name(hex: &str) -> Option<String> {
    let want = u32::from_str_radix(hex.trim_start_matches('#'), 16).ok()?;
    let far = |c: u32| (0..3).map(|i| ((c >> (i * 8) & 255) as i32 - (want >> (i * 8) & 255) as i32).pow(2)).sum::<i32>();
    let i = (0..PALETTE.len()).min_by_key(|i| far(PALETTE[*i]))?;
    Some(COLORS.get(i).map_or_else(|| format!("Color{}", i + 1), |c| c.to_string()))
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Op {
    Less,
    LessEq,
    Equal,
    Other,
    More,
    MoreEq,
}

impl Op {
    /// `<=10`, `!= 3`
    pub fn read(s: &str) -> Option<(Op, f64)> {
        const ALL: [(&str, Op); 8] = [("<=", Op::LessEq), ("<>", Op::Other), ("!=", Op::Other), ("<", Op::Less), (">=", Op::MoreEq), (">", Op::More), ("==", Op::Equal), ("=", Op::Equal)];
        let s = s.trim();
        let (sign, op) = ALL.iter().find(|a| s.starts_with(a.0))?;
        Some((*op, s[sign.len()..].trim().parse().ok()?))
    }

    pub fn sign(self) -> &'static str {
        match self {
            Op::Less => "<",
            Op::LessEq => "<=",
            Op::Equal => "=",
            Op::Other => "<>",
            Op::More => ">",
            Op::MoreEq => ">=",
        }
    }

    fn takes(self, n: f64, limit: f64) -> bool {
        match self {
            Op::Less => n < limit,
            Op::LessEq => n <= limit,
            Op::Equal => n == limit,
            Op::Other => n != limit,
            Op::More => n > limit,
            Op::MoreEq => n >= limit,
        }
    }
}

/// A piece of a section.
#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Lit(String),
    /// `[$€-410]`: a currency sign.
    Sign(String),
    /// `_x`: as wide as `x`.
    Gap(char),
    /// `*x`: `x` as often as fits.
    Fill(char),
    /// `0`, `#` or `?`.
    Digit(char),
    Dot,
    Comma,
    Percent,
    Exp { upper: bool, plus: bool },
    Slash,
    At,
    General,
    /// Letters of a date; `[h]` counts on over a day.
    Date { of: char, len: usize, whole: bool },
    /// `.000` after the seconds.
    Part(usize),
    /// `AM/PM` as it is written.
    Half(String),
}

/// One of the parts of a code that `;` parts.
#[derive(Debug, Clone, Default)]
pub struct Section {
    pub color: Option<u32>,
    pub cond: Option<(Op, f64)>,
    /// Names of days and months are English, whoever reads.
    pub english: bool,
    pub toks: Vec<Tok>,
    /// Where each piece is in the code.
    pub(crate) at: Vec<(usize, usize)>,
}

/// A format's sections (`pos;neg;zero;text`), split outside quotes.
pub fn split_sections(code: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quoted = false;
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        let last = out.last_mut().expect("a section");
        match c {
            '"' => {
                quoted = !quoted;
                last.push(c);
            }
            '\\' | '_' | '*' if !quoted => {
                last.push(c);
                last.extend(chars.next());
            }
            ';' if !quoted => out.push(String::new()),
            _ => last.push(c),
        }
    }
    out
}

impl Section {
    pub fn read(section: &str) -> Section {
        let s: Vec<(usize, char)> = section.char_indices().collect();
        let mut out = Section::default();
        let mut i = 0;
        let low = |i: usize| s.get(i).map(|c| c.1.to_ascii_lowercase());
        let is = |i: usize, word: &str| word.chars().enumerate().all(|(k, c)| low(i + k) == Some(c));
        while i < s.len() {
            let from = i;
            let c = s[i].1;
            i += 1;
            let tok = match c {
                '"' => {
                    let end = (i..s.len()).find(|k| s[*k].1 == '"').unwrap_or(s.len());
                    let text = s[i..end].iter().map(|c| c.1).collect();
                    i = end + 1;
                    Tok::Lit(text)
                }
                '\\' => {
                    i += 1;
                    Tok::Lit(s.get(i - 1).map(|c| c.1.to_string()).unwrap_or_default())
                }
                '_' | '*' => {
                    i += 1;
                    match s.get(i - 1) {
                        Some(x) if c == '_' => Tok::Gap(x.1),
                        Some(x) => Tok::Fill(x.1),
                        None => continue,
                    }
                }
                '[' => {
                    let end = (i..s.len()).find(|k| s[*k].1 == ']').unwrap_or(s.len());
                    let inner: String = s[i..end].iter().map(|c| c.1).collect();
                    i = end + 1;
                    let units = inner.to_ascii_lowercase();
                    let first = units.chars().next().unwrap_or(' ');
                    if let Some(rest) = inner.strip_prefix('$') {
                        let (sign, place) = rest.split_once('-').unwrap_or((rest, ""));
                        out.english |= u32::from_str_radix(place, 16).is_ok_and(|l| l & 0x3ff == 9);
                        if sign.is_empty() {
                            continue;
                        }
                        Tok::Sign(sign.to_string())
                    } else if matches!(first, 'h' | 'm' | 's') && units.chars().all(|c| c == first) {
                        Tok::Date { of: first, len: units.len(), whole: true }
                    } else {
                        if let Some(c) = Op::read(&inner) {
                            out.cond = Some(c);
                        } else if let Some(c) = color_of(&inner) {
                            out.color = Some(c);
                        }
                        continue;
                    }
                }
                '0' | '#' | '?' => Tok::Digit(c),
                '.' => {
                    let n = (i..s.len()).take_while(|k| s[*k].1 == '0').count();
                    if n > 0 && matches!(out.toks.last(), Some(Tok::Date { of: 's', .. })) {
                        i += n;
                        Tok::Part(n)
                    } else {
                        Tok::Dot
                    }
                }
                ',' => Tok::Comma,
                '%' => Tok::Percent,
                '/' => Tok::Slash,
                '@' => Tok::At,
                'e' | 'E' if matches!(low(i), Some('+' | '-')) => {
                    i += 1;
                    Tok::Exp { upper: c == 'E', plus: s[i - 1].1 == '+' }
                }
                'a' | 'A' if is(from, "am/pm") || is(from, "a/p") => {
                    i = from + if is(from, "a/p") { 3 } else { 5 };
                    Tok::Half(s[from..i].iter().map(|c| c.1).collect())
                }
                'g' | 'G' if is(from, "general") => {
                    i = from + 7;
                    Tok::General
                }
                'y' | 'm' | 'd' | 'h' | 's' | 'Y' | 'M' | 'D' | 'H' | 'S' => {
                    while low(i) == low(from) {
                        i += 1;
                    }
                    Tok::Date { of: c.to_ascii_lowercase(), len: i - from, whole: false }
                }
                c => Tok::Lit(c.to_string()),
            };
            i = i.min(s.len());
            out.toks.push(tok);
            out.at.push((s[from].0, s.get(i).map_or(section.len(), |c| c.0)));
        }
        // What stands for digits in a number is itself in a date.
        if out.dated() {
            for t in &mut out.toks {
                let c = match t {
                    Tok::Digit(c) => *c,
                    Tok::Dot => '.',
                    Tok::Comma => ',',
                    Tok::Percent => '%',
                    _ => continue,
                };
                *t = Tok::Lit(c.to_string());
            }
        }
        out
    }

    pub fn dated(&self) -> bool {
        self.toks.iter().any(|t| matches!(t, Tok::Date { .. }))
    }

    /// The `m` at `i` stands for minutes.
    pub fn minutes(&self, i: usize) -> bool {
        let Tok::Date { of: 'm', len: 1..=2, whole } = self.toks[i] else { return false };
        let of = |t: &Tok| if let Tok::Date { of, .. } = t { Some(*of) } else { None };
        let (before, after) = (self.toks[..i].iter().rev().find_map(of), self.toks[i + 1..].iter().find_map(of));
        whole || before == Some('h') || after == Some('s') || (before == Some('s') && !(0..i).any(|k| self.minutes(k)))
    }

    /// The section's code with a decimal more or less.
    fn decimals(&self, code: &str, more: bool) -> String {
        if self.dated() || self.toks.iter().any(|t| matches!(t, Tok::Slash)) {
            return code.to_string();
        }
        let end = self.toks.iter().position(|t| matches!(t, Tok::Exp { .. })).unwrap_or(self.toks.len());
        let dot = self.toks[..end].iter().position(|t| matches!(t, Tok::Dot));
        let Some(last) = self.toks[..end].iter().rposition(|t| matches!(t, Tok::Digit(_))) else { return code.to_string() };
        let at = self.at[last];
        match (more, dot) {
            (true, Some(d)) if d < last => format!("{}0{}", &code[..at.1], &code[at.1..]),
            (true, Some(d)) => format!("{}0{}", &code[..self.at[d].1], &code[self.at[d].1..]),
            (true, None) => format!("{}.0{}", &code[..at.1], &code[at.1..]),
            (false, Some(d)) if d < last => {
                let only = self.toks[d + 1..last].iter().all(|t| !matches!(t, Tok::Digit(_)));
                let code = format!("{}{}", &code[..at.0], &code[at.1..]);
                if only {
                    format!("{}{}", &code[..self.at[d].0], &code[self.at[d].1..])
                } else {
                    code
                }
            }
            _ => code.to_string(),
        }
    }
}

/// How a language writes the parts of numbers and dates; the lists part names with
/// commas, the days from Monday.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Words {
    pub decimal: char,
    pub group: char,
    /// Between the parts of a date.
    pub date: char,
    pub months: &'static str,
    pub months_short: &'static str,
    pub days: &'static str,
    pub days_short: &'static str,
}

impl Words {
    pub const EN: Words = Words {
        decimal: '.',
        group: ',',
        date: '/',
        months: "January,February,March,April,May,June,July,August,September,October,November,December",
        months_short: "Jan,Feb,Mar,Apr,May,Jun,Jul,Aug,Sep,Oct,Nov,Dec",
        days: "Monday,Tuesday,Wednesday,Thursday,Friday,Saturday,Sunday",
        days_short: "Mon,Tue,Wed,Thu,Fri,Sat,Sun",
    };
}

/// A value as its code shows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Out {
    pub text: String,
    /// The color the code asks for, `#rrggbb`.
    pub color: Option<String>,
    /// Where in the text the cell is filled up, and with what.
    pub fill: Option<(usize, char)>,
}

/// The digits of a positive number at `places` decimals, before and after the mark: from
/// the 15 digits a spreadsheet counts with, halves away from zero. `shift` moves the mark.
pub fn digits(n: f64, places: usize, shift: i32) -> (String, String) {
    let s = format!("{:.14e}", n.abs());
    let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
    let mut d: Vec<u8> = m.bytes().filter(u8::is_ascii_digit).map(|b| b - b'0').collect();
    // How many digits stand before the mark.
    let mut whole = e.parse::<i32>().unwrap_or(0) + 1 + shift;
    let keep = whole + places as i32;
    if n == 0.0 || !n.is_finite() || keep < 0 {
        return (String::new(), "0".repeat(places));
    }
    if (keep as usize) < d.len() {
        let up = d[keep as usize] >= 5;
        d.truncate(keep as usize);
        if up {
            match d.iter().rposition(|x| *x < 9) {
                Some(i) => {
                    d[i] += 1;
                    d[i + 1..].fill(0);
                }
                None => {
                    d.fill(0);
                    d.insert(0, 1);
                    whole += 1;
                }
            }
        }
    }
    let at = |i: i32| char::from(b'0' + usize::try_from(i).ok().and_then(|i| d.get(i)).copied().unwrap_or(0));
    let int: String = (0..whole.max(0)).map(at).collect();
    let frac = (0..places as i32).map(|i| at(whole + i)).collect();
    (int.trim_start_matches('0').to_string(), frac)
}

/// A number as `General` shows it: as many digits as eleven characters hold.
pub fn general(n: f64) -> String {
    if n == 0.0 || !n.is_finite() {
        return if n.is_finite() { "0".into() } else { "#NUM!".into() };
    }
    let a = n.abs();
    let cut = |s: String| if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    let put = |places: usize| {
        let (i, f) = digits(a, places, 0);
        cut(format!("{}.{f}", if i.is_empty() { "0" } else { &i }))
    };
    let raised = |sig: usize| {
        let s = format!("{a:.sig$e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let e: i32 = e.parse().unwrap_or(0);
        format!("{}E{}{:02}", cut(m.to_string()), if e < 0 { '-' } else { '+' }, e.abs())
    };
    let e = format!("{a:.14e}").split_once('e').and_then(|p| p.1.parse::<i32>().ok()).unwrap_or(0);
    let text = match e {
        11.. => raised(5),
        0..=10 => put((9 - e).max(0) as usize),
        -4..=-1 => put(9),
        _ => {
            let all = put(18);
            if all.len() <= 11 { all } else { raised(5) }
        }
    };
    format!("{}{text}", if n < 0.0 { "-" } else { "" })
}

/// Digits in their places: what each place shows, the first one the digits there is no
/// place for too.
fn placed(int: &str, pats: &[char], group: Option<char>) -> Vec<String> {
    let d: Vec<char> = int.chars().collect();
    let n = pats.len();
    let mut zero = false;
    let mut out = Vec::with_capacity(n);
    for (i, p) in pats.iter().enumerate() {
        zero |= *p == '0';
        let last = n - 1 - i;
        let mut s = String::new();
        for k in (last..if i == 0 { d.len().max(n) } else { last + 1 }).rev() {
            let c = match d.len().checked_sub(k + 1) {
                Some(at) => d[at],
                None if zero => '0',
                None if *p == '?' => ' ',
                None => continue,
            };
            s.push(c);
            if let Some(g) = group.filter(|_| k > 0 && k % 3 == 0) {
                s.push(if c == ' ' { ' ' } else { g });
            }
        }
        out.push(s);
    }
    out
}

/// The text a section makes, and whether a number under it came to 0.
struct Made {
    text: String,
    fill: Option<(usize, char)>,
    zero: bool,
}

impl Section {
    fn general(&self) -> bool {
        self.toks.iter().any(|t| matches!(t, Tok::General))
    }

    /// Pieces that are the same in every kind of section.
    fn plain(t: &Tok, made: &mut Made) -> bool {
        match t {
            Tok::Lit(s) | Tok::Sign(s) => made.text.push_str(s),
            Tok::Gap(_) => made.text.push(' '),
            Tok::Fill(c) => made.fill = made.fill.or(Some((made.text.len(), *c))),
            _ => return false,
        }
        true
    }

    fn number(&self, n: f64, w: &Words) -> Made {
        let n = n.abs();
        if self.dated() {
            return self.date(n, w);
        }
        let mut made = Made { text: String::new(), fill: None, zero: false };
        let count = |f: fn(&Tok) -> bool| self.toks.iter().filter(|t| f(t)).count();
        let digit = |t: &Tok| matches!(t, Tok::Digit(_));
        if self.general() || self.toks.iter().any(|t| matches!(t, Tok::At)) || !self.toks.iter().any(digit) {
            for t in &self.toks {
                match t {
                    Tok::General | Tok::At => made.text.push_str(&general(n).replace('.', &w.decimal.to_string())),
                    Tok::Dot => made.text.push('.'),
                    Tok::Comma => made.text.push(','),
                    Tok::Percent => made.text.push('%'),
                    Tok::Slash => made.text.push('/'),
                    t => {
                        Self::plain(t, &mut made);
                    }
                }
            }
            return made;
        }
        let exp = self.toks.iter().position(|t| matches!(t, Tok::Exp { .. }));
        if exp.is_none() {
            if let Some(s) = self.toks.iter().position(|t| matches!(t, Tok::Slash)).filter(|s| self.toks[..*s].iter().any(digit)) {
                return self.fraction(n, s, w);
            }
        }
        let end = exp.unwrap_or(self.toks.len());
        let dot = self.toks[..end].iter().position(|t| matches!(t, Tok::Dot)).unwrap_or(end);
        let pats = |r: &[Tok]| r.iter().filter_map(|t| if let Tok::Digit(c) = t { Some(*c) } else { None }).collect::<Vec<char>>();
        let (mut int_pats, frac_pats) = (pats(&self.toks[..dot]), pats(&self.toks[dot..end]));
        // A comma between digits groups them, one after the last scales by a thousand.
        let (mut group, mut thousands) = (false, 0);
        for part in [0..dot, dot..end] {
            let (first, last) = (self.toks[part.clone()].iter().position(digit), self.toks[part.clone()].iter().rposition(digit));
            let whole = part.start == 0;
            for (i, t) in self.toks[part].iter().enumerate() {
                if matches!(t, Tok::Comma) && first.is_some_and(|f| f < i) {
                    if last.is_some_and(|l| i < l) {
                        group |= whole;
                    } else {
                        thousands += 1;
                    }
                }
            }
        }
        let group = group.then_some(w.group);
        let places = frac_pats.len();
        let mut power = 0;
        let (int, frac) = if exp.is_none() {
            digits(n, places, count(|t| matches!(t, Tok::Percent)) as i32 * 2 - thousands * 3)
        } else if n == 0.0 {
            int_pats.fill('0');
            (String::new(), "0".repeat(places))
        } else {
            let e: i32 = format!("{n:.14e}").split_once('e').and_then(|p| p.1.parse().ok()).unwrap_or(0);
            let step = int_pats.len().max(1) as i32;
            power = if int_pats.is_empty() { e + 1 } else { e.div_euclid(step) * step };
            let mut d = digits(n, places, -power);
            if d.0.len() > int_pats.len() {
                power += step;
                d = digits(n, places, -power);
            }
            d
        };
        made.zero = int.is_empty() && frac.bytes().all(|b| b == b'0');
        let mut whole = placed(&int, &int_pats, group).into_iter();
        let shown = |i: usize, pats: &[char]| match pats[i] {
            _ if frac[i..].bytes().any(|b| b != b'0') || pats[i..].contains(&'0') => frac[i..=i].to_string(),
            '?' => " ".into(),
            _ => String::new(),
        };
        let mut k = 0;
        for (i, t) in self.toks[..end].iter().enumerate() {
            match t {
                Tok::Digit(_) if i < dot => made.text.push_str(&whole.next().unwrap_or_default()),
                Tok::Digit(_) => {
                    made.text.push_str(&shown(k, &frac_pats));
                    k += 1;
                }
                Tok::Dot if i == dot => {
                    if int_pats.is_empty() {
                        made.text.push_str(&int);
                    }
                    made.text.push(w.decimal);
                }
                Tok::Dot => made.text.push('.'),
                Tok::Comma if !self.toks[..i].iter().any(digit) => made.text.push(','),
                Tok::Percent => made.text.push('%'),
                Tok::Slash => made.text.push('/'),
                t => {
                    Self::plain(t, &mut made);
                }
            }
        }
        if let Some(e) = exp {
            let mut whole = placed(&power.unsigned_abs().to_string(), &pats(&self.toks[e..]), None).into_iter();
            // The sign stands right before the digits.
            let mut sign = "";
            for t in &self.toks[e..] {
                match t {
                    Tok::Exp { upper, plus } => {
                        made.text.push(if *upper { 'E' } else { 'e' });
                        sign = if power < 0 { "-" } else if *plus { "+" } else { "" };
                    }
                    Tok::Digit(_) => {
                        made.text.push_str(std::mem::take(&mut sign));
                        made.text.push_str(&whole.next().unwrap_or_default());
                    }
                    Tok::Percent => made.text.push('%'),
                    t => {
                        Self::plain(t, &mut made);
                    }
                }
            }
        }
        made
    }

    /// `# ?/?`, `# ??/16`; `slash` is where the line is.
    fn fraction(&self, n: f64, slash: usize, w: &Words) -> Made {
        let mut made = Made { text: String::new(), fill: None, zero: false };
        let t = &self.toks;
        let digit = |t: &Tok| matches!(t, Tok::Digit(_));
        let run = |r: std::ops::Range<usize>| t[r].iter().filter_map(|t| if let Tok::Digit(c) = t { Some(*c) } else { None }).collect::<Vec<char>>();
        // The numerator is the run of places before the line, the whole number what is before it.
        let top_end = t[..slash].iter().rposition(digit).map_or(0, |i| i + 1);
        let top = (0..top_end).rev().take_while(|i| digit(&t[*i])).last().unwrap_or(0);
        let int_end = t[..top].iter().rposition(digit).map_or(0, |i| i + 1);
        // A denominator of its own (`/16`) or one of so many digits.
        let mut fixed = String::new();
        let mut low_end = slash + 1;
        for (i, x) in t.iter().enumerate().skip(slash + 1) {
            match x {
                Tok::Lit(l) if l.len() == 1 && l.as_bytes()[0].is_ascii_digit() => fixed.push_str(l),
                Tok::Digit('0') if !fixed.is_empty() => fixed.push('0'),
                Tok::Digit(_) if fixed.is_empty() => {}
                Tok::Lit(_) | Tok::Gap(_) if low_end == slash + 1 => continue,
                _ => break,
            }
            low_end = i + 1;
        }
        let (int_pats, top_pats) = (run(0..int_end), run(top..top_end));
        let low_pats = if fixed.is_empty() { run(slash + 1..low_end) } else { Vec::new() };
        let mut whole = if int_pats.is_empty() { 0.0 } else { n.floor() };
        let rest = n - whole;
        let (mut a, b) = match fixed.parse::<u64>() {
            Ok(b) if b > 0 => ((rest * b as f64).round() as u64, b),
            _ => ratio(rest, 10u64.pow(low_pats.len().clamp(1, 7) as u32) - 1),
        };
        if !int_pats.is_empty() && a >= b {
            whole += 1.0;
            a = 0;
        }
        made.zero = whole == 0.0 && a == 0;
        let int = if whole > 0.0 { format!("{whole:.0}") } else { String::new() };
        let parts = a > 0 || int_pats.is_empty() || top_pats.contains(&'0');
        let wide = [&int_pats, &top_pats, &low_pats].iter().any(|p| p.contains(&'?'));
        let mut ints = {
            let mut p = int_pats.clone();
            if let Some(last) = p.last_mut().filter(|c| made.zero && (!parts || **c == '?')) {
                *last = '0';
            }
            let group = (0..int_end).any(|i| matches!(t[i], Tok::Comma)).then_some(w.group);
            placed(&int, &p, group).into_iter()
        };
        // Without a whole number what parts it from the numerator goes too.
        let joined = parts && int.is_empty() && int_pats.last().is_some_and(|c| *c != '0') && !(made.zero && int_pats.last() == Some(&'?'));
        let mut tops = {
            let mut p = top_pats.clone();
            if a == 0 && !p.contains(&'0') {
                p.pop();
                p.push('0');
            }
            placed(&if a == 0 { String::new() } else { a.to_string() }, &p, None).into_iter()
        };
        let low = {
            let s = b.to_string();
            let n = low_pats.len();
            if low_pats.contains(&'0') {
                format!("{}{s}", "0".repeat(n.saturating_sub(s.len())))
            } else if low_pats.contains(&'?') {
                format!("{s}{}", " ".repeat(n.saturating_sub(s.len())))
            } else {
                s
            }
        };
        let mut low = Some(low);
        for (i, x) in t.iter().enumerate() {
            let between = i >= int_end && i < top && !int_pats.is_empty();
            let line = i >= top && i < low_end;
            if (line && !parts) || (between && (!parts || joined)) {
                let blank = if between && parts { [&int_pats, &top_pats].iter().any(|p| p.contains(&'?')) } else { wide };
                if blank {
                    let n = match x {
                        Tok::Lit(s) | Tok::Sign(s) => s.chars().count(),
                        Tok::Fill(_) => 0,
                        _ => 1,
                    };
                    made.text.push_str(&" ".repeat(n));
                }
                continue;
            }
            match x {
                Tok::Digit(_) if i < int_end => made.text.push_str(&ints.next().unwrap_or_default()),
                Tok::Digit(_) if i < slash => made.text.push_str(&tops.next().unwrap_or_default()),
                Tok::Slash => made.text.push('/'),
                Tok::Digit(_) if i < low_end => made.text.push_str(&low.take().unwrap_or_default()),
                Tok::Lit(l) if i > slash && i < low_end && l.as_bytes().first().is_some_and(u8::is_ascii_digit) => made.text.push_str(&low.take().unwrap_or_default()),
                Tok::Percent => made.text.push('%'),
                x => {
                    Self::plain(x, &mut made);
                }
            }
        }
        made
    }

    fn date(&self, n: f64, w: &Words) -> Made {
        let mut made = Made { text: String::new(), fill: None, zero: false };
        let half = self.toks.iter().any(|t| matches!(t, Tok::Half(_)));
        // `ss.000`: as many places as are asked are shown, and the rest is rounded.
        let places = self.toks.iter().filter_map(|t| if let Tok::Part(n) = t { Some(*n) } else { None }).max().unwrap_or(0).min(9);
        let ten = 10u64.pow(places as u32);
        let units = (n.fract() * 86_400.0 * ten as f64).round() as u64;
        let day = n.floor() + (units / (86_400 * ten)) as f64;
        let units = units % (86_400 * ten);
        let secs = units / ten;
        let all = day as u64 * 86_400 + secs;
        let (h, mi, s) = (secs / 3600, secs / 60 % 60, secs % 60);
        let (y, mo, d) = ymd_from_serial(day);
        let weekday = (day as i64 + epoch() + 3).rem_euclid(7) as usize;
        let whole = |of: char| self.toks.iter().any(|t| matches!(t, Tok::Date { of: o, whole: true, .. } if *o == of));
        made.zero = ['h', 'm', 's'].into_iter().any(whole) && all == 0 && units == 0;
        let w = if self.english { Words { decimal: w.decimal, group: w.group, date: w.date, ..Words::EN } } else { *w };
        let name = |list: &'static str, i: usize| list.split(',').nth(i).unwrap_or("");
        let two = |n: u64, len: usize| if len > 1 { format!("{n:0len$}") } else { n.to_string() };
        for (i, t) in self.toks.iter().enumerate() {
            let text = match t {
                Tok::Date { of: 'y', len, .. } => if *len > 2 { format!("{y:04}") } else { format!("{:02}", y.rem_euclid(100)) },
                Tok::Date { of: 'm', len, .. } if self.minutes(i) => two(if whole('m') { all / 60 } else { mi }, *len),
                Tok::Date { of: 'm', len, .. } => match len {
                    1 | 2 => two(u64::from(mo), *len),
                    3 => name(w.months_short, mo as usize - 1).to_string(),
                    5 => name(w.months, mo as usize - 1).chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default(),
                    _ => name(w.months, mo as usize - 1).to_string(),
                },
                Tok::Date { of: 'd', len, .. } => match len {
                    1 | 2 => two(u64::from(d), *len),
                    3 => name(w.days_short, weekday).to_string(),
                    _ => name(w.days, weekday).to_string(),
                },
                Tok::Date { of: 'h', len, .. } => two(if whole('h') { all / 3600 } else if half { (h + 11) % 12 + 1 } else { h }, *len),
                Tok::Date { len, .. } => two(if whole('s') { all } else { s }, *len),
                Tok::Part(n) => format!("{}{}", w.decimal, &format!("{:0places$}", units % ten)[..(*n).min(places)]),
                Tok::Half(s) => {
                    let k = if h < 12 { 0 } else { 1 };
                    if s.len() > 3 { ["AM", "PM"][k].into() } else { s.split('/').nth(k).unwrap_or("").to_string() }
                }
                Tok::Slash => w.date.to_string(),
                Tok::At | Tok::General => general(n),
                t => {
                    Self::plain(t, &mut made);
                    continue;
                }
            };
            made.text.push_str(&text);
        }
        made
    }

    fn done(&self, made: Made, sign: bool) -> Out {
        let minus = sign && !made.zero && !made.text.is_empty();
        Out {
            text: format!("{}{}", if minus { "-" } else { "" }, made.text),
            color: self.color.map(|c| format!("#{c:06x}")),
            fill: made.fill.map(|f| (f.0 + usize::from(minus), f.1)),
        }
    }
}

/// The fraction nearest to `x` (0 and up) with a denominator up to `most`.
fn ratio(x: f64, most: u64) -> (u64, u64) {
    let (mut a, mut b) = ((0u64, 1u64), (1u64, 0u64));
    let mut r = x;
    loop {
        let t = r.floor();
        let next = (t as u64 * b.0 + a.0, t as u64 * b.1 + a.1);
        if next.1 > most {
            // The best between the last two.
            let k = (most - a.1) / b.1.max(1);
            let c = (k * b.0 + a.0, k * b.1 + a.1);
            let far = |f: (u64, u64)| (f.0 as f64 / f.1.max(1) as f64 - x).abs();
            return if c.1 > 0 && far(c) < far(b) { c } else { b };
        }
        (a, b) = (b, next);
        let f = r - t;
        if f < 1e-9 || (b.0 as f64 / b.1 as f64 - x).abs() < 1e-12 {
            return b;
        }
        r = 1.0 / f;
    }
}

/// The sections of a code: those for numbers and the one for text.
pub fn sections(code: &str) -> (Vec<Section>, Option<Section>) {
    let mut all: Vec<Section> = split_sections(code).iter().take(4).map(|s| Section::read(s)).collect();
    let text = all.len() == 4 || all.last().is_some_and(|s| s.toks.iter().any(|t| matches!(t, Tok::At)) && !s.dated() && !s.toks.iter().any(|t| matches!(t, Tok::Digit(_))));
    let text = if text { all.pop() } else { None };
    (all, text)
}

/// A number shown through a format code.
pub fn show(n: f64, code: &str, w: &Words) -> Out {
    let (all, text) = sections(code);
    let first = all.first().and_then(|s| s.cond);
    let below = |c: Option<(Op, f64)>| matches!(c, Some((Op::Less | Op::LessEq, l)) if l <= 0.0);
    let (i, sign) = match all.len() {
        0 => return text.map(|s| s.done(s.number(n, w), n < 0.0)).unwrap_or_default(),
        1 if first.is_none_or(|c| c.0.takes(n, c.1)) => (0, true),
        1 => (usize::MAX, true),
        len => {
            let one = first.unwrap_or((if len > 2 && all[1].cond.is_none() { Op::More } else { Op::MoreEq }, 0.0));
            let two = all[1].cond.or((len > 2).then_some((Op::Less, 0.0)));
            if one.0.takes(n, one.1) {
                (0, !below(first))
            } else if two.is_none_or(|c| c.0.takes(n, c.1)) {
                // Only numbers under 0 come here.
                (1, !(below(two) || (two.is_none() && matches!(one, (Op::MoreEq | Op::More, l) if l <= 0.0))))
            } else if len > 2 {
                (2, true)
            } else {
                (usize::MAX, true)
            }
        }
    };
    match all.get(i) {
        Some(s) => s.done(s.number(n, w), sign && n < 0.0),
        None => Out { text: general(n).replace('.', &w.decimal.to_string()), ..Out::default() },
    }
}

/// Text under a code; `None` when the code says nothing about text.
pub fn show_text(t: &str, code: &str) -> Option<Out> {
    let s = sections(code).1?;
    let mut made = Made { text: String::new(), fill: None, zero: false };
    for x in &s.toks {
        match x {
            Tok::At | Tok::General => made.text.push_str(t),
            Tok::Digit(c) => made.text.push(*c),
            Tok::Dot => made.text.push('.'),
            Tok::Comma => made.text.push(','),
            Tok::Percent => made.text.push('%'),
            Tok::Slash => made.text.push('/'),
            x => {
                Section::plain(x, &mut made);
            }
        }
    }
    Some(s.done(made, false))
}

/// A number shown through a format code, as `TEXT(n, code)` does.
pub fn format_with_code(n: f64, code: &str) -> String {
    show(n, code, &Words::EN).text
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

thread_local! {
    static SINCE_1904: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether dates count from 1904-01-01, as the workbooks of old Macs do, on this thread
/// from here on.
pub fn since_1904(on: bool) {
    SINCE_1904.set(on);
}

/// Day 0 of the serial (1899-12-30) counted from 1970-01-01.
pub fn epoch() -> i64 {
    if SINCE_1904.get() { -24_107 } else { -25_569 }
}

/// `2026-12-24T10:30:00` as the number of a date.
pub fn from_iso(v: &str) -> Option<f64> {
    let (d, t) = v.split_once('T').unwrap_or((v, ""));
    let day = parse_date_text(d)?;
    Some(day + if t.is_empty() { 0.0 } else { parse_date_text(t.trim_end_matches('Z')).unwrap_or(0.0) })
}

/// A date as a serial; months and days out of range roll over (`DATE(2026,
/// 13, 1)` is 2027-01-01, day 0 the last day of the month before).
pub fn serial_from_ymd(y: i64, m: i64, d: i64) -> f64 {
    let total = y * 12 + (m - 1);
    let (y, m) = (total.div_euclid(12), total.rem_euclid(12) + 1);
    (days_from_civil(y, m, 1) + (d - 1) - epoch()) as f64
}

pub fn ymd_from_serial(serial: f64) -> (i64, u32, u32) {
    civil_from_days(serial.floor() as i64 + epoch())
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
        assert_eq!(format_with_code(0.0, "#"), "");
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
    fn sections_conditions_and_colors() {
        let en = &Words::EN;
        let t = |n: f64, c: &str| show(n, c, en).text;
        assert_eq!(t(1.5, "[<10]#\" Wow\""), "2 Wow");
        assert_eq!(t(11.0, "[<10]#\" Wow\""), "11");
        assert_eq!(t(-11.0, "[<      -10]#\" Wow\""), "-11 Wow");
        for (n, s) in [(2_500_000.0, "2.5M"), (1500.0, "1.5K"), (7.0, "7"), (-5.0, "-5")] {
            assert_eq!(t(n, "[>=1000000]0.0,,\"M\";[>=1000]0.0,\"K\";0"), s);
        }
        assert_eq!(show(-3.0, "0.00;[Red]\\-0.00", en), Out { text: "-3.00".into(), color: Some("#ff0000".into()), fill: None });
        assert_eq!(show(3.0, "[Color10]0", en).color.as_deref(), Some("#008000"));
        assert_eq!((t(5.0, ";;;"), t(-5.0, ";;;"), t(-0.001, "0.00"), t(0.0, "0;-0;\"none\"")), ("".into(), "".into(), "0.00".into(), "none".into()));
        let money = "_($* #,##0.00_);_($* (#,##0.00);_($* \"-\"??_);_(@_)";
        assert_eq!(show(-1234.5, money, en), Out { text: " $(1,234.50)".into(), color: None, fill: Some((2, ' ')) });
        assert_eq!(t(0.0, money), " $-   ");
        assert_eq!(show_text("a", money).unwrap().text, " a ");
        assert_eq!(show_text("jello", ";;;-@-@-").unwrap().text, "-jello-jello-");
        assert_eq!(show_text("jello", "0.00"), None);
        assert_eq!(t(5.0, "\"yes\";\"yes\";\"no\""), "yes");
        assert_eq!(t(1234.0, "General\" pcs\""), "1234 pcs");
    }

    #[test]
    fn digits_in_their_places() {
        for (n, c, s) in [
            (1234567.0, "?,?????????", "    1,234,567"),
            (1234567.0, "0,000000000", "0,001,234,567"),
            (1234567.0, ",#", ",1234567"),
            (1234567.0, "#,##.#", "1,234,567."),
            (1234567.0, "#,.#,", "1.2"),
            (123456789.0, "000-00-0000", "123-45-6789"),
            (1.1, "|??.??|", "| 1.1 |"),
            (123.45, "0,0.00%%", "1,234,500.00%%"),
            (0.00035, "#,##0.00%", "0.04%"),
            (2.5, "0", "3"),
            (1.005, "0.00", "1.01"),
            (123456.789, "0.00E+00", "1.23E+05"),
            (123456.789, "##0.0E+0", "123.5E+3"),
            (0.0000123456789, "|0,000000.0000|e+|0|", "|0,000,123.4568|e|-7|"),
            (-0.0000123456789, "|????.????|e-|?|", "-|1234.5679|e|-8|"),
            (0.0, "|#,######.####|e-|#|", "|0,000,000.|e|0|"),
            (9.99, "0E+0", "1E+1"),
            (1.2345678e142, "|#.#|e+|????|", "|1.2|e|+ 142|"),
        ] {
            assert_eq!(format_with_code(n, c), s, "{n} {c}");
        }
    }

    #[test]
    fn fractions() {
        for (n, c, s) in [
            (23.75, "|#\\:#/#|", "|23:3/4|"),
            (0.75, "|#\\:#/#|", "|3/4|"),
            (0.0, "|#\\:#/#|", "|0|"),
            (23.75, "|#-#-#\\:#/#|", "|-2-3:3/4|"),
            (0.75, "|#-#-#\\:#/#|", "|--3/4|"),
            (0.0, "|#\\:#=/=?|", "|0      |"),
            (1.0, "|#\\:? ?=/=#|", "|:1      |"),
            (23.75, "|#\\:? ?0#/000|", "|2:3  03/004|"),
            (0.75, "|?\\:?0=/=#|", "|   3=/=4|"),
            (0.0, "|#\\:? ?0#/000|", "|:0  00/001|"),
            (-3.75, "|#_#/#|", "-|15 /4|"),
            (0.0, "|#_#=/=0|", "|0 =/=1|"),
            (0.0, "|?\\:0=/=#|", "|0:0=/=1|"),
            (0.0, "|#\\:0=/=#|", "|0=/=1|"),
            (0.75, "|?\\:0=/=?|", "|  3=/=4|"),
            (0.75, "|#\\:?=/=#|", "| 3=/=4|"),
            (1.5, "# ??/??", "1  1/2 "),
            (3.14159, "# ??/??", "3 14/99"),
            (1.24, "# ?/16", "1 4/16"),
            (1.99, "# ?/8", "2    "),
            (0.3, "# ??/100", " 30/100"),
        ] {
            assert_eq!(format_with_code(n, c), s, "{n} {c}");
        }
    }

    #[test]
    fn time_that_goes_on_and_general() {
        let n = 3.14159;
        for (c, s) in [("[h]:m:s.000", "75:23:53.376"), ("[m]:s.000", "4523:53.376"), ("[ss].000", "271433.376"), ("s:m\" @ hour \"[hh]", "53:23 @ hour 75"), ("\"It was \"[h]\" [yes, \"h\"] hours and \"mm:ss", "It was 75 [yes, 75] hours and 23:53"), ("[s]\" [yes, \"ss\"] seconds\"", "271433 [yes, 271433] seconds")] {
            assert_eq!(format_with_code(n, c), s);
            assert_eq!(format_with_code(-n, c), format!("-{s}"));
        }
        for (c, s) in [("d-m-y", "16-10-48"), ("ddd-mmm-yyy", "Sat-Oct-1948"), ("hh:mm:ss a/p", "02:35:27 p"), ("h:m:s.000 A/P", "2:35:27.000 P"), ("d \\d\\a\\y\\s h am/pm", "16 days 2 PM"), ("hh:mm:ss m/d/yy", "14:35:27 10/16/48"), ("mmmmm", "O"), ("[$-409]mmmm d, yyyy;@", "October 16, 1948")] {
            assert_eq!(format_with_code(17822.607951388887, c), s, "{c}");
        }
        for (n, s) in [(1.2345678912, "1.234567891"), (1e11, "1E+11"), (112345900000.0, "1.12346E+11"), (1e10, "10000000000"), (1e-9, "0.000000001"), (1.123459e-10, "1.12346E-10"), (-0.01, "-0.01")] {
            assert_eq!(general(n), s);
        }
        since_1904(true);
        assert_eq!(format_with_code(17816.607951388887, "dddd-mmmm-yyyy d"), "Saturday-October-1952 11");
        assert_eq!(serial_from_ymd(2024, 12, 31), 44195.0);
        since_1904(false);
    }

    #[test]
    fn decimals_of_a_code() {
        let step = |c: &str, more| NumFormat::from_code(c).unwrap().with_decimals(more).code();
        assert_eq!(step("#,##0.00_);[Red](#,##0.00)", true), "#,##0.000_);[Red](#,##0.000)");
        assert_eq!(step("#,##0.0_);[Red](#,##0.0)", false), "#,##0_);[Red](#,##0)");
        assert_eq!(step("0\" kg\"", true), "0.0\" kg\"");
        assert_eq!(step("0.00E+00", false), "0.0E+00");
        assert_eq!(step("yyyy-mm", true), "yyyy-mm");
    }

    #[test]
    fn codes_read_into_the_model() {
        let nf = NumFormat::from_code("#,##0.00").unwrap();
        assert_eq!((nf.kind.as_str(), nf.decimals, nf.thousands, nf.code.clone()), ("number", Some(2), true, None));
        assert_eq!(NumFormat::from_code("0%").unwrap().kind, "percent");
        assert_eq!(NumFormat::from_code("dd/mm/yyyy").unwrap().kind, "date");
        assert_eq!(NumFormat::from_code("h:mm").unwrap().kind, "time");
        assert_eq!(NumFormat::from_code("[ss].00").unwrap().kind, "time");
        assert_eq!(NumFormat::from_code("mmm").unwrap().kind, "date");
        assert_eq!(NumFormat::from_code(";;;").unwrap().code(), ";;;");
        assert_eq!(NumFormat::from_code("General"), None);
        let cur = NumFormat::from_code("#,##0.00 \"€\"").unwrap();
        assert_eq!((cur.kind.as_str(), cur.symbol.as_deref(), cur.code.clone()), ("currency", Some("€"), None));
        assert_eq!(NumFormat { kind: "percent".into(), decimals: Some(1), ..Default::default() }.code(), "0.0%");
    }
}
