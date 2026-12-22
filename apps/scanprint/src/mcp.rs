//! `lite-scanprint --mcp`: printers, the queue, printing and scanning for AI
//! clients, over MCP on stdin and stdout (docs/mcp.md). LiteAura's agent tools
//! with the same names, parameters and results.
//!
//! **This process never prints and never scans.** `print_file` and
//! `scan_document` check what they were given and hand it to the window,
//! which asks the user; only the click there does anything. Both are also
//! marked destructive, so a client asks before calling them.

use std::path::{Path, PathBuf};

use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_scanprint_core::printers::{self, Device};
use lite_scanprint_core::sane::{ModeKind, SourceKind};
use lite_scanprint_core::{doc, parse_pages, scan, Job, PrinterState};
use serde_json::{json, Value};

use crate::{home, load_book, load_jobs, APP};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Scan & Print");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

pub fn tools() -> Vec<Tool> {
    vec![
        Tool::new("printers_list", |_| {
            let list = load_book().list();
            let hint = if list.is_empty() { "No printer is added. The user can add one in Scan & Print (Devices)." } else { "" };
            Ok(json!({ "printers": list.iter().map(printer).collect::<Vec<_>>(), "hint": hint }))
        })
        .title("Printers")
        .description("The printers of this computer: state (ready, printing, paused), default, problems (media-empty, media-jam, door-open, marker-supply-low, offline), colour, two-sided, ink levels.")
        .aliases(&["list_printers", "printer_status"])
        .schema(json!({ "type": "object", "properties": {} }))
        .read_only(),
        Tool::new("print_jobs", jobs)
            .title("Print queue")
            .description("Jobs waiting or printing, with why they wait, then the last five finished.")
            .aliases(&["print_queue", "print_status"])
            .schema(json!({ "type": "object", "properties": { "finished": { "type": "boolean", "default": true } } }))
            .read_only(),
        Tool::new("print_file", print_file)
            .title("Print a file")
            .description("Ask the user to print a PDF, picture or text file from their home. Prints nothing itself: the print dialog opens with these choices and the user confirms.")
            .aliases(&["print_document", "print"])
            .schema(json!({ "type": "object", "properties": {
                "path": { "type": "string", "description": "In the home folder, such as Documents/Invoice.pdf" },
                "printer": { "type": "string", "description": "Name or label from printers_list, default the default printer" },
                "copies": { "type": "integer", "minimum": 1, "maximum": 99, "default": 1 },
                "pages": { "type": "string", "description": "Such as 1-3, 5" },
                "two_sided": { "type": "boolean" },
                "grey": { "type": "boolean" }
            }, "required": ["path"] }))
            .destructive(),
        Tool::new("scan_document", scan_document)
            .title("Scan a document")
            .description("Ask the user to scan what is on the scanner into Documents/Scans. Scans nothing itself: the user confirms in the app.")
            .aliases(&["scan", "scan_page"])
            .schema(json!({ "type": "object", "properties": {
                "scanner": { "type": "string", "description": "Its name, default the first one found" },
                "source": { "type": "string", "enum": ["glass", "feeder", "duplex"], "default": "glass" },
                "mode": { "type": "string", "enum": ["color", "gray", "bw"], "default": "color" },
                "resolution": { "type": "integer", "default": 300 },
                "format": { "type": "string", "enum": ["pdf", "jpeg", "png"], "default": "pdf" },
                "name": { "type": "string", "description": "The file's name" }
            } }))
            .destructive(),
    ]
}

fn problems(d: &Device) -> Vec<&String> {
    d.printer.reasons.iter().filter(|r| !matches!(r.as_str(), "none" | "paused" | "cups-waiting-for-job-completed")).collect()
}

fn printer(d: &Device) -> Value {
    let p = &d.printer;
    json!({
        "name": p.name,
        "label": d.label(),
        "state": match p.state {
            PrinterState::Idle => "ready",
            PrinterState::Printing => "printing",
            PrinterState::Stopped => "paused",
        },
        "default": p.is_default,
        "location": p.location,
        "model": p.make_model,
        "problems": problems(d),
        "color": p.color,
        "two_sided": p.duplex,
        "ink": p.markers.iter().map(|m| json!({ "name": m.name, "level_pct": m.level })).collect::<Vec<_>>(),
    })
}

fn jobs(a: &Value) -> Result<Value, ToolError> {
    let (book, mut own) = (load_book(), load_jobs());
    let row = |j: &Job| json!({ "id": j.id, "title": j.title, "printer": j.printer, "state": j.state, "reasons": j.reasons, "pages": j.pages });
    let active = printers::queue(&book, &mut own, false);
    let finished = if a.param_bool("finished").unwrap_or(true) { printers::queue(&book, &mut own, true) } else { Vec::new() };
    Ok(json!({ "active": active.iter().map(row).collect::<Vec<_>>(), "finished": finished.iter().take(5).map(row).collect::<Vec<_>>() }))
}

