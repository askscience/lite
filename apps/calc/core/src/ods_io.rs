//! OpenDocument spreadsheets (`.ods`) in and out, for whole workbooks:
//! every sheet with its values, formulas (OpenFormula, with their computed
//! results), cell styles (bold, italic, underline, strike, colours, fill,
//! alignment, wrap, borders, number formats), column widths, row heights,
//! frozen panes (`settings.xml`) and the autofilter (a database range).
//!
//! Charts stay in the workbook's own format: an `.ods` chart is a separate
//! embedded document, not written here.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Cursor, Write};

use roxmltree::{Document, Node};

use crate::engine::{self, col_name, parse_range, parse_ref, quote_sheet, ref_name, Pos, Value, MAX_COLS, MAX_ROWS};
use crate::eval::{Kept, Name};
use crate::extras;
pub use crate::extras::ods::linked;
use crate::numfmt::{self, NumFormat, Op, Section, Tok};
use crate::workbook::{border_parts, border_side, clean_color, clean_font, clean_size, xml_escape, zip_text, Borders, CellFormat, Filter, FilterCol, Room, Sheet, Workbook, cell_text, FONT, MAX_CELLS, MAX_CELL_VALUE_LEN, STACKED, Under};
use crate::rules::{self, Dress};
use crate::setup;
use crate::shared::Shared;
use crate::xlsx::{implied_format, text_cell, written};

pub const MIME_ODS: &str = "application/vnd.oasis.opendocument.spreadsheet";

pub(crate) const NS_OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
pub(crate) const NS_TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
pub(crate) const NS_TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
pub(crate) const NS_STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const NS_SVG: &str = "urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0";
pub(crate) const NS_FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
const NS_NUMBER: &str = "urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0";
pub(crate) const NS_CALCEXT: &str = "urn:org:documentfoundation:names:experimental:calc:xmlns:calcext:1.0";
pub(crate) const NS_CONFIG: &str = "urn:oasis:names:tc:opendocument:xmlns:config:1.0";

const DEFAULT_COL_PX: u32 = 110;
const DEFAULT_ROW_PX: u32 = 30;
/// Formats kept for empty styled cells (a styled block of an `.ods`).
pub const MAX_EMPTY_FORMATS: usize = 20_000;

/* ── OpenFormula ────────────────────────────────────────────── */

/// A stored formula as OpenFormula: `=SUM(Data!A1:A3;2)` →
/// `of:=SUM([$Data.A1:.A3];2)`.
pub fn to_openformula(raw: &str) -> String {
    let canon = engine::canonical_formula(raw.trim());
    let pieces = engine::formula_pieces(&canon);
    let mut out = String::new();
    let sheet_part = |s: &Option<String>| match s {
        Some(name) => match name.split_once('[').and_then(|(dir, rest)| Some((dir, rest.split_once(']')?))) {
            Some((dir, (file, sheet))) => format!("'{}'#${}", format!("{dir}{file}").replace('\'', "''"), quote_sheet(sheet)),
            None => format!("${}", quote_sheet(name)),
        },
        None => String::new(),
    };
    let mut i = 0;
    let mut deep = 0;
    let mut calls = Vec::new();
    let is_ref = |p: Option<&engine::Piece>| matches!(p, Some(engine::Piece::Ref { .. }));
    while i < pieces.len() {
        match &pieces[i] {
            engine::Piece::Ref { sheet, word } => {
                // `A1` `:` `B3` → one bracketed range.
                if let (Some(engine::Piece::Text(colon)), Some(engine::Piece::Ref { word: w2, .. })) = (pieces.get(i + 1), pieces.get(i + 2)) {
                    if colon == ":" {
                        out.push_str(&format!("[{}.{}:.{}]", sheet_part(sheet), word, w2));
                        i += 3;
                        continue;
                    }
                }
                out.push_str(&format!("[{}.{}]", sheet_part(sheet), word));
            }
            engine::Piece::Name { sheet, word } => out.push_str(&format!("'{}'.{word}", sheet.replace('\'', "''"))),
            engine::Piece::Text(t) => {
                // A space between two ranges is what they share.
                let (mut t, mut end) = (t.as_str(), "");
                if deep == 0 && i > 0 && is_ref(pieces.get(i - 1)) && t.starts_with(' ') && (t.trim_start().starts_with('(') || t.trim_start().is_empty() && is_ref(pieces.get(i + 1))) {
                    out.push('!');
                    t = t.trim_start();
                } else if deep == 0 && t.ends_with(' ') && t.trim_end().ends_with(')') && is_ref(pieces.get(i + 1)) {
                    (t, end) = (t.trim_end(), "!");
                }
                let both = if t.contains('"') { t.to_string() } else { t.replace(") (", ")!(") };
                out.push_str(&odf_text(&both, &mut deep, &mut calls));
                out.push_str(end);
            }
        }
        i += 1;
    }
    let body = out.strip_prefix('=').unwrap_or(&out);
    format!("of:={body}")
}

/// Functions OpenFormula names after who made them.
const COM: &[&str] = &[
    "AGGREGATE", "ANCHORARRAY", "BETA.DIST", "BETA.INV", "BINOM.DIST", "BINOM.INV", "CEILING", "CEILING.MATH", "CEILING.PRECISE", "CHISQ.DIST", "CHISQ.DIST.RT", "CHISQ.INV", "CHISQ.INV.RT", "CHISQ.TEST",
    "CHOOSECOLS", "CHOOSEROWS", "CONCAT", "CONFIDENCE.NORM", "CONFIDENCE.T", "COVARIANCE.P", "COVARIANCE.S", "DROP", "ENCODEURL", "ERF.PRECISE", "ERFC.PRECISE", "EXPAND", "EXPON.DIST", "F.DIST",
    "F.DIST.RT", "F.INV", "F.INV.RT", "F.TEST", "FILTER", "FLOOR", "FLOOR.MATH", "FLOOR.PRECISE", "FORECAST.LINEAR", "GAMMA.DIST", "GAMMA.INV", "GAMMALN.PRECISE", "HSTACK", "HYPGEOM.DIST", "IFS",
    "ISO.CEILING", "LET", "LOGNORM.DIST", "LOGNORM.INV", "MAXIFS", "MINIFS", "MODE.MULT", "MODE.SNGL", "NEGBINOM.DIST", "NETWORKDAYS.INTL", "NORM.DIST", "NORM.INV", "NORM.S.DIST", "NORM.S.INV",
    "PERCENTILE.EXC", "PERCENTILE.INC", "PERCENTRANK.EXC", "PERCENTRANK.INC", "POISSON.DIST", "QUARTILE.EXC", "QUARTILE.INC", "RANDARRAY", "RANK.AVG", "RANK.EQ", "SEQUENCE", "SINGLE", "SORT",
    "SORTBY", "STDEV.P", "STDEV.S", "SWITCH", "T.DIST", "T.DIST.2T", "T.DIST.RT", "T.INV", "T.INV.2T", "T.TEST", "TAKE", "TEXTAFTER", "TEXTBEFORE", "TEXTJOIN", "TEXTSPLIT", "TOCOL", "TOROW", "UNIQUE",
    "VAR.P", "VAR.S", "VSTACK", "WEIBULL.DIST", "WORKDAY.INTL", "WRAPCOLS", "WRAPROWS", "XLOOKUP", "XMATCH", "Z.TEST",
];
const MADE_BY: &str = "COM.MICROSOFT.";

/// Functions with another name there: the name here, the one there.
const OTHERS: &[(&str, &str)] = &[
    ("CHIDIST", "LEGACY.CHIDIST"),
    ("CHIINV", "LEGACY.CHIINV"),
    ("CHITEST", "LEGACY.CHITEST"),
    ("FDIST", "LEGACY.FDIST"),
    ("FINV", "LEGACY.FINV"),
    ("NORMSDIST", "LEGACY.NORMSDIST"),
    ("NORMSINV", "LEGACY.NORMSINV"),
    ("TDIST", "LEGACY.TDIST"),
    ("FORMULATEXT", "FORMULA"),
    ("SKEW.P", "SKEWP"),
    ("BINOM.DIST.RANGE", "B"),
    ("DBCS", "JIS"),
    ("DAYSINMONTH", "ORG.OPENOFFICE.DAYSINMONTH"),
    ("DAYSINYEAR", "ORG.OPENOFFICE.DAYSINYEAR"),
    ("EASTERSUNDAY", "ORG.OPENOFFICE.EASTERSUNDAY"),
    ("ERRORTYPE", "ORG.OPENOFFICE.ERRORTYPE"),
    ("ISLEAPYEAR", "ORG.OPENOFFICE.ISLEAPYEAR"),
    ("MONTHS", "ORG.OPENOFFICE.MONTHS"),
    ("ROT13", "ORG.OPENOFFICE.ROT13"),
    ("WEEKS", "ORG.OPENOFFICE.WEEKS"),
    ("WEEKSINYEAR", "ORG.OPENOFFICE.WEEKSINYEAR"),
    ("YEARS", "ORG.OPENOFFICE.YEARS"),
];

/// Those here for names there, also where the two are the wrong way round: its `FDIST`
/// starts from the left.
fn name_of(there: &str) -> Option<&'static str> {
    match there {
        "FDIST" => Some("F.DIST"),
        "FINV" => Some("F.INV"),
        _ => OTHERS.iter().find(|o| o.1 == there).map(|o| o.0),
    }
}

/// The rest of a formula as OpenFormula writes it: `;` between arguments, `;` and `|` in
/// `{1,2;3,4}`; `deep`: in how many of those.
/// `calls`: whether the brackets that are open are those of a function; in others a comma
/// joins ranges.
fn odf_text(t: &str, deep: &mut u32, calls: &mut Vec<bool>) -> String {
    let mut out = String::new();
    let mut quoted = false;
    let mut word = String::new();
    for c in t.chars() {
        if !quoted && (c.is_ascii_alphanumeric() || c == '.' || c == '_') {
            word.push(c);
            continue;
        }
        if c == '(' && COM.binary_search(&word.to_uppercase().as_str()).is_ok() {
            out.push_str(MADE_BY);
        } else if let Some(o) = OTHERS.iter().find(|o| c == '(' && o.0.eq_ignore_ascii_case(&word)) {
            word = o.1.into();
        }
        if !quoted && c == '(' {
            calls.push(!word.is_empty() || out.trim_end().ends_with(|c: char| c.is_alphanumeric()));
        } else if !quoted && c == ')' {
            calls.pop();
        }
        out.push_str(&std::mem::take(&mut word));
        match c {
            '"' => quoted = !quoted,
            '{' if !quoted => *deep += 1,
            '}' if !quoted => *deep = deep.saturating_sub(1),
            _ => {}
        }
        out.push(match c {
            ',' if !quoted && *deep == 0 && calls.last() == Some(&false) => '~',
            ',' if !quoted => ';',
            ';' if !quoted && *deep > 0 => '|',
            c => c,
        });
    }
    out + &word
}

/// Whether a table of a file holds what was last read of a sheet in another file.
pub fn outside(name: &str) -> bool {
    name.starts_with('\'') && name.contains("'#")
}

/// One part of a bracketed reference: `$'My sheet'.$A$1` → (sheet, cell).
pub(crate) fn split_ref_part(part: &str) -> (Option<String>, String) {
    let p = part.trim().trim_start_matches('$');
    if let Some(rest) = p.strip_prefix('\'') {
        let mut name = String::new();
        let mut chars = rest.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    name.push('\'');
                    chars.next();
                    continue;
                }
                break;
            }
            name.push(c);
        }
        let mut tail: String = chars.collect();
        // A sheet of another file, `'file:///x/a.ods'#$Sheet1.A1`: `file:///x/[a.ods]Sheet1`.
        if let Some(rest) = tail.strip_prefix('#') {
            let (sheet, cell) = split_ref_part(rest);
            let (dir, file) = name.split_at(name.rfind('/').map_or(0, |i| i + 1));
            name = format!("{dir}[{file}]{}", sheet.unwrap_or_default());
            tail = cell;
        }
        return (Some(name), tail.trim_start_matches('.').to_string());
    }
    match p.rsplit_once('.') {
        Some((s, cell)) if !s.is_empty() => (Some(s.trim_start_matches('$').to_string()), cell.to_string()),
        Some((_, cell)) => (None, cell.to_string()),
        None => (None, p.to_string()),
    }
}

const REF: &str = "#REF!";

/// OpenFormula back to the stored form: `of:=SUM([$Data.A1:.A3];2)` →
/// `=SUM(Data!A1:A3,2)`.
pub fn from_openformula(src: &str) -> String {
    let body = src.trim();
    let body = body.strip_prefix("of:").or_else(|| body.strip_prefix("oooc:")).unwrap_or(body);
    let body = body.strip_prefix('=').unwrap_or(body);
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::from("=");
    let (mut i, mut deep) = (0, 0i32);
    while i < chars.len() {
        let c = chars[i];
        if c == '"' {
            out.push(c);
            i += 1;
            while i < chars.len() {
                out.push(chars[i]);
                if chars[i] == '"' {
                    if chars.get(i + 1) == Some(&'"') {
                        out.push('"');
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
        if c == '\'' {
            // What a sheet calls so (`'Q1'.$$Total`, `'Q1'.Total`); a function's name in quotes.
            let mut j = i + 1;
            while j < chars.len() && (chars[j] != '\'' || chars.get(j + 1) == Some(&'\'')) {
                j += if chars[j] == '\'' { 2 } else { 1 };
            }
            let name: String = chars[i + 1..j.min(chars.len())].iter().collect();
            let rest = &chars[(j + 1).min(chars.len())..];
            let word = |c: Option<&char>| c.is_some_and(|c| c.is_alphabetic() || *c == '_');
            if rest.first() == Some(&'(') && !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_')) {
                out.push_str(&name);
                i = j + 1;
            } else if rest.first() == Some(&'.') && (word(rest.get(1)) || rest.get(1..3).is_some_and(|s| s == ['$', '$'])) {
                out.push_str(&quote_sheet(&name.replace("''", "'")));
                out.push('!');
                i = j + if rest[1] == '$' { 4 } else { 2 };
            } else {
                out.extend(&chars[i..(j + 1).min(chars.len())]);
                i = j + 1;
            }
            continue;
        }
        if c == '$' && chars.get(i + 1) == Some(&'$') && !out.ends_with('#') {
            // A name, said to be one.
            i += 2;
            continue;
        }
        if c == '[' {
            // Find the closing bracket outside quoted sheet names.
            let mut j = i + 1;
            let mut quoted = false;
            while j < chars.len() && (quoted || chars[j] != ']') {
                if chars[j] == '\'' {
                    quoted = !quoted;
                }
                j += 1;
            }
            let inner: String = chars[i + 1..j.min(chars.len())].iter().collect();
            // Split on ':' outside quotes.
            let mut parts = Vec::new();
            let mut cur = String::new();
            let mut q = false;
            for ch in inner.chars() {
                if ch == '\'' {
                    q = !q;
                }
                if ch == ':' && !q {
                    parts.push(std::mem::take(&mut cur));
                } else {
                    cur.push(ch);
                }
            }
            parts.push(cur);
            let (sheet, first) = split_ref_part(&parts[0]);
            let second = parts.get(1).map(|p| split_ref_part(p));
            if [sheet.as_deref(), Some(&first), second.as_ref().map(|s| s.1.as_str())].into_iter().flatten().any(|s| s.contains(REF)) {
                // Its cells are gone, whatever it says about them.
                out.push_str(REF);
                i = j + 1;
                continue;
            }
            if let Some(s) = sheet {
                out.push_str(&quote_sheet(&s));
                out.push('!');
            }
            out.push_str(&first);
            if let Some(second) = second {
                out.push(':');
                out.push_str(&second.1);
            }
            i = j + 1;
            continue;
        }
        match c {
            '{' => deep += 1,
            '}' => deep -= 1,
            _ => {}
        }
        if c == 'C' && chars[i..].iter().zip(MADE_BY.chars()).filter(|(a, b)| **a == *b).count() == MADE_BY.len() {
            i += MADE_BY.len();
            // Excel's own; the ones without its name round the way `CEILING.MATH` does.
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || matches!(chars[i], '.' | '_')) {
                out.push(chars[i]);
                i += 1;
            }
            continue;
        }
        if c.is_ascii_alphabetic() && !out.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '.' | '_')) {
            let word: String = chars[i..].iter().take_while(|c| c.is_ascii_alphanumeric() || **c == '.').collect();
            if let Some(n) = name_of(&word.to_uppercase()).filter(|_| chars.get(i + word.len()) == Some(&'(')) {
                out.push_str(n);
                i += word.len();
                continue;
            }
        }
        if matches!(c, 'C' | 'F') && !out.ends_with(|c: char| c.is_alphanumeric() || matches!(c, '.' | '_')) {
            if let Some(w) = ["CEILING", "FLOOR"].into_iter().find(|w| chars.get(i + w.len()) == Some(&'(') && chars[i..].iter().zip(w.chars()).all(|(a, b)| *a == b)) {
                out.push_str(w);
                out.push_str(".MATH");
                i += w.len();
                continue;
            }
        }
        out.push(match c {
            ';' => ',',
            '|' if deep > 0 => ';',
            // What two ranges share, and both of them.
            '!' if i > 0 && matches!(chars[i - 1], ']' | ')') && matches!(chars.get(i + 1), Some('[' | '(')) => ' ',
            '~' => ',',
            c => c,
        });
        i += 1;
    }
    crate::engine::with_ones(&out)
}

/* ── export ─────────────────────────────────────────────────── */

pub fn px_to_in(px: u32) -> String {
    format!("{:.4}in", px as f64 / 96.0)
}

