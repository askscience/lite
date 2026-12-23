//! `lite-calc --mcp`: Calc's tools for AI clients, over MCP on stdin and stdout
//! (docs/mcp.md). Ported from LiteAura's Calc agent tools: the same names, aliases,
//! parameters and results, on the user's files instead of a table. `sheet_id` is a
//! file's path (or its title). When only cells change they are written into the file
//! as it is; a tool that must write the file anew refuses when that drops content,
//! unless told `allow_loss`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use lite_calc_core::engine::{self, col_name, parse_range, parse_ref, Pos};
use lite_calc_core::workbook::{self, Chart, Filter, Freeze, Sheet, Workbook};
use lite_impress::floats::Floats;
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_office::files;
use serde_json::{json, Value};

use crate::args::{self, apply_cells, format_patch, incoming_cells, initial_cells, opt_bool, param_text, sheet_names, tab_index};
use crate::doc::{self, Doc, Format, Loaded};
use crate::{APP, STORE};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");
const READ_LIMIT: usize = 2000;

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Calc");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

fn err(m: impl Into<String>) -> ToolError {
    ToolError::new(m)
}

struct Work {
    path: PathBuf,
    format: Format,
    wb: Workbook,
    file: Option<Arc<Vec<u8>>>,
    /// The workbook as the file has it.
    base: Option<Workbook>,
    lock: Option<lite_office::crypt::Lock>,
    floats: Option<Floats>,
}

impl Work {
    fn open(a: &Value) -> Result<Work, ToolError> {
        let path = STORE.target(a.param_str_any(&["sheet_id", "id", "path"]).as_deref()).map_err(err)?;
        Work::read(path)
    }

    fn read(path: PathBuf) -> Result<Work, ToolError> {
        let l = doc::load(&path.file_name().unwrap_or_default().to_string_lossy(), std::fs::read(&path)?).map_err(|e| if e == doc::LOCKED { err(format!("{e}: only the user can open it, in Calc")) } else { err(e) })?;
        if l.damaged.is_some() {
            return Err(err("the file is damaged: Calc can open what is left of it and save that as a new file"));
        }
        Ok(Work { path, format: l.format, base: Some(l.wb.clone()), wb: l.wb, file: Some(l.file), lock: l.lock, floats: l.floats })
    }

    fn title(&self) -> String {
        files::title_of(&self.path)
    }

    fn reply(&self) -> Value {
        json!({ "sheet_id": self.path.to_string_lossy(), "title": self.title() })
    }

    /// The tab a call is about: its index.
    fn tab(&self, a: &Value) -> Result<usize, ToolError> {
        tab_index(&self.wb, a).map_err(err)
    }

    fn doc(&self) -> Doc {
        let l = Loaded { wb: self.wb.clone(), format: self.format, file: self.file.clone().unwrap_or_default(), base: self.base.clone(), lock: self.lock.clone(), floats: self.floats.clone(), damaged: None };
        if self.file.is_some() { Doc::opened(l, None, "", crate::locale()) } else { Doc::new(l.wb, "", crate::locale()) }
    }

    fn save(&mut self, a: &Value) -> Result<(), ToolError> {
        self.wb.validate().map_err(err)?;
        let d = self.doc();
        let snap = d.snap();
        let w = snap.encode(self.format).map_err(err)?;
        let lost = if self.format == Format::Csv { d.format_loses(Format::Csv) } else { w.lost };
        if !lost.is_empty() && a.param_bool("allow_loss") != Some(true) {
            let what: Vec<String> = lost.iter().map(|l| format!("{l:?}").to_lowercase()).collect();
            return Err(err(format!("Saving \"{}\" this way would remove content ({}). Ask the user, then call again with allow_loss: true, or export a copy", self.title(), what.join(", "))));
        }
        STORE.write(&self.path, &snap.sealed(&w.bytes, self.format, false).map_err(err)?)?;
        changed(&self.path);
        Ok(())
    }
}

fn changed(path: &Path) {
    STORE.touch(path);
    lite_core::bus::send(APP, &format!("changed {}", path.display()));
    crate::notify_widgets();
}

