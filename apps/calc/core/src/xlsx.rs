//! Office Open XML spreadsheets (`.xlsx`) in and out: every sheet with its
//! values, formulas (and their computed results), cell formats, column
//! widths, row heights, frozen panes, autofilter and charts.
//!
//! Self-contained: the archive is written and read here with `zip` and
//! `roxmltree`; no office suite is involved. Strings are written inline
//! (`inlineStr`), which Excel, LibreOffice and Numbers all read.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{Cursor, Write};

use roxmltree::{Document, Node};

use crate::engine::{self, col_name, parse_range, parse_ref, ref_name, Pos, Value, MAX_COLS, MAX_ROWS};
use crate::eval::{Kept, Name, Table};
use crate::extras;
use crate::numfmt::{NumFormat, BUILT_IN};
use crate::setup;
use crate::shared::Shared;
use crate::rules;
use crate::workbook::{
    border_parts, border_side, clean_color, clean_font, clean_size, xml_escape, zip_text, Borders, CellFormat, Chart, Filter, FilterCol, Freeze, Origin, Sheet, Workbook,
    Room, Span, cell_text, FONT,
};

pub const MIME_XLSX: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet";

pub(crate) const NS_MAIN: &str = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
const NS_R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NS_PKG_R: &str = "http://schemas.openxmlformats.org/package/2006/relationships";
const NS_XDR: &str = "http://schemas.openxmlformats.org/drawingml/2006/spreadsheetDrawing";
pub(crate) const NS_C: &str = "http://schemas.openxmlformats.org/drawingml/2006/chart";
pub(crate) const NS_A: &str = "http://schemas.openxmlformats.org/drawingml/2006/main";

/// One CSS pixel in EMU (DrawingML units).
const EMU_PER_PX: i64 = 9525;
const DEFAULT_COL_PX: u32 = 110;
const DEFAULT_ROW_PX: u32 = 30;

/* ── shared helpers ─────────────────────────────────────────── */

/// The format a typed number implies when the cell has none: `10%` shows
/// as a percent, `€ 5.00` as currency, with the decimals typed.
pub fn implied_format(raw: &str) -> Option<NumFormat> {
    let t = raw.trim();
    if t.starts_with('=') || !matches!(engine::parse_value(t), Value::Number(_)) {
        return None;
    }
    let digits: String = t.chars().filter(|c| c.is_ascii_digit() || *c == '.' || *c == ',').collect();
    let decimals = digits.rsplit_once('.').map(|(_, d)| d.len() as u8).unwrap_or(0);
    if t.ends_with('%') {
        return Some(NumFormat { kind: "percent".into(), decimals: Some(decimals), ..Default::default() });
    }
    let symbol = ["€", "$", "£", "¥"].iter().find(|s| t.contains(*s))?;
    Some(NumFormat { kind: "currency".into(), decimals: Some(decimals), thousands: true, symbol: Some(symbol.to_string()), code: None })
}

/// Functions newer Excel versions want written with their `_xlfn.` prefix.
const XLFN: &[&str] = &[
    "ACOT", "ACOTH", "AGGREGATE", "ANCHORARRAY", "ARABIC", "ARRAYTOTEXT", "BASE", "BETA.DIST", "BETA.INV", "BINOM.DIST", "BINOM.DIST.RANGE", "BINOM.INV", "BITAND", "BITLSHIFT", "BITOR", "BITRSHIFT", "BITXOR", "BYCOL", "BYROW",
    "CEILING.MATH", "CEILING.PRECISE", "CHISQ.DIST", "CHISQ.DIST.RT", "CHISQ.INV", "CHISQ.INV.RT", "CHISQ.TEST", "CHOOSECOLS", "CHOOSEROWS", "COMBINA", "CONCAT", "CONFIDENCE.NORM", "CONFIDENCE.T", "COT", "COTH",
    "COVARIANCE.P", "COVARIANCE.S", "CSC", "CSCH", "DAYS", "DECIMAL", "DROP", "ENCODEURL", "ERF.PRECISE", "ERFC.PRECISE", "EXPAND", "EXPON.DIST", "F.DIST", "F.DIST.RT", "F.INV", "F.INV.RT", "F.TEST", "FIELDVALUE", "FILTERXML",
    "FLOOR.MATH", "FLOOR.PRECISE", "FORECAST.ETS", "FORECAST.ETS.CONFINT", "FORECAST.ETS.SEASONALITY", "FORECAST.ETS.STAT", "FORECAST.LINEAR", "FORMULATEXT", "GAMMA", "GAMMA.DIST", "GAMMA.INV", "GAMMALN.PRECISE",
    "GAUSS", "HSTACK", "HYPGEOM.DIST", "IFNA", "IFS", "IMCOSH", "IMCOT", "IMCSC", "IMCSCH", "IMSEC", "IMSECH", "IMSINH", "IMTAN", "ISFORMULA", "ISOMITTED", "ISOWEEKNUM", "LAMBDA", "LET", "LOGNORM.DIST", "LOGNORM.INV",
    "MAKEARRAY", "MAP", "MAXIFS", "MINIFS", "MODE.MULT", "MODE.SNGL", "MUNIT", "NEGBINOM.DIST", "NORM.DIST", "NORM.INV", "NORM.S.DIST", "NORM.S.INV", "NUMBERVALUE", "PDURATION", "PERCENTILE.EXC", "PERCENTILE.INC",
    "PERCENTRANK.EXC", "PERCENTRANK.INC", "PERMUTATIONA", "PHI", "POISSON.DIST", "QUARTILE.EXC", "QUARTILE.INC", "RANDARRAY", "RANK.AVG", "RANK.EQ", "REDUCE", "RRI", "SCAN", "SEC", "SECH", "SEQUENCE", "SHEET", "SHEETS", "SINGLE",
    "SKEW.P", "SORTBY", "STDEV.P", "STDEV.S", "SWITCH", "T.DIST", "T.DIST.2T", "T.DIST.RT", "T.INV", "T.INV.2T", "T.TEST", "TAKE", "TEXTAFTER", "TEXTBEFORE", "TEXTJOIN", "TEXTSPLIT", "TOCOL", "TOROW", "UNICHAR",
    "UNICODE", "UNIQUE", "VALUETOTEXT", "VAR.P", "VAR.S", "VSTACK", "WEBSERVICE", "WEIBULL.DIST", "WRAPCOLS", "WRAPROWS", "XLOOKUP", "XMATCH", "XOR", "Z.TEST",
];

