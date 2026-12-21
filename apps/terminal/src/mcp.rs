//! `lite-terminal --mcp`: Terminal's tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md), with LiteAura's names, parameters and results.
//!
//! `terminal_exec` runs a command in the assistant's own shell (never one of
//! the window's): LiteAura's guard refuses what would destroy the system, and
//! the tool is marked destructive, so the chat asks the user before every run.
//! The other three drive the open window over its message socket.

use std::cell::RefCell;
use std::rc::Rc;

use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_terminal_core::exec::{self, AgentShell};
use lite_terminal_core::settings::{self, Settings};
use lite_terminal_core::{guard, tools};
use serde_json::{json, Value};

use crate::{data_dir, settings_path, APP};

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Terminal");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

/// Sends `msg` to the open window.
fn to_window(msg: String) -> Result<(), ToolError> {
    if lite_core::bus::send(APP, &msg) {
        Ok(())
    } else {
        Err(ToolError::new("The Terminal window is not open."))
    }
}

pub fn tools() -> Vec<Tool> {
    // One shell for the server's life; a new one starts in the folder the last ended in.
    let shell: Rc<RefCell<Option<AgentShell>>> = Rc::new(RefCell::new(None));
    vec![
        Tool::new("terminal_appearance", appearance)
            .description("Font size and colour palette of the Terminal window (remembered). No arguments: the current settings.")
            .aliases(&["terminal_font", "terminal_palette", "terminal_theme"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "font_size": { "type": ["number", "string"], "description": "8 to 32, or \"in\", \"out\", \"reset\" (13)" },
                    "palette": { "type": "string", "description": "theme (follows the desktop), classic-dark, classic-light, solarized-dark, solarized-light, dracula, gruvbox, nord" }
                }
            }))
            .idempotent(),
        Tool::new("terminal_exec", move |a: &Value| exec_tool(&shell, a))
            .description("Run a short non-interactive shell command in the assistant's own persistent shell (cd and variables carry over) and return its output. Not for editors, pagers or REPLs. Still running after ~10 s: the output so far, timed_out true.")
            .aliases(&["terminal", "terminal_run", "shell", "run_command"])
            .schema(json!({
                "type": "object",
                "properties": { "command": { "type": "string" } }
            }))
            .destructive(),
        Tool::new("terminal_find", find)
            .description("Highlight text in the focused pane's scrollback (the window's search bar); an empty query closes it.")
            .aliases(&["terminal_search", "terminal_find_in_scrollback"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "backwards": { "type": "boolean" },
                    "regex": { "type": "boolean" },
                    "case_sensitive": { "type": "boolean" }
                }
            })),
        Tool::new("terminal_pane", pane)
            .description("Split, close or move between panes of the window's current tab; each new pane runs its own shell.")
            .aliases(&["terminal_split"])
            .schema(json!({
                "type": "object",
                "properties": { "action": { "type": "string", "description": "split_right, split_down, close, focus_next, focus_previous" } }
            })),
    ]
}

fn exec_tool(shell: &RefCell<Option<AgentShell>>, a: &Value) -> Result<Value, ToolError> {
    let Some(command) = a.param_str_any(&["command", "cmd"]).map(|c| c.trim().to_string()).filter(|c| !c.is_empty()) else {
        return Err(ToolError::new("No command given: pass {\"command\": \"ls\"}."));
    };
    if let Some(reason) = guard::block_reason(&command) {
        return Err(ToolError::new(format!("Blocked: {reason}. Nothing ran; do not retry.")));
    }
    let mut slot = shell.borrow_mut();
    if !slot.as_mut().is_some_and(|s| s.alive()) {
        *slot = Some(AgentShell::start(Some(exec::state_file(&data_dir())))?);
    }
    let out = slot.as_mut().expect("shell").run(&command)?;
    Ok(json!({ "command": out.command, "output": out.output, "timed_out": out.timed_out }))
}

fn find(a: &Value) -> Result<Value, ToolError> {
    let query: String = a.param_str_any(&["query", "text"]).unwrap_or_default().chars().take(500).collect();
    let v = json!({
        "query": query,
        "backwards": a.param_bool("backwards").unwrap_or(false),
        "regex": a.param_bool("regex").unwrap_or(false),
        "case_sensitive": a.param_bool("case_sensitive").unwrap_or(false),
    });
    to_window(format!("find {v}"))?;
    Ok(v)
}

fn pane(a: &Value) -> Result<Value, ToolError> {
    let raw = a.param_str_any(&["action", "direction"]).ok_or_else(|| ToolError::new("action required"))?;
    let action = tools::pane_action(&raw).ok_or_else(|| ToolError::new(format!("action must be one of {}", tools::PANE_ACTIONS.join(", "))))?;
    let v = json!({ "action": action });
    to_window(format!("pane {v}"))?;
    Ok(v)
}

fn appearance(a: &Value) -> Result<Value, ToolError> {
    let path = settings_path();
    let current = Settings::load(&path);
    let font = match a.get("font_size").or_else(|| a.get("size")) {
        Some(v) if !v.is_null() => Some(settings::resolve_font(current.font_size, v).ok_or_else(|| ToolError::new("font_size must be a number or \"in\", \"out\", \"reset\""))?),
        _ => None,
    };
    let palette = match a.param_str_any(&["palette", "theme"]) {
        Some(name) => Some(settings::palette_name(&name).ok_or_else(|| ToolError::new(format!("unknown palette; use one of {}", settings::PALETTES.join(", "))))?),
        None => None,
    };
    let next = if font.is_some() || palette.is_some() {
        let s = Settings::update(&path, font, palette);
        lite_core::bus::send(APP, "refresh");
        s
    } else {
        current
    };
    Ok(json!({ "font_size": next.font_size, "palette": next.palette, "palettes": settings::PALETTES }))
}
