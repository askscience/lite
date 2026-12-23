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
//! `call`). Both `,` and `;` separate arguments, and the common Italian names
//! (`SOMMA`, `SE`, `CERCA.VERT`, …) are read as their English ones.
//!
//! Errors are values, as in every spreadsheet: `#DIV/0!`, `#VALUE!`,
//! `#NAME?`, `#REF!`, `#NUM!`, `#N/A`, `#CIRC!`, `#ERROR!` (cannot be read).

use std::collections::{BTreeMap, HashMap};

use crate::numfmt;

/// The largest sheet: rows and columns.
pub const MAX_ROWS: u32 = 10_000;
pub const MAX_COLS: u32 = 200;

/* ── values ─────────────────────────────────────────────────── */

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Div0,
    Value,
    Name,
    Ref,
    Num,
    NA,
    Circ,
    Parse,
}

impl ErrorKind {
    pub fn code(self) -> &'static str {
        match self {
            ErrorKind::Div0 => "#DIV/0!",
            ErrorKind::Value => "#VALUE!",
            ErrorKind::Name => "#NAME?",
            ErrorKind::Ref => "#REF!",
            ErrorKind::Num => "#NUM!",
            ErrorKind::NA => "#N/A",
            ErrorKind::Circ => "#CIRC!",
            ErrorKind::Parse => "#ERROR!",
        }
    }

    pub fn from_code(code: &str) -> Option<ErrorKind> {
        Some(match code.trim() {
            "#DIV/0!" => ErrorKind::Div0,
            "#VALUE!" => ErrorKind::Value,
            "#NAME?" => ErrorKind::Name,
            "#REF!" => ErrorKind::Ref,
            "#NUM!" => ErrorKind::Num,
            "#N/A" => ErrorKind::NA,
            "#CIRC!" => ErrorKind::Circ,
            "#ERROR!" => ErrorKind::Parse,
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
    fn at(sheet: u16, p: Pos) -> Key {
        Key { sheet, row: p.row, col: p.col }
    }
}

/// `A1`, `$B$7`, `ab12` → a position (columns A–ZZ, rows 1–99999).
pub fn parse_ref(text: &str) -> Option<Pos> {
    let s = text.replace('$', "");
    let bytes = s.as_bytes();
    let mut i = 0;
    let mut col: u32 = 0;
    while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
        if i == 2 {
            return None; // columns stop at ZZ
        }
        col = col * 26 + (bytes[i].to_ascii_uppercase() - b'A' + 1) as u32;
        i += 1;
    }
    if i == 0 || i >= bytes.len() {
        return None;
    }
    let digits = &s[i..];
    if digits.len() > 5 || !digits.chars().all(|c| c.is_ascii_digit()) || digits.starts_with('0') {
        return None;
    }
    Some(Pos { row: digits.parse().ok()?, col: col - 1 })
}

/// `A`, `$BC` → a 0-based column (A–ZZ).
pub fn parse_col(text: &str) -> Option<u32> {
    let s = text.replace('$', "");
    if s.is_empty() || s.len() > 2 || !s.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    Some(s.bytes().fold(0u32, |acc, b| acc * 26 + (b.to_ascii_uppercase() - b'A' + 1) as u32) - 1)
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
    Op(&'static str),
}

const MAX_FORMULA_LEN: usize = 8 * 1024;

fn is_word_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == '$'
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '$')
}

fn tokenize(src: &str) -> Result<Vec<Tok>, ErrorKind> {
    if src.len() > MAX_FORMULA_LEN {
        return Err(ErrorKind::Parse);
    }
    let chars: Vec<char> = src.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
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
                _ => return Err(ErrorKind::Parse),
            },
        };
        i += op.len();
        out.push(Tok::Op(op));
    }
    Ok(out)
}

/* ── syntax tree ────────────────────────────────────────────── */

#[derive(Debug, Clone)]
enum Expr {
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
}

const MAX_DEPTH: u32 = 96;