/// A stored formula as an `.xlsx` `<f>` body: English names, `,`, the
/// `_xlfn.` prefixes Excel expects, no leading `=`.
pub fn formula_out(raw: &str) -> String {
    let canon = engine::canonical_formula(raw.trim());
    let body = canon.strip_prefix('=').unwrap_or(&canon);
    let mut out = String::new();
    let chars: Vec<char> = body.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '"' || c == '\'' {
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
        if c.is_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '.' | '$')) {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            if chars.get(i) == Some(&'(') {
                let up = word.to_uppercase();
                // As Excel calls them.
                if let Some(n) = match up.as_str() { "B" => Some("_xlfn.BINOM.DIST.RANGE"), "JIS" => Some("DBCS"), _ => None } {
                    out.push_str(n);
                    continue;
                }
                if XLFN.binary_search(&up.as_str()).is_ok() {
                    out.push_str("_xlfn.");
                } else if matches!(up.as_str(), "FILTER" | "SORT") {
                    out.push_str("_xlfn._xlws.");
                }
            }
            out.push_str(&word);
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// An `.xlsx` formula body back to the stored form.
pub fn formula_in(f: &str) -> String {
    let body = f.trim().trim_start_matches('=');
    format!("={}", engine::with_ones(&body.replace("_xlfn._xlws.", "").replace("_xlfn.", "").replace("_xlws.", "")))
}

/// A cell's text as read from a file, kept as text when it would otherwise
/// read as a number, a boolean or a formula.
pub fn text_cell(s: &str) -> String {
    if s.trim_start().starts_with('=') || s.starts_with('\'') || !matches!(engine::parse_value(s), Value::Text(_)) {
        format!("'{s}")
    } else {
        s.to_string()
    }
}

/// What a cell holds when it holds this value.
pub fn value_text(v: &Value) -> String {
    match v {
        Value::Number(n) => engine::format_number(*n),
        Value::Text(s) => text_cell(s),
        v => v.to_text(),
    }
}

/// Widths are in letters with room at their sides; under one letter the room shrinks too.
pub fn px_to_width(px: u32) -> f64 {
    let px = f64::from(px);
    (if px < 12.0 { px / 12.0 } else { (px - 5.0) / 7.0 } * 100.0).round() / 100.0
}

fn width_to_px(w: f64) -> u32 {
    (if w < 1.0 { w * 12.0 } else { w * 7.0 + 5.0 }).round().max(1.0) as u32
}

pub(crate) fn abs_ref(p: Pos) -> String {
    format!("${}${}", col_name(p.col), p.row)
}

/// The cells a chart reads: categories (first column when `labels`) and one
/// series per remaining column, its name in the first row when `header`.
pub struct ChartRefs {
    pub categories: Option<(Pos, Pos)>,
    pub series: Vec<(Option<Pos>, (Pos, Pos))>,
}

pub fn chart_refs(chart: &Chart, max_rows: u32) -> Option<ChartRefs> {
    let (a, b) = parse_range(&chart.range, max_rows)?;
    let first_row = if chart.header && b.row > a.row { a.row + 1 } else { a.row };
    let first_col = if chart.labels && b.col > a.col { a.col + 1 } else { a.col };
    let categories = (chart.labels && b.col > a.col).then_some((Pos { row: first_row, col: a.col }, Pos { row: b.row, col: a.col }));
    let mut series = Vec::new();
    for col in (first_col..=b.col).take(crate::chart::LINES_MAX) {
        let name = (chart.header && b.row > a.row).then_some(Pos { row: a.row, col });
        series.push((name, (Pos { row: first_row, col }, Pos { row: b.row, col })));
        if chart.kind == "pie" {
            break;
        }
    }
    Some(ChartRefs { categories, series })
}

/* ── export ─────────────────────────────────────────────────── */

pub struct Styles {
    /// The font of cells that name none.
    font: (String, f32),
    fonts: Vec<String>,
    fills: Vec<String>,
    borders: Vec<String>,
    num_fmts: Vec<(u32, String)>,
    xfs: Vec<String>,
    dxfs: Vec<String>,
    by_format: HashMap<String, u32>,
}

/// The attributes and content of a border's side.
pub fn border_body(side: &str, pre: &str) -> String {
    let (style, color) = border_parts(side);
    let color = color.map_or("auto=\"1\"".to_string(), |c| format!("rgb=\"FF{}\"", c.trim_start_matches('#').to_uppercase()));
    format!(" style=\"{style}\"><{pre}color {color}/>")
}

/// A turned text as the file counts: 0 to 90 to the left, then to the right.
pub fn rotation(turn: i16) -> Option<String> {
    (turn != 0).then(|| if turn < 0 { 90 - turn } else { turn }.to_string())
}

/// What a protected sheet lets a cell do.
pub fn protection(f: &CellFormat, pre: &str) -> String {
    format!("<{pre}protection locked=\"{}\" hidden=\"{}\"/>", u8::from(!f.unlocked), u8::from(f.formula_hidden))
}

impl Default for Styles {
    fn default() -> Self {
        Styles::new()
    }
}

impl Styles {
    pub fn new() -> Styles {
        Styles::with(None)
    }

    pub fn with(font: Option<&(String, f32)>) -> Styles {
        let font = font.cloned().map(|f| (if f.0.is_empty() { FONT.0.to_string() } else { f.0 }, f.1)).unwrap_or((FONT.0.to_string(), FONT.1));
        Styles {
            fonts: vec![format!("<font><sz val=\"{}\"/><name val=\"{}\"/></font>", font.1, xml_escape(&font.0))],
            font,
            fills: vec![
                "<fill><patternFill patternType=\"none\"/></fill>".into(),
                "<fill><patternFill patternType=\"gray125\"/></fill>".into(),
            ],
            borders: vec!["<border><left/><right/><top/><bottom/><diagonal/></border>".into()],
            num_fmts: Vec::new(),
            xfs: vec!["<xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\" xfId=\"0\"/>".into()],
            dxfs: Vec::new(),
            by_format: HashMap::new(),
        }
    }

    fn intern(list: &mut Vec<String>, xml: String) -> usize {
        match list.iter().position(|x| *x == xml) {
            Some(i) => i,
            None => {
                list.push(xml);
                list.len() - 1
            }
        }
    }

    /// The number of a look that conditional formats use.
    pub fn dress(&mut self, d: &rules::Dress) -> usize {
        let xml = rules::xlsx::dress_xml(d, self);
        Self::intern(&mut self.dxfs, xml)
    }

    pub fn num_fmt_id(&mut self, nf: &NumFormat) -> u32 {
        if nf.code.is_none() {
            match nf.kind.as_str() {
                "date" => return 14,
                "time" => return 21,
                "datetime" => return 22,
                "text" => return 49,
                _ => {}
            }
        }
        let code = nf.code();
        let builtin = match code.as_str() {
            "General" => Some(0),
            "@" => Some(49),
            // Those with a currency follow the language of who reads.
            c => BUILT_IN.iter().find(|b| b.1 == c && !matches!(b.0, 5..=8 | 42 | 44)).map(|b| b.0),
        };
        if let Some(id) = builtin {
            return id;
        }
        if let Some((id, _)) = self.num_fmts.iter().find(|(_, c)| *c == code) {
            return *id;
        }
        let id = 164 + self.num_fmts.len() as u32;
        self.num_fmts.push((id, code));
        id
    }

    fn xf(&mut self, f: &CellFormat) -> u32 {
        let key = serde_json::to_string(f).unwrap_or_default();
        if let Some(i) = self.by_format.get(&key) {
            return *i;
        }
        let mut font = String::from("<font>");
        if f.b { font.push_str("<b/>"); }
        if f.i { font.push_str("<i/>"); }
        if f.s { font.push_str("<strike/>"); }
        if f.u { font.push_str("<u/>"); }
        font.push_str(&format!("<sz val=\"{}\"/>", f.size.unwrap_or(self.font.1)));
        if let Some(c) = &f.color {
            font.push_str(&format!("<color rgb=\"FF{}\"/>", c.trim_start_matches('#').to_uppercase()));
        }
        font.push_str(&format!("<name val=\"{}\"/></font>", xml_escape(f.font.as_deref().unwrap_or(&self.font.0))));
        let font_id = Self::intern(&mut self.fonts, font);
        let fill_id = match &f.fill {
            Some(c) => Self::intern(
                &mut self.fills,
                format!("<fill><patternFill patternType=\"solid\"><fgColor rgb=\"FF{}\"/><bgColor indexed=\"64\"/></patternFill></fill>", c.trim_start_matches('#').to_uppercase()),
            ),
            None => 0,
        };
        let border_id = match &f.border {
            Some(b) => {
                let side = |name: &str, s: &Option<String>| match s {
                    Some(st) => format!("<{name}{}</{name}>", border_body(st, "")),
                    None => format!("<{name}/>"),
                };
                Self::intern(
                    &mut self.borders,
                    format!("<border>{}{}{}{}<diagonal/></border>", side("left", &b.left), side("right", &b.right), side("top", &b.top), side("bottom", &b.bottom)),
                )
            }
            None => 0,
        };
        let num_id = f.num.as_ref().map(|n| self.num_fmt_id(n)).unwrap_or(0);
        let mut xf = format!("<xf numFmtId=\"{num_id}\" fontId=\"{font_id}\" fillId=\"{fill_id}\" borderId=\"{border_id}\" xfId=\"0\"");
        if num_id != 0 { xf.push_str(" applyNumberFormat=\"1\""); }
        if font_id != 0 { xf.push_str(" applyFont=\"1\""); }
        if fill_id != 0 { xf.push_str(" applyFill=\"1\""); }
        if border_id != 0 { xf.push_str(" applyBorder=\"1\""); }
        let guarded = f.unlocked || f.formula_hidden;
        if guarded {
            xf.push_str(" applyProtection=\"1\"");
        }
        let guard = if guarded { protection(f, "") } else { String::new() };
        if f.align.is_some() || f.valign.is_some() || f.wrap || f.turn != 0 || f.indent > 0 {
            xf.push_str(" applyAlignment=\"1\"><alignment");
            if let Some(a) = &f.align {
                xf.push_str(&format!(" horizontal=\"{a}\""));
            }
            if let Some(v) = &f.valign {
                xf.push_str(&format!(" vertical=\"{}\"", if v == "middle" { "center" } else { v }));
            }
            if let Some(r) = rotation(f.turn) {
                xf.push_str(&format!(" textRotation=\"{r}\""));
            }
            if f.wrap {
                xf.push_str(" wrapText=\"1\"");
            }
            if f.indent > 0 {
                // An indent stands from a side.
                if f.align.is_none() {
                    xf.push_str(" horizontal=\"left\"");
                }
                xf.push_str(&format!(" indent=\"{}\"", f.indent));
            }
            xf.push_str(&format!("/>{guard}</xf>"));
        } else if guarded {
            xf.push_str(&format!(">{guard}</xf>"));
        } else {
            xf.push_str("/>");
        }
        let id = self.xfs.len() as u32;
        self.xfs.push(xf);
        self.by_format.insert(key, id);
        id
    }

    pub fn xml(&self) -> String {
        let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
        s.push_str(&format!("<styleSheet xmlns=\"{NS_MAIN}\">"));
        if !self.num_fmts.is_empty() {
            s.push_str(&format!("<numFmts count=\"{}\">", self.num_fmts.len()));
            for (id, code) in &self.num_fmts {
                s.push_str(&format!("<numFmt numFmtId=\"{id}\" formatCode=\"{}\"/>", xml_escape(code)));
            }
            s.push_str("</numFmts>");
        }
        s.push_str(&format!("<fonts count=\"{}\">{}</fonts>", self.fonts.len(), self.fonts.concat()));
        s.push_str(&format!("<fills count=\"{}\">{}</fills>", self.fills.len(), self.fills.concat()));
        s.push_str(&format!("<borders count=\"{}\">{}</borders>", self.borders.len(), self.borders.concat()));
        s.push_str("<cellStyleXfs count=\"1\"><xf numFmtId=\"0\" fontId=\"0\" fillId=\"0\" borderId=\"0\"/></cellStyleXfs>");
        s.push_str(&format!("<cellXfs count=\"{}\">{}</cellXfs>", self.xfs.len(), self.xfs.concat()));
        s.push_str("<cellStyles count=\"1\"><cellStyle name=\"Normal\" xfId=\"0\" builtinId=\"0\"/></cellStyles>");
        if !self.dxfs.is_empty() {
            s.push_str(&format!("<dxfs count=\"{}\">{}</dxfs>", self.dxfs.len(), self.dxfs.concat()));
        }
        s.push_str("</styleSheet>");
        s
    }
}

/// The values a filter lets through, as an element; `pre` goes before its names.
pub fn filter_list(pre: &str, sheet: &Sheet, values: &BTreeMap<String, Value>, col: u32, chosen: &[String]) -> String {
    use crate::workbook::FilterWord;
    let (mut texts, mut days) = (String::new(), String::new());
    for w in crate::workbook::filter_words(sheet, values, col, chosen) {
        match w {
            FilterWord::Text(t) if t.is_empty() => {}
            FilterWord::Text(t) => texts.push_str(&format!("<{pre}filter val=\"{}\"/>", xml_escape(&t))),
            FilterWord::Day(y, m, d) => days.push_str(&format!("<{pre}dateGroupItem year=\"{y}\" month=\"{m}\" day=\"{d}\" dateTimeGrouping=\"day\"/>")),
        }
    }
    let blank = if chosen.iter().any(String::is_empty) { " blank=\"1\"" } else { "" };
    format!("<{pre}filters{blank}>{texts}{days}</{pre}filters>")
}

/// What a filter asks of the values it lets through, as an element.
pub fn filter_asked(pre: &str, first: &str, second: Option<&(bool, String)>) -> String {
    let one = |c: &str| {
        let (op, val) = split_condition(c);
        format!("<{pre}customFilter operator=\"{op}\" val=\"{}\"/>", xml_escape(&val))
    };
    let both = if second.is_some_and(|s| s.0) { " and=\"1\"" } else { "" };
    format!("<{pre}customFilters{both}>{}{}</{pre}customFilters>", one(first), second.map_or(String::new(), |s| one(&s.1)))
}

/// The whole workbook as `.xlsx` bytes.
pub fn export(wb: &Workbook) -> Result<Vec<u8>, String> {
    // The styles of tables are written into their cells.
    let baked = wb.has_banding().then(|| { let mut b = wb.clone(); b.bake(); b });
    let wb = baked.as_ref().unwrap_or(wb);
    let long = wb.sheets.iter().any(|s| s.name.chars().count() > crate::workbook::MAX_NAME_LEN).then(|| { let mut b = wb.clone(); b.shorten_names(); b });
    let wb = long.as_ref().unwrap_or(wb);
    let far = crate::outside::spoken(wb, false);
    let wb = far.as_ref().unwrap_or(wb);
    let spoken = rules::spoken(wb, false);
    let wb = spoken.as_ref().unwrap_or(wb);
    let values = wb.evaluate();
    let forms = engine::Forms::new(wb, false);
    let mut styles = Styles::with(wb.font.as_ref());
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let opts = zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    let put = |zip: &mut zip::ZipWriter<Cursor<Vec<u8>>>, name: &str, body: &str| -> Result<(), String> {
        zip.start_file(name, opts).map_err(|e| e.to_string())?;
        zip.write_all(body.as_bytes()).map_err(|e| e.to_string())
    };

    let mut overrides = String::new();
    let mut sheet_entries = String::new();
    let mut wb_rels = String::new();
    let mut defined = String::new();
    let mut chart_no = 0usize;
    let mut drawing_no = 0usize;
    for (si, sheet) in wb.sheets.iter().enumerate() {
        let n = si + 1;
        let hidden = crate::workbook::unseen_rows(sheet, &values[si]);
        let mut drawing_rel = None;
        if !sheet.charts.is_empty() {
            drawing_no += 1;
            let (drawing, rels, charts) = drawing_xml(sheet, &mut chart_no);
            put(&mut zip, &format!("xl/drawings/drawing{drawing_no}.xml"), &drawing)?;
            put(&mut zip, &format!("xl/drawings/_rels/drawing{drawing_no}.xml.rels"), &rels)?;
            overrides.push_str(&format!(
                "<Override PartName=\"/xl/drawings/drawing{drawing_no}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawing+xml\"/>"
            ));
            for (no, xml) in charts {
                put(&mut zip, &format!("xl/charts/chart{no}.xml"), &xml)?;
                overrides.push_str(&format!(
                    "<Override PartName=\"/xl/charts/chart{no}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.drawingml.chart+xml\"/>"
                ));
            }
            drawing_rel = Some("rId1");
        }
        let own = extras::xlsx::write(&sheet.extras, n);
        if drawing_rel.is_some() || !own.rels.is_empty() {
            const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
            let first = drawing_rel.map_or(String::new(), |id| format!("<Relationship Id=\"{id}\" Type=\"{REL}/drawing\" Target=\"../drawings/drawing{drawing_no}.xml\"/>"));
            let rest: String = own.rels.iter().enumerate().map(|(i, (kind, to, outside))| format!("<Relationship Id=\"rIdX{}\" Type=\"{REL}/{kind}\" Target=\"{}\"{}/>", i + 1, xml_escape(to), if *outside { " TargetMode=\"External\"" } else { "" })).collect();
            put(&mut zip, &format!("xl/worksheets/_rels/sheet{n}.xml.rels"), &format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"{NS_PKG_R}\">{first}{rest}</Relationships>"))?;
        }
        for (name, body) in &own.parts {
            put(&mut zip, name, body)?;
        }
        overrides.push_str(&own.overrides);
        let xml = sheet_xml(sheet, &values[si], &hidden, &mut styles, (&forms, si), si == wb.active, drawing_rel, &own);
        put(&mut zip, &format!("xl/worksheets/sheet{n}.xml"), &xml)?;
        overrides.push_str(&format!(
            "<Override PartName=\"/xl/worksheets/sheet{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
        ));
        sheet_entries.push_str(&format!("<sheet name=\"{}\" sheetId=\"{n}\"{} r:id=\"rId{n}\"/>", xml_escape(&sheet.name), if sheet.hidden && si != wb.active { " state=\"hidden\"" } else { "" }));
        wb_rels.push_str(&format!(
            "<Relationship Id=\"rId{n}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{n}.xml\"/>"
        ));
        defined.push_str(&setup::xlsx::names(sheet, si));
        if let Some((a, b)) = sheet.filter.as_ref().and_then(|f| parse_range(&f.range, sheet.rows)) {
            defined.push_str(&format!(
                "<definedName name=\"_xlnm._FilterDatabase\" localSheetId=\"{si}\" hidden=\"1\">{}!{}:{}</definedName>",
                xml_escape(&engine::quote_sheet(&sheet.name)),
                abs_ref(a),
                abs_ref(b)
            ));
        }
    }
    // The ones programs keep for themselves are written where they belong.
    for n in wb.names.iter().filter(|n| !n.name.starts_with("_xlnm.")) {
        let id = n.sheet.as_deref().and_then(|s| wb.sheets.iter().position(|w| w.name == s));
        if n.sheet.is_some() && id.is_none() {
            continue;
        }
        defined.push_str(&format!("<definedName name=\"{}\"{}>{}</definedName>", xml_escape(&n.name), id.map_or(String::new(), |i| format!(" localSheetId=\"{i}\"")), xml_escape(&formula_out(&format!("={}", engine::rebase(&n.body, n.base, Pos { row: 1, col: 0 }))))));
    }
    let count = wb.sheets.len();
    wb_rels.push_str(&format!(
        "<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>",
        count + 1
    ));
    let mut far = String::new();
    for (i, (part, file)) in crate::outside::write_xlsx(&wb.outside).into_iter().enumerate() {
        const REL: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
        let (n, id) = (i + 1, count + 2 + i);
        put(&mut zip, &format!("xl/externalLinks/externalLink{n}.xml"), &part)?;
        put(&mut zip, &format!("xl/externalLinks/_rels/externalLink{n}.xml.rels"), &format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"{NS_PKG_R}\"><Relationship Id=\"rId1\" Type=\"{REL}/externalLinkPath\" Target=\"{}\" TargetMode=\"External\"/></Relationships>", xml_escape(&file)))?;
        overrides.push_str(&format!("<Override PartName=\"/xl/externalLinks/externalLink{n}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.externalLink+xml\"/>"));
        wb_rels.push_str(&format!("<Relationship Id=\"rId{id}\" Type=\"{REL}/externalLink\" Target=\"externalLinks/externalLink{n}.xml\"/>"));
        far.push_str(&format!("<externalReference r:id=\"rId{id}\"/>"));
    }
    if !far.is_empty() {
        far = format!("<externalReferences>{far}</externalReferences>");
    }
    let round = wb.round.as_ref().map_or(String::new(), |r| format!(" iterate=\"1\" iterateCount=\"{}\" iterateDelta=\"{}\"", r.times, r.change));
    let shown = if wb.as_shown { " fullPrecision=\"0\"" } else { "" };
    let workbook = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<workbook xmlns=\"{NS_MAIN}\" xmlns:r=\"{NS_R}\">{}{}<bookViews><workbookView activeTab=\"{}\"/></bookViews><sheets>{sheet_entries}</sheets>{far}{}<calcPr calcId=\"191029\" fullCalcOnLoad=\"1\"{round}{shown}/></workbook>",
        if wb.date1904 { "<workbookPr date1904=\"1\"/>" } else { "" },
        wb.guard.as_ref().map(setup::xlsx::book).unwrap_or_default(),
        wb.active.min(count.saturating_sub(1)),
        if defined.is_empty() { String::new() } else { format!("<definedNames>{defined}</definedNames>") }
    );
    put(&mut zip, "xl/workbook.xml", &workbook)?;
    put(
        &mut zip,
        "xl/_rels/workbook.xml.rels",
        &format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"{NS_PKG_R}\">{wb_rels}</Relationships>"),
    )?;
    put(&mut zip, "xl/styles.xml", &styles.xml())?;
    put(
        &mut zip,
        "_rels/.rels",
        &format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"{NS_PKG_R}\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>"),
    )?;
    put(
        &mut zip,
        "[Content_Types].xml",
        &format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Default Extension=\"vml\" ContentType=\"application/vnd.openxmlformats-officedocument.vmlDrawing\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/styles.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml\"/>{overrides}</Types>"
        ),
    )?;
    let cursor = zip.finish().map_err(|e| e.to_string())?;
    Ok(cursor.into_inner())
}

