//! The spreadsheet formula engine: one authority for the Calc window, the AI
//! tools and the `.ods` / `.xlsx` export.
//!
//! A workbook is a list of named sheets, each a map `"A1" -> text`. A text
//! starting with `=` is a formula; anything else is a value, read the way a
//! person typed it (`2.50`, `10%`, `€ 5`, `1,234.5`; a leading `'` keeps it
//! text). `evaluate_workbook` computes every cell of every sheet at once:
//! formulas are parsed once, ordered by their dependencies, and evaluated in
//! that order, so a long chain of references (`B2=B1+A2` down 10,000 rows)
//! never recurses, and a loop of references is reported as `#CIRC!` instead
//! of a number.
//!
//! Formulas read like a pocket spreadsheet: `+ - * / ^`, `&` (join text),
//! `= <> < > <= >=`, a trailing `%`, cell refs (`A1`, `$A$1`), ranges
//! (`A1:B3`, whole columns `A:B`), refs into other sheets (`Sheet2!A1`,
//! `'My sheet'!A1:B3`), `"text"`, `TRUE` / `FALSE`, and functions (see
//! [`crate::functions`]). Both `,` and `;` separate arguments, and the common Italian names
//! (`SOMMA`, `SE`, `CERCA.VERT`, …) are read as their English ones.
//!
//! Errors are values, as in every spreadsheet: `#DIV/0!`, `#VALUE!`,
//! `#NAME?`, `#REF!`, `#NUM!`, `#N/A`, `#CIRC!`, `#ERROR!` (cannot be read).

use std::collections::{BTreeMap, HashMap};

use crate::functions;

/// The largest sheet: rows and columns.
pub const MAX_ROWS: u32 = 1_048_576;
pub const MAX_COLS: u32 = 16_384;

/* ── values ─────────────────────────────────────────────────── */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Null,
    Div0,
    Value,
    Name,
    Ref,
    Num,
    NA,
    Circ,
    Parse,
    /// A list with no room for its values, as the file says.
    Spill,
}

impl ErrorKind {
    pub fn code(self) -> &'static str {
        match self {
            ErrorKind::Null => "#NULL!",
            ErrorKind::Div0 => "#DIV/0!",
            ErrorKind::Value => "#VALUE!",
            ErrorKind::Name => "#NAME?",
            ErrorKind::Ref => "#REF!",
            ErrorKind::Num => "#NUM!",
            ErrorKind::NA => "#N/A",
            ErrorKind::Circ => "#CIRC!",
            ErrorKind::Parse => "#ERROR!",
            ErrorKind::Spill => "#SPILL!",
        }
    }

    /// As `.xlsx` files have it: Excel does not read codes it does not know.
    pub fn file_code(self) -> &'static str {
        match self {
            ErrorKind::Circ | ErrorKind::Parse | ErrorKind::Spill => "#VALUE!",
            k => k.code(),
        }
    }

    pub fn from_code(code: &str) -> Option<ErrorKind> {
        Some(match code.trim() {
            "#NULL!" => ErrorKind::Null,
            "#DIV/0!" => ErrorKind::Div0,
            "#VALUE!" => ErrorKind::Value,
            "#NAME?" => ErrorKind::Name,
            "#REF!" => ErrorKind::Ref,
            "#NUM!" => ErrorKind::Num,
            "#N/A" => ErrorKind::NA,
            "#CIRC!" => ErrorKind::Circ,
            "#ERROR!" => ErrorKind::Parse,
            "#SPILL!" => ErrorKind::Spill,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Empty,
    Number(f64),
    Text(String),
    Bool(bool),
    Error(ErrorKind),
}

impl Value {
    /// The value as a spreadsheet shows it in text (`&`, `CONCAT`, exports).
    pub fn to_text(&self) -> String {
        match self {
            Value::Empty => String::new(),
            Value::Number(n) => format_number(*n),
            Value::Text(s) => s.clone(),
            Value::Bool(b) => if *b { "TRUE".into() } else { "FALSE".into() },
            Value::Error(e) => e.code().into(),
        }
    }
}

/// Drop binary floating-point noise: 15 significant digits, so `0.1+0.2` is
/// 0.3 and `1.2*3` is 3.6, as a spreadsheet shows them.
pub fn clean(n: f64) -> f64 {
    if n == 0.0 || !n.is_finite() {
        return if n == 0.0 { 0.0 } else { n };
    }
    if n.trunc() == n && n.abs() < 1e15 {
        return n;
    }
    format!("{n:.14e}").parse().unwrap_or(n)
}

/// A number as plain canonical text: `3.6`, `1000`, `1e+21`.
pub fn format_number(n: f64) -> String {
    let n = clean(n);
    if n == n.trunc() && n.abs() < 1e15 {
        return format!("{}", n as i64);
    }
    format!("{n}")
}

/// Read a typed value: a number (with a sign, `%`, a currency symbol, and
/// `.` or `,` as either the decimal mark or thousands grouping), `TRUE` /
/// `FALSE`, or text. The window stores numbers with a `.` decimal mark;
/// AI-written and older values may carry a `,`, read leniently: `1,250` with
/// groups of three is a thousand-two-hundred-fifty, `2,50` is two and a half.
/// A leading `'` keeps the rest as text (`'00123`), as in every spreadsheet.
pub fn parse_value(raw: &str) -> Value {
    if let Some(rest) = raw.strip_prefix('\'') {
        return if rest.is_empty() { Value::Empty } else { Value::Text(rest.to_string()) };
    }
    let s = raw.trim();
    if s.is_empty() {
        return Value::Empty;
    }
    if s.starts_with('#') {
        if let Some(k) = ErrorKind::from_code(&s.to_ascii_uppercase()).filter(|k| !matches!(k, ErrorKind::Circ | ErrorKind::Parse | ErrorKind::Spill)) {
            return Value::Error(k);
        }
    }
    match s.to_ascii_uppercase().as_str() {
        "TRUE" | "VERO" => return Value::Bool(true),
        "FALSE" | "FALSO" => return Value::Bool(false),
        _ => {}
    }
    match parse_number_text(s) {
        Some(n) => Value::Number(n),
        None => Value::Text(raw.to_string()),
    }
}

const CURRENCY: &[char] = &['€', '$', '£', '¥'];

fn parse_number_text(s: &str) -> Option<f64> {
    let mut t = s.trim();
    // One currency symbol, before or after the number.
    if let Some(rest) = t.strip_prefix(CURRENCY) {
        t = rest.trim_start();
    } else if let Some(rest) = t.strip_suffix(CURRENCY) {
        t = rest.trim_end();
    }
    let mut percent = false;
    if let Some(rest) = t.strip_suffix('%') {
        percent = true;
        t = rest.trim_end();
    }
    let (sign, body) = match t.as_bytes().first() {
        Some(b'-') => (-1.0, &t[1..]),
        Some(b'+') => (1.0, &t[1..]),
        _ => (1.0, t),
    };
    // A currency symbol may also sit after the sign: `-€5`.
    let body = body.strip_prefix(CURRENCY).unwrap_or(body).trim_start();
    if body.is_empty() || !body.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') {
        return plain_float(body).map(|n| finish(sign * n, percent));
    }
    if !body.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    let canonical = canonical_digits(body)?;
    let n: f64 = canonical.parse().ok()?;
    Some(finish(sign * n, percent))
}

/// Scientific notation and the like (`1e3`), with no grouping.
fn plain_float(body: &str) -> Option<f64> {
    if body.is_empty() || !body.chars().next()?.is_ascii_digit() && !body.starts_with('.') {
        return None;
    }
    if !body.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-')) {
        return None;
    }
    body.parse::<f64>().ok().filter(|n| n.is_finite())
}

fn finish(n: f64, percent: bool) -> f64 {
    if percent { clean(n / 100.0) } else { n }
}

/// Digits with `.` and `,` to a Rust float literal. Both present: the last
/// one is the decimal mark. One of them: groups of exactly three after it,
/// more than once or with a leading 1–3 digits, mean grouping only when that
/// mark is `,`; a `.` is always decimal here (the window already turned an
/// Italian `1.000` into `1000`).
fn canonical_digits(body: &str) -> Option<String> {
    let has_dot = body.contains('.');
    let has_comma = body.contains(',');
    let (group, decimal) = match (has_dot, has_comma) {
        (true, true) => {
            if body.rfind('.') > body.rfind(',') { (',', '.') } else { ('.', ',') }
        }
        (false, true) => {
            if is_grouped(body, ',') { (',', '.') } else { ('\0', ',') }
        }
        _ => ('\0', '.'),
    };
    if body.matches(decimal).count() > 1 {
        return None;
    }
    if group != '\0' && !is_grouped(body.split(decimal).next().unwrap_or(""), group) {
        return None;
    }
    let mut out = String::with_capacity(body.len());
    for c in body.chars() {
        if c == group {
            continue;
        }
        out.push(if c == decimal { '.' } else { c });
    }
    if out.starts_with('.') {
        out.insert(0, '0');
    }
    Some(out)
}

/// `1,234,567` / `12,345`: a 1–3 digit head, then groups of three.
fn is_grouped(int_part: &str, mark: char) -> bool {
    let parts: Vec<&str> = int_part.split(mark).collect();
    parts.len() > 1
        && (1..=3).contains(&parts[0].len())
        && parts[0].chars().all(|c| c.is_ascii_digit())
        && parts[1..].iter().all(|p| p.len() == 3 && p.chars().all(|c| c.is_ascii_digit()))
}

/* ── cell references ────────────────────────────────────────── */

/// A cell position: 1-based row, 0-based column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Pos {
    pub row: u32,
    pub col: u32,
}

/// A cell of a workbook: the sheet's index and the position in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Key {
    pub sheet: u16,
    pub row: u32,
    pub col: u32,
}

impl Key {
    pub(crate) fn at(sheet: u16, p: Pos) -> Key {
        Key { sheet, row: p.row, col: p.col }
    }
}

/// `A1`, `$B$7`, `ab12`: a position, up to the last cell of a sheet.
pub fn parse_ref(text: &str) -> Option<Pos> {
    let b = text.as_bytes();
    let mut i = usize::from(b.first() == Some(&b'$'));
    let from = i;
    let mut col: u32 = 0;
    while i < b.len() && b[i].is_ascii_alphabetic() {
        if i - from == 3 {
            return None;
        }
        col = col * 26 + (b[i].to_ascii_uppercase() - b'A' + 1) as u32;
        i += 1;
    }
    if i == from || col > MAX_COLS {
        return None;
    }
    i += usize::from(b.get(i) == Some(&b'$'));
    let digits = &b[i..];
    if digits.is_empty() || digits.len() > 7 || digits[0] == b'0' || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let row = digits.iter().fold(0u32, |n, d| n * 10 + (d - b'0') as u32);
    (row <= MAX_ROWS).then_some(Pos { row, col: col - 1 })
}

/// `A`, `$BC`: a column, from 0.
pub fn parse_col(text: &str) -> Option<u32> {
    let s = text.strip_prefix('$').unwrap_or(text);
    if s.is_empty() || s.len() > 3 || !s.bytes().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let col = s.bytes().fold(0u32, |acc, b| acc * 26 + (b.to_ascii_uppercase() - b'A' + 1) as u32);
    (col <= MAX_COLS).then(|| col - 1)
}

pub fn col_name(col: u32) -> String {
    let mut n = col + 1;
    let mut s = String::new();
    while n > 0 {
        let rem = (n - 1) % 26;
        s.insert(0, (b'A' + rem as u8) as char);
        n = (n - 1) / 26;
    }
    s
}

pub fn ref_name(p: Pos) -> String {
    format!("{}{}", col_name(p.col), p.row)
}

/// `A1:C5`, `B2`, `A:C` (whole columns, to `max_rows`) → corners, ordered.
pub fn parse_range(text: &str, max_rows: u32) -> Option<(Pos, Pos)> {
    let t = text.trim();
    let t = t.rsplit_once('!').map(|(_, r)| r).unwrap_or(t);
    let (a, b) = t.split_once(':').unwrap_or((t, t));
    let (pa, pb) = match (parse_ref(a), parse_ref(b)) {
        (Some(pa), Some(pb)) => (pa, pb),
        _ => match (parse_col(a), parse_col(b)) {
            (Some(ca), Some(cb)) => (Pos { row: 1, col: ca }, Pos { row: max_rows.max(1), col: cb }),
            _ => return None,
        },
    };
    Some((
        Pos { row: pa.row.min(pb.row), col: pa.col.min(pb.col) },
        Pos { row: pa.row.max(pb.row), col: pa.col.max(pb.col) },
    ))
}

/// A sheet name as a formula writes it: bare when it reads as a name, in
/// quotes otherwise (`'My sheet'`, `'2026'`, `'A1'`).
pub fn quote_sheet(name: &str) -> String {
    let bare = name.chars().next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
        && parse_ref(name).is_none()
        && !matches!(name.to_ascii_uppercase().as_str(), "TRUE" | "FALSE");
    if bare { name.to_string() } else { format!("'{}'", name.replace('\'', "''")) }
}

/* ── tokens ─────────────────────────────────────────────────── */

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Str(String),
    Word(String),
    /// `Sheet2!` or `'My sheet'!`: the sheet the next reference reads.
    Sheet(String),
    /// `[...]` after a table's name, or alone in a table: what is between.
    Part(String),
    /// `{1,2;3,4}`: rows of values.
    List(Vec<Vec<Value>>),
    /// `#REF!`
    Error(ErrorKind),
    Op(&'static str),
}

