//! `lite-recorder --mcp`: Recorder's tools for AI clients, over MCP on stdin
//! and stdout (docs/mcp.md). Ported from LiteAura's agent tools
//! (`plugins/recorder/src/tools`): the same names, parameters and results,
//! on the window's database and files.
//!
//! Recording is never started by the assistant: `recorder_record` only opens
//! the window ready to record, and the user presses the button.

use chrono::{Duration as Days, Local, NaiveDate};
use lite_compat::Db;
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_recorder_core::store::{self, ListQuery, Recording};
use lite_recorder_core::{files, ops, transcribe, transcript};
use serde_json::{json, Value};

use crate::{home, open_db, APP, USER};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");
/// The longest transcript handed to the model in one answer (characters).
const MAX_TRANSCRIPT: usize = 30_000;
const ID: &str = "A recording: its id from recorder_list, \"latest\", or its title.";

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Recorder");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// After a change: the window and its widgets read their data again.
fn refresh() {
    lite_core::bus::send(APP, "refresh");
    lite_core::bus::send(&lite_core::widgets::bus_name(APP), "refresh");
}

fn db() -> Result<Db, ToolError> {
    open_db().ok_or_else(|| ToolError::new("the recordings cannot be opened"))
}

fn first_str(p: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| p.param_str(k)).filter(|s| !s.trim().is_empty())
}

/// A day from "today", "yesterday", "oggi", "ieri", "N days ago" or
/// "YYYY-MM-DD" (local time).
pub fn parse_day(s: &str) -> Option<NaiveDate> {
    let s = s.trim().to_lowercase();
    let today = Local::now().date_naive();
    match s.as_str() {
        "today" | "oggi" => return Some(today),
        "yesterday" | "ieri" => return Some(today - Days::days(1)),
        _ => {}
    }
    if let Some(n) = s.strip_suffix(" days ago").and_then(|n| n.trim().parse::<i64>().ok()) {
        return Some(today - Days::days(n));
    }
    NaiveDate::parse_from_str(&s, "%Y-%m-%d").ok()
}

fn target(db: &Db, a: &Value) -> Result<Recording, ToolError> {
    let key = first_str(a, &["id", "recording_id", "recording", "title", "name"])
        .ok_or_else(|| ToolError::new("id required (an id from recorder_list, \"latest\", or the exact title)"))?;
    Ok(store::resolve(db, USER, &key)?)
}

/// What the model needs to refer to a recording again.
fn brief(r: &Recording) -> Value {
    json!({
        "id": r.id,
        "title": r.title,
        "recorded_at": r.created_at,
        "duration": transcript::clock(r.duration),
        "duration_seconds": (r.duration * 10.0).round() / 10.0,
        "tags": r.tags,
        "state": r.state,
        "transcript": match r.transcript_state.as_str() {
            "done" => "available",
            "running" => "in progress",
            "failed" => "failed",
            _ => if r.transcript.is_empty() { "none" } else { "available" },
        },
        "file": r.file_name(),
    })
}

fn with_transcript(r: &Recording) -> Value {
    let mut v = brief(r);
    let mut text = transcript::timed_text(&r.word_list());
    if text.chars().count() > MAX_TRANSCRIPT {
        text = text.chars().take(MAX_TRANSCRIPT).collect::<String>() + "\n[transcript cut here: it is longer]";
    }
    v["transcript_text"] = json!(text);
    v["transcript_language"] = json!(r.transcript_lang);
    if r.transcript_state == "failed" {
        v["transcript_error"] = json!(r.transcript_error);
    }
    v["path"] = json!(files::rel_to_home(&home(), std::path::Path::new(&r.path)).unwrap_or_else(|| r.path.clone()));
    v
}

fn list_rows(hits: &[store::Hit]) -> Vec<Value> {
    hits.iter()
        .map(|h| {
            let mut v = brief(&h.rec);
            if let Some(t) = &h.match_text {
                v["match"] = json!(t);
                v["match_at"] = json!(transcript::clock(h.match_at.unwrap_or(0.0)));
            }
            v
        })
        .collect()
}

fn id_schema() -> Value {
    json!({ "type": "object", "properties": { "id": { "type": "string", "description": ID } }, "required": ["id"] })
}