#[allow(clippy::too_many_arguments)]
fn sheet_xml(
    sheet: &Sheet,
    values: &BTreeMap<String, Value>,
    hidden: &std::collections::BTreeSet<u32>,
    styles: &mut Styles,
    forms: (&engine::Forms, usize),
    selected: bool,
    drawing: Option<&str>,
    own: &extras::xlsx::Made,
) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    s.push_str(&format!("<worksheet xmlns=\"{NS_MAIN}\" xmlns:r=\"{NS_R}\">"));
    let up = &sheet.setup;
    s.push_str(&setup::xlsx::head(up));
    let filled = crate::eval::filled(&sheet.cells, Some(&sheet.arrays.0));
    let (max_r, max_c) = sheet.used_extent();
    if max_r > 0 {
        s.push_str(&format!("<dimension ref=\"A1:{}\"/>", ref_name(Pos { row: max_r, col: max_c.saturating_sub(1) })));
    }
    s.push_str(&format!("<sheetViews><sheetView workbookViewId=\"0\"{}{}>", if selected { " tabSelected=\"1\"" } else { "" }, setup::xlsx::view(up)));
    let Freeze { rows: fr, cols: fc } = sheet.freeze;
    if fr > 0 || fc > 0 {
        let pane = match (fr > 0, fc > 0) {
            (true, true) => "bottomRight",
            (true, false) => "bottomLeft",
            _ => "topRight",
        };
        s.push_str("<pane");
        if fc > 0 { s.push_str(&format!(" xSplit=\"{fc}\"")); }
        if fr > 0 { s.push_str(&format!(" ySplit=\"{fr}\"")); }
        s.push_str(&format!(" topLeftCell=\"{}\" activePane=\"{pane}\" state=\"frozen\"/>", ref_name(Pos { row: fr + 1, col: fc })));
    }
    s.push_str("</sheetView></sheetViews>");
    s.push_str(&format!("<sheetFormatPr defaultColWidth=\"{}\" defaultRowHeight=\"{}\"{}{}/>", px_to_width(DEFAULT_COL_PX), DEFAULT_ROW_PX as f64 * 0.75, if sheet.hidden_rest.is_some() { " zeroHeight=\"1\"" } else { "" }, setup::xlsx::depths(up)));
    let laid = Laid::of(sheet);
    if !sheet.col_widths.is_empty() || !sheet.hidden_cols.is_empty() || !laid.cols.is_empty() || !up.cols.is_empty() {
        s.push_str("<cols>");
        let mut widths: BTreeMap<u32, u32> = sheet.col_widths.iter().filter_map(|(k, w)| Some((k.parse().ok()?, *w))).collect();
        for c in &sheet.hidden_cols {
            widths.entry(*c).or_insert(DEFAULT_COL_PX);
        }
        // Columns alike together, where a width or a look begins or ends.
        let mut cuts: BTreeSet<u32> = widths.keys().flat_map(|c| [*c, c + 1]).collect();
        cuts.extend(laid.cols.iter().flat_map(|c| [c.0, c.1 + 1]));
        cuts.extend(up.cols.iter().flat_map(|g| [g.from, g.to + 1, g.to + 2]).filter(|c| *c <= MAX_COLS));
        for (c, next) in cuts.iter().zip(cuts.iter().skip(1)) {
            let look = laid.cols.iter().find(|s| (s.0..=s.1).contains(c)).map(|s| styles.xf(&s.2));
            let own = widths.get(c);
            let group = setup::xlsx::line(&up.cols, *c);
            if look.is_none() && own.is_none() && group.is_empty() {
                continue;
            }
            let hidden = if sheet.hidden_cols.contains(c) { " hidden=\"1\"" } else { "" };
            let width = own.map_or(String::new(), |w| format!(" width=\"{}\" customWidth=\"1\"", px_to_width(*w)));
            let style = look.map_or(String::new(), |n| format!(" style=\"{n}\""));
            s.push_str(&format!("<col min=\"{}\" max=\"{next}\"{width}{style}{hidden}{group}/>", c + 1));
        }
        s.push_str("</cols>");
    }
    // Rows holding a cell, a format, a height or a hidden mark.
    let mut by_row: BTreeMap<u32, BTreeMap<u32, ()>> = BTreeMap::new();
    for k in sheet.cells.keys().chain(sheet.formats.keys()) {
        if let Some(p) = parse_ref(k) {
            by_row.entry(p.row).or_default().insert(p.col, ());
        }
    }
    for k in sheet.row_heights.keys() {
        if let Ok(r) = k.parse::<u32>() {
            by_row.entry(r).or_default();
        }
    }
    for r in hidden.iter().chain(laid.rows.keys()) {
        by_row.entry(*r).or_default();
    }
    // Where the others are hidden, those that show are all named.
    if let Some(from) = sheet.hidden_rest {
        for r in (1..=sheet.rows.max(from - 1)).filter(|r| !hidden.contains(r)) {
            by_row.entry(r).or_default();
        }
    }
    for r in setup::xlsx::lines(&up.rows).into_iter().filter(|r| *r < MAX_ROWS) {
        by_row.entry(r + 1).or_default();
    }
    for (r, c) in &laid.cells {
        by_row.entry(*r).or_default().insert(*c, ());
    }
    s.push_str("<sheetData>");
    for (row, cols) in &by_row {
        s.push_str(&format!("<row r=\"{row}\""));
        if let Some(h) = sheet.row_heights.get(&row.to_string()) {
            s.push_str(&format!(" ht=\"{}\" customHeight=\"1\"", (*h as f64 * 0.75 * 100.0).round() / 100.0));
        }
        if hidden.contains(row) {
            s.push_str(" hidden=\"1\"");
        }
        s.push_str(&setup::xlsx::line(&up.rows, row - 1));
        let row_look = laid.rows.get(row);
        if let Some(f) = row_look {
            s.push_str(&format!(" s=\"{}\" customFormat=\"1\"", f.as_ref().map_or(0, |f| styles.xf(f))));
        }
        s.push('>');
        for col in cols.keys() {
            let key = ref_name(Pos { row: *row, col: *col });
            let raw = sheet.cells.get(&key).map(String::as_str).unwrap_or("");
            let mut fmt = sheet.look(&key).cloned().unwrap_or_default();
            if fmt.num.is_none() {
                fmt.num = implied_format(raw);
            }
            let style = if fmt.is_empty() { 0 } else { styles.xf(&fmt) };
            let sattr = if style == 0 { String::new() } else { format!(" s=\"{style}\"") };
            let (raw, array) = written(sheet, forms.0, forms.1, &key, raw, values, &filled);
            let area = array.map(|(r, c)| if (r, c) == (1, 1) { key.clone() } else { parse_ref(&key).map_or(key.clone(), |p| format!("{key}:{}", ref_name(Pos { row: p.row + r - 1, col: p.col + c - 1 }))) });
            match sheet.letters(&key) {
                Some(l) => s.push_str(&format!("<c r=\"{key}\"{sattr} t=\"inlineStr\"><is>{}</is></c>", crate::rich::xlsx(&l, &styles.font, ""))),
                None => s.push_str(&cell_xml(&key, &raw, values.get(&key), &sattr, area.as_deref())),
            }
        }
        s.push_str("</row>");
    }
    s.push_str("</sheetData>");
    s.push_str(&setup::xlsx::guard(up));
    if let Some(f) = &sheet.filter {
        if let Some((a, b)) = parse_range(&f.range, sheet.rows) {
            s.push_str(&format!("<autoFilter ref=\"{}:{}\"", ref_name(a), ref_name(b)));
            if f.columns.is_empty() {
                s.push_str("/>");
            } else {
                s.push('>');
                for (letter, fc) in &f.columns {
                    let Some(c) = crate::workbook::col_index(letter) else { continue };
                    if c < a.col || c > b.col {
                        continue;
                    }
                    s.push_str(&format!("<filterColumn colId=\"{}\">", c - a.col));
                    if let Some(vals) = &fc.values {
                        s.push_str(&filter_list("", sheet, values, c, vals));
                    } else if let Some(cond) = &fc.condition {
                        s.push_str(&filter_asked("", cond, fc.second.as_ref()));
                    }
                    s.push_str("</filterColumn>");
                }
                s.push_str("</autoFilter>");
            }
        }
    }
    if !sheet.merged.is_empty() {
        s.push_str(&format!("<mergeCells count=\"{}\">", sheet.merged.len()));
        for (a, b) in &sheet.merged {
            s.push_str(&format!("<mergeCell ref=\"{}:{}\"/>", ref_name(*a), ref_name(*b)));
        }
        s.push_str("</mergeCells>");
    }
    let (conditions, extension) = rules::xlsx::write(sheet, forms.1, styles);
    s.push_str(&conditions);
    s.push_str(&own.checks);
    s.push_str(&own.links);
    s.push_str(&setup::xlsx::page(up));
    if let Some(id) = drawing {
        s.push_str(&format!("<drawing r:id=\"{id}\"/>"));
    }
    s.push_str(&own.drawing);
    let extension = extension + &extras::sparks::write_xlsx(&sheet.extras.sparks, &sheet.name);
    if !extension.is_empty() {
        s.push_str(&format!("<extLst>{extension}</extLst>"));
    }
    s.push_str("</worksheet>");
    s
}

/// The looks of a sheet's columns and rows as `.xlsx` has them: a column's goes all the
/// way down, a row's wins over it, and a cell in the file has only its own.
#[derive(Default)]
struct Laid {
    cols: Vec<Span>,
    rows: BTreeMap<u32, Option<std::sync::Arc<CellFormat>>>,
    /// Cells that would look like nothing or like their column.
    cells: BTreeSet<(u32, u32)>,
}

impl Laid {
    /// So many cells and rows are written for the looks of empty ones.
    const MOST: usize = 200_000;

    fn of(sheet: &Sheet) -> Laid {
        let (mut out, u) = (Laid::default(), &sheet.under);
        if u.is_empty() {
            return out;
        }
        // The rows at the foot of the sheet say what the columns look like; the last ones of
        // all may be apart.
        let foot = u.rows.iter().filter(|r| r.1 .0 + 1000 >= MAX_ROWS).max_by_key(|r| r.1 .0 - r.0).filter(|r| r.1 .0 > *r.0);
        let (from, to) = foot.map_or((u.after + 1, MAX_ROWS), |(lo, (hi, _))| (*lo, *hi));
        if from as usize <= Self::MOST {
            out.cols = foot.map_or(&u.cols, |f| &f.1 .1).clone();
        }
        if !out.cols.is_empty() {
            // The other rows do not look like that.
            out.rows.extend((1..from).chain(to + 1..=MAX_ROWS).map(|r| (r, None)));
        }
        for (lo, (hi, l)) in u.rows.iter().filter(|r| foot.is_none_or(|f| f.0 != r.0)) {
            // As the columns are: nothing to say.
            if !out.cols.is_empty() && *l == out.cols {
                (*lo..=*hi).for_each(|r| drop(out.rows.remove(&r)));
                continue;
            }
            // Too many cells to write one by one: after the first rows the look most of each has
            // is the row's.
            let mut hi = hi;
            let near = lo.saturating_add(499);
            let wide: usize = l.iter().map(|s| (s.1 - s.0 + 1) as usize).sum();
            if (*hi - *lo) as usize * wide > Self::MOST / 4 && *hi > near {
                if let Some(s) = l.iter().max_by_key(|s| s.1 - s.0) {
                    out.rows.extend((near + 1..=*hi).map(|r| (r, Some(s.2.clone()))));
                    hi = &near;
                }
            }
            for row in *lo..=*hi {
                if out.rows.len() + out.cells.len() > Self::MOST {
                    return out;
                }
                match l.as_slice() {
                    [(0, last, f)] if *last + 1 >= MAX_COLS => drop(out.rows.insert(row, Some(f.clone()))),
                    _ => {
                        if !out.cols.is_empty() {
                            out.rows.insert(row, None);
                        }
                        out.cells.extend(l.iter().flat_map(|s| s.0..=s.1).take(Self::MOST - out.cells.len().min(Self::MOST)).map(|c| (row, c)));
                    }
                }
            }
        }
        out
    }
}

/// Whether a part can be read, its names too.
pub fn reads(part: &[u8]) -> bool {
    std::str::from_utf8(part).is_ok_and(|s| Document::parse(s.trim_start_matches('\u{feff}')).is_ok())
}

pub fn split_condition(cond: &str) -> (&'static str, String) {
    let c = cond.trim();
    for (sym, op) in [("<=", "lessThanOrEqual"), (">=", "greaterThanOrEqual"), ("<>", "notEqual"), ("<", "lessThan"), (">", "greaterThan"), ("=", "equal")] {
        if let Some(rest) = c.strip_prefix(sym) {
            return (op, rest.trim().to_string());
        }
    }
    ("equal", c.to_string())
}

fn join_condition(op: &str, val: &str) -> String {
    let sym = match op {
        "lessThanOrEqual" => "<=",
        "greaterThanOrEqual" => ">=",
        "notEqual" => "<>",
        "lessThan" => "<",
        "greaterThan" => ">",
        _ => "=",
    };
    format!("{sym}{val}")
}

