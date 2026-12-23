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
use crate::numfmt::{self, NumFormat};
use crate::workbook::{clean_color, xml_escape, zip_text, Borders, CellFormat, Filter, FilterCol, Room, Sheet, Workbook, cell_text, MAX_CELLS};
use crate::xlsx::{implied_format, text_cell, written};

pub const MIME_ODS: &str = "application/vnd.oasis.opendocument.spreadsheet";

const NS_OFFICE: &str = "urn:oasis:names:tc:opendocument:xmlns:office:1.0";
const NS_TABLE: &str = "urn:oasis:names:tc:opendocument:xmlns:table:1.0";
const NS_TEXT: &str = "urn:oasis:names:tc:opendocument:xmlns:text:1.0";
const NS_STYLE: &str = "urn:oasis:names:tc:opendocument:xmlns:style:1.0";
const NS_FO: &str = "urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0";
const NS_NUMBER: &str = "urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0";
const NS_CONFIG: &str = "urn:oasis:names:tc:opendocument:xmlns:config:1.0";

const DEFAULT_COL_PX: u32 = 110;
const DEFAULT_ROW_PX: u32 = 30;
/// Formats kept for empty styled cells (a styled block of an `.ods`).
const MAX_EMPTY_FORMATS: usize = 20_000;

/* ── OpenFormula ────────────────────────────────────────────── */

/// A stored formula as OpenFormula: `=SUM(Data!A1:A3;2)` →
/// `of:=SUM([$Data.A1:.A3];2)`.
pub fn to_openformula(raw: &str) -> String {
    let canon = engine::canonical_formula(raw.trim());
    let pieces = engine::formula_pieces(&canon);
    let mut out = String::new();
    let sheet_part = |s: &Option<String>| match s {
        Some(name) => format!("${}", quote_sheet(name)),
        None => String::new(),
    };
    let mut i = 0;
    let mut deep = 0;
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
            engine::Piece::Name { sheet, word } => out.push_str(&format!("{}!{word}", quote_sheet(sheet))),
            engine::Piece::Text(t) => out.push_str(&odf_text(t, &mut deep)),
        }
        i += 1;
    }
    let body = out.strip_prefix('=').unwrap_or(&out);
    format!("of:={body}")
}

/// Functions OpenFormula names after who made them.
const COM: &[&str] = &[
    "AGGREGATE", "BETA.DIST", "BETA.INV", "BINOM.DIST", "BINOM.INV", "CEILING", "CEILING.MATH", "CEILING.PRECISE", "CHISQ.DIST", "CHISQ.DIST.RT", "CHISQ.INV", "CHISQ.INV.RT", "CHISQ.TEST", "CONCAT", "CONFIDENCE.NORM", "CONFIDENCE.T",
    "COVARIANCE.P", "COVARIANCE.S", "EXPON.DIST", "F.DIST", "F.DIST.RT", "F.INV", "F.INV.RT", "F.TEST", "FILTER", "FLOOR", "FLOOR.MATH", "FLOOR.PRECISE", "FORECAST.LINEAR", "GAMMA.DIST", "GAMMA.INV", "HYPGEOM.DIST", "IFS", "ISO.CEILING",
    "LET", "LOGNORM.DIST", "LOGNORM.INV", "MAXIFS", "MINIFS", "MODE.MULT", "MODE.SNGL", "NEGBINOM.DIST", "NETWORKDAYS.INTL", "NORM.DIST", "NORM.INV", "NORM.S.DIST", "NORM.S.INV", "PERCENTILE.EXC", "PERCENTILE.INC",
    "PERCENTRANK.EXC", "PERCENTRANK.INC", "POISSON.DIST", "QUARTILE.EXC", "QUARTILE.INC", "RANDARRAY", "RANK.AVG", "RANK.EQ", "SEQUENCE", "SINGLE", "SORT", "SORTBY", "STDEV.P", "STDEV.S", "SWITCH", "T.DIST", "T.DIST.2T", "T.DIST.RT", "T.INV",
    "T.INV.2T", "T.TEST", "TEXTJOIN", "UNIQUE", "VAR.P", "VAR.S", "WEIBULL.DIST", "WORKDAY.INTL", "XLOOKUP", "XMATCH", "Z.TEST",
];
const MADE_BY: &str = "COM.MICROSOFT.";

