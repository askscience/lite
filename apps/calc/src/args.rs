//! What the assistant passes to Calc's tools, read the way LiteAura's tools read it:
//! cells as a map, a table of rows or a list, tabs by name or number, formats by
//! their many spellings.

use lite_calc_core::engine::{self, Pos};
use lite_calc_core::workbook::{self, FormatPatch, Workbook, MAX_CELL_VALUE_LEN, MAX_CELLS};
use lite_compat::errors::AppError;
use lite_mcp::Args;
use serde_json::{Map, Value};

/// A param that may be text or a number (`"sheet": 2`).
pub fn param_text(params: &Value, key: &str) -> Option<String> {
    match params.get(key)? {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The tab a call names (`sheet`: its name or 1-based position), else the
/// active one.
pub fn tab_index(wb: &Workbook, params: &Value) -> Result<usize, String> {
    let name = param_text(params, "sheet").or_else(|| param_text(params, "tab"));
    wb.find_sheet(name.as_deref()).ok_or_else(|| {
        let names: Vec<&str> = wb.sheets.iter().map(|s| s.name.as_str()).collect();
        format!("No sheet called \"{}\" — the sheets are: {}", name.unwrap_or_default(), names.join(", "))
    })
}

pub fn value_to_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        Value::Bool(b) => if *b { "TRUE".into() } else { "FALSE".into() },
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// Column letters for a 0-based index: 0 → A, 25 → Z, 26 → AA.
pub fn column_name(index: usize) -> String {
    engine::col_name(index as u32)
}

/// Rows of values into `{ "A1": …, "B1": … }`, skipping empty values;
/// `origin` is where the first value lands.
pub fn rows_to_cells(rows: &[Value], origin: Pos) -> Map<String, Value> {
    let mut map = Map::new();
    for (r, row) in rows.iter().enumerate() {
        let Some(values) = row.as_array() else { continue };
        for (c, value) in values.iter().enumerate() {
            if value.is_null() || value.as_str().is_some_and(|s| s.is_empty()) {
                continue;
            }
            map.insert(format!("{}{}", column_name(origin.col as usize + c), origin.row as usize + r), value.clone());
        }
    }
    map
}

pub fn incoming_cells(params: &Value) -> Result<Map<String, Value>, AppError> {
    normalize_cells(incoming_cells_raw(params)?)
}

/// `calc_create`'s optional seed cells: none given is an empty sheet, but
/// cells that are given are checked exactly like `calc_write` checks them, so
/// a bad reference is an error instead of a silently empty sheet.
pub fn initial_cells(params: &Value) -> Result<Map<String, Value>, AppError> {
    match incoming_cells_raw(params) {
        Ok(raw) => normalize_cells(raw),
        Err(_) => Ok(Map::new()),
    }
}

/// Accept cell input in whatever JSON shape the model naturally emits, and
/// normalize it to a `{ "A1": value }` map:
///  - `{ cells: {A1: "v", ...} }` (keys may name a sheet: `"Data!A1"`)
///  - `{ cells: [["A1","v"], ...] }` (array of [ref, value] pairs)
///  - `{ cells: [{"A1":"v"}, ...] }` (array of single-cell objects)
///  - `{ cell: {A1: "v"} }` or `{ ref: "A1", value: "v" }` (one cell)
///  - `{ data: [["Item","Cost"],[…]] }` rows (row 1 at A1, or at `start`)
///  - top-level `{ A1: "v", ... }` next to `sheet_id`/`title`
pub fn incoming_cells_raw(params: &Value) -> Result<Map<String, Value>, AppError> {
    if let Some(obj) = params.get("cells").and_then(|v| v.as_object()) {
        return Ok(obj.clone());
    }
    if let Some(arr) = params.get("cells").and_then(|v| v.as_array()) {
        let mut map = Map::new();
        for item in arr {
            if let Some(pair) = item.as_array() {
                if pair.len() == 2 {
                    if let Some(k) = pair[0].as_str() {
                        map.insert(k.to_string(), pair[1].clone());
                    }
                }
            } else if let Some(obj) = item.as_object() {
                for (k, v) in obj {
                    map.insert(k.clone(), v.clone());
                }
            }
        }
        return Ok(map);
    }
    if let Some(cell) = params.get("cell").and_then(|v| v.as_object()) {
        return Ok(cell.clone());
    }
    // A table of rows — `data: [["Item","Cost"],["Flights",184]]` — is how
    // models write a sheet when they do not think in cell names. Row 1 is A1
    // unless `start` names another corner.
    let origin = params.param_str("start").and_then(|s| engine::parse_ref(&s)).unwrap_or(Pos { row: 1, col: 0 });
    for key in ["data", "rows", "values", "table"] {
        if let Some(rows) = params.get(key).and_then(|v| v.as_array()) {
            if rows.iter().all(|r| r.is_array()) && !rows.is_empty() {
                return Ok(rows_to_cells(rows, origin));
            }
        }
    }
    if let (Some(r), Some(v)) = (params.param_str("ref"), params.get("value")) {
        let mut map = Map::new();
        map.insert(r, v.clone());
        return Ok(map);
    }
    if let Some(obj) = params.as_object() {
        const KNOWN: &[&str] = &["sheet_id", "title", "cells", "cell", "ref", "value", "rows", "cols", "name", "sheet", "tab", "start", "sheets"];
        let mut map = Map::new();
        for (k, v) in obj {
            if !KNOWN.contains(&k.as_str()) {
                map.insert(k.clone(), v.clone());
            }
        }
        if !map.is_empty() {
            return Ok(map);
        }
    }
    Err(AppError::BadRequest(
        "cells required — pass an object like {\"A1\":\"100\",\"B1\":\"=SUM(A1:A5)\"} under \"cells\"".into(),
    ))
}

/// Normalize model-provided cells into `{ "A1": "value" }` form (a key may
/// carry its sheet: `"Data!B2"`, `"'My sheet'!B2"`):
/// - refs are uppercased and validated (must be plain `A1`-style refs —
///   anything else gets a clear error instead of being stored junk),
/// - numbers/bools are stringified.
pub fn normalize_cells(map: Map<String, Value>) -> Result<Map<String, Value>, AppError> {
    let mut out = Map::new();
    for (k, v) in map {
        let (sheet, cell) = split_sheet_key(&k);
        let cell = cell.trim().to_uppercase();
        if !is_valid_cell_ref(&cell) {
            return Err(AppError::BadRequest(format!(
                "invalid cell ref '{k}' — use A1-style references like \"B7\" (or \"Sheet2!B7\"), up to column GR and row 10000"
            )));
        }
        let value = match v {
            Value::String(s) => s,
            Value::Number(n) => n.to_string(),
            Value::Bool(b) => if b { "TRUE".into() } else { "FALSE".into() },
            Value::Null => String::new(),
            other => {
                return Err(AppError::BadRequest(format!(
                    "cell {cell}: value must be a string, number or bool, got {}",
                    rtype(&other)
                )))
            }
        };
        let key = match sheet {
            Some(s) => format!("{s}!{cell}"),
            None => cell,
        };
        out.insert(key, Value::String(value));
    }
    Ok(out)
}

/// `Data!B2` → (Some("Data"), "B2"); `'My sheet'!B2` unquoted; `B2` alone.
pub fn split_sheet_key(k: &str) -> (Option<String>, String) {
    match k.rsplit_once('!') {
        Some((s, c)) => {
            let s = s.trim();
            let s = s.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')).map(|x| x.replace("''", "'")).unwrap_or_else(|| s.to_string());
            (Some(s), c.to_string())
        }
        None => (None, k.to_string()),
    }
}

pub fn rtype(v: &Value) -> &'static str {
    match v {
        Value::Array(_) => "array",
        Value::Object(_) => "object",
        _ => "value",
    }
}

/// Write normalized cells into a workbook (`default` is the tab for keys
/// that name none). Returns how many cells were written.
pub fn apply_cells(wb: &mut Workbook, default: usize, cells: &Map<String, Value>) -> Result<usize, AppError> {
    let mut n = 0;
    for (k, v) in cells {
        let (sheet, cell) = split_sheet_key(k);
        let si = match sheet {
            Some(name) => wb
                .find_sheet(Some(&name))
                .ok_or_else(|| AppError::BadRequest(format!("No sheet called \"{name}\" (cell {k}) — add it with calc_sheets first")))?,
            None => default,
        };
        let text = value_to_string(v);
        if text.chars().count() > MAX_CELL_VALUE_LEN {
            return Err(AppError::BadRequest(format!("Value in {k} is too long (max {MAX_CELL_VALUE_LEN} chars)")));
        }
        let s = &mut wb.sheets[si];
        if text.trim().is_empty() {
            s.cells.remove(&cell);
        } else {
            s.cells.insert(cell, text);
        }
        n += 1;
    }
    for s in &mut wb.sheets {
        s.fit();
    }
    if wb.cell_count() > MAX_CELLS {
        return Err(AppError::BadRequest(format!("Too many cells (max {MAX_CELLS})")));
    }
    Ok(n)
}

pub fn sheet_names(wb: &Workbook) -> Vec<String> {
    wb.sheets.iter().map(|s| s.name.clone()).collect()
}

pub fn opt_bool(params: &Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|k| params.param_bool(k))
}