/// Whether a formula is one an .xlsx file itself brought, moved or not: the program that
/// wrote it can read it, whatever it looks like here. (`=SUM()` is fine in an .ods only.)
fn told(sheet: &Sheet, raw: &str) -> bool {
    // The same but for which cells it is about.
    let bones = |s: &str| {
        let mut p = engine::formula_pieces(s);
        p.iter_mut().for_each(|p| if let engine::Piece::Ref { word, .. } = p { word.clear() });
        engine::join_pieces(&p)
    };
    !sheet.kept.1 && sheet.kept.0.values().any(|k| k.raw == raw || bones(&k.raw) == bones(raw))
}

/// Whether formulas of an .ods file are not formulas in an .xlsx ([`written`]).
pub fn leaves_formulas(wb: &Workbook) -> bool {
    let forms = engine::Forms::new(wb, false);
    wb.sheets.iter().enumerate().filter(|s| s.1.kept.1).any(|(i, s)| s.kept.0.iter().any(|(key, k)| s.cells.get(key) == Some(&k.raw) && parse_ref(key).is_some_and(|p| forms.refused(&k.raw, i, p))))
}

/// A cell's text as files have it: a formula that would leave an `.xlsx` damaged for other
/// programs is text there, and what it comes to when it is one of an .ods. And the rows and columns it fills when it is an array
/// formula; one of the cells such a formula fills holds its value.
#[allow(clippy::too_many_arguments)]
pub fn written<'r>(sheet: &Sheet, forms: &engine::Forms, at: usize, key: &str, raw: &'r str, values: &BTreeMap<String, Value>, filled: &HashMap<&str, (Pos, usize, usize)>) -> (std::borrow::Cow<'r, str>, Option<(u32, u32)>) {
    if filled.contains_key(key) {
        return (values.get(key).map_or(raw.into(), |v| value_text(v).into()), None);
    }
    if !raw.trim_start().starts_with('=') {
        return (raw.into(), None);
    }
    if parse_ref(key).is_some_and(|p| !forms.ods() && forms.refused(raw, at, p)) && !told(sheet, raw) {
        let known = sheet.kept.0.get(key).filter(|k| sheet.kept.1 && k.raw == raw && !matches!(k.value, Value::Error(_)));
        return (known.map_or_else(|| format!("'{raw}"), |k| value_text(&k.value)).into(), None);
    }
    let (f, list) = parse_ref(key).map_or((raw.to_string(), false), |p| forms.write(raw, at, p));
    // Without the cells that are their own by now.
    let whole = || sheet.arrays.0.get(key).is_some_and(|a| a.held.iter().all(|h| filled.contains_key(h.0.as_str())));
    let array = sheet.array_at(key).map(|a| if whole() { a } else { (1, 1) });
    (f.into(), array.or(list.then_some((1, 1))))
}

/// `array`: the cells an array formula fills.
fn cell_xml(key: &str, raw: &str, value: Option<&Value>, sattr: &str, array: Option<&str>) -> String {
    let t = raw.trim();
    if t.is_empty() {
        return format!("<c r=\"{key}\"{sattr}/>");
    }
    if t.starts_with('=') {
        let f = format!("<f{}>{}</f>", array.map_or(String::new(), |a| format!(" t=\"array\" ref=\"{a}\"")), xml_escape(&formula_out(t)));
        return match value {
            Some(Value::Number(n)) => format!("<c r=\"{key}\"{sattr}>{f}<v>{}</v></c>", engine::format_number(*n)),
            Some(Value::Bool(b)) => format!("<c r=\"{key}\"{sattr} t=\"b\">{f}<v>{}</v></c>", u8::from(*b)),
            Some(Value::Error(e)) => format!("<c r=\"{key}\"{sattr} t=\"e\">{f}<v>{}</v></c>", e.file_code()),
            Some(Value::Text(s)) => format!("<c r=\"{key}\"{sattr} t=\"str\">{f}<v>{}</v></c>", xml_escape(s)),
            _ => format!("<c r=\"{key}\"{sattr}>{f}</c>"),
        };
    }
    match engine::parse_value(raw) {
        Value::Number(n) => format!("<c r=\"{key}\"{sattr}><v>{}</v></c>", engine::format_number(n)),
        Value::Bool(b) => format!("<c r=\"{key}\"{sattr} t=\"b\"><v>{}</v></c>", u8::from(b)),
        Value::Error(e) => format!("<c r=\"{key}\"{sattr} t=\"e\"><v>{}</v></c>", e.file_code()),
        Value::Text(s) => format!("<c r=\"{key}\"{sattr} t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>", xml_escape(&s)),
        _ => format!("<c r=\"{key}\"{sattr}/>"),
    }
}

/// The drawing part of a sheet with its charts: (drawing xml, its rels,
/// [(chart number, chart xml)]).
fn drawing_xml(sheet: &Sheet, chart_no: &mut usize) -> (String, String, Vec<(usize, String)>) {
    let mut d = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<xdr:wsDr xmlns:xdr=\"{NS_XDR}\" xmlns:a=\"{NS_A}\">");
    let mut rels = format!("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<Relationships xmlns=\"{NS_PKG_R}\">");
    let mut charts = Vec::new();
    for (i, chart) in sheet.charts.iter().enumerate() {
        *chart_no += 1;
        let at = parse_ref(&chart.anchor).unwrap_or(Pos { row: 2, col: 4 });
        let rid = format!("rId{}", i + 1);
        d.push_str(&format!(
            "<xdr:oneCellAnchor><xdr:from><xdr:col>{}</xdr:col><xdr:colOff>0</xdr:colOff><xdr:row>{}</xdr:row><xdr:rowOff>0</xdr:rowOff></xdr:from><xdr:ext cx=\"{}\" cy=\"{}\"/>\
             <xdr:graphicFrame macro=\"\"><xdr:nvGraphicFramePr><xdr:cNvPr id=\"{}\" name=\"{}\"/><xdr:cNvGraphicFramePr/></xdr:nvGraphicFramePr>\
             <xdr:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"0\" cy=\"0\"/></xdr:xfrm><a:graphic><a:graphicData uri=\"{NS_C}\">\
             <c:chart xmlns:c=\"{NS_C}\" xmlns:r=\"{NS_R}\" r:id=\"{rid}\"/></a:graphicData></a:graphic></xdr:graphicFrame><xdr:clientData/></xdr:oneCellAnchor>",
            at.col,
            at.row - 1,
            chart.width as i64 * EMU_PER_PX,
            chart.height as i64 * EMU_PER_PX,
            i + 2,
            xml_escape(&format!("Chart {}", i + 1)),
        ));
        rels.push_str(&format!(
            "<Relationship Id=\"{rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/chart\" Target=\"../charts/chart{}.xml\"/>",
            chart_no
        ));
        charts.push((*chart_no, chart_xml(sheet, chart)));
    }
    d.push_str("</xdr:wsDr>");
    rels.push_str("</Relationships>");
    (d, rels, charts)
}

pub fn chart_xml(sheet: &Sheet, chart: &Chart) -> String {
    let look = chart.laid(sheet.rows);
    let plot = crate::chart::plot_xlsx(&sheet.name, chart, &look);
    let axes = crate::chart::axes_xlsx(chart, &look);
    let title = if chart.title.trim().is_empty() {
        "<c:autoTitleDeleted val=\"1\"/>".to_string()
    } else {
        format!(
            "<c:title><c:tx><c:rich><a:bodyPr/><a:p><a:r><a:t>{}</a:t></a:r></a:p></c:rich></c:tx><c:overlay val=\"0\"/></c:title><c:autoTitleDeleted val=\"0\"/>",
            xml_escape(&chart.title)
        )
    };
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n<c:chartSpace xmlns:c=\"{NS_C}\" xmlns:a=\"{NS_A}\" xmlns:r=\"{NS_R}\"><c:roundedCorners val=\"0\"/><c:chart>{title}<c:plotArea><c:layout/>{plot}{axes}</c:plotArea>{}<c:plotVisOnly val=\"1\"/></c:chart></c:chartSpace>",
        if look.legend { format!("<c:legend><c:legendPos val=\"{}\"/><c:overlay val=\"0\"/></c:legend>", match look.corner.as_str() { "" if chart.kind == "pie" => "r", "" => "b", c => c }) } else { String::new() }
    )
}

/* ── import ─────────────────────────────────────────────────── */

pub(crate) fn attr<'a>(n: &Node<'a, '_>, name: &str) -> Option<&'a str> {
    n.attribute(name)
}

pub(crate) fn child<'a, 'i>(n: &Node<'a, 'i>, ns: &str, name: &str) -> Option<Node<'a, 'i>> {
    n.children().find(|c| c.has_tag_name((ns, name)))
}

/// The children called `name`; one wrapped in alternatives for newer programs counts as
/// what it is for the others.
pub(crate) fn children<'a, 'i>(n: &Node<'a, 'i>, ns: &'a str, name: &'a str) -> impl Iterator<Item = Node<'a, 'i>> + 'a
where
    'i: 'a,
{
    n.children().filter_map(move |c| {
        if c.tag_name().name() != "AlternateContent" {
            return c.has_tag_name((ns, name)).then_some(c);
        }
        let pick = |w: &str| c.children().find(|k| k.tag_name().name() == w).and_then(|k| k.children().find(|k| k.has_tag_name((ns, name))));
        pick("Fallback").or_else(|| pick("Choice"))
    })
}

/// Every `<t>` text under a node (rich text runs joined; phonetic runs out).
pub(crate) fn all_text(n: &Node) -> String {
    n.descendants()
        .filter(|d| d.has_tag_name((NS_MAIN, "t")) && !d.ancestors().any(|a| a.has_tag_name((NS_MAIN, "rPh"))))
        .filter_map(|d| d.text())
        .collect()
}

/// A cell's address over the whole of what the format allows (three letters).
fn wide_ref(s: &str) -> Option<Pos> {
    let s = s.replace('$', "");
    let n = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    if n == 0 || n > 3 {
        return None;
    }
    let col = s[..n].bytes().fold(0u32, |a, b| a * 26 + (b.to_ascii_uppercase() - b'A' + 1) as u32) - 1;
    s[n..].parse().ok().filter(|r| *r > 0).map(|row| Pos { row, col })
}

/// Whether a part is a sheet this app shows: one of cells, or one that is all chart, which
/// is shown as a sheet with that chart on it.
pub fn is_sheet(xml: &str) -> bool {
    matches!(root(xml), "worksheet" | "chartsheet" | "")
}

/// The name of the outermost element, without reading the rest: a sheet may be large.
fn root(xml: &str) -> &str {
    let mut rest = xml;
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        let end = match rest {
            r if r.starts_with("<?") => "?>",
            r if r.starts_with("<!--") => "-->",
            r if r.starts_with("<!") => ">",
            r => {
                let name = r[1..].split(|c: char| c.is_whitespace() || matches!(c, '/' | '>')).next().unwrap_or_default();
                return name.rsplit(':').next().unwrap_or(name);
            }
        };
        let Some(to) = rest.find(end) else { break };
        rest = &rest[to + end.len()..];
    }
    ""
}

/// Whether a sheet is all chart.
pub fn all_chart(xml: &str) -> bool {
    root(xml) == "chartsheet"
}

/// Resolve a relationship target relative to the part that names it.
fn resolve(base_dir: &str, target: &str) -> String {
    if let Some(abs) = target.strip_prefix('/') {
        return abs.to_string();
    }
    let mut parts: Vec<&str> = base_dir.split('/').filter(|p| !p.is_empty()).collect();
    for seg in target.split('/') {
        match seg {
            ".." => {
                parts.pop();
            }
            "." | "" => {}
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn rels_part(part: &str) -> String {
    match part.rsplit_once('/') {
        Some((dir, file)) => format!("{dir}/_rels/{file}.rels"),
        None => format!("_rels/{part}.rels"),
    }
}

fn rels_of(archive: &mut zip::ZipArchive<Cursor<&[u8]>>, part: &str) -> Result<HashMap<String, String>, String> {
    let (dir, path) = (part.rsplit_once('/').map_or("", |p| p.0), rels_part(part));
    let Some(text) = zip_text(archive, &path) else { return Ok(HashMap::new()) };
    let text = text?;
    let doc = Document::parse(&text).map_err(|e| format!("bad {path}: {e}"))?;
    Ok(doc
        .descendants()
        .filter(|n| n.has_tag_name((NS_PKG_R, "Relationship")))
        .filter_map(|n| Some((attr(&n, "Id")?.to_string(), resolve(dir, attr(&n, "Target")?))))
        .collect())
}

/// The colors a file names by number: those of its theme.
#[derive(Clone)]
pub struct Theme(Vec<u32>);

impl Default for Theme {
    fn default() -> Self {
        Theme(vec![0xffffff, 0x000000, 0xeeece1, 0x1f497d, 0x4f81bd, 0xc0504d, 0x9bbb59, 0x8064a2, 0x4bacc6, 0xf79646, 0x0000ff, 0x800080])
    }
}

impl Theme {
    /// From a theme part. Cells count light before dark, the part the other way round.
    pub fn read(xml: &str) -> Theme {
        let mut t = Theme::default();
        let Ok(doc) = Document::parse(xml) else { return t };
        let Some(s) = doc.descendants().find(|n| n.has_tag_name((NS_A, "clrScheme"))) else { return t };
        for (i, name) in ["lt1", "dk1", "lt2", "dk2", "accent1", "accent2", "accent3", "accent4", "accent5", "accent6", "hlink", "folHlink"].iter().enumerate() {
            let c = child(&s, NS_A, name).and_then(|c| c.children().find(Node::is_element));
            if let Some(v) = c.and_then(|c| attr(&c, "lastClr").or_else(|| attr(&c, "val")).and_then(|v| u32::from_str_radix(v, 16).ok())) {
                t.0[i] = v & 0xffffff;
            }
        }
        t
    }

    /// By the name a drawing calls it.
    pub(crate) fn named(&self, name: &str) -> Option<u32> {
        let i = match name {
            "lt1" | "bg1" => 0,
            "dk1" | "tx1" => 1,
            "lt2" | "bg2" => 2,
            "dk2" | "tx2" => 3,
            "hlink" => 10,
            "folHlink" => 11,
            n => 3 + n.strip_prefix("accent")?.parse::<usize>().ok().filter(|n| (1..=6).contains(n))?,
        };
        self.0.get(i).copied()
    }
}

/// A color made lighter (`tint` over 0) or darker.
pub(crate) fn tinted(c: u32, tint: f64) -> u32 {
    if tint == 0.0 {
        return c;
    }
    let v = [16, 8, 0].map(|s| f64::from(c >> s & 255) / 255.0);
    let (lo, hi) = (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]));
    let l = (lo + hi) / 2.0;
    let new = if tint < 0.0 { l * (1.0 + tint) } else { l + (1.0 - l) * tint }.clamp(0.0, 1.0);
    // The same hue and saturation with another lightness.
    let span = |l: f64| 1.0 - (2.0 * l - 1.0).abs();
    let k = if span(l) > 1e-9 { span(new) / span(l) } else { 0.0 };
    v.iter().fold(0, |out, x| out << 8 | ((new + (x - l) * k).clamp(0.0, 1.0) * 255.0).round() as u32)
}

pub(crate) fn css(c: u32) -> String {
    format!("#{:06x}", c & 0xffffff)
}

/// What a color element says; nothing for the one text and lines have by themselves.
pub(crate) fn color_of(n: Option<Node>, theme: &Theme, own: &[u32]) -> Option<String> {
    let n = n?;
    if matches!(attr(&n, "auto"), Some("1" | "true")) {
        return None;
    }
    let tint = attr(&n, "tint").and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0).clamp(-1.0, 1.0);
    let number = |k: &str| attr(&n, k).and_then(|v| v.parse::<usize>().ok());
    let c = if let Some(c) = attr(&n, "rgb").and_then(clean_color) {
        u32::from_str_radix(&c[1..], 16).ok()?
    } else if let Some(i) = number("theme") {
        *theme.0.get(i)?
    } else {
        let i = number("indexed")?;
        match own.get(i) {
            Some(c) => *c,
            // The first eight are there twice.
            None => *crate::numfmt::PALETTE.get(if i < 8 { i } else { i - 8 })?,
        }
    };
    Some(css(tinted(c, tint)))
}