/// The rest of a formula as OpenFormula writes it: `;` between arguments, `;` and `|` in
/// `{1,2;3,4}`; `deep`: in how many of those.
fn odf_text(t: &str, deep: &mut u32) -> String {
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
        }
        out.push_str(&std::mem::take(&mut word));
        match c {
            '"' => quoted = !quoted,
            '{' if !quoted => *deep += 1,
            '}' if !quoted => *deep = deep.saturating_sub(1),
            _ => {}
        }
        out.push(match c {
            ',' if !quoted => ';',
            ';' if !quoted && *deep > 0 => '|',
            c => c,
        });
    }
    out + &word
}

/// One part of a bracketed reference: `$'My sheet'.$A$1` → (sheet, cell).
fn split_ref_part(part: &str) -> (Option<String>, String) {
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
        let tail: String = chars.collect();
        return (Some(name), tail.trim_start_matches('.').to_string());
    }
    match p.rsplit_once('.') {
        Some((s, cell)) if !s.is_empty() => (Some(s.trim_start_matches('$').to_string()), cell.to_string()),
        Some((_, cell)) => (None, cell.to_string()),
        None => (None, p.to_string()),
    }
}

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
            if let Some(s) = sheet {
                out.push_str(&quote_sheet(&s));
                out.push('!');
            }
            out.push_str(&first);
            if let Some(second) = parts.get(1) {
                out.push(':');
                out.push_str(&split_ref_part(second).1);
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
    match style {
        "medium" => "1.5pt solid #000000".into(),
        "thick" => "2.5pt solid #000000".into(),
        "dashed" => "0.75pt dashed #000000".into(),
        _ => "0.75pt solid #000000".into(),
    }
}

pub struct OdsStyles {
    data: Vec<String>,
    data_by_key: HashMap<String, String>,
    cells: Vec<String>,
    cell_by_key: HashMap<String, String>,
    cols: Vec<String>,
    col_by_px: HashMap<u32, String>,
    rows: Vec<String>,
    row_by_px: HashMap<u32, String>,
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

    /// A number format as a data style called `name`.
    pub fn data_xml(name: &str, nf: &NumFormat) -> String {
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
            "date" => format!("<number:date-style style:name=\"{name}\">{date}</number:date-style>"),
            "time" => format!(
                "<number:time-style style:name=\"{name}\">{time}<number:text>:</number:text><number:seconds number:style=\"long\"/></number:time-style>"
            ),
            "datetime" => format!("<number:date-style style:name=\"{name}\">{date}<number:text> </number:text>{time}</number:date-style>"),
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
        let mut s = format!("<style:style style:name=\"{name}\" style:family=\"table-cell\" style:parent-style-name=\"Default\"");
        if let Some(d) = &data {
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
        if let Some(v) = &f.valign {
            cell_props.push_str(&format!(" style:vertical-align=\"{v}\""));
        }
        if f.align.is_some() {
            cell_props.push_str(" style:text-align-source=\"fix\"");
        }
        if !cell_props.is_empty() {
            s.push_str(&format!("<style:table-cell-properties{cell_props}/>"));
        }
        if let Some(a) = &f.align {
            let al = match a.as_str() {
                "left" => "start",
                "right" => "end",
                _ => "center",
            };
            s.push_str(&format!("<style:paragraph-properties fo:text-align=\"{al}\"/>"));
        }
        let mut text = String::new();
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
        if !text.is_empty() {
            s.push_str(&format!("<style:text-properties{text}/>"));
        }
        s.push_str("</style:style>");
        self.cells.push(s);
        self.cell_by_key.insert(key, name.clone());
        name
    }

    fn col_style(&mut self, px: u32) -> String {
        if let Some(n) = self.col_by_px.get(&px) {
            return n.clone();
        }
        let name = format!("co{}", self.cols.len() + 1);
        self.cols.push(format!(
            "<style:style style:name=\"{name}\" style:family=\"table-column\"><style:table-column-properties fo:break-before=\"auto\" style:column-width=\"{}\"/></style:style>",
            px_to_in(px)
        ));
        self.col_by_px.insert(px, name.clone());
        name
    }

    fn row_style(&mut self, px: u32) -> String {
        if let Some(n) = self.row_by_px.get(&px) {
            return n.clone();
        }
        let name = format!("ro{}", self.rows.len() + 1);
        self.rows.push(format!(
            "<style:style style:name=\"{name}\" style:family=\"table-row\"><style:table-row-properties style:row-height=\"{}\" fo:break-before=\"auto\" style:use-optimal-row-height=\"false\"/></style:style>",
            px_to_in(px)
        ));
        self.row_by_px.insert(px, name.clone());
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
            let (y, m, d) = numfmt::ymd_from_serial(n);
            let (h, mi, s) = numfmt::hms_from_serial(n);
            if n.fract() == 0.0 {
                format!("office:value-type=\"date\" office:date-value=\"{y:04}-{m:02}-{d:02}\"")
            } else {
                format!("office:value-type=\"date\" office:date-value=\"{y:04}-{m:02}-{d:02}T{h:02}:{mi:02}:{s:02}\"")
            }
        }
        Some("time") => {
            let (h, mi, s) = numfmt::hms_from_serial(n);
            let days = n.floor().max(0.0) as u32;
            format!("office:value-type=\"time\" office:time-value=\"PT{}H{mi:02}M{s:02}S\"", days * 24 + h)
        }
        _ => format!("office:value-type=\"float\" office:value=\"{}\"", engine::format_number(n)),
    };
    (attrs, shown)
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
            let paras: String = s.split('\n').map(|l| format!("<text:p>{}</text:p>", xml_escape(l))).collect();
            format!("<table:table-cell{st}{f} office:value-type=\"string\">{paras}</table:table-cell>")
        }
        Value::Empty => format!("<table:table-cell{st}{f}/>"),
    }
}