pub fn border_css(style: &str) -> String {
    let (style, color) = border_parts(style);
    let line = match style {
        "medium" => "1.5pt solid",
        "thick" => "2.5pt solid",
        "dashed" => "0.75pt dashed",
        _ => "0.75pt solid",
    };
    format!("{line} {}", color.unwrap_or("#000000"))
}

/// One step away from a cell's side, in points.
pub const INDENT_PT: u32 = 10;

/// How a turned text is written.
pub fn turn_css(turn: i16) -> [(&'static str, String); 2] {
    if turn == STACKED {
        return [("style:direction", "ttb".into()), ("style:rotation-angle", "0".into())];
    }
    [("style:direction", "ltr".into()), ("style:rotation-angle", (i32::from(turn) + 360).rem_euclid(360).to_string())]
}

/// A font and a size as attributes, for every script.
fn font_css(font: Option<&str>, size: Option<f32>) -> String {
    let mut s = String::new();
    if let Some(f) = font {
        let f = xml_escape(f);
        s.push_str(&format!(" fo:font-family=\"'{f}'\" style:font-family-asian=\"'{f}'\" style:font-family-complex=\"'{f}'\""));
    }
    if let Some(n) = size {
        s.push_str(&format!(" fo:font-size=\"{n}pt\" style:font-size-asian=\"{n}pt\" style:font-size-complex=\"{n}pt\""));
    }
    s
}

/// What a protected sheet lets a cell do, when that is not the usual.
pub fn cell_protect(f: &CellFormat) -> Option<&'static str> {
    match (f.unlocked, f.formula_hidden) {
        (false, false) => None,
        (true, false) => Some("none"),
        (true, true) => Some("formula-hidden"),
        (false, true) => Some("protected formula-hidden"),
    }
}

pub struct OdsStyles {
    data: Vec<String>,
    data_by_key: HashMap<String, String>,
    cells: Vec<String>,
    cell_by_key: HashMap<String, String>,
    cols: Vec<String>,
    col_by_px: HashMap<(u32, bool), String>,
    rows: Vec<String>,
    row_by_px: HashMap<(u32, bool, bool), String>,
    /// Looks of conditional formats, with their names: styles of the whole document.
    dresses: Vec<(Dress, String)>,
    pages: setup::ods::Made,
    /// The styles of letters, by what they say.
    letters: Vec<String>,
    font: (String, f32),
}

impl OdsStyles {
    fn new() -> Self {
        OdsStyles {
            data: Vec::new(),
            data_by_key: HashMap::new(),
            cells: Vec::new(),
            cell_by_key: HashMap::new(),
            cols: Vec::new(),
            col_by_px: HashMap::new(),
            rows: Vec::new(),
            row_by_px: HashMap::new(),
            dresses: Vec::new(),
            pages: Default::default(),
            letters: Vec::new(),
            font: (FONT.0.into(), FONT.1),
        }
    }

    fn number_el(decimals: usize, grouping: bool) -> String {
        format!(
            "<number:number number:decimal-places=\"{decimals}\" number:min-decimal-places=\"{decimals}\" number:min-integer-digits=\"1\"{}/>",
            if grouping { " number:grouping=\"true\"" } else { "" }
        )
    }

    fn data_style(&mut self, nf: &NumFormat) -> String {
        let key = serde_json::to_string(nf).unwrap_or_default();
        if let Some(n) = self.data_by_key.get(&key) {
            return n.clone();
        }
        let name = format!("N{}", self.data.len() + 1);
        let xml = Self::data_xml(&name, nf);
        self.data.push(xml);
        self.data_by_key.insert(key, name.clone());
        name
    }

    /// A number format as a data style called `name`, with the styles of its sections
    /// (`nameP0`) before it.
    pub fn data_xml(name: &str, nf: &NumFormat) -> String {
        if let Some(c) = nf.code.as_deref().filter(|c| !c.is_empty()) {
            return code_xml(name, c, nf.symbol.as_deref());
        }
        let dec = nf.decimals.unwrap_or(2) as usize;
        let date = "<number:year number:style=\"long\"/><number:text>-</number:text><number:month number:style=\"long\"/><number:text>-</number:text><number:day number:style=\"long\"/>";
        let time = "<number:hours number:style=\"long\"/><number:text>:</number:text><number:minutes number:style=\"long\"/>";
        match nf.kind.as_str() {
            "percent" => format!(
                "<number:percentage-style style:name=\"{name}\">{}<number:text>%</number:text></number:percentage-style>",
                Self::number_el(nf.decimals.unwrap_or(0) as usize, false)
            ),
            "currency" => {
                let sym = xml_escape(nf.symbol.as_deref().unwrap_or("€"));
                let num = Self::number_el(dec, true);
                if nf.symbol.as_deref().unwrap_or("€") == "€" {
                    format!("<number:currency-style style:name=\"{name}\">{num}<number:text> </number:text><number:currency-symbol>{sym}</number:currency-symbol></number:currency-style>")
                } else {
                    format!("<number:currency-style style:name=\"{name}\"><number:currency-symbol>{sym}</number:currency-symbol>{num}</number:currency-style>")
                }
            }
            "date" => format!("<number:date-style style:name=\"{name}\" number:automatic-order=\"true\">{date}</number:date-style>"),
            "time" => format!(
                "<number:time-style style:name=\"{name}\">{time}<number:text>:</number:text><number:seconds number:style=\"long\"/></number:time-style>"
            ),
            "datetime" => format!("<number:date-style style:name=\"{name}\" number:automatic-order=\"true\">{date}<number:text> </number:text>{time}</number:date-style>"),
            "text" => format!("<number:text-style style:name=\"{name}\"><number:text-content/></number:text-style>"),
            _ => format!("<number:number-style style:name=\"{name}\">{}</number:number-style>", Self::number_el(dec, nf.thousands)),
        }
    }

    fn cell_style(&mut self, f: &CellFormat) -> String {
        let key = serde_json::to_string(f).unwrap_or_default();
        if let Some(n) = self.cell_by_key.get(&key) {
            return n.clone();
        }
        let name = format!("ce{}", self.cells.len() + 1);
        let data = f.num.as_ref().filter(|n| n.kind != "general").map(|n| self.data_style(n));
        let s = Self::cell_css(&name, f, data.as_deref(), "");
        self.cells.push(s);
        self.cell_by_key.insert(key, name.clone());
        name
    }

    /// The name of the style with the look of a conditional format.
    fn dress(&mut self, d: &Dress) -> String {
        let at = self.dresses.iter().position(|x| x.0 == *d).unwrap_or_else(|| {
            self.dresses.push((d.clone(), String::new()));
            self.dresses.len() - 1
        });
        let name = format!("ConditionalStyle_{}", at + 1);
        if self.dresses[at].1.is_empty() {
            let mut f = CellFormat::default();
            d.on(&mut f);
            let data = f.num.as_ref().filter(|n| n.kind != "general").map(|n| (format!("{name}N"), n));
            let mut xml = data.as_ref().map(|(name, n)| Self::data_xml(name, n)).unwrap_or_default();
            // What it takes away.
            let mut off = String::new();
            for (v, css) in [(d.b, " fo:font-weight=\"normal\""), (d.i, " fo:font-style=\"normal\""), (d.u, " style:text-underline-style=\"none\""), (d.s, " style:text-line-through-style=\"none\"")] {
                if v == Some(false) {
                    off.push_str(css);
                }
            }
            xml.push_str(&Self::cell_css(&name, &f, data.as_ref().map(|d| d.0.as_str()), &off));
            self.dresses[at].1 = xml;
        }
        name
    }

    /// `more`: more attributes of its text.
    fn cell_css(name: &str, f: &CellFormat, data: Option<&str>, more: &str) -> String {
        let mut s = format!("<style:style style:name=\"{name}\" style:family=\"table-cell\" style:parent-style-name=\"Default\"");
        if let Some(d) = data {
            s.push_str(&format!(" style:data-style-name=\"{d}\""));
        }
        s.push('>');
        let mut cell_props = String::new();
        if let Some(fill) = &f.fill {
            cell_props.push_str(&format!(" fo:background-color=\"{fill}\""));
        }
        if let Some(b) = &f.border {
            for (side, st) in [("top", &b.top), ("bottom", &b.bottom), ("left", &b.left), ("right", &b.right)] {
                if let Some(st) = st {
                    cell_props.push_str(&format!(" fo:border-{side}=\"{}\"", border_css(st)));
                }
            }
        }
        if f.wrap {
            cell_props.push_str(" fo:wrap-option=\"wrap\"");
        }
        for (k, v) in turn_css(f.turn).into_iter().filter(|_| f.turn != 0) {
            cell_props.push_str(&format!(" {k}=\"{v}\""));
        }
        if let Some(v) = &f.valign {
            cell_props.push_str(&format!(" style:vertical-align=\"{v}\""));
        }
        if let Some(v) = cell_protect(f) {
            cell_props.push_str(&format!(" style:cell-protect=\"{v}\""));
        }
        if f.align.is_some() || f.indent > 0 {
            cell_props.push_str(" style:text-align-source=\"fix\"");
        }
        if !cell_props.is_empty() {
            s.push_str(&format!("<style:table-cell-properties{cell_props}/>"));
        }
        if f.align.is_some() || f.indent > 0 {
            let al = match f.align.as_deref() {
                Some("left") | None => "start",
                Some("right") => "end",
                _ => "center",
            };
            let far = if f.indent > 0 { format!(" fo:margin-left=\"{}pt\"", u32::from(f.indent) * INDENT_PT) } else { String::new() };
            s.push_str(&format!("<style:paragraph-properties fo:text-align=\"{al}\"{far}/>"));
        }
        let mut text = more.to_string();
        if f.b {
            text.push_str(" fo:font-weight=\"bold\" style:font-weight-asian=\"bold\" style:font-weight-complex=\"bold\"");
        }
        if f.i {
            text.push_str(" fo:font-style=\"italic\" style:font-style-asian=\"italic\" style:font-style-complex=\"italic\"");
        }
        if f.u {
            text.push_str(" style:text-underline-style=\"solid\" style:text-underline-width=\"auto\" style:text-underline-color=\"font-color\"");
        }
        if f.s {
            text.push_str(" style:text-line-through-style=\"solid\"");
        }
        if let Some(c) = &f.color {
            text.push_str(&format!(" fo:color=\"{c}\""));
        }
        text.push_str(&font_css(f.font.as_deref(), f.size));
        if !text.is_empty() {
            s.push_str(&format!("<style:text-properties{text}/>"));
        }
        s.push_str("</style:style>");
        s
    }

    /// `new`: a page begins with it.
    fn col_style(&mut self, px: u32, new: bool) -> String {
        if let Some(n) = self.col_by_px.get(&(px, new)) {
            return n.clone();
        }
        let name = format!("co{}", self.cols.len() + 1);
        self.cols.push(format!(
            "<style:style style:name=\"{name}\" style:family=\"table-column\"><style:table-column-properties fo:break-before=\"{}\" style:column-width=\"{}\"/></style:style>",
            if new { "page" } else { "auto" },
            px_to_in(px)
        ));
        self.col_by_px.insert((px, new), name.clone());
        name
    }

    /// `follows`: as high as what is in it needs.
    fn row_style(&mut self, px: u32, follows: bool, new: bool) -> String {
        if let Some(n) = self.row_by_px.get(&(px, follows, new)) {
            return n.clone();
        }
        let name = format!("ro{}", self.rows.len() + 1);
        self.rows.push(format!(
            "<style:style style:name=\"{name}\" style:family=\"table-row\"><style:table-row-properties style:row-height=\"{}\" fo:break-before=\"{}\" style:use-optimal-row-height=\"{follows}\"/></style:style>",
            px_to_in(px),
            if new { "page" } else { "auto" }
        ));
        self.row_by_px.insert((px, follows, new), name.clone());
        name
    }
}

fn currency_code(symbol: &str) -> &'static str {
    match symbol {
        "$" => "USD",
        "£" => "GBP",
        "¥" => "JPY",
        _ => "EUR",
    }
}

/// The day of a serial and its hours, minutes and seconds, these with the part of a second.
fn clock(n: f64) -> (f64, u64, u64, String) {
    const DAY: u64 = 86_400_000_000;
    let us = ((n - n.floor()) * DAY as f64).round() as u64;
    // A serial holds a time to about a microsecond.
    let us = if us % 1_000_000 < 5 || us % 1_000_000 > 999_995 { (us + 500_000) / 1_000_000 * 1_000_000 } else { us };
    let (day, us) = (n.floor() + (us / DAY) as f64, us % DAY);
    let (s, part) = (us / 1_000_000, us % 1_000_000);
    let part = if part == 0 { String::new() } else { format!(".{part:06}").trim_end_matches('0').to_string() };
    (day, s / 3600, s / 60 % 60, format!("{:02}{part}", s % 60))
}

/// The value attributes and shown text of a number under a format.
fn number_attrs(n: f64, nf: Option<&NumFormat>) -> (String, String) {
    let shown = match nf {
        Some(f) if f.kind != "general" => numfmt::format_with_code(n, &f.code()),
        _ => engine::format_number(n),
    };
    let attrs = match nf.map(|f| f.kind.as_str()) {
        Some("percent") => format!("office:value-type=\"percentage\" office:value=\"{}\"", engine::format_number(n)),
        Some("currency") => format!(
            "office:value-type=\"currency\" office:currency=\"{}\" office:value=\"{}\"",
            currency_code(nf.and_then(|f| f.symbol.as_deref()).unwrap_or("€")),
            engine::format_number(n)
        ),
        Some("date") | Some("datetime") => {
            let (day, h, mi, s) = clock(n);
            let (y, m, d) = numfmt::ymd_from_serial(day);
            if n.fract() == 0.0 {
                format!("office:value-type=\"date\" office:date-value=\"{y:04}-{m:02}-{d:02}\"")
            } else {
                format!("office:value-type=\"date\" office:date-value=\"{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s}\"")
            }
        }
        Some("time") => {
            let (day, h, mi, s) = clock(n.abs());
            format!("office:value-type=\"time\" office:time-value=\"{}PT{:02}H{mi:02}M{s}S\"", if n < 0.0 { "-" } else { "" }, day as u64 * 24 + h)
        }
        _ => format!("office:value-type=\"float\" office:value=\"{}\"", engine::format_number(n)),
    };
    (attrs, shown)
}

pub(crate) fn spaced(line: &str) -> String {
    let (mut out, mut run, mut first) = (String::new(), 0usize, true);
    let gap = |out: &mut String, run: &mut usize, bare: bool| {
        // One between two words is one; more, or at the ends, are said by number.
        let plain = usize::from(bare && *run > 0);
        out.push_str(&" ".repeat(plain));
        match *run - plain {
            0 => {}
            1 => out.push_str("<text:s/>"),
            n => out.push_str(&format!("<text:s text:c=\"{n}\"/>")),
        }
        *run = 0;
    };
    let mut word = String::new();
    for c in line.chars() {
        if c != ' ' && c != '\t' {
            if run > 0 {
                gap(&mut out, &mut run, !first);
            }
            first = false;
            word.push(c);
            continue;
        }
        out.push_str(&xml_escape(&std::mem::take(&mut word)));
        if c == ' ' {
            run += 1;
        } else {
            gap(&mut out, &mut run, false);
            out.push_str("<text:tab/>");
            first = true;
        }
    }
    out.push_str(&xml_escape(&word));
    gap(&mut out, &mut run, false);
    out
}

pub fn cell_xml(raw: &str, value: Option<&Value>, style: Option<&str>, nf: Option<&NumFormat>) -> String {
    let st = style.map(|s| format!(" table:style-name=\"{s}\"")).unwrap_or_default();
    let t = raw.trim();
    if t.is_empty() {
        return format!("<table:table-cell{st}/>");
    }
    // The format has no other way to say an error.
    if let Value::Error(e) = engine::parse_value(t) {
        return cell_xml(&format!("={}", e.code()), Some(&Value::Error(e)), style, nf);
    }
    let formula = t.starts_with('=').then(|| format!(" table:formula=\"{}\"", xml_escape(&to_openformula(t))));
    let shown_value = if formula.is_some() { value.cloned().unwrap_or(Value::Number(0.0)) } else { engine::parse_value(raw) };
    let f = formula.unwrap_or_default();
    match shown_value {
        Value::Number(n) => {
            let (attrs, shown) = number_attrs(n, nf);
            format!("<table:table-cell{st}{f} {attrs}><text:p>{}</text:p></table:table-cell>", xml_escape(&shown))
        }
        Value::Bool(b) => format!(
            "<table:table-cell{st}{f} office:value-type=\"boolean\" office:boolean-value=\"{b}\"><text:p>{}</text:p></table:table-cell>",
            if b { "TRUE" } else { "FALSE" }
        ),
        Value::Error(e) => format!("<table:table-cell{st}{f} office:value-type=\"string\" office:string-value=\"\"><text:p>{}</text:p></table:table-cell>", e.code()),
        Value::Text(s) => {
            let paras: String = s.split('\n').map(|l| format!("<text:p>{}</text:p>", spaced(l))).collect();
            format!("<table:table-cell{st}{f} office:value-type=\"string\">{paras}</table:table-cell>")
        }
        Value::Empty => format!("<table:table-cell{st}{f}/>"),
    }
}

pub(crate) fn range_address(sheet: &str, a: Pos, b: Pos) -> String {
    let q = quote_sheet(sheet);
    format!("{q}.{}:{q}.{}", ref_name(a), ref_name(b))
}