pub fn tools() -> Vec<Tool> {
    vec![
        Tool::new("recorder_list", list)
            .title("Voice recordings")
            .description("List voice recordings, newest first. Returns ids, titles, times, durations and whether a transcript exists.")
            .aliases(&["list_recordings", "recordings", "voice_memos"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "day": { "type": "string", "description": "\"today\", \"yesterday\" or YYYY-MM-DD." },
                    "tag": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 200, "default": 20 }
                }
            }))
            .read_only(),
        Tool::new("recorder_search", search)
            .title("Search recordings")
            .description("Find recordings whose title, tags or transcript contain words. Each hit carries the matching transcript line and its time.")
            .aliases(&["search_recordings", "find_recording"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "day": { "type": "string", "description": "\"today\", \"yesterday\" or YYYY-MM-DD." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 }
                },
                "required": ["query"]
            }))
            .read_only(),
        Tool::new("recorder_get", get)
            .title("Read a recording")
            .description("One recording's details and its transcript with [m:ss] times. If there is no transcript yet, call recorder_transcribe.")
            .aliases(&["recorder_read", "get_recording", "read_recording"])
            .schema(id_schema())
            .read_only(),
        Tool::new("recorder_transcribe", transcribe_tool)
            .title("Transcribe a recording")
            .description("Transcribe a recording with the local speech recognition (Whisper, on this machine) and return the text with times. Waits for the result.")
            .aliases(&["transcribe_recording", "recorder_transcript"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": ID },
                    "lang": { "type": "string", "description": "Language code (\"it\", \"en\"); default the desktop's language." },
                    "force": { "type": "boolean", "description": "Transcribe again even when a transcript exists." }
                },
                "required": ["id"]
            })),
        Tool::new("recorder_rename", rename)
            .title("Rename a recording")
            .description("Rename a recording (the file is renamed too) and/or set its tags.")
            .aliases(&["rename_recording", "recorder_tag", "recorder_update"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": ID },
                    "title": { "type": "string" },
                    "tags": { "type": "array", "items": { "type": "string" }, "description": "Replaces the tags." }
                },
                "required": ["id"]
            })),
        Tool::new("recorder_delete", delete)
            .title("Delete a recording")
            .description("Delete a recording: its file goes to the Files trash (restorable there), its transcript is removed. Only when the user asked to delete it.")
            .aliases(&["delete_recording", "remove_recording"])
            .schema(id_schema())
            .destructive(),
        Tool::new("recorder_trim", trim)
            .title("Trim a recording")
            .description("Keep only part of a recording (seconds from its start); the original file goes to the Files trash.")
            .aliases(&["trim_recording", "cut_recording"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": ID },
                    "start": { "type": "number", "minimum": 0, "default": 0 },
                    "end": { "type": "number", "description": "Default: the end." }
                },
                "required": ["id"]
            }))
            .destructive(),
        Tool::new("recorder_export", export)
            .title("Export a recording")
            .description("Copy a recording to a folder in the user's home, converted if asked (flac and wav always work; mp3, m4a, ogg and webm need ffmpeg).")
            .aliases(&["export_recording", "convert_recording", "share_recording"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "id": { "type": "string", "description": ID },
                    "format": { "type": "string", "enum": ["flac", "wav", "mp3", "m4a", "ogg", "webm"] },
                    "folder": { "type": "string", "description": "Home-relative (default the export folder setting, Music)." }
                },
                "required": ["id"]
            })),
        Tool::new("recorder_record", record)
            .title("Get ready to record")
            .description("Open the Recorder ready to record a voice memo. It does NOT record: the user presses the record button themselves (privacy).")
            .aliases(&["recorder_record_start", "record_voice", "start_recording", "voice_memo"])
            .schema(json!({ "type": "object", "properties": { "title": { "type": "string" } } })),
        Tool::new("recorder_settings", settings)
            .title("Recorder settings")
            .description("Read or change where recordings are saved and exported, and whether new ones are transcribed automatically. No parameters: just read them.")
            .aliases(&["recorder_config"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "folder": { "type": "string", "description": "Home-relative, e.g. \"Recordings\"." },
                    "export_folder": { "type": "string" },
                    "auto_transcribe": { "type": "boolean" }
                }
            })),
    ]
}

fn list(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let _ = ops::recover_stale(&db, 10);
    let day = match first_str(a, &["day", "date"]) {
        Some(d) => Some(parse_day(&d).ok_or_else(|| ToolError::new(format!("unknown day \"{d}\": use today, yesterday or YYYY-MM-DD")))?),
        None => None,
    };
    let limit = a.param_u32("limit").map(|n| n.clamp(1, 200) as usize).unwrap_or(20);
    let hits = store::list(&db, USER, &ListQuery { q: None, tag: a.param_str("tag"), day, limit: Some(limit) })?;
    Ok(json!({ "recordings": list_rows(&hits), "count": hits.len() }))
}