fn range_address(sheet: &str, a: Pos, b: Pos) -> String {
    let q = quote_sheet(sheet);
    format!("{q}.{}:{q}.{}", ref_name(a), ref_name(b))
}

/// The whole workbook as `.ods` bytes.
pub fn export(wb: &Workbook) -> Result<Vec<u8>, String> {
    let values = wb.evaluate();
    let forms = engine::Forms::new(wb, true);
    let mut styles = OdsStyles::new();
    let mut tables = String::new();
    let mut db_ranges = String::new();
    for (si, sheet) in wb.sheets.iter().enumerate() {
        let hidden = crate::workbook::hidden_rows(sheet, &values[si]);
        tables.push_str(&table_xml(sheet, &values[si], &hidden, (&forms, si), &mut styles));
        if let Some(f) = &sheet.filter {
            if let Some((a, b)) = parse_range(&f.range, sheet.rows) {
                db_ranges.push_str(&format!(
                    "<table:database-range table:name=\"__Anonymous_Sheet_DB__{si}\" table:target-range-address=\"{}\" table:display-filter-buttons=\"true\">",
                    xml_escape(&range_address(&sheet.name, a, b))
                ));
                let mut conds = String::new();
                for (letter, fc) in &f.columns {
                    let Some(c) = crate::workbook::col_index(letter) else { continue };
                    if c < a.col || c > b.col {
                        continue;
                    }
                    let field = c - a.col;
                    if let Some(vals) = &fc.values {
                        let first = vals.first().cloned().unwrap_or_default();
                        conds.push_str(&format!(
                            "<table:filter-condition table:field-number=\"{field}\" table:value=\"{}\" table:operator=\"=\">",
                            xml_escape(&first)
                        ));
                        for v in vals {
                            conds.push_str(&format!("<table:filter-set-item table:value=\"{}\"/>", xml_escape(v)));
                        }
                        conds.push_str("</table:filter-condition>");
                    } else if let Some(cond) = &fc.condition {
                        let c = cond.trim();
                        let (op, val) = ["<=", ">=", "<>", "<", ">", "="]
                            .iter()
                            .find_map(|op| c.strip_prefix(op).map(|rest| (*op, rest.trim().to_string())))
                            .unwrap_or(("=", c.to_string()));
                        let op = if op == "<>" { "!=" } else { op };
                        let numeric = val.parse::<f64>().is_ok();
                        conds.push_str(&format!(
                            "<table:filter-condition table:field-number=\"{field}\" table:value=\"{}\" table:operator=\"{}\"{}/>",
                            xml_escape(&val),
                            xml_escape(op),
                            if numeric { " table:data-type=\"number\"" } else { "" }
                        ));
                    }
                }
                if !conds.is_empty() {
                    db_ranges.push_str(&format!("<table:filter><table:filter-and>{conds}</table:filter-and></table:filter>"));
                }
                db_ranges.push_str("</table:database-range>");
            }
        }
    }
    let content = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-content xmlns:office=\"{NS_OFFICE}\" xmlns:style=\"{NS_STYLE}\" xmlns:text=\"{NS_TEXT}\" xmlns:table=\"{NS_TABLE}\" xmlns:fo=\"{NS_FO}\" xmlns:number=\"{NS_NUMBER}\" xmlns:of=\"urn:oasis:names:tc:opendocument:xmlns:of:1.2\" office:version=\"1.2\">\
         <office:automatic-styles>{}{}{}{}<style:style style:name=\"ta1\" style:family=\"table\"><style:table-properties table:display=\"true\" style:writing-mode=\"lr-tb\"/></style:style></office:automatic-styles>\
         <office:body><office:spreadsheet>{tables}{}</office:spreadsheet></office:body></office:document-content>",
        styles.data.concat(),
        styles.cols.concat(),
        styles.rows.concat(),
        styles.cells.concat(),
        if db_ranges.is_empty() { String::new() } else { format!("<table:database-ranges>{db_ranges}</table:database-ranges>") }
    );
    let settings = settings_xml(wb);
    let styles_xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<office:document-styles xmlns:office=\"{NS_OFFICE}\" xmlns:style=\"{NS_STYLE}\" xmlns:fo=\"{NS_FO}\" office:version=\"1.2\"><office:styles><style:style style:name=\"Default\" style:family=\"table-cell\"/></office:styles></office:document-styles>"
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

