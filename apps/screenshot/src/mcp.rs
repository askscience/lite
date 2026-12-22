//! `lite-screenshot --mcp`: Screenshot's tools for AI clients, over MCP on
//! stdin and stdout (docs/mcp.md). Ported from LiteAura's agent tools
//! (`plugins/screenshot/src/tools`): the same names, parameters and results.
//!
//! Taking a shot is only *requested*: `screenshot_take` hands the window an
//! `ask` command and the user confirms on screen before anything is read.
//! The other tools work on the history (the window's database) and tell the
//! window and its widget to read it again.

use std::path::PathBuf;

use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_screenshot_core::store::{self, Shot};
use lite_screenshot_core::{clipboard, grab, render, Rect};
use serde_json::{json, Value};

use crate::{home, open_db, APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");
const SHOT_ID: &str = "The shot's id from screenshot_list (default the newest).";

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Screenshot");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// After a change: the window and its widgets read the history again.
fn refresh() {
    lite_core::bus::send(APP, "refresh");
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

fn db() -> Result<lite_compat::Db, ToolError> {
    open_db().ok_or_else(|| ToolError::new("the screenshot history cannot be opened"))
}

/// The shot the call names (`shot_id`, `id`), the newest when none.
fn target(db: &lite_compat::Db, a: &Value) -> Result<Shot, ToolError> {
    let key = a.param_str_any(&["shot_id", "id", "shot", "screenshot"]).unwrap_or_default();
    Ok(store::resolve(db, USER, &key)?)
}

pub fn tools() -> Vec<Tool> {
    vec![
        Tool::new("screenshot_take", take)
            .title("Take a screenshot")
            .description("Ask to take a screenshot; the user confirms on screen first, nothing is captured before. Returns pending: true; the shot appears in screenshot_list once the user confirmed.")
            .aliases(&["take_screenshot", "screenshot", "screen_capture", "capture_screenshot"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "mode": { "type": "string", "enum": ["full", "window", "region"], "default": "full" },
                    "window": { "type": "string", "description": "Window title or app name, for mode window (default the focused window)." },
                    "delay": { "type": "integer", "enum": [0, 3, 5, 10], "default": 0, "description": "Seconds before the capture." }
                }
            })),
        Tool::new("screenshot_list", list)
            .title("Recent screenshots")
            .description("The recent screenshots, newest first. Each has shot_id, mode, window, width/height (original pixels, the coordinate space for annotations), output_size (after the crop), annotations, saved_path, created_at.")
            .aliases(&["list_screenshots", "screenshots", "recent_screenshots"])
            .schema(json!({
                "type": "object",
                "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 10 } }
            }))
            .read_only(),
        Tool::new("screenshot_annotate", annotate)
            .title("Annotate a screenshot")
            .description("Draw on a screenshot (kept editable; the original is never changed). Coordinates are original pixels, origin top-left. Items: {kind:\"arrow\", x1, y1, x2, y2} (tip at x2,y2), {kind:\"rect\", x, y, w, h}, {kind:\"highlight\", x, y, w, h}, {kind:\"text\", x, y, text, size?} (x,y = top-left, size = px height, default 28), {kind:\"blur\", x, y, w, h} (pixelate, to hide private data), {kind:\"pen\", points:[[x,y],...]}; each takes color? (#rrggbb or red/orange/yellow/green/blue/purple/pink/black/white) and size? (line width px).")
            .aliases(&["annotate_screenshot", "screenshot_draw", "screenshot_edit"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "shot_id": { "type": "string", "description": SHOT_ID },
                    "add": { "type": "array", "items": { "type": "object" }, "description": "Annotations to add." },
                    "crop": {
                        "description": "The crop in original pixels; null removes it.",
                        "anyOf": [
                            { "type": "object", "properties": { "x": { "type": "number" }, "y": { "type": "number" }, "w": { "type": "number" }, "h": { "type": "number" } }, "required": ["x", "y", "w", "h"] },
                            { "type": "null" }
                        ]
                    },
                    "undo": { "type": "integer", "minimum": 1, "description": "Remove the last N items." },
                    "clear": { "type": "boolean", "description": "Remove every item first." }
                }
            })),
        Tool::new("screenshot_save", save)
            .title("Save a screenshot")
            .description("Save a screenshot with its annotations and crop as PNG. Never overwrites a file. Returns path.")
            .aliases(&["save_screenshot"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "shot_id": { "type": "string", "description": SHOT_ID },
                    "folder": { "type": "string", "description": "A folder inside home (default ~/Pictures/Screenshots)." },
                    "name": { "type": "string", "description": "The file name (default \"Screenshot <date> <time>.png\")." }
                }
            })),
        Tool::new("screenshot_copy", copy)
            .title("Copy a screenshot")
            .description("Copy a screenshot (with its annotations) to the clipboard as a picture, ready to paste.")
            .aliases(&["copy_screenshot"])
            .schema(json!({
                "type": "object",
                "properties": { "shot_id": { "type": "string", "description": SHOT_ID } }
            })),
        Tool::new("screenshot_open", open)
            .title("Show a screenshot")
            .description("Show a screenshot to the user: in the Screenshot window's editor (default) or in the image viewer (saves it first when it was never saved).")
            .aliases(&["open_screenshot", "show_screenshot"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "shot_id": { "type": "string", "description": SHOT_ID },
                    "in": { "type": "string", "enum": ["editor", "image"], "default": "editor" }
                }
            })),
        Tool::new("screenshot_delete", delete)
            .title("Delete a screenshot")
            .description("Remove a screenshot from the history. A saved copy stays unless delete_file: true.")
            .aliases(&["delete_screenshot", "remove_screenshot"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "shot_id": { "type": "string", "description": "The shot's id from screenshot_list." },
                    "delete_file": { "type": "boolean", "default": false }
                },
                "required": ["shot_id"]
            }))
            .destructive(),
    ]
}