pub(crate) fn palette(root: &Node) -> Vec<u32> {
    let list = child(root, NS_MAIN, "colors").and_then(|c| child(&c, NS_MAIN, "indexedColors"));
    list.map(|l| children(&l, NS_MAIN, "rgbColor").map(|c| attr(&c, "rgb").and_then(|v| u32::from_str_radix(v, 16).ok()).unwrap_or(0) & 0xffffff).collect()).unwrap_or_default()
}

/// A `<font>`: only what it says.
pub(crate) fn read_font(f: &Node, theme: &Theme, own: &[u32]) -> CellFormat {
    let on = |name: &str| child(f, NS_MAIN, name).is_some_and(|n| attr(&n, "val").is_none_or(|v| v != "0" && v != "false" && v != "none"));
    let val = |name: &str| child(f, NS_MAIN, name).and_then(|n| attr(&n, "val").map(str::to_string));
    CellFormat {
        b: on("b"),
        i: on("i"),
        u: on("u"),
        s: on("strike"),
        color: color_of(child(f, NS_MAIN, "color"), theme, own).filter(|c| c != "#000000"),
        size: val("sz").and_then(|v| v.parse().ok()).and_then(clean_size),
        font: val("name").and_then(|v| clean_font(&v)),
        ..Default::default()
    }
}

/// A `<fill>` as one color: a pattern as what it looks like from afar.
/// The font of a run, without what is the workbook's own.
fn run_font(p: &Node, theme: &Theme, own: &[u32], whole: &(String, f32)) -> CellFormat {
    let mut f = read_font(p, theme, own);
    f.font = child(p, NS_MAIN, "rFont").and_then(|n| attr(&n, "val")).and_then(clean_font).filter(|n| !n.eq_ignore_ascii_case(&whole.0));
    f.size = f.size.filter(|s| *s != whole.1);
    f
}

fn read_fill(f: &Node, theme: &Theme, own: &[u32]) -> Option<String> {
    let num = |s: &str| u32::from_str_radix(&s[1..], 16).unwrap_or(0);
    let mix = |a: u32, b: u32, k: f64| [16, 8, 0].iter().fold(0, |out, s| out << 8 | (f64::from(a >> s & 255) * k + f64::from(b >> s & 255) * (1.0 - k)).round() as u32);
    if let Some(g) = child(f, NS_MAIN, "gradientFill") {
        let stops: Vec<String> = children(&g, NS_MAIN, "stop").filter_map(|s| color_of(child(&s, NS_MAIN, "color"), theme, own)).collect();
        return Some(css(mix(num(stops.first()?), num(stops.last()?), 0.5)));
    }
    let p = child(f, NS_MAIN, "patternFill")?;
    let (front, back) = (color_of(child(&p, NS_MAIN, "fgColor"), theme, own), color_of(child(&p, NS_MAIN, "bgColor"), theme, own));
    let part = match attr(&p, "patternType").unwrap_or("none") {
        "none" => return None,
        "solid" => return front,
        "gray0625" => 0.0625,
        "gray125" => 0.125,
        "lightGray" | "lightDown" | "lightUp" | "lightGrid" | "lightTrellis" | "lightHorizontal" | "lightVertical" => 0.25,
        "darkGray" | "darkTrellis" => 0.75,
        _ => 0.5,
    };
    if front.is_none() && back.is_none() && part < 0.2 {
        return None;
    }
    Some(css(mix(front.as_deref().map_or(0, num), back.as_deref().map_or(0xffffff, num), part)))
}

/// One side of a border, by the first of its names that is there.
pub(crate) fn read_side(b: &Node, names: &[&str], theme: &Theme, own: &[u32]) -> Option<String> {
    let n = names.iter().find_map(|n| child(b, NS_MAIN, n))?;
    let style = match attr(&n, "style").filter(|s| *s != "none")? {
        "medium" | "mediumDashed" | "mediumDashDot" | "mediumDashDotDot" | "slantDashDot" => "medium",
        "thick" | "double" => "thick",
        "dashed" | "dotted" | "dashDot" | "dashDotDot" | "hair" => "dashed",
        _ => "thin",
    };
    Some(border_side(style, color_of(child(&n, NS_MAIN, "color"), theme, own)))
}

pub(crate) fn read_border(b: &Node, theme: &Theme, own: &[u32]) -> Option<Borders> {
    let side = |names: &[&str]| read_side(b, names, theme, own);
    let bd = Borders { top: side(&["top"]), right: side(&["right", "end"]), bottom: side(&["bottom"]), left: side(&["left", "start"]) };
    (!bd.is_empty()).then_some(bd)
}

/// The font of cells that name none.
pub fn default_font(text: &str) -> Option<(String, f32)> {
    let doc = Document::parse(text).ok()?;
    let root = doc.root_element();
    let at = child(&root, NS_MAIN, "cellStyleXfs").and_then(|x| children(&x, NS_MAIN, "xf").next().and_then(|x| attr(&x, "fontId")?.parse::<usize>().ok())).unwrap_or(0);
    let fonts = child(&root, NS_MAIN, "fonts")?;
    let mut list = children(&fonts, NS_MAIN, "font");
    let f = read_font(&list.nth(at)?, &Theme::default(), &[]);
    let (name, size) = (f.font.unwrap_or_else(|| FONT.0.into()), f.size.unwrap_or(FONT.1));
    Some((name, size)).filter(|f| (f.0.as_str(), f.1) != FONT)
}

pub fn read_styles(text: &str, theme: &Theme) -> Vec<CellFormat> {
    let Ok(doc) = Document::parse(text) else { return Vec::new() };
    let root = doc.root_element();
    let mut codes: HashMap<u32, String> = HashMap::new();
    if let Some(nf) = child(&root, NS_MAIN, "numFmts") {
        for n in children(&nf, NS_MAIN, "numFmt") {
            if let (Some(id), Some(code)) = (attr(&n, "numFmtId").and_then(|v| v.parse().ok()), attr(&n, "formatCode")) {
                codes.insert(id, code.to_string());
            }
        }
    }
    let own = palette(&root);
    let whole = default_font(text).unwrap_or((FONT.0.into(), FONT.1));
    let list = |name: &str, one: &'static str| -> Vec<Node> { child(&root, NS_MAIN, name).map(|l| children(&l, NS_MAIN, one).collect()).unwrap_or_default() };
    let fonts: Vec<CellFormat> = list("fonts", "font")
        .iter()
        .map(|f| {
            let mut f = read_font(f, theme, &own);
            f.size = f.size.filter(|s| *s != whole.1);
            f.font = f.font.filter(|n| !n.eq_ignore_ascii_case(&whole.0));
            f
        })
        .collect();
    let fills: Vec<Option<String>> = list("fills", "fill").iter().map(|f| read_fill(f, theme, &own)).collect();
    let borders: Vec<Option<Borders>> = list("borders", "border").iter().map(|b| read_border(b, theme, &own)).collect();
    let Some(xfs) = child(&root, NS_MAIN, "cellXfs") else { return Vec::new() };
    children(&xfs, NS_MAIN, "xf")
        .map(|xf| {
            let n = |a: &str| attr(&xf, a).and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
            let mut f = fonts.get(n("fontId")).cloned().unwrap_or_default();
            f.fill = fills.get(n("fillId")).cloned().flatten();
            f.border = borders.get(n("borderId")).cloned().flatten();
            let num_id = n("numFmtId") as u32;
            f.num = match num_id {
                0 => None,
                14 => Some(NumFormat { kind: "date".into(), ..Default::default() }),
                21 => Some(NumFormat { kind: "time".into(), ..Default::default() }),
                22 => Some(NumFormat { kind: "datetime".into(), ..Default::default() }),
                49 => Some(NumFormat { kind: "text".into(), ..Default::default() }),
                id => match codes.get(&id) {
                    Some(c) => NumFormat::from_code(c),
                    None => BUILT_IN.iter().find(|b| b.0 == id).and_then(|b| NumFormat::from_code(b.1)),
                },
            };
            if let Some(al) = child(&xf, NS_MAIN, "alignment") {
                f.align = match attr(&al, "horizontal") {
                    Some("left") => Some("left".into()),
                    Some("center") | Some("centerContinuous") => Some("center".into()),
                    Some("right") => Some("right".into()),
                    _ => None,
                };
                f.valign = match attr(&al, "vertical") {
                    Some("top") => Some("top".into()),
                    Some("center") => Some("middle".into()),
                    Some("bottom") => Some("bottom".into()),
                    _ => None,
                };
                f.wrap = matches!(attr(&al, "wrapText"), Some("1" | "true"));
                f.turn = match attr(&al, "textRotation").and_then(|v| v.parse::<i16>().ok()).unwrap_or(0) {
                    n @ 91..=180 => 90 - n,
                    n => n,
                };
                f.indent = attr(&al, "indent").and_then(|v| v.parse().ok()).unwrap_or(0);
            }
            if let Some(p) = child(&xf, NS_MAIN, "protection") {
                f.unlocked = matches!(attr(&p, "locked"), Some("0" | "false"));
                f.formula_hidden = matches!(attr(&p, "hidden"), Some("1" | "true"));
            }
            f.sanitize();
            f
        })
        .collect()
}

