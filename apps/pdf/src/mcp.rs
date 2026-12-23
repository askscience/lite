//! `lite-pdf --mcp`: the PDF tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md).
//!
//! LiteAura's agent tools (`plugins/pdf/src/tools`) with the same names,
//! aliases, parameters and results. A `pdf_id` here is the file's path (a
//! title from `pdf_list` works too); without one a tool works on the PDF
//! opened last. Every change goes through the window's own edits
//! ([`crate::edit::Op`]), signed "Assistant", and is written over the file
//! with the old version kept for `pdf_undo` ([`store::write_labelled`]); then
//! the window reloads a clean copy and the widgets refresh.
//!
//! Not ported: `pdf_to_word` (LiteAura's old built-in PDF editor kept the text
//! of the PDFs it wrote; files here have no such source).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_pdf_core::ops;
use serde_json::{json, Value};

use crate::edit::Op;
use crate::{store, APP};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");
/// LiteAura signs the assistant's comments so.
const AUTHOR: &str = "Assistant";

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("PDF");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// After a change to `path`: the window reloads it, the widgets refresh.
fn refresh(path: &Path) {
    lite_core::bus::send(APP, &format!("changed {}", path.display()));
    crate::notify_widgets();
}

fn bad(msg: &str) -> ToolError {
    ToolError::new(msg)
}

/// The file a `pdf_id` names: a path (absolute or `~/…`), a recent PDF's
/// title or file name; none: the PDF opened last.
fn resolve(a: &Value) -> Result<PathBuf, ToolError> {
    let Some(id) = a.param_str_any(&["pdf_id", "path", "id"]).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return store::recent().into_iter().next().map(|r| r.path).ok_or_else(|| bad("No PDFs yet: give pdf_id, the path of a .pdf file"));
    };
    found(&id).ok_or_else(|| bad(&format!("PDF not found: {id}. Use pdf_list for the known PDFs, or give a file path")))
}

fn found(id: &str) -> Option<PathBuf> {
    let p = if let Some(rest) = id.strip_prefix("~/") { store::home().join(rest) } else { PathBuf::from(id) };
    if p.is_absolute() {
        return p.is_file().then_some(p);
    }
    let lower = id.to_lowercase();
    let recent = store::recent();
    if let Some(r) = recent.iter().find(|r| r.title.to_lowercase() == lower || r.path.file_name().is_some_and(|n| n.to_string_lossy().to_lowercase() == lower)) {
        return Some(r.path.clone());
    }
    let p = store::home().join(id);
    p.is_file().then_some(p)
}

fn load(path: &Path) -> Result<Vec<u8>, ToolError> {
    let bytes = std::fs::read(path).map_err(|e| bad(&format!("{}: {e}", path.display())))?;
    ops::validate(&bytes)?;
    Ok(bytes)
}

/// Writes the new version (the old one becomes an undo step): the page count.
fn commit(path: &Path, bytes: &[u8], label: &str) -> Result<usize, ToolError> {
    let count = ops::page_count(bytes)?;
    store::write_labelled(path, bytes, label).map_err(|e| bad(&format!("could not write {}: {e}", path.display())))?;
    store::touch(path, count);
    refresh(path);
    Ok(count)
}

/// Runs `op` on the file and saves: `(path, title, page count)`.
fn apply(a: &Value, op: Op) -> Result<(PathBuf, String, usize), ToolError> {
    let path = resolve(a)?;
    let bytes = load(&path)?;
    let done = op.apply(&bytes, AUTHOR)?;
    let count = commit(&path, &done.bytes, op.label())?;
    Ok((path.clone(), store::title_of(&path), count))
}