const MAX_FORMULA_LEN: usize = 8 * 1024;

fn is_word_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '\\')
}

/// `[2]Sheet1!` at `i`: a sheet of another file, and where it ends.
fn far_sheet(chars: &[char], i: usize) -> Option<(String, usize)> {
    if chars.get(i) != Some(&'[') {
        return None;
    }
    let close = i + chars[i..].iter().take(260).position(|c| *c == ']')?;
    let end = close + chars[close..].iter().position(|c| *c == '!')?;
    let (file, sheet) = (&chars[i + 1..close], &chars[close + 1..end]);
    let fine = !file.is_empty() && !file.contains(&'[') && !sheet.is_empty() && sheet.iter().all(|c| is_word_char(*c));
    fine.then(|| (chars[i..end].iter().collect(), end + 1))
}

/// The values of `{...}`; `None` when it holds anything else.
fn list(text: &str) -> Option<Vec<Vec<Value>>> {
    let (mut rows, mut row, mut cur, mut quoted) = (Vec::new(), Vec::new(), String::new(), false);
    let one = |t: &str| {
        let t = t.trim();
        Some(match t.strip_prefix('"').and_then(|t| t.strip_suffix('"')) {
            Some(t) => Value::Text(t.replace("\"\"", "\"")),
            None => match (ErrorKind::from_code(t), parse_value(t)) {
                (Some(k), _) => Value::Error(k),
                (_, v @ (Value::Number(_) | Value::Bool(_))) => v,
                _ => return None,
            },
        })
    };
    for c in text.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                cur.push(c);
            }
            ',' if !quoted => row.push(one(&std::mem::take(&mut cur))?),
            ';' | '|' if !quoted => {
                row.push(one(&std::mem::take(&mut cur))?);
                rows.push(std::mem::take(&mut row));
            }
            c => cur.push(c),
        }
    }
    row.push(one(&cur)?);
    rows.push(row);
    rows.iter().all(|r| r.len() == rows[0].len()).then_some(rows)
}

fn tokenize(src: &str) -> Result<Vec<Tok>, ErrorKind> {
    placed(src).map(|t| t.0)
}

/// Whether white space after `before` stands between two operands.
fn between(before: &[Tok], after: &[char]) -> bool {
    let rows = || after.iter().find(|c| !c.is_ascii_digit() && **c != '$') == Some(&':');
    let starts = after.first().is_some_and(|c| (is_word_start(*c) || matches!(c, '\'' | '(')) || c.is_ascii_digit() && rows());
    starts
        && match before {
            [.., Tok::Word(w)] => after[0] != '(' || is_cell(w),
            [.., Tok::Part(_) | Tok::Op(")" | "#") | Tok::Error(ErrorKind::Ref)] => true,
            // `3:7 A:B`
            [.., Tok::Op(":"), Tok::Num(_)] => true,
            _ => false,
        }
}

/// Whether a word before a bracket is a cell all the same, and not a function like `LOG10`.
fn is_cell(word: &str) -> bool {
    parse_ref(word).is_some() && !crate::functions::knows(&canonical_name(word))
}

/// The pieces of a formula, and where each starts and ends, in characters.
fn placed(src: &str) -> Result<(Vec<Tok>, Vec<(usize, usize)>), ErrorKind> {
    if src.len() > MAX_FORMULA_LEN {
        return Err(ErrorKind::Parse);
    }
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let (mut spans, mut start) = (Vec::new(), 0);
    let mut i = 0;
    loop {
        if out.len() > spans.len() {
            spans.push((start, i));
        }
        let Some(&c) = chars.get(i) else { break };
        if c.is_whitespace() {
            start = i;
            while chars.get(i).is_some_and(|c| c.is_whitespace()) {
                i += 1;
            }
            // Between two references it is what they share.
            if between(&out, &chars[i..]) {
                out.push(Tok::Op(" "));
            }
            continue;
        }
        start = i;
        if c.is_ascii_digit() || (c == '.' && chars.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            // Scientific notation: 1.5e3, 2E-4.
            if i < chars.len() && (chars[i] == 'e' || chars[i] == 'E') {
                let mut j = i + 1;
                if j < chars.len() && (chars[j] == '+' || chars[j] == '-') {
                    j += 1;
                }
                if j < chars.len() && chars[j].is_ascii_digit() {
                    while j < chars.len() && chars[j].is_ascii_digit() {
                        j += 1;
                    }
                    i = j;
                }
            }
            let text: String = chars[start..i].iter().collect();
            out.push(Tok::Num(text.parse().map_err(|_| ErrorKind::Parse)?));
            continue;
        }
        if c == '"' {
            // "text", with "" for a quote inside.
            let mut s = String::new();
            i += 1;
            loop {
                match chars.get(i) {
                    None => return Err(ErrorKind::Parse),
                    Some('"') if chars.get(i + 1) == Some(&'"') => {
                        s.push('"');
                        i += 2;
                    }
                    Some('"') => {
                        i += 1;
                        break;
                    }
                    Some(ch) => {
                        s.push(*ch);
                        i += 1;
                    }
                }
            }
            out.push(Tok::Str(s));
            continue;
        }
        if c == '\'' {
            // 'My sheet'! with '' for a quote inside.
            let mut s = String::new();
            i += 1;
            loop {
                match chars.get(i) {
                    None => return Err(ErrorKind::Parse),
                    Some('\'') if chars.get(i + 1) == Some(&'\'') => {
                        s.push('\'');
                        i += 2;
                    }
                    Some('\'') => {
                        i += 1;
                        break;
                    }
                    Some(ch) => {
                        s.push(*ch);
                        i += 1;
                    }
                }
            }
            if chars.get(i) != Some(&'!') {
                return Err(ErrorKind::Parse);
            }
            i += 1;
            out.push(Tok::Sheet(s));
            continue;
        }
        if is_word_start(c) {
            let start = i;
            while i < chars.len() && is_word_char(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            if chars.get(i) == Some(&'!') {
                i += 1;
                out.push(Tok::Sheet(word));
            } else {
                out.push(Tok::Word(word));
            }
            continue;
        }
        if let Some((name, end)) = far_sheet(&chars, i).filter(|_| i == 0 || !is_word_char(chars[i - 1])) {
            out.push(Tok::Sheet(name));
            i = end;
            continue;
        }
        if c == '[' || c == '{' {
            // To the end that belongs to it.
            let (open, close) = if c == '[' { ('[', ']') } else { ('{', '}') };
            let (start, mut deep, mut quoted) = (i + 1, 0, false);
            loop {
                match chars.get(i) {
                    None => return Err(ErrorKind::Parse),
                    // In a table's column name `'` says the next one is meant.
                    Some('\'') if open == '[' => i += 1,
                    Some('"') if open == '{' => quoted = !quoted,
                    Some(ch) if *ch == open => deep += 1,
                    Some(ch) if *ch == close && !quoted => deep -= 1,
                    _ => {}
                }
                i += 1;
                if deep == 0 {
                    break;
                }
            }
            let text: String = chars[start..i - 1].iter().collect();
            out.push(if open == '[' { Tok::Part(text) } else { Tok::List(list(&text).ok_or(ErrorKind::Parse)?) });
            continue;
        }
        if c == '#' {
            let rest: String = chars[i..chars.len().min(i + 8)].iter().collect();
            // `B2#`: all the cells the formula in B2 fills.
            if matches!(out.last(), Some(Tok::Word(w)) if parse_ref(w).is_some()) && !chars[i - 1].is_whitespace() {
                i += 1;
                out.push(Tok::Op("#"));
                continue;
            }
            let found = ["#NULL!", "#DIV/0!", "#VALUE!", "#NAME?", "#REF!", "#NUM!", "#N/A"].into_iter().find(|e| rest.to_uppercase().starts_with(e));
            if found.is_none() && out.last() == Some(&Tok::Error(ErrorKind::Ref)) {
                i += 1;
                continue;
            }
            let Some((e, k)) = found.and_then(|e| Some((e, ErrorKind::from_code(e)?))) else { return Err(ErrorKind::Parse) };
            i += e.len();
            out.push(Tok::Error(k));
            continue;
        }
        let two: String = chars[i..(i + 2).min(chars.len())].iter().collect();
        let op: &'static str = match two.as_str() {
            "<=" => "<=",
            ">=" => ">=",
            "<>" => "<>",
            _ => match c {
                '+' => "+",
                '-' => "-",
                '*' => "*",
                '/' => "/",
                '^' => "^",
                '&' => "&",
                '=' => "=",
                '<' => "<",
                '>' => ">",
                '(' => "(",
                ')' => ")",
                ',' | ';' => ",",
                ':' => ":",
                '%' => "%",
                '@' => "@",
                _ => return Err(ErrorKind::Parse),
            },
        };
        i += op.len();
        out.push(Tok::Op(op));
    }
    Ok((out, spans))
}

/* ── syntax tree ────────────────────────────────────────────── */