/// Read an `.xlsx` into a workbook (values, formulas, formats, layout,
/// filter, charts). Cells past the sheet limits are left out.
pub fn import(bytes: &[u8]) -> Result<Workbook, String> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| format!("not an .xlsx archive: {e}"))?;
    let wb_text = zip_text(&mut archive, "xl/workbook.xml").ok_or("xl/workbook.xml is missing")??;
    let wb_doc = Document::parse(&wb_text).map_err(|e| format!("bad workbook.xml: {e}"))?;
    let wb_rels = rels_of(&mut archive, "xl/workbook.xml")?;
    // The texts with runs of letters, by their place, until the fonts are known.
    let strings = zip_text(&mut archive, "xl/sharedStrings.xml").transpose()?;
    let shared: Vec<String> = match &strings {
        Some(t) => {
            let doc = Document::parse(t).map_err(|e| format!("bad sharedStrings.xml: {e}"))?;
            doc.root_element().children().filter(|n| n.has_tag_name((NS_MAIN, "si"))).map(|si| cell_text(&all_text(&si)).to_string()).collect()
        }
        None => Vec::new(),
    };
    let theme = wb_rels.values().find(|t| t.contains("/theme/")).cloned().and_then(|t| zip_text(&mut archive, &t)).and_then(Result::ok).map(|t| Theme::read(&t)).unwrap_or_default();
    let (styles, font, dresses, banding) = match zip_text(&mut archive, "xl/styles.xml") {
        Some(t) => {
            let t = t?;
            let dresses = rules::xlsx::Looks::read(&t, &theme);
            let banding = crate::banding::styles(&t, &theme, dresses.dresses());
            (read_styles(&t, &theme), default_font(&t), dresses, banding)
        }
        None => (Vec::new(), None, rules::xlsx::Looks::default(), Banding::new()),
    };
    let whole = font.clone().unwrap_or((FONT.0.into(), FONT.1));
    let own = zip_text(&mut archive, "xl/styles.xml").and_then(Result::ok).and_then(|t| Some(palette(&Document::parse(&t).ok()?.root_element()))).unwrap_or_default();
    let letters = |p: &Node| run_font(p, &theme, &own, &whole);
    let runs: RichTexts = match strings.as_deref().filter(|t| t.contains("rPr>")).map(Document::parse) {
        Some(Ok(d)) => d.root_element().children().filter(|n| n.has_tag_name((NS_MAIN, "si"))).enumerate().map(|(i, si)| (i, crate::rich::read_xlsx(&si, &letters))).filter(|r| !r.1.is_empty()).collect(),
        _ => HashMap::new(),
    };
    let root = wb_doc.root_element();
    let active = child(&root, NS_MAIN, "bookViews")
        .and_then(|b| child(&b, NS_MAIN, "workbookView"))
        .and_then(|v| attr(&v, "activeTab"))
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0);
    let date1904 = child(&root, NS_MAIN, "workbookPr").is_some_and(|p| matches!(attr(&p, "date1904"), Some("1" | "true")));
    crate::numfmt::since_1904(date1904);
    let mut out = Workbook { sheets: Vec::new(), active, date1904, font, plain: styles.first().filter(|f| !f.is_empty()).cloned(), guard: setup::xlsx::read_book(&root), ..Default::default() };
    let mut room = Room::default();
    let mut part = |name: &str| zip_text(&mut archive, name).and_then(Result::ok);
    let spills = match (part("xl/metadata.xml"), part("xl/richData/rdrichvalue.xml"), part("xl/richData/rdrichvaluestructure.xml")) {
        (Some(m), Some(v), Some(s)) => spilled(&m, &v, &s).unwrap_or_default(),
        _ => HashSet::new(),
    };
    let people: BTreeMap<String, String> = wb_rels
        .values()
        .find(|t| t.contains("persons/"))
        .cloned()
        .and_then(|t| zip_text(&mut archive, &t)?.ok())
        .map(|t| {
            let doc = Document::parse(&t);
            let list = doc.iter().flat_map(|d| d.root_element().children());
            list.filter_map(|p| Some((attr(&p, "id")?.to_string(), attr(&p, "displayName")?.to_string()))).collect()
        })
        .unwrap_or_default();
    // Which of the file's sheets each one is, and the tables on it.
    let mut from: Vec<usize> = Vec::new();
    let mut tables: Vec<(usize, String)> = Vec::new();
    let sheet_nodes: Vec<(String, String, bool)> = child(&root, NS_MAIN, "sheets")
        .map(|s| {
            children(&s, NS_MAIN, "sheet")
                .filter_map(|n| {
                    let rid = n.attribute((NS_R, "id"))?;
                    Some((attr(&n, "name").unwrap_or("Sheet").to_string(), wb_rels.get(rid)?.clone(), matches!(attr(&n, "state"), Some("hidden" | "veryHidden"))))
                })
                .collect()
        })
        .unwrap_or_default();
    for (at, (name, path, hidden)) in sheet_nodes.into_iter().enumerate().take(crate::workbook::MAX_SHEETS) {
        let Some(text) = zip_text(&mut archive, &path) else { continue };
        let text = text?;
        if !is_sheet(&text) {
            continue;
        }
        let doc = Document::parse(&text).map_err(|e| format!("bad {path}: {e}"))?;
        let mut sheet = Sheet::named(&crate::workbook::clean_sheet_name(&unescaped(&name)).unwrap_or(name));
        sheet.hidden = hidden;
        read_sheet(&doc, &shared, (&runs, &letters), &styles, &spills, &mut sheet, &mut room);
        sheet.rules = rules::xlsx::read(&doc.root_element(), &dresses);
        sheet.setup = setup::xlsx::read(&doc.root_element(), &theme);
        let own = rels_part(&path);
        if let Some(Ok(text)) = zip_text(&mut archive, &own) {
            let dir = path.rsplit_once('/').map_or("", |p| p.0);
            sheet.extras = extras::xlsx::read(&doc.root_element(), &extras::xlsx::read_rels(&text), &mut |t| zip_text(&mut archive, &resolve(dir, t))?.ok(), &people);
        } else {
            sheet.extras = extras::xlsx::read(&doc.root_element(), &[], &mut |_| None, &people);
        }
        sheet.extras.sparks = extras::sparks::read_xlsx(&doc.root_element(), &theme, &sheet.name);
        // Charts, through the sheet's drawing.
        let rels = rels_of(&mut archive, &path)?;
        if let Some(drawing) = child(&doc.root_element(), NS_MAIN, "drawing").and_then(|d| d.attribute((NS_R, "id"))).and_then(|id| rels.get(id)).cloned() {
            read_charts(&mut archive, &drawing, &mut sheet, &theme)?;
        }
        if let Some(parts) = child(&doc.root_element(), NS_MAIN, "tableParts") {
            tables.extend(children(&parts, NS_MAIN, "tablePart").filter_map(|t| Some((out.sheets.len(), rels.get(t.attribute((NS_R, "id"))?)?.clone()))));
        }
        sheet.fit();
        from.push(at);
        out.sheets.push(sheet);
    }
    if out.sheets.is_empty() {
        return Err("the workbook has no sheets".into());
    }
    out.sanitize_lenient();
    for (i, path) in tables {
        let (Some(t), Some(s)) = (zip_text(&mut archive, &path).and_then(Result::ok), out.sheets.get(i)) else { continue };
        out.tables.extend(read_table(&t, &s.name, &theme, &banding));
    }
    if let Some(names) = child(&root, NS_MAIN, "definedNames") {
        for n in children(&names, NS_MAIN, "definedName") {
            let (Some(name), Some(body)) = (attr(&n, "name"), n.text()) else { continue };
            let sheet = match attr(&n, "localSheetId").and_then(|v| v.parse::<usize>().ok()) {
                Some(id) => match from.iter().position(|f| *f == id) {
                    Some(i) => out.sheets.get(i).map(|s| s.name.clone()),
                    None => continue,
                },
                None => None,
            };
            if let (Some(sheet), true) = (&sheet, name.starts_with("_xlnm.Print_")) {
                if let Some(s) = out.sheets.iter_mut().find(|s| s.name == *sheet) {
                    setup::xlsx::read_name(&mut s.setup, name, &unescaped(body));
                }
            }
            if !name.starts_with("_xlnm.") && !body.trim().is_empty() {
                out.names.push(Name::new(name, sheet, formula_in(body)[1..].to_string()));
            }
        }
    }
    if let Some(list) = child(&root, NS_MAIN, "externalReferences") {
        for r in children(&list, NS_MAIN, "externalReference") {
            let part = r.attribute((NS_R, "id")).and_then(|id| wb_rels.get(id)).cloned().unwrap_or_default();
            // Where the file is, as it is written.
            let target = zip_text(&mut archive, &rels_part(&part)).and_then(Result::ok).and_then(|t| {
                let doc = Document::parse(&t).ok()?;
                let first = doc.descendants().find(|n| n.has_tag_name((NS_PKG_R, "Relationship")))?;
                Some(attr(&first, "Target")?.to_string())
            });
            let xml = zip_text(&mut archive, &part).and_then(Result::ok);
            out.outside.read_xlsx(xml.as_deref(), &target.unwrap_or_default());
        }
    }
    if let Some(p) = child(&root, NS_MAIN, "calcPr") {
        out.as_shown = matches!(attr(&p, "fullPrecision"), Some("0" | "false"));
        let number = |k: &str, or: f64| attr(&p, k).and_then(|v| v.parse::<f64>().ok()).unwrap_or(or);
        out.round = matches!(attr(&p, "iterate"), Some("1" | "true")).then(|| crate::eval::Round { times: number("iterateCount", 100.0).clamp(1.0, 32_767.0) as u32, change: number("iterateDelta", 0.001), ..Default::default() });
    }
    out.name_charts();
    out.from_file(false);
    out.meet_filters();
    Ok(out)
}

type Banding = HashMap<String, Vec<(usize, u32, crate::banding::Part)>>;

/// A table part: its name, its cells and what its columns are called.
fn read_table(xml: &str, sheet: &str, theme: &Theme, styles: &Banding) -> Option<Table> {
    let doc = Document::parse(xml).ok()?;
    let t = doc.root_element();
    let rows = |n: &str, or: u32| attr(&t, n).and_then(|v| v.parse::<u32>().ok()).unwrap_or(or) > 0;
    Some(Table {
        name: attr(&t, "displayName").or_else(|| attr(&t, "name"))?.into(),
        sheet: sheet.into(),
        area: parse_range(attr(&t, "ref")?, MAX_ROWS)?,
        head: rows("headerRowCount", 1),
        total: rows("totalsRowCount", 0),
        filtered: child(&t, NS_MAIN, "autoFilter").is_some_and(|f| child(&f, NS_MAIN, "filterColumn").is_some()),
        columns: child(&t, NS_MAIN, "tableColumns").map(|c| children(&c, NS_MAIN, "tableColumn").map(|c| unescaped(attr(&c, "name").unwrap_or(""))).collect()).unwrap_or_default(),
        style: crate::banding::of(&t, styles, theme).map(std::sync::Arc::new),
    })
}

/// What a file says a formula comes to.
fn cached(t: &str, v: Option<&str>, shared: &[String]) -> Option<Value> {
    let v = v?;
    Some(match t {
        "s" => Value::Text(shared.get(v.trim().parse::<usize>().ok()?)?.clone()),
        "str" | "inlineStr" => Value::Text(cell_text(v).into()),
        "b" => Value::Bool(v.trim() == "1"),
        "e" => Value::Error(engine::ErrorKind::from_code(v)?),
        "d" => Value::Number(crate::numfmt::from_iso(v.trim())?),
        _ => Value::Number(v.trim().parse().ok()?),
    })
}

/// What cells have as `vm` when their formula found no room for its values: cells say
/// `#VALUE!`, and which error it is stands in the data of rich values.
fn spilled(metadata: &str, values: &str, structures: &str) -> Option<HashSet<usize>> {
    let (m, v, s) = (Document::parse(metadata).ok()?, Document::parse(values).ok()?, Document::parse(structures).ok()?);
    fn kids<'a, 'i>(n: Node<'a, 'i>, name: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
        n.children().filter(move |c| c.tag_name().name() == name)
    }
    let number = |n: &Node, name: &str| attr(n, name)?.parse::<usize>().ok();
    // Of each structure of an error, the place of its kind.
    let kinds: Vec<Option<usize>> = kids(s.root_element(), "s").map(|s| kids(s, "k").position(|k| attr(&k, "n") == Some("errorType")).filter(|_| attr(&s, "t") == Some("_error"))).collect();
    let spills: Vec<bool> = kids(v.root_element(), "rv").map(|r| number(&r, "s").and_then(|s| *kinds.get(s)?).and_then(|k| kids(r, "v").nth(k)?.text()) == Some("8")).collect();
    let root = m.root_element();
    let kind = kids(kids(root, "metadataTypes").next()?, "metadataType").position(|t| attr(&t, "name") == Some("XLRICHVALUE"))? + 1;
    let future: Vec<bool> = kids(root, "futureMetadata").find(|f| attr(f, "name") == Some("XLRICHVALUE")).map(|f| kids(f, "bk").map(|b| b.descendants().find(|n| n.tag_name().name() == "rvb").and_then(|n| spills.get(number(&n, "i")?).copied()).unwrap_or(false)).collect())?;
    let all = kids(root, "valueMetadata").flat_map(|v| kids(v, "bk")).enumerate();
    Some(all.filter(|(_, b)| kids(*b, "rc").any(|r| number(&r, "t") == Some(kind) && number(&r, "v").and_then(|v| future.get(v).copied()).unwrap_or(false))).map(|(i, _)| i + 1).collect())
}

type RichTexts = HashMap<usize, Vec<(String, Option<setup::Letters>)>>;