fn table_xml(sheet: &Sheet, values: &BTreeMap<String, Value>, hidden: &BTreeSet<u32>, forms: (&engine::Forms, usize), styles: &mut OdsStyles) -> String {
    let filled = crate::eval::filled(&sheet.cells, Some(&sheet.arrays.0));
    let mut s = format!("<table:table table:name=\"{}\" table:style-name=\"ta1\">", xml_escape(&sheet.name));
    let (used_rows, used_cols) = sheet.used_extent();
    let width_cols = sheet.col_widths.keys().filter_map(|k| k.parse::<u32>().ok()).map(|c| c + 1).max().unwrap_or(0);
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
    let ncols = used_cols.max(width_cols).max(merged_cols).max(1);
    // Columns, runs of the same width together.
    let mut c = 0;
    while c < ncols {
        let px = sheet.col_widths.get(&c.to_string()).copied().unwrap_or(DEFAULT_COL_PX);
        let mut run = 1;
        while c + run < ncols && sheet.col_widths.get(&(c + run).to_string()).copied().unwrap_or(DEFAULT_COL_PX) == px {
            run += 1;
        }
        let name = styles.col_style(px);
        if run > 1 {
            s.push_str(&format!("<table:table-column table:style-name=\"{name}\" table:number-columns-repeated=\"{run}\" table:default-cell-style-name=\"Default\"/>"));
        } else {
            s.push_str(&format!("<table:table-column table:style-name=\"{name}\" table:default-cell-style-name=\"Default\"/>"));
        }
        c += run;
    }
    let height_rows = sheet.row_heights.keys().filter_map(|k| k.parse::<u32>().ok()).max().unwrap_or(0);
    let nrows = used_rows.max(height_rows).max(merged.keys().next_back().copied().unwrap_or(0)).max(hidden.iter().copied().max().unwrap_or(0)).max(1);
    for k in sheet.cells.keys().chain(sheet.formats.keys()) {
        if let Some(p) = parse_ref(k) {
            by_row.entry(p.row).or_default().insert(p.col);
        }
    }
    let mut row = 1;
    while row <= nrows {
        let px = sheet.row_heights.get(&row.to_string()).copied();
        let rstyle = styles.row_style(px.unwrap_or(DEFAULT_ROW_PX));
        let vis = if hidden.contains(&row) { " table:visibility=\"filter\"" } else { "" };
        match by_row.get(&row) {
            None => {
                // A run of empty rows of the same height and visibility.
                let mut run = 1;
                while row + run <= nrows
                    && !by_row.contains_key(&(row + run))
                    && sheet.row_heights.get(&(row + run).to_string()).copied() == px
                    && hidden.contains(&(row + run)) == hidden.contains(&row)
                {
                    run += 1;
                }
                let rep = if run > 1 { format!(" table:number-rows-repeated=\"{run}\"") } else { String::new() };
                s.push_str(&format!(
                    "<table:table-row table:style-name=\"{rstyle}\"{rep}{vis}><table:table-cell table:number-columns-repeated=\"{ncols}\"/></table:table-row>"
                ));
                row += run;
            }
            Some(cols) => {
                s.push_str(&format!("<table:table-row table:style-name=\"{rstyle}\"{vis}>"));
                let mut col = 0;
                for &cc in cols {
                    if cc > col {
                        let gap = cc - col;
                        s.push_str(&if gap > 1 { format!("<table:table-cell table:number-columns-repeated=\"{gap}\"/>") } else { "<table:table-cell/>".into() });
                    }
                    let key = ref_name(Pos { row, col: cc });
                    let raw = sheet.cells.get(&key).map(String::as_str).unwrap_or("");
                    let mut fmt = sheet.formats.get(&key).cloned().unwrap_or_default();
                    if fmt.num.is_none() {
                        fmt.num = implied_format(raw);
                    }
                    let style = (!fmt.is_empty()).then(|| styles.cell_style(&fmt));
                    let (raw, array) = written(sheet, forms.0, forms.1, &key, raw, values, &filled);
                    let mut xml = cell_xml(&raw, values.get(&key), style.as_deref(), fmt.num.as_ref());
                    if let Some((r, c)) = array {
                        xml = xml.replacen("<table:table-cell", &format!("<table:table-cell table:number-matrix-columns-spanned=\"{c}\" table:number-matrix-rows-spanned=\"{r}\""), 1);
                    }
                    if let Some((a, b)) = merged.get(&row).and_then(|m| m.iter().find(|(a, b)| (a.col..=b.col).contains(&cc))) {
                        xml = if (a.row, a.col) == (row, cc) {
                            xml.replacen("<table:table-cell", &format!("<table:table-cell table:number-columns-spanned=\"{}\" table:number-rows-spanned=\"{}\"", b.col - a.col + 1, b.row - a.row + 1), 1)
                        } else {
                            xml.replacen("<table:table-cell", "<table:covered-table-cell", 1).replace("</table:table-cell>", "</table:covered-table-cell>")
                        };
                    }
                    s.push_str(&xml);
                    col = cc + 1;
                }
                if col < ncols {
                    s.push_str(&format!("<table:table-cell table:number-columns-repeated=\"{}\"/>", ncols - col));
                }
                s.push_str("</table:table-row>");
                row += 1;
            }
        }
    }
    s.push_str("</table:table>");
    s
}

