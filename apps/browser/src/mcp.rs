//! `lite-browser --mcp`: Browser's tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md).
//!
//! Set up by scripts/port-plugin.py from LiteAura's agent tools; never
//! overwritten. Port each tool: the same name, parameters and result JSON, on
//! the core and the files the window uses; a real JSON Schema; read_only(),
//! destructive() (deletes, LiteAura's approval-gated tools) or idempotent();
//! refresh() after a change. PORTING.md ticks each tool off.

use lite_mcp::{ServerInfo, Tool, ToolError};
use serde_json::{json, Value};

const APP: &str = "lite-browser";
const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

/// Serves until stdin closes; the process exit code.
pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Browser");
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
        Tool::new("browser_find", find)
            .description("Highlight text in the page open in the Browser window (the window's find bar, with match count and next/previous). An empty query closes the find bar. To read a page's text yourself use browser_read.")
            .aliases(&["find_in_page", "browser_find_in_page"])
            .idempotent()
            .schema(json!({ "type": "object", "properties": {
                "query": { "type": "string", "description": "The text to find; empty closes the find bar." },
                "backwards": { "type": "boolean", "description": "Go to the previous match instead of the next." }
            }, "required": ["query"] })),
        Tool::new("browser_open", open)
            .description("Open a page in the Browser window. Accepts a full URL or a search phrase (\"rust webview\" searches instead).")
            .aliases(&["open_browser", "browse", "browser_goto"])
            .open_world()
            .schema(json!({ "type": "object", "properties": {
                "url": { "type": "string", "description": "A URL, a host name or a search phrase." }
            }, "required": ["url"] })),
        Tool::new("browser_print", print)
            .description("Print the page open in the Browser window to a PDF in the Downloads folder.")
            .aliases(&["print_page", "browser_save_pdf"])
            .schema(json!({ "type": "object", "properties": {} })),
        Tool::new("browser_read", read)
            .description("Fetch a page and return its readable text, without showing it. Use this when you need the page's contents to answer a question. Pages drawn entirely by JavaScript yield little text.")
            .aliases(&["read_page", "browser_extract"])
            .read_only()
            .open_world()
            .schema(json!({ "type": "object", "properties": {
                "url": { "type": "string", "description": "A URL or a search phrase." },
                "query": { "type": "string", "description": "Accepted when url is absent." },
                "max_chars": { "type": "integer", "description": "Truncation cap, 1 to 100000 (default 20000)." }
            } })),
        Tool::new("browser_search", search)
            .description("Search the web in the Browser window, with the configured SearXNG instance when SEARXNG_URL is set, otherwise the user's chosen engine (DuckDuckGo by default). Prefer this over browser_open when the user asks to look something up.")
            .aliases(&["search_in_browser", "browse_search"])
            .open_world()
            .schema(json!({ "type": "object", "properties": {
                "query": { "type": "string", "description": "The words to search for." }
            }, "required": ["query"] })),
        Tool::new("browser_zoom", zoom)
            .description("Make the page in the Browser window bigger or smaller; the level is remembered per site. Without host it zooms the active tab's site; with host it stores that site's level.")
            .aliases(&["zoom_page", "browser_page_zoom"])
            .idempotent()
            .schema(json!({ "type": "object", "properties": {
                "level": { "type": ["string", "number"], "description": "\"in\", \"out\", \"reset\", a percent (25 to 500) or a factor up to 5." },
                "host": { "type": "string", "description": "A site to store the level for, like example.com." }
            }, "required": ["level"] })),
    ]
}

fn str_arg<'a>(args: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| args.get(*k).and_then(Value::as_str)).map(str::trim)
}

/// The URL a typed line means: the address bar's rule.
fn resolve(input: &str) -> String {
    let searxng = std::env::var("SEARXNG_URL").ok();
    let engine = engine();
    lite_browser_core::target::normalize_input(input).into_url(searxng.as_deref(), &engine)
}

fn engine() -> String {
    let ctx = crate::open_store();
    lite_browser_core::settings::get(&ctx, lite_browser_core::USER).search_engine
}

/// Sends a command to the running window.
fn to_window(msg: &str) -> Result<(), ToolError> {
    if lite_core::bus::send(APP, msg) {
        Ok(())
    } else {
        Err(ToolError::new("the Browser window is not open"))
    }
}