/// What a sheet's filter lets through, as an element, for the columns from `cols.0` to
/// `cols.1`.
pub fn filter_xml(sheet: &Sheet, values: &BTreeMap<String, Value>, cols: (u32, u32)) -> String {
    use crate::workbook::FilterWord;
    let mut all = String::new();
    for (letter, c) in sheet.filter.iter().flat_map(|f| &f.columns) {
        let Some(col) = crate::workbook::col_index(letter).filter(|n| (cols.0..=cols.1).contains(n)) else { continue };
        let n = col - cols.0;
        if let Some(list) = &c.values {
            let words: Vec<String> = crate::workbook::filter_words(sheet, values, col, list)
                .into_iter()
                .map(|w| match w {
                    FilterWord::Text(t) => xml_escape(&t),
                    FilterWord::Day(y, m, d) => format!("{y:04}-{m:02}-{d:02}"),
                })
                .collect();
            let first = words.first().map_or("", String::as_str);
            let items: String = words.iter().map(|w| format!("<table:filter-set-item table:value=\"{w}\"/>")).collect();
            all.push_str(&format!("<table:filter-condition table:field-number=\"{n}\" table:value=\"{first}\" table:operator=\"=\">{items}</table:filter-condition>"));
        } else if let Some(first) = &c.condition {
            let one = |c: &str| {
                let c = c.trim();
                let (op, v) = ["<=", ">=", "<>", "<", ">", "="].iter().find_map(|o| c.strip_prefix(o).map(|r| (*o, r.trim()))).unwrap_or(("=", c));
                let kind = if v.parse::<f64>().is_ok() { " table:data-type=\"number\"" } else { "" };
                format!("<table:filter-condition table:field-number=\"{n}\" table:value=\"{}\" table:operator=\"{}\"{kind}/>", xml_escape(v), xml_escape(if op == "<>" { "!=" } else { op }))
            };
            let second = c.second.as_ref().map(|s| (s.0, one(&s.1)));
            all.push_str(&match second {
                Some((true, s)) => one(first) + &s,
                Some((false, s)) => format!("<table:filter-or>{}{s}</table:filter-or>", one(first)),
                None => one(first),
            });
        }
    }
    if all.is_empty() { all } else { format!("<table:filter><table:filter-and>{all}</table:filter-and></table:filter>") }
}

/// The whole workbook as `.ods` bytes.
pub fn export(wb: &Workbook) -> Result<Vec<u8>, String> {
    // The styles of tables are written into their cells.
    let baked = wb.has_banding().then(|| { let mut b = wb.clone(); b.bake(); b });
    let wb = baked.as_ref().unwrap_or(wb);
    let far = crate::outside::spoken(wb, true);
    let wb = far.as_ref().unwrap_or(wb);
    let spoken = rules::spoken(wb, true);
    let wb = spoken.as_ref().unwrap_or(wb);
    let values = wb.evaluate();
    let forms = engine::Forms::new(wb, true);
    let mut styles = OdsStyles::new();
    if let Some(f) = &wb.font {
        styles.font = (if f.0.is_empty() { FONT.0.into() } else { f.0.clone() }, f.1);
    }
    let mut tables = String::new();
    let mut db_ranges = String::new();
    let mut checks = String::new();
    for (si, sheet) in wb.sheets.iter().enumerate() {
        let filtered = wb.left_out(sheet, &values[si]);
        let hidden = &sheet.hidden_rows - &filtered;
        let mut table = table_xml(sheet, &values[si], (&filtered, &hidden), (&forms, si), &mut styles);
        for (i, c) in sheet.extras.checks.iter().enumerate() {
            checks.push_str(&extras::ods::check_xml(c, &check_name(si, i), &sheet.name));
        }
        let names = names_xml(wb, Some(&sheet.name), &forms);
        if let Some(at) = table.rfind("<calcext:conditional-formats>").or(table.rfind("</table:table>")) {
            table.insert_str(at, &names);
        }
        if let Some(at) = table.rfind("</table:table>").filter(|_| !sheet.extras.sparks.is_empty()) {
            table.insert_str(at, &extras::sparks::write_ods(&sheet.extras.sparks, &sheet.name));
        }
        tables.push_str(&table);
        for t in wb.tables.iter().filter(|t| t.sheet == sheet.name) {
            db_ranges.push_str(&format!("<table:database-range table:name=\"{}\" table:target-range-address=\"{}\"{}/>", xml_escape(&t.name), xml_escape(&range_address(&sheet.name, t.area.0, t.area.1)), if t.head { "" } else { " table:contains-header=\"false\"" }));
        }
        if let Some(f) = &sheet.filter {
            if let Some((a, b)) = parse_range(&f.range, sheet.rows) {
                db_ranges.push_str(&format!(
                    "<table:database-range table:name=\"__Anonymous_Sheet_DB__{si}\" table:target-range-address=\"{}\" table:display-filter-buttons=\"true\">",
                    xml_escape(&range_address(&sheet.name, a, b))
                ));
                db_ranges.push_str(&filter_xml(sheet, &values[si], (a.col, b.col)));
                db_ranges.push_str("</table:database-range>");
            }
        }
    }
    let outside = crate::outside::write_ods(&wb.outside);
    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content xmlns:office=\"{NS_OFFICE}\" xmlns:style=\"{NS_STYLE}\" xmlns:text=\"{NS_TEXT}\" xmlns:table=\"{NS_TABLE}\" xmlns:fo=\"{NS_FO}\" xmlns:number=\"{NS_NUMBER}\" xmlns:loext=\"urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0\" xmlns:calcext=\"{NS_CALCEXT}\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" xmlns:of=\"urn:oasis:names:tc:opendocument:xmlns:of:1.2\" office:version=\"1.2\">\
         <office:automatic-styles>{}{}{}{}{}</office:automatic-styles>\
         <office:body><office:spreadsheet{}>{}{}{tables}{outside}{}{}</office:spreadsheet></office:body></office:document-content>",
        styles.data.concat(),
        styles.cols.concat(),
        styles.rows.concat(),
        styles.cells.concat(),
        styles.pages.tables.clone() + &styles.letters.iter().enumerate().map(|(i, a)| format!("<style:style style:name=\"T{}\" style:family=\"text\"><style:text-properties{a}/></style:style>", i + 1)).collect::<String>(),
        wb.guard.as_ref().map(|g| setup::ods::key(g, "structure-protected")).unwrap_or_default(),
        if wb.date1904 || wb.round.is_some() || wb.as_shown {
            let first = if wb.date1904 { "<table:null-date table:date-value=\"1904-01-01\"/>" } else { "" };
            let round = wb.round.as_ref().map_or(String::new(), |r| format!("<table:iteration table:status=\"enable\" table:steps=\"{}\" table:maximum-difference=\"{}\"/>", r.times, r.change));
            format!("<table:calculation-settings{}>{first}{round}</table:calculation-settings>", if wb.as_shown { " table:precision-as-shown=\"true\"" } else { "" })
        } else {
            String::new()
        },
        if checks.is_empty() { String::new() } else { format!("<table:content-validations>{checks}</table:content-validations>") },
        names_xml(wb, None, &forms),
        if db_ranges.is_empty() { String::new() } else { format!("<table:database-ranges>{db_ranges}</table:database-ranges>") }
    );
    let settings = settings_xml(wb);
    let whole = wb.font.clone().unwrap_or((FONT.0.into(), FONT.1));
    let whole = font_css(Some(whole.0.as_str()).filter(|f| !f.is_empty()), Some(whole.1));
    let styles_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-styles xmlns:office=\"{NS_OFFICE}\" xmlns:style=\"{NS_STYLE}\" xmlns:fo=\"{NS_FO}\" xmlns:number=\"{NS_NUMBER}\" xmlns:loext=\"urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0\" xmlns:text=\"{NS_TEXT}\" xmlns:svg=\"{NS_SVG}\" office:version=\"1.2\"><office:styles><style:style style:name=\"Default\" style:family=\"table-cell\"><style:text-properties{whole}/></style:style>{}</office:styles>{}</office:document-styles>",
        styles.dresses.iter().map(|d| d.1.as_str()).collect::<String>(),
        if styles.pages.masters.is_empty() { String::new() } else { format!("<office:automatic-styles>{}{}</office:automatic-styles><office:master-styles>{}</office:master-styles>", styles.pages.texts(), styles.pages.layouts, styles.pages.masters) }
    );
    let manifest = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.2\">\
         <manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.2\" manifest:media-type=\"{MIME_ODS}\"/>\
         <manifest:file-entry manifest:full-path=\"content.xml\" manifest:media-type=\"text/xml\"/>\
         <manifest:file-entry manifest:full-path=\"styles.xml\" manifest:media-type=\"text/xml\"/>\
         <manifest:file-entry manifest:full-path=\"settings.xml\" manifest:media-type=\"text/xml\"/></manifest:manifest>"
    );
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let stored = zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Stored);
    let deflated = zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("mimetype", stored).map_err(|e| e.to_string())?;
    zip.write_all(MIME_ODS.as_bytes()).map_err(|e| e.to_string())?;
    for (name, body) in [("META-INF/manifest.xml", &manifest), ("content.xml", &content), ("styles.xml", &styles_xml), ("settings.xml", &settings)] {
        zip.start_file(name, deflated).map_err(|e| e.to_string())?;
        zip.write_all(body.as_bytes()).map_err(|e| e.to_string())?;
    }
    Ok(zip.finish().map_err(|e| e.to_string())?.into_inner())
}

fn check_name(sheet: usize, i: usize) -> String {
    format!("val{}_{}", sheet + 1, i + 1)
}

/// A cell with a note in it, and its text as a link.
fn with_extras(xml: String, note: Option<&extras::Note>, link: Option<&extras::Link>, drawn: Option<&String>) -> String {
    if note.is_none() && link.is_none() && drawn.is_none() {
        return xml;
    }
    let (tag, body) = match xml.strip_suffix("/>") {
        Some(t) => (t, ""),
        None => xml.split_once('>').map_or((xml.as_str(), ""), |(t, b)| (t, b.trim_end_matches("</table:table-cell>"))),
    };
    let text = link.map_or(body.to_string(), |l| extras::ods::linked(body, l));
    format!("{tag}>{}{}{text}</table:table-cell>", note.map(extras::ods::note_xml).unwrap_or_default(), drawn.map_or("", String::as_str))
}

/// The names known on a sheet, or everywhere, as an element.
fn names_xml(wb: &Workbook, sheet: Option<&str>, forms: &engine::Forms) -> String {
    let at = wb.sheets.iter().position(|s| Some(s.name.as_str()) == sheet).unwrap_or(0);
    let base = |n: &Name| format!("${}.${}${}", quote_sheet(wb.sheets.get(at).map_or("", |s| &s.name)), col_name(n.base.col), n.base.row);
    let list: String = wb
        .names
        .iter()
        .filter(|n| n.sheet.as_deref() == sheet)
        .map(|n| {
            let body = format!("={}", n.body);
            let f = to_openformula(&forms.flat(&body, at, Pos { row: 1, col: 0 }).unwrap_or(body));
            let head = format!("table:name=\"{}\" table:base-cell-address=\"{}\"", xml_escape(&n.name), xml_escape(&base(n)));
            // Only cells, of a sheet it names, are a range.
            match f.strip_prefix("of:=[").and_then(|f| f.strip_suffix(']')).filter(|f| f.starts_with('$') && !f.contains(['[', '#'])) {
                Some(r) => format!("<table:named-range {head} table:cell-range-address=\"{}\"/>", xml_escape(r)),
                None => format!("<table:named-expression {head} table:expression=\"{}\"/>", xml_escape(&f)),
            }
        })
        .collect();
    if list.is_empty() { list } else { format!("<table:named-expressions>{list}</table:named-expressions>") }
}

/// The cells of a row; empty ones that look the same are told once.
#[derive(Default)]
struct Line {
    out: String,
    last: Option<(String, u32)>,
}

impl Line {
    /// `xml`: an element without anything in it, `n` times.
    fn empty(&mut self, xml: String, n: u32) {
        match &mut self.last {
            Some((x, m)) if *x == xml => *m += n,
            _ => {
                self.flush();
                self.last = Some((xml, n));
            }
        }
    }

    fn full(&mut self, xml: &str) {
        self.flush();
        self.out.push_str(xml);
    }

    fn flush(&mut self) {
        match self.last.take() {
            Some((x, 1)) => self.out.push_str(&x),
            Some((x, n)) => self.out.push_str(&format!("{} table:number-columns-repeated=\"{n}\"/>", x.trim_end_matches("/>"))),
            None => {}
        }
    }

    fn done(mut self) -> String {
        self.flush();
        self.out
    }
}

