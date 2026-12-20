//! `lite-calculator --mcp`: the Calculator's tools for AI clients, over MCP on
//! stdin and stdout (docs/mcp.md). Ported from LiteAura's calculator agent
//! tools (`plugins/calculator/src/tools`): same names, parameters and results.
//! The history is the window's `history.json`; after a change the running
//! window is told to read it again.

use lite_calculator_core::eval::{evaluate, format_number};
use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use serde_json::{json, Value};

use crate::history::History;
use crate::APP;

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Calculator");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

fn refresh_window() {
    lite_core::bus::send(APP, "refresh");
}

pub fn tools() -> Vec<Tool> {
    vec![
        Tool::new("calculator_eval", eval)
            .title("Calculate")
            .description("Evaluate a math expression and save it to the history. Returns result (number) and result_text.")
            .aliases(&["calculate", "compute", "evaluate"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "expression": {
                        "type": "string",
                        "description": "One expression. + - * / ^ ! ( ); trailing % is a percentage (50+10% = 55), between numbers the remainder; 2pi and 3(4+1) multiply. Functions: sin cos tan (radians), sind cosd tand (degrees), asin acos atan (+d for degrees), sinh cosh tanh asinh acosh atanh, sqrt cbrt ln log log2 exp abs floor ceil round trunc sign deg rad fact, atan2 pow mod hypot, log(base,x). Constants: pi e tau phi."
                    }
                },
                "required": ["expression"]
            })),
        Tool::new("calculator_history", history)
            .title("Calculation history")
            .description("Recent calculations, newest first: expression, result, at (UTC).")
            .aliases(&["calculation_history", "calc_history"])
            .schema(json!({
                "type": "object",
                "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 100, "default": 20 } }
            }))
            .read_only(),
        Tool::new("calculator_clear_history", clear_history)
            .title("Clear calculation history")
            .description("Delete every saved calculation.")
            .aliases(&["clear_calculator_history", "clear_calc_history"])
            .destructive()
            .idempotent(),
    ]
}

fn eval(a: &Value) -> Result<Value, ToolError> {
    let expression = a
        .param_str("expression")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| ToolError::new("expression required"))?;
    let result = evaluate(&expression)?;
    let result_text = format_number(result);
    History::load().push(&expression, &result_text);
    refresh_window();
    Ok(json!({ "expression": expression, "result": result, "result_text": result_text }))
}

fn history(a: &Value) -> Result<Value, ToolError> {
    let limit = a.param_u32("limit").unwrap_or(20).clamp(1, 100) as usize;
    let items: Vec<Value> = History::load().items.iter().take(limit).map(|e| json!({ "expression": e.expression, "result": e.result, "at": e.at })).collect();
    Ok(json!({ "count": items.len(), "history": items }))
}

fn clear_history(_: &Value) -> Result<Value, ToolError> {
    History::load().clear();
    refresh_window();
    Ok(json!({ "cleared": true }))
}