/// The range a call names, or `None` without one.
fn range(a: &Value, s: &Sheet, key: &str) -> Result<Option<(Pos, Pos)>, ToolError> {
    match a.param_str(key).filter(|r| !r.trim().is_empty()) {
        Some(r) => parse_range(&r, s.rows).map(Some).ok_or_else(|| err(format!("\"{r}\" is not a range (use A1:C10)"))),
        None => Ok(None),
    }
}

fn create(a: &Value) -> Result<Value, ToolError> {
    let title = a.param_str_any(&["title", "name"]).map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).unwrap_or_else(|| "Untitled".into());
    let mut wb = Workbook::default();
    let mut count = 0;
    if let Some(list) = a.get("sheets").and_then(Value::as_array).filter(|l| !l.is_empty()) {
        wb.sheets.clear();
        for (i, s) in list.iter().enumerate() {
            let name = s.as_str().map(String::from).or_else(|| s.param_str("name")).unwrap_or_else(|| format!("Sheet{}", i + 1));
            wb.sheets.push(Sheet::named(workbook::clean_sheet_name(&name).as_deref().unwrap_or("Sheet")));
        }
        for (i, s) in list.iter().enumerate() {
            if s.is_object() {
                count += apply_cells(&mut wb, i, &initial_cells(s)?)?;
            }
        }
    }
    count += apply_cells(&mut wb, 0, &initial_cells(a)?)?;
    let first = &mut wb.sheets[0];
    for (k, f) in [("rows", &mut first.rows), ("cols", &mut first.cols)] {
        if let Some(n) = a.param_u32(k) {
            *f = (*f).max(n);
        }
    }
    wb.sheets.iter_mut().for_each(Sheet::fit);
    let path = files::free_path(&files::documents(), &files::file_name(&title, "ods"));
    let mut w = Work { path, format: Format::Ods, wb, file: None, base: None, lock: None, floats: None };
    w.save(a)?;
    let mut v = w.reply();
    v["rows"] = json!(w.wb.sheets[0].rows);
    v["cols"] = json!(w.wb.sheets[0].cols);
    v["count"] = json!(count);
    v["sheets"] = json!(sheet_names(&w.wb));
    Ok(v)
}

fn write(a: &Value) -> Result<Value, ToolError> {
    let cells = incoming_cells(a)?;
    let mut w = Work::open(a)?;
    let i = w.tab(a)?;
    let n = apply_cells(&mut w.wb, i, &cells)?;
    w.wb.sheets.iter_mut().for_each(Sheet::fit);
    w.save(a)?;
    let mut v = w.reply();
    v["sheet"] = json!(w.wb.sheets[i].name);
    v["count"] = json!(n);
    Ok(v)
}

fn clear(a: &Value) -> Result<Value, ToolError> {
    let mut w = Work::open(a)?;
    let one = param_text(a, "sheet").is_some() || a.param_str("range").is_some();
    let tabs = if one { vec![w.tab(a)?] } else { (0..w.wb.sheets.len()).collect() };
    let mut n = 0;
    for i in tabs {
        let r = range(a, &w.wb.sheets[i], "range")?;
        let s = &mut w.wb.sheets[i];
        let was = s.cells.len();
        s.cells.retain(|k, _| match (r, parse_ref(k)) {
            (Some((a, b)), Some(p)) => !((a.row..=b.row).contains(&p.row) && (a.col..=b.col).contains(&p.col)),
            _ => false,
        });
        n += was - s.cells.len();
    }
    w.save(a)?;
    let mut v = w.reply();
    v["cleared"] = json!(n);
    Ok(v)
}

/// Whether a cell is in a range; without one all are.
fn within(r: Option<(Pos, Pos)>, k: &str) -> bool {
    r.is_none_or(|(a, b)| parse_ref(k).is_some_and(|p| (a.row..=b.row).contains(&p.row) && (a.col..=b.col).contains(&p.col)))
}