fn table_xml(sheet: &Sheet, values: &BTreeMap<String, Value>, (filtered, hidden): (&BTreeSet<u32>, &BTreeSet<u32>), forms: (&engine::Forms, usize), styles: &mut OdsStyles) -> String {
    let filled = crate::eval::filled(&sheet.cells, Some(&sheet.arrays.0));
    let up = &sheet.setup;
    let mut s = format!("<table:table table:name=\"{}\" table:style-name=\"{}\"{}>{}", xml_escape(&sheet.name), styles.pages.sheet(sheet, forms.1), setup::ods::table(sheet), setup::ods::may(up));
    if let Some(d) = sheet.extras.drawn.get("") {
        s.push_str(&format!("<table:shapes>{d}</table:shapes>"));
    }
    let drawn = || sheet.extras.drawn.keys().filter_map(|k| parse_ref(k));
    let (used_rows, used_cols) = sheet.used_extent();
    let width_cols = sheet.col_widths.keys().filter_map(|k| k.parse::<u32>().ok()).chain(sheet.hidden_cols.iter().copied()).map(|c| c + 1).max().unwrap_or(0);
    let mut by_row: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
    // Merged cells are written one by one; the rows of each are listed under their number.
    let mut merged: BTreeMap<u32, Vec<(Pos, Pos)>> = BTreeMap::new();
    let (mut merged_cols, mut left) = (0, MAX_CELLS);
    for (a, b) in &sheet.merged {
        let n = (b.row - a.row + 1) as usize * (b.col - a.col + 1) as usize;
        if n > left {
            continue;
        }
        left -= n;
        merged_cols = merged_cols.max(b.col + 1);
        for row in a.row..=b.row {
            by_row.entry(row).or_default().extend(a.col..=b.col);
            merged.entry(row).or_default().push((*a, *b));
        }
    }
    let under = &sheet.under;
    let under_cols = under.rows.values().flat_map(|r| &r.1).chain(&under.cols).map(|s| s.1 + 1).max().unwrap_or(0);
    let checks = &sheet.extras.checks;
    let checked = || checks.iter().flat_map(|c| &c.ranges);
    use setup::ods::Around;
    let mut col_cuts = Around::cuts(&up.cols, up.each_cols);
    col_cuts.extend(up.col_breaks.iter().flat_map(|c| [*c, c + 1]));
    let mut row_cuts = Around::cuts(&up.rows, up.each_rows);
    row_cuts.extend(up.row_breaks.iter().flat_map(|r| [*r, r + 1]));
    let ncols = used_cols.max(width_cols).max(merged_cols).max(under_cols).max(checked().map(|r| r.1.col + 1).max().unwrap_or(0)).max(drawn().map(|p| p.col + 1).max().unwrap_or(0)).max(col_cuts.last().copied().unwrap_or(0).min(MAX_COLS)).max(1);
    let check_at = |p: Pos| sheet.extras.checks.iter().position(|c| c.ranges.iter().any(|r| (r.0.row..=r.1.row).contains(&p.row) && (r.0.col..=r.1.col).contains(&p.col)));
    let mark = |p: Pos| check_at(p).map_or(String::new(), |i| format!(" table:content-validation-name=\"{}\"", check_name(forms.1, i)));
    // The looks columns give their cells, and what of a row (from, to) stands out from that.
    let col_look = |c: u32| under.cols.iter().find(|s| (s.0..=s.1).contains(&c)).map(|s| &*s.2);
    let gap = |line: &mut Line, row: u32, from: u32, to: u32, styles: &mut OdsStyles| {
        let mut at = from;
        while at < to {
            let of = |c: u32| (under.at(Pos { row, col: c }), col_look(c));
            let (own, col) = of(at);
            // Looks change where a span begins or ends.
            let ends = checked().filter(|r| (r.0.row..=r.1.row).contains(&row)).flat_map(|r| [r.0.col, r.1.col + 1]);
            let next = under.rows.range(..=row).next_back().map(|r| &r.1 .1).into_iter().flatten().chain(&under.cols).flat_map(|s| [s.0, s.1 + 1]).chain(ends).filter(|c| *c > at).min().unwrap_or(to).min(to);
            let check = mark(Pos { row, col: at });
            let style = match own {
                _ if own == col => String::new(),
                Some(f) => format!(" table:style-name=\"{}\"", styles.cell_style(f)),
                None => " table:style-name=\"Default\"".into(),
            };
            line.empty(format!("<table:table-cell{style}{check}/>"), next - at);
            at = next;
        }
    };
    // Columns, runs of the same width together.
    let mut c = 0;
    let mut around = Around::new(&up.cols, up.each_cols, "column");
    while c < ncols {
        s.push_str(&around.at(Some(c)));
        let px = sheet.col_widths.get(&c.to_string()).copied().unwrap_or(DEFAULT_COL_PX);
        let mut run = 1;
        let gone = sheet.hidden_cols.contains(&c);
        while c + run < ncols && !col_cuts.contains(&(c + run)) && col_look(c + run) == col_look(c) && sheet.col_widths.get(&(c + run).to_string()).copied().unwrap_or(DEFAULT_COL_PX) == px && sheet.hidden_cols.contains(&(c + run)) == gone {
            run += 1;
        }
        let name = styles.col_style(px, up.col_breaks.contains(&c));
        let look = col_look(c).map_or("Default".into(), |f| styles.cell_style(f));
        let vis = if gone { " table:visibility=\"collapse\"" } else { "" };
        if run > 1 {
            s.push_str(&format!("<table:table-column table:style-name=\"{name}\" table:number-columns-repeated=\"{run}\" table:default-cell-style-name=\"{look}\"{vis}/>"));
        } else {
            s.push_str(&format!("<table:table-column table:style-name=\"{name}\" table:default-cell-style-name=\"{look}\"{vis}/>"));
        }
        c += run;
    }
    s.push_str(&around.at(None));
    let height_rows = sheet.row_heights.keys().filter_map(|k| k.parse::<u32>().ok()).max().unwrap_or(0);
    let nrows = used_rows.max(height_rows).max(merged.keys().next_back().copied().unwrap_or(0)).max(hidden.iter().chain(filtered).copied().max().unwrap_or(0)).max(under.rows.values().map(|r| r.0).max().unwrap_or(0)).max(checked().map(|r| r.1.row).max().unwrap_or(0)).max(sheet.extras.notes.keys().chain(sheet.cells.keys()).chain(sheet.extras.drawn.keys()).filter_map(|k| Some(parse_ref(k)?.row)).max().unwrap_or(0)).max(1);
    // Rows where looks or checks begin or end.
    let mut cuts: BTreeSet<u32> = under.rows.iter().flat_map(|r| [*r.0, r.1 .0 + 1]).chain([under.after + 1]).collect();
    cuts.extend(checked().flat_map(|r| [r.0.row, r.1.row + 1]));
    // Rows with bigger letters are as high as those need.
    let big: BTreeSet<u32> = sheet.formats.iter().filter(|(_, f)| f.size.is_some() || f.wrap || f.turn != 0).filter_map(|(k, _)| Some(parse_ref(k)?.row)).collect();
    let links = sheet.extras.links.iter().filter(|l| l.from == l.to).map(|l| ref_name(l.from)).collect::<Vec<_>>();
    for k in sheet.cells.keys().chain(sheet.formats.keys()).chain(sheet.extras.notes.keys()).chain(sheet.extras.drawn.keys()).chain(&links) {
        if let Some(p) = parse_ref(k) {
            by_row.entry(p.row).or_default().insert(p.col);
        }
    }
    cuts.extend(row_cuts.iter().map(|r| r + 1));
    let nrows = nrows.max(row_cuts.last().copied().unwrap_or(0).min(MAX_ROWS)).max(sheet.hidden_rest.map_or(0, |from| sheet.rows.max(from - 1)));
    let mut around = Around::new(&up.rows, up.each_rows, "row");
    let mut row = 1;
    while row <= nrows {
        s.push_str(&around.at(Some(row - 1)));
        let px = sheet.row_heights.get(&row.to_string()).copied();
        let own = sheet.own_heights.get(&row).copied().filter(|h| px.is_none() && *h > DEFAULT_ROW_PX);
        let rstyle = styles.row_style(px.or(own).unwrap_or(DEFAULT_ROW_PX), px.is_none() && (own.is_some() || big.contains(&row)), up.row_breaks.contains(&(row - 1)));
        let shows = |r: u32| (filtered.contains(&r), hidden.contains(&r));
        let vis = match shows(row) {
            (true, _) => " table:visibility=\"filter\"",
            (_, true) => " table:visibility=\"collapse\"",
            _ => "",
        };
        match by_row.get(&row) {
            None => {
                // A run of empty rows of the same height and visibility.
                let mut run = 1;
                // Longer ones are read as the rest of the sheet.
                while row + run <= nrows
                    && (px.is_none() || run < 64)
                    && !by_row.contains_key(&(row + run))
                    && sheet.row_heights.get(&(row + run).to_string()).copied() == px
                    && shows(row + run) == shows(row)
                    && !cuts.contains(&(row + run))
                    && own.is_none()
                    && !sheet.own_heights.get(&(row + run)).is_some_and(|h| *h > DEFAULT_ROW_PX)
                {
                    run += 1;
                }
                let rep = if run > 1 { format!(" table:number-rows-repeated=\"{run}\"") } else { String::new() };
                let mut line = Line::default();
                gap(&mut line, row, 0, ncols, styles);
                s.push_str(&format!("<table:table-row table:style-name=\"{rstyle}\"{rep}{vis}>{}</table:table-row>", line.done()));
                row += run;
            }
            Some(cols) => {
                s.push_str(&format!("<table:table-row table:style-name=\"{rstyle}\"{vis}>"));
                let mut col = 0;
                let mut line = Line::default();
                for &cc in cols {
                    gap(&mut line, row, col, cc, styles);
                    let key = ref_name(Pos { row, col: cc });
                    let raw = sheet.cells.get(&key).map(String::as_str).unwrap_or("");
                    let mut fmt = sheet.look(&key).cloned().unwrap_or_default();
                    if fmt.num.is_none() {
                        fmt.num = implied_format(raw);
                    }
                    let style = if fmt.is_empty() { col_look(cc).map(|_| "Default".to_string()) } else { Some(styles.cell_style(&fmt)) };
                    let (raw, array) = written(sheet, forms.0, forms.1, &key, raw, values, &filled);
                    let mut xml = cell_xml(&raw, values.get(&key), style.as_deref(), fmt.num.as_ref());
                    if let (Some(l), Some(at)) = (sheet.letters(&key), xml.find("<text:p>")) {
                        let own = styles.font.clone();
                        let list = &mut styles.letters;
                        let paras = crate::rich::ods(&l, &setup::Letters::of(&fmt), &own, &mut |css| {
                            let i = list.iter().position(|x| x == css).unwrap_or_else(|| {
                                list.push(css.into());
                                list.len() - 1
                            });
                            format!("T{}", i + 1)
                        });
                        xml = format!("{}{paras}</table:table-cell>", &xml[..at]);
                    }
                    if let Some((r, c)) = array {
                        xml = xml.replacen("<table:table-cell", &format!("<table:table-cell table:number-matrix-columns-spanned=\"{c}\" table:number-matrix-rows-spanned=\"{r}\""), 1);
                    }
                    let here = Pos { row, col: cc };
                    let check = mark(here);
                    if !check.is_empty() {
                        xml = xml.replacen("<table:table-cell", &format!("<table:table-cell{check}"), 1);
                    }
                    xml = with_extras(xml, sheet.extras.notes.get(&key), sheet.extras.link(here).filter(|l| l.from == l.to || !raw.is_empty()), sheet.extras.drawn.get(&key));
                    if let Some((a, b)) = merged.get(&row).and_then(|m| m.iter().find(|(a, b)| (a.col..=b.col).contains(&cc))) {
                        xml = if (a.row, a.col) == (row, cc) {
                            xml.replacen("<table:table-cell", &format!("<table:table-cell table:number-columns-spanned=\"{}\" table:number-rows-spanned=\"{}\"", b.col - a.col + 1, b.row - a.row + 1), 1)
                        } else {
                            xml.replacen("<table:table-cell", "<table:covered-table-cell", 1).replace("</table:table-cell>", "</table:covered-table-cell>")
                        };
                    }
                    if xml.starts_with("<table:table-cell") && xml.ends_with("/>") && !xml.contains("-spanned=") {
                        line.empty(xml, 1);
                    } else {
                        line.full(&xml);
                    }
                    col = cc + 1;
                }
                gap(&mut line, row, col, ncols, styles);
                s.push_str(&line.done());
                s.push_str("</table:table-row>");
                row += 1;
            }
        }
    }
    if sheet.hidden_rest.is_some() && nrows < MAX_ROWS {
        let mut line = Line::default();
        gap(&mut line, nrows + 1, 0, ncols, styles);
        s.push_str(&format!("<table:table-row table:style-name=\"{}\" table:number-rows-repeated=\"{}\" table:visibility=\"collapse\">{}</table:table-row>", styles.row_style(DEFAULT_ROW_PX, true, false), MAX_ROWS - nrows, line.done()));
    }
    s.push_str(&around.at(None));
    s.push_str(&rules::ods::write(sheet, &mut |d| styles.dress(d)));
    s.push_str("</table:table>");
    s
}

fn settings_xml(wb: &Workbook) -> String {
    let item = |name: &str, ty: &str, v: &str| format!("<config:config-item config:name=\"{name}\" config:type=\"{ty}\">{}</config:config-item>", xml_escape(v));
    let mut tables = String::new();
    for sheet in &wb.sheets {
        let (fr, fc) = (sheet.freeze.rows, sheet.freeze.cols);
        tables.push_str(&format!("<config:config-item-map-entry config:name=\"{}\">", xml_escape(&sheet.name)));
        let view = &sheet.setup;
        tables.push_str(&item("ShowGrid", "boolean", if view.no_grid { "false" } else { "true" }));
        tables.push_str(&item("HasColumnRowHeaders", "boolean", if view.no_heads { "false" } else { "true" }));
        if let Some(z) = view.zoom {
            tables.push_str(&item("ZoomType", "short", "0"));
            tables.push_str(&item("ZoomValue", "int", &z.to_string()));
        }
        if fc > 0 {
            tables.push_str(&item("HorizontalSplitMode", "short", "2"));
            tables.push_str(&item("HorizontalSplitPosition", "int", &fc.to_string()));
            tables.push_str(&item("PositionLeft", "int", "0"));
            tables.push_str(&item("PositionRight", "int", &fc.to_string()));
        }
        if fr > 0 {
            tables.push_str(&item("VerticalSplitMode", "short", "2"));
            tables.push_str(&item("VerticalSplitPosition", "int", &fr.to_string()));
            tables.push_str(&item("PositionTop", "int", "0"));
            tables.push_str(&item("PositionBottom", "int", &fr.to_string()));
        }
        if fr > 0 || fc > 0 {
            tables.push_str(&item("ActiveSplitRange", "short", if fr > 0 { "2" } else { "3" }));
        }
        tables.push_str("</config:config-item-map-entry>");
    }
    let active = wb.sheets.get(wb.active).map(|s| s.name.clone()).unwrap_or_default();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-settings xmlns:office=\"{NS_OFFICE}\" xmlns:config=\"{NS_CONFIG}\" office:version=\"1.2\"><office:settings>\
         <config:config-item-set config:name=\"ooo:view-settings\"><config:config-item-map-indexed config:name=\"Views\"><config:config-item-map-entry>{}\
         <config:config-item-map-named config:name=\"Tables\">{tables}</config:config-item-map-named>{}{}</config:config-item-map-entry></config:config-item-map-indexed></config:config-item-set>\
         </office:settings></office:document-settings>",
        item("ViewId", "string", "view1"),
        item("ActiveTable", "string", &active),
        // LibreOffice has one for all sheets.
        item("HasColumnRowHeaders", "boolean", if wb.sheets.iter().all(|s| s.setup.no_heads) { "false" } else { "true" })
    )
}

/* ── import ─────────────────────────────────────────────────── */

/// How many rows of one long run that does not show are noted.
const MAX_RUN: u32 = 4096;

fn length_px(v: &str) -> Option<u32> {
    let v = v.trim();
    let (num, unit) = v.split_at(v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len()));
    let n: f64 = num.trim().parse().ok()?;
    let px = match unit {
        "in" => n * 96.0,
        "cm" => n * 96.0 / 2.54,
        "mm" => n * 96.0 / 25.4,
        "pt" => n * 96.0 / 72.0,
        "pc" => n * 16.0,
        "px" | "" => n,
        _ => return None,
    };
    Some(px.round().max(1.0) as u32)
}

fn border_style(v: &str) -> Option<String> {
    let v = v.trim();
    if v.is_empty() || v == "none" || v.starts_with("0pt") || v.contains("hidden") {
        return None;
    }
    let width = v.split_whitespace().next().and_then(length_px_f).unwrap_or(1.0);
    let color = v.split_whitespace().find(|p| p.starts_with('#')).and_then(clean_color);
    Some(border_side(if v.contains("dashed") || v.contains("dotted") {
        "dashed"
    } else if width >= 2.4 {
        "thick"
    } else if width >= 1.4 {
        "medium"
    } else {
        "thin"
    }, color))
}

/// A border width in points.
fn length_px_f(v: &str) -> Option<f64> {
    let (num, unit) = v.split_at(v.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(v.len()));
    let n: f64 = num.parse().ok()?;
    Some(match unit {
        "pt" => n,
        "in" => n * 72.0,
        "cm" => n * 72.0 / 2.54,
        "mm" => n * 72.0 / 25.4,
        "px" => n * 0.75,
        _ => n,
    })
}

/// A format code as data styles: one for each section, the last with the conditions of the
/// others.
fn code_xml(name: &str, code: &str, symbol: Option<&str>) -> String {
    let (mut all, text) = numfmt::sections(code);
    let explicit = |s: &Section| s.cond.map(|c| (c.0, c.1));
    // A lone condition: `General` for what it does not take.
    if all.len() == 1 && all[0].cond.is_some() {
        all.push(Section { toks: vec![Tok::General], ..Section::default() });
    }
    let n = all.len();
    let plain = text.as_ref().is_none_or(|t| t.toks == [Tok::At] && t.color.is_none());
    let mut conds: Vec<(Op, f64)> = Vec::new();
    match n {
        0 | 1 => {}
        2 => conds.push(explicit(&all[0]).unwrap_or((Op::MoreEq, 0.0))),
        _ => {
            conds.push(explicit(&all[0]).unwrap_or((Op::More, 0.0)));
            conds.push(explicit(&all[1]).unwrap_or((Op::Less, 0.0)));
        }
    }
    let main = match text {
        Some(t) if !plain || n == 0 => {
            if n == 1 {
                // One section for every number: twice, the second with the sign.
                let mut minus = all[0].clone();
                minus.toks.insert(0, Tok::Lit("-".into()));
                all.push(minus);
                conds.push((Op::MoreEq, 0.0));
            }
            conds.push(match n {
                0 => return section_xml(name, &t, "text", symbol, ""),
                1 | 2 => (Op::Less, 0.0),
                _ => (Op::Equal, 0.0),
            });
            (t, "text")
        }
        _ => match all.pop() {
            Some(s) => (s, "number"),
            None => return String::new(),
        },
    };
    let mut out = String::new();
    let mut maps = String::new();
    for (i, s) in all.iter().enumerate().take(conds.len()) {
        let sub = format!("{name}P{i}");
        out.push_str(&section_xml(&sub, s, "number", symbol, ""));
        let op = match conds[i].0 {
            Op::Other => "!=",
            o => o.sign(),
        };
        maps.push_str(&format!("<style:map style:condition=\"value(){}{}\" style:apply-style-name=\"{sub}\"/>", xml_escape(op), conds[i].1));
    }
    out.push_str(&section_xml(name, &main.0, main.1, symbol, &maps));
    out
}

/// One section of a code as a data style that ends with `maps`.
fn section_xml(name: &str, s: &Section, kind: &str, symbol: Option<&str>, maps: &str) -> String {
    let t = &s.toks;
    let any = |f: fn(&Tok) -> bool| t.iter().any(f);
    let digit = |t: &Tok| matches!(t, Tok::Digit(_));
    let money = |l: &str| symbol == Some(l);
    let day = t.iter().enumerate().any(|(i, t)| matches!(t, Tok::Date { of, .. } if !matches!(of, 'h' | 's') && !s.minutes(i)));
    let element = if kind == "text" {
        "text-style"
    } else if day {
        "date-style"
    } else if s.dated() {
        "time-style"
    } else if any(|t| matches!(t, Tok::Percent)) {
        "percentage-style"
    } else if t.iter().any(|t| matches!(t, Tok::Sign(_)) || matches!(t, Tok::Lit(l) if money(l))) {
        "currency-style"
    } else {
        "number-style"
    };
    let mut body = String::new();
    let mut words = String::new();
    let flush = |body: &mut String, words: &mut String| {
        if !words.is_empty() {
            body.push_str(&format!("<number:text>{}</number:text>", xml_escape(words)));
            words.clear();
        }
    };
    // The places of the number are one element: from the first digit to the last piece of it.
    let first = if s.dated() || kind == "text" { None } else { t.iter().position(digit) };
    let exp = t.iter().position(|t| matches!(t, Tok::Exp { .. }));
    let slash = t.iter().position(|t| matches!(t, Tok::Slash)).filter(|s| exp.is_none() && first.is_some_and(|f| f < *s));
    let mut i = 0;
    while i < t.len() {
        let long = |len: usize| if len > 1 { " number:style=\"long\"" } else { "" };
        match &t[i] {
            Tok::Lit(l) if element == "currency-style" && money(l) => {
                flush(&mut body, &mut words);
                body.push_str(&format!("<number:currency-symbol>{}</number:currency-symbol>", xml_escape(l)));
            }
            Tok::Sign(l) if element == "currency-style" => {
                flush(&mut body, &mut words);
                body.push_str(&format!("<number:currency-symbol>{}</number:currency-symbol>", xml_escape(l)));
            }
            Tok::Lit(l) | Tok::Sign(l) => words.push_str(l),
            Tok::Gap(_) => words.push(' '),
            Tok::Fill(c) => {
                flush(&mut body, &mut words);
                body.push_str(&format!("<number:fill-character>{}</number:fill-character>", xml_escape(&c.to_string())));
            }
            Tok::Percent => words.push('%'),
            Tok::Half(_) => {
                flush(&mut body, &mut words);
                body.push_str("<number:am-pm/>");
            }
            Tok::At => {
                flush(&mut body, &mut words);
                body.push_str(if kind == "text" { "<number:text-content/>" } else { "<number:number number:min-integer-digits=\"1\"/>" });
            }
            Tok::General => {
                flush(&mut body, &mut words);
                body.push_str("<number:number number:min-integer-digits=\"1\"/>");
            }
            Tok::Date { of, len, .. } => {
                flush(&mut body, &mut words);
                body.push_str(&match of {
                    'y' => format!("<number:year{}/>", if *len > 2 { " number:style=\"long\"" } else { "" }),
                    'm' if s.minutes(i) => format!("<number:minutes{}/>", long(*len)),
                    'm' if *len > 2 => format!("<number:month{} number:textual=\"true\"/>", if *len > 3 { " number:style=\"long\"" } else { "" }),
                    'm' => format!("<number:month{}/>", long(*len)),
                    'd' if *len > 2 => format!("<number:day-of-week{}/>", if *len > 3 { " number:style=\"long\"" } else { "" }),
                    'd' => format!("<number:day{}/>", long(*len)),
                    'h' => format!("<number:hours{}/>", long(*len)),
                    _ => match t.get(i + 1) {
                        Some(Tok::Part(n)) => format!("<number:seconds{} number:decimal-places=\"{n}\"/>", long(*len)),
                        _ => format!("<number:seconds{}/>", long(*len)),
                    },
                });
            }
            Tok::Part(_) => {}
            Tok::Digit(_) if first.is_some_and(|f| f == i) => {
                flush(&mut body, &mut words);
                let (xml, end) = match (exp, slash) {
                    (Some(e), _) => raised_xml(t, i, e),
                    (_, Some(l)) => fraction_xml(t, i, l),
                    _ => number_xml(t, i),
                };
                body.push_str(&xml);
                i = end;
                continue;
            }
            Tok::Digit(c) => words.push(*c),
            Tok::Dot => words.push('.'),
            Tok::Comma => words.push(','),
            Tok::Slash => words.push('/'),
            Tok::Exp { .. } => words.push('E'),
        }
        i += 1;
    }
    flush(&mut body, &mut words);
    let color = s.color.map(|c| format!("<style:text-properties fo:color=\"#{c:06x}\"/>")).unwrap_or_default();
    let whole = if any(|t| matches!(t, Tok::Date { whole: true, .. })) { " number:truncate-on-overflow=\"false\"" } else { "" };
    let tongue = if s.english && any(|t| matches!(t, Tok::Date { len: 3.., .. })) { " number:language=\"en\" number:country=\"US\"" } else { "" };
    format!("<number:{element} style:name=\"{name}\"{tongue}{whole}>{color}{body}{maps}</number:{element}>")
}