fn id_of(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn pages_param(a: &Value, key: &str) -> Option<Vec<usize>> {
    a.get(key).and_then(Value::as_array).map(|v| v.iter().filter_map(Value::as_u64).map(|n| n as usize).collect())
}

fn floats(a: &Value, key: &str, n: usize) -> Option<Vec<f32>> {
    let v: Vec<f32> = a.get(key)?.as_array()?.iter().filter_map(Value::as_f64).map(|f| f as f32).collect();
    (v.len() == n).then_some(v)
}

fn page_param(a: &Value) -> usize {
    a.param_u32("page").unwrap_or(0) as usize
}

const PDF_ID: &str = "The PDF: its file path (or a title from pdf_list). Default: the PDF opened last.";

fn schema(props: Value, required: &[&str]) -> Value {
    let mut p = props;
    p["pdf_id"] = json!({ "type": "string", "description": PDF_ID });
    json!({ "type": "object", "properties": p, "required": required })
}

fn edited(p: &Path, title: String, count: usize) -> Value {
    json!({ "pdf_id": id_of(p), "title": title, "page_count": count })
}

pub fn tools() -> Vec<Tool> {
    let pages = json!({ "type": "array", "items": { "type": "integer", "minimum": 0 } });
    vec![
        Tool::new("pdf_list", pdf_list)
            .title("List PDFs")
            .description("List the user's PDFs (opened lately): pdf_id (the path), title, page_count, updated_at.")
            .aliases(&["list_pdfs", "pdfs"])
            .schema(json!({ "type": "object", "properties": {} }))
            .read_only(),
        Tool::new("pdf_read", pdf_read)
            .title("Read a PDF")
            .description("Read a PDF's text. Read ranges with pages (\"0-19\"), not page after page: one call returns as many pages as fit, under \"--- Page N ---\" heads (N from 1), and says where to continue (next_page). Without pages it starts from the first page. Returns content and page_count.")
            .aliases(&["read_pdf", "open_pdf"])
            .schema(schema(json!({
                "pages": { "type": "string", "description": "0-based range: \"0-19\", \"20-\", \"0-3,8\"" },
                "page": { "type": "integer", "minimum": 0, "description": "One 0-based page only" }
            }), &[]))
            .read_only(),
        Tool::new("pdf_rotate", |a| {
            let degrees = a.param_i64("degrees").ok_or_else(|| bad("degrees required (a multiple of 90)"))? as i32;
            let all = a.param_bool("all").unwrap_or(false);
            let pages = if all { None } else { pages_param(a, "pages").filter(|p| !p.is_empty()) };
            let (p, title, count) = apply(a, Op::Rotate { pages, degrees })?;
            Ok(edited(&p, title, count))
        })
        .title("Rotate pages")
        .description("Rotate pages by a multiple of 90 degrees (positive clockwise). Omit pages (or set all) for every page.")
        .aliases(&["rotate_pdf", "rotate_pages"])
        .schema(schema(json!({ "degrees": { "type": "integer" }, "pages": pages, "all": { "type": "boolean" } }), &["degrees"])),
        Tool::new("pdf_delete_pages", |a| {
            let pages = pages_param(a, "pages").filter(|p| !p.is_empty()).ok_or_else(|| bad("pages required: 0-based page indexes"))?;
            let (p, title, count) = apply(a, Op::DeletePages(pages))?;
            Ok(edited(&p, title, count))
        })
        .title("Delete pages")
        .description("Remove pages (0-based indexes). pdf_undo brings them back.")
        .aliases(&["delete_pages", "remove_pages"])
        .schema(schema(json!({ "pages": pages }), &["pages"]))
        .destructive(),
        Tool::new("pdf_reorder", |a| {
            let order = pages_param(a, "order").filter(|p| !p.is_empty()).ok_or_else(|| bad("order required: 0-based page indexes"))?;
            let (p, title, count) = apply(a, Op::Reorder(order))?;
            Ok(edited(&p, title, count))
        })
        .title("Reorder pages")
        .description("Reorder or keep pages: the document becomes exactly these 0-based pages, in this order.")
        .aliases(&["reorder_pages", "move_pages"])
        .schema(schema(json!({ "order": pages }), &["order"])),
        Tool::new("pdf_merge", |a| {
            let other_id = a.param_str_any(&["other_id", "other"]).ok_or_else(|| bad("other_id required: the PDF to append"))?;
            let other = found(&other_id).ok_or_else(|| bad(&format!("PDF not found: {other_id}")))?;
            let other = Arc::new(load(&other)?);
            let (p, title, count) = apply(a, Op::Merge(other))?;
            Ok(edited(&p, title, count))
        })
        .title("Append a PDF")
        .description("Append another PDF's pages (other_id) to the end of this one.")
        .aliases(&["merge_pdfs", "combine_pdfs", "append_pdf"])
        .schema(schema(json!({ "other_id": { "type": "string", "description": "The PDF to append: a path or a title" } }), &["other_id"])),
        Tool::new("pdf_delete", |a| {
            if a.param_str("pdf_id").is_none() {
                return Err(bad("pdf_id required"));
            }
            let path = resolve(a)?;
            let gone = store::trash(&path).map_err(|e| bad(&format!("could not move {} to the Trash: {e}", path.display())))?;
            store::forget(&path);
            crate::notify_widgets();
            lite_core::bus::send(APP, "refresh");
            Ok(json!({ "pdf_id": id_of(&path), "trashed": id_of(&gone) }))
        })
        .title("Delete a PDF")
        .description("Move a PDF to the Trash and drop it from the recent list.")
        .aliases(&["delete_pdf", "remove_pdf"])
        .schema(schema(json!({}), &["pdf_id"]))
        .destructive(),
        Tool::new("pdf_replace_text", |a| {
            let old = a.param_str("old").filter(|s| !s.is_empty()).ok_or_else(|| bad("old required"))?;
            let new = a.param_str("new").unwrap_or_default();
            let page = a.param_u32("page").map(|p| p as usize);
            let path = resolve(a)?;
            let bytes = load(&path)?;
            let done = Op::Replace { page, old: old.clone(), new }.apply(&bytes, AUTHOR)?;
            if done.replaced == 0 {
                let on = page.map(|p| format!(" on page {p}")).unwrap_or_default();
                return Err(bad(&format!("\"{old}\" was not found{on}: check the exact wording with pdf_read")));
            }
            let count = commit(&path, &done.bytes, "replace text")?;
            Ok(json!({ "pdf_id": id_of(&path), "title": store::title_of(&path), "page": page, "replaced": done.replaced, "page_count": count }))
        })
        .title("Find and replace text")
        .description("Replace every occurrence of old with new, on page or on every page. Fails (nothing saved) when old is not found; new characters must exist in the PDF's font.")
        .aliases(&["edit_pdf_text", "find_and_replace"])
        .schema(schema(json!({ "old": { "type": "string" }, "new": { "type": "string" }, "page": { "type": "integer", "minimum": 0 } }), &["old", "new"])),
        Tool::new("pdf_annotate", |a| {
            let kind = a.param_str("kind").ok_or_else(|| bad("kind required"))?;
            let rect = floats(a, "rect", 4).ok_or_else(|| bad("rect required: [x, y, width, height] in PDF points"))?;
            let color = floats(a, "color", 3).map(|c| [c[0], c[1], c[2]]);
            let page = page_param(a);
            let text = a.param_str("text").unwrap_or_default();
            let op = Op::Annotate { page, kind: kind.clone(), rects: vec![[rect[0], rect[1], rect[2], rect[3]]], text, color, font_size: 12.0 };
            let (p, title, count) = apply(a, op)?;
            Ok(json!({ "pdf_id": id_of(&p), "title": title, "page": page, "kind": kind, "page_count": count }))
        })
        .title("Annotate a page")
        .description("Add an annotation. rect is [x, y, width, height] in PDF points from the bottom-left (Letter is 612x792); text is the URL (link) or the note text; color is 0..1 RGB.")
        .aliases(&["add_annotation", "highlight_pdf", "add_pdf_note", "annotate_pdf"])
        .schema(schema(
            json!({
                "page": { "type": "integer", "minimum": 0 },
                "kind": { "type": "string", "enum": ["highlight", "underline", "strikeout", "squiggly", "box", "oval", "note", "free_text", "link"] },
                "rect": { "type": "array", "items": { "type": "number" }, "minItems": 4, "maxItems": 4 },
                "text": { "type": "string" },
                "color": { "type": "array", "items": { "type": "number", "minimum": 0, "maximum": 1 }, "minItems": 3, "maxItems": 3 }
            }),
            &["kind", "rect"],
        )),
        Tool::new("pdf_add_note", |a| {
            let text = a.param_str("text").filter(|s| !s.trim().is_empty()).ok_or_else(|| bad("text required"))?;
            let page = page_param(a);
            let path = resolve(a)?;
            let bytes = load(&path)?;
            let (_, h) = ops::page_size_pt(&bytes, page)?;
            let x = a.param_f64("x").unwrap_or(40.0) as f32;
            let y = a.param_f64("y").map(|v| v as f32).unwrap_or((h - 60.0).max(0.0));
            let op = Op::Annotate { page, kind: "note".into(), rects: vec![[x, y, 20.0, 20.0]], text, color: None, font_size: 12.0 };
            let done = op.apply(&bytes, AUTHOR)?;
            let count = commit(&path, &done.bytes, op.label())?;
            Ok(json!({ "pdf_id": id_of(&path), "title": store::title_of(&path), "page": page, "page_count": count }))
        })
        .title("Add a note")
        .description("Add a sticky note to a page; x and y are PDF points from the bottom-left (default: near the top-left).")
        .aliases(&["add_note", "note_pdf", "add_sticky_note", "comment_pdf"])
        .schema(schema(json!({ "page": { "type": "integer", "minimum": 0 }, "text": { "type": "string" }, "x": { "type": "number" }, "y": { "type": "number" } }), &["text"])),
        Tool::new("pdf_watermark", |a| {
            let text = a.param_str("text").filter(|s| !s.trim().is_empty()).ok_or_else(|| bad("text required"))?;
            let all = a.param_bool("all").unwrap_or(false);
            let pages = if all { None } else { pages_param(a, "pages").filter(|p| !p.is_empty()) };
            let (p, title, count) = apply(a, Op::Watermark { pages, text })?;
            Ok(edited(&p, title, count))
        })
        .title("Add a watermark")
        .description("Add a diagonal text watermark to pages (0-based), or every page when pages is omitted. Replaces an earlier watermark.")
        .aliases(&["watermark_pdf", "add_watermark"])
        .schema(schema(json!({ "text": { "type": "string" }, "pages": pages, "all": { "type": "boolean" } }), &["text"])),
        Tool::new("pdf_undo", |a| {
            let redo = a.param_bool("redo").unwrap_or(false);
            let path = resolve(a)?;
            let label = store::step(&path, redo).map_err(|e| bad(&e))?;
            let count = std::fs::read(&path).ok().and_then(|b| ops::page_count(&b).ok()).unwrap_or(0);
            store::touch(&path, count);
            refresh(&path);
            Ok(json!({ "pdf_id": id_of(&path), "page_count": count, "label": label, "redo": redo }))
        })
        .title("Undo a PDF edit")
        .description("Undo the last change saved to a PDF (yours or the user's); redo: true re-applies an undone one.")
        .aliases(&["undo_pdf", "pdf_revert"])
        .schema(schema(json!({ "redo": { "type": "boolean" } }), &[])),
    ]
}

fn pdf_list(_: &Value) -> Result<Value, ToolError> {
    let docs: Vec<Value> = store::recent().iter().map(|r| json!({ "pdf_id": id_of(&r.path), "title": r.title, "page_count": r.pages, "updated_at": r.at })).collect();
    Ok(json!({ "count": docs.len(), "documents": docs }))
}

/// Characters of text one `pdf_read` returns: about 6,000 tokens, so a small
/// model's window holds it, and a few calls read a report.
const READ_CHARS: usize = 24_000;

/// The pages "0-19", "20-", "4" or "0-3,8" name (0-based, in order), in a PDF of
/// `total` pages.
fn page_range(s: &str, total: usize) -> Result<Vec<usize>, ToolError> {
    let wrong = || bad(&format!("pages: write a 0-based range like \"0-19\" or \"20-\", not \"{s}\""));
    let mut out = Vec::new();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (from, to) = match part.split_once('-') {
            Some((a, b)) => (a.trim(), b.trim()),
            None => (part, part),
        };
        let from: usize = if from.is_empty() { 0 } else { from.parse().map_err(|_| wrong())? };
        let to: usize = if to.is_empty() { total.saturating_sub(1) } else { to.parse().map_err(|_| wrong())? };
        if from >= total {
            return Err(bad(&format!("page {from} out of range: this PDF has pages 0 to {}", total.saturating_sub(1))));
        }
        if to < from {
            return Err(wrong());
        }
        out.extend(from..=to.min(total - 1));
    }
    if out.is_empty() {
        return Err(wrong());
    }
    out.sort_unstable();
    out.dedup();
    Ok(out)
}