fn read(a: &Value) -> Result<Value, ToolError> {
    let w = Work::open(a)?;
    let i = w.tab(a)?;
    let s = &w.wb.sheets[i];
    let r = range(a, s, "range")?;
    let mut keys: Vec<(Pos, &String)> = s.cells.keys().filter_map(|k| Some((parse_ref(k)?, k))).filter(|(p, _)| r.is_none_or(|(a, b)| (a.row..=b.row).contains(&p.row) && (a.col..=b.col).contains(&p.col))).collect();
    keys.sort();
    let total = keys.len();
    let cells: BTreeMap<String, String> = keys.into_iter().take(READ_LIMIT).map(|(_, k)| (k.clone(), s.cells[k].clone())).collect();
    let values = w.wb.evaluate();
    let mut v = w.reply();
    v["sheets"] = json!(sheet_names(&w.wb));
    v["sheet"] = json!(s.name);
    v["rows"] = json!(s.rows);
    v["cols"] = json!(s.cols);
    v["values"] = Value::Object(engine::formula_results_json(&cells, &values[i]));
    v["cells"] = json!(&cells);
    v["count"] = json!(total);
    v["hint"] = json!("`values` holds what each formula computes to: report those instead of redoing the math. Change cells with calc_write.");
    // The looks of what was asked for, not of a whole tab.
    let mut part = s.clone();
    part.formats = s.formats.iter().filter(|(k, _)| if total > READ_LIMIT { cells.contains_key(*k) } else { within(r, k) }).take(READ_LIMIT).map(|(k, f)| (k.clone(), f.clone())).collect();
    let meta = workbook::sheet_meta_json(&part);
    for k in ["formats", "charts", "freeze", "filter"] {
        if let Some(m) = meta.get(k) {
            v[k] = m.clone();
        }
    }
    if total > READ_LIMIT {
        v["truncated"] = json!(format!("Only the first {READ_LIMIT} of {total} cells are listed: pass a `range` to read the rest."));
    }
    Ok(v)
}

fn list(_: &Value) -> Result<Value, ToolError> {
    let v: Vec<Value> = STORE.recent().iter().map(|r| json!({ "sheet_id": r.path.to_string_lossy(), "title": r.title, "updated_at": files::local_time(r.at, "%Y-%m-%d %H:%M:%S") })).collect();
    Ok(json!({ "count": v.len(), "spreadsheets": v }))
}

fn delete(a: &Value) -> Result<Value, ToolError> {
    let id = a.param_str_any(&["sheet_id", "id"]).ok_or_else(|| err("sheet_id required"))?;
    if a.param_bool("confirm") != Some(true) {
        return Err(err("Deleting a whole spreadsheet needs confirm: true. To remove one tab use calc_sheets, to empty cells calc_clear"));
    }
    let path = STORE.target(Some(&id)).map_err(err)?;
    files::trash(&path)?;
    STORE.forget(&path);
    crate::notify_widgets();
    Ok(json!({ "sheet_id": path.to_string_lossy() }))
}

fn sheets(a: &Value) -> Result<Value, ToolError> {
    let action = a.param_str("action").unwrap_or_else(|| "list".into()).trim().to_lowercase();
    let mut w = Work::open(a)?;
    let name = param_text(a, "name");
    let position = a.param_u32("position").map(|p| (p as usize).saturating_sub(1));
    let done = match action.as_str() {
        "list" => String::new(),
        "add" | "create" => {
            let i = w.wb.add_sheet(name.as_deref(), position).map_err(err)?;
            w.wb.active = i;
            format!("added {}", w.wb.sheets[i].name)
        }
        "rename" => {
            let i = w.tab(a)?;
            let to = name.ok_or_else(|| err("rename needs `name`"))?;
            format!("renamed to {}", w.wb.rename_sheet(i, &to).map_err(err)?)
        }
        "delete" | "remove" => {
            if param_text(a, "sheet").is_none() {
                return Err(err("delete needs `sheet`: the tab's name or number"));
            }
            let i = w.tab(a)?;
            if !w.wb.sheets[i].cells.is_empty() && a.param_bool("confirm") != Some(true) {
                return Err(err(format!("The tab \"{}\" holds cells: pass confirm: true to delete it", w.wb.sheets[i].name)));
            }
            format!("deleted {}", w.wb.delete_sheet(i).map_err(err)?.name)
        }
        "duplicate" | "copy" => {
            let i = w.tab(a)?;
            let n = w.wb.duplicate_sheet(i, name.as_deref()).map_err(err)?;
            format!("copied to {}", w.wb.sheets[n].name)
        }
        "move" => {
            let i = w.tab(a)?;
            let to = w.wb.move_sheet(i, position.ok_or_else(|| err("move needs `position`"))?).map_err(err)?;
            format!("moved to {}", to + 1)
        }
        "activate" | "show" => {
            w.wb.active = w.tab(a)?;
            format!("active: {}", w.wb.sheets[w.wb.active].name)
        }
        other => return Err(err(format!("Unknown action \"{other}\": use list, add, rename, delete, duplicate, move or activate"))),
    };
    if action != "list" {
        w.save(a)?;
    }
    let active = w.wb.active;
    let tabs: Vec<Value> = w.wb.sheets.iter().enumerate().map(|(i, s)| json!({ "name": s.name, "position": i + 1, "cells": s.cells.len(), "active": i == active })).collect();
    let mut v = w.reply();
    v["sheets"] = json!(tabs);
    v["done"] = json!(done);
    Ok(v)
}