fn settings_xml(wb: &Workbook) -> String {
    let item = |name: &str, ty: &str, v: &str| format!("<config:config-item config:name=\"{name}\" config:type=\"{ty}\">{}</config:config-item>", xml_escape(v));
    let mut tables = String::new();
    for sheet in &wb.sheets {
        let (fr, fc) = (sheet.freeze.rows, sheet.freeze.cols);
        tables.push_str(&format!("<config:config-item-map-entry config:name=\"{}\">", xml_escape(&sheet.name)));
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
         <config:config-item-map-named config:name=\"Tables\">{tables}</config:config-item-map-named>{}</config:config-item-map-entry></config:config-item-map-indexed></config:config-item-set>\
         </office:settings></office:document-settings>",
        item("ViewId", "string", "view1"),
        item("ActiveTable", "string", &active)
    )
}

/* ── import ─────────────────────────────────────────────────── */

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
    Some(if v.contains("dashed") || v.contains("dotted") {
        "dashed"
    } else if width >= 2.4 {
        "thick"
    } else if width >= 1.4 {
        "medium"
    } else {
        "thin"
    }.to_string())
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

/// Number styles (`number:*-style`) by name, as the format model.
fn read_data_styles(root: &Node, out: &mut HashMap<String, NumFormat>) {
    for n in root.descendants().filter(|n| n.is_element() && n.tag_name().namespace() == Some(NS_NUMBER)) {
        let Some(name) = n.attribute((NS_STYLE, "name")) else { continue };
        let num = n.children().find(|c| c.has_tag_name((NS_NUMBER, "number")));
        let decimals = num.and_then(|c| c.attribute((NS_NUMBER, "decimal-places"))).and_then(|v| v.parse::<u8>().ok());
        let grouping = num.and_then(|c| c.attribute((NS_NUMBER, "grouping"))) == Some("true");
        let nf = match n.tag_name().name() {
            "percentage-style" => NumFormat { kind: "percent".into(), decimals: Some(decimals.unwrap_or(0)), ..Default::default() },
            "currency-style" => {
                let sym = n
                    .children()
                    .find(|c| c.has_tag_name((NS_NUMBER, "currency-symbol")))
                    .and_then(|c| c.text())
                    .unwrap_or("€")
                    .to_string();
                NumFormat { kind: "currency".into(), decimals: Some(decimals.unwrap_or(2)), thousands: true, symbol: Some(sym), code: None }
            }
            "date-style" => {
                let has_time = n.children().any(|c| c.has_tag_name((NS_NUMBER, "hours")));
                NumFormat { kind: if has_time { "datetime" } else { "date" }.into(), ..Default::default() }
            }
            "time-style" => NumFormat { kind: "time".into(), ..Default::default() },
            "text-style" => NumFormat { kind: "text".into(), ..Default::default() },
            "number-style" => {
                if num.is_none() {
                    continue;
                }
                NumFormat { kind: "number".into(), decimals: Some(decimals.unwrap_or(0)), thousands: grouping, ..Default::default() }
            }
            _ => continue,
        };
        out.insert(name.to_string(), nf);
    }
}