struct Parser<'a> {
    toks: Vec<Tok>,
    pos: usize,
    depth: u32,
    /// The sheet the formula lives on (refs without a sheet read it).
    sheet: u16,
    /// Sheet names, lower-cased, to their index.
    names: &'a HashMap<String, u16>,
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
        let mut left = self.concat()?;
        loop {
            let op = match self.peek() {
                Some(Tok::Op(o)) if matches!(*o, "=" | "<>" | "<" | ">" | "<=" | ">=") => *o,
                _ => break,
            };
            self.bump();
            let right = self.concat()?;
            left = Expr::Bin(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn concat(&mut self) -> Result<Expr, ErrorKind> {
        let mut left = self.additive()?;
        while self.peek_op("&") {
            self.bump();
            let right = self.additive()?;
            left = Expr::Bin("&", Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn additive(&mut self) -> Result<Expr, ErrorKind> {
        let mut left = self.term()?;
        loop {
            let op = if self.peek_op("+") { "+" } else if self.peek_op("-") { "-" } else { break };
            self.bump();
            let right = self.term()?;
            left = Expr::Bin(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn term(&mut self) -> Result<Expr, ErrorKind> {
        let mut left = self.power()?;
        loop {
            let op = if self.peek_op("*") { "*" } else if self.peek_op("/") { "/" } else { break };
            self.bump();
            let right = self.power()?;
            left = Expr::Bin(op, Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    fn power(&mut self) -> Result<Expr, ErrorKind> {
        let mut left = self.unary()?;
        while self.peek_op("^") {
            self.bump();
            let right = self.unary()?;
            left = Expr::Bin("^", Box::new(left), Box::new(right));
        }
        Ok(left)
    }

    /// As in Excel and LibreOffice, a sign binds tighter than `^`: `-2^2` is 4.
    fn unary(&mut self) -> Result<Expr, ErrorKind> {
        if self.peek_op("-") {
            self.bump();
            self.enter()?;
            let inner = self.unary();
            self.depth -= 1;
            return Ok(Expr::Neg(Box::new(inner?)));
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
        let mut e = self.primary()?;
        while self.peek_op("%") {
            self.bump();
            e = Expr::Percent(Box::new(e));
        }
        Ok(e)
    }

    /// A reference after its (optional) sheet: `A1`, `A1:B3`, `A:B`.
    /// `sheet` is None for a sheet name that does not exist.
    fn reference(&mut self, sheet: Option<u16>, first: &str) -> Result<Expr, ErrorKind> {
        let a_cell = parse_ref(first);
        let a_col = parse_col(first);
        if self.peek_op(":") {
            self.bump();
            let second = match self.bump() {
                Some(Tok::Word(w)) => w,
                // `Sheet1!A1:Sheet1!B3`: the second sheet must be the first.
                Some(Tok::Sheet(_)) => match self.bump() {
                    Some(Tok::Word(w)) => w,
                    _ => return Err(ErrorKind::Parse),
                },
                _ => return Err(ErrorKind::Parse),
            };
            let Some(s) = sheet else { return Ok(Expr::Error(ErrorKind::Ref)) };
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
            (Some(_), None) => Ok(Expr::Error(ErrorKind::Ref)),
            (None, _) => Ok(Expr::Error(ErrorKind::Name)),
        }
    }

    fn primary(&mut self) -> Result<Expr, ErrorKind> {
        match self.bump() {
            Some(Tok::Num(n)) => Ok(Expr::Num(n)),
            Some(Tok::Str(s)) => Ok(Expr::Str(s)),
            Some(Tok::Op("(")) => {
                let e = self.expr()?;
                if !self.peek_op(")") {
                    return Err(ErrorKind::Parse);
                }
                self.bump();
                Ok(e)
            }
            Some(Tok::Sheet(name)) => {
                let idx = self.names.get(&name.to_lowercase()).copied();
                match self.bump() {
                    Some(Tok::Word(w)) => self.reference(idx, &w),
                    _ => Err(ErrorKind::Parse),
                }
            }
            Some(Tok::Word(w)) => {
                if self.peek_op("(") {
                    self.bump();
                    let mut args = Vec::new();
                    if self.peek_op(")") {
                        self.bump();
                    } else {
                        loop {
                            // An empty argument (`IF(A1;;0)`) is an empty value.
                            if self.peek_op(",") || self.peek_op(")") {
                                args.push(Expr::Str(String::new()));
                            } else {
                                args.push(self.expr()?);
                            }
                            match self.bump() {
                                Some(Tok::Op(",")) => continue,
                                Some(Tok::Op(")")) => break,
                                _ => return Err(ErrorKind::Parse),
                            }
                        }
                    }
                    return Ok(Expr::Call(canonical_name(&w), args));
                }
                if parse_ref(&w).is_some() || (parse_col(&w).is_some() && self.peek_op(":")) {
                    let s = self.sheet;
                    return self.reference(Some(s), &w);
                }
                match w.to_uppercase().as_str() {
                    "TRUE" | "VERO" => Ok(Expr::Bool(true)),
                    "FALSE" | "FALSO" => Ok(Expr::Bool(false)),
                    _ => Ok(Expr::Error(ErrorKind::Name)),
                }
            }
            _ => Err(ErrorKind::Parse),
        }
    }
}

fn parse_formula(src: &str, sheet: u16, names: &HashMap<String, u16>) -> Result<Expr, ErrorKind> {
    let toks = tokenize(src)?;
    if toks.is_empty() {
        return Err(ErrorKind::Parse);
    }
    let mut p = Parser { toks, pos: 0, depth: 0, sheet, names };
    let e = p.expr()?;
    if p.pos != p.toks.len() {
        return Err(ErrorKind::Parse);
    }
    Ok(e)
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
        other => other,
    };
    english.to_string()
}

/// The functions `call` knows, by English name.
pub const FUNCTIONS: &[&str] = &[
    "SUM", "AVERAGE", "MIN", "MAX", "COUNT", "COUNTA", "COUNTBLANK", "PRODUCT", "MEDIAN",
    "ROUND", "ROUNDUP", "ROUNDDOWN", "INT", "ABS", "SQRT", "POWER", "MOD",
    "IF", "IFERROR", "IFNA", "AND", "OR", "NOT", "SUMIF", "COUNTIF", "AVERAGEIF",
    "SUMIFS", "COUNTIFS", "AVERAGEIFS", "MINIFS", "MAXIFS",
    "VLOOKUP", "HLOOKUP", "XLOOKUP", "INDEX", "MATCH", "ROWS", "COLUMNS",
    "TODAY", "NOW", "DATE", "DATEVALUE", "YEAR", "MONTH", "DAY", "HOUR", "MINUTE", "SECOND", "WEEKDAY",
    "TEXT", "TEXTJOIN", "CONCAT", "CONCATENATE", "LEN", "UPPER", "LOWER", "TRIM", "LEFT", "RIGHT", "MID", "SUBSTITUTE",
];

/// A formula as LibreOffice and Excel read it: English function names, `,`
/// between arguments, refs untouched. Used for the exports.
pub fn canonical_formula(formula: &str) -> String {
    let body = formula.strip_prefix('=').unwrap_or(formula);
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::with_capacity(body.len() + 8);
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
            // "text" and 'sheet names' are copied as they are.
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
                out.push_str(&word);
            }
            continue;
        }
        out.push(if c == ';' { ',' } else { c });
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
        let mut sheet: Option<String> = None;
        let mut j = i;
        if c == '\'' {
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
                // A sheet prefix before something that is not a reference.
                text.push_str(&format!("{}!", quote_sheet(&s)));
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
    let pieces: Vec<Piece> = formula_pieces(formula)
        .into_iter()
        .map(|p| match p {
            Piece::Ref { sheet: Some(s), word } if s.eq_ignore_ascii_case(old) => {
                changed = true;
                match new {
                    Some(n) => Piece::Ref { sheet: Some(n.to_string()), word },
                    None => Piece::Text("#REF!".into()),
                }
            }
            other => other,
        })
        .collect();
    if changed { join_pieces(&pieces) } else { formula.to_string() }
}

/* ── evaluation ─────────────────────────────────────────────── */

/// Every cell a formula reads: single refs, and the corners of ranges.
fn collect_refs(e: &Expr, singles: &mut Vec<Key>, ranges: &mut Vec<(Key, Key)>) {
    match e {
        Expr::Ref(p) => singles.push(*p),
        Expr::Range(a, b) => ranges.push((*a, *b)),
        Expr::Neg(x) | Expr::Percent(x) => collect_refs(x, singles, ranges),
        Expr::Bin(_, a, b) => {
            collect_refs(a, singles, ranges);
            collect_refs(b, singles, ranges);
        }
        Expr::Call(_, args) => args.iter().for_each(|a| collect_refs(a, singles, ranges)),
        _ => {}
    }
}

/// Compute every non-empty cell of a one-sheet workbook.
pub fn evaluate_sheet(cells: &BTreeMap<String, String>) -> BTreeMap<String, Value> {
    evaluate_workbook(&[("Sheet1", cells)]).pop().unwrap_or_default()
}

/// Compute every non-empty cell of every sheet: one map per sheet, in order.
pub fn evaluate_workbook(sheets: &[(&str, &BTreeMap<String, String>)]) -> Vec<BTreeMap<String, Value>> {
    let names: HashMap<String, u16> = sheets
        .iter()
        .enumerate()
        .map(|(i, (n, _))| (n.to_lowercase(), i as u16))
        .collect();
    let mut plain: HashMap<Key, Value> = HashMap::new();
    let mut formulas: Vec<(Key, Result<Expr, ErrorKind>)> = Vec::new();
    for (si, (_, cells)) in sheets.iter().enumerate() {
        let si = si as u16;
        for (name, raw) in cells.iter() {
            let Some(pos) = parse_ref(name) else { continue };
            let key = Key::at(si, pos);
            let text = raw.trim();
            if let Some(src) = text.strip_prefix('=') {
                formulas.push((key, parse_formula(src, si, &names)));
            } else {
                plain.insert(key, parse_value(raw));
            }
        }
    }

    // Who each formula depends on (formula cells only: plain values are known).
    let index: HashMap<Key, usize> = formulas.iter().enumerate().map(|(i, f)| (f.0, i)).collect();
    let mut by_col: HashMap<(u16, u32), Vec<(u32, usize)>> = HashMap::new();
    for (i, f) in formulas.iter().enumerate() {
        by_col.entry((f.0.sheet, f.0.col)).or_default().push((f.0.row, i));
    }
    for v in by_col.values_mut() {
        v.sort_unstable();
    }
    let mut deps: Vec<Vec<usize>> = vec![Vec::new(); formulas.len()];
    for (i, (_, parsed)) in formulas.iter().enumerate() {
        let Ok(expr) = parsed else { continue };
        let (mut singles, mut ranges) = (Vec::new(), Vec::new());
        collect_refs(expr, &mut singles, &mut ranges);
        let mut d: Vec<usize> = singles.iter().filter_map(|p| index.get(p).copied()).collect();
        for (a, b) in ranges {
            let (r1, r2) = (a.row.min(b.row), a.row.max(b.row));
            let (c1, c2) = (a.col.min(b.col), a.col.max(b.col));
            for c in c1..=c2.min(c1 + MAX_COLS) {
                if let Some(rows) = by_col.get(&(a.sheet, c)) {
                    let start = rows.partition_point(|(r, _)| *r < r1);
                    d.extend(rows[start..].iter().take_while(|(r, _)| *r <= r2).map(|(_, j)| *j));
                }
            }
        }
        d.sort_unstable();
        d.dedup();
        deps[i] = d;
    }

    // Kahn's order: a formula runs after every formula it reads.
    let mut readers: Vec<Vec<usize>> = vec![Vec::new(); formulas.len()];
    let mut waiting: Vec<usize> = vec![0; formulas.len()];
    for (i, d) in deps.iter().enumerate() {
        waiting[i] = d.len();
        for &j in d {
            readers[j].push(i);
        }
    }
    let mut ready: Vec<usize> = (0..formulas.len()).filter(|&i| waiting[i] == 0).collect();
    let mut order = Vec::with_capacity(formulas.len());
    while let Some(i) = ready.pop() {
        order.push(i);
        for &r in &readers[i] {
            waiting[r] -= 1;
            if waiting[r] == 0 {
                ready.push(r);
            }
        }
    }

    let mut values: HashMap<Key, Value> = plain;
    // What is left over reads itself, directly or around a loop.
    let ordered: std::collections::HashSet<usize> = order.iter().copied().collect();
    for (i, f) in formulas.iter().enumerate() {
        if !ordered.contains(&i) {
            values.insert(f.0, Value::Error(ErrorKind::Circ));
        }
    }
    let now = now_serial();
    for i in order {
        let (pos, parsed) = &formulas[i];
        let v = match parsed {
            Ok(expr) => {
                let ev = Eval { values: &values, now };
                match ev.eval(expr) {
                    Arg::Scalar(v) => finish_value(v),
                    // `=A1:A3` on its own: a range is not one value.
                    Arg::Range(_) => Value::Error(ErrorKind::Value),
                }
            }
            Err(e) => Value::Error(*e),
        };
        values.insert(*pos, v);
    }

    let mut out: Vec<BTreeMap<String, Value>> = vec![BTreeMap::new(); sheets.len()];
    for (si, (_, cells)) in sheets.iter().enumerate() {
        for name in cells.keys() {
            let Some(p) = parse_ref(name) else { continue };
            let key = Key::at(si as u16, p);
            out[si].insert(ref_name(p), values.get(&key).cloned().unwrap_or(Value::Empty));
        }
    }
    out
}

/// Now as a date serial, in local time.
fn now_serial() -> f64 {
    use chrono::{Datelike, Timelike};
    let t = chrono::Local::now();
    numfmt::serial_from_ymd(t.year() as i64, t.month() as i64, t.day() as i64)
        + (t.num_seconds_from_midnight() as f64) / 86_400.0
}

/// A formula's result as stored: numbers cleaned, a reference to an empty
/// cell is 0.
fn finish_value(v: Value) -> Value {
    match v {
        Value::Number(n) if !n.is_finite() => Value::Error(ErrorKind::Num),
        Value::Number(n) => Value::Number(clean(n)),
        Value::Empty => Value::Number(0.0),
        other => other,
    }
}

/// The values of a range, row by row (empty cells included).
#[derive(Debug, Clone)]
struct Grid {
    rows: usize,
    cols: usize,
    vals: Vec<Value>,
}

impl Grid {
    fn get(&self, r: usize, c: usize) -> Option<&Value> {
        if r < self.rows && c < self.cols { self.vals.get(r * self.cols + c) } else { None }
    }
    fn of(v: Value) -> Grid {
        Grid { rows: 1, cols: 1, vals: vec![v] }
    }
}

enum Arg {
    Scalar(Value),
    Range(Grid),
}

impl Arg {
    fn grid(&self) -> Grid {
        match self {
            Arg::Range(g) => g.clone(),
            Arg::Scalar(v) => Grid::of(v.clone()),
        }
    }
    fn values(&self) -> Vec<Value> {
        match self {
            Arg::Range(g) => g.vals.clone(),
            Arg::Scalar(v) => vec![v.clone()],
        }
    }
}

struct Eval<'a> {
    values: &'a HashMap<Key, Value>,
    now: f64,
}

/// Biggest range a formula may read, in cells (a whole sheet).
const MAX_RANGE_CELLS: u64 = MAX_ROWS as u64 * MAX_COLS as u64;

impl Eval<'_> {
    fn cell(&self, p: Key) -> Value {
        self.values.get(&p).cloned().unwrap_or(Value::Empty)
    }

    fn eval(&self, e: &Expr) -> Arg {
        match e {
            Expr::Range(a, b) => {
                let (r1, r2) = (a.row.min(b.row), a.row.max(b.row));
                let (c1, c2) = (a.col.min(b.col), a.col.max(b.col));
                let count = (r2 - r1 + 1) as u64 * (c2 - c1 + 1) as u64;
                if count > MAX_RANGE_CELLS {
                    return Arg::Scalar(Value::Error(ErrorKind::Ref));
                }
                let mut out = Vec::with_capacity(count as usize);
                for r in r1..=r2 {
                    for c in c1..=c2 {
                        out.push(self.cell(Key { sheet: a.sheet, row: r, col: c }));
                    }
                }
                Arg::Range(Grid { rows: (r2 - r1 + 1) as usize, cols: (c2 - c1 + 1) as usize, vals: out })
            }
            other => Arg::Scalar(self.scalar(other)),
        }
    }

    fn scalar(&self, e: &Expr) -> Value {
        match e {
            Expr::Num(n) => Value::Number(*n),
            Expr::Str(s) => Value::Text(s.clone()),
            Expr::Bool(b) => Value::Bool(*b),
            Expr::Error(k) => Value::Error(*k),
            Expr::Ref(p) => self.cell(*p),
            Expr::Range(..) => Value::Error(ErrorKind::Value),
            Expr::Neg(x) => match num(&self.scalar(x)) {
                Ok(n) => Value::Number(-n),
                Err(k) => Value::Error(k),
            },
            Expr::Percent(x) => match num(&self.scalar(x)) {
                Ok(n) => Value::Number(n / 100.0),
                Err(k) => Value::Error(k),
            },
            Expr::Bin(op, a, b) => self.binary(op, &self.scalar(a), &self.scalar(b)),
            Expr::Call(name, args) => self.call(name, args),
        }
    }

    fn binary(&self, op: &str, a: &Value, b: &Value) -> Value {
        if let Value::Error(k) = a {
            return Value::Error(*k);
        }
        if let Value::Error(k) = b {
            return Value::Error(*k);
        }
        match op {
            "&" => Value::Text(a.to_text() + &b.to_text()),
            "=" | "<>" | "<" | ">" | "<=" | ">=" => {
                let ord = compare(a, b);
                Value::Bool(match op {
                    "=" => ord == std::cmp::Ordering::Equal,
                    "<>" => ord != std::cmp::Ordering::Equal,
                    "<" => ord == std::cmp::Ordering::Less,
                    ">" => ord == std::cmp::Ordering::Greater,
                    "<=" => ord != std::cmp::Ordering::Greater,
                    _ => ord != std::cmp::Ordering::Less,
                })
            }
            _ => {
                let (x, y) = match (num(a), num(b)) {
                    (Ok(x), Ok(y)) => (x, y),
                    (Err(k), _) | (_, Err(k)) => return Value::Error(k),
                };
                let r = match op {
                    "+" => x + y,
                    "-" => x - y,
                    "*" => x * y,
                    "/" => {
                        if y == 0.0 {
                            return Value::Error(ErrorKind::Div0);
                        }
                        x / y
                    }
                    _ => x.powf(y),
                };
                if r.is_finite() { Value::Number(r) } else { Value::Error(ErrorKind::Num) }
            }
        }
    }

    fn args(&self, args: &[Expr]) -> Vec<Arg> {
        args.iter().map(|a| self.eval(a)).collect()
    }

    fn call(&self, name: &str, raw: &[Expr]) -> Value {
        // IF, IFERROR and IFNA only look at the branch they take.
        match name {
            "IF" => {
                if raw.len() < 2 || raw.len() > 3 {
                    return Value::Error(ErrorKind::Value);
                }
                let cond = match truth(&self.scalar(&raw[0])) {
                    Ok(b) => b,
                    Err(k) => return Value::Error(k),
                };
                return if cond {
                    self.scalar(&raw[1])
                } else if raw.len() == 3 {
                    self.scalar(&raw[2])
                } else {
                    Value::Bool(false)
                };
            }
            "IFERROR" | "IFNA" => {
                if raw.len() != 2 {
                    return Value::Error(ErrorKind::Value);
                }
                return match self.scalar(&raw[0]) {
                    Value::Error(k) if name == "IFERROR" || k == ErrorKind::NA => self.scalar(&raw[1]),
                    v => v,
                };
            }
            "TODAY" | "NOW" => {
                if !raw.is_empty() {
                    return Value::Error(ErrorKind::Value);
                }
                return Value::Number(if name == "TODAY" { self.now.floor() } else { self.now });
            }
            _ => {}
        }
        let args = self.args(raw);
        match name {
            "SUM" | "AVERAGE" | "MIN" | "MAX" | "COUNT" | "PRODUCT" | "MEDIAN" => {
                let nums = match numbers(&args) {
                    Ok(n) => n,
                    Err(k) => return Value::Error(k),
                };
                aggregate(name, &nums)
            }
            "COUNTA" => Value::Number(
                args.iter().map(|a| a.values().iter().filter(|v| **v != Value::Empty).count()).sum::<usize>() as f64,
            ),
            "COUNTBLANK" => Value::Number(
                args.iter()
                    .map(|a| a.values().iter().filter(|v| matches!(v, Value::Empty) || matches!(v, Value::Text(s) if s.is_empty())).count())
                    .sum::<usize>() as f64,
            ),
            "ROUND" | "ROUNDUP" | "ROUNDDOWN" => {
                if args.is_empty() || args.len() > 2 {
                    return Value::Error(ErrorKind::Value);
                }
                let (x, digits) = match (scalar_num(&args, 0), opt_num(&args, 1, 0.0)) {
                    (Ok(x), Ok(d)) => (x, d.trunc()),
                    (Err(k), _) | (_, Err(k)) => return Value::Error(k),
                };
                let f = 10f64.powf(digits);
                let scaled = clean(x * f);
                let r = match name {
                    "ROUND" => scaled.abs().round().copysign(scaled),
                    "ROUNDUP" => scaled.abs().ceil().copysign(scaled),
                    _ => scaled.abs().floor().copysign(scaled),
                };
                Value::Number(r / f)
            }
            "INT" => one(&args, |x| Ok(x.floor())),
            "ABS" => one(&args, |x| Ok(x.abs())),
            "SQRT" => one(&args, |x| if x < 0.0 { Err(ErrorKind::Num) } else { Ok(x.sqrt()) }),
            "POWER" => two(&args, |x, y| Ok(x.powf(y))),
            "MOD" => two(&args, |x, y| {
                if y == 0.0 {
                    Err(ErrorKind::Div0)
                } else {
                    // The sign follows the divisor, as in spreadsheets.
                    Ok(x - y * (x / y).floor())
                }
            }),
            "AND" | "OR" => {
                let mut seen = false;
                let mut acc = name == "AND";
                for a in &args {
                    let vals: Vec<Value> = match a {
                        Arg::Scalar(v) => vec![v.clone()],
                        Arg::Range(g) => g.vals.iter().filter(|v| matches!(v, Value::Number(_) | Value::Bool(_) | Value::Error(_))).cloned().collect(),
                    };
                    for v in vals {
                        match truth(&v) {
                            Ok(b) => {
                                seen = true;
                                acc = if name == "AND" { acc && b } else { acc || b };
                            }
                            Err(k) => return Value::Error(k),
                        }
                    }
                }
                if seen { Value::Bool(acc) } else { Value::Error(ErrorKind::Value) }
            }
            "NOT" => match args.as_slice() {
                [Arg::Scalar(v)] => match truth(v) {
                    Ok(b) => Value::Bool(!b),
                    Err(k) => Value::Error(k),
                },
                _ => Value::Error(ErrorKind::Value),
            },
            "SUMIF" | "COUNTIF" | "AVERAGEIF" => self.conditional(name, &args),
            "SUMIFS" | "COUNTIFS" | "AVERAGEIFS" | "MINIFS" | "MAXIFS" => self.conditional_many(name, &args),
            "VLOOKUP" | "HLOOKUP" => lookup_table(name == "VLOOKUP", &args),
            "MATCH" => match_fn(&args),
            "INDEX" => index_fn(&args),
            "XLOOKUP" => xlookup(&args),
            "ROWS" | "COLUMNS" => match args.as_slice() {
                [a] => {
                    let g = a.grid();
                    Value::Number(if name == "ROWS" { g.rows } else { g.cols } as f64)
                }
                _ => Value::Error(ErrorKind::Value),
            },
            "DATE" => {
                if args.len() != 3 {
                    return Value::Error(ErrorKind::Value);
                }
                match (scalar_num(&args, 0), scalar_num(&args, 1), scalar_num(&args, 2)) {
                    (Ok(y), Ok(m), Ok(d)) => {
                        // Two-digit years read as 1900 + y, as in Excel.
                        let y = y.trunc() as i64;
                        let y = if (0..1900).contains(&y) { y + 1900 } else { y };
                        let s = numfmt::serial_from_ymd(y, m.trunc() as i64, d.trunc() as i64);
                        if s < 0.0 { Value::Error(ErrorKind::Num) } else { Value::Number(s) }
                    }
                    (Err(k), _, _) | (_, Err(k), _) | (_, _, Err(k)) => Value::Error(k),
                }
            }
            "DATEVALUE" => match args.as_slice() {
                [Arg::Scalar(Value::Text(s))] => match numfmt::parse_date_text(s) {
                    Some(n) => Value::Number(n.floor()),
                    None => Value::Error(ErrorKind::Value),
                },
                [Arg::Scalar(Value::Error(k))] => Value::Error(*k),
                _ => Value::Error(ErrorKind::Value),
            },
            "YEAR" | "MONTH" | "DAY" | "HOUR" | "MINUTE" | "SECOND" => {
                if args.len() != 1 {
                    return Value::Error(ErrorKind::Value);
                }
                let s = match date_num(&args[0]) {
                    Ok(s) if s >= 0.0 => s,
                    Ok(_) => return Value::Error(ErrorKind::Num),
                    Err(k) => return Value::Error(k),
                };
                let (y, mo, d) = numfmt::ymd_from_serial(s);
                let (h, mi, se) = numfmt::hms_from_serial(s);
                Value::Number(match name {
                    "YEAR" => y as f64,
                    "MONTH" => mo as f64,
                    "DAY" => d as f64,
                    "HOUR" => h as f64,
                    "MINUTE" => mi as f64,
                    _ => se as f64,
                })
            }
            "WEEKDAY" => {
                if args.is_empty() || args.len() > 2 {
                    return Value::Error(ErrorKind::Value);
                }
                let s = match date_num(&args[0]) {
                    Ok(s) => s,
                    Err(k) => return Value::Error(k),
                };
                let kind = match opt_num(&args, 1, 1.0) {
                    Ok(k) => k as i64,
                    Err(k) => return Value::Error(k),
                };
                // 0 = Sunday … 6 = Saturday.
                let dow = (s.floor() as i64 + 6).rem_euclid(7);
                Value::Number(match kind {
                    1 => dow + 1,
                    2 => (dow + 6) % 7 + 1,
                    3 => (dow + 6) % 7,
                    _ => return Value::Error(ErrorKind::Num),
                } as f64)
            }
            "TEXT" => {
                if args.len() != 2 {
                    return Value::Error(ErrorKind::Value);
                }
                let code = match &args[1] {
                    Arg::Scalar(Value::Error(k)) => return Value::Error(*k),
                    Arg::Scalar(v) => v.to_text(),
                    _ => return Value::Error(ErrorKind::Value),
                };
                match &args[0] {
                    Arg::Scalar(Value::Error(k)) => Value::Error(*k),
                    Arg::Scalar(v) => match num(v) {
                        Ok(n) if code.trim() != "@" => Value::Text(numfmt::format_with_code(n, &code)),
                        _ => Value::Text(v.to_text()),
                    },
                    _ => Value::Error(ErrorKind::Value),
                }
            }
            "TEXTJOIN" => {
                if args.len() < 3 {
                    return Value::Error(ErrorKind::Value);
                }
                let delim = match &args[0] {
                    Arg::Scalar(Value::Error(k)) => return Value::Error(*k),
                    a => a.values().iter().map(Value::to_text).collect::<Vec<_>>().join(""),
                };
                let skip = match &args[1] {
                    Arg::Scalar(v) => match truth(v) {
                        Ok(b) => b,
                        Err(k) => return Value::Error(k),
                    },
                    _ => return Value::Error(ErrorKind::Value),
                };
                let mut parts = Vec::new();
                for a in &args[2..] {
                    for v in a.values() {
                        if let Value::Error(k) = v {
                            return Value::Error(k);
                        }
                        let t = v.to_text();
                        if !(skip && t.is_empty()) {
                            parts.push(t);
                        }
                    }
                }
                Value::Text(parts.join(&delim))
            }
            "CONCAT" | "CONCATENATE" => {
                let mut s = String::new();
                for a in &args {
                    for v in a.values() {
                        if let Value::Error(k) = v {
                            return Value::Error(k);
                        }
                        s.push_str(&v.to_text());
                    }
                }
                Value::Text(s)
            }
            "LEN" => text_fn(&args, |s| Value::Number(s.chars().count() as f64)),
            "UPPER" => text_fn(&args, |s| Value::Text(s.to_uppercase())),
            "LOWER" => text_fn(&args, |s| Value::Text(s.to_lowercase())),
            "TRIM" => text_fn(&args, |s| Value::Text(s.split_whitespace().collect::<Vec<_>>().join(" "))),
            "LEFT" | "RIGHT" => {
                let text = match args.first() {
                    Some(Arg::Scalar(Value::Error(k))) => return Value::Error(*k),
                    Some(Arg::Scalar(v)) => v.to_text(),
                    _ => return Value::Error(ErrorKind::Value),
                };
                let n = match opt_num(&args, 1, 1.0) {
                    Ok(n) if n >= 0.0 => n as usize,
                    Ok(_) => return Value::Error(ErrorKind::Value),
                    Err(k) => return Value::Error(k),
                };
                let chars: Vec<char> = text.chars().collect();
                let n = n.min(chars.len());
                let part: String = if name == "LEFT" {
                    chars[..n].iter().collect()
                } else {
                    chars[chars.len() - n..].iter().collect()
                };
                Value::Text(part)
            }
            "MID" => {
                if args.len() != 3 {
                    return Value::Error(ErrorKind::Value);
                }
                let text = match &args[0] {
                    Arg::Scalar(Value::Error(k)) => return Value::Error(*k),
                    Arg::Scalar(v) => v.to_text(),
                    _ => return Value::Error(ErrorKind::Value),
                };
                match (scalar_num(&args, 1), scalar_num(&args, 2)) {
                    (Ok(start), Ok(len)) if start >= 1.0 && len >= 0.0 => {
                        Value::Text(text.chars().skip(start as usize - 1).take(len as usize).collect())
                    }
                    (Err(k), _) | (_, Err(k)) => Value::Error(k),
                    _ => Value::Error(ErrorKind::Value),
                }
            }
            "SUBSTITUTE" => {
                if args.len() < 3 || args.len() > 4 {
                    return Value::Error(ErrorKind::Value);
                }
                let mut texts = Vec::new();
                for a in &args[..3] {
                    match a {
                        Arg::Scalar(Value::Error(k)) => return Value::Error(*k),
                        Arg::Scalar(v) => texts.push(v.to_text()),
                        _ => return Value::Error(ErrorKind::Value),
                    }
                }
                if texts[1].is_empty() {
                    return Value::Text(texts[0].clone());
                }
                if args.len() == 4 {
                    let nth = match scalar_num(&args, 3) {
                        Ok(n) if n >= 1.0 => n as usize,
                        Ok(_) => return Value::Error(ErrorKind::Value),
                        Err(k) => return Value::Error(k),
                    };
                    match texts[0].match_indices(texts[1].as_str()).nth(nth - 1) {
                        Some((at, _)) => {
                            let mut s = texts[0].clone();
                            s.replace_range(at..at + texts[1].len(), &texts[2]);
                            Value::Text(s)
                        }
                        None => Value::Text(texts[0].clone()),
                    }
                } else {
                    Value::Text(texts[0].replace(texts[1].as_str(), &texts[2]))
                }
            }
            _ => Value::Error(ErrorKind::Name),
        }
    }

    fn conditional(&self, name: &str, args: &[Arg]) -> Value {
        if args.len() < 2 || args.len() > 3 || (name == "COUNTIF" && args.len() != 2) {
            return Value::Error(ErrorKind::Value);
        }
        let range = args[0].values();
        let criterion = match &args[1] {
            Arg::Scalar(Value::Error(k)) => return Value::Error(*k),
            Arg::Scalar(v) => Criterion::new(v),
            Arg::Range(_) => return Value::Error(ErrorKind::Value),
        };
        let target = match args.get(2) {
            Some(a) => a.values(),
            None => range.clone(),
        };
        let mut sum = 0.0;
        let mut count = 0usize;
        for (i, v) in range.iter().enumerate() {
            if !criterion.matches(v) {
                continue;
            }
            if name == "COUNTIF" {
                count += 1;
                continue;
            }
            match target.get(i) {
                Some(Value::Number(n)) => {
                    sum += n;
                    count += 1;
                }
                Some(Value::Error(k)) => return Value::Error(*k),
                _ => {}
            }
        }
        match name {
            "COUNTIF" => Value::Number(count as f64),
            "SUMIF" => Value::Number(sum),
            _ if count == 0 => Value::Error(ErrorKind::Div0),
            _ => Value::Number(sum / count as f64),
        }
    }

    /// SUMIFS / AVERAGEIFS / MINIFS / MAXIFS (target range first) and
    /// COUNTIFS: every (range, criterion) pair must match.
    fn conditional_many(&self, name: &str, args: &[Arg]) -> Value {
        let (target, pairs) = if name == "COUNTIFS" { (None, args) } else {
            match args.split_first() {
                Some((t, rest)) => (Some(t.values()), rest),
                None => return Value::Error(ErrorKind::Value),
            }
        };
        if pairs.is_empty() || pairs.len() % 2 != 0 {
            return Value::Error(ErrorKind::Value);
        }
        let mut conds = Vec::new();
        for pair in pairs.chunks(2) {
            let crit = match &pair[1] {
                Arg::Scalar(Value::Error(k)) => return Value::Error(*k),
                Arg::Scalar(v) => Criterion::new(v),
                Arg::Range(_) => return Value::Error(ErrorKind::Value),
            };
            conds.push((pair[0].values(), crit));
        }
        let len = target.as_ref().map(|t| t.len()).unwrap_or(conds[0].0.len());
        if conds.iter().any(|(r, _)| r.len() != len) {
            return Value::Error(ErrorKind::Value);
        }
        let mut hits: Vec<f64> = Vec::new();
        let mut count = 0usize;
        for i in 0..len {
            if !conds.iter().all(|(r, c)| c.matches(&r[i])) {
                continue;
            }
            match &target {
                None => count += 1,
                Some(t) => match &t[i] {
                    Value::Number(n) => hits.push(*n),
                    Value::Error(k) => return Value::Error(*k),
                    _ => {}
                },
            }
        }
        match name {
            "COUNTIFS" => Value::Number(count as f64),
            "SUMIFS" => Value::Number(hits.iter().sum()),
            "AVERAGEIFS" if hits.is_empty() => Value::Error(ErrorKind::Div0),
            "AVERAGEIFS" => Value::Number(hits.iter().sum::<f64>() / hits.len() as f64),
            "MINIFS" => Value::Number(if hits.is_empty() { 0.0 } else { hits.iter().copied().fold(f64::INFINITY, f64::min) }),
            _ => Value::Number(if hits.is_empty() { 0.0 } else { hits.iter().copied().fold(f64::NEG_INFINITY, f64::max) }),
        }
    }
}

/* ── lookups ────────────────────────────────────────────────── */

/// The lookup value of a lookup function (an error stops it).
fn lookup_key(a: &Arg) -> Result<Value, ErrorKind> {
    match a {
        Arg::Scalar(Value::Error(k)) => Err(*k),
        Arg::Scalar(v) => Ok(v.clone()),
        Arg::Range(g) if g.vals.len() == 1 => Ok(g.vals[0].clone()),
        _ => Err(ErrorKind::Value),
    }
}

/// An exact match: same kind and equal, text ignoring case, with `*` / `?`
/// wildcards when `wild`.
fn equal_for_lookup(key: &Value, v: &Value, wild: bool) -> bool {
    match (key, v) {
        (Value::Text(k), Value::Text(s)) => {
            if wild && (k.contains('*') || k.contains('?')) {
                wildcard_match(&k.to_lowercase(), &s.to_lowercase())
            } else {
                k.to_lowercase() == s.to_lowercase()
            }
        }
        (Value::Number(a), Value::Number(b)) => clean(*a) == clean(*b),
        (Value::Bool(a), Value::Bool(b)) => a == b,
        _ => false,
    }
}

fn same_kind(a: &Value, b: &Value) -> bool {
    matches!((a, b), (Value::Number(_), Value::Number(_)) | (Value::Text(_), Value::Text(_)) | (Value::Bool(_), Value::Bool(_)))
}

/// Position of `key` in `vals`: exact (`mode` 0), or in a list sorted
/// ascending the last value ≤ key (`mode` 1), sorted descending the last
/// value ≥ key (`mode` -1).
fn find_position(key: &Value, vals: &[Value], mode: i32) -> Option<usize> {
    if mode == 0 {
        return vals.iter().position(|v| equal_for_lookup(key, v, true));
    }
    let mut best = None;
    for (i, v) in vals.iter().enumerate() {
        if !same_kind(key, v) {
            continue;
        }
        let ord = compare(v, key);
        let ok = if mode > 0 { ord != std::cmp::Ordering::Greater } else { ord != std::cmp::Ordering::Less };
        if ok {
            best = Some(i);
        } else {
            break;
        }
    }
    best
}

fn lookup_table(vertical: bool, args: &[Arg]) -> Value {
    if args.len() < 3 || args.len() > 4 {
        return Value::Error(ErrorKind::Value);
    }
    let key = match lookup_key(&args[0]) {
        Ok(k) => k,
        Err(e) => return Value::Error(e),
    };
    let table = args[1].grid();
    let n = match scalar_num(args, 2) {
        Ok(n) => n.trunc() as i64,
        Err(k) => return Value::Error(k),
    };
    let approx = match args.get(3) {
        None => true,
        Some(Arg::Scalar(Value::Text(s))) if s.is_empty() => true,
        Some(Arg::Scalar(v)) => match truth(v) {
            Ok(b) => b,
            Err(k) => return Value::Error(k),
        },
        Some(_) => return Value::Error(ErrorKind::Value),
    };
    let width = if vertical { table.cols } else { table.rows };
    if n < 1 {
        return Value::Error(ErrorKind::Value);
    }
    if n as usize > width {
        return Value::Error(ErrorKind::Ref);
    }
    let keys: Vec<Value> = if vertical {
        (0..table.rows).map(|r| table.get(r, 0).cloned().unwrap_or(Value::Empty)).collect()
    } else {
        (0..table.cols).map(|c| table.get(0, c).cloned().unwrap_or(Value::Empty)).collect()
    };
    match find_position(&key, &keys, if approx { 1 } else { 0 }) {
        Some(i) => {
            let v = if vertical { table.get(i, n as usize - 1) } else { table.get(n as usize - 1, i) };
            v.cloned().unwrap_or(Value::Empty)
        }
        None => Value::Error(ErrorKind::NA),
    }
}

fn match_fn(args: &[Arg]) -> Value {
    if args.len() < 2 || args.len() > 3 {
        return Value::Error(ErrorKind::Value);
    }
    let key = match lookup_key(&args[0]) {
        Ok(k) => k,
        Err(e) => return Value::Error(e),
    };
    let g = args[1].grid();
    if g.rows != 1 && g.cols != 1 {
        return Value::Error(ErrorKind::NA);
    }
    let mode = match opt_num(args, 2, 1.0) {
        Ok(m) => m.signum() as i32,
        Err(k) => return Value::Error(k),
    };
    match find_position(&key, &g.vals, mode) {
        Some(i) => Value::Number((i + 1) as f64),
        None => Value::Error(ErrorKind::NA),
    }
}

fn index_fn(args: &[Arg]) -> Value {
    if args.len() < 2 || args.len() > 3 {
        return Value::Error(ErrorKind::Value);
    }
    let g = args[0].grid();
    let a = match scalar_num(args, 1) {
        Ok(n) if n >= 0.0 => n as usize,
        Ok(_) => return Value::Error(ErrorKind::Value),
        Err(k) => return Value::Error(k),
    };
    let b = match opt_num(args, 2, 0.0) {
        Ok(n) if n >= 0.0 => n as usize,
        Ok(_) => return Value::Error(ErrorKind::Value),
        Err(k) => return Value::Error(k),
    };
    // One index into a single row or column counts along it.
    let (r, c) = if args.len() == 2 && g.rows == 1 { (1, a) } else { (a, b) };
    let (r, c) = match (r, c) {
        (0, 0) if g.vals.len() == 1 => (1, 1),
        (0, c) if g.rows == 1 => (1, c),
        (r, 0) if g.cols == 1 => (r, 1),
        (0, _) | (_, 0) => return Value::Error(ErrorKind::Value),
        rc => rc,
    };
    match g.get(r - 1, c - 1) {
        Some(v) => v.clone(),
        None => Value::Error(ErrorKind::Ref),
    }
}

fn xlookup(args: &[Arg]) -> Value {
    if args.len() < 3 || args.len() > 6 {
        return Value::Error(ErrorKind::Value);
    }
    let key = match lookup_key(&args[0]) {
        Ok(k) => k,
        Err(e) => return Value::Error(e),
    };
    let look = args[1].grid();
    let ret = args[2].grid();
    if look.rows != 1 && look.cols != 1 {
        return Value::Error(ErrorKind::Value);
    }
    let vertical = look.cols == 1 && look.rows > 1 || look.vals.len() == 1 && ret.rows >= ret.cols;
    let n = look.vals.len();
    if (vertical && ret.rows != n) || (!vertical && ret.cols != n) {
        return Value::Error(ErrorKind::Value);
    }
    let match_mode = match opt_num(args, 4, 0.0) {
        Ok(m) => m as i32,
        Err(k) => return Value::Error(k),
    };
    let search_mode = match opt_num(args, 5, 1.0) {
        Ok(m) => m as i32,
        Err(k) => return Value::Error(k),
    };
    let order: Vec<usize> = if search_mode < 0 { (0..n).rev().collect() } else { (0..n).collect() };
    let mut found: Option<usize>;
    match match_mode {
        0 | 2 => {
            found = order.iter().copied().find(|&i| equal_for_lookup(&key, &look.vals[i], match_mode == 2));
        }
        -1 | 1 => {
            found = order.iter().copied().find(|&i| equal_for_lookup(&key, &look.vals[i], false));
            if found.is_none() {
                // The nearest smaller (-1) or larger (1) value.
                let mut best: Option<usize> = None;
                for &i in &order {
                    let v = &look.vals[i];
                    if !same_kind(&key, v) {
                        continue;
                    }
                    let ord = compare(v, &key);
                    let side = if match_mode < 0 { ord == std::cmp::Ordering::Less } else { ord == std::cmp::Ordering::Greater };
                    if !side {
                        continue;
                    }
                    let better = match best {
                        None => true,
                        Some(b) => {
                            let o = compare(v, &look.vals[b]);
                            if match_mode < 0 { o == std::cmp::Ordering::Greater } else { o == std::cmp::Ordering::Less }
                        }
                    };
                    if better {
                        best = Some(i);
                    }
                }
                found = best;
            }
        }
        _ => return Value::Error(ErrorKind::Value),
    }
    match found {
        Some(i) => {
            let v = if vertical { ret.get(i, 0) } else { ret.get(0, i) };
            v.cloned().unwrap_or(Value::Empty)
        }
        None => match args.get(3) {
            Some(Arg::Scalar(Value::Text(s))) if s.is_empty() => Value::Error(ErrorKind::NA),
            Some(Arg::Scalar(v)) => v.clone(),
            _ => Value::Error(ErrorKind::NA),
        },
    }
}

/// `*` any run, `?` any one character (both already lower-cased).
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star, mut mark) = (None, 0usize);
    while ti < t.len() {
        if pi < p.len() && p[pi] == '~' && pi + 1 < p.len() && p[pi + 1] == t[ti] {
            pi += 2;
            ti += 1;
        } else if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/* ── helpers ────────────────────────────────────────────────── */

/// A value as a number for arithmetic: empty is 0, TRUE is 1, text that
/// reads as a number counts, other text is `#VALUE!`.
fn num(v: &Value) -> Result<f64, ErrorKind> {
    match v {
        Value::Empty => Ok(0.0),
        Value::Number(n) => Ok(*n),
        Value::Bool(b) => Ok(if *b { 1.0 } else { 0.0 }),
        Value::Text(s) => match parse_value(s) {
            Value::Number(n) => Ok(n),
            _ => Err(ErrorKind::Value),
        },
        Value::Error(k) => Err(*k),
    }
}

/// A date argument: a serial, or text that reads as a date or a time.
fn date_num(a: &Arg) -> Result<f64, ErrorKind> {
    match a {
        Arg::Scalar(Value::Text(s)) => numfmt::parse_date_text(s).map(Ok).unwrap_or_else(|| num(&Value::Text(s.clone()))),
        Arg::Scalar(v) => num(v),
        Arg::Range(_) => Err(ErrorKind::Value),
    }
}

fn truth(v: &Value) -> Result<bool, ErrorKind> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Empty => Ok(false),
        Value::Number(n) => Ok(*n != 0.0),
        Value::Text(s) => match s.to_uppercase().as_str() {
            "TRUE" | "VERO" => Ok(true),
            "FALSE" | "FALSO" => Ok(false),
            _ => Err(ErrorKind::Value),
        },
        Value::Error(k) => Err(*k),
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
        _ if rank(a) != rank(b) => rank(a).cmp(&rank(b)),
        (Value::Text(x), Value::Text(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
        (Value::Bool(x), Value::Bool(y)) => x.cmp(y),
        _ => {
            let x = num(a).unwrap_or(0.0);
            let y = num(b).unwrap_or(0.0);
            clean(x).partial_cmp(&clean(y)).unwrap_or(Ordering::Equal)
        }
    }
}

/// The numbers aggregate functions add up: from ranges, only numeric cells
/// (text and empty cells are skipped, an error stops); a value written
/// straight into the call must be a number.
fn numbers(args: &[Arg]) -> Result<Vec<f64>, ErrorKind> {
    let mut out = Vec::new();
    for a in args {
        match a {
            Arg::Range(g) => {
                for v in &g.vals {
                    match v {
                        Value::Number(n) => out.push(*n),
                        Value::Error(k) => return Err(*k),
                        _ => {}
                    }
                }
            }
            Arg::Scalar(Value::Empty) => {}
            Arg::Scalar(v) => out.push(num(v)?),
        }
    }
    Ok(out)
}

fn aggregate(name: &str, nums: &[f64]) -> Value {
    let n = nums.len();
    match name {
        "SUM" => Value::Number(nums.iter().sum()),
        "COUNT" => Value::Number(n as f64),
        "PRODUCT" => Value::Number(if n == 0 { 0.0 } else { nums.iter().product() }),
        _ if n == 0 => match name {
            "AVERAGE" => Value::Error(ErrorKind::Div0),
            "MEDIAN" => Value::Error(ErrorKind::Num),
            _ => Value::Number(0.0),
        },
        "AVERAGE" => Value::Number(nums.iter().sum::<f64>() / n as f64),
        "MIN" => Value::Number(nums.iter().copied().fold(f64::INFINITY, f64::min)),
        "MAX" => Value::Number(nums.iter().copied().fold(f64::NEG_INFINITY, f64::max)),
        _ => {
            let mut v = nums.to_vec();
            v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            Value::Number(if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 })
        }
    }
}

fn scalar_num(args: &[Arg], i: usize) -> Result<f64, ErrorKind> {
    match args.get(i) {
        Some(Arg::Scalar(v)) => num(v),
        Some(Arg::Range(g)) if g.vals.len() == 1 => num(&g.vals[0]),
        _ => Err(ErrorKind::Value),
    }
}

fn opt_num(args: &[Arg], i: usize, default: f64) -> Result<f64, ErrorKind> {
    match args.get(i) {
        None => Ok(default),
        Some(Arg::Scalar(Value::Text(s))) if s.is_empty() => Ok(default),
        _ => scalar_num(args, i),
    }
}

fn one(args: &[Arg], f: impl Fn(f64) -> Result<f64, ErrorKind>) -> Value {
    if args.len() != 1 {
        return Value::Error(ErrorKind::Value);
    }
    match scalar_num(args, 0).and_then(f) {
        Ok(n) => Value::Number(n),
        Err(k) => Value::Error(k),
    }
}

fn two(args: &[Arg], f: impl Fn(f64, f64) -> Result<f64, ErrorKind>) -> Value {
    if args.len() != 2 {
        return Value::Error(ErrorKind::Value);
    }
    match scalar_num(args, 0).and_then(|x| scalar_num(args, 1).and_then(|y| f(x, y))) {
        Ok(n) => Value::Number(n),
        Err(k) => Value::Error(k),
    }
}

fn text_fn(args: &[Arg], f: impl Fn(&str) -> Value) -> Value {
    match args {
        [Arg::Scalar(Value::Error(k))] => Value::Error(*k),
        [Arg::Scalar(v)] => f(&v.to_text()),
        _ => Value::Error(ErrorKind::Value),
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

    pub fn matches(&self, v: &Value) -> bool {
        use std::cmp::Ordering::*;
        if let (Value::Text(p), Value::Text(t)) = (&self.value, v) {
            if (self.op == "=" || self.op == "<>") && (p.contains('*') || p.contains('?')) {
                let m = wildcard_match(&p.to_lowercase(), &t.to_lowercase());
                return if self.op == "=" { m } else { !m };
            }
        }
        // Text against a number never matches `<`/`>`; `=` compares as text
        // ignoring case.
        let comparable = matches!(
            (v, &self.value),
            (Value::Number(_), Value::Number(_)) | (Value::Text(_), Value::Text(_)) | (Value::Bool(_), Value::Bool(_))
        ) || matches!((v, &self.value), (Value::Empty, Value::Empty));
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