/// How many places a run has, and how many of them always show a digit.
fn places(t: &[Tok]) -> (usize, usize) {
    let p: Vec<char> = t.iter().filter_map(|t| if let Tok::Digit(c) = t { Some(*c) } else { None }).collect();
    (p.len(), p.iter().position(|c| *c == '0').map_or(0, |i| p.len() - i))
}

/// The decimals of a run and how many of them always show.
fn decimal_places(t: &[Tok]) -> String {
    let p: Vec<char> = t.iter().filter_map(|t| if let Tok::Digit(c) = t { Some(*c) } else { None }).collect();
    format!(" number:decimal-places=\"{}\" number:min-decimal-places=\"{}\"", p.len(), p.iter().rposition(|c| *c == '0').map_or(0, |i| i + 1))
}

fn number_xml(t: &[Tok], from: usize) -> (String, usize) {
    let digit = |t: &Tok| matches!(t, Tok::Digit(_));
    let mut end = t.iter().rposition(digit).map_or(from, |i| i + 1);
    let dot = t[..end].iter().position(|t| matches!(t, Tok::Dot)).or_else(|| t[end..].first().filter(|t| matches!(t, Tok::Dot)).map(|_| end));
    end = end.max(dot.map_or(0, |d| d + 1));
    let mut thousands = 0;
    while matches!(t.get(end), Some(Tok::Comma)) {
        thousands += 1;
        end += 1;
    }
    let whole = &t[from..dot.unwrap_or(end)];
    let group = whole.iter().enumerate().any(|(i, x)| matches!(x, Tok::Comma) && whole[i..].iter().any(digit));
    let last = whole.iter().rposition(digit).unwrap_or(0);
    thousands += if dot.is_some() { whole[last..].iter().filter(|t| matches!(t, Tok::Comma)).count() } else { 0 };
    let mut a = decimal_places(&t[dot.unwrap_or(end)..end]);
    a.push_str(&format!(" number:min-integer-digits=\"{}\"", places(whole).1));
    if whole.iter().any(|t| matches!(t, Tok::Digit('?'))) {
        a.push_str(&format!(" number:max-blank-integer-digits=\"{}\"", places(whole).0));
    }
    if group {
        a.push_str(" number:grouping=\"true\"");
    }
    if thousands > 0 {
        a.push_str(&format!(" number:display-factor=\"1{}\"", "000".repeat(thousands)));
    }
    // Words between the digits, by how many digits come after them.
    let mut inside = String::new();
    for (i, x) in whole.iter().enumerate() {
        let w = match x {
            Tok::Lit(l) | Tok::Sign(l) => l.clone(),
            Tok::Gap(_) => " ".into(),
            _ => continue,
        };
        inside.push_str(&format!("<number:embedded-text number:position=\"{}\">{}</number:embedded-text>", places(&whole[i..]).0, xml_escape(&w)));
    }
    // Between the decimals: below zero, by how many of them come before.
    let decimals = &t[dot.unwrap_or(end)..end];
    for (i, x) in decimals.iter().enumerate() {
        if let Tok::Lit(l) | Tok::Sign(l) = x {
            inside.push_str(&format!("<number:embedded-text number:position=\"-{}\">{}</number:embedded-text>", places(&decimals[..i]).0, xml_escape(l)));
        }
    }
    let xml = if inside.is_empty() { format!("<number:number{a}/>") } else { format!("<number:number{a}>{inside}</number:number>") };
    (xml, end)
}

fn raised_xml(t: &[Tok], from: usize, exp: usize) -> (String, usize) {
    let end = t.iter().rposition(|t| matches!(t, Tok::Digit(_))).map_or(exp, |i| i.max(exp)) + 1;
    let dot = t[..exp].iter().position(|t| matches!(t, Tok::Dot)).unwrap_or(exp);
    let (many, least) = places(&t[from.min(dot)..dot]);
    let group = t[from.min(dot)..dot].iter().any(|t| matches!(t, Tok::Comma));
    let xml = format!(
        "<number:scientific-number{} number:min-integer-digits=\"{least}\" number:min-exponent-digits=\"{}\" number:exponent-interval=\"{}\" number:forced-exponent-sign=\"{}\"{}/>",
        decimal_places(&t[dot..exp]),
        places(&t[exp..]).1.max(1),
        many.max(1),
        matches!(t[exp], Tok::Exp { plus: true, .. }),
        if group { " number:grouping=\"true\"" } else { "" },
    );
    (xml, end)
}

fn fraction_xml(t: &[Tok], from: usize, slash: usize) -> (String, usize) {
    let digit = |t: &Tok| matches!(t, Tok::Digit(_));
    let top_end = t[..slash].iter().rposition(digit).map_or(from, |i| i + 1);
    let top = (from..top_end).rev().take_while(|i| digit(&t[*i])).last().unwrap_or(from);
    let mut end = slash + 1;
    let mut fixed = String::new();
    while let Some(x) = t.get(end) {
        match x {
            Tok::Lit(l) if l.len() == 1 && l.as_bytes()[0].is_ascii_digit() => fixed.push_str(l),
            Tok::Digit('0') if !fixed.is_empty() => fixed.push('0'),
            Tok::Digit(_) if fixed.is_empty() => {}
            _ => break,
        }
        end += 1;
    }
    let mut a = String::new();
    if top > from {
        a.push_str(&format!(" number:min-integer-digits=\"{}\"", places(&t[from..top]).1));
        let last = t[from..top].iter().rposition(digit).map_or(from, |i| from + i + 1);
        let between: String = t[last..top].iter().map(|t| match t { Tok::Lit(l) | Tok::Sign(l) => l.as_str(), Tok::Gap(_) => " ", _ => "" }).collect();
        if between != " " {
            a.push_str(&format!(" loext:integer-fraction-delimiter=\"{}\"", xml_escape(&between)));
        }
    }
    a.push_str(&format!(" number:min-numerator-digits=\"{}\"", top_end - top));
    if fixed.is_empty() {
        a.push_str(&format!(" number:min-denominator-digits=\"{}\"", places(&t[slash..end]).0.max(1)));
    } else {
        a.push_str(&format!(" number:denominator-value=\"{fixed}\""));
    }
    (format!("<number:fraction{a}/>"), end)
}

/// A data style as a format code, without the styles it maps to.
fn style_code(n: &Node) -> String {
    let percent = n.tag_name().name() == "percentage-style";
    let dated = matches!(n.tag_name().name(), "date-style" | "time-style");
    let mut whole = n.attribute((NS_NUMBER, "truncate-on-overflow")) == Some("false");
    let lit = |s: &str| -> String {
        let bare = |c: char| " -+():".contains(c) || (percent && c == '%') || (dated && c == '/');
        if s.chars().all(bare) { s.to_string() } else { s.split('"').map(|p| if p.is_empty() { String::new() } else { format!("\"{p}\"") }).collect::<Vec<_>>().join("\\\"") }
    };
    let mut out = String::new();
    for c in n.children().filter(|c| c.is_element()) {
        let count = |name: &str, d: usize| c.attribute((NS_NUMBER, name)).and_then(|v| v.parse::<usize>().ok()).unwrap_or(d).min(30);
        let long = c.attribute((NS_NUMBER, "style")) == Some("long");
        let textual = c.attribute((NS_NUMBER, "textual")) == Some("true");
        let text = c.text().unwrap_or("");
        let decimals = || {
            let n = count("decimal-places", 0);
            let least = count("min-decimal-places", n).min(n);
            if n == 0 { String::new() } else { format!(".{}{}", "0".repeat(least), "#".repeat(n - least)) }
        };
        let parted = |s: String, inside: &[(i32, String)]| -> String {
            s.chars().enumerate().map(|(i, c)| c.to_string() + &inside.iter().filter(|x| i > 0 && x.0 == -(i as i32)).map(|x| lit(&x.1)).collect::<String>()).collect()
        };
        let integer = |group: bool, inside: &[(i32, String)]| {
            let least = count("min-integer-digits", 1);
            let reach = inside.iter().map(|i| (i.0 + 1).max(0) as usize).max().unwrap_or(0);
            // Places that show a space where there is no digit; an extension in older files.
            let blank = c.attributes().find(|a| a.name() == "max-blank-integer-digits").and_then(|a| a.value().parse::<usize>().ok()).unwrap_or(0).min(30);
            let many = least.max(if group { 4 } else { 1 }).max(reach).max(blank);
            let mut s = String::new();
            for i in (0..many).rev() {
                s.push(if i < least { '0' } else if i < blank { '?' } else { '#' });
                if group && i == 3 {
                    s.push(',');
                }
                inside.iter().filter(|x| x.0 == i as i32).for_each(|x| s.push_str(&lit(&x.1)));
            }
            s
        };
        let mut time = |of: &str, n: usize| {
            let s = of.repeat(n);
            if std::mem::take(&mut whole) { format!("[{s}]") } else { s }
        };
        let two = if long { 2 } else { 1 };
        out.push_str(&match c.tag_name().name() {
            "text" => lit(text),
            "currency-symbol" if text.chars().count() > 1 && !text.contains(['-', ']']) => format!("[${text}]"),
            "currency-symbol" => format!("\"{}\"", if text.is_empty() { "€" } else { text }),
            "fill-character" => format!("*{}", text.chars().next().unwrap_or(' ')),
            "text-content" => "@".into(),
            "number" if n.tag_name().name() == "number-style" && c.attribute((NS_NUMBER, "decimal-places")).is_none() && count("min-integer-digits", 1) == 1 && c.attribute((NS_NUMBER, "grouping")) != Some("true") => "General".into(),
            "number" => {
                let inside: Vec<(i32, String)> = c.children().filter(|e| e.has_tag_name((NS_NUMBER, "embedded-text"))).map(|e| (e.attribute((NS_NUMBER, "position")).and_then(|p| p.parse::<i32>().ok()).unwrap_or(0).clamp(-30, 30), e.text().unwrap_or("").to_string())).collect();
                let factor = c.attribute((NS_NUMBER, "display-factor")).and_then(|f| f.parse::<f64>().ok()).filter(|f| *f >= 1000.0).map_or(0, |f| (f.log10() / 3.0).round() as usize);
                format!("{}{}{}", integer(c.attribute((NS_NUMBER, "grouping")) == Some("true"), &inside), parted(decimals(), &inside), ",".repeat(factor))
            }
            "scientific-number" => {
                let step = count("exponent-interval", 1).max(1);
                let least = count("min-integer-digits", 1);
                let int = format!("{}{}", "#".repeat(step.saturating_sub(least)), "0".repeat(least));
                format!("{int}{}E{}{}", decimals(), if c.attribute((NS_NUMBER, "forced-exponent-sign")) == Some("false") { '-' } else { '+' }, "0".repeat(count("min-exponent-digits", 2).max(1)))
            }
            "fraction" => {
                // What is between the whole number and the fraction; an extension.
                let between = c.attributes().find(|a| a.name() == "integer-fraction-delimiter").map_or(" ".into(), |a| lit(a.value()));
                let int = match c.attribute((NS_NUMBER, "min-integer-digits")) {
                    Some("0") => format!("#{between}"),
                    Some(_) => format!("{}{between}", "0".repeat(count("min-integer-digits", 1))),
                    None => String::new(),
                };
                let low = match c.attribute((NS_NUMBER, "denominator-value")) {
                    Some(v) if v.bytes().all(|b| b.is_ascii_digit()) => v.to_string(),
                    _ => "?".repeat(count("min-denominator-digits", 1).max(1)),
                };
                format!("{int}{}/{low}", "?".repeat(count("min-numerator-digits", 1).max(1)))
            }
            "year" => if long { "yyyy" } else { "yy" }.into(),
            "month" if textual => if long { "mmmm" } else { "mmm" }.into(),
            "month" => "m".repeat(two),
            "day" => "d".repeat(two),
            "day-of-week" => if long { "dddd" } else { "ddd" }.into(),
            "hours" => time("h", two),
            "minutes" => time("m", two),
            "seconds" => {
                let part = count("decimal-places", 0);
                format!("{}{}", time("s", two), if part > 0 { format!(".{}", "0".repeat(part)) } else { String::new() })
            }
            "am-pm" => "AM/PM".into(),
            _ => String::new(),
        });
    }
    let color = n.children().find(|c| c.has_tag_name((NS_STYLE, "text-properties"))).and_then(|p| p.attribute((NS_FO, "color"))).and_then(numfmt::color_name);
    let named = n.children().any(|c| c.attribute((NS_NUMBER, "textual")) == Some("true") || c.has_tag_name((NS_NUMBER, "day-of-week")));
    let tongue = if named && n.attribute((NS_NUMBER, "language")) == Some("en") { "[$-409]" } else { "" };
    format!("{tongue}{}{out}", color.map(|c| format!("[{c}]")).unwrap_or_default())
}

/// Number styles (`number:*-style`) by name, as the format model.
fn read_data_styles(root: &Node, out: &mut HashMap<String, NumFormat>) {
    let list: Vec<Node> = root.descendants().filter(|n| n.is_element() && n.tag_name().namespace() == Some(NS_NUMBER) && n.tag_name().name().ends_with("-style") && n.has_attribute((NS_STYLE, "name"))).collect();
    let codes: HashMap<&str, String> = list.iter().filter_map(|n| Some((n.attribute((NS_STYLE, "name"))?, style_code(n)))).collect();
    for n in &list {
        let Some(name) = n.attribute((NS_STYLE, "name")) else { continue };
        let own = codes.get(name).cloned().unwrap_or_default();
        // The styles for some values come first in a code.
        let maps: Vec<((Op, f64), &String)> = n
            .children()
            .filter(|c| c.has_tag_name((NS_STYLE, "map")))
            .filter_map(|m| Some((Op::read(m.attribute((NS_STYLE, "condition"))?.trim().strip_prefix("value()")?)?, codes.get(m.attribute((NS_STYLE, "apply-style-name"))?)?)))
            .collect();
        let texts = n.tag_name().name() == "text-style";
        let numbers = maps.len() + usize::from(!texts);
        let implied: &[(Op, f64)] = match numbers {
            2 => &[(Op::MoreEq, 0.0), (Op::Less, 0.0)],
            3 => &[(Op::More, 0.0), (Op::Less, 0.0), (Op::Equal, 0.0)],
            _ => &[],
        };
        let mut code = String::new();
        for (i, (c, body)) in maps.iter().enumerate().take(3) {
            if implied.get(i) != Some(c) {
                code.push_str(&format!("[{}{}]", c.0.sign(), c.1));
            }
            code.push_str(body);
            code.push(';');
        }
        code.push_str(&own);
        let automatic = n.attribute((NS_NUMBER, "automatic-order")) == Some("true") && maps.is_empty();
        let of = |name: &str| n.children().find(|c| c.has_tag_name((NS_NUMBER, name)));
        let long_year = of("year").is_some_and(|y| y.attribute((NS_NUMBER, "style")) == Some("long"));
        let worded = n.children().any(|c| c.attribute((NS_NUMBER, "textual")) == Some("true")) || of("day-of-week").is_some();
        let nf = match n.tag_name().name() {
            // The order of the language of who reads.
            "date-style" if automatic && long_year && !worded && of("month").is_some() && of("day").is_some() => NumFormat { kind: if of("hours").is_some() { "datetime" } else { "date" }.into(), ..Default::default() },
            "time-style" if code == "hh:mm:ss" => NumFormat { kind: "time".into(), ..Default::default() },
            "boolean-style" => continue,
            _ => match NumFormat::from_code(&code) {
                Some(mut nf) => {
                    if n.tag_name().name() == "currency-style" && matches!(nf.kind.as_str(), "number" | "currency") {
                        nf.kind = "currency".into();
                        if let Some(sym) = of("currency-symbol").and_then(|c| c.text()) {
                            nf.symbol = Some(sym.to_string());
                        }
                    }
                    nf
                }
                None => NumFormat { kind: "general".into(), ..Default::default() },
            },
        };
        out.insert(name.to_string(), nf);
    }
}