/// `path` (home-relative, `~/…` or absolute) as a regular file inside home.
pub fn resolve_file(home: &Path, path: &str) -> Result<PathBuf, &'static str> {
    let p = path.trim();
    if p.is_empty() {
        return Err("give the file's path");
    }
    let joined = match p.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        // An absolute path replaces home here.
        None => home.join(p),
    };
    let real = joined.canonicalize().map_err(|_| "no such file")?;
    let real_home = home.canonicalize().unwrap_or_else(|_| home.to_path_buf());
    if !real.starts_with(&real_home) {
        return Err("only files in the home folder can be printed");
    }
    if !real.is_file() {
        return Err("that is not a file");
    }
    Ok(real)
}

const NOTE: &str = "The user is asked in the app; say in one short sentence that they need to confirm.";

fn print_file(a: &Value) -> Result<Value, ToolError> {
    let file = resolve_file(&home(), &a.param_str("path").unwrap_or_default()).map_err(ToolError::new)?;
    if doc::kind(&file).is_none() {
        return Err(ToolError::new("only PDF files, pictures (JPEG, PNG) and text can be printed; other documents have to be exported as PDF first"));
    }
    let pages = a.param_str("pages").unwrap_or_default().trim().to_string();
    if parse_pages(&pages).is_err() {
        return Err(ToolError::new("pages must look like \"1-3, 5\""));
    }
    let list = load_book().list();
    if list.is_empty() {
        return Err(ToolError::new("no printer is added; the user can add one in Scan & Print"));
    }
    let want = a.param_str("printer").unwrap_or_default();
    let d = printers::pick(&list, &want).ok_or_else(|| ToolError::new(format!("no printer is called {want}; see printers_list")))?;
    let copies = a.param_u32("copies").unwrap_or(1).clamp(1, 99);
    let two_sided = a.param_bool("two_sided").unwrap_or(false) && d.printer.duplex;
    let grey = a.param_bool("grey").unwrap_or(false);
    ask("ask-print", json!({ "path": file, "printer": d.id(), "copies": copies, "pages": pages, "two_sided": two_sided, "grey": grey }))?;
    let shown = home().canonicalize().ok().and_then(|h| file.strip_prefix(h).ok().map(Path::to_path_buf)).unwrap_or_else(|| file.clone());
    Ok(json!({
        "pending": true,
        "note": NOTE,
        "path": shown,
        "title": file.file_name().map(|n| n.to_string_lossy().into_owned()),
        "printer": d.id(),
        "printer_label": d.label(),
        "copies": copies,
        "pages": pages,
        "two_sided": two_sided,
        "grey": grey,
        "problems": problems(d),
    }))
}

fn scan_document(a: &Value) -> Result<Value, ToolError> {
    let list = scan::list().map_err(|e| ToolError::new(e.message()))?;
    let want = a.param_str("scanner").unwrap_or_default().trim().to_lowercase();
    let s = list.iter().find(|s| want.is_empty() || s.name.to_lowercase().contains(&want)).ok_or_else(|| {
        ToolError::new(if list.is_empty() { "No scanner was found".to_string() } else { format!("no scanner is called {want}; there is {}", list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>().join(", ")) })
    })?;
    let word = |k: &str| a.param_str(k).unwrap_or_default().to_lowercase();
    let source = match word("source").as_str() {
        "feeder" | "adf" => SourceKind::Feeder,
        "duplex" => SourceKind::Duplex,
        _ => SourceKind::Flatbed,
    };
    let mode = match word("mode").as_str() {
        "gray" | "grey" => ModeKind::Gray,
        "bw" => ModeKind::Lineart,
        _ => ModeKind::Color,
    };
    let format = match word("format").as_str() {
        f @ ("jpeg" | "png") => f.to_string(),
        _ => "pdf".into(),
    };
    let dpi = a.param_u32("resolution").unwrap_or(300).clamp(50, 1200);
    let name: Option<String> = a.param_str("name").map(|n| n.chars().take(120).collect());
    ask("ask-scan", json!({ "device": s.device, "scanner_name": s.name, "source": source, "mode": mode, "resolution": dpi, "format": format, "name": name }))?;
    Ok(json!({ "pending": true, "note": NOTE, "scanner": s.name, "resolution": dpi, "format": format, "folder": "Documents/Scans" }))
}

/// Hands a request to the window, starting it: the user answers there.
fn ask(what: &str, v: Value) -> Result<(), ToolError> {
    let m = format!("{what} {v}");
    // The app's socket takes 8 KB.
    if m.len() > 8000 {
        return Err(ToolError::new("the path or the name is too long"));
    }
    lite_core::bus::send_or_start(APP, &m);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_must_be_in_home() {
        let home = std::env::temp_dir().join(format!("scanprint-tools-{}", std::process::id()));
        std::fs::create_dir_all(home.join("Documents")).unwrap();
        std::fs::write(home.join("Documents/a.pdf"), b"%PDF").unwrap();
        assert!(resolve_file(&home, "Documents/a.pdf").is_ok());
        assert!(resolve_file(&home, "~/Documents/a.pdf").is_ok());
        assert_eq!(resolve_file(&home, "Documents/../../../etc/passwd").unwrap_err(), "only files in the home folder can be printed");
        assert_eq!(resolve_file(&home, "/etc/hostname").unwrap_err(), "only files in the home folder can be printed");
        assert_eq!(resolve_file(&home, "Documents").unwrap_err(), "that is not a file");
        assert_eq!(resolve_file(&home, "nope.pdf").unwrap_err(), "no such file");
        let _ = std::fs::remove_dir_all(home);
    }
}