/// LiteAura's mode names, and the nearest allowed delay.
fn take_request(a: &Value) -> Result<(&'static str, u32, Option<String>), ToolError> {
    let mode = a.param_str_any(&["mode", "source"]).unwrap_or_else(|| "full".into()).to_lowercase();
    let mode = match mode.as_str() {
        "screen" | "fullscreen" | "full_screen" | "desktop" | "full" => "full",
        "window" | "app" => "window",
        "region" | "area" | "selection" => "region",
        _ => return Err(ToolError::new("mode must be full, window or region")),
    };
    let delay = a
        .get("delay")
        .and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim_end_matches('s').parse().ok())))
        .map(|d| [0i64, 3, 5, 10].into_iter().min_by_key(|c| (c - d.round() as i64).abs()).unwrap_or(0))
        .unwrap_or(0) as u32;
    let window = a.param_str_any(&["window", "app"]).map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty());
    Ok((mode, delay, window))
}

fn take(a: &Value) -> Result<Value, ToolError> {
    if !grab::available() {
        return Err(ToolError::new(grab::UNSUPPORTED));
    }
    let (mode, delay, window) = take_request(a)?;
    let mut cmd = format!("ask {mode} {delay}");
    if let (Some(w), "window") = (&window, mode) {
        cmd.push(' ');
        cmd.push_str(w);
    }
    lite_core::bus::send_or_start(APP, &cmd);
    Ok(json!({
        "pending": true,
        "request": { "mode": mode, "window": window, "delay": delay },
        "note": "The user must confirm on screen before anything is captured. Tell them so in one short sentence. You cannot see the picture: describe it only from what the user tells you.",
    }))
}

fn list(a: &Value) -> Result<Value, ToolError> {
    let limit = a.param_u32("limit").unwrap_or(10).clamp(1, 100) as usize;
    let shots = store::list(&db()?, USER, limit)?;
    let list: Vec<Value> = shots.iter().map(|s| s.brief()).collect();
    Ok(json!({ "shots": list, "count": list.len() }))
}

