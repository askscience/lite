//! `lite-editor --mcp`: the Editor tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Ported from LiteAura's editor agent tools
//! (`plugins/editor/src/tools`): the same names, aliases, parameters, results
//! and error messages, on the user's home (`$HOME`), through the core the
//! window uses. The window's database (`~/.local/share/lite/editor/editor.db`:
//! open tabs, drafts, recent files, the open queue) is opened on the first call
//! that needs it.
//!
//! Talking to the window: `editor_open` queues the file and sends `pending`
//! (starting the window when it is not running and a display is there);
//! `editor_write` and `editor_patch` send `changed <start>-<end>,… <path>`, so
//! an open tab reloads and flashes the changed lines (or shows the "changed on
//! disk" banner when it has unsaved edits), and `refresh` to the widgets.

use std::cell::OnceCell;
use std::path::PathBuf;
use std::rc::Rc;

use lite_compat::errors::AppError;
use lite_compat::Db;
use lite_editor_core::fsx::{self, Encoding, Eol};
use lite_editor_core::{edits, store, MIGRATIONS};
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use serde_json::{json, Value};

use crate::{APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// Most lines `editor_read` returns in one call.
const MAX_READ_LINES: usize = 2000;
/// Most characters `editor_read` returns in one call.
const MAX_READ_CHARS: usize = 200_000;

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Editor");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// The window's database, opened (and migrated) on first use.
#[derive(Default)]
struct Ctx {
    db: OnceCell<Db>,
}

impl Ctx {
    fn db(&self) -> Result<&Db, ToolError> {
        if let Some(db) = self.db.get() {
            return Ok(db);
        }
        let path = lite_core::paths::data_dir("editor").join("editor.db");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let db = Db::open_file(&path).map_err(|e| ToolError::new(format!("{}: {e}", path.display())))?;
        if let Err(e) = db.migrate(MIGRATIONS) {
            eprintln!("{APP}: migrations: {e}");
        }
        Ok(self.db.get_or_init(|| db))
    }
}

fn bad(msg: &str) -> ToolError {
    AppError::BadRequest(msg.into()).into()
}

fn home() -> Result<PathBuf, ToolError> {
    let os_home = std::env::var("HOME").unwrap_or_default();
    Ok(fsx::ensure_home(USER, Some(&os_home))?)
}

fn path_param(a: &Value) -> Result<String, ToolError> {
    a.param_str_any(&["path", "file"])
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| bad("path required (home-relative, e.g. \"Documents/notes.txt\")"))
}

/// A count given as a number or a numeric string.
fn usize_param(a: &Value, keys: &[&str]) -> Option<usize> {
    keys.iter().find_map(|k| {
        let v = a.get(*k)?;
        v.as_u64().map(|n| n as usize).or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))
    })
}

fn ranges_json(ranges: &[edits::Range]) -> Value {
    Value::Array(ranges.iter().map(|r| json!({ "start_line": r.start, "end_line": r.end })).collect())
}

fn line_count(content: &str) -> usize {
    edits::slice_lines(content, 1, 1).1
}

/// A short preview of the changed lines, numbered, for the model's reply.
fn preview(content: &str, ranges: &[edits::Range]) -> String {
    let mut out = String::new();
    for r in ranges.iter().take(5) {
        let s = r.start.saturating_sub(1).max(1);
        let e = (r.end + 1).min(r.start + 30);
        let (lines, _) = edits::slice_lines(content, s, e);
        if !out.is_empty() {
            out.push_str("...\n");
        }
        for (i, l) in lines.iter().enumerate() {
            let shown: String = l.chars().take(200).collect();
            out.push_str(&format!("{:>5} | {shown}\n", s + i));
        }
    }
    out
}

