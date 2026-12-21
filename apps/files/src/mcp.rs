//! `lite-files --mcp`: the Files tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Ported from LiteAura's file agent tools
//! (`plugins/files/src/tools`): the same names, aliases, parameters, results
//! and error messages, on the user's real home (`$HOME`) and the mounted
//! drives (`@volumes/<id>/…`), through the core the window uses. The sidebar
//! bookmarks live in the window's database
//! (`~/.local/share/lite/files/files.db`), opened on the first call that needs
//! it. After a change the running window and the widgets read again.

use std::cell::OnceCell;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use lite_compat::db::Db;
use lite_compat::errors::AppError;
use lite_files_core::actions::{self, block_on};
use lite_files_core::{bookmarks, fs_util, preview, volumes, MIGRATIONS};
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use serde_json::{json, Value};

use crate::{APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// Reads are cut at this size, as in LiteAura.
const MAX_AGENT_READ: u64 = 256 * 1024;

/// `file_archive_contents` returns at most this many entries.
const MAX_ARCHIVE_ENTRIES: usize = 200;

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Files");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// The bookmarks database, opened (and migrated) on first use, so
/// `initialize` and the file tools never touch it.
#[derive(Default)]
struct Ctx {
    db: OnceCell<Db>,
}

impl Ctx {
    fn db(&self) -> Result<&Db, ToolError> {
        if let Some(db) = self.db.get() {
            return Ok(db);
        }
        let path = db_path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let db = Db::open_file(&path).map_err(|e| ToolError::new(format!("{}: {e}", path.display())))?;
        if let Err(e) = db.migrate(MIGRATIONS) {
            eprintln!("{APP}: migrations: {e}");
        }
        bookmarks::ensure_schema(&db);
        Ok(self.db.get_or_init(|| db))
    }
}

fn db_path() -> PathBuf {
    lite_core::paths::data_dir("files").join("files.db")
}

/// Files changed: the window and the widgets read again.
fn changed() {
    lite_core::bus::send(APP, "refresh");
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

fn bad(msg: &str) -> ToolError {
    AppError::BadRequest(msg.into()).into()
}

fn not_found(msg: &str) -> ToolError {
    AppError::NotFound(msg.into()).into()
}

/// The user's home, with its classic folders made when missing.
fn home() -> Result<PathBuf, ToolError> {
    let os_home = std::env::var("HOME").unwrap_or_default();
    Ok(block_on(fs_util::ensure_home_for(USER, Some(&os_home)))?)
}

/// The home and the path of argument `key` inside it (missing = the home).
fn resolved(a: &Value, key: &str) -> Result<(PathBuf, PathBuf), ToolError> {
    let home = home()?;
    let rel = a.param_str(key).unwrap_or_default();
    let path = block_on(fs_util::resolve(&home, &rel))?;
    Ok((home, path))
}

fn exists(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

fn object(props: Value, required: &[&str]) -> Value {
    let mut schema = json!({ "type": "object", "properties": props });
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema
}

fn path_only() -> Value {
    object(json!({ "path": { "type": "string" } }), &["path"])
}

fn from_to_schema() -> Value {
    object(json!({ "from": { "type": "string" }, "to": { "type": "string" } }), &["from", "to"])
}

type Handler = fn(&Ctx, &Value) -> Result<Value, ToolError>;

pub fn tools() -> Vec<Tool> {
    let ctx = Rc::new(Ctx::default());
    let t = |name: &str, f: Handler| {
        let ctx = ctx.clone();
        Tool::new(name, move |a| f(&ctx, a))
    };
    vec![
        t("file_list", list)
            .title("List a folder")
            .description("List a folder, folders first; each entry has name, path, kind (dir, file, symlink), size, modified (Unix seconds) and type flags.")
            .aliases(&["list_files", "ls_home", "browse_files"])
            .schema(object(json!({ "path": { "type": "string", "description": "\"\" is the home." } }), &[]))
            .read_only(),
        t("file_read", read)
            .title("Read a text file")
            .description("Read a text file, cut at 256 KB. Binary files are refused: say so, do not retry.")
            .aliases(&["read_file", "open_file", "cat_file"])
            .schema(path_only())
            .read_only(),
        t("file_write", write)
            .title("Write a text file")
            .description("Create or overwrite a text file, or add to its end with append; missing parent folders are made.")
            .aliases(&["write_file", "save_file", "create_file"])
            .schema(object(
                json!({ "path": { "type": "string" }, "content": { "type": "string" }, "append": { "type": "boolean", "default": false } }),
                &["path", "content"],
            ))
            .destructive(),
        t("file_mkdir", mkdir)
            .title("Create a folder")
            .description("Create a folder and its missing parents.")
            .aliases(&["create_folder", "make_directory"])
            .schema(path_only())
            .idempotent(),
        t("file_move", move_entry)
            .title("Move or rename")
            .description("Move or rename an entry; to is the full new path. A file already there is replaced.")
            .aliases(&["move_file", "rename_file"])
            .schema(from_to_schema())
            .destructive(),
        t("file_copy", copy)
            .title("Copy")
            .description("Copy a file or a whole folder; to is the full destination path. A file already there is replaced.")
            .aliases(&["copy_file", "duplicate_file"])
            .schema(from_to_schema())
            .destructive(),
        t("file_delete", delete)
            .title("Move to Trash")
            .description("Move an entry to the Trash and return its .Trash path; a path already inside .Trash is deleted for good.")
            .aliases(&["delete_file", "remove_file", "trash_file"])
            .schema(path_only())
            .destructive(),
        t("file_restore", restore)
            .title("Restore from Trash")
            .description("Put a trashed entry back in the home folder: its name in .Trash or the path file_delete returned.")
            .aliases(&["restore_file", "undelete_file"])
            .schema(object(json!({ "name": { "type": "string" }, "path": { "type": "string", "description": "Same as name." } }), &[])),
        t("file_search", search)
            .title("Search by name")
            .description("Find up to 100 entries whose name contains query (2 characters at least, any case), nearest first; skips the Trash.")
            .aliases(&["search_files", "find_file"])
            .schema(object(
                json!({ "query": { "type": "string" }, "path": { "type": "string", "description": "Folder to search; default the home." } }),
                &["query"],
            ))
            .read_only(),
        t("file_info", info)
            .title("File details")
            .description("An entry's kind, size, modified time, MIME type and type flags.")
            .aliases(&["stat_file", "file_details"])
            .schema(path_only())
            .read_only(),
        t("file_compress", compress)
            .title("Compress")
            .description("Pack files and folders into a new archive next to the first one (or in folder to); an existing name gets a number.")
            .aliases(&["zip_files", "compress_files", "make_archive"])
            .schema(object(
                json!({
                    "paths": { "type": "array", "items": { "type": "string" } },
                    "path": { "type": "string", "description": "One item instead of paths." },
                    "name": { "type": "string" },
                    "format": { "type": "string", "enum": ["zip", "tar", "tar.gz"], "default": "zip" },
                    "to": { "type": "string" }
                }),
                &[],
            )),
        t("file_extract", extract)
            .title("Extract")
            .description("Extract a .zip, .tar or .tar.gz into a new folder beside it (or in folder to). Unsafe archives are refused: report it, do not retry.")
            .aliases(&["unzip_file", "extract_archive", "decompress_file"])
            .schema(object(json!({ "path": { "type": "string" }, "to": { "type": "string" } }), &["path"])),
        t("file_archive_contents", archive_contents)
            .title("Archive contents")
            .description("The first 200 entries of a .zip, .tar or .tar.gz, with total_entries and total_size, without extracting.")
            .aliases(&["list_archive", "zip_contents", "archive_contents"])
            .schema(path_only())
            .read_only(),
        t("file_bookmarks", bookmarks_tool)
            .title("Sidebar bookmarks")
            .description("The folders pinned to the Files sidebar: list them, add folder path (label name) or remove one.")
            .aliases(&["bookmark_folder", "file_favorites", "favorite_folders"])
            .schema(object(
                json!({
                    "action": { "type": "string", "enum": ["list", "add", "remove"], "default": "list" },
                    "path": { "type": "string" },
                    "name": { "type": "string" }
                }),
                &[],
            ))
            .destructive(),
    ]
}

fn list(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let (home, dir) = resolved(a, "path")?;
    let meta = std::fs::metadata(&dir).map_err(|_| not_found("folder not found"))?;
    if !meta.is_dir() {
        return Err(bad("not a folder"));
    }
    let entries = block_on(fs_util::list_dir(&home, &dir))?;
    Ok(json!({ "path": fs_util::rel_display(&home, &dir), "count": entries.len(), "entries": entries }))
}

fn read(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    a.require_str("path")?;
    let (home, path) = resolved(a, "path")?;
    let meta = std::fs::metadata(&path).map_err(|_| not_found("file not found"))?;
    if meta.is_dir() {
        return Err(bad("path is a folder — use file_list"));
    }
    // Only a regular file, and only the part returned: a huge file or a FIFO
    // in the home must not stall the server.
    if !meta.is_file() {
        return Err(bad("not a regular file"));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(&path)?.take(MAX_AGENT_READ).read_to_end(&mut bytes)?;
    if bytes.iter().take(8192).any(|&b| b == 0) {
        return Err(bad("binary file — not readable as text"));
    }
    Ok(json!({
        "path": fs_util::rel_display(&home, &path),
        "content": String::from_utf8_lossy(&bytes),
        "size": meta.len(),
        "truncated": meta.len() > MAX_AGENT_READ,
    }))
}

fn write(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let content = a.require_str("content")?;
    let (home, path) = resolved(a, "path")?;
    if path == home || path.is_dir() {
        return Err(bad("path must name a file"));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if a.param_bool("append").unwrap_or(false) {
        std::fs::OpenOptions::new().create(true).append(true).open(&path)?.write_all(content.as_bytes())?;
    } else {
        std::fs::write(&path, content.as_bytes())?;
    }
    changed();
    Ok(json!({ "path": fs_util::rel_display(&home, &path), "bytes": content.len() }))
}

fn mkdir(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    if a.require_str("path")?.trim().is_empty() {
        return Err(bad("path required"));
    }
    let (home, path) = resolved(a, "path")?;
    std::fs::create_dir_all(&path)?;
    changed();
    Ok(json!({ "path": fs_util::rel_display(&home, &path) }))
}

/// The home and both paths of a move or a copy, the source checked.
fn from_to(a: &Value) -> Result<(PathBuf, PathBuf, PathBuf), ToolError> {
    let from_rel = a.require_str("from")?;
    let to_rel = a.require_str("to")?;
    let home = home()?;
    let from = block_on(fs_util::resolve(&home, &from_rel))?;
    let to = block_on(fs_util::resolve(&home, &to_rel))?;
    if !exists(&from) {
        return Err(not_found("source not found"));
    }
    // `""` resolves to the home itself: never move it, nor replace it.
    if from == home || to == home {
        return Err(bad("the home folder cannot be moved or replaced"));
    }
    Ok((home, from, to))
}

fn move_entry(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let (home, from, to) = from_to(a)?;
    let was_dir = from.is_dir();
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    block_on(fs_util::move_entry(&from, &to))?;
    let from_rel = fs_util::rel_display(&home, &from);
    let to_rel = fs_util::rel_display(&home, &to);
    // Bookmarks follow a moved folder, as after a rename in the window. No
    // database yet means no bookmarks: do not make one.
    if was_dir && db_path().exists() {
        bookmarks::moved(ctx.db()?, USER, &from_rel, &to_rel);
    }
    changed();
    Ok(json!({ "from": from_rel, "to": to_rel }))
}

fn copy(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let (home, from, to) = from_to(a)?;
    if to.starts_with(&from) {
        return Err(bad("cannot copy a folder into itself"));
    }
    block_on(fs_util::copy_entry(&from, &to))?;
    changed();
    Ok(json!({ "from": fs_util::rel_display(&home, &from), "to": fs_util::rel_display(&home, &to) }))
}

fn delete(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let rel = a.require_str("path")?;
    if rel.trim().is_empty() {
        return Err(bad("cannot delete the home folder"));
    }
    let (home, path) = resolved(a, "path")?;
    if !exists(&path) {
        return Err(not_found("file not found"));
    }
    if volumes::is_volume_path(&rel) {
        // No Trash on a drive, so deleting there would be for good: that
        // stays with the user, whom the Files window asks first.
        return Err(bad("files on a removable drive cannot be moved to Trash; ask the user to delete them in Files"));
    }
    if fs_util::is_in_trash(&rel) {
        if path == home.join(fs_util::TRASH_DIR) {
            return Err(bad("name an entry inside the Trash"));
        }
        block_on(fs_util::delete_permanent(&path))?;
        changed();
        return Ok(json!({ "deleted": fs_util::rel_display(&home, &path) }));
    }
    let trashed = block_on(fs_util::move_to_trash(&home, &path))?;
    changed();
    Ok(json!({ "trashed": trashed }))
}

fn restore(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let name = a.param_str("name").or_else(|| a.param_str("path")).ok_or_else(|| bad("name required"))?;
    let home = home()?;
    let restored = block_on(fs_util::restore_from_trash(&home, &name))?;
    changed();
    Ok(json!({ "restored": restored }))
}

fn search(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let query = a.require_str("query")?;
    let query = query.trim();
    if query.chars().count() < 2 {
        return Err(bad("query must be at least 2 characters"));
    }
    let (home, start) = resolved(a, "path")?;
    let results = block_on(fs_util::search(&home, &start, query, 100))?;
    Ok(json!({ "query": query, "count": results.len(), "results": results }))
}

fn info(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    a.require_str("path")?;
    let (home, path) = resolved(a, "path")?;
    let meta = std::fs::symlink_metadata(&path).map_err(|_| not_found("not found"))?;
    let kind = if meta.is_dir() {
        "dir"
    } else if meta.file_type().is_symlink() {
        "symlink"
    } else {
        "file"
    };
    let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    Ok(json!({
        "path": fs_util::rel_display(&home, &path),
        "kind": kind,
        "size": meta.len(),
        "modified": modified,
        "mime": preview::mime_for(&path),
        "is_image": preview::is_image(&path),
        "is_text": preview::is_text(&path),
        "is_pdf": preview::is_pdf(&path),
        "is_office": preview::is_office(&path),
    }))
}

/// `paths` as a list, or a single `path`.
fn path_list(a: &Value) -> Vec<String> {
    // A name may hold a comma: a string is one path, never split.
    match a.get("paths") {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        _ => a.param_str("paths").or_else(|| a.param_str("path")).into_iter().collect(),
    }
}

fn compress(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let home = home()?;
    let paths = path_list(a);
    let name = a.param_str("name");
    let format = a.param_str("format");
    let to = a.param_str("to");
    let data = block_on(actions::compress_paths(&home, &paths, name.as_deref(), format.as_deref(), to.as_deref()))?;
    changed();
    Ok(data)
}

fn extract(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let path = a.require_str("path")?;
    let home = home()?;
    let to = a.param_str("to");
    let data = block_on(actions::extract_archive(&home, &path, to.as_deref()))?;
    changed();
    Ok(data)
}

fn archive_contents(_: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let path = a.require_str("path")?;
    let home = home()?;
    let mut data = block_on(actions::list_archive(&home, &path))?;
    if let Some(entries) = data.get_mut("entries").and_then(Value::as_array_mut) {
        if entries.len() > MAX_ARCHIVE_ENTRIES {
            entries.truncate(MAX_ARCHIVE_ENTRIES);
            data["truncated"] = json!(true);
        }
    }
    Ok(data)
}

fn bookmarks_tool(ctx: &Ctx, a: &Value) -> Result<Value, ToolError> {
    let home = home()?;
    let action = a.param_str("action").unwrap_or_default().trim().to_ascii_lowercase();
    let action = if action.is_empty() { "list".to_string() } else { action };
    let mut path_out = None;
    match action.as_str() {
        "list" => {}
        "add" => {
            let path = block_on(actions::bookmark_path(&home, &a.require_str("path")?))?;
            bookmarks::add(ctx.db()?, USER, &path, &a.param_str("name").unwrap_or_default())?;
            path_out = Some(path);
        }
        "remove" => {
            let raw = a.require_str("path")?;
            // The stored form; a folder gone from disk is removed as typed.
            let path = block_on(actions::bookmark_path(&home, &raw)).unwrap_or_else(|_| raw.trim().to_string());
            if !bookmarks::remove(ctx.db()?, USER, &path)? {
                bookmarks::remove(ctx.db()?, USER, raw.trim())?;
            }
            path_out = Some(path);
        }
        other => return Err(bad(&format!("unknown action {other}; use list, add or remove"))),
    }
    let mut data = block_on(actions::bookmarks_json(ctx.db()?, USER, &home))?;
    data["action"] = json!(action);
    if let Some(path) = path_out {
        data["path"] = json!(path);
        // Only the window's sidebar shows bookmarks.
        lite_core::bus::send(APP, "refresh");
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_from_a_list_or_one_path() {
        assert_eq!(path_list(&json!({ "paths": ["a", "b"] })), vec!["a", "b"]);
        assert_eq!(path_list(&json!({ "path": "a" })), vec!["a"]);
        assert!(path_list(&json!({})).is_empty());
    }

    #[test]
    fn fourteen_tools_with_schemas_and_short_descriptions() {
        let tools = tools();
        assert_eq!(tools.len(), 14);
        for t in &tools {
            assert_eq!(t.input_schema["type"], "object", "{}", t.name);
            assert!(!t.description.is_empty() && t.description.len() <= 160, "{}: {}", t.name, t.description.len());
        }
    }
}