/// A colour param: `#rrggbb`, a few names, or "none"/"" to clear.
pub fn color_param(params: &Value, keys: &[&str]) -> Result<Option<Option<String>>, String> {
    let Some(raw) = keys.iter().find_map(|k| params.get(*k)) else { return Ok(None) };
    let text = match raw {
        Value::Null => return Ok(Some(None)),
        Value::String(s) => s.trim().to_lowercase(),
        _ => return Err("colours are text like \"#ff0000\"".into()),
    };
    if text.is_empty() || text == "none" || text == "transparent" || text == "default" {
        return Ok(Some(None));
    }
    let named = match text.as_str() {
        "red" => "#e53935",
        "green" => "#43a047",
        "blue" => "#1e88e5",
        "yellow" => "#fdd835",
        "orange" => "#fb8c00",
        "purple" => "#8e24aa",
        "grey" | "gray" => "#9e9e9e",
        "black" => "#000000",
        "white" => "#ffffff",
        "light yellow" => "#fff9c4",
        "light green" => "#c8e6c9",
        "light blue" => "#bbdefb",
        "light red" | "pink" => "#ffcdd2",
        "light grey" | "light gray" => "#eeeeee",
        other => other,
    };
    workbook::clean_color(named).map(|c| Some(Some(c))).ok_or_else(|| format!("\"{text}\" is not a colour: use #rrggbb"))
}