/// A file was written: an open tab reloads and flashes `ranges`, the widgets
/// read their list again.
fn changed(rel: &str, ranges: &[edits::Range]) {
    let spans: Vec<String> = ranges.iter().map(|r| format!("{}-{}", r.start, r.end)).collect();
    let spans = if spans.is_empty() { "-".to_string() } else { spans.join(",") };
    lite_core::bus::send(APP, &format!("changed {spans} {rel}"));
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/* ── editor_open ───────────────────────────────────────────── */

fn open(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let raw = path_param(a)?;
    let home = home()?;
    let path = fsx::resolve(&home, &raw)?;
    let mut created = false;
    if std::fs::metadata(&path).is_err() {
        if a.param_bool("create").unwrap_or(false) {
            fsx::write_text(&path, "", Eol::Lf, Encoding::Utf8, true)?;
            created = true;
        } else {
            return Err(AppError::NotFound(format!("no file at {raw}; pass create: true to make it")).into());
        }
    }
    // The editor must be able to open it (text, not too large).
    let file = fsx::read_text(&path)?;
    let rel = fsx::rel_display(&home, &path);
    let line = usize_param(a, &["line", "start_line"]).map(|n| n as i64);
    let db = ctx.db()?;
    store::queue_open(db, USER, &rel, line)?;
    store::touch_recent(db, USER, &rel)?;
    // The window drains the queue; it is started when not running.
    if !lite_core::bus::send(APP, "pending") && std::env::var_os("WAYLAND_DISPLAY").is_some() {
        lite_core::bus::send_or_start(APP, "pending");
    }
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
    Ok(json!({
        "path": rel,
        "line": line,
        "created": created,
        "lines": line_count(&file.decoded.content),
        "size": file.size,
    }))
}

/* ── editor_read ───────────────────────────────────────────── */

fn read(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let raw = path_param(a)?;
    let home = home()?;
    let path = fsx::resolve(&home, &raw)?;
    let rel = fsx::rel_display(&home, &path);
    let db = ctx.db()?;
    let unsaved = store::is_dirty(db, USER, &rel)?;
    let from_buffer = a.param_bool("unsaved").unwrap_or(false);
    let content = match (from_buffer, store::draft_for(db, USER, None, Some(&rel))?) {
        (true, Some((draft, _))) => draft,
        _ => fsx::read_text(&path)?.decoded.content,
    };
    let start = usize_param(a, &["start_line", "from_line", "line"]).unwrap_or(1).max(1);
    let want_end = usize_param(a, &["end_line", "to_line"]).unwrap_or(start + MAX_READ_LINES - 1);
    let end = want_end.min(start + MAX_READ_LINES - 1);
    let (lines, total) = edits::slice_lines(&content, start, end);
    let first = start.min(total);
    let mut text = String::new();
    let mut last = first;
    for (i, l) in lines.iter().enumerate() {
        let row = format!("{:>5} | {l}\n", first + i);
        if text.len() + row.len() > MAX_READ_CHARS && i > 0 {
            break;
        }
        text.push_str(&row);
        last = first + i;
    }
    Ok(json!({
        "path": rel,
        "start_line": first,
        "end_line": last,
        "total_lines": total,
        "truncated": last < total,
        "unsaved_changes": unsaved,
        "from_unsaved_buffer": from_buffer && unsaved,
        "content": text,
    }))
}

/* ── the write path ────────────────────────────────────────── */

struct Target {
    path: PathBuf,
    rel: String,
    existing: Option<fsx::TextFile>,
}

fn target(a: &Value) -> Result<Target, ToolError> {
    let raw = path_param(a)?;
    let home = home()?;
    let path = fsx::resolve(&home, &raw)?;
    let rel = fsx::rel_display(&home, &path);
    let existing = match std::fs::metadata(&path) {
        Ok(_) => Some(fsx::read_text(&path)?),
        Err(_) => None,
    };
    Ok(Target { path, rel, existing })
}

/* ── editor_write ──────────────────────────────────────────── */

fn write(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let content = a
        .get("content")
        .or_else(|| a.get("text"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| bad("content required (the full new text of the file)"))?
        .to_string();
    let t = target(a)?;
    let (eol, encoding) = t.existing.as_ref().map(|f| (f.decoded.eol, f.decoded.encoding)).unwrap_or((fsx::default_eol(), Encoding::Utf8));
    let new_norm = content.replace("\r\n", "\n");
    let spans = match &t.existing {
        Some(f) => edits::changed_span(&f.decoded.content, &new_norm),
        None => vec![edits::Range { start: 1, end: line_count(&new_norm) }],
    };
    let db = ctx.db()?;
    let window_dirty = store::is_dirty(db, USER, &t.rel)?;
    let written = fsx::write_text(&t.path, &new_norm, eol, encoding, true)?;
    store::touch_recent(db, USER, &t.rel)?;
    changed(&t.rel, &spans);
    Ok(json!({
        "path": t.rel,
        "created": written.created,
        "lines": line_count(&new_norm),
        "bytes": written.size,
        "mtime": written.mtime,
        "changed": ranges_json(&spans),
        "window_had_unsaved_changes": window_dirty,
    }))
}

/* ── editor_patch ──────────────────────────────────────────── */

fn patch(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let list = a.get("edits").or_else(|| a.get("edit")).ok_or_else(|| bad("edits required"))?;
    let list = edits::parse_edits(list).map_err(|e| bad(&e))?;
    let t = target(a)?;
    let file = t.existing.ok_or_else(|| ToolError::from(AppError::NotFound(format!("no file at {}; use editor_write to create it", t.rel))))?;
    let applied = edits::apply(&file.decoded.content, &list).map_err(|e| bad(&e))?;
    let dry_run = a.param_bool("dry_run").unwrap_or(false);
    let db = ctx.db()?;
    let window_dirty = store::is_dirty(db, USER, &t.rel)?;
    let mut data = json!({
        "path": t.rel,
        "replacements": applied.replacements,
        "changed": ranges_json(&applied.changed),
        "lines": line_count(&applied.content),
        "preview": preview(&applied.content, &applied.changed),
        "dry_run": dry_run,
        "window_had_unsaved_changes": window_dirty,
    });
    if !dry_run {
        let written = fsx::write_text(&t.path, &applied.content, file.decoded.eol, file.decoded.encoding, false)?;
        store::touch_recent(db, USER, &t.rel)?;
        changed(&t.rel, &applied.changed);
        data["mtime"] = json!(written.mtime);
    }
    Ok(data)
}

/* ── editor_find ───────────────────────────────────────────── */

fn find(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let query = a.param_str_any(&["query", "find"]).filter(|s| !s.is_empty()).ok_or_else(|| bad("query required"))?;
    let regex = a.param_bool("regex").unwrap_or(false);
    let case_sensitive = a.param_bool("case_sensitive").unwrap_or(false);
    let max = usize_param(a, &["max", "limit"]).unwrap_or(100).clamp(1, 500);
    let re = edits::build_regex(&query, regex, case_sensitive).map_err(|e| bad(&e))?;
    let raw = path_param(a)?;
    let home = home()?;
    let path = fsx::resolve(&home, &raw)?;
    let rel = fsx::rel_display(&home, &path);
    let file = fsx::read_text(&path)?;
    let (hits, total) = edits::find(&file.decoded.content, &re, max);
    let matches: Vec<Value> = hits.iter().map(|h| json!({ "line": h.line, "column": h.column, "text": h.text, "line_text": h.line_text })).collect();
    Ok(json!({ "path": rel, "query": query, "total": total, "matches": matches }))
}

/* ── editor_list_open ──────────────────────────────────────── */

fn list_open(ctx: &Ctx, _: &Value) -> Result<Value, ToolError> {
    let db = ctx.db()?;
    let open: Vec<Value> = store::load_session(db, USER, false)?
        .iter()
        .map(|t| json!({ "path": t["path"], "title": t["title"], "language": t["language"], "dirty": t["dirty"], "active": t["active"] }))
        .collect();
    let recent: Vec<Value> = store::recent(db, USER, 15)?.into_iter().map(|r| json!({ "path": r["path"] })).collect();
    Ok(json!({ "open": open, "recent": recent }))
}

fn object(props: Value, required: &[&str]) -> Value {
    let mut schema = json!({ "type": "object", "properties": props });
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema
}

type Handler = fn(&Ctx, &Value) -> Result<Value, ToolError>;

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx::default());
    let t = |name: &str, f: Handler| {
        let ctx = ctx.clone();
        Tool::new(name, move |a| f(&ctx, a))
    };
    let path = json!({ "type": "string", "description": "Home-relative, e.g. \"Documents/notes.md\"." });
    vec![
        t("editor_find", find)
            .title("Find in a file")
            .description("Find text in a file, like the window's Find: matches (line, column, text, line_text) and the total.")
            .aliases(&["find_in_file", "search_in_file"])
            .schema(object(
                json!({
                    "path": path,
                    "query": { "type": "string" },
                    "regex": { "type": "boolean", "default": false },
                    "case_sensitive": { "type": "boolean", "default": false },
                    "max": { "type": "integer", "default": 100, "minimum": 1, "maximum": 500 }
                }),
                &["path", "query"],
            ))
            .read_only(),
        t("editor_list_open", list_open)
            .title("Open files")
            .description("The files open in the Editor window (path, null for an unsaved new buffer; title, language, dirty = unsaved changes, active) and the recent files.")
            .aliases(&["editor_tabs", "editor_recent"])
            .schema(object(json!({}), &[]))
            .read_only(),
        t("editor_open", open)
            .title("Open in the Editor")
            .description("Open a text or code file in the Editor window (a new tab, or the existing one); line selects that line, create: true makes an empty file first.")
            .aliases(&["open_in_editor", "edit_file_open"])
            .schema(object(
                json!({
                    "path": path,
                    "line": { "type": "integer", "minimum": 1 },
                    "create": { "type": "boolean", "default": false }
                }),
                &["path"],
            ))
            .idempotent(),
        t("editor_patch", patch)
            .title("Change part of a file")
            .description(
                "Change part of an existing file. Edits apply in order, each one of: {old, new, all?} (an exact snippet from editor_read without the number prefix, once unless all), \
                 {find, replace, regex?, case_sensitive?, all?} (regex replacements may use $1), {start_line, end_line?, text} (whole lines; text \"\" deletes) or \
                 {insert_at, text} (lines before that line; one past the last appends). Returns the changed line ranges and a numbered preview; dry_run only previews.",
            )
            .aliases(&["edit_text_file", "editor_edit", "editor_replace"])
            .schema(object(
                json!({
                    "path": path,
                    "edits": { "type": ["array", "object"], "items": { "type": "object" } },
                    "dry_run": { "type": "boolean", "default": false }
                }),
                &["path", "edits"],
            ))
            .destructive(),
        t("editor_read", read)
            .title("Read a file")
            .description(
                "Read a text or code file or a range of its lines, each prefixed by its number and \" | \" (not part of the file); at most 2000 lines per call. \
                 unsaved: true reads the window's unsaved buffer (unsaved_changes says one exists).",
            )
            .aliases(&["read_text_file", "editor_view"])
            .schema(object(
                json!({
                    "path": path,
                    "start_line": { "type": "integer", "minimum": 1 },
                    "end_line": { "type": "integer", "minimum": 1 },
                    "unsaved": { "type": "boolean", "default": false }
                }),
                &["path"],
            ))
            .read_only(),
        t("editor_write", write)
            .title("Write a file")
            .description("Create a text or code file or replace its whole content; missing folders are made, an existing file keeps its line endings and encoding. For part of a file use editor_patch.")
            .aliases(&["write_text_file", "create_text_file"])
            .schema(object(json!({ "path": path, "content": { "type": "string" } }), &["path", "content"]))
            .destructive(),
    ]
}