fn format(a: &Value) -> Result<Value, ToolError> {
    let p = format_patch(a).map_err(err)?;
    let mut w = Work::open(a)?;
    let i = w.tab(a)?;
    let mut list: Vec<String> = a.param_str_list("ranges").unwrap_or_default();
    list.extend(a.param_str("range"));
    let size = |k: &str| a.param_u32(k);
    let (cw, rh) = (size("col_width"), size("row_height"));
    let (hide_r, hide_c) = (a.param_bool("hide_rows"), a.param_bool("hide_columns"));
    if list.is_empty() || (p.is_empty() && cw.is_none() && rh.is_none() && hide_r.is_none() && hide_c.is_none()) {
        return Err(err("needs `range` and at least one property (bold, fill, number_format, ...)"));
    }
    let mut n = 0;
    for r in &list {
        let s = &mut w.wb.sheets[i];
        let (lo, hi) = parse_range(r, s.rows).ok_or_else(|| err(format!("\"{r}\" is not a range (use A1:C10)")))?;
        if (hi.row - lo.row + 1) as usize * (hi.col - lo.col + 1) as usize > 100_000 {
            return Err(err("That range is too large to format"));
        }
        if !p.is_empty() {
            n += workbook::format_range(s, lo, hi, &p);
        }
        if let Some(px) = cw {
            (lo.col..=hi.col).for_each(|c| { s.col_widths.insert(c.to_string(), px.clamp(workbook::MIN_COL_WIDTH, workbook::MAX_COL_WIDTH)); });
        }
        if let Some(px) = rh {
            (lo.row..=hi.row).for_each(|r| { s.row_heights.insert(r.to_string(), px.clamp(workbook::MIN_ROW_HEIGHT, workbook::MAX_ROW_HEIGHT)); });
        }
        for r in lo.row..=hi.row {
            match hide_r {
                Some(true) => drop(s.hidden_rows.insert(r)),
                Some(false) => drop(s.hidden_rows.remove(&r)),
                None => break,
            }
        }
        for c in lo.col..=hi.col {
            match hide_c {
                Some(true) => drop(s.hidden_cols.insert(c)),
                Some(false) => drop(s.hidden_cols.remove(&c)),
                None => break,
            }
        }
        s.fit();
    }
    w.save(a)?;
    let mut v = w.reply();
    v["sheet"] = json!(w.wb.sheets[i].name);
    v["count"] = json!(n);
    Ok(v)
}

