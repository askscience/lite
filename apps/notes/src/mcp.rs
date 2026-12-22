//! `lite-notes --mcp`: the Notes tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Ported from LiteAura's notes agent tools
//! (`plugins/notes/src/tools`): same names, parameters and results, on the
//! window's database (`~/.local/share/lite/notes/notes.db`) through the same
//! core. After a change the running window and the desktop widgets are told
//! to read it again.

use std::cell::OnceCell;
use std::rc::Rc;

use lite_compat::db::Db;
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_notes_core::store::{self, ListQuery, NewNote, Patch};
use lite_notes_core::{text, MIGRATIONS};
use lite_ui::pinned;
use serde_json::{json, Value};

use crate::{APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Notes");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// The database, opened (and migrated) on the first call, so `initialize`
/// answers without touching it.
#[derive(Default)]
struct Ctx {
    db: OnceCell<Db>,
}

impl Ctx {
    fn db(&self) -> Result<&Db, ToolError> {
        if let Some(db) = self.db.get() {
            return Ok(db);
        }
        let path = lite_core::paths::data_dir("notes").join("notes.db");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let db = Db::open_file(&path).map_err(|e| ToolError::new(format!("{}: {e}", path.display())))?;
        if let Err(e) = db.migrate(MIGRATIONS) {
            eprintln!("{APP}: migrations: {e}");
        }
        let _ = store::reindex_if_needed(&db);
        Ok(self.db.get_or_init(|| db))
    }
}

/// The window and the widgets read the notes again.
fn changed() {
    lite_core::bus::send(APP, "refresh");
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

/// The user's home, where export and import work (the window's Export does too).
fn home() -> std::path::PathBuf {
    let h = std::env::var("HOME").unwrap_or_default();
    store::home_for(USER, Some(&h))
}

/// `note_id` (the id or the exact title) is explained once, in the instructions.
fn note_id_schema() -> Value {
    json!({ "type": "string" })
}

fn color_schema() -> Value {
    json!({ "type": "string", "enum": store::COLORS.iter().filter(|c| !c.is_empty()).collect::<Vec<_>>() })
}

fn tags_schema() -> Value {
    json!({ "type": "array", "items": { "type": "string" } })
}

/// A schema of `note_id` plus `props`, `note_id` and `required` required.
fn with_note(props: Value, required: &[&str]) -> Value {
    let mut p = props;
    p["note_id"] = note_id_schema();
    let mut req = vec!["note_id"];
    req.extend_from_slice(required);
    json!({ "type": "object", "properties": p, "required": req })
}

fn pinned_tags(ctx: &Ctx, p: &Value) -> Result<Value, ToolError> {
    let tags: Vec<String> = store::tag_counts(ctx.db()?, USER)?.into_iter().map(|(t, _)| t).collect();
    pinned::tool(APP, p, &crate::tag_groups(&tags), false).map_err(ToolError::new)
}

type Handler = fn(&Ctx, &Value) -> Result<Value, ToolError>;

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx::default());
    let t = |name: &str, f: Handler| {
        let ctx = ctx.clone();
        Tool::new(name, move |a| f(&ctx, a))
    };
    vec![
        t("notes_create", create)
            .title("Create a note")
            .description("Create a markdown note. Without a title the first line is the title; #hashtags in the body become tags.")
            .aliases(&["note_create", "create_note", "new_note", "add_note", "take_note"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "body": { "type": "string", "description": "Markdown; `- [ ] item` for checklist items." },
                    "title": { "type": "string" },
                    "tags": tags_schema(),
                    "pinned": { "type": "boolean", "default": false },
                    "color": color_schema()
                }
            })),
        t("notes_list", list)
            .title("List notes")
            .description("List notes, pinned first, then most recently changed. Each with note_id, title, excerpt, tags, checklist progress.")
            .aliases(&["list_notes", "notes", "my_notes"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "view": { "type": "string", "enum": ["notes", "pinned", "archive", "trash", "all"], "default": "notes", "description": "notes: active; all: active and archived." },
                    "tag": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 50 }
                }
            }))
            .read_only(),
        t("notes_search", search)
            .title("Search notes")
            .description("Full-text search in titles, bodies and tags (prefix matching, accents ignored). Each result has `match`, the passage found.")
            .aliases(&["search_notes", "find_note", "find_notes", "note_search"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Words; a #tag filters by that tag." },
                    "view": { "type": "string", "enum": ["notes", "pinned", "archive", "trash", "all"], "default": "all" },
                    "tag": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                }
            }))
            .read_only(),
        t("notes_read", read)
            .title("Read a note")
            .description("One note in full: markdown body, tags, state, dates.")
            .aliases(&["read_note", "note_read", "get_note", "open_note", "notes_get"])
            .schema(with_note(json!({}), &[]))
            .read_only(),
        t("notes_update", update)
            .title("Update a note")
            .description("Change a note's body, title or color; only what is given changes. To edit one line, read the note and send the whole body.")
            .aliases(&["update_note", "note_update", "edit_note", "append_note", "notes_append"])
            .schema(with_note(
                json!({
                    "body": { "type": "string" },
                    "mode": { "type": "string", "enum": ["replace", "append", "prepend"], "default": "replace", "description": "What body does: replace the whole body, or add a line at the end or start." },
                    "title": { "type": "string" },
                    "color": color_schema()
                }),
                &[],
            )),
        t("notes_check", check)
            .title("Tick a checklist item")
            .description("Tick or untick a checklist item of a note; without `done` it toggles.")
            .aliases(&["check_note_item", "notes_tick", "note_check"])
            .schema(with_note(
                json!({
                    "item": { "type": ["string", "integer"], "description": "The item's text, or its 1-based number among the checklist items." },
                    "done": { "type": "boolean" }
                }),
                &["item"],
            )),
        t("notes_tag", tag)
            .title("Tag a note")
            .description("Add or remove tags. Removing a tag written as #tag in the body keeps the word.")
            .aliases(&["tag_note", "note_tag", "notes_tags_set"])
            .schema(with_note(json!({ "add": tags_schema(), "remove": tags_schema() }), &[])),
        t("notes_pinned_tags", pinned_tags).title("Pinned tags").description(pinned::TOOL_ABOUT).schema(pinned::tool_schema()),
        t("notes_pin", pin)
            .title("Pin a note")
            .description("Pin a note to the top of the list, or unpin it.")
            .aliases(&["pin_note", "note_pin", "unpin_note"])
            .schema(with_note(json!({ "pinned": { "type": "boolean", "default": true } }), &[]))
            .idempotent(),
        t("notes_archive", archive)
            .title("Archive a note")
            .description("Move a note to the archive (out of the main list, still searchable) or back.")
            .aliases(&["archive_note", "note_archive", "unarchive_note"])
            .schema(with_note(json!({ "archived": { "type": "boolean", "default": true } }), &[]))
            .idempotent(),
        t("notes_delete", delete)
            .title("Delete a note")
            .description("Move a note to the trash (restorable for 30 days). permanent and confirm both true delete it for good.")
            .aliases(&["delete_note", "note_delete", "remove_note", "trash_note"])
            .schema(with_note(json!({ "permanent": { "type": "boolean", "default": false }, "confirm": { "type": "boolean" } }), &[]))
            .destructive(),
        t("notes_restore", restore)
            .title("Restore a note")
            .description("Take a note out of the trash.")
            .aliases(&["restore_note", "note_restore", "undelete_note"])
            .schema(with_note(json!({}), &[]))
            .idempotent(),
        t("notes_empty_trash", empty_trash)
            .title("Empty the notes trash")
            .description("Delete every note in the trash for good.")
            .aliases(&["empty_notes_trash"])
            .schema(json!({
                "type": "object",
                "properties": { "confirm": { "type": "boolean", "const": true } },
                "required": ["confirm"]
            }))
            .destructive()
            .idempotent(),
        t("notes_tags", tags)
            .title("Note tags")
            .description("The tags in use, with how many notes carry each.")
            .aliases(&["list_note_tags", "note_tags"])
            .read_only(),
        t("notes_export", export)
            .title("Export a note")
            .description("Save a note as a Markdown file (pictures included) in the user's home, never overwriting. Returns its home-relative path.")
            .aliases(&["export_note", "note_export", "save_note_file"])
            .schema(with_note(json!({ "folder": { "type": "string", "default": "Documents", "description": "Home-relative." } }), &[])),
        t("notes_import", import)
            .title("Import a note")
            .description("Make a note from a .md or .txt file in the user's home. A leading # heading becomes the title, else the file name.")
            .aliases(&["import_note", "note_import"])
            .schema(json!({
                "type": "object",
                "properties": { "path": { "type": "string", "description": "Home-relative, e.g. Documents/ideas.md." } },
                "required": ["path"]
            })),
    ]
}