fn search(a: &Value) -> Result<Value, ToolError> {
    let q = first_str(a, &["query", "q", "text"]).ok_or_else(|| ToolError::new("query required"))?;
    let day = a.param_str("day").as_deref().and_then(parse_day);
    let limit = a.param_u32("limit").map(|n| n.clamp(1, 100) as usize).unwrap_or(20);
    let hits = store::list(&db()?, USER, &ListQuery { q: Some(q.clone()), tag: None, day, limit: Some(limit) })?;
    Ok(json!({ "query": q, "recordings": list_rows(&hits), "count": hits.len() }))
}

fn get(a: &Value) -> Result<Value, ToolError> {
    Ok(with_transcript(&target(&db()?, a)?))
}

fn transcribe_tool(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let r = target(&db, a)?;
    if r.transcript_state == "done" && !a.param_bool("force").unwrap_or(false) {
        return Ok(with_transcript(&r));
    }
    if r.transcript_state == "running" {
        let mut v = brief(&r);
        v["note"] = json!("Already transcribing in the Recorder window. Tell the user it is in progress; call recorder_get later for the text.");
        return Ok(v);
    }
    let lang = transcribe::lang_code(a.param_str("lang").as_deref().or(Some(&i18n_lang())));
    let res = transcribe::run(&db, USER, &r, lang, |_| {});
    refresh();
    res.map_err(|e| ToolError::new(format!("transcription failed: {e}")))?;
    Ok(with_transcript(&store::must_get(&db, USER, &r.id)?))
}

/// The desktop's language (`LANG`, `it_IT.UTF-8`).
fn i18n_lang() -> String {
    std::env::var("LITE_LANG").or_else(|_| std::env::var("LANG")).unwrap_or_default()
}

fn rename(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let r = target(&db, a)?;
    let title = first_str(a, &["title", "new_title", "new_name"]);
    if title.is_none() && a.get("tags").is_none() {
        return Err(ToolError::new("title or tags required"));
    }
    if let Some(t) = title {
        ops::rename(&db, USER, &r.id, &t)?;
    }
    if a.get("tags").is_some() {
        store::set_tags(&db, USER, &r.id, &transcript::tags_from_value(a.get("tags")))?;
    }
    refresh();
    Ok(brief(&store::must_get(&db, USER, &r.id)?))
}

fn delete(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let r = target(&db, a)?;
    let v = ops::delete(&db, &home(), USER, &r.id)?;
    refresh();
    Ok(v)
}

fn trim(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let r = target(&db, a)?;
    let r = ops::trim(&db, &home(), USER, &r.id, a.param_f64("start").unwrap_or(0.0), a.param_f64("end").unwrap_or(0.0))?;
    refresh();
    Ok(brief(&r))
}

fn export(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let r = target(&db, a)?;
    Ok(ops::export(&db, &home(), USER, &r.id, a.param_str("format").as_deref(), a.param_str("folder").as_deref())?)
}

fn record(a: &Value) -> Result<Value, ToolError> {
    let title = first_str(a, &["title", "name"]);
    let cmd = match &title {
        Some(t) => format!("arm {}", t.split_whitespace().collect::<Vec<_>>().join(" ")),
        None => "arm".to_string(),
    };
    lite_core::bus::send_or_start(APP, &cmd);
    Ok(json!({
        "pending": true,
        "title": title,
        "note": "Nothing is being recorded. The Recorder window is open and ready: tell the user, in one short sentence, to press the record button when they want to start.",
    }))
}

fn settings(a: &Value) -> Result<Value, ToolError> {
    let db = db()?;
    let mut s = store::settings(&db, USER)?;
    let mut changed = false;
    if let Some(f) = a.param_str("folder") {
        s.folder = files::clean_folder(&f, files::DEFAULT_FOLDER)?;
        changed = true;
    }
    if let Some(f) = a.param_str("export_folder") {
        s.export_folder = files::clean_folder(&f, files::DEFAULT_EXPORT_FOLDER)?;
        changed = true;
    }
    if let Some(v) = a.param_bool("auto_transcribe") {
        s.auto_transcribe = v;
        changed = true;
    }
    if changed {
        store::save_settings(&db, USER, &s)?;
        refresh();
    }
    Ok(json!({ "folder": s.folder, "export_folder": s.export_folder, "auto_transcribe": s.auto_transcribe, "changed": changed }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_are_understood() {
        let today = Local::now().date_naive();
        assert_eq!(parse_day("today"), Some(today));
        assert_eq!(parse_day("Ieri"), Some(today - Days::days(1)));
        assert_eq!(parse_day("3 days ago"), Some(today - Days::days(3)));
        assert_eq!(parse_day("2026-12-01"), NaiveDate::from_ymd_opt(2026, 12, 1));
        assert_eq!(parse_day("someday"), None);
    }
}