fn sort(a: &Value) -> Result<Value, ToolError> {
    let mut w = Work::open(a)?;
    let i = w.tab(a)?;
    let (lo, hi) = range(a, &w.wb.sheets[i], "range")?.ok_or_else(|| err("range required (A1:D20)"))?;
    let down = opt_bool(a, &["desc", "descending"]).unwrap_or(false);
    let col = |s: &str| workbook::col_index(s.trim()).ok_or_else(|| err(format!("\"{s}\" is not a column")));
    let mut keys = Vec::new();
    match a.get("by") {
        Some(Value::Array(l)) => {
            for k in l {
                match k.as_str() {
                    Some(s) => keys.push((col(s)?, down)),
                    None => keys.push((col(&k.param_str_any(&["column", "col", "by"]).unwrap_or_default())?, opt_bool(k, &["desc", "descending"]).unwrap_or(false))),
                }
            }
        }
        Some(Value::String(s)) => {
            for s in s.split(',') {
                keys.push((col(s)?, down));
            }
        }
        _ => keys.push((lo.col, down)),
    }
    let values = w.wb.evaluate();
    let rows = workbook::sort_range(&mut w.wb.sheets[i], &values[i], lo, hi, &keys, a.param_bool("header").unwrap_or(false)).map_err(err)?;
    w.save(a)?;
    let mut v = w.reply();
    v["sheet"] = json!(w.wb.sheets[i].name);
    v["range"] = json!(a["range"]);
    v["rows"] = json!(rows);
    Ok(v)
}

fn filter(a: &Value) -> Result<Value, ToolError> {
    let mut w = Work::open(a)?;
    let i = w.tab(a)?;
    let r = range(a, &w.wb.sheets[i], "range")?;
    let s = &mut w.wb.sheets[i];
    s.unhide_filtered();
    if opt_bool(a, &["off", "remove"]) == Some(true) {
        s.filter = None;
    } else {
        if let Some((lo, hi)) = r {
            let columns = s.filter.take().map(|f| f.columns).unwrap_or_default();
            s.filter = Some(Filter { range: format!("{}:{}", engine::ref_name(lo), engine::ref_name(hi)), columns });
        }
        let f = s.filter.as_mut().ok_or_else(|| err("This tab has no filter yet: pass `range` (its first row holds the titles)"))?;
        if let Some(c) = a.param_str("column") {
            let k = col_name(workbook::col_index(&c).ok_or_else(|| err(format!("\"{c}\" is not a column")))?);
            if a.param_bool("clear_column") == Some(true) {
                f.columns.remove(&k);
            } else {
                let e = f.columns.entry(k).or_default();
                if let Some(v) = a.get("values").and_then(Value::as_array) {
                    e.values = Some(v.iter().map(args::value_to_string).collect());
                }
                if let Some(c) = a.param_str("condition") {
                    (e.condition, e.second) = (Some(c).filter(|c| !c.trim().is_empty()), None);
                }
            }
        }
    }
    w.save(a)?;
    let values = w.wb.evaluate();
    let s = &w.wb.sheets[i];
    let mut v = w.reply();
    v["sheet"] = json!(s.name);
    v["filter"] = json!(s.filter);
    v["hidden_rows"] = json!(workbook::hidden_rows(s, &values[i]).len());
    Ok(v)
}

