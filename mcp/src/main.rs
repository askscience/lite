//! `lite-mcp`: look at and call the MCP servers of the installed Lite apps.
//!
//! ```sh
//! lite-mcp apps                         # apps with a server: summary, tools, cache state
//! lite-mcp tools lite-notes             # the full tools/list of one app (JSON)
//! lite-mcp call lite-notes notes_list '{"limit":5}'
//! lite-mcp size                         # characters each app costs a model in full
//! ```
//!
//! `lite-mcp test-server` is a small server used by this crate's tests.

use std::time::Duration;

use lite_mcp::{catalog, Args, Client, ServerInfo, Tool, ToolError};
use serde_json::{json, Value};

const TIMEOUT: Duration = Duration::from_secs(10);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let code = match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        ["apps"] => apps(),
        ["tools", app] => tools(app),
        ["call", app, tool] => call(app, tool, "{}"),
        ["call", app, tool, json] => call(app, tool, json),
        ["size"] => size(),
        ["test-server"] => test_server(),
        _ => {
            eprintln!("usage: lite-mcp apps | tools <app> | call <app> <tool> [json] | size");
            2
        }
    };
    std::process::exit(code);
}

fn lang() -> String {
    std::env::var("LITE_LANG").ok().filter(|l| !l.is_empty()).unwrap_or_default()
}

fn find(app: &str) -> Option<catalog::AppEntry> {
    let found = catalog::discover(&lang()).into_iter().find(|e| e.id == app || e.id == format!("lite-{app}"));
    if found.is_none() {
        eprintln!("lite-mcp: no app {app} with X-Lite-MCP");
    }
    found
}

fn apps() -> i32 {
    for e in catalog::discover(&lang()) {
        let cached = e.cached();
        let state = if cached.is_some() { "cached" } else { "not cached" };
        println!("{}  {}  ({state})", e.id, e.summary);
        println!("    {}", e.command().join(" "));
        if let Some(d) = cached {
            println!("    {}", d.tool_names().join(", "));
        }
    }
    0
}

fn tools(app: &str) -> i32 {
    let Some(e) = find(app) else { return 1 };
    match e.describe(TIMEOUT) {
        Ok(d) => {
            let v = json!({ "initialize": d.init, "tools": d.tools.iter().map(|t| &t.raw).collect::<Vec<_>>() });
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            0
        }
        Err(err) => {
            eprintln!("lite-mcp: {app}: {err}");
            1
        }
    }
}

fn call(app: &str, tool: &str, args: &str) -> i32 {
    let Some(e) = find(app) else { return 1 };
    let args: Value = match serde_json::from_str(args) {
        Ok(v) => v,
        Err(err) => {
            eprintln!("lite-mcp: arguments: {err}");
            return 2;
        }
    };
    let r = Client::spawn(&e.command(), TIMEOUT).and_then(|mut c| c.call(tool, args, Duration::from_secs(120)));
    match r {
        Ok(r) => {
            match &r.structured {
                Some(s) => println!("{}", serde_json::to_string_pretty(s).unwrap_or_default()),
                None => println!("{}", r.text()),
            }
            i32::from(r.is_error)
        }
        Err(err) => {
            eprintln!("lite-mcp: {app}: {err}");
            1
        }
    }
}

fn size() -> i32 {
    for e in catalog::discover("") {
        match e.describe(TIMEOUT) {
            Ok(d) => {
                let index = e.summary.chars().count() + d.tool_names().iter().map(|n| n.len() + 2).sum::<usize>();
                let ins = d.instructions().chars().count();
                let full = d.full_chars();
                println!("{:16} tools {:2}  index {:5} chars (~{} tokens)  instructions {:5}  full {:6} chars (~{} tokens)", e.id, d.tools.len(), index, index / 4, ins, full, full / 4);
            }
            Err(err) => println!("{:16} {err}", e.id),
        }
    }
    0
}

/// A server for tests: `echo`, `sleep`, `fail`, `exit` and, with
/// `LITE_MCP_TEST_TOOLS=n`, n more tools, listed `LITE_MCP_TEST_PAGE` per page.
fn test_server() -> i32 {
    let env_num = |k: &str, d: usize| std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d);
    if std::env::var_os("LITE_MCP_TEST_NOISE").is_some() {
        println!("not json: a stray print");
    }
    let mut tools = vec![
        Tool::new("echo", |a| Ok(json!({ "text": a.require_str("text")? })))
            .title("Echo")
            .description("Returns the text.")
            .schema(json!({ "type": "object", "properties": { "text": { "type": "string" } }, "required": ["text"] }))
            .read_only(),
        Tool::new("sleep", |a| {
            std::thread::sleep(Duration::from_millis(a.param_u32("ms").unwrap_or(0) as u64));
            Ok(json!({ "slept": true }))
        })
        .schema(json!({ "type": "object", "properties": { "ms": { "type": "integer" } } })),
        Tool::new("fail", |_| Err(ToolError::new("failed on purpose"))),
        Tool::new("exit", |_| std::process::exit(3)),
    ];
    for i in 0..env_num("LITE_MCP_TEST_TOOLS", 0) {
        tools.push(Tool::new(format!("extra_{i}"), |_| Ok(json!({}))));
    }
    let mut server = lite_mcp::server::Server::new(ServerInfo::new("lite-mcp-test", env!("CARGO_PKG_VERSION")), "A test server.", tools);
    server.page_size = env_num("LITE_MCP_TEST_PAGE", 100);
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    match server.serve(stdin.lock(), stdout.lock()) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}