/// What names in formulas mean.
pub struct Scope<'a> {
    /// Sheets by their name, lower case.
    pub(crate) sheets: HashMap<String, u16>,
    /// And as they are written.
    pub(crate) titles: Vec<String>,
    names: HashMap<(Option<u16>, String), (&'a str, Pos)>,
    /// A name among them reads as a cell.
    odd: bool,
    tables: HashMap<String, (u16, &'a Table)>,
}

impl<'a> Scope<'a> {
    pub fn new<'b>(sheets: impl Iterator<Item = &'b str>, names: &'a [Name], tables: &'a [Table]) -> Scope<'a> {
        let titles: Vec<String> = sheets.map(String::from).collect();
        let sheets: HashMap<String, u16> = titles.iter().enumerate().map(|(i, n)| (n.to_lowercase(), i as u16)).collect();
        let at = |n: &str| sheets.get(&n.to_lowercase()).copied();
        let list = names.iter().filter_map(|n| Some(((match &n.sheet { Some(s) => Some(at(s)?), None => None }, n.name.to_lowercase()), (n.body.as_str(), n.base)))).collect();
        let odd = names.iter().any(|n| parse_ref(&n.name).is_some());
        let tables = tables.iter().filter_map(|t| Some((t.name.to_lowercase(), (at(&t.sheet)?, t)))).collect();
        Scope { names: list, odd, tables, sheets, titles }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Expr {
    Num(f64),
    Str(String),
    Bool(bool),
    Ref(Key),
    Range(Key, Key),
    Neg(Box<Expr>),
    Percent(Box<Expr>),
    Bin(&'static str, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    Error(ErrorKind),
    /// Cells of a sheet that is not there.
    Gone,
    /// `f(a,,b)`
    Missing,
    /// From one reference to another, where one is worked out: `A1:INDEX(B:B,3)`.
    Span(Box<Expr>, Box<Expr>),
    /// The cells two references share, where one is worked out: `A1:B9 INDEX(..)`.
    Shared(Box<Expr>, Box<Expr>),
    /// Several references as one: `(A1:A3,C1)`.
    Areas(Vec<Expr>),
    /// Rows, columns and the values of `{1,2;3,4}`.
    List(usize, usize, Vec<Value>),
    /// `@A1:A9`: of several cells the one in this row or column.
    One(Box<Expr>),
}

/// Whether it is cells, as far as that shows before it is worked out.
fn refers(e: &Expr) -> bool {
    match e {
        Expr::Ref(_) | Expr::Range(..) | Expr::Gone | Expr::Span(..) | Expr::Shared(..) | Expr::Areas(_) | Expr::Error(ErrorKind::Name | ErrorKind::Ref | ErrorKind::Null) => true,
        Expr::Call(name, _) => matches!(name.as_str(), "INDEX" | "OFFSET" | "INDIRECT" | "IF" | "CHOOSE" | "XLOOKUP" | "ANCHORARRAY"),
        _ => false,
    }
}

/// The cells `a` and `b` share.
fn shared(a: Expr, b: Expr) -> Expr {
    let ends = |e: &Expr| match e {
        Expr::Ref(k) => Some((*k, *k)),
        Expr::Range(a, b) => Some(crate::eval::square(*a, *b)),
        _ => None,
    };
    match (a, b) {
        (Expr::Areas(v), b) => Expr::Areas(v.into_iter().map(|a| shared(a, b.clone())).collect()),
        (a, Expr::Areas(v)) => Expr::Areas(v.into_iter().map(|b| shared(a.clone(), b)).collect()),
        (a, b) => match (ends(&a), ends(&b)) {
            (Some(x), Some(y)) => match crate::eval::overlap(x, y) {
                Some((a, b)) if a == b => Expr::Ref(a),
                Some((a, b)) => Expr::Range(a, b),
                None => Expr::Error(ErrorKind::Null),
            },
            _ => Expr::Shared(Box::new(a), Box::new(b)),
        },
    }
}

/// Functions that take any number of ranges: several as one are as many arguments there.
fn takes_any(name: &str) -> bool {
    matches!(name, "SUM" | "AVERAGE" | "AVERAGEA" | "MIN" | "MINA" | "MAX" | "MAXA" | "COUNT" | "COUNTA" | "PRODUCT" | "MEDIAN" | "SUMSQ" | "STDEV" | "STDEV.S" | "STDEVA" | "STDEVP" | "STDEV.P" | "STDEVPA" | "VAR" | "VAR.S" | "VARA" | "VARP" | "VAR.P"
        | "VARPA" | "GEOMEAN" | "HARMEAN" | "AVEDEV" | "DEVSQ" | "KURT" | "SKEW" | "SKEW.P" | "MODE" | "MODE.SNGL" | "AND" | "OR" | "XOR" | "GCD" | "LCM" | "SUBTOTAL")
}

const MAX_DEPTH: u32 = 96;

struct Parser<'a> {
    toks: Vec<Tok>,
    pos: usize,
    depth: u32,
    /// The cell the formula is in (refs without a sheet read its sheet).
    at: Key,
    scope: &'a Scope<'a>,
    /// How many names it came through.
    names: u32,
    within: Within,
    /// OpenDocument and Excel tell apart which arguments may be lists.
    ods: bool,
    /// Pieces that start what stands for several values where one is asked.
    several: Vec<usize>,
    /// From where to where `@` goes, in pieces.
    ones: Vec<(usize, usize)>,
    /// Those of them that are the formula itself or an operand of it.
    outer: Vec<usize>,
}

/// What an operand is part of.
#[derive(Clone, Copy, PartialEq)]
enum Within {
    /// The formula itself: one value, whatever it is.
    Formula,
    /// A function: several values are a list there, unless the file means one of them.
    Function,
    /// A function that takes lists apart from the rest, like `SUMPRODUCT`.
    List,
}

impl Parser<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.toks.get(self.pos)
    }
    fn peek_op(&self, op: &str) -> bool {
        matches!(self.peek(), Some(Tok::Op(o)) if *o == op)
    }
    fn bump(&mut self) -> Option<Tok> {
        let t = self.toks.get(self.pos).cloned();
        self.pos += 1;
        t
    }
    /// One value is asked of what starts at piece `at`.
    fn asks(&mut self, at: usize, e: &Expr) {
        if self.within == Within::Function && functions::several(e) {
            self.several.push(at);
        }
    }

    fn pair(&mut self, op: &'static str, at: usize, left: Expr, right: fn(&mut Self) -> Result<Expr, ErrorKind>) -> Result<Expr, ErrorKind> {
        self.bump();
        let next = self.pos;
        let right = right(self)?;
        self.asks(at, &left);
        self.asks(next, &right);
        Ok(Expr::Bin(op, Box::new(left), Box::new(right)))
    }

    fn enter(&mut self) -> Result<(), ErrorKind> {
        self.depth += 1;
        if self.depth > MAX_DEPTH { Err(ErrorKind::Parse) } else { Ok(()) }
    }

    fn expr(&mut self) -> Result<Expr, ErrorKind> {
        self.enter()?;
        let r = self.comparison();
        self.depth -= 1;
        r
    }

    fn comparison(&mut self) -> Result<Expr, ErrorKind> {
        let at = self.pos;
        let mut left = self.concat()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(o)) if matches!(*o, "=" | "<>" | "<" | ">" | "<=" | ">=") => *o,
                _ => break,
            };
            left = self.pair(op, at, left, Self::concat)?;
        }
        Ok(left)
    }

    fn concat(&mut self) -> Result<Expr, ErrorKind> {
        let at = self.pos;
        let mut left = self.additive()?;
        while self.peek_op("&") {
            left = self.pair("&", at, left, Self::additive)?;
        }
        Ok(left)
    }

    fn additive(&mut self) -> Result<Expr, ErrorKind> {
        let at = self.pos;
        let mut left = self.term()?;
        loop {
            let op = if self.peek_op("+") { "+" } else if self.peek_op("-") { "-" } else { break };
            left = self.pair(op, at, left, Self::term)?;
        }
        Ok(left)
    }

    fn term(&mut self) -> Result<Expr, ErrorKind> {
        let at = self.pos;
        let mut left = self.power()?;
        loop {
            let op = if self.peek_op("*") { "*" } else if self.peek_op("/") { "/" } else { break };
            left = self.pair(op, at, left, Self::power)?;
        }
        Ok(left)
    }

    fn power(&mut self) -> Result<Expr, ErrorKind> {
        let at = self.pos;
        let mut left = self.unary()?;
        while self.peek_op("^") {
            left = self.pair("^", at, left, Self::unary)?;
        }
        Ok(left)
    }

    /// As in Excel and LibreOffice, a sign binds tighter than `^`: `-2^2` is 4.
    fn unary(&mut self) -> Result<Expr, ErrorKind> {
        if self.peek_op("-") {
            self.bump();
            self.enter()?;
            let at = self.pos;
            let inner = self.unary();
            self.depth -= 1;
            let inner = inner?;
            self.asks(at, &inner);
            return Ok(Expr::Neg(Box::new(inner)));
        }
        if self.peek_op("+") {
            self.bump();
            self.enter()?;
            let inner = self.unary();
            self.depth -= 1;
            return inner;
        }
        self.postfix()
    }

    fn postfix(&mut self) -> Result<Expr, ErrorKind> {
        let at = self.pos;
        let mut e = if self.peek_op("@") {
            self.bump();
            let e = self.whole()?;
            self.ones.push((at, self.pos));
            if self.within == Within::Formula {
                self.outer.push(at);
            }
            Expr::One(Box::new(e))
        } else {
            self.whole()?
        };
        while self.peek_op("%") {
            self.bump();
            self.asks(at, &e);
            e = Expr::Percent(Box::new(e));
        }
        Ok(e)
    }

    /// An operand, or what several beside each other share: `A1:C3 B2:D9`.
    fn whole(&mut self) -> Result<Expr, ErrorKind> {
        let mut e = self.filled()?;
        while self.peek_op(" ") {
            self.bump();
            let b = self.filled()?;
            if !refers(&e) || !refers(&b) {
                return Err(ErrorKind::Parse);
            }
            e = shared(e, b);
        }
        Ok(e)
    }

    /// An operand, or the cells filled from it: `B2#`.
    fn filled(&mut self) -> Result<Expr, ErrorKind> {
        let mut e = self.primary()?;
        // From one to the other: `A1:B2:C3`.
        while self.peek_op(":") && refers(&e) {
            self.bump();
            let b = self.primary()?;
            if !refers(&b) {
                return Err(ErrorKind::Parse);
            }
            e = Expr::Span(Box::new(e), Box::new(b));
        }
        if !self.peek_op("#") {
            return Ok(e);
        }
        self.bump();
        Ok(Expr::Call("ANCHORARRAY".into(), vec![e]))
    }

    /// What a name stands for: one of this sheet before one of the workbook.
    fn named(&self, sheet: Option<u16>, name: &str) -> Result<Expr, ErrorKind> {
        let name = name.to_lowercase();
        let own = Some(sheet.unwrap_or(self.at.sheet));
        if let Some((body, base)) = self.scope.names.get(&(own, name.clone())).or_else(|| self.scope.names.get(&(None, name.clone()))) {
            if self.names >= 16 {
                return Ok(Expr::Error(ErrorKind::Name));
            }
            // What it says about no sheet is of the one it is on.
            let mut toks = tokenize(body)?;
            carry(&mut toks, i64::from(self.at.row) - i64::from(base.row), i64::from(self.at.col) - i64::from(base.col));
            return parse_pieces(toks, Key { sheet: own.unwrap_or(self.at.sheet), ..self.at }, self.scope, self.names + 1, false).map(|p| p.0);
        }
        match self.scope.tables.get(&name) {
            Some((s, t)) => Ok(part_of(t, *s, "", self.at)),
            None => Ok(Expr::Error(ErrorKind::Name)),
        }
    }

    /// A reference after its (optional) sheet: `A1`, `A1:B3`, `A:B`.
    /// `sheet` is None for a sheet name that does not exist.
    fn reference(&mut self, sheet: Option<u16>, first: &str) -> Result<Expr, ErrorKind> {
        let a_cell = parse_ref(first);
        let a_col = parse_col(first);
        if self.peek_op(":") {
            self.bump();
            // The other end is worked out.
            if a_cell.is_some() && matches!((self.toks.get(self.pos), self.toks.get(self.pos + 1)), (Some(Tok::Word(_)), Some(Tok::Op("(")))) {
                let (Some(a), Some(s)) = (a_cell, sheet) else { return Ok(Expr::Gone) };
                let b = self.primary()?;
                return Ok(Expr::Span(Box::new(Expr::Ref(Key::at(s, a))), Box::new(b)));
            }
            let second = match self.bump() {
                Some(Tok::Word(w)) => w,
                // `Sheet1!A1:Sheet1!B3`: the second sheet must be the first.
                Some(Tok::Sheet(_)) => match self.bump() {
                    Some(Tok::Word(w)) => w,
                    _ => return Err(ErrorKind::Parse),
                },
                _ => return Err(ErrorKind::Parse),
            };
            let Some(s) = sheet else { return Ok(Expr::Gone) };
            if let (Some(a), Some(b)) = (a_cell, parse_ref(&second)) {
                return Ok(Expr::Range(Key::at(s, a), Key::at(s, b)));
            }
            if let (Some(a), Some(b)) = (a_col, parse_col(&second)) {
                return Ok(Expr::Range(Key { sheet: s, row: 1, col: a }, Key { sheet: s, row: MAX_ROWS, col: b }));
            }
            return Ok(Expr::Error(ErrorKind::Ref));
        }
        match (a_cell, sheet) {
            (Some(a), Some(s)) => Ok(Expr::Ref(Key::at(s, a))),
            (_, None) => Ok(Expr::Gone),
            (None, Some(s)) => self.named(Some(s), first),
        }
    }

    /// `3:7`, `$3:$7`: whole rows.
    fn whole_rows(&mut self, sheet: Option<u16>, first: &str) -> Option<Expr> {
        let row = |t: &str| t.strip_prefix('$').unwrap_or(t).parse::<u32>().ok().filter(|r| (1..=MAX_ROWS).contains(r));
        let a = row(first)?;
        if !self.peek_op(":") {
            return None;
        }
        let b = match self.toks.get(self.pos + 1)? {
            Tok::Num(n) if n.fract() == 0.0 => row(&format!("{n}"))?,
            Tok::Word(w) => row(w)?,
            _ => return None,
        };
        self.pos += 2;
        Some(match sheet {
            Some(s) => Expr::Range(Key { sheet: s, row: a, col: 0 }, Key { sheet: s, row: b, col: MAX_COLS - 1 }),
            None => Expr::Gone,
        })
    }

    fn primary(&mut self) -> Result<Expr, ErrorKind> {
        match self.bump() {
            Some(Tok::Num(n)) => {
                let own = Some(self.at.sheet);
                Ok(if n.fract() == 0.0 && self.peek_op(":") { self.whole_rows(own, &format!("{n}")) } else { None }.unwrap_or(Expr::Num(n)))
            }
            Some(Tok::Error(k)) => Ok(Expr::Error(k)),
            Some(Tok::List(rows)) => Ok(Expr::List(rows.len(), rows[0].len(), rows.into_iter().flatten().collect())),
            Some(Tok::Part(p)) => {
                // In a table one may leave its name out.
                let here = self.scope.tables.values().find(|(s, t)| *s == self.at.sheet && (t.area.0.row..=t.area.1.row).contains(&self.at.row) && (t.area.0.col..=t.area.1.col).contains(&self.at.col));
                Ok(here.map_or(Expr::Error(ErrorKind::Name), |(s, t)| part_of(t, *s, &p, self.at)))
            }
            Some(Tok::Str(s)) => Ok(Expr::Str(s)),
            Some(Tok::Op("(")) => {
                let e = self.expr()?;
                if !self.peek_op(",") {
                    return if self.bump() == Some(Tok::Op(")")) { Ok(e) } else { Err(ErrorKind::Parse) };
                }
                let mut areas = Vec::new();
                let mut next = e;
                loop {
                    match next {
                        Expr::Areas(v) => areas.extend(v),
                        e if refers(&e) => areas.push(e),
                        _ => return Err(ErrorKind::Parse),
                    }
                    match self.bump() {
                        Some(Tok::Op(",")) => next = self.expr()?,
                        Some(Tok::Op(")")) => return Ok(Expr::Areas(areas)),
                        _ => return Err(ErrorKind::Parse),
                    }
                }
            }
            Some(Tok::Sheet(name)) => {
                let idx = self.scope.sheets.get(&name.to_lowercase()).copied();
                match self.bump() {
                    Some(Tok::Word(w)) => match self.whole_rows(idx, &w) {
                        Some(e) => Ok(e),
                        None => self.reference(idx, &w),
                    },
                    Some(Tok::Num(n)) => self.whole_rows(idx, &format!("{n}")).ok_or(ErrorKind::Parse),
                    Some(Tok::Error(k)) => Ok(Expr::Error(k)),
                    _ => Err(ErrorKind::Parse),
                }
            }
            Some(Tok::Word(w)) => {
                if self.peek_op("(") {
                    self.bump();
                    let name = canonical_name(&w);
                    let outer = self.within;
                    let mut args = Vec::new();
                    if self.peek_op(")") {
                        self.bump();
                    } else {
                        loop {
                            // An empty argument (`IF(A1;;0)`) is an empty value.
                            if self.peek_op(",") || self.peek_op(")") {
                                args.push(Expr::Missing);
                            } else {
                                let at = self.pos;
                                // In a plain formula of an .xlsx file these ask one value again.
                                let on = outer == Within::List && (self.ods || !matches!(name.as_str(), "IF" | "IFS" | "IFERROR" | "IFNA" | "SWITCH" | "CHOOSE"));
                                self.within = if on || functions::takes_list(&name, args.len(), self.ods) { Within::List } else { Within::Function };
                                let e = self.expr()?;
                                if functions::takes_one(&name, args.len()) {
                                    self.asks(at, &e);
                                }
                                self.within = outer;
                                match e {
                                    Expr::Areas(v) if takes_any(&name) => args.extend(v),
                                    e => args.push(e),
                                }
                            }
                            match self.bump() {
                                Some(Tok::Op(",")) => continue,
                                Some(Tok::Op(")")) => break,
                                _ => return Err(ErrorKind::Parse),
                            }
                        }
                    }
                    let call = if name == "SINGLE" && args.len() == 1 { Expr::One(Box::new(args.remove(0))) } else { Expr::Call(name, args) };
                    // `OFFSET(..):B3`
                    if self.peek_op(":") {
                        self.bump();
                        let b = self.primary()?;
                        return Ok(Expr::Span(Box::new(call), Box::new(b)));
                    }
                    return Ok(call);
                }
                if let Some(Tok::Part(p)) = self.peek() {
                    let p = p.clone();
                    self.bump();
                    return Ok(match self.scope.tables.get(&w.to_lowercase()) {
                        Some((s, t)) => part_of(t, *s, &p, self.at),
                        None => Expr::Error(ErrorKind::Name),
                    });
                }
                let own = Some(self.at.sheet);
                // Files of programs with fewer columns have names like `MIN1`.
                if self.scope.odd && parse_ref(&w).is_some() && !w.contains('$') && [own, None].iter().any(|s| self.scope.names.contains_key(&(*s, w.to_lowercase()))) {
                    return self.named(None, &w);
                }
                if let Some(e) = self.whole_rows(own, &w) {
                    return Ok(e);
                }
                if parse_ref(&w).is_some() || (parse_col(&w).is_some() && self.peek_op(":")) {
                    return self.reference(own, &w);
                }
                match w.to_uppercase().as_str() {
                    "TRUE" | "VERO" => Ok(Expr::Bool(true)),
                    "FALSE" | "FALSO" => Ok(Expr::Bool(false)),
                    _ => self.named(None, &w),
                }
            }
            _ => Err(ErrorKind::Parse),
        }
    }
}