fn open(args: &Value) -> Result<Value, ToolError> {
    let input = str_arg(args, &["url", "query"]).filter(|s| !s.is_empty()).ok_or_else(|| ToolError::new("url required"))?;
    let url = resolve(input);
    lite_core::bus::send_or_start(APP, &format!("open {url}"));
    Ok(json!({ "url": url }))
}

fn search(args: &Value) -> Result<Value, ToolError> {
    let q = str_arg(args, &["query", "q"]).filter(|s| !s.is_empty()).ok_or_else(|| ToolError::new("query required"))?;
    let searxng = std::env::var("SEARXNG_URL").ok();
    let url = lite_browser_core::target::Target::Search(q.to_string()).into_url(searxng.as_deref(), &engine());
    lite_core::bus::send_or_start(APP, &format!("open {url}"));
    Ok(json!({ "query": q, "url": url }))
}

fn read(args: &Value) -> Result<Value, ToolError> {
    let input = str_arg(args, &["url", "query"]).filter(|s| !s.is_empty()).ok_or_else(|| ToolError::new("url required"))?;
    let max = args.get("max_chars").and_then(Value::as_u64).unwrap_or(20_000).clamp(1, 100_000) as usize;
    let url = resolve(input);
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| ToolError::new(e.to_string()))?;
    let text = rt.block_on(lite_browser_core::fetch::text(&url)).map_err(|e| ToolError::new(e.to_string()))?;
    let chars = text.chars().count();
    let truncated = chars > max;
    let text: String = if truncated { text.chars().take(max).collect() } else { text };
    Ok(json!({ "url": url, "text": text, "chars": chars.min(max), "truncated": truncated }))
}

fn find(args: &Value) -> Result<Value, ToolError> {
    let q = str_arg(args, &["query"]).unwrap_or("");
    let back = args.get("backwards").and_then(Value::as_bool).unwrap_or(false);
    to_window(&format!("find{} {q}", if back { "-back" } else { "" }))?;
    Ok(json!({ "query": q, "backwards": back }))
}

fn print(_: &Value) -> Result<Value, ToolError> {
    to_window("print")?;
    Ok(json!({}))
}

/// "in", "out", "reset", or a percent (a factor when 5 or less), clamped.
fn parse_level(v: &Value) -> Result<String, ToolError> {
    if let Some(s) = v.as_str() {
        let s = s.trim().trim_end_matches('%');
        if matches!(s, "in" | "out" | "reset") {
            return Ok(s.to_string());
        }
        if let Ok(n) = s.parse::<f64>() {
            return parse_level(&json!(n));
        }
    }
    if let Some(n) = v.as_f64() {
        let pct = if n <= 5.0 { n * 100.0 } else { n };
        return Ok(lite_browser_core::zoom::clamp(pct.round() as i64).to_string());
    }
    Err(ToolError::new("level must be in, out, reset or a number"))
}

fn zoom(args: &Value) -> Result<Value, ToolError> {
    let level = parse_level(args.get("level").ok_or_else(|| ToolError::new("level required"))?)?;
    if let Some(host) = str_arg(args, &["host"]).filter(|s| !s.is_empty()) {
        let key = lite_browser_core::zoom::host_key(host).ok_or_else(|| ToolError::new("host is not a site"))?;
        let ctx = crate::open_store();
        let now = lite_browser_core::zoom::get(&ctx, lite_browser_core::USER, &key);
        let want = match level.as_str() {
            "in" => lite_browser_core::zoom::step(now, 1),
            "out" => lite_browser_core::zoom::step(now, -1),
            "reset" => 100,
            n => n.parse().unwrap_or(100),
        };
        let z = lite_browser_core::zoom::set(&ctx, lite_browser_core::USER, &key, want);
        lite_core::bus::send(APP, "zoom-refresh");
        return Ok(json!({ "level": level, "host": key, "zoom": z }));
    }
    to_window(&format!("zoom {level}"))?;
    Ok(json!({ "level": level }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_levels_read_like_liteaura() {
        assert_eq!(parse_level(&json!(1.5)).unwrap(), "150");
        assert_eq!(parse_level(&json!("120%")).unwrap(), "120");
        assert_eq!(parse_level(&json!(900)).unwrap(), "500");
        assert_eq!(parse_level(&json!("in")).unwrap(), "in");
        assert!(parse_level(&json!("huge")).is_err());
    }
}
