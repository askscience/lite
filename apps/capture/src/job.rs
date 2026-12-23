//! Long work the assistant's tools ask for (an export, a transcription), in a
//! process of its own: an MCP server ends when its client has not used it for
//! a minute, the work goes on (`lite-capture --job …`, no window).
//!
//! An export leaves how it goes in a small file, for `capture_project_get`.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::mpsc;

use lite_capture_core::editor::{export, media, ops, speech::Settings, transcribe};
use serde_json::{json, Value};

use crate::editor::services_file;
use crate::{home, APP};

pub const FLAG: &str = "--job";

/// Starts `lite-capture --job args…`, detached from this process.
pub fn start(args: &[&str]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(std::env::current_exe()?);
    c.arg(FLAG).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    let mut child = c.spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

fn export_file(id: &str) -> PathBuf {
    media::cache_dir().join("exports").join(format!("{id}.json"))
}

fn note(id: &str, v: &Value) {
    let f = export_file(id);
    let part = f.with_extension("part");
    let _ = f.parent().map(std::fs::create_dir_all);
    if std::fs::write(&part, v.to_string()).is_ok() {
        let _ = std::fs::rename(part, f);
    }
}

/// The last export a tool asked for, as its job left it.
pub fn exported(id: &str) -> Option<Value> {
    let mut v: Value = serde_json::from_slice(&std::fs::read(export_file(id)).ok()?).ok()?;
    let pid = v.as_object_mut()?.remove("pid").and_then(|p| p.as_u64()).unwrap_or(0);
    let running = matches!(v["state"].as_str(), Some("rendering" | "encoding"));
    if running && !std::path::Path::new(&format!("/proc/{pid}")).exists() {
        v["state"] = json!("failed");
        v["error"] = json!("the export was interrupted");
    }
    Some(v)
}

/// What an export says of itself.
fn told(j: &export::Job) -> Value {
    json!({
        "state": j.state,
        "progress": (j.progress * 100.0).round() / 100.0,
        "output": j.output,
        "error": j.error,
        "warnings": j.warnings,
        "pid": std::process::id(),
    })
}

/// The process's whole run; its exit code.
pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let r = match args[..] {
        ["export", id, preset] => export_now(id, preset),
        ["transcribe", id] => transcribe_now(id, None),
        ["transcribe", id, lang] => transcribe_now(id, Some(lang)),
        _ => Err("unknown job".into()),
    };
    match r {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: {e}");
            1
        }
    }
}

fn export_now(id: &str, preset: &str) -> Result<(), String> {
    let p = ops::load(&home(), id)?;
    let (tx, rx) = mpsc::channel();
    let e = export::start(home(), p, export::Preset::named(preset), move || {
        let _ = tx.send(());
    });
    // The channel ends with the export's thread.
    loop {
        note(id, &told(&e.job()));
        if rx.recv().is_err() {
            break;
        }
    }
    let j = e.job();
    note(id, &told(&j));
    j.error.map_or(Ok(()), Err)
}

fn transcribe_now(id: &str, lang: Option<&str>) -> Result<(), String> {
    let p = ops::load(&home(), id)?;
    let service = Settings::load(&services_file()).transcribe;
    service.check().map_err(|e| e.to_string())?;
    let (tx, rx) = mpsc::channel();
    for m in heard(&p.media) {
        let tx = tx.clone();
        transcribe::start(service.clone(), m.path.clone(), ops::voice_track(m), lang.map(String::from), move || {
            let _ = tx.send(());
        });
    }
    drop(tx);
    while rx.recv().is_ok() {
        lite_core::bus::send(APP, &format!("project {id}"));
    }
    Ok(())
}

/// The media with a sound of their own.
pub fn heard(media: &[lite_capture_core::editor::project::Media]) -> impl Iterator<Item = &lite_capture_core::editor::project::Media> {
    media.iter().filter(|m| m.info.audio_tracks > 0)
}