/* ── Helpers (as LiteAura's tools) ──────────────────────────── */

fn target(ctx: &Ctx, a: &Value) -> Result<store::Note, ToolError> {
    let key = a
        .param_str("note_id")
        .ok_or_else(|| ToolError::new("note_id required (the id from notes_list/notes_search, or the exact title)"))?;
    Ok(store::resolve(ctx.db()?, USER, &key)?)
}

/// What the model needs to refer to the note again.
fn brief(n: &store::Note) -> Value {
    json!({
        "note_id": n.id,
        "title": n.display_title(),
        "tags": n.tags,
        "pinned": n.pinned,
        "archived": n.archived,
        "trashed": n.trashed_at.is_some(),
        "color": n.color,
        "updated_at": n.updated_at,
    })
}

fn list_json(hits: &[store::Hit], with_snippet: bool) -> Vec<Value> {
    hits.iter()
        .map(|h| {
            let n = &h.note;
            let mut v = brief(n);
            v["excerpt"] = json!(text::excerpt(&n.title, &n.body, 120));
            let (done, total) = text::checklist_counts(&n.body);
            if total > 0 {
                v["checklist"] = json!(format!("{done}/{total} done"));
            }
            if with_snippet {
                if let Some(s) = &h.snippet {
                    v["match"] = json!(s.replace(['\u{2}', '\u{3}'], ""));
                }
            }
            v
        })
        .collect()
}