/// Cell styles (`style:family="table-cell"`) by name.
fn read_cell_styles(root: &Node, data: &HashMap<String, NumFormat>, out: &mut HashMap<String, CellFormat>) {
    for n in root.descendants().filter(|n| n.has_tag_name((NS_STYLE, "style"))) {
        if n.attribute((NS_STYLE, "family")) != Some("table-cell") {
            continue;
        }
        let Some(name) = n.attribute((NS_STYLE, "name")) else { continue };
        let mut f = n.attribute((NS_STYLE, "parent-style-name")).and_then(|p| out.get(p).cloned()).unwrap_or_default();
        if let Some(d) = n.attribute((NS_STYLE, "data-style-name")).and_then(|d| data.get(d)) {
            f.num = Some(d.clone());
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
                "paragraph-properties" => {
                    f.align = match p.attribute((NS_FO, "text-align")) {
                        Some("start") | Some("left") => Some("left".into()),
                        Some("center") => Some("center".into()),
                        Some("end") | Some("right") => Some("right".into()),
                        _ => f.align.clone(),
                    };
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
    let v = plain(cell).map(|v| match engine::ErrorKind::from_code(&v) {
        Some(k) => Value::Error(k),
        None => engine::parse_value(&v),
    });
    (Some(from_openformula(f)), v.filter(|v| !matches!(v, Value::Text(t) if t.starts_with("Err:"))))
}

fn plain(cell: &Node) -> Option<String> {
    let text = || {
        let paras: Vec<String> = cell
            .children()
            .filter(|n| n.has_tag_name((NS_TEXT, "p")))
            .map(|p| {
                p.descendants()
                    .filter_map(|d| {
                        if d.is_text() {
                            d.text().map(str::to_string)
                        } else if d.has_tag_name((NS_TEXT, "s")) {
                            Some(" ".repeat(d.attribute((NS_TEXT, "c")).and_then(|c| c.parse().ok()).unwrap_or(1)))
                        } else if d.has_tag_name((NS_TEXT, "line-break")) {
                            Some("\n".into())
                        } else {
                            None
                        }
                    })
                    .collect::<String>()
            })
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
            let (d, t) = v.split_once('T').unwrap_or((v, ""));
            let mut serial = numfmt::parse_date_text(d)?;
            if !t.is_empty() {
                serial += numfmt::parse_date_text(t.split('.').next().unwrap_or(t)).unwrap_or(0.0);
            }
            Some(engine::format_number(serial))
        }
        Some("time") => {
            let v = cell.attribute((NS_OFFICE, "time-value"))?;
            let body = v.trim_start_matches("PT");
            let (h, rest) = body.split_once('H').unwrap_or(("0", body));
            let (m, rest) = rest.split_once('M').unwrap_or(("0", rest));
            let s = rest.trim_end_matches('S');
            let secs = h.parse::<f64>().unwrap_or(0.0) * 3600.0 + m.parse::<f64>().unwrap_or(0.0) * 60.0 + s.parse::<f64>().unwrap_or(0.0);
            Some(engine::format_number(secs / 86_400.0))
        }
        Some("boolean") => Some(if cell.attribute((NS_OFFICE, "boolean-value")) == Some("true") { "TRUE" } else { "FALSE" }.into()),
        _ => {
            let t = text();
            (!t.is_empty()).then(|| text_cell(cell_text(&t)))
        }
    }
}

/// The cell styles of a file by name, those of `styles.xml` first.
pub fn looks(content: &str, styles: Option<&str>) -> HashMap<String, CellFormat> {
    let (mut data, mut out) = (HashMap::new(), HashMap::new());
    for d in [styles, Some(content)].into_iter().flatten().filter_map(|t| Document::parse(t).ok()) {
        read_data_styles(&d.root_element(), &mut data);
        read_cell_styles(&d.root_element(), &data, &mut out);
    }
    out
}

/// Read an `.ods` into a workbook.
pub fn import(bytes: &[u8]) -> Result<Workbook, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not an .ods archive: {e}"))?;
    let content = zip_text(&mut archive, "content.xml").ok_or("content.xml is missing")??;
    let styles_text = zip_text(&mut archive, "styles.xml").transpose()?;
    let settings_text = zip_text(&mut archive, "settings.xml").transpose()?;
    let doc = Document::parse(&content).map_err(|e| format!("bad content.xml: {e}"))?;
    let mut data: HashMap<String, NumFormat> = HashMap::new();
    let mut cell_styles: HashMap<String, CellFormat> = HashMap::new();
    let styles_doc = styles_text.as_deref().and_then(|t| Document::parse(t).ok());
    if let Some(sd) = &styles_doc {
        read_data_styles(&sd.root_element(), &mut data);
        read_cell_styles(&sd.root_element(), &data, &mut cell_styles);
    }
    let root = doc.root_element();
    read_data_styles(&root, &mut data);
    read_cell_styles(&root, &data, &mut cell_styles);
    let col_styles = length_styles(&root, "table-column", "table-column-properties", "column-width");
    let row_styles = length_styles(&root, "table-row", "table-row-properties", "row-height");

    let spreadsheet = root
        .descendants()
        .find(|n| n.has_tag_name((NS_OFFICE, "spreadsheet")))
        .ok_or("the document holds no spreadsheet")?;
    let mut wb = Workbook { sheets: Vec::new(), ..Default::default() };
    let mut room = Room::default();
    let mut empty_formats = 0usize;
    for table in spreadsheet.children().filter(|n| n.has_tag_name((NS_TABLE, "table"))).take(crate::workbook::MAX_SHEETS) {
        let mut sheet = Sheet::named(table.attribute((NS_TABLE, "name")).unwrap_or("Sheet"));
        let mut arrays: Vec<(Pos, u32, u32)> = Vec::new();
        let mut col = 0u32;
        let mut col_defaults: Vec<Option<String>> = Vec::new();
        for c in table.descendants().filter(|n| n.has_tag_name((NS_TABLE, "table-column"))) {
            let rep = repeat(&c, "number-columns-repeated").min(MAX_COLS + 1 - col.min(MAX_COLS));
            let width = c.attribute((NS_TABLE, "style-name")).and_then(|s| col_styles.get(s)).map(|w| w.0);
            let default = c.attribute((NS_TABLE, "default-cell-style-name")).filter(|s| *s != "Default").map(str::to_string);
            for i in 0..rep {
                if col + i < MAX_COLS {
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
        for r in table.descendants().filter(|n| n.has_tag_name((NS_TABLE, "table-row"))) {
            let reps = repeat(&r, "number-rows-repeated");
            let height = r.attribute((NS_TABLE, "style-name")).and_then(|s| row_styles.get(s)).filter(|h| !h.1).map(|h| h.0);
            let row_default = r.attribute((NS_TABLE, "default-cell-style-name")).map(str::to_string);
            // The row's cells once: (col, value, style).
            let mut cells: Vec<(u32, (Option<String>, Option<Value>), Option<String>)> = Vec::new();
            let mut c = 0u32;
            for cell in r.children().filter(|n| n.has_tag_name((NS_TABLE, "table-cell")) || n.has_tag_name((NS_TABLE, "covered-table-cell"))) {
                let rep = repeat(&cell, "number-columns-repeated").min(MAX_COLS + 1 - c.min(MAX_COLS));
                let value = cell_value(&cell);
                let span = |name: &str| repeat(&cell, name);
                let (across, down) = (span("number-columns-spanned"), span("number-rows-spanned"));
                if cell.has_attribute((NS_TABLE, "number-matrix-columns-spanned")) && c < MAX_COLS && row <= MAX_ROWS {
                    arrays.push((Pos { row, col: c }, span("number-matrix-rows-spanned"), span("number-matrix-columns-spanned")));
                }
                if (across > 1 || down > 1) && c < MAX_COLS && row <= MAX_ROWS {
                    sheet.merge(Pos { row, col: c }, Pos { row: row.saturating_add(down - 1), col: c.saturating_add(across - 1) });
                }
                let style = cell
                    .attribute((NS_TABLE, "style-name"))
                    .map(str::to_string)
                    .or_else(|| row_default.clone())
                    .or_else(|| col_defaults.get(c as usize).cloned().flatten());
                if value.0.is_some() || style.is_some() {
                    for i in 0..rep {
                        if c + i < MAX_COLS {
                            cells.push((c + i, value.clone(), style.clone()));
                        }
                    }
                }
                c = c.saturating_add(rep);
                if c >= MAX_COLS {
                    break;
                }
            }
            // A long run of identical empty rows carries no content.
            let stamp = if cells.iter().any(|x| x.1 .0.is_some()) || reps <= 64 { reps } else { 1 };
            for i in 0..stamp {
                let this = row + i;
                if this > MAX_ROWS || room.is_full() && empty_formats >= MAX_EMPTY_FORMATS {
                    break;
                }
                if let Some(h) = height {
                    if h != DEFAULT_ROW_PX && reps <= 64 {
                        sheet.row_heights.insert(this.to_string(), h);
                    }
                }
                for (cc, (value, known), style) in &cells {
                    let key = ref_name(Pos { row: this, col: *cc });
                    if let Some(f) = style.as_ref().and_then(|s| cell_styles.get(s)) {
                        if !f.is_empty() && (value.is_some() || empty_formats < MAX_EMPTY_FORMATS) {
                            if value.is_none() {
                                empty_formats += 1;
                            }
                            sheet.formats.insert(key.clone(), f.clone());
                        }
                    }
                    if let Some(v) = value {
                        if room.take(v) {
                            if let Some(k) = known {
                                sheet.kept.0.insert(key.clone(), Kept { raw: v.clone(), value: k.clone(), seen: None });
                            }
                            sheet.cells.insert(key, v.clone());
                        }
                    }
                }
            }
            row = row.saturating_add(reps);
            if row > MAX_ROWS {
                break;
            }
        }
        sheet.arrayed(arrays);
        sheet.fit();
        wb.sheets.push(sheet);
    }
    if wb.sheets.is_empty() {
        wb.sheets.push(Sheet::default());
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
                wb.names.push(Name { name: name.into(), sheet: sheet.clone(), body: b[1..].to_string() });
            }
        }
    }
    // The autofilter, from the database ranges with filter buttons.
    for dr in spreadsheet.descendants().filter(|n| n.has_tag_name((NS_TABLE, "database-range"))) {
        if dr.attribute((NS_TABLE, "display-filter-buttons")) != Some("true") {
            continue;
        }
        let Some(addr) = dr.attribute((NS_TABLE, "target-range-address")) else { continue };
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
            let entry = if !items.is_empty() {
                FilterCol { values: Some(items), condition: None }
            } else if op == "=" {
                FilterCol { values: Some(vec![val]), condition: None }
            } else {
                let sym = if op == "!=" { "<>" } else { op };
                FilterCol { values: None, condition: Some(format!("{sym}{val}")) }
            };
            filter.columns.insert(letter, entry);
        }
        wb.sheets[si].filter = Some(filter);
    }
    // Frozen panes and the active sheet, from settings.xml.
    if let Some(sd) = settings_text.as_deref().and_then(|t| Document::parse(t).ok()) {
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
    Ok(wb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workbook::Freeze;

    #[test]
    fn openformula_both_ways() {
        assert_eq!(to_openformula("=SOMMA(A1:A3;2)+B1"), "of:=SUM([.A1:.A3];2)+[.B1]");
        assert_eq!(to_openformula("=Data!A1+'My sheet'!B2:C3"), "of:=[$Data.A1]+[$'My sheet'.B2:.C3]");
        assert_eq!(to_openformula("=IF(A1>1,\"a,b\",0)"), "of:=IF([.A1]>1;\"a,b\";0)");
        assert_eq!(from_openformula("of:=SUM([.A1:.A3];2)+[.B1]"), "=SUM(A1:A3,2)+B1");
        assert_eq!(from_openformula("of:=[$Data.A1]+[$'My sheet'.B2:.C3]"), "=Data!A1+'My sheet'!B2:C3");
        assert_eq!(from_openformula("of:=[$'It''s'.$A$1]"), "='It''s'!$A$1");
        assert_eq!(from_openformula("of:=IF([.A1]>1;\"a;b\";0)"), "=IF(A1>1,\"a;b\",0)");
    }

    #[test]
    fn a_workbook_survives_the_round_trip() {
        let mut data = Sheet::named("Data");
        for (k, v) in [("A1", "Fruit"), ("B1", "Kg"), ("A2", "apple"), ("B2", "5"), ("A3", "pear"), ("B3", "10%"), ("A4", "'007"), ("B4", "=SUM(B2:B3)"), ("C1", "45000"), ("C2", "Two\nlines")] {
            data.cells.insert(k.into(), v.into());
        }
        data.formats.insert("A1".into(), CellFormat { b: true, i: true, u: true, color: Some("#ff0000".into()), fill: Some("#ffff00".into()), align: Some("center".into()), wrap: true, border: Some(Borders { bottom: Some("thick".into()), top: Some("thin".into()), ..Default::default() }), ..Default::default() });
        data.formats.insert("B2".into(), CellFormat { num: Some(NumFormat { kind: "number".into(), decimals: Some(2), thousands: true, ..Default::default() }), ..Default::default() });
        data.formats.insert("C1".into(), CellFormat { num: Some(NumFormat { kind: "date".into(), ..Default::default() }), ..Default::default() });
        data.col_widths.insert("1".into(), 200);
        data.row_heights.insert("2".into(), 48);
        data.freeze = Freeze { rows: 1, cols: 0 };
        data.filter = Some(Filter { range: "A1:B3".into(), columns: [("A".to_string(), FilterCol { values: Some(vec!["apple".into()]), condition: None })].into_iter().collect() });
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
}
