//! `lite-capture --mcp`: Capture's tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Ported from LiteAura's agent tools
//! (`plugins/capture/src/tools`), the recording ones: the same names,
//! parameters and results, on the window's live state and the recordings
//! folder. Live streaming and the editor's tools are not part of the app.
//!
//! Nothing records without the user: `capture_record_start` opens the
//! window with a question.

use lite_capture_core::library;
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use serde_json::{json, Value};

use crate::{dir, live_path, now_ms, APP};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Capture");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// The running recording, from the window's live file; `None` when nothing
/// records (or the file is left from a copy that is gone).
pub fn live() -> Option<Value> {
    let v: Value = serde_json::from_slice(&std::fs::read(live_path()?).ok()?).ok()?;
    let pid = v.get("pid").and_then(Value::as_u64)?;
    std::path::Path::new(&format!("/proc/{pid}")).exists().then_some(v)
}

/// Recorded seconds now: the stored time, plus the time since it was
/// written unless paused.
pub fn elapsed_s(v: &Value) -> f64 {
    let base = v.get("elapsed_us").and_then(Value::as_u64).unwrap_or(0) as f64 / 1e6;
    let at = v.get("at_ms").and_then(Value::as_i64).unwrap_or(0);
    if v.get("state").and_then(Value::as_str) == Some("recording") {
        base + (now_ms() - at).max(0) as f64 / 1000.0
    } else {
        base
    }
}

pub fn tools() -> Vec<Tool> {
    vec![
        Tool::new("capture_status", status)
            .title("Recording status")
            .description("Is a screen recording running, for how long, any problem.")
            .read_only()
            .schema(json!({ "type": "object", "properties": {} })),
        Tool::new("capture_record_start", record_start)
            .title("Record the screen")
            .description("Ask to record the screen, a window or a region (the user confirms on screen; nothing records before).")
            .schema(json!({
                "type": "object",
                "properties": {
                    "source": { "type": "string", "enum": ["screen", "window", "region"] },
                    "window": { "type": "string", "description": "The window to record: its title or app name." },
                    "mic": { "type": "boolean", "description": "Record the microphone too." },
                    "desktop_audio": { "type": "boolean", "description": "Record the desktop's sound too." },
                    "webcam": { "type": "boolean", "description": "Show the webcam in a bubble over the picture." }
                }
            })),
        Tool::new("capture_stop", stop)
            .title("Stop recording")
            .description("Stop the recording (the file is saved).")
            .schema(json!({ "type": "object", "properties": {} })),
        Tool::new("capture_marker", marker)
            .title("Add a marker")
            .description("Mark this moment of the recording (a chapter).")
            .schema(json!({ "type": "object", "properties": { "label": { "type": "string" } } })),
        Tool::new("capture_recordings", recordings)
            .title("Screen recordings")
            .description("Recordings in the Videos folder, newest first (id = file name).")
            .read_only()
            .schema(json!({ "type": "object", "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 50 } } })),
    ]
}

fn status(_: &Value) -> Result<Value, ToolError> {
    Ok(match live() {
        Some(v) => json!({
            "state": v["state"],
            "recording": true,
            "elapsed_s": (elapsed_s(&v) * 10.0).round() / 10.0,
            "width": v["width"],
            "height": v["height"],
            "fps": v["fps"],
            "encoder": v["encoder"],
            "markers": v["markers"],
        }),
        None => json!({ "state": "idle", "recording": false }),
    })
}

fn record_start(a: &Value) -> Result<Value, ToolError> {
    if live().is_some() {
        return Err(ToolError::new("a recording is already running"));
    }
    let source = a.param_str("source").unwrap_or_else(|| "screen".into());
    let source = match source.as_str() {
        "window" | "region" => source,
        _ => "screen".into(),
    };
    let mut cmd = format!("ask {source}");
    if let Some(m) = a.param_bool("mic") {
        cmd.push_str(if m { " mic=1" } else { " mic=0" });
    }
    if let Some(d) = a.param_bool("desktop_audio") {
        cmd.push_str(if d { " desktop=1" } else { " desktop=0" });
    }
    if let Some(c) = a.param_bool("webcam") {
        cmd.push_str(if c { " webcam=1" } else { " webcam=0" });
    }
    let window = a.param_str("window").filter(|w| !w.trim().is_empty());
    if let Some(w) = &window {
        cmd.push_str(&format!(" window={}", w.split_whitespace().collect::<Vec<_>>().join("\u{1f}")));
    }
    lite_core::bus::send_or_start(APP, &cmd);
    Ok(json!({
        "pending": true,
        "request": { "source": source, "window": window, "mic": a.param_bool("mic"), "desktop": a.param_bool("desktop_audio"), "webcam": a.param_bool("webcam"), "record": true },
        "note": "The user must confirm in the Capture window before anything is recorded. Tell them so in one short sentence.",
    }))
}

fn stop(_: &Value) -> Result<Value, ToolError> {
    if live().is_none() {
        return Err(ToolError::new("nothing is recording"));
    }
    lite_core::bus::send(APP, "stop");
    Ok(json!({ "stopping": true }))
}

fn marker(a: &Value) -> Result<Value, ToolError> {
    if live().is_none() {
        return Err(ToolError::new("nothing is recording"));
    }
    let label = a.param_str("label").unwrap_or_default();
    lite_core::bus::send(APP, &format!("marker {label}"));
    Ok(json!({ "label": label }))
}

fn recordings(a: &Value) -> Result<Value, ToolError> {
    let n = a.param_u32("limit").unwrap_or(10).clamp(1, 50) as usize;
    let list: Vec<Value> = library::list(&dir())
        .into_iter()
        .take(n)
        .map(|r| {
            json!({
                "id": r.id,
                "bytes": r.bytes,
                "modified": r.modified,
                "duration_s": library::duration_s(&r).map(|d| (d * 10.0).round() / 10.0),
                "window": r.meta.get("window"),
                "markers": r.meta.get("markers").and_then(|m| m.as_array()).map(|m| m.len()),
            })
        })
        .collect();
    Ok(json!({ "recordings": list }))
}