pub(crate) fn parse_formula(src: &str, at: Key, scope: &Scope) -> Result<Expr, ErrorKind> {
    parse_pieces(tokenize(src)?, at, scope, 0, false).map(|p| p.0)
}

/// Moves the references without `$` in what a name stands for; past the last row or column
/// they go on from the first.
fn carry(toks: &mut [Tok], rows: i64, cols: i64) {
    if (rows, cols) == (0, 0) {
        return;
    }
    for i in 0..toks.len() {
        let near = |k: Option<usize>| k.and_then(|k| toks.get(k)).is_some_and(|t| *t == Tok::Op(":"));
        let ranged = near(i.checked_sub(1)) || near(Some(i + 1));
        let called = toks.get(i + 1) == Some(&Tok::Op("("));
        if let Tok::Word(w) = &mut toks[i] {
            if !called && (parse_ref(w).is_some() || ranged && parse_col(w).is_some()) {
                *w = around(w, rows, cols);
            }
        }
    }
}

/// One reference moved, going on from the first row or column past the last.
fn around(word: &str, rows: i64, cols: i64) -> String {
    let (fixed_col, rest) = word.strip_prefix('$').map_or((false, word), |r| (true, r));
    let letters: String = rest.chars().take_while(char::is_ascii_alphabetic).collect();
    let tail = &rest[letters.len()..];
    let (fixed_row, digits) = tail.strip_prefix('$').map_or((false, tail), |r| (true, r));
    let Some(col) = parse_col(&letters) else { return word.into() };
    let col = if fixed_col { col } else { (i64::from(col) + cols).rem_euclid(i64::from(MAX_COLS)) as u32 };
    let mut out = format!("{}{}", if fixed_col { "$" } else { "" }, col_name(col));
    if let Ok(row) = digits.parse::<i64>() {
        let row = if fixed_row { row } else { (row - 1 + rows).rem_euclid(i64::from(MAX_ROWS)) + 1 };
        out.push_str(&format!("{}{row}", if fixed_row { "$" } else { "" }));
    }
    out
}

/// What a name stands for, written from another cell.
pub fn rebase(body: &str, from: Pos, to: Pos) -> String {
    let (rows, cols) = (i64::from(to.row) - i64::from(from.row), i64::from(to.col) - i64::from(from.col));
    if (rows, cols) == (0, 0) {
        return body.into();
    }
    join_pieces(&formula_pieces(body).into_iter().map(|p| match p {
        Piece::Ref { sheet, word } => Piece::Ref { sheet, word: around(&word, rows, cols) },
        p => p,
    }).collect::<Vec<_>>())
}

/// The formula, and the parser with what it saw on the way.
fn parse_pieces<'a>(toks: Vec<Tok>, at: Key, scope: &'a Scope<'a>, names: u32, ods: bool) -> Result<(Expr, Parser<'a>), ErrorKind> {
    if toks.is_empty() {
        return Err(ErrorKind::Parse);
    }
    let mut p = Parser { toks, pos: 0, depth: 0, at, scope, names, within: Within::Formula, ods, several: Vec::new(), ones: Vec::new(), outer: Vec::new() };
    let e = p.expr()?;
    if p.pos != p.toks.len() {
        return Err(ErrorKind::Parse);
    }
    Ok((e, p))
}

/// Between the formulas here and those of files. Where a function asks one value and gets
/// several cells, a plain formula of a file takes the one in its row or column, and only
/// an array formula works on all of them. Here it is always all of them, and `@` before
/// them says one.
pub struct Forms<'a> {
    scope: Scope<'a>,
    sheets: Vec<&'a str>,
    named: bool,
    ods: bool,
    /// The last cells of what array formulas fill, by their first.
    areas: HashMap<Key, Pos>,
}

impl<'a> Forms<'a> {
    pub fn new(wb: &'a crate::workbook::Workbook, ods: bool) -> Forms<'a> {
        let sheets: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).chain(wb.outside.sheets.iter().map(|s| s.name.as_str())).collect();
        let mut areas = HashMap::new();
        for (i, s) in wb.sheets.iter().enumerate().filter(|_| ods) {
            areas.extend(s.arrays.0.keys().filter_map(|k| Some((parse_ref(k)?, s.array_at(k)?))).map(|(p, (rows, cols))| (Key::at(i as u16, p), Pos { row: p.row + rows.max(1) - 1, col: p.col + cols.max(1) - 1 })));
        }
        Forms { scope: Scope::new(sheets.iter().copied(), &wb.names, &wb.tables), sheets, named: !wb.names.is_empty(), ods, areas }
    }

    /// A plain formula of a file as it is written here, when that is another way.
    pub fn read(&self, raw: &str, sheet: usize, at: Pos) -> Option<String> {
        let src = raw.trim_start().strip_prefix('=')?;
        if !self.named && !src.contains([':', '[', '#']) || !src.contains('(') {
            return None;
        }
        let (toks, spans) = placed(src).ok()?;
        let (e, p) = parse_pieces(toks, Key::at(sheet as u16, at), &self.scope, 0, self.ods).ok()?;
        let mut several = p.several;
        if several.is_empty() || !crate::eval::known(&e) {
            return None;
        }
        several.sort_unstable();
        several.dedup();
        let mut starts = several.into_iter().filter_map(|t| spans.get(t)).map(|s| s.0).peekable();
        let mut out = String::from("=");
        for (i, c) in src.chars().enumerate() {
            if starts.next_if_eq(&i).is_some() {
                out.push('@');
            }
            out.push(c);
        }
        Some(out)
    }

    /// A formula with the cells where it names a table or parts of one, or what a formula
    /// fills: `.ods` files have neither.
    pub fn flat(&self, raw: &str, sheet: usize, at: Pos) -> Option<String> {
        let src = raw.trim_start().strip_prefix('=').filter(|s| !self.scope.tables.is_empty() || !self.areas.is_empty() && s.contains('#'))?;
        let (toks, spans) = placed(src).ok()?;
        let at = Key::at(sheet as u16, at);
        let mut cuts: Vec<(usize, usize, String)> = Vec::new();
        for (i, t) in toks.iter().enumerate() {
            let next = toks.get(i + 1);
            if let (Tok::Word(w), Some(Tok::Op("#"))) = (t, next) {
                let sheet = match i.checked_sub(1).map(|k| &toks[k]) {
                    Some(Tok::Sheet(s)) => self.scope.sheets.get(&s.to_lowercase()).copied(),
                    _ => Some(at.sheet),
                };
                if let Some((a, b)) = parse_ref(w).and_then(|a| Some((a, self.areas.get(&Key::at(sheet?, a))?))) {
                    let name = |p: Pos| format!("${}${}", col_name(p.col), p.row);
                    cuts.push((spans.get(i)?.0, spans.get(i + 1)?.1, if a == *b { name(a) } else { format!("{}:{}", name(a), name(*b)) }));
                }
                continue;
            }
            let cells = match t {
                Tok::Word(w) if !matches!(next, Some(Tok::Op("("))) => self.scope.tables.get(&w.to_lowercase()).map(|(s, t)| match next {
                    Some(Tok::Part(p)) => (part_of(t, *s, p, at), i + 1),
                    _ => (part_of(t, *s, "", at), i),
                }),
                Tok::Part(p) if i == 0 || !matches!(toks[i - 1], Tok::Word(_)) => {
                    self.scope.tables.values().find(|(s, t)| *s == at.sheet && (t.area.0.row..=t.area.1.row).contains(&at.row) && (t.area.0.col..=t.area.1.col).contains(&at.col)).map(|(s, t)| (part_of(t, *s, p, at), i))
                }
                _ => None,
            };
            let Some((e, last)) = cells else { continue };
            let name = |k: Key| format!("${}${}", col_name(k.col), k.row);
            let of = |k: Key| if k.sheet == at.sheet { String::new() } else { format!("{}!", quote_sheet(self.sheets.get(k.sheet as usize).unwrap_or(&""))) };
            let text = match e {
                Expr::Ref(k) => format!("{}{}", of(k), name(k)),
                Expr::Range(a, b) => format!("{}{}:{}", of(a), name(a), name(b)),
                _ => "#REF!".into(),
            };
            cuts.push((spans.get(i)?.0, spans.get(last)?.1, text));
        }
        if cuts.is_empty() {
            return None;
        }
        let chars: Vec<char> = src.chars().collect();
        let (mut out, mut from) = (String::from("="), 0);
        for (a, b, t) in cuts {
            out.extend(chars.get(from..a)?);
            out.push_str(&t);
            from = b;
        }
        out.extend(chars.get(from..)?);
        Some(out)
    }

    pub fn ods(&self) -> bool {
        self.ods
    }

    /// Whether other programs call an `.xlsx` with this formula in it damaged, and drop the
    /// formula or the whole file: broken syntax, a sheet that is not there, too few or too
    /// many values for a function, more letters than a formula takes there.
    pub fn refused(&self, raw: &str, sheet: usize, at: Pos) -> bool {
        let Some(src) = raw.trim_start().strip_prefix('=') else { return false };
        let Ok(toks) = tokenize(src) else { return true };
        let bad = |t: &Tok| match t {
            Tok::Sheet(s) => !s.contains(['[', ':']) && !self.scope.sheets.contains_key(&s.to_lowercase()),
            Tok::Str(s) => s.chars().count() > 255,
            _ => false,
        };
        toks.iter().any(bad) || parse_pieces(toks, Key::at(sheet as u16, at), &self.scope, 0, self.ods).map_or(true, |(e, _)| miscounted(&e))
    }

    /// A formula as files have it, and whether it has to be an array formula there.
    pub fn write(&self, raw: &str, sheet: usize, at: Pos) -> (String, bool) {
        let flat = if self.ods { self.flat(raw, sheet, at) } else { None };
        let raw = flat.as_deref().unwrap_or(raw);
        let Some(src) = raw.trim_start().strip_prefix('=') else { return (raw.into(), false) };
        if !src.contains('@') {
            return (raw.into(), self.read(raw, sheet, at).is_some());
        }
        let Ok((toks, spans)) = placed(src) else { return (raw.into(), false) };
        let Ok((_, p)) = parse_pieces(toks, Key::at(sheet as u16, at), &self.scope, 0, self.ods) else { return (raw.into(), false) };
        let place = |t: usize| spans.get(t).copied().unwrap_or_default();
        // A formula is one value: at the top of it `@` changes nothing.
        let own = |outer: bool| p.ones.iter().filter(|o| p.outer.contains(&o.0) == outer).map(|(a, b)| (place(*a).0, place(b - 1).1)).collect::<Vec<_>>();
        let (outer, inner) = (own(true), own(false));
        let written = |ones: &[(usize, usize)], open: &str, close: &str| {
            let mut out = String::from("=");
            for (i, c) in src.chars().chain([' ']).enumerate() {
                ones.iter().filter(|o| o.1 == i).for_each(|_| out.push_str(close));
                if ones.iter().any(|o| o.0 == i) { out.push_str(open) } else { out.push(c) }
            }
            out.pop();
            out
        };
        let all: Vec<(usize, usize)> = outer.iter().chain(&inner).copied().collect();
        let (raw, bare) = (written(&outer, "", ""), written(&all, "", ""));
        let asks = self.read(&bare, sheet, at);
        if inner.is_empty() || asks.as_ref() == Some(&raw) { (bare, inner.is_empty() && asks.is_some()) } else { (written(&all, "SINGLE(", ")"), true) }
    }
}