fn read_sheet(doc: &Document, shared: &[String], (rich, letters): (&RichTexts, &dyn Fn(&Node) -> CellFormat), styles: &[CellFormat], spills: &HashSet<usize>, sheet: &mut Sheet, room: &mut Room) {
    let root = doc.root_element();
    let looks: Vec<Shared<CellFormat>> = styles.iter().cloned().map(Shared::from).collect();
    // Shared formulas: si → (master position, master formula).
    let mut masters: HashMap<String, (Pos, String)> = HashMap::new();
    let mut arrays: Vec<(Pos, u32, u32)> = Vec::new();
    // The columns that say how their cells look, by where they end.
    let mut said: BTreeMap<u32, u32> = BTreeMap::new();
    if let Some(cols) = child(&root, NS_MAIN, "cols") {
        for col in children(&cols, NS_MAIN, "col") {
            let whole = |n: &str| attr(&col, n).and_then(|v| v.parse::<u32>().ok());
            let (Some(min), Some(max)) = (whole("min"), whole("max")) else { continue };
            if whole("style").is_some_and(|s| s > 0) && min > 0 {
                said.insert(min - 1, max.min(MAX_COLS));
            }
            if let Some(f) = whole("style").and_then(|s| styles.get(s as usize)).filter(|f| !f.is_empty() && (1..=MAX_COLS).contains(&min)) {
                sheet.under.cols.push((min - 1, max.min(MAX_COLS) - 1, f.clone().into()));
            }
            let Some(w) = attr(&col, "width").and_then(|v| v.parse::<f64>().ok()) else { continue };
            let hidden = matches!(attr(&col, "hidden"), Some("1" | "true"));
            for c in min.max(1)..=max.min(MAX_COLS) {
                if hidden {
                    sheet.hidden_cols.insert(c - 1);
                    if w <= 0.0 {
                        continue;
                    }
                }
                sheet.col_widths.insert((c - 1).to_string(), width_to_px(w));
            }
        }
    }
    // The others look as the first of the file's looks.
    if let Some(f) = styles.first().filter(|f| !f.is_empty()) {
        let f = std::sync::Arc::new(f.clone());
        let mut from = 0;
        for (a, b) in said.into_iter().chain([(MAX_COLS, MAX_COLS)]) {
            if a > from {
                sheet.under.cols.push((from, a - 1, f.clone()));
            }
            from = from.max(b);
        }
    }
    // Rows that are not in the file do not show either.
    let bare = child(&root, NS_MAIN, "sheetFormatPr").is_some_and(|f| matches!(attr(&f, "zeroHeight"), Some("1" | "true")));
    let mut told: std::collections::BTreeSet<u32> = Default::default();
    if let Some(data) = child(&root, NS_MAIN, "sheetData") {
        let mut next_row = 1u32;
        for row in children(&data, NS_MAIN, "row") {
            let r = attr(&row, "r").and_then(|v| v.parse::<u32>().ok()).unwrap_or(next_row);
            next_row = r + 1;
            if r > MAX_ROWS {
                break;
            }
            if bare {
                told.insert(r);
            }
            if let Some(ht) = attr(&row, "ht").and_then(|v| v.parse::<f64>().ok()) {
                if matches!(attr(&row, "customHeight"), Some("1" | "true")) {
                    sheet.row_heights.insert(r.to_string(), (ht / 0.75).round() as u32);
                } else if ht > 0.0 {
                    sheet.own_heights.insert(r, (ht / 0.75).round() as u32);
                }
            }
            if matches!(attr(&row, "hidden"), Some("1" | "true")) {
                sheet.hidden_rows.insert(r);
            }
            if matches!(attr(&row, "customFormat"), Some("1" | "true")) {
                let f = attr(&row, "s").and_then(|v| v.parse::<usize>().ok()).and_then(|s| styles.get(s)).filter(|f| !f.is_empty());
                if f.is_some() || !sheet.under.cols.is_empty() {
                    sheet.under.rows.insert(r, (r, f.map(|f| (0, MAX_COLS - 1, f.clone().into())).into_iter().collect()));
                }
            }
            let mut next_col = 0u32;
            for c in children(&row, NS_MAIN, "c") {
                let pos = attr(&c, "r").and_then(wide_ref).unwrap_or(Pos { row: r, col: next_col });
                next_col = pos.col.saturating_add(1);
                if pos.row > MAX_ROWS {
                    continue;
                }
                if pos.col >= MAX_COLS {
                    continue;
                }
                let key = ref_name(pos);
                // One that names no look has the first.
                let s = attr(&c, "s").and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
                sheet.lay_look(&key, looks.get(s).cloned());
                if room.is_full() {
                    continue;
                }
                let t = attr(&c, "t").unwrap_or("n");
                let v = child(&c, NS_MAIN, "v").and_then(|n| n.text()).unwrap_or("");
                let formula = child(&c, NS_MAIN, "f").and_then(|f| {
                    let text = f.text().unwrap_or("").to_string();
                    if attr(&f, "t") == Some("shared") {
                        let si = attr(&f, "si")?.to_string();
                        if !text.trim().is_empty() {
                            masters.insert(si, (pos, text.clone()));
                            Some(text)
                        } else {
                            let (mp, mf) = masters.get(&si)?;
                            let shifted = engine::shift_formula(&format!("={mf}"), pos.row as i64 - mp.row as i64, pos.col as i64 - mp.col as i64);
                            Some(shifted.trim_start_matches('=').to_string())
                        }
                    } else {
                        if attr(&f, "t") == Some("array") {
                            let (a, b) = attr(&f, "ref").and_then(|r| parse_range(r, MAX_ROWS)).filter(|r| r.0 == pos).unwrap_or((pos, pos));
                            arrays.push((pos, b.row - a.row + 1, b.col - a.col + 1));
                        }
                        (!text.trim().is_empty()).then_some(text)
                    }
                });
                let mut kept = None;
                let value = if let Some(f) = formula {
                    kept = cached(t, child(&c, NS_MAIN, "v").map(|n| n.text().unwrap_or("")), shared);
                    if t == "e" && !spills.is_empty() && attr(&c, "vm").and_then(|v| v.parse().ok()).is_some_and(|v| spills.contains(&v)) {
                        kept = Some(Value::Error(engine::ErrorKind::Spill));
                    }
                    formula_in(&f)
                } else {
                    match t {
                        "s" => v.parse::<usize>().ok().and_then(|i| shared.get(i)).map(|s| text_cell(s)).unwrap_or_default(),
                        "inlineStr" => child(&c, NS_MAIN, "is").map(|is| text_cell(cell_text(&all_text(&is)))).unwrap_or_default(),
                        "str" => text_cell(cell_text(v)),
                        "b" => if v == "1" { "TRUE".into() } else { "FALSE".into() },
                        "d" => crate::numfmt::from_iso(v.trim()).map_or_else(|| text_cell(v), engine::format_number),
                        "e" => if matches!(engine::parse_value(v), Value::Error(_)) { v.trim().to_string() } else { text_cell(v) },
                        _ => v.trim().parse::<f64>().map(engine::format_number).unwrap_or_default(),
                    }
                };
                if !value.trim().is_empty() && value != "'" && room.take(&value) {
                    if let Some(value_of) = kept {
                        sheet.kept.0.insert(key.clone(), Kept { raw: value.clone(), value: value_of, seen: None });
                    }
                    sheet.cells.insert(key.clone(), value);
                    let own = child(&c, NS_MAIN, "is").filter(|_| t == "inlineStr").map(|is| crate::rich::read_xlsx(&is, letters));
                    if let Some(list) = own.as_ref().or_else(|| rich.get(&v.trim().parse().ok().filter(|_| t == "s")?)).filter(|l| !l.is_empty()) {
                        let base = sheet.look(&key).map(setup::Letters::of).unwrap_or_default();
                        let list = list.iter().map(|(t, l)| (t.clone(), l.clone().unwrap_or_else(|| base.clone()))).collect();
                        sheet.enrich(&key, base, list);
                    }
                }
            }
        }
    }
    sheet.arrayed(arrays);
    if bare {
        let last = told.iter().rev().find(|r| !sheet.hidden_rows.contains(r)).copied().unwrap_or(0);
        sheet.hidden_rows.extend((1..last).filter(|r| !told.contains(r)));
        if last < MAX_ROWS {
            sheet.hide_rest(last + 1);
        }
    }
    if let Some(pane) = child(&root, NS_MAIN, "sheetViews")
        .and_then(|v| child(&v, NS_MAIN, "sheetView"))
        .and_then(|v| child(&v, NS_MAIN, "pane"))
    {
        if matches!(attr(&pane, "state"), Some("frozen" | "frozenSplit")) {
            sheet.freeze.cols = attr(&pane, "xSplit").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) as u32;
            sheet.freeze.rows = attr(&pane, "ySplit").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) as u32;
        }
    }
    if let Some(m) = child(&root, NS_MAIN, "mergeCells") {
        for (a, b) in children(&m, NS_MAIN, "mergeCell").filter_map(|c| parse_range(attr(&c, "ref")?, MAX_ROWS)) {
            sheet.merge(a, b);
        }
    }
    if let Some(af) = child(&root, NS_MAIN, "autoFilter") {
        if let Some((a, _)) = attr(&af, "ref").and_then(|r| parse_range(r, MAX_ROWS)) {
            let mut f = Filter { range: attr(&af, "ref").unwrap_or("").to_string(), columns: BTreeMap::new() };
            for fc in children(&af, NS_MAIN, "filterColumn") {
                let Some(id) = attr(&fc, "colId").and_then(|v| v.parse::<u32>().ok()) else { continue };
                let letter = col_name(a.col + id);
                if let Some(filters) = child(&fc, NS_MAIN, "filters") {
                    let vals: Vec<String> = children(&filters, NS_MAIN, "filter").filter_map(|n| attr(&n, "val").map(str::to_string)).collect();
                    let mut vals = vals;
                    for d in children(&filters, NS_MAIN, "dateGroupItem").filter(|d| attr(d, "hour").is_none()) {
                        let part = |k: &str| attr(&d, k).and_then(|v| v.parse::<u32>().ok()).map(|n| format!("{n:02}"));
                        let day: Vec<String> = ["year", "month", "day"].into_iter().map_while(part).collect();
                        if !day.is_empty() {
                            vals.push(format!("{}{}", crate::workbook::DAYS, day.join("-")));
                        }
                    }
                    if matches!(attr(&filters, "blank"), Some("1" | "true")) {
                        vals.push(String::new());
                    }
                    f.columns.insert(letter, FilterCol { values: Some(vals), ..Default::default() });
                } else if let Some(cf) = child(&fc, NS_MAIN, "customFilters") {
                    let both = matches!(attr(&cf, "and"), Some("1" | "true"));
                    let mut asked = children(&cf, NS_MAIN, "customFilter").map(|c| join_condition(attr(&c, "operator").unwrap_or("equal"), attr(&c, "val").unwrap_or("")));
                    f.columns.insert(letter, FilterCol { values: None, condition: asked.next(), second: asked.next().map(|c| (both, c)) });
                } else if fc.children().any(|c| c.is_element()) {
                    // By color, the first ten: the rows it hides are in the file.
                    f.columns.insert(letter, FilterCol::default());
                }
            }
            sheet.filter = Some(f);
            crate::workbook::read_filter(sheet);
        }
    }
}

/// `_x000a_` is a character XML has no place for.
pub(crate) fn unescaped(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(p) = rest.find("_x") {
        out.push_str(&rest[..p]);
        let code = rest.get(p + 2..p + 6).filter(|_| rest.as_bytes().get(p + 6) == Some(&b'_')).and_then(|h| u32::from_str_radix(h, 16).ok()).and_then(char::from_u32);
        match code {
            Some(c) => {
                out.push(c);
                rest = &rest[p + 7..];
            }
            None => {
                out.push_str("_x");
                rest = &rest[p + 2..];
            }
        }
    }
    out + rest
}

/// The texts a chart keeps of the cells it reads, or has of its own.
fn points(part: &Node) -> Vec<Option<String>> {
    let mut out = Vec::new();
    // Names on several levels: the first is the nearest to the drawing.
    let level = part.descendants().find(|n| n.has_tag_name((NS_C, "lvl"))).unwrap_or(*part);
    for pt in level.descendants().filter(|n| n.has_tag_name((NS_C, "pt"))) {
        let at = attr(&pt, "idx").and_then(|v| v.parse::<usize>().ok()).unwrap_or(out.len());
        if at < 500 {
            out.resize(out.len().max(at + 1), None);
            out[at] = child(&pt, NS_C, "v").and_then(|v| v.text()).map(str::to_string);
        }
    }
    // The last ones may be empty.
    if let Some(n) = level.descendants().chain(part.descendants()).find(|n| n.has_tag_name((NS_C, "ptCount"))).and_then(|n| attr(&n, "val")).and_then(|v| v.parse::<usize>().ok()) {
        out.resize(out.len().max(n.min(500)), None);
    }
    if out.is_empty() {
        out.extend(child(part, NS_C, "v").and_then(|v| v.text()).map(|t| Some(t.to_string())));
    }
    out
}