fn chart(a: &Value) -> Result<Value, ToolError> {
    let action = a.param_str("action").unwrap_or_else(|| "add".into()).to_lowercase();
    let mut w = Work::open(a)?;
    let i = w.tab(a)?;
    let id = a.param_str_any(&["chart_id", "id"]);
    let kind = a.param_str_any(&["type", "kind"]).map(|k| k.to_lowercase());
    if let Some(k) = kind.as_deref().filter(|k| !workbook::CHART_KINDS.contains(k)) {
        return Err(err(format!("type \"{k}\": use column, bar, line, area or pie")));
    }
    let r = range(a, &w.wb.sheets[i], "range")?.map(|(lo, hi)| format!("{}:{}", engine::ref_name(lo), engine::ref_name(hi)));
    let on = a.param_str("range").and_then(|r| workbook::split_sheet(&r).0);
    if let Some(n) = on.as_ref().filter(|n| !w.wb.sheets.iter().any(|s| s.name.eq_ignore_ascii_case(n))) {
        return Err(err(format!("There is no tab called \"{n}\"")));
    }
    let own = w.wb.sheets[i].name.clone();
    let s = &mut w.wb.sheets[i];
    let set = |c: &mut Chart| {
        if let Some(k) = &kind { c.kind = k.clone(); }
        if let Some(r) = &r { c.range = r.clone(); c.source = on.clone().filter(|n| !n.eq_ignore_ascii_case(&own)).unwrap_or_default(); }
        if let Some(t) = a.param_str("title") { c.title = t; }
        if let Some(p) = a.param_str("anchor").filter(|p| parse_ref(p).is_some()) { c.anchor = p.to_uppercase(); }
        if let Some(n) = a.param_u32("width") { c.width = n; }
        if let Some(n) = a.param_u32("height") { c.height = n; }
        if let Some(b) = a.param_bool("header") { c.header = b; }
        if let Some(b) = a.param_bool("labels") { c.labels = b; }
        workbook::sanitize_chart(c);
    };
    let mut out_id = id.clone();
    match action.as_str() {
        "list" => {}
        "add" | "create" | "insert" => {
            let rng = r.as_deref().ok_or_else(|| err("add needs `range` (A1:C8)"))?;
            if s.charts.len() >= workbook::MAX_CHARTS {
                return Err(err(format!("At most {} charts per tab", workbook::MAX_CHARTS)));
            }
            let end = parse_range(rng, s.rows).map(|x| x.1.col + 2).unwrap_or(4).min(engine::MAX_COLS - 1);
            let mut c = Chart { id: workbook::new_chart_id(), anchor: format!("{}2", col_name(end)), ..Default::default() };
            set(&mut c);
            out_id = Some(c.id.clone());
            s.charts.push(c);
        }
        "update" | "edit" | "delete" | "remove" => {
            let k = s.charts.iter().position(|c| Some(&c.id) == id.as_ref()).ok_or_else(|| err("needs the `chart_id` of a chart of this tab (see action: \"list\")"))?;
            if action.starts_with('u') || action.starts_with('e') {
                set(&mut s.charts[k]);
            } else {
                s.charts.remove(k);
            }
        }
        other => return Err(err(format!("Unknown action \"{other}\": use add, update, delete or list"))),
    }
    let (name, charts) = (s.name.clone(), json!(s.charts));
    if action != "list" {
        w.save(a)?;
    }
    let mut v = w.reply();
    v["sheet"] = json!(name);
    v["action"] = json!(action);
    v["chart_id"] = json!(out_id);
    v["charts"] = charts;
    Ok(v)
}

fn freeze(a: &Value) -> Result<Value, ToolError> {
    let mut w = Work::open(a)?;
    let i = w.tab(a)?;
    let s = &mut w.wb.sheets[i];
    s.freeze = Freeze { rows: a.param_u32("rows").unwrap_or(0).min(s.rows), cols: a.param_u32("cols").unwrap_or(0).min(s.cols) };
    let (name, f) = (s.name.clone(), json!(s.freeze));
    w.save(a)?;
    let mut v = w.reply();
    v["sheet"] = json!(name);
    v["freeze"] = f;
    Ok(v)
}

fn export(a: &Value) -> Result<Value, ToolError> {
    let f = a.param_str("format").unwrap_or_else(|| "xlsx".into()).to_lowercase();
    let format = Format::of(f.trim_start_matches('.')).ok_or_else(|| err("format must be xlsx, ods or csv"))?;
    let w = Work::open(a)?;
    let d = w.doc();
    let lost = d.format_loses(format);
    let snap = d.snap();
    let bytes = snap.encode(format).map_err(err)?.bytes;
    let bytes = snap.sealed(&bytes, format, false).map_err(err)?;
    let path = files::free_path(&files::documents(), &files::file_name(&w.title(), format.ext()));
    lite_core::paths::write_atomic(&path, &bytes)?;
    let mut v = w.reply();
    v["format"] = json!(format.ext());
    v["filename"] = json!(path.file_name().unwrap_or_default().to_string_lossy());
    v["path"] = json!(path.to_string_lossy());
    if !lost.is_empty() {
        v["left_out"] = json!(lost.iter().map(|l| format!("{l:?}").to_lowercase()).collect::<Vec<_>>());
    }
    Ok(v)
}