/// Cell styles (`style:family="table-cell"`) by name.
/// The fonts a file declares: what each name stands for.
pub(crate) fn read_faces(root: &Node, out: &mut HashMap<String, String>) {
    for n in root.descendants().filter(|n| n.has_tag_name((NS_STYLE, "font-face"))) {
        if let (Some(name), Some(f)) = (n.attribute((NS_STYLE, "name")), n.attribute((NS_SVG, "font-family")).and_then(clean_font)) {
            out.insert(name.to_string(), f);
        }
    }
}

/// The styles with only what is not the workbook's own font, and that font.
fn own_fonts(out: &mut HashMap<String, CellFormat>) -> Option<(String, f32)> {
    let d = out.get("Default").or(out.get("")).cloned().unwrap_or_default();
    let base = (d.font.clone().unwrap_or_default(), d.size.unwrap_or(LIKELY_SIZE));
    for f in out.values_mut() {
        f.size = f.size.filter(|s| *s != base.1);
        f.font = f.font.take().filter(|n| !n.eq_ignore_ascii_case(&base.0));
    }
    out.remove("");
    Some(base).filter(|b| (b.0.as_str(), b.1) != FONT)
}

/// What a file that names no size is shown with.
const LIKELY_SIZE: f32 = 10.0;

pub(crate) fn read_text_font(p: &Node, faces: &HashMap<String, String>, f: &mut CellFormat) {
    let named = p.attribute((NS_STYLE, "font-name")).map(|n| faces.get(n).cloned().or_else(|| clean_font(n)));
    if let Some(n) = named.or_else(|| p.attribute((NS_FO, "font-family")).map(clean_font)) {
        f.font = n;
    }
    if let Some(v) = p.attribute((NS_FO, "font-size")) {
        // In percent: of the style it stands on.
        f.size = match v.strip_suffix('%').and_then(|v| v.parse::<f32>().ok()) {
            Some(k) => clean_size(f.size.unwrap_or(LIKELY_SIZE) * k / 100.0),
            None => length_px_f(v).map(|v| v as f32).and_then(clean_size),
        };
    }
}

fn read_cell_styles(root: &Node, data: &HashMap<String, NumFormat>, faces: &HashMap<String, String>, out: &mut HashMap<String, CellFormat>) {
    let of_cells = |n: &Node| n.attribute((NS_STYLE, "family")) == Some("table-cell");
    // What every cell has, kept under no name.
    if let Some(p) = root.descendants().filter(|n| n.has_tag_name((NS_STYLE, "default-style")) && of_cells(n)).find_map(|d| d.children().find(|c| c.has_tag_name((NS_STYLE, "text-properties")))) {
        let mut f = CellFormat::default();
        read_text_font(&p, faces, &mut f);
        out.insert(String::new(), f);
    }
    for n in root.descendants().filter(|n| n.has_tag_name((NS_STYLE, "style"))) {
        if n.attribute((NS_STYLE, "family")) != Some("table-cell") {
            continue;
        }
        let Some(name) = n.attribute((NS_STYLE, "name")) else { continue };
        let mut f = n.attribute((NS_STYLE, "parent-style-name")).and_then(|p| out.get(p).cloned()).or_else(|| out.get("").cloned()).unwrap_or_default();
        if let Some(d) = n.attribute((NS_STYLE, "data-style-name")).and_then(|d| data.get(d)) {
            f.num = Some(d.clone()).filter(|n| n.kind != "general");
        }
        // The side is the value's, whatever is said of paragraphs.
        let by_value = n.children().any(|p| p.attribute((NS_STYLE, "text-align-source")) == Some("value-type"));
        if by_value {
            (f.align, f.indent) = (None, 0);
        }
        for p in n.children().filter(|c| c.is_element()) {
            match p.tag_name().name() {
                "table-cell-properties" => {
                    if let Some(c) = p.attribute((NS_FO, "background-color")) {
                        f.fill = clean_color(c);
                    }
                    if let Some(v) = p.attribute((NS_FO, "wrap-option")) {
                        f.wrap = v == "wrap";
                    }
                    if let Some(v) = p.attribute((NS_STYLE, "rotation-angle")) {
                        let a = v.trim_end_matches("deg").parse::<f64>().unwrap_or(0.0).rem_euclid(360.0).round() as i16;
                        f.turn = match a {
                            0..=90 => a,
                            91..=180 => a - 180,
                            181..=269 => a - 180,
                            _ => a - 360,
                        };
                    }
                    if let Some(v) = p.attribute((NS_STYLE, "direction")) {
                        f.turn = if v == "ttb" { STACKED } else if f.turn == STACKED { 0 } else { f.turn };
                    }
                    if let Some(v) = p.attribute((NS_STYLE, "cell-protect")) {
                        // `hidden-and-protected` does not show what is in it either.
                        f.unlocked = !v.contains("protected");
                        f.formula_hidden = v.contains("hidden");
                    }
                    if let Some(v) = p.attribute((NS_STYLE, "vertical-align")) {
                        f.valign = matches!(v, "top" | "middle" | "bottom").then(|| v.to_string());
                    }
                    let mut b = f.border.clone().unwrap_or_default();
                    if let Some(all) = p.attribute((NS_FO, "border")).and_then(border_style) {
                        b = Borders { top: Some(all.clone()), right: Some(all.clone()), bottom: Some(all.clone()), left: Some(all) };
                    }
                    for (side, slot) in [("border-top", &mut b.top), ("border-right", &mut b.right), ("border-bottom", &mut b.bottom), ("border-left", &mut b.left)] {
                        if let Some(v) = p.attribute((NS_FO, side)) {
                            *slot = border_style(v);
                        }
                    }
                    f.border = (!b.is_empty()).then_some(b);
                }
                "paragraph-properties" if !by_value => {
                    f.align = match p.attribute((NS_FO, "text-align")) {
                        Some("start") | Some("left") => Some("left".into()),
                        Some("center") => Some("center".into()),
                        Some("end") | Some("right") => Some("right".into()),
                        _ => f.align.clone(),
                    };
                    if let Some(v) = p.attribute((NS_FO, "margin-left")).and_then(length_px_f) {
                        f.indent = (v / f64::from(INDENT_PT)).round().clamp(0.0, 15.0) as u8;
                    }
                }
                "text-properties" => {
                    // What a style says, on or off, wins over the one it stands on.
                    if let Some(v) = p.attribute((NS_FO, "font-weight")) {
                        f.b = v == "bold";
                    }
                    if let Some(v) = p.attribute((NS_FO, "font-style")) {
                        f.i = v == "italic";
                    }
                    if let Some(v) = p.attribute((NS_STYLE, "text-underline-style")) {
                        f.u = v != "none";
                    }
                    if let Some(v) = p.attribute((NS_STYLE, "text-line-through-style")) {
                        f.s = v != "none";
                    }
                    if let Some(c) = p.attribute((NS_FO, "color")).and_then(clean_color) {
                        f.color = (c != "#000000").then_some(c);
                    }
                    read_text_font(&p, faces, &mut f);
                }
                _ => {}
            }
        }
        f.sanitize();
        out.insert(name.to_string(), f);
    }
}

fn length_styles(root: &Node, family: &str, prop: &str, attr: &str) -> HashMap<String, (u32, bool)> {
    root.descendants()
        .filter(|n| n.has_tag_name((NS_STYLE, "style")) && n.attribute((NS_STYLE, "family")) == Some(family))
        .filter_map(|n| {
            let p = n.children().find(|c| c.has_tag_name((NS_STYLE, prop)))?;
            let px = length_px(p.attribute((NS_STYLE, attr))?)?;
            let optimal = p.attribute((NS_STYLE, "use-optimal-row-height")) == Some("true");
            Some((n.attribute((NS_STYLE, "name"))?.to_string(), (px, optimal)))
        })
        .collect()
}

fn repeat(n: &Node, attr: &str) -> u32 {
    n.attribute((NS_TABLE, attr)).and_then(|v| v.parse::<u32>().ok()).unwrap_or(1).max(1)
}

/// A `.ods` cell's value in stored form, or None for an empty cell; for a formula also
/// what the file says it comes to.
fn cell_value(cell: &Node) -> (Option<String>, Option<Value>) {
    let Some(f) = cell.attribute((NS_TABLE, "formula")) else { return (plain(cell), None) };
    if cell.attribute((NS_CALCEXT, "value-type")) == Some("error") {
        // `Err:502`, in the language of who saved it.
        let text = plain(cell).unwrap_or_default();
        let kind = engine::ErrorKind::from_code(&text).or_else(|| {
            Some(match text.rsplit_once(':')?.1.trim().parse::<u16>().ok()? {
                502 | 503 | 513 | 523 => engine::ErrorKind::Num,
                522 => engine::ErrorKind::Circ,
                524 => engine::ErrorKind::Ref,
                525 => engine::ErrorKind::Name,
                532 => engine::ErrorKind::Div0,
                _ => engine::ErrorKind::Value,
            })
        });
        return (Some(from_openformula(f)), kind.map(Value::Error));
    }
    let v = plain(cell).map(|v| match engine::ErrorKind::from_code(v.trim_start_matches('\'')) {
        Some(k) => Value::Error(k),
        None => engine::parse_value(&v),
    });
    (Some(from_openformula(f)), v.filter(|v| !matches!(v, Value::Text(t) if t.starts_with("Err:"))))
}

/// The text of a paragraph.
pub(crate) fn para(p: &Node) -> String {
    let mut s = String::new();
    for d in p.descendants() {
        // How letters are said, above them.
        if d.ancestors().take_while(|a| a != p).any(|a| a.has_tag_name((NS_TEXT, "ruby-text"))) {
            continue;
        }
        if d.is_text() {
            // White space counts once, and not at the start.
            for c in d.text().unwrap_or("").chars() {
                if !matches!(c, ' ' | '\t' | '\n' | '\r') {
                    s.push(c);
                } else if !s.is_empty() && !s.ends_with([' ', '\t', '\n']) {
                    s.push(' ');
                }
            }
        } else if d.has_tag_name((NS_TEXT, "s")) {
            s.push_str(&" ".repeat(d.attribute((NS_TEXT, "c")).and_then(|c| c.parse().ok()).unwrap_or(1usize).min(MAX_CELL_VALUE_LEN)));
        } else if d.has_tag_name((NS_TEXT, "tab")) {
            s.push('\t');
        } else if d.has_tag_name((NS_TEXT, "line-break")) {
            s.push('\n');
        }
    }
    s
}

fn plain(cell: &Node) -> Option<String> {
    let text = || {
        let paras: Vec<String> = cell
            .children()
            .filter(|n| n.has_tag_name((NS_TEXT, "p")))
            .map(|p| para(&p))
            .collect();
        paras.join("\n")
    };
    match cell.attribute((NS_OFFICE, "value-type")) {
        Some("float" | "percentage" | "currency") => {
            let v = cell.attribute((NS_OFFICE, "value"))?.trim().parse::<f64>().ok()?;
            Some(engine::format_number(v))
        }
        Some("date") => {
            let v = cell.attribute((NS_OFFICE, "date-value"))?;
            Some(engine::format_number(numfmt::from_iso(v)?))
        }
        Some("time") => {
            let v = cell.attribute((NS_OFFICE, "time-value"))?;
            let sign = if v.starts_with('-') { -1.0 } else { 1.0 };
            let body = v.trim_start_matches('-').trim_start_matches("PT");
            let (h, rest) = body.split_once('H').unwrap_or(("0", body));
            let (m, rest) = rest.split_once('M').unwrap_or(("0", rest));
            let s = rest.trim_end_matches('S');
            let secs = h.parse::<f64>().unwrap_or(0.0) * 3600.0 + m.parse::<f64>().unwrap_or(0.0) * 60.0 + s.parse::<f64>().unwrap_or(0.0);
            Some(engine::format_number(sign * secs / 86_400.0))
        }
        Some("boolean") => Some(if cell.attribute((NS_OFFICE, "boolean-value")) == Some("true") { "TRUE" } else { "FALSE" }.into()),
        _ => {
            let mut t = text();
            if t.is_empty() {
                t = cell.attribute((NS_OFFICE, "string-value")).unwrap_or("").to_string();
            }
            (!t.is_empty()).then(|| text_cell(cell_text(&t)))
        }
    }
}

/// What a style says itself, with the styles it stands on: a condition leaves the rest of a
/// cell's look as it is.
fn read_dress(name: &str, styles: &HashMap<&str, Node>, data: &HashMap<String, NumFormat>, faces: &HashMap<String, String>) -> Dress {
    let mut out = Dress::default();
    let mut name = Some(name);
    for _ in 0..16 {
        let Some(n) = name.filter(|n| *n != "Default").and_then(|n| styles.get(n)) else { break };
        let mut d = Dress { num: n.attribute((NS_STYLE, "data-style-name")).and_then(|d| data.get(d)).filter(|n| n.kind != "general").cloned(), ..Default::default() };
        for p in n.children().filter(|c| c.is_element()) {
            let fo = |k: &str| p.attribute((NS_FO, k));
            let style = |k: &str| p.attribute((NS_STYLE, k));
            match p.tag_name().name() {
                "table-cell-properties" => {
                    d.fill = fo("background-color").and_then(clean_color);
                    let all = fo("border").and_then(border_style);
                    let side = |k: &str| fo(k).map_or(all.clone(), border_style);
                    let b = Borders { top: side("border-top"), right: side("border-right"), bottom: side("border-bottom"), left: side("border-left") };
                    d.border = (!b.is_empty()).then_some(b);
                }
                "text-properties" => {
                    d.b = fo("font-weight").map(|v| v == "bold");
                    d.i = fo("font-style").map(|v| v == "italic");
                    d.u = style("text-underline-style").map(|v| v != "none");
                    d.s = style("text-line-through-style").map(|v| v != "none");
                    d.color = fo("color").and_then(clean_color);
                    let mut f = CellFormat::default();
                    read_text_font(&p, faces, &mut f);
                    (d.font, d.size) = (f.font, f.size.filter(|_| !fo("font-size").is_some_and(|v| v.ends_with('%'))));
                }
                _ => {}
            }
        }
        out.under(&d);
        name = n.attribute((NS_STYLE, "parent-style-name"));
    }
    out
}

/// The cell styles of a file by name, those of `styles.xml` first.
/// Also the font of the cells that name none.
pub fn looks(content: &str, styles: Option<&str>) -> (HashMap<String, CellFormat>, (String, f32)) {
    let (mut data, mut out, mut faces) = (HashMap::new(), HashMap::new(), HashMap::new());
    for d in [styles, Some(content)].into_iter().flatten().filter_map(|t| Document::parse(t).ok()) {
        read_data_styles(&d.root_element(), &mut data);
        read_faces(&d.root_element(), &mut faces);
        read_cell_styles(&d.root_element(), &data, &faces, &mut out);
    }
    let font = own_fonts(&mut out).unwrap_or((FONT.0.into(), FONT.1));
    (out, font)
}