/// The fewest and the most values some functions take: with others a file is damaged.
fn takes(name: &str) -> Option<(usize, usize)> {
    Some(match name {
        "PI" | "NOW" | "TODAY" | "RAND" | "TRUE" | "FALSE" | "NA" => (0, 0),
        "ABS" | "SQRT" | "INT" | "EXP" | "LN" | "LOG10" | "SIN" | "COS" | "TAN" | "ASIN" | "ACOS" | "ATAN" | "SIGN" | "FACT" | "DEGREES" | "RADIANS" | "LEN" | "UPPER" | "LOWER" | "PROPER" | "TRIM" | "CLEAN" | "CODE" | "CHAR"
        | "NOT" | "YEAR" | "MONTH" | "DAY" | "HOUR" | "MINUTE" | "SECOND" | "ISBLANK" | "ISNUMBER" | "ISTEXT" | "ISERROR" | "ISERR" | "ISNA" | "ISLOGICAL" | "COUNTBLANK" | "ROWS" | "COLUMNS" => (1, 1),
        "SUM" | "AVERAGE" | "MIN" | "MAX" | "COUNT" | "COUNTA" | "PRODUCT" | "MEDIAN" | "AND" | "OR" | "CONCATENATE" => (1, 255),
        "ROUND" | "ROUNDUP" | "ROUNDDOWN" | "MOD" | "POWER" | "ATAN2" | "COUNTIF" | "IFERROR" | "EXACT" | "REPT" | "LARGE" | "SMALL" | "TEXT" => (2, 2),
        "IF" | "SUMIF" | "AVERAGEIF" | "MATCH" | "FIND" | "SEARCH" => (2, 3),
        "VLOOKUP" | "HLOOKUP" => (3, 4),
        "DATE" | "TIME" | "MID" => (3, 3),
        "LEFT" | "RIGHT" => (1, 2),
        _ => return None,
    })
}

fn miscounted(e: &Expr) -> bool {
    match e {
        Expr::Call(name, args) => takes(name).is_some_and(|(a, b)| !(a..=b).contains(&args.len())) || args.iter().any(miscounted),
        Expr::Neg(a) | Expr::Percent(a) | Expr::One(a) => miscounted(a),
        Expr::Bin(_, a, b) | Expr::Span(a, b) | Expr::Shared(a, b) => miscounted(a) || miscounted(b),
        Expr::Areas(v) => v.iter().any(miscounted),
        _ => false,
    }
}

/// `SINGLE(x)`, as files write it, is `@x` here, and `ANCHORARRAY(B2)` is `B2#`.
pub fn with_ones(f: &str) -> String {
    let one = said(f.to_string(), "SINGLE(", |x| Some(format!("@{x}")));
    said(one, "ANCHORARRAY(", |x| parse_ref(x.rsplit('!').next().unwrap_or(x)).map(|_| format!("{x}#")))
}

/// The calls that open with `call`, each as `f` writes what is in it.
fn said(mut s: String, call: &str, f: impl Fn(&str) -> Option<String>) -> String {
    let word = |c: Option<char>| c.is_some_and(is_word_char);
    let mut from = 0;
    while let Some(i) = s[from..].find(call).map(|i| i + from) {
        from = i + call.len();
        if word(s[..i].chars().next_back()) {
            continue;
        }
        let (mut deep, mut quote, mut end) = (1, None, None);
        for (k, c) in s[from..].char_indices() {
            match (c, quote) {
                (c, Some(q)) => {
                    if c == q {
                        quote = None;
                    }
                }
                ('"' | '\'', None) => quote = Some(c),
                ('(', None) => deep += 1,
                (')', None) => deep -= 1,
                _ => {}
            }
            if deep == 0 {
                end = Some(from + k);
                break;
            }
        }
        let Some(end) = end else { break };
        let Some(new) = f(&s[from..end]) else { continue };
        s = format!("{}{new}{}", &s[..i], &s[end + 1..]);
        from = i;
    }
    s
}

/// The cells of a table that `Table[part]` stands for: `Price`, `[#All],[Price]`,
/// `@Price`, `[#This Row],[Price]`, `[Price]:[Tax]`; nothing is all its rows.
fn part_of(t: &Table, sheet: u16, part: &str, at: Key) -> Expr {
    let (a, b) = t.area;
    let (first, last) = (a.row + u32::from(t.head), b.row.saturating_sub(u32::from(t.total)));
    let (mut rows, mut cols): (Option<(u32, u32)>, Option<(u32, u32)>) = (None, None);
    let add = |r: &mut Option<(u32, u32)>, x: (u32, u32)| *r = Some(r.map_or(x, |r| (r.0.min(x.0), r.1.max(x.1))));
    // The names in brackets, `'` before one that is meant; without brackets it is one name.
    let mut items: Vec<String> = Vec::new();
    let mut body = part.trim();
    if let Some(rest) = body.strip_prefix('@') {
        rows = Some((at.row, at.row));
        body = rest.trim();
    }
    if body.starts_with('[') {
        let (mut cur, mut deep, mut meant) = (String::new(), 0, false);
        for c in body.chars() {
            match c {
                c if meant => {
                    cur.push(c);
                    meant = false;
                }
                '\'' => meant = true,
                '[' => deep += 1,
                ']' => {
                    deep -= 1;
                    items.push(std::mem::take(&mut cur));
                }
                c if deep > 0 => cur.push(c),
                _ => {}
            }
        }
    } else if !body.is_empty() {
        let mut meant = false;
        items.push(body.chars().filter(|c| { let skip = *c == '\'' && !meant; meant = skip; !skip }).collect());
    }
    for i in &items {
        match i.to_lowercase().as_str() {
            "#all" => add(&mut rows, (a.row, b.row)),
            "#data" => add(&mut rows, (first, last)),
            "#headers" if t.head => add(&mut rows, (a.row, a.row)),
            "#totals" if t.total => add(&mut rows, (b.row, b.row)),
            "#this row" => add(&mut rows, (at.row, at.row)),
            "#headers" | "#totals" => return Expr::Error(ErrorKind::Ref),
            n => match t.columns.iter().position(|c| c.to_lowercase() == n) {
                Some(c) => add(&mut cols, (a.col + c as u32, a.col + c as u32)),
                None => return Expr::Error(ErrorKind::Ref),
            },
        }
    }
    let (r, c) = (rows.unwrap_or((first, last)), cols.unwrap_or((a.col, b.col)));
    let (x, y) = (Key { sheet, row: r.0, col: c.0 }, Key { sheet, row: r.1, col: c.1 });
    if x == y { Expr::Ref(x) } else { Expr::Range(x, y) }
}

/// The English name of a function, for the Italian names people type.
fn canonical_name(name: &str) -> String {
    let up = name.to_uppercase();
    let english = match up.as_str() {
        "SOMMA" => "SUM",
        "MEDIA" => "AVERAGE",
        "CONTA.NUMERI" => "COUNT",
        "CONTA.VALORI" => "COUNTA",
        "CONTA.VUOTE" => "COUNTBLANK",
        "PRODOTTO" => "PRODUCT",
        "MEDIANA" => "MEDIAN",
        "ARROTONDA" => "ROUND",
        "ARROTONDA.PER.ECC" => "ROUNDUP",
        "ARROTONDA.PER.DIF" => "ROUNDDOWN",
        "ASS" => "ABS",
        "RADQ" => "SQRT",
        "POTENZA" => "POWER",
        "RESTO" => "MOD",
        "SE" => "IF",
        "SE.ERRORE" => "IFERROR",
        "SE.NON.DISP." | "SE.NON.DISP" => "IFNA",
        "E" => "AND",
        "O" => "OR",
        "NON" => "NOT",
        "SOMMA.SE" => "SUMIF",
        "CONTA.SE" => "COUNTIF",
        "MEDIA.SE" => "AVERAGEIF",
        "SOMMA.PIÙ.SE" | "SOMMA.PIU.SE" => "SUMIFS",
        "CONTA.PIÙ.SE" | "CONTA.PIU.SE" => "COUNTIFS",
        "MEDIA.PIÙ.SE" | "MEDIA.PIU.SE" => "AVERAGEIFS",
        "MIN.PIÙ.SE" | "MIN.PIU.SE" => "MINIFS",
        "MAX.PIÙ.SE" | "MAX.PIU.SE" => "MAXIFS",
        "CERCA.VERT" => "VLOOKUP",
        "CERCA.ORIZZ" => "HLOOKUP",
        "CERCA.X" => "XLOOKUP",
        "INDICE" => "INDEX",
        "CONFRONTA" => "MATCH",
        "RIGHE" => "ROWS",
        "COLONNE" => "COLUMNS",
        "OGGI" => "TODAY",
        "ADESSO" => "NOW",
        "DATA" => "DATE",
        "DATA.VALORE" => "DATEVALUE",
        "ANNO" => "YEAR",
        "MESE" => "MONTH",
        "GIORNO" => "DAY",
        "ORA" => "HOUR",
        "MINUTO" => "MINUTE",
        "SECONDO" => "SECOND",
        "GIORNO.SETTIMANA" => "WEEKDAY",
        "TESTO" => "TEXT",
        "TESTO.UNISCI" => "TEXTJOIN",
        "CONCATENA" => "CONCATENATE",
        "LUNGHEZZA" => "LEN",
        "MAIUSC" => "UPPER",
        "MINUSC" => "LOWER",
        "ANNULLA.SPAZI" => "TRIM",
        "SINISTRA" => "LEFT",
        "DESTRA" => "RIGHT",
        "STRINGA.ESTRAI" => "MID",
        "SOSTITUISCI" => "SUBSTITUTE",
        "MATR.SOMMA.PRODOTTO" => "SUMPRODUCT",
        "SUBTOTALE" => "SUBTOTAL",
        "GRANDE" => "LARGE",
        "PICCOLO" => "SMALL",
        "RANGO" => "RANK",
        "DEV.ST" => "STDEV",
        "TRONCA" => "TRUNC",
        "SEGNO" => "SIGN",
        "ARROTONDA.ECCESSO" => "CEILING",
        "ARROTONDA.DIFETTO" => "FLOOR",
        "CASUALE" => "RAND",
        "CASUALE.TRA" => "RANDBETWEEN",
        "SCEGLI" => "CHOOSE",
        "PIÙ.SE" | "PIU.SE" => "IFS",
        "VAL.VUOTO" => "ISBLANK",
        "VAL.NUMERO" => "ISNUMBER",
        "VAL.TESTO" => "ISTEXT",
        "VAL.ERRORE" => "ISERROR",
        "VAL.NON.DISP" => "ISNA",
        "RIF.RIGA" => "ROW",
        "RIF.COLONNA" => "COLUMN",
        "SCARTO" => "OFFSET",
        "INDIRETTO" => "INDIRECT",
        "CERCA" => "LOOKUP",
        "TROVA" => "FIND",
        "RICERCA" => "SEARCH",
        "RIMPIAZZA" => "REPLACE",
        "RIPETI" => "REPT",
        "VALORE" => "VALUE",
        "IDENTICO" => "EXACT",
        "MAIUSC.INIZ" => "PROPER",
        "GIORNI" => "DAYS",
        "GIORNI.LAVORATIVI.TOT" => "NETWORKDAYS",
        "GIORNO.LAVORATIVO" => "WORKDAY",
        "FINE.MESE" => "EOMONTH",
        "DATA.MESE" => "EDATE",
        "ORARIO" => "TIME",
        "NUM.SETTIMANA" => "WEEKNUM",
        "RATA" => "PMT",
        "VAL.FUT" => "FV",
        "VA" => "PV",
        "VAN" => "NPV",
        "TIR.COST" => "IRR",
        other => other,
    };
    english.to_string()
}

pub use crate::eval::{evaluate, Input, Kept, Name, Output, Table};
pub use crate::functions::FUNCTIONS;