/* ── Tools ──────────────────────────────────────────────────── */

fn create(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let title = a.param_str("title").unwrap_or_default();
    let body = a.param_str("body").unwrap_or_default();
    if title.trim().is_empty() && body.trim().is_empty() {
        return Err(ToolError::new("body required"));
    }
    let note = store::create(
        ctx.db()?,
        USER,
        NewNote {
            title,
            body,
            extra_tags: text::tags_from_value(a.get("tags")),
            color: a.param_str("color").unwrap_or_default(),
            pinned: a.param_bool("pinned").unwrap_or(false),
        },
    )?;
    changed();
    Ok(brief(&note))
}

fn list(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let limit = a.param_u32("limit").unwrap_or(50).clamp(1, 200) as i64;
    let view = a.param_str("view");
    let hits = store::list(ctx.db()?, USER, &ListQuery { view: view.clone(), tag: a.param_str("tag"), q: None, limit: Some(limit) })?;
    let notes = list_json(&hits, false);
    Ok(json!({ "view": store::View::parse(view.as_deref()).name(), "count": notes.len(), "notes": notes }))
}

fn search(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let q = a.param_str("query").unwrap_or_default();
    let tag = a.param_str("tag");
    if q.trim().is_empty() && tag.is_none() {
        return Err(ToolError::new("query required"));
    }
    let limit = a.param_u32("limit").unwrap_or(20).clamp(1, 100) as i64;
    let view = a.param_str("view").unwrap_or_else(|| "all".into());
    let hits = store::list(ctx.db()?, USER, &ListQuery { view: Some(view), tag, q: Some(q.clone()), limit: Some(limit) })?;
    let notes = list_json(&hits, true);
    Ok(json!({ "query": q, "count": notes.len(), "notes": notes }))
}

fn read(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let n = target(ctx, a)?;
    let mut v = brief(&n);
    v["body"] = json!(n.body);
    v["created_at"] = json!(n.created_at);
    let (done, total) = text::checklist_counts(&n.body);
    if total > 0 {
        v["checklist"] = json!({ "done": done, "total": total });
    }
    Ok(v)
}

fn update(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let n = target(ctx, a)?;
    if n.trashed_at.is_some() {
        return Err(ToolError::new("the note is in the trash; restore it first with notes_restore"));
    }
    let mode = a.param_str("mode").unwrap_or_else(|| "replace".into());
    let body = match (a.param_str("body"), mode.to_lowercase().as_str()) {
        (None, _) => None,
        (Some(t), "append" | "add" | "end") => {
            let cur = n.body.trim_end();
            Some(if cur.is_empty() { t } else { format!("{cur}\n{t}") })
        }
        (Some(t), "prepend" | "start" | "top") => {
            let cur = n.body.trim_start();
            Some(if cur.is_empty() { t } else { format!("{t}\n{cur}") })
        }
        (Some(t), _) => Some(t),
    };
    let patch = Patch { title: a.param_str("title"), body, color: a.param_str("color"), ..Default::default() };
    let note = store::update(ctx.db()?, USER, &n.id, patch)?;
    changed();
    let mut v = brief(&note);
    v["mode"] = json!(mode);
    Ok(v)
}