fn pdf_read(a: &Value) -> Result<Value, ToolError> {
    let path = resolve(a)?;
    let bytes = load(&path)?;
    let total = ops::page_count(&bytes)?;
    let mut out = json!({ "pdf_id": id_of(&path), "title": store::title_of(&path), "content": "", "page_count": total });
    let range = a.param_str("pages").map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    if let (Some(p), None) = (a.param_u32("page"), &range) {
        out["content"] = json!(ops::extract_text(&bytes, p as usize)?);
        return Ok(out);
    }
    let wanted = match range {
        Some(r) => page_range(&r, total)?,
        None => (0..total).collect(),
    };
    let read = lite_pdf_core::craft::text_within(&bytes, Some(&wanted), READ_CHARS)?;
    let mut joined = String::new();
    for (p, t) in read.iter().filter(|(_, t)| !t.trim().is_empty()) {
        if !joined.is_empty() {
            joined.push_str("\n\n");
        }
        joined.push_str(&format!("--- Page {} ---\n", p + 1));
        joined.push_str(t);
    }
    if let Some(&next) = wanted.get(read.len()) {
        let last = wanted[wanted.len() - 1];
        out["next_page"] = json!(next);
        out["truncated"] = json!(format!("Truncated: continue from page {next} with pages \"{next}-{last}\", if you need more."));
    }
    out["content"] = json!(joined);
    Ok(out)
}