fn import(a: &Value) -> Result<Value, ToolError> {
    let p = a.param_str_any(&["path", "file"]).ok_or_else(|| err("path required (.xlsx, .ods or .csv in the user's files)"))?;
    let p = files::in_home(&p).map_err(err)?;
    let w = Work::read(p.clone())?;
    changed(&p);
    if !lite_ui::app::send(APP, &format!("open {}", p.display())) && std::env::var_os("WAYLAND_DISPLAY").is_some() {
        lite_core::widgets::open_app(APP, Some(&format!("open {}", p.display())));
    }
    let mut v = w.reply();
    v["sheets"] = json!(sheet_names(&w.wb));
    v["count"] = json!(w.wb.cell_count());
    Ok(v)
}

/// An object schema: a property given as a string is of that type, null is left out.
fn schema(mut props: Value, need: &[&str], tab: bool, writes: bool) -> Value {
    let p = props.as_object_mut().expect("an object");
    for v in p.values_mut() {
        if let Some(t) = v.as_str() {
            *v = json!({ "type": t });
        }
    }
    p.entry("sheet_id").or_insert(json!({ "type": "string", "description": "File path or title; default: the one used last" }));
    p.retain(|_, v| !v.is_null());
    if tab {
        p.insert("sheet".into(), json!({ "type": ["string", "integer"], "description": "Tab name or number; default: the active tab" }));
    }
    if writes {
        p.insert("allow_loss".into(), json!({ "type": "boolean", "description": "Write even when content Calc cannot keep is removed" }));
    }
    json!({ "type": "object", "properties": props, "required": need })
}