fn read_charts(archive: &mut zip::ZipArchive<Cursor<&[u8]>>, drawing: &str, sheet: &mut Sheet, theme: &Theme) -> Result<(), String> {
    let Some(text) = zip_text(archive, drawing) else { return Ok(()) };
    let text = text?;
    let Ok(doc) = Document::parse(&text) else { return Ok(()) };
    let rels = rels_of(archive, drawing)?;
    for (at, anchor) in doc.root_element().children().filter(|n| n.is_element()).enumerate() {
        // That of a sheet that is all chart has no cell to begin at.
        let from = child(&anchor, NS_XDR, "from");
        if from.is_none() && anchor.tag_name().name() != "absoluteAnchor" {
            continue;
        }
        let num = |n: &Node, name: &str| child(n, NS_XDR, name).and_then(|c| c.text()).and_then(|t| t.trim().parse::<i64>().ok()).unwrap_or(0).clamp(0, 20_000_000);
        let (col, row) = from.map_or((0, 0), |f| ((num(&f, "col") as u32).min(MAX_COLS), (num(&f, "row") as u32).min(MAX_ROWS)));
        let (mut w, mut h) = (480u32, 300u32);
        if let Some(ext) = child(&anchor, NS_XDR, "ext") {
            w = (attr(&ext, "cx").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) / EMU_PER_PX) as u32;
            h = (attr(&ext, "cy").and_then(|v| v.parse::<i64>().ok()).unwrap_or(0) / EMU_PER_PX) as u32;
        } else if let Some(to) = child(&anchor, NS_XDR, "to") {
            let col_px = |c: u32| sheet.col_widths.get(&c.to_string()).copied().unwrap_or(DEFAULT_COL_PX);
            w = (col..(num(&to, "col") as u32).min(MAX_COLS)).map(col_px).sum::<u32>() + (num(&to, "colOff") / EMU_PER_PX) as u32;
            h = (num(&to, "row") as u32).min(MAX_ROWS).saturating_sub(row) * DEFAULT_ROW_PX + (num(&to, "rowOff") / EMU_PER_PX) as u32;
        }
        let Some(rid) = anchor
            .descendants()
            .find(|n| n.has_tag_name((NS_C, "chart")))
            .and_then(|n| n.attribute((NS_R, "id")))
        else { continue };
        let Some(path) = rels.get(rid) else { continue };
        let Some(ct) = zip_text(archive, path) else { continue };
        let ct = ct?;
        let Ok(cdoc) = Document::parse(&ct) else { continue };
        let mut chart = Chart { anchor: ref_name(Pos { row: row + 1, col }), width: w, height: h, origin: Origin { at: at + 1, ..Default::default() }, ..Default::default() };
        let plot = cdoc.descendants().find(|n| n.has_tag_name((NS_C, "plotArea")));
        let Some(plot) = plot else { continue };
        let Some((kn, kind)) = plot.children().find_map(|n| Some((n, crate::chart::kind_of(&n)?))) else { continue };
        chart.kind = kind.into();
        let (look, lines) = crate::chart::read_xlsx(&plot.parent_element().unwrap_or(plot), &sheet.name, theme);
        for ser in &lines {
            let text = |part: &str| child(ser, NS_C, part).map(|p| points(&p)).unwrap_or_default();
            if chart.drawn.names.is_empty() {
                chart.drawn.names = text(if child(ser, NS_C, "xVal").is_some() { "xVal" } else { "cat" }).into_iter().map(Option::unwrap_or_default).collect();
            }
            let name = text("tx").into_iter().flatten().next().unwrap_or_default();
            chart.drawn.series.push((name, text(if child(ser, NS_C, "yVal").is_some() { "yVal" } else { "val" }).into_iter().map(|v| v?.trim().parse().ok()).collect()));
        }
        chart.title = plot.parent_element().map(|c| crate::chart::title_xlsx(&c)).unwrap_or_default();
        // The range: the box around every series' cells.
        let (mut r1, mut c1, mut r2, mut c2) = (u32::MAX, u32::MAX, 0u32, 0u32);
        let mut has_tx = false;
        let mut has_cat = false;
        let mut of: Option<Option<String>> = None;
        for ser in kn.children().filter(|n| n.has_tag_name((NS_C, "ser"))) {
            for (part, flag) in [("tx", 1), ("cat", 2), ("xVal", 2), ("val", 0), ("yVal", 0)] {
                let Some(p) = child(&ser, NS_C, part) else { continue };
                let Some(f) = p.descendants().find(|n| n.has_tag_name((NS_C, "f"))).and_then(|n| n.text()) else { continue };
                let (on, range) = crate::workbook::split_sheet(f);
                let Some((a, b)) = parse_range(range, MAX_ROWS) else { continue };
                if *of.get_or_insert_with(|| on.clone()) != on {
                    continue; // of another sheet than the first
                }
                if flag == 1 { has_tx = true; }
                if flag == 2 { has_cat = true; }
                r1 = r1.min(a.row);
                c1 = c1.min(a.col);
                r2 = r2.max(b.row);
                c2 = c2.max(b.col);
            }
        }
        chart.source = match of.flatten() {
            _ if r1 == u32::MAX => crate::workbook::NOWHERE.into(),
            Some(s) => {
                let s = crate::workbook::clean_sheet_name(&unescaped(&s)).unwrap_or(s);
                if s.eq_ignore_ascii_case(&sheet.name) { String::new() } else { s }
            }
            _ => String::new(),
        };
        if r1 == u32::MAX {
            if chart.drawn.series.is_empty() {
                continue;
            }
            crate::workbook::sanitize_chart(&mut chart);
            chart.set_look(look);
            sheet.charts.push(chart);
            continue;
        }
        chart.range = format!("{}:{}", ref_name(Pos { row: r1, col: c1 }), ref_name(Pos { row: r2, col: c2 }));
        chart.header = has_tx;
        chart.labels = has_cat;
        crate::workbook::sanitize_chart(&mut chart);
        chart.set_look(look);
        sheet.charts.push(chart);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Workbook {
        let mut data = Sheet::named("Data");
        for (k, v) in [
            ("A1", "Fruit"), ("B1", "Kg"), ("C1", "Price"),
            ("A2", "apple"), ("B2", "5"), ("C2", "€ 2.50"),
            ("A3", "pear"), ("B3", "7"), ("C3", "10%"),
            ("A4", "'00123"), ("B4", "TRUE"),
            ("D2", "=B2*2"), ("D3", "=SOMMA(B2:B3;1)"), ("D4", "=XLOOKUP(\"pear\",A2:A3,B2:B3)"),
        ] {
            data.cells.insert(k.into(), v.into());
        }
        data.formats.insert("A1".into(), CellFormat { b: true, fill: Some("#ffcc00".into()), align: Some("center".into()), border: Some(Borders { bottom: Some("thick".into()), ..Default::default() }), ..Default::default() }.into());
        data.formats.insert("B2".into(), CellFormat { num: Some(NumFormat { kind: "number".into(), decimals: Some(1), thousands: true, ..Default::default() }), i: true, color: Some("#ff0000".into()), wrap: true, ..Default::default() }.into());
        data.formats.insert("E1".into(), CellFormat { num: Some(NumFormat { kind: "date".into(), ..Default::default() }), ..Default::default() }.into());
        data.cells.insert("E1".into(), "45000".into());
        data.col_widths.insert("0".into(), 180);
        data.row_heights.insert("1".into(), 40);
        data.freeze = Freeze { rows: 1, cols: 1 };
        data.filter = Some(Filter { range: "A1:B3".into(), columns: [("A".to_string(), FilterCol { values: Some(vec!["apple".into()]), ..Default::default() })].into_iter().collect() });
        data.charts.push(Chart { id: "c1".into(), kind: "column".into(), range: "A1:B3".into(), title: "Kilos".into(), anchor: "F2".into(), ..Default::default() });
        let mut other = Sheet::named("My sheet");
        other.cells.insert("A1".into(), "=Data!B2+'My sheet'!B1".into());
        other.cells.insert("B1".into(), "1".into());
        Workbook { sheets: vec![data, other], active: 1, ..Default::default() }
    }

    #[test]
    fn a_workbook_survives_the_round_trip() {
        let wb = sample();
        let bytes = export(&wb).unwrap();
        let back = import(&bytes).unwrap();
        assert_eq!(back.sheets.len(), 2);
        assert_eq!(back.active, 1);
        let d = &back.sheets[0];
        assert_eq!(d.name, "Data");
        assert_eq!(d.cells["A1"], "Fruit");
        assert_eq!(d.cells["B2"], "5");
        assert_eq!(d.cells["C2"], "2.5");
        assert_eq!(d.formats["C2"].num.as_ref().unwrap().kind, "currency");
        assert_eq!(d.cells["C3"], "0.1");
        assert_eq!(d.formats["C3"].num.as_ref().unwrap().kind, "percent");
        assert_eq!(d.cells["A4"], "'00123");
        assert_eq!(d.cells["B4"], "TRUE");
        assert_eq!(d.cells["D2"], "=B2*2");
        assert_eq!(d.cells["D3"], "=SUM(B2:B3,1)");
        assert_eq!(d.cells["D4"], "=XLOOKUP(\"pear\",A2:A3,B2:B3)");
        let a1 = &d.formats["A1"];
        assert!(a1.b);
        assert_eq!(a1.fill.as_deref(), Some("#ffcc00"));
        assert_eq!(a1.align.as_deref(), Some("center"));
        assert_eq!(a1.border.as_ref().unwrap().bottom.as_deref(), Some("thick"));
        let b2 = &d.formats["B2"];
        assert!(b2.i && b2.wrap);
        assert_eq!(b2.color.as_deref(), Some("#ff0000"));
        let nf = b2.num.as_ref().unwrap();
        assert_eq!((nf.kind.as_str(), nf.decimals, nf.thousands), ("number", Some(1), true));
        assert_eq!(d.formats["E1"].num.as_ref().unwrap().kind, "date");
        assert_eq!(d.col_widths["0"], 180);
        assert_eq!(d.row_heights["1"], 40);
        assert_eq!(d.freeze, Freeze { rows: 1, cols: 1 });
        let f = d.filter.as_ref().unwrap();
        assert_eq!(f.range, "A1:B3");
        assert_eq!(f.columns["A"].values.as_deref(), Some(&["apple".to_string()][..]));
        assert_eq!(d.charts.len(), 1);
        let c = &d.charts[0];
        assert_eq!((c.kind.as_str(), c.range.as_str(), c.title.as_str(), c.anchor.as_str()), ("column", "A1:B3", "Kilos", "F2"));
        assert!(c.header && c.labels);
        assert_eq!(back.sheets[1].cells["A1"], "=Data!B2+'My sheet'!B1");
    }

    #[test]
    fn formulas_get_the_prefixes_excel_wants() {
        assert_eq!(formula_out("=CONCAT(A1;\"x\")"), "_xlfn.CONCAT(A1,\"x\")");
        assert_eq!(formula_out("=CERCA.X(1;A:A;B:B)"), "_xlfn.XLOOKUP(1,A:A,B:B)");
        assert_eq!(formula_in("_xlfn.XLOOKUP(1,A1:A3,B1:B3)"), "=XLOOKUP(1,A1:A3,B1:B3)");
        assert_eq!(text_cell("12"), "'12");
        assert_eq!(text_cell("=x"), "'=x");
        assert_eq!(text_cell("hello"), "hello");
    }

    #[test]
    fn shared_formulas_spread_to_their_cells() {
        let xml = format!(
            "<worksheet xmlns=\"{NS_MAIN}\"><sheetData><row r=\"1\"><c r=\"A1\"><v>1</v></c><c r=\"B1\"><f t=\"shared\" ref=\"B1:B3\" si=\"0\">A1*2</f><v>2</v></c></row>\
             <row r=\"2\"><c r=\"B2\"><f t=\"shared\" si=\"0\"/><v>0</v></c></row><row r=\"3\"><c r=\"B3\"><f t=\"shared\" si=\"0\"/></c></row></sheetData></worksheet>"
        );
        let doc = Document::parse(&xml).unwrap();
        let mut s = Sheet::named("S");
        read_sheet(&doc, &[], (&RichTexts::default(), &|_| CellFormat::default()), &[], &HashSet::new(), &mut s, &mut Room::default());
        assert_eq!(s.cells["B2"], "=A2*2");
        assert_eq!(s.cells["B3"], "=A3*2");
    }

    #[test]
    fn a_formula_that_would_damage_the_file_is_text_in_it() {
        let long = format!("=LEN(\"{}\")", "x".repeat(300));
        let bad = ["=SUM(", "=1+*2", "=A1:", "=Nope!A1", "=SUM()", "=1+IF(A2)", "=PI(3)", &long];
        let good = ["=SUM(A1:A2)", "=Unknown(A1)", "=nobody+1", "=S!A1", "=IF(A1,,2)", "=ROUND(A1;1)", "=#REF!+1", "=-A1%"];
        let mut s = Sheet::named("S");
        for (i, f) in good.iter().chain(&bad).enumerate() {
            s.cells.insert(format!("C{}", i + 1), f.to_string());
        }
        // What a file brought stays a formula, also when it moved.
        s.cells.insert("D1".into(), "=A5~~B9".into());
        s.kept.0.insert("D9".into(), crate::eval::Kept { raw: "=A4~~B8".into(), value: Value::Number(1.0), seen: None });
        let wb = Workbook { sheets: vec![s], ..Default::default() };
        let back = import(&export(&wb).unwrap()).unwrap();
        let is = |i: usize| back.sheets[0].cells[&format!("C{}", i + 1)].clone();
        for (i, f) in good.iter().enumerate() {
            assert!(is(i).starts_with('='), "{f}: {}", is(i));
        }
        for (i, f) in bad.iter().enumerate() {
            assert_eq!(is(good.len() + i), format!("'{f}"));
        }
        assert!(back.sheets[0].cells["D1"].starts_with('='));
        // Also by way of the other format, which holds all of them.
        let by = import(&export(&crate::ods_io::import(&crate::ods_io::export(&wb).unwrap()).unwrap()).unwrap()).unwrap();
        for (i, f) in bad.iter().enumerate() {
            assert!(!by.sheets[0].cells[&format!("C{}", good.len() + i + 1)].starts_with('='), "{f}");
        }
        assert!(leaves_formulas(&crate::ods_io::import(&crate::ods_io::export(&wb).unwrap()).unwrap()) && !leaves_formulas(&wb));
        // The other format takes them as they are.
        let ods = crate::ods_io::import(&crate::ods_io::export(&wb).unwrap()).unwrap();
        assert!(ods.sheets[0].cells[&format!("C{}", good.len() + 1)].starts_with('='));
    }

    #[test]
    fn a_part_says_what_it_is_at_its_start() {
        assert_eq!(root("\u{feff}<?xml version=\"1.0\"?>\n<!-- <a> -->\n<x:worksheet xmlns:x=\"y\"><x:a/>"), "worksheet");
        assert_eq!((root("<chartsheet/>"), root(""), root("<?xml")), ("chartsheet", "", ""));
        assert!(all_chart("<chartsheet/>") && is_sheet("<chartsheet/>") && !is_sheet("<dialogsheet>"));
    }

    #[test]
    fn hostile_archives_are_refused() {
        assert!(import(b"not a zip").is_err());
    }

    #[test]
    fn colors_by_number_and_the_files_own_font() {
        let theme = Theme::read(&format!("<a:theme xmlns:a=\"{NS_A}\"><a:themeElements><a:clrScheme name=\"x\"><a:dk1><a:sysClr val=\"windowText\" lastClr=\"000000\"/></a:dk1><a:lt1><a:sysClr val=\"window\" lastClr=\"FFFFFF\"/></a:lt1><a:accent1><a:srgbClr val=\"4472C4\"/></a:accent1></a:clrScheme></a:themeElements></a:theme>"));
        let s = format!(
            "<styleSheet xmlns=\"{NS_MAIN}\"><fonts><font><sz val=\"10\"/><name val=\"Arial\"/></font><font><sz val=\"14\"/><color theme=\"4\"/><name val=\"Cambria\"/></font><font><sz val=\"10\"/><color theme=\"1\"/><name val=\"arial\"/></font></fonts>\
             <fills><fill><patternFill patternType=\"none\"/></fill><fill><patternFill patternType=\"gray125\"/></fill><fill><patternFill patternType=\"solid\"><fgColor theme=\"4\" tint=\"0.79998168889431442\"/></patternFill></fill><fill><patternFill patternType=\"solid\"><fgColor indexed=\"13\"/></patternFill></fill></fills>\
             <borders><border/><border><start style=\"thin\"><color indexed=\"64\"/></start><top style=\"double\"><color rgb=\"FFFF0000\"/></top></border></borders>\
             <cellStyleXfs><xf fontId=\"0\"/></cellStyleXfs>\
             <cellXfs><xf fontId=\"0\" fillId=\"1\"/><xf fontId=\"1\" fillId=\"2\" borderId=\"1\"/><xf fontId=\"2\" fillId=\"3\"><alignment textRotation=\"135\" horizontal=\"right\" indent=\"2\"/></xf></cellXfs></styleSheet>"
        );
        assert_eq!(default_font(&s), Some(("Arial".into(), 10.0)));
        let v = read_styles(&s, &theme);
        assert!(v[0].is_empty(), "{:?}", v[0]);
        assert_eq!((v[1].size, v[1].font.as_deref(), v[1].color.as_deref(), v[1].fill.as_deref()), (Some(14.0), Some("Cambria"), Some("#4472c4"), Some("#dae3f3")));
        assert_eq!(v[1].border, Some(Borders { left: Some("thin".into()), top: Some("thick #ff0000".into()), ..Default::default() }));
        assert_eq!((v[2].size, &v[2].font, &v[2].color, v[2].fill.as_deref(), v[2].turn, v[2].indent), (None, &None, &None, Some("#ffff00"), -45, 2));
    }
}