pub fn format_patch(params: &Value) -> Result<FormatPatch, String> {
    let mut p = FormatPatch {
        clear: params.param_bool("clear").unwrap_or(false),
        b: opt_bool(params, &["bold", "b"]),
        i: opt_bool(params, &["italic", "i"]),
        u: opt_bool(params, &["underline", "u"]),
        s: opt_bool(params, &["strike", "strikethrough"]),
        wrap: opt_bool(params, &["wrap", "wrap_text"]),
        color: color_param(params, &["color", "text_color", "font_color"])?,
        fill: color_param(params, &["fill", "background", "fill_color", "bg"])?,
        ..Default::default()
    };
    if let Some(n) = params.param_f64("font_size").or_else(|| params.param_f64("size")) {
        p.size = Some(workbook::clean_size(n as f32).filter(|_| n > 0.0));
    }
    if let Some(f) = params.param_str("font") {
        p.font = Some(workbook::clean_font(&f).filter(|f| !matches!(f.to_lowercase().as_str(), "none" | "default")));
    }
    if let Some(n) = params.param_f64("rotation") {
        if !(-90.0..=90.0).contains(&n) {
            return Err(format!("rotation {n}: use -90 to 90 degrees (90 reads upwards)"));
        }
        p.turn = Some(n.round() as i16);
    }
    if let Some(n) = params.param_u32("indent") {
        p.indent = Some(n.min(15) as u8);
    }
    if let Some(a) = params.param_str("align") {
        let a = a.to_lowercase();
        p.align = Some(match a.as_str() {
            "left" | "start" => Some("left".into()),
            "center" | "centre" | "middle" => Some("center".into()),
            "right" | "end" => Some("right".into()),
            "" | "none" | "default" | "general" => None,
            other => return Err(format!("align \"{other}\": use left, center or right")),
        });
    }
    if let Some(a) = params.param_str("valign").or_else(|| params.param_str("vertical_align")) {
        let a = a.to_lowercase();
        p.valign = Some(match a.as_str() {
            "top" => Some("top".into()),
            "middle" | "center" | "centre" => Some("middle".into()),
            "bottom" => Some("bottom".into()),
            "" | "none" | "default" => None,
            other => return Err(format!("valign \"{other}\": use top, middle or bottom")),
        });
    }
    if let Some(b) = params.param_str("border").or_else(|| params.param_str("borders")) {
        let mode = b.to_lowercase();
        if !["all", "outer", "inner", "none", "top", "bottom", "left", "right"].contains(&mode.as_str()) {
            return Err(format!("border \"{b}\": use all, outer, inner, top, bottom, left, right or none"));
        }
        let style = params.param_str("border_style").unwrap_or_else(|| "thin".into()).to_lowercase();
        if !workbook::BORDER_STYLES.contains(&style.as_str()) {
            return Err(format!("border_style \"{style}\": use thin, medium, thick or dashed"));
        }
        p.border = Some((mode, style));
    }
    let kind = params.param_str("number_format").or_else(|| params.param_str("format"));
    if let Some(kind) = kind {
        let decimals = params.param_u32("decimals").map(|d| d.min(10) as u8);
        let thousands = params.param_bool("thousands");
        let symbol = params.param_str("currency_symbol").or_else(|| params.param_str("symbol"));
        p.num = Some(
            workbook::num_format_from(&kind, decimals, thousands, symbol)
                .ok_or_else(|| format!("number_format \"{kind}\": use number, percent, currency, date, time, datetime, text or general"))?,
        );
    } else if let Some(d) = params.param_u32("decimals") {
        p.num = Some(Some(lite_calc_core::numfmt::NumFormat {
            kind: "number".into(),
            decimals: Some(d.min(10) as u8),
            thousands: params.param_bool("thousands").unwrap_or(false),
            ..Default::default()
        }));
    }
    Ok(p)
}

/// `B12`: capital letters then digits, inside the grid.
fn is_valid_cell_ref(cell: &str) -> bool {
    let letters = cell.bytes().take_while(u8::is_ascii_uppercase).count();
    (1..=3).contains(&letters) && letters < cell.len() && cell[letters..].bytes().all(|c| c.is_ascii_digit()) && engine::parse_ref(cell).is_some_and(|p| p.row <= engine::MAX_ROWS && p.col < engine::MAX_COLS)
}