pub fn tools() -> Vec<Tool> {
    let cells = json!({ "type": ["object", "array"], "description": "{\"A1\": \"value\", \"B2\": \"=SUM(B1)\"}, or rows of values" });
    let num = json!({ "type": "string", "description": "number, percent, currency, date, time, datetime, text, general, or a code like 0.00%, #,##0.0;[Red]-#,##0.0, d mmm yyyy, [h]:mm, # ?/?" });
    vec![
        Tool::new("calc_create", create)
            .description("Create a spreadsheet, filled in the same call: `cells` for the first tab, or `sheets` for several.")
            .aliases(&["create_spreadsheet", "create_sheet", "new_sheet", "new_spreadsheet", "spreadsheet_create"])
            .schema(schema(json!({ "sheet_id": null, "title": "string", "cells": cells, "data": { "type": "array" }, "rows": "integer", "cols": "integer", "sheets": { "type": "array", "description": "[{name, cells or data}]" } }), &[], false, false)),
        Tool::new("calc_write", write)
            .description("Write cells (only the ones listed); an empty string clears one, a key like \"Data!B2\" names its tab.")
            .aliases(&["set_cell", "set_cells", "write_sheet", "edit_spreadsheet", "update_spreadsheet"])
            .schema(schema(json!({ "cells": cells }), &[], true, true)),
        Tool::new("calc_clear", clear).description("Empty cells: a range, a tab, or every tab; formats and charts stay.").aliases(&["clear_sheet", "clear_spreadsheet", "empty_sheet", "wipe_sheet"]).destructive().schema(schema(json!({ "range": "string" }), &[], true, true)),
        Tool::new("calc_read", read).description("Read a tab: its cells, what formulas compute to, formats, notes, links, allowed values, charts, filter.").aliases(&["read_sheet", "read_spreadsheet", "get_sheet", "get_spreadsheet"]).read_only().schema(schema(json!({ "range": "string" }), &[], true, false)),
        Tool::new("calc_list", list).description("List the recent spreadsheets, latest first.").aliases(&["list_sheets", "list_spreadsheets", "sheets", "spreadsheets"]).read_only().schema(json!({ "type": "object", "properties": {} })),
        Tool::new("calc_delete", delete).description("Move a whole spreadsheet to the Trash.").aliases(&["delete_spreadsheet", "remove_spreadsheet"]).destructive().schema(schema(json!({ "sheet_id": "string", "confirm": "boolean" }), &["sheet_id"], false, false)),
        Tool::new("calc_sheets", sheets)
            .description("List, add, rename, delete, duplicate, move or activate the tabs of a spreadsheet; formulas follow a rename.")
            .aliases(&["calc_tabs", "spreadsheet_tabs", "add_sheet_tab", "calc_sheet"])
            .schema(schema(json!({ "action": { "type": "string", "enum": ["list", "add", "rename", "delete", "duplicate", "move", "activate"] }, "name": "string", "position": { "type": "integer", "description": "From 1" }, "confirm": "boolean" }), &[], true, true)),
        Tool::new("calc_format", format)
            .description("Format cells: only the properties given change; \"none\" clears a color, `clear` starts from plain.")
            .aliases(&["format_cells", "calc_style", "style_cells", "spreadsheet_format"])
            .idempotent()
            .schema(schema(
                json!({ "range": "string", "ranges": { "type": "array", "items": { "type": "string" } }, "bold": "boolean", "italic": "boolean", "underline": "boolean", "strike": "boolean", "color": "string", "fill": "string", "font": "string", "font_size": "number", "align": "string", "valign": "string", "indent": "integer", "rotation": { "type": "integer", "description": "Degrees, 90 reads upwards" }, "wrap": "boolean", "border": { "type": "string", "enum": ["all", "outer", "inner", "top", "bottom", "left", "right", "none"] }, "border_style": "string", "number_format": num, "decimals": "integer", "thousands": "boolean", "currency_symbol": "string", "clear": "boolean", "col_width": "integer", "row_height": "integer", "hide_rows": "boolean", "hide_columns": "boolean" }),
                &[], true, true,
            )),
        Tool::new("calc_sort", sort)
            .description("Sort the rows of a range by one or more columns; rows move whole, `header` keeps the first in place.")
            .aliases(&["sort_range", "sort_sheet", "spreadsheet_sort"])
            .schema(schema(json!({ "range": "string", "by": { "type": ["string", "array"], "description": "\"C\", or [{column, desc}]" }, "desc": "boolean", "header": "boolean" }), &["range"], true, true)),
        Tool::new("calc_filter", filter)
            .description("Show only the rows of a table whose `column` has one of `values` or meets `condition` (>100, <>x, ap*); `off` removes the filter.")
            .aliases(&["filter_range", "autofilter", "spreadsheet_filter"])
            .schema(schema(json!({ "range": "string", "column": "string", "values": { "type": "array" }, "condition": "string", "clear_column": "boolean", "off": "boolean" }), &[], true, true)),
        Tool::new("calc_chart", chart)
            .description("Add, update, delete or list charts drawn from a range, on the tab or another one (`Data!A1:C8`).")
            .aliases(&["add_chart", "spreadsheet_chart", "calc_charts", "insert_chart"])
            .schema(schema(json!({ "action": { "type": "string", "enum": ["add", "update", "delete", "list"] }, "chart_id": "string", "type": { "type": "string", "enum": ["column", "bar", "line", "area", "pie", "scatter", "radar"] }, "range": "string", "title": "string", "anchor": "string", "width": "integer", "height": "integer", "header": "boolean", "labels": "boolean" }), &[], true, true)),
        Tool::new("calc_freeze", freeze).description("Keep the first `rows` and `cols` in view while scrolling; 0 unfreezes.").aliases(&["freeze_panes", "freeze_rows", "spreadsheet_freeze"]).idempotent().schema(schema(json!({ "rows": "integer", "cols": "integer" }), &[], true, true)),
        Tool::new("calc_import", import).description("Open a spreadsheet file from the user's home in Calc.").aliases(&["import_spreadsheet", "open_spreadsheet_file", "calc_open"]).schema(schema(json!({ "sheet_id": null, "path": "string" }), &["path"], false, false)),
        Tool::new("calc_export", export).description("Save a copy in Documents as xlsx, ods or csv.").aliases(&["export_spreadsheet", "save_spreadsheet_as", "calc_save_as"]).schema(schema(json!({ "format": { "type": "string", "enum": ["xlsx", "ods", "csv"] } }), &[], false, false)),
    ]
}