/// Read an `.ods` into a workbook.
pub fn import(bytes: &[u8]) -> Result<Workbook, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not an .ods archive: {e}"))?;
    let content = zip_text(&mut archive, "content.xml").ok_or("content.xml is missing")??;
    let styles_text = zip_text(&mut archive, "styles.xml").transpose()?;
    let settings_text = zip_text(&mut archive, "settings.xml").transpose()?;
    let doc = Document::parse(&content).map_err(|e| format!("bad content.xml: {e}"))?;
    let mut data: HashMap<String, NumFormat> = HashMap::new();
    let mut faces: HashMap<String, String> = HashMap::new();
    let mut cell_styles: HashMap<String, CellFormat> = HashMap::new();
    let styles_doc = styles_text.as_deref().and_then(|t| Document::parse(t).ok());
    if let Some(sd) = &styles_doc {
        read_data_styles(&sd.root_element(), &mut data);
        read_faces(&sd.root_element(), &mut faces);
        read_cell_styles(&sd.root_element(), &data, &faces, &mut cell_styles);
    }
    let root = doc.root_element();
    read_data_styles(&root, &mut data);
    read_faces(&root, &mut faces);
    read_cell_styles(&root, &data, &faces, &mut cell_styles);
    let font = own_fonts(&mut cell_styles);
    let looks: HashMap<&str, Shared<CellFormat>> = cell_styles.iter().map(|(k, f)| (k.as_str(), f.clone().into())).collect();
    // Conditions lead to styles by the name they show or the one they have.
    let mut maps = rules::ods::read_maps(&root);
    let mut names: HashMap<&str, &str> = HashMap::new();
    if let Some(sd) = &styles_doc {
        maps.extend(rules::ods::read_maps(&sd.root_element()));
        names.extend(sd.descendants().filter(|n| n.has_tag_name((NS_STYLE, "style"))).filter_map(|n| Some((n.attribute((NS_STYLE, "display-name"))?, n.attribute((NS_STYLE, "name"))?))));
    }
    // What a cell without a style of its own looks like.
    let plain = cell_styles.get("Default").filter(|f| !f.is_empty()).map(|_| "Default".to_string());
    let cell_nodes: HashMap<&str, Node> = styles_doc.iter().map(|d| d.root_element()).chain([root]).flat_map(|r| r.descendants()).filter(|n| n.has_tag_name((NS_STYLE, "style")) && n.attribute((NS_STYLE, "family")) == Some("table-cell")).filter_map(|n| Some((n.attribute((NS_STYLE, "name"))?, n))).collect();
    let dress = |name: &str| {
        let name = if cell_nodes.contains_key(name) { name } else { names.get(name).copied().unwrap_or(name) };
        read_dress(name, &cell_nodes, &data, &faces)
    };
    let settings_doc = settings_text.as_deref().and_then(|t| Document::parse(t).ok());
    let book = setup::ods::Book::read(root, styles_doc.as_ref().map(|d| d.root_element()), settings_doc.as_ref());
    let whole = font.clone().unwrap_or((FONT.0.into(), FONT.1));
    let hidden_tables: Vec<&str> = root
        .descendants()
        .filter(|n| n.has_tag_name((NS_STYLE, "style")) && n.attribute((NS_STYLE, "family")) == Some("table"))
        .filter(|n| n.children().any(|p| p.has_tag_name((NS_STYLE, "table-properties")) && p.attribute((NS_TABLE, "display")) == Some("false")))
        .filter_map(|n| n.attribute((NS_STYLE, "name")))
        .collect();
    let col_styles = length_styles(&root, "table-column", "table-column-properties", "column-width");
    let row_styles = length_styles(&root, "table-row", "table-row-properties", "row-height");

    let spreadsheet = root
        .descendants()
        .find(|n| n.has_tag_name((NS_OFFICE, "spreadsheet")))
        .ok_or("the document holds no spreadsheet")?;
    let null = spreadsheet.children().find(|n| n.has_tag_name((NS_TABLE, "calculation-settings"))).and_then(|c| c.children().find(|n| n.has_tag_name((NS_TABLE, "null-date"))));
    let counts = spreadsheet.children().find(|n| n.has_tag_name((NS_TABLE, "calculation-settings")));
    let round = counts.and_then(|c| c.children().find(|n| n.has_tag_name((NS_TABLE, "iteration")) && n.attribute((NS_TABLE, "status")) == Some("enable"))).map(|n| {
        let number = |k: &str, or: f64| n.attribute((NS_TABLE, k)).and_then(|v| v.parse::<f64>().ok()).unwrap_or(or);
        crate::eval::Round { times: number("steps", 100.0).clamp(1.0, 32_767.0) as u32, change: number("maximum-difference", 0.001), ..Default::default() }
    });
    let as_shown = counts.and_then(|c| c.attribute((NS_TABLE, "precision-as-shown"))) == Some("true");
    let date1904 = null.and_then(|n| n.attribute((NS_TABLE, "date-value"))) == Some("1904-01-01");
    numfmt::since_1904(date1904);
    let mut wb = Workbook { sheets: Vec::new(), date1904, round, as_shown, apart: true, font, plain: cell_styles.get("Default").filter(|f| !f.is_empty()).cloned(), guard: setup::ods::guard(&spreadsheet, "structure-protected"), ..Default::default() };
    let checks = extras::ods::read_checks(&spreadsheet);
    let mut room = Room::default();
    let mut empty_formats = 0usize;
    for table in spreadsheet.children().filter(|n| n.has_tag_name((NS_TABLE, "table")) && !n.attribute((NS_TABLE, "name")).is_some_and(outside)).take(crate::workbook::MAX_SHEETS) {
        let mut sheet = Sheet::named(table.attribute((NS_TABLE, "name")).unwrap_or("Sheet"));
        sheet.hidden = table.attribute((NS_TABLE, "style-name")).is_some_and(|s| hidden_tables.contains(&s));
        sheet.rules = rules::ods::read(&table, &dress);
        let name = sheet.name.clone();
        sheet.setup = book.sheet(&table, &name);
        let (mut held_cols, mut held_rows) = (setup::ods::Held::default(), setup::ods::Held::default());
        let mut mapped = rules::ods::Mapped::default();
        let mut checked = extras::ods::Checked::default();
        let mut arrays: Vec<(Pos, u32, u32)> = Vec::new();
        let mut col = 0u32;
        let mut col_defaults: Vec<Option<String>> = Vec::new();
        for c in table.descendants().filter(|n| n.has_tag_name((NS_TABLE, "table-column"))) {
            let rep = repeat(&c, "number-columns-repeated").min(MAX_COLS + 1 - col.min(MAX_COLS));
            let width = c.attribute((NS_TABLE, "style-name")).and_then(|s| col_styles.get(s)).map(|w| w.0);
            let default = c.attribute((NS_TABLE, "default-cell-style-name")).filter(|s| *s != "Default").map(str::to_string).or_else(|| plain.clone());
            let gone = matches!(c.attribute((NS_TABLE, "visibility")), Some("collapse" | "filter"));
            if col < MAX_COLS {
                held_cols.add(&c, col, (col + rep - 1).min(MAX_COLS - 1));
                if book.breaks(&c) {
                    sheet.setup.col_breaks.extend(col.max(1)..(col + rep).min(MAX_COLS));
                }
            }
            for i in 0..rep {
                if col + i < MAX_COLS {
                    if gone {
                        sheet.hidden_cols.insert(col + i);
                    }
                    if let Some(w) = width {
                        if w != DEFAULT_COL_PX {
                            sheet.col_widths.insert((col + i).to_string(), w);
                        }
                    }
                    col_defaults.push(default.clone());
                }
            }
            col = col.saturating_add(rep);
            if col >= MAX_COLS {
                break;
            }
        }
        let mut row = 1u32;
        // Where the rows that are hidden to the end begin.
        let mut rest = None;
        for r in table.descendants().filter(|n| n.has_tag_name((NS_TABLE, "table-row"))) {
            let reps = repeat(&r, "number-rows-repeated");
            let height = r.attribute((NS_TABLE, "style-name")).and_then(|s| row_styles.get(s)).copied();
            let gone = matches!(r.attribute((NS_TABLE, "visibility")), Some("collapse" | "filter"));
            if !gone {
                rest = None;
            } else if row <= MAX_ROWS {
                rest = rest.or(Some(row));
                // A run to the end is not told row by row.
                let end = row.saturating_add(reps - 1);
                if end < MAX_ROWS {
                    sheet.hidden_rows.extend(row..=end);
                    if r.attribute((NS_TABLE, "visibility")) == Some("filter") {
                        sheet.sifted.extend(row..=end);
                    }
                }
            }
            if row <= MAX_ROWS {
                held_rows.add(&r, row - 1, (row - 1).saturating_add(reps - 1).min(MAX_ROWS - 1));
                if book.breaks(&r) {
                    sheet.setup.row_breaks.extend((row - 1).max(1)..(row - 1).saturating_add(reps.min(MAX_RUN)).min(MAX_ROWS));
                }
            }
            let row_default = r.attribute((NS_TABLE, "default-cell-style-name"));
            // The row's cells once: (col, value, style).
            let mut cells: Vec<(u32, (Option<String>, Option<Value>), Option<&str>)> = Vec::new();
            // The last style asked for, and whether it changes nothing.
            let mut looked: Option<(&str, bool)> = None;
            // The cells with letters of their own.
            let mut lettered: Vec<(std::ops::Range<u32>, Node)> = Vec::new();
            let mut c = 0u32;
            for cell in r.children().filter(|n| n.has_tag_name((NS_TABLE, "table-cell")) || n.has_tag_name((NS_TABLE, "covered-table-cell"))) {
                let rep = repeat(&cell, "number-columns-repeated").min(MAX_COLS + 1 - c.min(MAX_COLS));
                let value = cell_value(&cell);
                if c < MAX_COLS && row <= MAX_ROWS {
                    let at = Pos { row, col: c };
                    if cell.has_children() {
                        if value.0.is_some() && cell.children().any(|p| p.has_tag_name((NS_TEXT, "p")) && p.descendants().any(|s| s.has_tag_name((NS_TEXT, "span")))) {
                            lettered.push((c..c + rep, cell));
                        }
                        extras::ods::read_cell(&cell, at, &mut sheet.extras);
                    }
                    if let Some(n) = cell.attribute((NS_TABLE, "content-validation-name")).filter(|_| !checks.is_empty()) {
                        checked.add(n, at, Pos { row: (row - 1).saturating_add(reps).min(MAX_ROWS), col: (c + rep - 1).min(MAX_COLS - 1) });
                    }
                }
                let span = |name: &str| repeat(&cell, name);
                let (across, down) = (span("number-columns-spanned"), span("number-rows-spanned"));
                if cell.has_attribute((NS_TABLE, "number-matrix-columns-spanned")) && c < MAX_COLS && row <= MAX_ROWS {
                    arrays.push((Pos { row, col: c }, span("number-matrix-rows-spanned"), span("number-matrix-columns-spanned")));
                }
                if (across > 1 || down > 1) && c < MAX_COLS && row <= MAX_ROWS {
                    sheet.merge(Pos { row, col: c }, Pos { row: row.saturating_add(down - 1), col: c.saturating_add(across - 1) });
                }
                let own = cell.attribute((NS_TABLE, "style-name")).or(row_default);
                let given = |c: u32| own.or_else(|| col_defaults.get(c as usize)?.as_deref());
                let style = given(c);
                if let Some((name, _)) = style.filter(|_| !maps.is_empty() && sheet.rules.is_empty() && row <= MAX_ROWS && c < MAX_COLS).and_then(|s| maps.get_key_value(s)) {
                    mapped.add(*name, Pos { row, col: c }, Pos { row: (row - 1).saturating_add(reps).min(MAX_ROWS), col: (c + rep - 1).min(MAX_COLS - 1) });
                }
                for i in c..c.saturating_add(rep).min(MAX_COLS) {
                    // Cells that only stand for several have each its column's.
                    let style = if i == c { style } else { given(i) };
                    // An empty cell that looks like any other is nothing.
                    if let (None, Some(s)) = (&value.0, style) {
                        let bare = match looked {
                            Some((n, bare)) if n == s => bare,
                            _ => cell_styles.get(s).is_none_or(CellFormat::is_empty),
                        };
                        looked = Some((s, bare));
                        if bare {
                            continue;
                        }
                    }
                    if value.0.is_some() || style.is_some() {
                        cells.push((i, value.clone(), style));
                    } else if own.is_none() && i as usize >= col_defaults.len() {
                        break;
                    }
                }
                c = c.saturating_add(rep);
                if c >= MAX_COLS {
                    break;
                }
            }
            // A long run of empty rows is not listed by its cells.
            let bare = || Under::spans(cells.iter().filter(|x| x.1 .0.is_none()).filter_map(|(c, _, s)| Some((*c, cell_styles.get((*s)?)?))));
            let long = reps > 64 && cells.iter().all(|x| x.1 .0.is_none());
            if long && row <= MAX_ROWS {
                let l = bare();
                if !l.is_empty() {
                    sheet.under.rows.insert(row, (row.saturating_add(reps - 1).min(MAX_ROWS), l));
                }
            }
            let stamp = if long { 0 } else { reps };
            let mut spans = None;
            for i in 0..stamp {
                let this = row + i;
                if this > MAX_ROWS || room.is_full() && empty_formats >= MAX_EMPTY_FORMATS {
                    break;
                }
                let full = empty_formats >= MAX_EMPTY_FORMATS;
                if full {
                    let l = spans.get_or_insert_with(bare);
                    if !l.is_empty() {
                        sheet.under.rows.insert(this, (this, l.clone()));
                    }
                }
                match height {
                    Some((h, false)) if h != DEFAULT_ROW_PX && reps <= 64 => drop(sheet.row_heights.insert(this.to_string(), h)),
                    Some((h, true)) if reps <= 64 => drop(sheet.own_heights.insert(this, h)),
                    _ => {}
                }
                for (cc, (value, known), style) in cells.iter().filter(|x| !full || x.1 .0.is_some()) {
                    let key = ref_name(Pos { row: this, col: *cc });
                    if let Some(f) = style.and_then(|s| looks.get(s)) {
                        if !f.is_empty() && (value.is_some() || !full) {
                            if value.is_none() {
                                empty_formats += 1;
                            }
                            sheet.formats.insert(key.clone(), f.clone());
                        }
                    }
                    if let Some(v) = value {
                        if room.take(v) {
                            if let Some(k) = known {
                                sheet.kept.1 = true;
                                sheet.kept.0.insert(key.clone(), Kept { raw: v.clone(), value: k.clone(), seen: None });
                            }
                            sheet.cells.insert(key.clone(), v.clone());
                            if let Some(n) = lettered.iter().find(|l| l.0.contains(cc)) {
                                let look = sheet.look(&key).map(setup::Letters::of).unwrap_or_default();
                                let runs = book.runs(&n.1, &look, &whole);
                                sheet.enrich(&key, look, runs);
                            }
                        }
                    }
                }
            }
            row = row.saturating_add(reps);
            if row > MAX_ROWS {
                break;
            }
        }
        (sheet.setup.cols, sheet.setup.each_cols) = held_cols.done();
        (sheet.setup.rows, sheet.setup.each_rows) = held_rows.done();
        // Rows that are not in the file look as the columns say.
        sheet.under.after = row - 1;
        if let Some(from) = rest.filter(|_| row > MAX_ROWS) {
            sheet.hide_rest(from);
        }
        if row <= MAX_ROWS {
            sheet.under.cols = Under::spans(col_defaults.iter().enumerate().filter_map(|(c, s)| Some((c as u32, cell_styles.get(s.as_deref()?)?))));
        }
        sheet.arrayed(arrays);
        sheet.extras.checks = checked.list(&checks);
        sheet.extras.sparks = extras::sparks::read_ods(&table, &sheet.name);
        if sheet.rules.is_empty() {
            sheet.rules = mapped.rules(&maps, &dress);
        }
        sheet.fit();
        wb.sheets.push(sheet);
    }
    if wb.sheets.is_empty() {
        wb.sheets.push(Sheet::default());
    }
    for t in spreadsheet.children().filter(|n| n.has_tag_name((NS_TABLE, "table")) && n.attribute((NS_TABLE, "name")).is_some_and(outside)) {
        wb.outside.read_ods(&t, self::plain);
    }
    // Names, of the whole workbook and of one sheet.
    for list in spreadsheet.descendants().filter(|n| n.has_tag_name((NS_TABLE, "named-expressions"))) {
        let sheet = list.parent().filter(|p| p.has_tag_name((NS_TABLE, "table"))).and_then(|p| p.attribute((NS_TABLE, "name"))).map(str::to_string);
        for n in list.children().filter(|n| n.is_element()) {
            let body = match n.tag_name().name() {
                "named-range" => n.attribute((NS_TABLE, "cell-range-address")).map(|a| from_openformula(&format!("[{a}]"))),
                "named-expression" => n.attribute((NS_TABLE, "expression")).map(from_openformula),
                _ => None,
            };
            if let (Some(name), Some(b)) = (n.attribute((NS_TABLE, "name")), body) {
                // Where its references are written from.
                let base = n.attribute((NS_TABLE, "base-cell-address")).and_then(|a| parse_ref(&split_ref_part(a).1));
                wb.names.push(Name { base: base.unwrap_or(Pos { row: 1, col: 0 }), ..Name::new(name, sheet.clone(), b[1..].to_string()) });
            }
        }
    }
    // The autofilter, from the database ranges with filter buttons.
    for dr in spreadsheet.descendants().filter(|n| n.has_tag_name((NS_TABLE, "database-range"))) {
        let Some(addr) = dr.attribute((NS_TABLE, "target-range-address")) else { continue };
        // One with a name is known by it in formulas.
        if let Some(name) = dr.attribute((NS_TABLE, "name")).filter(|n| !n.starts_with("__") && !wb.names.iter().any(|w| w.name.eq_ignore_ascii_case(n))) {
            // Always these cells, also where it is written without `$`.
            let body = from_openformula(&format!("[{addr}]"));
            let fixed: Vec<engine::Piece> = engine::formula_pieces(&body[1..])
                .into_iter()
                .map(|p| match p {
                    engine::Piece::Ref { sheet, word } => engine::Piece::Ref { sheet, word: engine::fixed(&word) },
                    p => p,
                })
                .collect();
            wb.names.push(Name::new(name, None, engine::join_pieces(&fixed)));
        }
        if dr.attribute((NS_TABLE, "display-filter-buttons")) != Some("true") {
            continue;
        }
        let (start, end) = addr.split_once(':').unwrap_or((addr, addr));
        let (sheet_name, a) = split_ref_part(start);
        let (_, b) = split_ref_part(end);
        let Some(si) = sheet_name.and_then(|n| wb.sheets.iter().position(|s| s.name == n)) else { continue };
        let Some((pa, _)) = parse_range(&format!("{a}:{b}"), MAX_ROWS) else { continue };
        let mut filter = Filter { range: format!("{}:{}", a.replace('$', ""), b.replace('$', "")), columns: BTreeMap::new() };
        for fc in dr.descendants().filter(|n| n.has_tag_name((NS_TABLE, "filter-condition"))) {
            let Some(field) = fc.attribute((NS_TABLE, "field-number")).and_then(|v| v.parse::<u32>().ok()) else { continue };
            let letter = col_name(pa.col + field);
            let items: Vec<String> = fc
                .children()
                .filter(|n| n.has_tag_name((NS_TABLE, "filter-set-item")))
                .filter_map(|n| n.attribute((NS_TABLE, "value")).map(str::to_string))
                .collect();
            let op = fc.attribute((NS_TABLE, "operator")).unwrap_or("=");
            let val = fc.attribute((NS_TABLE, "value")).unwrap_or("").to_string();
            let by_color = fc.attributes().any(|a| a.name() == "data-type" && a.value().ends_with("-color"));
            let entry = if by_color {
                // The rows it hides are in the file.
                FilterCol::default()
            } else if !items.is_empty() {
                FilterCol { values: Some(items), ..Default::default() }
            } else if op == "=" {
                FilterCol { values: Some(vec![val]), ..Default::default() }
            } else if let Some(sym) = match op {
                "!=" => Some("<>"),
                "<" | ">" | "<=" | ">=" => Some(op),
                _ => None,
            } {
                FilterCol { condition: Some(format!("{sym}{val}")), ..Default::default() }
            } else {
                FilterCol::default()
            };
            // Of two conditions one is enough, or both have to be met.
            let any = fc.parent().is_some_and(|p| p.has_tag_name((NS_TABLE, "filter-or")));
            let same = fc.parent().is_some_and(|p| p.children().filter(|c| c.is_element()).all(|c| c.attribute((NS_TABLE, "field-number")) == fc.attribute((NS_TABLE, "field-number"))));
            let had = filter.columns.get(&letter).cloned();
            let equals = |c: &FilterCol| c.condition.clone().or_else(|| c.values.as_ref().filter(|v| v.len() == 1).map(|v| format!("={}", v[0])));
            let entry = match had {
                _ if any && !same => FilterCol::default(),
                None => entry,
                Some(h) => match (h.values.as_ref(), entry.values.as_ref()) {
                    (Some(a), Some(b)) if any => FilterCol { values: Some(a.iter().chain(b).cloned().collect()), ..Default::default() },
                    _ => match (equals(&h), equals(&entry)) {
                        (first @ Some(_), Some(s)) if h.second.is_none() => FilterCol { values: None, condition: first, second: Some((!any, s)) },
                        // More than is known here: the rows it hides are in the file.
                        _ => FilterCol::default(),
                    },
                },
            };
            filter.columns.insert(letter, entry);
        }
        wb.sheets[si].filter = Some(filter);
        crate::workbook::read_filter(&mut wb.sheets[si]);
    }
    // Frozen panes and the active sheet, from settings.xml.
    if let Some(sd) = &settings_doc {
        let item = |n: &Node, name: &str| -> Option<String> {
            n.children()
                .find(|c| c.has_tag_name((NS_CONFIG, "config-item")) && c.attribute((NS_CONFIG, "name")) == Some(name))
                .and_then(|c| c.text())
                .map(str::to_string)
        };
        for entry in sd.descendants().filter(|n| n.has_tag_name((NS_CONFIG, "config-item-map-entry"))) {
            if let Some(active) = item(&entry, "ActiveTable") {
                if let Some(i) = wb.sheets.iter().position(|s| s.name == active) {
                    wb.active = i;
                }
            }
            let Some(name) = entry.attribute((NS_CONFIG, "name")) else { continue };
            let Some(si) = wb.sheets.iter().position(|s| s.name == name) else { continue };
            if item(&entry, "HorizontalSplitMode").as_deref() == Some("2") {
                wb.sheets[si].freeze.cols = item(&entry, "HorizontalSplitPosition").and_then(|v| v.parse().ok()).unwrap_or(0);
            }
            if item(&entry, "VerticalSplitMode").as_deref() == Some("2") {
                wb.sheets[si].freeze.rows = item(&entry, "VerticalSplitPosition").and_then(|v| v.parse().ok()).unwrap_or(0);
            }
        }
    }
    wb.sanitize_lenient();
    wb.from_file(true);
    wb.meet_filters();
    Ok(wb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbook::Freeze;

    #[test]
    fn areas_of_sheets_that_are_gone() {
        assert_eq!(engine::rename_sheet_in_formula("=SUM(Old!A1:B2,Old!C1,New!A1:A2)", "old", None), "=SUM(#REF!,#REF!,New!A1:A2)");
        assert_eq!(from_openformula("of:=SUM([$#REF!.A1:.B2];[.#REF!#REF!];[$New.A1:.A2])"), "=SUM(#REF!,#REF!,New!A1:A2)");
    }

    #[test]
    fn names_and_tables_go_to_the_other_format() {
        let mut wb = Workbook::default();
        let s = &mut wb.sheets[0];
        s.name = "It's".into();
        for (k, v) in [("A1", "n"), ("A2", "2"), ("A3", "3"), ("B1", "=Rate*A2"), ("B2", "=SUM(Sales[n])"), ("B3", "=SUM(Sales)+Low")] {
            s.cells.insert(k.into(), v.into());
        }
        wb.names = vec![Name::new("Rate", None, "10".into()), Name::new("Low", Some("It's".into()), "MIN('It''s'!$A$2:$A$3)".into()), Name::new("Cells", None, "'It''s'!$A$2:$A$3".into())];
        let at = |row, col| Pos { row, col };
        wb.tables = vec![crate::eval::Table { name: "Sales".into(), sheet: "It's".into(), area: (at(1, 0), at(3, 0)), head: true, total: false, filtered: false, columns: vec!["n".into()], style: None }];
        let values = wb.evaluate();
        assert_eq!(values[0]["B3"], Value::Number(7.0));
        let back = import(&export(&wb).unwrap()).unwrap();
        assert_eq!((back.names.len(), back.names.last().map(|n| (n.name.as_str(), n.body.as_str()))), (4, Some(("Sales", "'It''s'!$A$1:$A$3"))));
        assert_eq!(back.sheets[0].cells["B2"], "=SUM($A$2:$A$3)");
        assert_eq!(back.evaluate(), values);
        let xlsx = crate::xlsx::import(&crate::xlsx::export(&back).unwrap()).unwrap();
        assert_eq!((xlsx.names.len(), xlsx.evaluate()), (4, values));
    }

    #[test]
    fn spaces_stay_as_they_are() {
        assert_eq!(spaced(" a  b c "), "<text:s/>a <text:s/>b c<text:s/>");
        assert_eq!(spaced("a\t b"), "a<text:tab/><text:s/>b");
        let mut wb = Workbook::default();
        for (k, v) in [("A1", "' = not a formula"), ("A2", "two  words \n   and\ta tab"), ("A3", "x")] {
            wb.sheets[0].cells.insert(k.into(), v.into());
        }
        let back = import(&export(&wb).unwrap()).unwrap();
        assert_eq!(back.sheets[0].cells, wb.sheets[0].cells);
    }

    #[test]
    fn openformula_both_ways() {
        assert_eq!(to_openformula("=SOMMA(A1:A3;2)+B1"), "of:=SUM([.A1:.A3];2)+[.B1]");
        assert_eq!(to_openformula("=Data!A1+'My sheet'!B2:C3"), "of:=[$Data.A1]+[$'My sheet'.B2:.C3]");
        assert_eq!(to_openformula("=IF(A1>1,\"a,b\",0)"), "of:=IF([.A1]>1;\"a,b\";0)");
        assert_eq!(from_openformula("of:=SUM([.A1:.A3];2)+[.B1]"), "=SUM(A1:A3,2)+B1");
        assert_eq!(from_openformula("of:=[$Data.A1]+[$'My sheet'.B2:.C3]"), "=Data!A1+'My sheet'!B2:C3");
        assert_eq!(from_openformula("of:=[$'It''s'.$A$1]"), "='It''s'!$A$1");
        // Names, also those of one sheet.
        assert_eq!(from_openformula("of:=SUM('It''s'.$$Sales)+'Q'.Rate+$$Rate+'WEEKS'([.A1];2)"), "=SUM('It''s'!Sales)+Q!Rate+Rate+WEEKS(A1,2)");
        assert_eq!(to_openformula("=SUM('It''s'!Sales)+Q!Rate"), "of:=SUM('It''s'.Sales)+'Q'.Rate");
        assert_eq!(from_openformula("of:='file:///x/a.ods'#$$Rate"), "='file:///x/a.ods'#$$Rate");
        // Rows of a list, what ranges share, and several as one.
        for (odf, here) in [("of:=SUM({1;2|3;4};[.A1])", "=SUM({1,2;3,4},A1)"), ("of:=SUM([.A1:.B2]![.B1:.C3])", "=SUM(A1:B2 B1:C3)"), ("of:=SUM(([.A1:.B2]~[.B1:.C3])!([.A1]~[.B2]);1)", "=SUM((A1:B2,B1:C3) (A1,B2),1)"), ("of:=SUM([.A1]!([.B1]~[.C1])![.D1])", "=SUM(A1 (B1,C1) D1)")] {
            assert_eq!(from_openformula(odf), here);
            assert_eq!(to_openformula(here), odf);
        }
        assert_eq!(from_openformula("of:=IF([.A1]>1;\"a;b\";0)"), "=IF(A1>1,\"a;b\",0)");
    }

    #[test]
    fn a_workbook_survives_the_round_trip() {
        let mut data = Sheet::named("Data");
        for (k, v) in [("A1", "Fruit"), ("B1", "Kg"), ("A2", "apple"), ("B2", "5"), ("A3", "pear"), ("B3", "10%"), ("A4", "'007"), ("B4", "=SUM(B2:B3)"), ("C1", "45000"), ("C2", "Two\nlines")] {
            data.cells.insert(k.into(), v.into());
        }
        data.formats.insert("A1".into(), CellFormat { b: true, i: true, u: true, color: Some("#ff0000".into()), fill: Some("#ffff00".into()), align: Some("center".into()), wrap: true, border: Some(Borders { bottom: Some("thick".into()), top: Some("thin".into()), ..Default::default() }), ..Default::default() }.into());
        data.formats.insert("B2".into(), CellFormat { num: Some(NumFormat { kind: "number".into(), decimals: Some(2), thousands: true, ..Default::default() }), ..Default::default() }.into());
        data.formats.insert("C1".into(), CellFormat { num: Some(NumFormat { kind: "date".into(), ..Default::default() }), ..Default::default() }.into());
        data.col_widths.insert("1".into(), 200);
        data.row_heights.insert("2".into(), 48);
        data.freeze = Freeze { rows: 1, cols: 0 };
        data.filter = Some(Filter { range: "A1:B3".into(), columns: [("A".to_string(), FilterCol { values: Some(vec!["apple".into()]), ..Default::default() })].into_iter().collect() });
        let mut other = Sheet::named("My sheet");
        other.cells.insert("A1".into(), "=Data!B2*2".into());
        let wb = Workbook { sheets: vec![data, other], active: 1, ..Default::default() };
        let bytes = export(&wb).unwrap();
        let back = import(&bytes).unwrap();
        assert_eq!(back.sheets.len(), 2);
        assert_eq!(back.active, 1);
        let d = &back.sheets[0];
        assert_eq!(d.cells["A2"], "apple");
        assert_eq!(d.cells["B3"], "0.1");
        assert_eq!(d.formats["B3"].num.as_ref().unwrap().kind, "percent");
        assert_eq!(d.cells["A4"], "'007");
        assert_eq!(d.cells["B4"], "=SUM(B2:B3)");
        assert_eq!(d.cells["C1"], "45000");
        assert_eq!(d.cells["C2"], "Two\nlines");
        assert_eq!(d.formats["C1"].num.as_ref().unwrap().kind, "date");
        let a1 = &d.formats["A1"];
        assert!(a1.b && a1.i && a1.u && a1.wrap);
        assert_eq!(a1.color.as_deref(), Some("#ff0000"));
        assert_eq!(a1.fill.as_deref(), Some("#ffff00"));
        assert_eq!(a1.align.as_deref(), Some("center"));
        let bd = a1.border.as_ref().unwrap();
        assert_eq!((bd.top.as_deref(), bd.bottom.as_deref()), (Some("thin"), Some("thick")));
        let nf = d.formats["B2"].num.as_ref().unwrap();
        assert_eq!((nf.kind.as_str(), nf.decimals, nf.thousands), ("number", Some(2), true));
        assert_eq!(d.col_widths["1"], 200);
        assert_eq!(d.row_heights["2"], 48);
        assert_eq!(d.freeze, Freeze { rows: 1, cols: 0 });
        let f = d.filter.as_ref().unwrap();
        assert_eq!(f.range, "A1:B3");
        assert_eq!(f.columns["A"].values.as_deref(), Some(&["apple".to_string()][..]));
        assert_eq!(back.sheets[1].cells["A1"], "=Data!B2*2");
    }

    #[test]
    fn the_older_single_sheet_files_still_read() {
        let mut cells = BTreeMap::new();
        cells.insert("A1".to_string(), "Item".to_string());
        cells.insert("B2".to_string(), "=SUM(B1:B1)".to_string());
        let old = lite_compat::ods::cells_to_ods(&cells).unwrap();
        let wb = import(&old).unwrap();
        assert_eq!(wb.sheets[0].cells["A1"], "Item");
        assert_eq!(wb.sheets[0].cells["B2"], "=SUM(B1:B1)");
    }

    #[test]
    fn format_codes_go_through_the_file() {
        let codes = [
            "_($* #,##0.00_);_($* (#,##0.00);_($* \"-\"??_);_(@_)",
            "#,##0.00\\ [$€-410];[RED]-#,##0.00\\ [$€-410]",
            "[<=100]0.0;[Red]General",
            "[>=1000000]0.0,,\"M\";[>=1000]0.0,\"K\";0",
            "#,##0.00_);[Red]\\(#,##0.00\\)",
            "[$-409]mmmm\\ d\\,\\ yyyy;@",
            "\"yes\";\"yes\";\"no\"",
            "[h]:mm:ss",
            "mm:ss.0",
            "h:mm AM/PM",
            "ddd dd-mmm-yy",
            "yyyy-mm-dd",
            "000-00-0000",
            "0.00E+00",
            "##0.0E+0",
            "# ??/??",
            "# ?/16",
            "0.0##%",
            "0;-0;;@",
            "\\(@\\)",
            "#",
            "General\" pcs\"",
            "@\" kg\"",
            "#,##0.000\" \"###\" \"###",
            "0\" say \"\\\"\"hi\"",
        ];
        let mut s = Sheet::named("S");
        for (i, c) in codes.iter().enumerate() {
            s.cells.insert(format!("A{}", i + 1), "1234.5678".into());
            s.formats.insert(format!("A{}", i + 1), CellFormat { num: NumFormat::from_code(c), ..Default::default() }.into());
        }
        let wb = Workbook { sheets: vec![s], ..Default::default() };
        let back = import(&export(&wb).unwrap()).unwrap();
        for (i, c) in codes.iter().enumerate() {
            let k = format!("A{}", i + 1);
            let (a, b) = (wb.sheets[0].formats[&k].num.as_ref().unwrap(), back.sheets[0].formats.get(&k).and_then(|f| f.num.as_ref()).unwrap_or_else(|| panic!("{c}")));
            assert_eq!(OdsStyles::data_xml("n", a), OdsStyles::data_xml("n", b), "{c} as {}", b.code());
            for v in [1234.5678, -1234.5678, 0.0, 0.75, 50.0] {
                let show = |f: &NumFormat| numfmt::show(v, &f.code(), &numfmt::Words::EN);
                assert_eq!((show(a).text, show(a).color), (show(b).text, show(b).color), "{c} as {} of {v}", b.code());
            }
        }
    }

    #[test]
    fn dates_from_1904_and_parts_of_seconds() {
        let mut s = Sheet::named("S");
        for (k, v) in [("A1", "1"), ("A2", "1.5000115740740741"), ("A3", "=YEAR(A1)"), ("A4", "-0.25")] {
            s.cells.insert(k.into(), v.into());
        }
        let f = |c: &str| CellFormat { num: NumFormat::from_code(c), ..Default::default() };
        s.formats.insert("A1".into(), f("yyyy-mm-dd").into());
        s.formats.insert("A2".into(), f("yyyy-mm-dd hh:mm:ss.000").into());
        s.formats.insert("A4".into(), f("[h]:mm").into());
        let wb = Workbook { sheets: vec![s], date1904: true, ..Default::default() };
        let file = export(&wb).unwrap();
        let mut z = zip::ZipArchive::new(Cursor::new(&file[..])).unwrap();
        let text = zip_text(&mut z, "content.xml").unwrap().unwrap();
        assert!(text.contains("office:date-value=\"1904-01-02\"") && text.contains("office:date-value=\"1904-01-02T12:00:01\"") && text.contains("office:time-value=\"-PT06H00M00S\""));
        let back = import(&file).unwrap();
        assert!(back.date1904);
        assert_eq!((back.sheets[0].cells["A1"].as_str(), back.sheets[0].cells["A4"].as_str()), ("1", "-0.25"));
        assert_eq!(back.evaluate()[0]["A3"], Value::Number(1904.0));
        let again = crate::xlsx::import(&crate::xlsx::export(&wb).unwrap()).unwrap();
        assert!(again.date1904 && again.evaluate()[0]["A3"] == Value::Number(1904.0));
        numfmt::since_1904(false);
    }

    #[test]
    fn sheets_of_other_files() {
        let f = "of:=INDEX(['file:///home/a b/x.ods'#$'My Sheet'.$A$1:.$A$20];5)+[$Sheet1.A1]";
        let raw = from_openformula(f);
        assert_eq!(raw, "=INDEX('file:///home/a b/[x.ods]My Sheet'!$A$1:$A$20,5)+Sheet1!A1");
        assert_eq!(to_openformula(&raw), f);
        assert_eq!(engine::rename_sheet_in_formula(&raw, "My Sheet", Some("Z")), raw);
        assert!(outside("'file:///x.ods'#Sheet1") && !outside("It's #1"));
    }
}