fn annotate(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let shot = target(&db, a)?;
    let mut items = if a.param_bool("clear").unwrap_or(false) { Vec::new() } else { shot.items.clone() };
    if let Some(n) = a.get("undo").and_then(|v| v.as_u64()) {
        let keep = items.len().saturating_sub(n as usize);
        items.truncate(keep);
    }
    let add: Vec<Value> = match a.get("add").or_else(|| a.get("items")).or_else(|| a.get("annotations")) {
        Some(Value::Array(v)) => v.clone(),
        Some(v @ Value::Object(_)) => vec![v.clone()],
        _ => Vec::new(),
    };
    items.extend(add);
    let crop = match a.get("crop") {
        None => shot.crop,
        Some(Value::Null) => None,
        Some(v) => Some(Rect::from_json(v).ok_or_else(|| ToolError::new("crop needs x, y, w, h"))?),
    };
    let shot = store::set_edit(&db, USER, &home(), &shot.id, &items, crop)?;
    refresh();
    let mut data = shot.brief();
    if render::font().is_none() && shot.items.iter().any(|i| i["kind"] == "text") {
        data["warning"] = json!("no font is installed, text annotations are not drawn");
    }
    Ok(data)
}

fn save(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let shot = target(&db, a)?;
    let home = home();
    let folder = a.param_str_any(&["folder", "dir"]);
    let name = a.param_str_any(&["name", "filename"]);
    let (shot, path, skipped) = store::save(&db, USER, &home, &shot.id, folder.as_deref(), name.as_deref())?;
    refresh();
    let mut data = json!({ "shot_id": shot.id, "path": path, "home_path": store::home_relative(&home, &path) });
    if skipped > 0 {
        data["warning"] = json!("no font is installed, text annotations were left out");
    }
    Ok(data)
}

fn copy(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let shot = target(&db, a)?;
    let png = store::render_png(&home(), USER, &shot)?;
    clipboard::copy_png(&png)?;
    Ok(json!({ "shot_id": shot.id, "copied": true }))
}

fn open(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let mut shot = target(&db, a)?;
    let home = home();
    let in_image = a.param_str_any(&["in", "app"]).map(|s| s.to_lowercase()).as_deref() == Some("image");
    if !in_image {
        lite_core::bus::send_or_start(APP, &format!("edit {}", shot.id));
        return Ok(json!({ "shot_id": shot.id, "open": "editor" }));
    }
    if shot.saved_path.is_empty() || !PathBuf::from(&shot.saved_path).exists() {
        shot = store::save(&db, USER, &home, &shot.id, None, None)?.0;
        refresh();
    }
    let path = PathBuf::from(&shot.saved_path);
    let rel = store::home_relative(&home, &path).ok_or_else(|| ToolError::new("the saved file is outside the home folder"))?;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
    // The desktop's handler for PNG (the image viewer).
    let shown = std::process::Command::new("xdg-open").arg(&path).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().is_ok();
    Ok(json!({ "shot_id": shot.id, "open": "image", "path": shot.saved_path, "home_path": rel, "name": name, "shown": shown }))
}

fn delete(a: &Value) -> Result<Value, ToolError> {
    let id = a.param_str_any(&["shot_id", "id"]).ok_or_else(|| ToolError::new("shot_id required (from screenshot_list)"))?;
    let db = db()?;
    let shot = store::resolve(&db, USER, &id)?;
    let with_file = a.param_bool("delete_file").unwrap_or(false);
    let shot = store::delete(&db, USER, &home(), &shot.id, with_file)?;
    refresh();
    Ok(json!({ "shot_id": shot.id, "deleted": true, "file_deleted": with_file && !shot.saved_path.is_empty() }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn take_request_reads_liteaura_params() {
        assert_eq!(take_request(&json!({})).unwrap(), ("full", 0, None));
        assert_eq!(take_request(&json!({ "mode": "app", "window": " Fire  fox ", "delay": "4s" })).unwrap(), ("window", 3, Some("Fire fox".into())));
        assert_eq!(take_request(&json!({ "source": "area", "delay": 9 })).unwrap(), ("region", 10, None));
        assert!(take_request(&json!({ "mode": "webcam" })).is_err());
    }
}