fn check(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let n = target(ctx, a)?;
    let item = a
        .param_str("item")
        .or_else(|| a.get("item").and_then(Value::as_u64).map(|n| n.to_string()))
        .ok_or_else(|| ToolError::new("item required"))?;
    let (body, item_text, done) = text::set_checklist(&n.body, &item, a.param_bool("done"))
        .ok_or_else(|| ToolError::new(format!("Not found: no checklist item matching \"{item}\" in this note")))?;
    let note = store::update(ctx.db()?, USER, &n.id, Patch { body: Some(body), ..Default::default() })?;
    changed();
    let mut v = brief(&note);
    v["item"] = json!(item_text);
    v["done"] = json!(done);
    let (d, t) = text::checklist_counts(&note.body);
    v["checklist"] = json!(format!("{d}/{t} done"));
    Ok(v)
}

fn tag(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let n = target(ctx, a)?;
    let mut add = text::tags_from_value(a.get("add"));
    // LiteAura's other spellings, still read.
    add.extend(text::tags_from_value(a.get("tags")));
    add.extend(text::tags_from_value(a.get("tag")));
    let remove = text::tags_from_value(a.get("remove"));
    if add.is_empty() && remove.is_empty() {
        return Err(ToolError::new("add or remove required"));
    }
    let note = store::retag(ctx.db()?, USER, &n.id, &add, &remove)?;
    changed();
    Ok(brief(&note))
}

fn pin(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let n = target(ctx, a)?;
    let pinned = a.param_bool("pinned").or_else(|| a.param_bool("pin")).unwrap_or(true);
    let note = store::update(ctx.db()?, USER, &n.id, Patch { pinned: Some(pinned), ..Default::default() })?;
    changed();
    Ok(brief(&note))
}

fn archive(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let n = target(ctx, a)?;
    let archived = a.param_bool("archived").or_else(|| a.param_bool("archive")).unwrap_or(true);
    let note = store::update(ctx.db()?, USER, &n.id, Patch { archived: Some(archived), ..Default::default() })?;
    changed();
    Ok(brief(&note))
}

fn delete(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let n = target(ctx, a)?;
    let db = ctx.db()?;
    if a.param_bool("permanent").unwrap_or(false) {
        if !a.param_bool("confirm").unwrap_or(false) {
            return Err(ToolError::new("deleting for good needs confirm:true"));
        }
        store::purge(db, USER, &n.id)?;
        changed();
        return Ok(json!({ "note_id": n.id, "title": n.display_title(), "deleted": true }));
    }
    let note = store::trash(db, USER, &n.id)?;
    changed();
    let mut v = brief(&note);
    v["deleted"] = json!(false);
    v["restorable_days"] = json!(store::TRASH_DAYS);
    Ok(v)
}

fn restore(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let n = target(ctx, a)?;
    let note = store::restore(ctx.db()?, USER, &n.id)?;
    changed();
    Ok(brief(&note))
}

fn empty_trash(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    if !a.param_bool("confirm").unwrap_or(false) {
        return Err(ToolError::new("emptying the trash needs confirm:true"));
    }
    let n = store::empty_trash(ctx.db()?, USER)?;
    changed();
    Ok(json!({ "deleted": n }))
}

fn tags(ctx: &Ctx, _: &Value) -> Result<Value, ToolError> {
    let tags: Vec<Value> = store::tag_counts(ctx.db()?, USER)?.into_iter().map(|(tag, count)| json!({ "tag": tag, "notes": count })).collect();
    Ok(json!({ "count": tags.len(), "tags": tags }))
}

fn export(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let n = target(ctx, a)?;
    let md = store::export_markdown(ctx.db()?, USER, &n)?;
    let folder = a.param_str("folder").unwrap_or_else(|| "Documents".into());
    let path = store::save_into_home(&home(), &folder, &store::export_name(&n), md.as_bytes())?;
    Ok(json!({ "note_id": n.id, "title": n.display_title(), "path": path, "bytes": md.len() }))
}

fn import(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let path = a.require_str("path")?;
    let (name, content) = store::read_from_home(&home(), &path)?;
    let note = store::import_text(ctx.db()?, USER, &name, &content)?;
    changed();
    Ok(brief(&note))
}