/// A formula as LibreOffice and Excel read it: English function names, `,`
/// between arguments, refs untouched. Used for the exports.
pub fn canonical_formula(formula: &str) -> String {
    let body = formula.strip_prefix('=').unwrap_or(formula);
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::with_capacity(body.len() + 8);
    let mut i = 0;
    // Where the last reference begins with its sheet, and how deep in the brackets of a table.
    let (mut own, mut deep) = (0, 0);
    // In `{1,2;3,4}` a semicolon starts another row.
    let mut list = false;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            // "text" and 'sheet names' are copied as they are.
            own = out.len();
            out.push(c);
            i += 1;
            while i < chars.len() {
                out.push(chars[i]);
                if chars[i] == c {
                    if chars.get(i + 1) == Some(&c) {
                        out.push(c);
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        if is_word_start(c) {
            let start = i;
            while i < chars.len() && is_word_char(chars[i]) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let next = chars[i..].iter().find(|c| !c.is_whitespace());
            if next == Some(&'(') {
                out.push_str(&canonical_name(&word));
            } else {
                if !out.ends_with('!') {
                    own = out.len();
                }
                out.push_str(&word);
                if chars.get(i) == Some(&'#') && deep == 0 && parse_ref(&word).is_some() {
                    // The file a sheet is in goes with it: `[1]Data!B2`.
                    if let Some(k) = out[..own].strip_suffix(']').and_then(|t| t.rfind('[')) {
                        own = k;
                    }
                    out.insert_str(own, "ANCHORARRAY(");
                    out.push(')');
                    i += 1;
                }
            }
            continue;
        }
        match c {
            '[' => deep += 1,
            ']' => deep -= 1,
            '{' => list = true,
            '}' => list = false,
            _ => {}
        }
        out.push(if c == ';' && !list { ',' } else { c });
        i += 1;
    }
    format!("={out}")
}

/* ── rewriting references (paste, sort, renamed sheets) ─────── */

/// A piece of formula text: plain text, or a reference with its sheet.
#[derive(Debug, Clone, PartialEq)]
pub enum Piece {
    Text(String),
    /// `sheet` as written (unquoted), `word` a cell ref (`$A1`) or a column
    /// (`A`, in `A:B`).
    Ref { sheet: Option<String>, word: String },
    /// A name that belongs to a sheet (`Data!Total`): it stays what it is wherever the
    /// formula goes.
    Name { sheet: String, word: String },
}

/// Split a formula (with or without `=`) into text and references.
pub fn formula_pieces(formula: &str) -> Vec<Piece> {
    let chars: Vec<char> = formula.chars().collect();
    let mut out: Vec<Piece> = Vec::new();
    let mut text = String::new();
    let mut i = 0;
    let flush = |text: &mut String, out: &mut Vec<Piece>| {
        if !text.is_empty() {
            out.push(Piece::Text(std::mem::take(text)));
        }
    };
    let read_word = |i: &mut usize| -> String {
        let start = *i;
        while *i < chars.len() && is_word_char(chars[*i]) {
            *i += 1;
        }
        chars[start..*i].iter().collect()
    };
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            text.push(c);
            i += 1;
            while i < chars.len() {
                text.push(chars[i]);
                if chars[i] == '"' {
                    if chars.get(i + 1) == Some(&'"') {
                        text.push('"');
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                i += 1;
            }
            continue;
        }
        let far = far_sheet(&chars, i).filter(|_| i == 0 || !is_word_char(chars[i - 1]));
        if c == '[' && far.is_none() {
            // A table's column (`Sales[Q1]`), or a name of another file.
            let mut deep = 0;
            while i < chars.len() {
                text.push(chars[i]);
                match chars[i] {
                    '[' => deep += 1,
                    ']' => deep -= 1,
                    '\'' if i + 1 < chars.len() => {
                        i += 1;
                        text.push(chars[i]);
                    }
                    _ => {}
                }
                i += 1;
                if deep == 0 {
                    break;
                }
            }
            continue;
        }
        let mut sheet: Option<String> = None;
        let mut j = i;
        if let Some((name, end)) = far {
            sheet = Some(name);
            j = end;
        } else if c == '\'' {
            let mut name = String::new();
            j += 1;
            while j < chars.len() {
                if chars[j] == '\'' {
                    if chars.get(j + 1) == Some(&'\'') {
                        name.push('\'');
                        j += 2;
                        continue;
                    }
                    break;
                }
                name.push(chars[j]);
                j += 1;
            }
            if chars.get(j) == Some(&'\'') && chars.get(j + 1) == Some(&'!') {
                sheet = Some(name);
                j += 2;
            } else {
                text.push(c);
                i += 1;
                continue;
            }
        } else if is_word_start(c) {
            let mut k = i;
            let word = read_word(&mut k);
            if chars.get(k) == Some(&'!') {
                sheet = Some(word);
                j = k + 1;
            }
        } else {
            text.push(c);
            i += 1;
            continue;
        }
        // At j: the reference word (after a sheet) or the word itself.
        if j < chars.len() && is_word_start(chars[j]) {
            let mut k = j;
            let word = read_word(&mut k);
            let next = chars[k..].iter().find(|c| !c.is_whitespace());
            // `A1 (B1,C1)`: what they share.
            let next = next.filter(|n| **n != '(' || chars[k] == '(' || !is_cell(&word));
            let prev = text.chars().last();
            let is_cell = parse_ref(&word).is_some() && next != Some(&'(');
            let is_col = parse_col(&word).is_some() && (chars.get(k) == Some(&':') || (prev == Some(':') && matches!(out.last(), Some(Piece::Ref { .. }))));
            if (is_cell || is_col) && (sheet.is_some() || next != Some(&'(')) {
                flush(&mut text, &mut out);
                out.push(Piece::Ref { sheet, word });
                i = k;
                continue;
            }
            if let Some(s) = sheet {
                flush(&mut text, &mut out);
                out.push(Piece::Name { sheet: s, word });
                i = k;
                continue;
            }
            text.push_str(&word);
            i = k;
            continue;
        }
        if let Some(s) = sheet {
            text.push_str(&format!("{}!", quote_sheet(&s)));
        }
        i = j;
    }
    flush(&mut text, &mut out);
    out
}

/// A reference that stays the same wherever it is written: `B2` as `$B$2`, `B` as `$B`.
pub fn fixed(word: &str) -> String {
    match parse_ref(word) {
        Some(p) => format!("${}${}", col_name(p.col), p.row),
        None => format!("${}", word.trim_start_matches('$')),
    }
}

/// Pieces back into formula text.
pub fn join_pieces(pieces: &[Piece]) -> String {
    let mut out = String::new();
    for p in pieces {
        match p {
            Piece::Text(t) => out.push_str(t),
            Piece::Ref { sheet, word } => {
                if let Some(s) = sheet {
                    out.push_str(&quote_sheet(s));
                    out.push('!');
                }
                out.push_str(word);
            }
            Piece::Name { sheet, word } => out.push_str(&format!("{}!{word}", quote_sheet(sheet))),
        }
    }
    out
}

/// One reference word moved by (d_row, d_col): relative parts follow, `$`
/// parts stay; pushed off the sheet it is `#REF!`.
fn shift_word(word: &str, d_row: i64, d_col: i64) -> String {
    let fixed_col = word.starts_with('$');
    let rest = word.trim_start_matches('$');
    let letters: String = rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
    let tail = &rest[letters.len()..];
    let fixed_row = tail.starts_with('$');
    let digits = tail.trim_start_matches('$');
    let Some(col) = parse_col(&letters) else { return word.to_string() };
    let new_col = if fixed_col { col as i64 } else { col as i64 + d_col };
    if new_col < 0 || new_col >= MAX_COLS as i64 {
        return "#REF!".into();
    }
    let col_txt = format!("{}{}", if fixed_col { "$" } else { "" }, col_name(new_col as u32));
    if digits.is_empty() {
        return col_txt;
    }
    let Ok(row) = digits.parse::<i64>() else { return word.to_string() };
    let new_row = if fixed_row { row } else { row + d_row };
    if new_row < 1 || new_row > MAX_ROWS as i64 {
        return "#REF!".into();
    }
    format!("{col_txt}{}{new_row}", if fixed_row { "$" } else { "" })
}

/// A formula moved by (d_row, d_col), as when it is pasted elsewhere or its
/// row is sorted: relative refs follow, `$`-fixed parts stay.
pub fn shift_formula(formula: &str, d_row: i64, d_col: i64) -> String {
    if !formula.trim_start().starts_with('=') || (d_row == 0 && d_col == 0) {
        return formula.to_string();
    }
    let pieces: Vec<Piece> = formula_pieces(formula)
        .into_iter()
        .map(|p| match p {
            Piece::Ref { sheet, word } => {
                let w = shift_word(&word, d_row, d_col);
                if w == "#REF!" { Piece::Text(w) } else { Piece::Ref { sheet, word: w } }
            }
            other => other,
        })
        .collect();
    join_pieces(&pieces)
}

/// A formula after a sheet was renamed (`new = Some`) or deleted (`None`:
/// its refs become `#REF!`).
pub fn rename_sheet_in_formula(formula: &str, old: &str, new: Option<&str>) -> String {
    if !formula.trim_start().starts_with('=') {
        return formula.to_string();
    }
    let mut changed = false;
    let mut own = formula_pieces(formula);
    if new.is_none() {
        // The other corner of an area goes with the first.
        let gone = |p: Option<&Piece>| matches!(p, Some(Piece::Ref { sheet: Some(s), .. }) if s.eq_ignore_ascii_case(old));
        let mut i = 0;
        while i + 2 < own.len() {
            if gone(own.get(i)) && matches!(&own[i + 1], Piece::Text(t) if t == ":") && matches!(own[i + 2], Piece::Ref { sheet: None, .. }) {
                own.drain(i + 1..i + 3);
            }
            i += 1;
        }
    }
    let pieces: Vec<Piece> = own
        .into_iter()
        .map(|p| match p {
            Piece::Ref { sheet: Some(s), word } if s.eq_ignore_ascii_case(old) => {
                changed = true;
                match new {
                    Some(n) => Piece::Ref { sheet: Some(n.to_string()), word },
                    None => Piece::Text("#REF!".into()),
                }
            }
            Piece::Name { sheet, word } if sheet.eq_ignore_ascii_case(old) => {
                changed = true;
                match new {
                    Some(n) => Piece::Name { sheet: n.to_string(), word },
                    None => Piece::Text("#REF!".into()),
                }
            }
            other => other,
        })
        .collect();
    if changed { join_pieces(&pieces) } else { formula.to_string() }
}

/* ── evaluation ─────────────────────────────────────────────── */

/// Compute every non-empty cell of a one-sheet workbook.
pub fn evaluate_sheet(cells: &BTreeMap<String, String>) -> BTreeMap<String, Value> {
    evaluate_workbook(&[("Sheet1", cells)]).pop().unwrap_or_default()
}

/// Compute every non-empty cell of every sheet: one map per sheet, in order.
pub fn evaluate_workbook(sheets: &[(&str, &BTreeMap<String, String>)]) -> Vec<BTreeMap<String, Value>> {
    let input: Vec<Input> = sheets.iter().map(|(name, cells)| Input::new(name, cells)).collect();
    evaluate(&input, &[], &[], None).values
}

/// Two texts, ignoring case.
fn compare_text(x: &str, y: &str) -> std::cmp::Ordering {
    if x.is_ascii() && y.is_ascii() {
        x.bytes().map(|b| b.to_ascii_lowercase()).cmp(y.bytes().map(|b| b.to_ascii_lowercase()))
    } else {
        x.to_lowercase().cmp(&y.to_lowercase())
    }
}

/// Spreadsheet order: numbers (and empty as 0) before text before booleans
/// before errors; text ignoring case.
pub fn compare(a: &Value, b: &Value) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let rank = |v: &Value| match v {
        Value::Number(_) | Value::Empty => 0,
        Value::Text(_) => 1,
        Value::Bool(_) => 2,
        Value::Error(_) => 3,
    };
    match (a, b) {
        (Value::Empty, Value::Text(s)) | (Value::Text(s), Value::Empty) if s.is_empty() => Ordering::Equal,
        (Value::Empty, Value::Bool(b)) => false.cmp(b),
        (Value::Bool(a), Value::Empty) => a.cmp(&false),
        _ if rank(a) != rank(b) => rank(a).cmp(&rank(b)),
        (Value::Text(x), Value::Text(y)) => compare_text(x, y),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        _ => {
            let of = |v: &Value| if let Value::Number(n) = v { *n } else { 0.0 };
            let (x, y) = (of(a), of(b));
            // Close ones are told apart by what is shown of them.
            if x == y || (x - y).abs() > 1e-12 * x.abs().max(y.abs()) {
                x.partial_cmp(&y).unwrap_or(Ordering::Equal)
            } else {
                clean(x).partial_cmp(&clean(y)).unwrap_or(Ordering::Equal)
            }
        }
    }
}

/// A SUMIF / COUNTIF criterion: `">5"`, `"<>x"`, `"=3"`, `"apple"`, `"ap*"`, or 5.
pub struct Criterion {
    op: &'static str,
    value: Value,
}

impl Criterion {
    pub fn new(v: &Value) -> Self {
        let Value::Text(s) = v else {
            return Criterion { op: "=", value: v.clone() };
        };
        let s = s.trim();
        for op in ["<=", ">=", "<>", "<", ">", "="] {
            if let Some(rest) = s.strip_prefix(op) {
                return Criterion { op, value: parse_value(rest) };
            }
        }
        Criterion { op: "=", value: parse_value(s) }
    }

    /// What it looks for, when only one value will do: an index can find it.
    pub(crate) fn exact(&self) -> Option<crate::eval::Look> {
        if self.op != "=" || matches!(&self.value, Value::Text(p) if p.contains(['*', '?', '~'])) {
            return None;
        }
        crate::eval::Look::of(&self.value)
    }

    pub fn matches(&self, v: &Value) -> bool {
        use std::cmp::Ordering::*;
        if let (Value::Text(p), Value::Text(t)) = (&self.value, v) {
            if (self.op == "=" || self.op == "<>") && p.contains(['*', '?', '~']) {
                let m = crate::functions::wildcard_match(&p.to_lowercase(), &t.to_lowercase());
                return if self.op == "=" { m } else { !m };
            }
        }
        // Text against a number never matches `<`/`>`; `=` compares as text
        // ignoring case.
        let comparable = matches!(
            (v, &self.value),
            (Value::Number(_), Value::Number(_)) | (Value::Text(_), Value::Text(_)) | (Value::Bool(_), Value::Bool(_))
        ) || matches!((v, &self.value), (Value::Empty, Value::Empty));
        if let Value::Error(k) = &self.value {
            // An error is only like itself.
            let same = matches!(v, Value::Error(e) if e == k);
            return match self.op {
                "=" => same,
                "<>" => !same,
                _ => false,
            };
        }
        let ord = compare(v, &self.value);
        match self.op {
            "=" => comparable && ord == Equal,
            "<>" => !comparable || ord != Equal,
            "<" => comparable && ord == Less,
            ">" => comparable && ord == Greater,
            "<=" => comparable && ord != Greater,
            _ => comparable && ord != Less,
        }
    }
}

/* ── JSON for the window and the AI ─────────────────────────── */

/// A computed value as the window reads it: `{"t":"n","v":2.5}`,
/// `{"t":"s","v":"Pane"}`, `{"t":"b","v":true}`, `{"t":"e","v":"#DIV/0!"}`.
pub fn value_json(v: &Value) -> serde_json::Value {
    use serde_json::json;
    match v {
        Value::Empty => json!({ "t": "z" }),
        Value::Number(n) => json!({ "t": "n", "v": n }),
        Value::Text(s) => json!({ "t": "s", "v": s }),
        Value::Bool(b) => json!({ "t": "b", "v": b }),
        Value::Error(k) => json!({ "t": "e", "v": k.code() }),
    }
}

/// Every computed cell of a sheet, keyed by ref.
pub fn values_json(values: &BTreeMap<String, Value>) -> serde_json::Map<String, serde_json::Value> {
    values.iter().map(|(k, v)| (k.clone(), value_json(v))).collect()
}

/// Every computed cell of a one-sheet workbook, keyed by ref.
pub fn sheet_values_json(cells: &BTreeMap<String, String>) -> serde_json::Map<String, serde_json::Value> {
    values_json(&evaluate_sheet(cells))
}

/// What a formula cell computes to, as plain JSON for the AI: a number, a
/// string, a boolean, or the error code.
pub fn formula_results_json(
    cells: &BTreeMap<String, String>,
    values: &BTreeMap<String, Value>,
) -> serde_json::Map<String, serde_json::Value> {
    cells
        .iter()
        .filter(|(_, raw)| raw.trim_start().starts_with('='))
        .filter_map(|(k, _)| {
            let v = values.get(&k.to_uppercase())?;
            let j = match v {
                Value::Number(n) => serde_json::json!(n),
                Value::Bool(b) => serde_json::json!(b),
                other => serde_json::json!(other.to_text()),
            };
            Some((k.clone(), j))
        })
        .collect()
}

/* ── tests ──────────────────────────────────────────────────── */

#[cfg(test)]
mod tests {
    use super::*;
    use crate::numfmt;

    fn sheet(pairs: &[(&str, &str)]) -> BTreeMap<String, Value> {
        let cells: BTreeMap<String, String> = pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        evaluate_sheet(&cells)
    }

    fn n(v: &Value) -> f64 {
        match v {
            Value::Number(n) => *n,
            other => panic!("not a number: {other:?}"),
        }
    }

    fn t(v: &Value) -> &str {
        match v {
            Value::Text(s) => s,
            other => panic!("not text: {other:?}"),
        }
    }

    #[test]
    fn what_ranges_share_and_several_as_one() {
        let v = |f: &str| {
            let mut cells: Vec<(&str, &str)> = vec![("A1", "1"), ("B1", "2"), ("C1", "3"), ("A2", "4"), ("B2", "5"), ("C2", "6"), ("A3", "7"), ("B3", "8"), ("C3", "9")];
            cells.push(("E9", f));
            sheet(&cells)["E9"].clone()
        };
        for (f, want) in [("=SUM(A1:B2 B1:C3)", 7.0), ("=A1:C1 B1:B3", 2.0), ("=B:B 3:3", 8.0), ("=3:3 $B:$B", 8.0), ("=SUM((A1:A3,C1))", 15.0), ("=SUM((A1,B2) , 1)", 7.0), ("=SUM(A1:C2 (A1,C2:C3))", 7.0), ("=SUM(A1:C3 INDEX(A1:C3,2,0))", 15.0), ("=SUM(A1:B2:C3)", 45.0), ("=SUM((A1:A2):B1)", 12.0), ("=AREAS((A1,B1:B2,C3))", 3.0), ("=LOG10 (100)", 2.0), ("=SUM (A1:B1) + 1", 4.0), ("= A1 + B1 ", 3.0), ("=SUBTOTAL(9,(A1,B1))", 3.0), ("=IF ( A1 = 1 , (B1) , 2 )", 2.0)] {
            assert_eq!(v(f), Value::Number(want), "{f}");
        }
        assert_eq!(v("=A1:A2 C1:C2"), Value::Error(ErrorKind::Null));
        assert_eq!(v("=A1 (B1)"), Value::Error(ErrorKind::Null));
        for f in ["=1 A1", "=(1,2)", "=A1 \"x\"", "=SUM(A1) B1"] {
            assert_eq!(v(f), Value::Error(ErrorKind::Parse), "{f}");
        }
        assert_eq!(shift_formula("=SUM(A1 (B1,C1) D1)", 1, 0), "=SUM(A2 (B2,C2) D2)");
    }

    #[test]
    fn values_read_as_typed() {
        assert_eq!(parse_value("2.50"), Value::Number(2.5));
        assert_eq!(parse_value("2,50"), Value::Number(2.5));
        assert_eq!(parse_value("1,250"), Value::Number(1250.0));
        assert_eq!(parse_value("1,234,567.5"), Value::Number(1_234_567.5));
        assert_eq!(parse_value("1.234.567,5"), Value::Number(1_234_567.5));
        assert_eq!(parse_value("10%"), Value::Number(0.1));
        assert_eq!(parse_value("12.5%"), Value::Number(0.125));
        assert_eq!(parse_value("€ 5"), Value::Number(5.0));
        assert_eq!(parse_value("5,00 €"), Value::Number(5.0));
        assert_eq!(parse_value("-€3.20"), Value::Number(-3.2));
        assert_eq!(parse_value("$1,000"), Value::Number(1000.0));
        assert_eq!(parse_value("1e3"), Value::Number(1000.0));
        assert_eq!(parse_value("VERO"), Value::Bool(true));
        assert_eq!(parse_value("Pane"), Value::Text("Pane".into()));
        assert_eq!(parse_value("15/03/2026"), Value::Text("15/03/2026".into()));
        assert_eq!(parse_value("1.2.3"), Value::Text("1.2.3".into()));
        assert_eq!(parse_value("02115"), Value::Number(2115.0));
        assert_eq!(parse_value("'02115"), Value::Text("02115".into()));
    }

    #[test]
    fn the_shopping_list_adds_up() {
        let v = sheet(&[("B2", "2.50"), ("B3", "1.20"), ("B4", "3.10"), ("B5", "=SUM(B2:B4)"), ("C2", "=0.1+0.2"), ("C3", "=B3*3")]);
        assert_eq!(n(&v["B5"]), 6.8);
        assert_eq!(n(&v["C2"]), 0.3);
        assert_eq!(n(&v["C3"]), 3.6);
    }

    #[test]
    fn errors_say_what_went_wrong() {
        let v = sheet(&[
            ("A1", "Pane"), ("B1", "=A1+1"), ("B2", "=1/0"), ("B3", "=NOPE(1)"), ("B4", "=(1+"),
            ("B5", "=B5+1"), ("C1", "=C2"), ("C2", "=C1"), ("B6", "=SQRT(-1)"), ("B7", "=B2+1"),
            ("B8", "=foo"),
        ]);
        assert_eq!(v["B1"], Value::Error(ErrorKind::Value));
        assert_eq!(v["B2"], Value::Error(ErrorKind::Div0));
        assert_eq!(v["B3"], Value::Error(ErrorKind::Name));
        assert_eq!(v["B4"], Value::Error(ErrorKind::Parse));
        assert_eq!(v["B5"], Value::Error(ErrorKind::Circ));
        assert_eq!(v["C1"], Value::Error(ErrorKind::Circ));
        assert_eq!(v["C2"], Value::Error(ErrorKind::Circ));
        assert_eq!(v["B6"], Value::Error(ErrorKind::Num));
        assert_eq!(v["B7"], Value::Error(ErrorKind::Div0));
        assert_eq!(v["B8"], Value::Error(ErrorKind::Name));
    }

    #[test]
    fn percent_and_currency_cells_compute() {
        let v = sheet(&[("B11", "10%"), ("B12", "=B11*200"), ("B13", "€ 5"), ("B14", "=B13+1"), ("B15", "=200*15%")]);
        assert_eq!(n(&v["B12"]), 20.0);
        assert_eq!(n(&v["B14"]), 6.0);
        assert_eq!(n(&v["B15"]), 30.0);
    }

    #[test]
    fn functions_and_separators() {
        let v = sheet(&[
            ("A1", "1.25"), ("A2", "3"), ("A3", "x"), ("A4", "5"),
            ("B1", "=ROUND(A1;1)"), ("B2", "=ROUND(A1,1)"), ("B3", "=IF(A2>2;\"big\";\"small\")"),
            ("B4", "=SOMMA(A1:A4)"), ("B5", "=SE(A2>5;1;0)"), ("B6", "=ARROTONDA(2.345;2)"),
            ("B7", "=AVERAGE(A1:A4)"), ("B8", "=COUNT(A1:A4)"), ("B9", "=COUNTA(A1:A4)"),
            ("C1", "=SUMIF(A1:A4;\">2\")"), ("C2", "=COUNTIF(A1:A4;\"x\")"), ("C3", "=IFERROR(1/0;\"-\")"),
            ("C4", "=\"Tot: \"&A2"), ("C5", "=AND(A2>1;A4>4)"), ("C6", "=MOD(-7;3)"), ("C7", "=-2^2"),
            ("C8", "=ROUNDUP(1.21;1)"), ("C9", "=ROUNDDOWN(-1.29;1)"), ("D1", "=MEDIAN(A1:A4)"),
            ("D2", "=IF(A2>2;1;1/0)"), ("D3", "=LEFT(\"Calc\";2)&UPPER(\"x\")"), ("D4", "=A1:A2"),
            ("D5", "=$A$2*2"), ("D6", "=MAX(A1:A4)-MIN(A1:A4)"), ("D7", "=ROUND(2.5)"), ("D8", "=ROUND(-2.5)"),
        ]);
        assert_eq!(n(&v["B1"]), 1.3);
        assert_eq!(n(&v["B2"]), 1.3);
        assert_eq!(v["B3"], Value::Text("big".into()));
        assert_eq!(n(&v["B4"]), 9.25);
        assert_eq!(n(&v["B5"]), 0.0);
        assert_eq!(n(&v["B6"]), 2.35);
        assert!((n(&v["B7"]) - 9.25 / 3.0).abs() < 1e-12);
        assert_eq!(n(&v["B8"]), 3.0);
        assert_eq!(n(&v["B9"]), 4.0);
        assert_eq!(n(&v["C1"]), 8.0);
        assert_eq!(n(&v["C2"]), 1.0);
        assert_eq!(v["C3"], Value::Text("-".into()));
        assert_eq!(v["C4"], Value::Text("Tot: 3".into()));
        assert_eq!(v["C5"], Value::Bool(true));
        assert_eq!(n(&v["C6"]), 2.0);
        assert_eq!(n(&v["C7"]), 4.0);
        assert_eq!(n(&v["C8"]), 1.3);
        assert_eq!(n(&v["C9"]), -1.2);
        assert_eq!(n(&v["D1"]), 3.0);
        assert_eq!(n(&v["D2"]), 1.0);
        assert_eq!(v["D3"], Value::Text("CaX".into()));
        assert_eq!(v["D4"], Value::Error(ErrorKind::Value));
        assert_eq!(n(&v["D5"]), 6.0);
        assert_eq!(n(&v["D6"]), 3.75);
        assert_eq!(n(&v["D7"]), 3.0);
        assert_eq!(n(&v["D8"]), -3.0);
    }

    #[test]
    fn a_long_running_total_does_not_recurse() {
        let mut cells = BTreeMap::new();
        cells.insert("A1".to_string(), "1".to_string());
        for r in 2..=10_000 {
            cells.insert(format!("A{r}"), format!("=A{}+1", r - 1));
        }
        let v = evaluate_sheet(&cells);
        assert_eq!(n(&v["A10000"]), 10_000.0);
    }

    #[test]
    fn empty_references_and_text_in_ranges() {
        let v = sheet(&[("A1", "=Z99"), ("A2", "=SUM(B1:B3)"), ("B1", "hello"), ("B2", "4"), ("A3", "=AVERAGE(C1:C3)")]);
        assert_eq!(n(&v["A1"]), 0.0);
        assert_eq!(n(&v["A2"]), 4.0);
        assert_eq!(v["A3"], Value::Error(ErrorKind::Div0));
    }

    #[test]
    fn deep_nesting_is_an_error_not_a_crash() {
        let deep = format!("={}1{}", "(".repeat(10_000), ")".repeat(10_000));
        let v = sheet(&[("A1", deep.as_str())]);
        assert_eq!(v["A1"], Value::Error(ErrorKind::Parse));
        let signs = format!("={}1", "-".repeat(10_000));
        let v = sheet(&[("A1", signs.as_str())]);
        assert_eq!(v["A1"], Value::Error(ErrorKind::Parse));
    }

    #[test]
    fn canonical_formula_for_export() {
        assert_eq!(canonical_formula("=SOMMA(A1:A3;2)"), "=SUM(A1:A3,2)");
        assert_eq!(canonical_formula("=SE(A1>1;\"a;b\";0)"), "=IF(A1>1,\"a;b\",0)");
        assert_eq!(canonical_formula("=SUM(B2#;'It''s (1)'!$C$3#)+Data!A1#&\"a1#\"+Sales[a1#]+#REF!"), "=SUM(ANCHORARRAY(B2),ANCHORARRAY('It''s (1)'!$C$3))+ANCHORARRAY(Data!A1)&\"a1#\"+Sales[a1#]+#REF!");
        assert_eq!(with_ones("SUM(ANCHORARRAY(B2),ANCHORARRAY('It''s (1)'!$C$3))+SINGLE(ANCHORARRAY(A1))+ANCHORARRAY(OFFSET(A1,1,0))"), "SUM(B2#,'It''s (1)'!$C$3#)+@A1#+ANCHORARRAY(OFFSET(A1,1,0))");
        assert_eq!(canonical_formula("=SUM({1,2;3,4};A1)&\"{;\""), "=SUM({1,2;3,4},A1)&\"{;\"");
        assert_eq!(canonical_formula("=E1+E(A1;B1)"), "=E1+AND(A1,B1)");
        assert_eq!(canonical_formula("=CERCA.VERT(A1;'Dati; 2'!A1:B9;2;FALSO)"), "=VLOOKUP(A1,'Dati; 2'!A1:B9,2,FALSO)");
    }

    #[test]
    fn numbers_print_plainly() {
        assert_eq!(format_number(0.1 + 0.2), "0.3");
        assert_eq!(format_number(1_000_000.0), "1000000");
        assert_eq!(format_number(-2.5), "-2.5");
    }

    fn book(sheets: &[(&str, &[(&str, &str)])]) -> Vec<BTreeMap<String, Value>> {
        let maps: Vec<(String, BTreeMap<String, String>)> = sheets
            .iter()
            .map(|(name, pairs)| (name.to_string(), pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()))
            .collect();
        let refs: Vec<(&str, &BTreeMap<String, String>)> = maps.iter().map(|(n, m)| (n.as_str(), m)).collect();
        evaluate_workbook(&refs)
    }

    #[test]
    fn references_reach_other_sheets() {
        let v = book(&[
            ("Summary", &[("A1", "=Data!A1*2"), ("A2", "=SUM('My data'!A1:A3)"), ("A3", "=Nope!A1"), ("A4", "=data!B1"), ("A5", "=SUM(Data!A:A)")]),
            ("Data", &[("A1", "21"), ("A2", "4"), ("B1", "=Summary!A1+1")]),
            ("My data", &[("A1", "1"), ("A2", "2"), ("A3", "3")]),
        ]);
        assert_eq!(n(&v[0]["A1"]), 42.0);
        assert_eq!(n(&v[0]["A2"]), 6.0);
        assert_eq!(v[0]["A3"], Value::Error(ErrorKind::Ref));
        assert_eq!(n(&v[0]["A4"]), 43.0);
        assert_eq!(n(&v[0]["A5"]), 25.0);
        assert_eq!(n(&v[1]["B1"]), 43.0);
        // A loop across sheets is still a loop.
        let v = book(&[("A", &[("A1", "=B!A1")]), ("B", &[("A1", "=A!A1")])]);
        assert_eq!(v[0]["A1"], Value::Error(ErrorKind::Circ));
    }

    #[test]
    fn lookups_find_what_they_look_for() {
        let v = sheet(&[
            ("A1", "Apple"), ("B1", "1.2"), ("C1", "red"),
            ("A2", "Banana"), ("B2", "0.5"), ("C2", "yellow"),
            ("A3", "Cherry"), ("B3", "3"), ("C3", "dark red"),
            ("E1", "=VLOOKUP(\"banana\",A1:C3,3,FALSE)"),
            ("E2", "=CERCA.VERT(\"Kiwi\";A1:C3;2;FALSO)"),
            ("E3", "=VLOOKUP(\"B*\",A1:C3,2,0)"),
            ("E4", "=VLOOKUP(\"Apple\",A1:C3,4,FALSE)"),
            ("E5", "=MATCH(\"Cherry\",A1:A3,0)"),
            ("E6", "=CONFRONTA(\"Cherry\";A1:A3;0)"),
            ("E7", "=INDEX(A1:C3,2,3)"),
            ("E8", "=INDICE(A1:C3;MATCH(\"Cherry\";A1:A3;0);2)"),
            ("E9", "=INDEX(B1:B3,3)"),
            ("F1", "=XLOOKUP(\"Cherry\",A1:A3,C1:C3)"),
            ("F2", "=XLOOKUP(\"Kiwi\",A1:A3,C1:C3,\"none\")"),
            ("F3", "=CERCA.X(\"Kiwi\";A1:A3;C1:C3)"),
            ("F4", "=HLOOKUP(\"Banana\",A1:C3,2,FALSE)"),
            ("G1", "10"), ("G2", "20"), ("G3", "30"),
            ("F5", "=VLOOKUP(25,G1:G3,1)"),
            ("F6", "=MATCH(25,G1:G3)"),
            ("F7", "=XLOOKUP(25,G1:G3,A1:A3,,-1)"),
            ("F8", "=XLOOKUP(25,G1:G3,A1:A3,,1)"),
            ("F9", "=INDEX(A1:C3,4,1)"),
            ("H1", "Name"), ("I1", "Apple"), ("J1", "Banana"),
            ("H2", "Cost"), ("I2", "4"), ("J2", "5"),
            ("F10", "=CERCA.ORIZZ(\"Banana\";H1:J2;2;FALSO)"),
            ("F11", "=XLOOKUP(\"Banana\",H1:J1,H2:J2)"),
        ]);
        assert_eq!(t(&v["E1"]), "yellow");
        assert_eq!(v["E2"], Value::Error(ErrorKind::NA));
        assert_eq!(n(&v["E3"]), 0.5);
        assert_eq!(v["E4"], Value::Error(ErrorKind::Ref));
        assert_eq!(n(&v["E5"]), 3.0);
        assert_eq!(n(&v["E6"]), 3.0);
        assert_eq!(t(&v["E7"]), "yellow");
        assert_eq!(n(&v["E8"]), 3.0);
        assert_eq!(n(&v["E9"]), 3.0);
        assert_eq!(t(&v["F1"]), "dark red");
        assert_eq!(t(&v["F2"]), "none");
        assert_eq!(v["F3"], Value::Error(ErrorKind::NA));
        assert_eq!(v["F4"], Value::Error(ErrorKind::NA)); // Banana is not in the first row
        assert_eq!(n(&v["F5"]), 20.0);
        assert_eq!(n(&v["F6"]), 2.0);
        assert_eq!(t(&v["F7"]), "Banana");
        assert_eq!(t(&v["F8"]), "Cherry");
        assert_eq!(v["F9"], Value::Error(ErrorKind::Ref));
        assert_eq!(n(&v["F10"]), 5.0);
        assert_eq!(n(&v["F11"]), 5.0);
    }

    #[test]
    fn conditional_aggregates_with_many_criteria() {
        let v = sheet(&[
            ("A1", "north"), ("B1", "10"), ("C1", "x"),
            ("A2", "south"), ("B2", "20"), ("C2", "y"),
            ("A3", "north"), ("B3", "30"), ("C3", "y"),
            ("A4", "north"), ("B4", "40"), ("C4", "x"),
            ("D1", "=SUMIFS(B1:B4,A1:A4,\"north\",C1:C4,\"x\")"),
            ("D2", "=COUNTIFS(A1:A4,\"north\",B1:B4,\">15\")"),
            ("D3", "=AVERAGEIFS(B1:B4,A1:A4,\"north\")"),
            ("D4", "=MINIFS(B1:B4,A1:A4,\"north\")"),
            ("D5", "=MAXIFS(B1:B4,C1:C4,\"y\")"),
            ("D6", "=SOMMA.PIÙ.SE(B1:B4;A1:A4;\"no*\")"),
            ("D7", "=CONTA.PIÙ.SE(A1:A4;\"south\")"),
            ("D8", "=MEDIA.PIÙ.SE(B1:B4;A1:A4;\"east\")"),
            ("D9", "=SUMIFS(B1:B4,A1:A3,\"north\")"),
            ("E1", "=AVERAGEIF(A1:A4,\"north\",B1:B4)"),
            ("E2", "=COUNTA(A1:C4)"),
            ("E3", "=COUNTIF(A1:A4,\"n?rth\")"),
            ("E4", "=MAX.PIÙ.SE(B1:B4;A1:A4;\"east\")"),
        ]);
        assert_eq!(n(&v["D1"]), 50.0);
        assert_eq!(n(&v["D2"]), 2.0);
        assert!((n(&v["D3"]) - 80.0 / 3.0).abs() < 1e-9);
        assert_eq!(n(&v["D4"]), 10.0);
        assert_eq!(n(&v["D5"]), 30.0);
        assert_eq!(n(&v["D6"]), 80.0);
        assert_eq!(n(&v["D7"]), 1.0);
        assert_eq!(v["D8"], Value::Error(ErrorKind::Div0));
        assert_eq!(v["D9"], Value::Error(ErrorKind::Value));
        assert!((n(&v["E1"]) - 80.0 / 3.0).abs() < 1e-9);
        assert_eq!(n(&v["E2"]), 12.0);
        assert_eq!(n(&v["E3"]), 3.0);
        assert_eq!(n(&v["E4"]), 0.0);
    }

    #[test]
    fn dates_and_text() {
        let v = sheet(&[
            ("A1", "=DATE(2023,3,15)"),
            ("A2", "=DATA(2026;13;1)"),
            ("A3", "=YEAR(A1)"), ("A4", "=MONTH(A1)"), ("A5", "=DAY(A1)"),
            ("A6", "=ANNO(\"2024-02-29\")"),
            ("A7", "=TEXT(A1,\"dd/mm/yyyy\")"),
            ("A8", "=TESTO(0.256;\"0.0%\")"),
            ("A9", "=TEXT(1234.5,\"#,##0.00\")"),
            ("B1", "=TODAY()"), ("B2", "=NOW()"), ("B3", "=OGGI()-INT(ADESSO())"),
            ("B4", "=HOUR(0.75)"), ("B5", "=WEEKDAY(A1)"), ("B6", "=GIORNO.SETTIMANA(A1;2)"),
            ("B7", "=DATEVALUE(\"15/03/2023\")"),
            ("C1", "a"), ("C3", "c"),
            ("B8", "=TEXTJOIN(\", \",TRUE,C1:C3)"),
            ("B9", "=TESTO.UNISCI(\"-\";FALSO;C1:C3)"),
            ("C4", "=CONCAT(C1:C3,\"!\")"),
            ("C5", "=MID(\"spreadsheet\",7,5)"),
            ("C6", "=SUBSTITUTE(\"a-b-c\",\"-\",\"+\",2)"),
            ("C7", "=ROWS(A1:B9)*COLUMNS(A1:B9)"),
            ("C8", "=IFNA(VLOOKUP(\"q\",C1:C3,1,FALSE),\"none\")"),
            ("C9", "=COUNTBLANK(C1:C3)"),
        ]);
        assert_eq!(n(&v["A1"]), 45000.0);
        assert_eq!(n(&v["A2"]), numfmt::serial_from_ymd(2027, 1, 1));
        assert_eq!((n(&v["A3"]), n(&v["A4"]), n(&v["A5"])), (2023.0, 3.0, 15.0));
        assert_eq!(n(&v["A6"]), 2024.0);
        assert_eq!(t(&v["A7"]), "15/03/2023");
        assert_eq!(t(&v["A8"]), "25.6%");
        assert_eq!(t(&v["A9"]), "1,234.50");
        assert!(n(&v["B1"]) > 45000.0 && n(&v["B1"]).fract() == 0.0);
        assert!(n(&v["B2"]) >= n(&v["B1"]));
        assert_eq!(n(&v["B3"]), 0.0);
        assert_eq!(n(&v["B4"]), 18.0);
        assert_eq!(n(&v["B5"]), 4.0); // a Wednesday
        assert_eq!(n(&v["B6"]), 3.0);
        assert_eq!(n(&v["B7"]), 45000.0);
        assert_eq!(t(&v["B8"]), "a, c");
        assert_eq!(t(&v["B9"]), "a--c");
        assert_eq!(t(&v["C4"]), "ac!");
        assert_eq!(t(&v["C5"]), "sheet");
        assert_eq!(t(&v["C6"]), "a-b+c");
        assert_eq!(n(&v["C7"]), 18.0);
        assert_eq!(t(&v["C8"]), "none");
        assert_eq!(n(&v["C9"]), 1.0);
    }

    #[test]
    fn formulas_move_and_follow_renamed_sheets() {
        assert_eq!(shift_formula("=SUM(B2:B4)*$C$1", 1, 1), "=SUM(C3:C5)*$C$1");
        assert_eq!(shift_formula("=A$1+$A2", 2, 3), "=D$1+$A4");
        assert_eq!(shift_formula("=A1&\"A1\"", 1, 0), "=A2&\"A1\"");
        assert_eq!(shift_formula("=A1", -1, 0), "=#REF!");
        assert_eq!(shift_formula("=LOG10(A1)", 1, 0), "=LOG10(A2)");
        assert_eq!(shift_formula("=Data!A1+'My sheet'!B2:C3", 1, 0), "=Data!A2+'My sheet'!B3:C4");
        assert_eq!(shift_formula("=SUM(A:B)", 5, 1), "=SUM(B:C)");
        assert_eq!(rename_sheet_in_formula("=Data!A1+data!B1+Other!A1", "Data", Some("My data")), "='My data'!A1+'My data'!B1+Other!A1");
        assert_eq!(rename_sheet_in_formula("='My data'!A1*2", "My data", None), "=#REF!*2");
        assert_eq!(rename_sheet_in_formula("=SUM(A1:A3)", "Data", Some("X")), "=SUM(A1:A3)");
        assert_eq!(quote_sheet("Sheet2"), "Sheet2");
        assert_eq!(quote_sheet("A1"), "'A1'");
        assert_eq!(quote_sheet("It's"), "'It''s'");
    }
}
