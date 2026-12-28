//! `lite-store --mcp`: the Store's tools for AI clients, over MCP on stdin and
//! stdout (docs/mcp.md). Searching and reading are read-only; installing,
//! removing and updating change the system, so the chat asks the user first
//! (they are not marked read-only), and polkit asks the password as for the
//! window. The running window is told to read the system's state again.

use lite_mcp::{Args, ServerInfo, Tool, ToolError};
use lite_store_core::backend::{self, Backend};
use lite_store_core::index::{Index, CATEGORIES};
use lite_store_core::tiers::{Fit, Machine};
use lite_ui::pinned;
use serde_json::{json, Value};

use crate::worker;
use crate::APP;

const INSTRUCTIONS: &str = include_str!("../mcp/instructions.md");

pub fn run() -> i32 {
    let info = ServerInfo::new(APP, env!("CARGO_PKG_VERSION")).title("Store");
    match lite_mcp::serve_stdio(&info, INSTRUCTIONS.trim(), tools()) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{APP}: mcp: {e}");
            1
        }
    }
}

fn pins(a: &Value) -> Result<Value, ToolError> {
    lite_ui::i18n::load(APP, include_str!("../i18n/en.json"));
    pinned::tool(APP, a, &crate::tag_groups(None), true).map_err(ToolError::new)
}

pub fn tools() -> Vec<Tool> {
    let package = json!({ "type": "object", "properties": { "package": { "type": "string", "description": "Package name (from store_search)." } }, "required": ["package"] });
    vec![
        Tool::new("store_search", search)
            .title("Search apps")
            .description("Find apps to install by words. Returns package, name, summary, installed, fits (false: too heavy for this computer).")
            .aliases(&["search_apps", "find_app"])
            .schema(json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 50, "default": 10 }
                },
                "required": ["query"]
            }))
            .read_only(),
        Tool::new("store_app", app)
            .title("App details")
            .description("One app: description, version, download size, installed version, update, license, website.")
            .aliases(&["app_details"])
            .schema(package.clone())
            .read_only(),
        Tool::new("store_pins", pins).title("Pinned tags").description(pinned::TOOL_ABOUT).schema(pinned::tool_schema()),
        Tool::new("store_updates", updates).title("Updates").description("Packages with an update waiting: package, from, to.").read_only(),
        Tool::new("store_install", install).title("Install an app").description("Install a package. The user confirms and may be asked the password.").aliases(&["install_app"]).schema(package.clone()).destructive(),
        Tool::new("store_remove", remove).title("Remove an app").description("Remove an installed package. Its users' files stay.").aliases(&["uninstall_app"]).schema(package).destructive(),
        Tool::new("store_update", update)
            .title("Update")
            .description("Update the given packages, or everything when none is given.")
            .schema(json!({ "type": "object", "properties": { "packages": { "type": "array", "items": { "type": "string" } } } }))
            .destructive(),
    ]
}

fn index() -> Index {
    let root = worker::root();
    let sources = lite_store_core::all_sources(&root);
    Index::open(&sources, &root, &lite_store_core::cache_dir(), &worker::lang()).0
}

fn tell_window() {
    lite_core::bus::send(APP, "reload");
}

fn search(a: &Value) -> Result<Value, ToolError> {
    let q = a.param_str("query").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| ToolError::new("query required"))?;
    let limit = a.param_u32("limit").unwrap_or(10).clamp(1, 50) as usize;
    let ix = index();
    let mut b = backend::detect();
    let installed = b.installed().unwrap_or_default();
    let machine = Machine::probe();
    if ix.has_catalog || !ix.entries.is_empty() {
        let hits: Vec<Value> = ix
            .search(&q, limit)
            .into_iter()
            .map(|i| {
                let e = &ix.entries[i];
                json!({ "package": e.pkgname, "name": e.name, "summary": e.summary, "installed": installed.contains_key(&e.pkgname), "fits": machine.fit(e) != Fit::TooWeak })
            })
            .collect();
        if !hits.is_empty() || ix.has_catalog {
            return Ok(json!({ "results": hits }));
        }
    }
    let found = b.search(&q).map_err(|e| ToolError::new(e.message))?;
    let hits: Vec<Value> = found.into_iter().take(limit).map(|p| json!({ "package": p.name, "name": p.name, "summary": p.summary, "installed": p.installed })).collect();
    Ok(json!({ "results": hits, "note": "no app catalogue on this system: plain package search" }))
}

fn app(a: &Value) -> Result<Value, ToolError> {
    let name = a.param_str("package").filter(|s| !s.is_empty()).ok_or_else(|| ToolError::new("package required"))?;
    let ix = index();
    let mut b = backend::detect();
    let installed = b.installed().unwrap_or_default();
    let pkg = b.details(std::slice::from_ref(&name)).ok().and_then(|v| v.into_iter().find(|p| p.name == name));
    let update = b.updates().unwrap_or_default().into_iter().find(|u| u.name == name).map(|u| u.to);
    let mut out = json!({ "package": name, "installed": installed.get(&name), "update": update });
    if let Some(p) = &pkg {
        out["version"] = json!(p.version);
        out["download_size"] = json!(p.size);
        out["installed_size"] = json!(p.installed_size);
        out["license"] = json!(p.license);
        out["website"] = json!(p.url);
        out["summary"] = json!(p.summary);
        out["description"] = json!(p.description.chars().take(1500).collect::<String>());
    }
    if let Some(i) = ix.by_pkg(&name) {
        let e = &ix.entries[i];
        out["name"] = json!(e.name);
        out["summary"] = json!(e.summary);
        out["fits"] = json!(Machine::probe().fit(e) != Fit::TooWeak);
        let cats: Vec<&str> = CATEGORIES.iter().enumerate().filter(|(k, _)| e.cats & (1 << k) != 0).map(|(_, (id, _))| *id).collect();
        out["categories"] = json!(cats);
        if let Some(d) = ix.detail(i) {
            out["description"] = json!(d.description.chars().take(1500).collect::<String>());
            if !d.license.is_empty() {
                out["license"] = json!(d.license);
            }
            if !d.homepage.is_empty() {
                out["website"] = json!(d.homepage);
            }
        }
    } else if pkg.is_none() {
        return Err(ToolError::new(format!("no package named {name}")));
    }
    Ok(out)
}

fn updates(_: &Value) -> Result<Value, ToolError> {
    let mut b = backend::detect();
    let u = b.updates().map_err(|e| ToolError::new(e.message))?;
    Ok(json!({ "updates": u.iter().map(|u| json!({ "package": u.name, "from": u.from, "to": u.to })).collect::<Vec<_>>() }))
}

fn change(names: Vec<String>, f: impl FnOnce(&mut dyn Backend, &[String]) -> Result<(), backend::OpError>) -> Result<Value, ToolError> {
    let mut b = backend::detect();
    let r = f(b.as_mut(), &names);
    tell_window();
    match r {
        Ok(()) => Ok(json!({ "ok": true, "packages": names })),
        Err(e) if e.cancelled => Err(ToolError::new("cancelled or not authorized")),
        Err(e) => Err(ToolError::new(e.message)),
    }
}

fn one(a: &Value) -> Result<Vec<String>, ToolError> {
    let n = a.param_str("package").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).ok_or_else(|| ToolError::new("package required"))?;
    if n.contains(char::is_whitespace) {
        return Err(ToolError::new("one package name"));
    }
    Ok(vec![n])
}

fn install(a: &Value) -> Result<Value, ToolError> {
    change(one(a)?, |b, n| b.install(n, &mut |_| true))
}

fn remove(a: &Value) -> Result<Value, ToolError> {
    change(one(a)?, |b, n| b.remove(n, &mut |_| true))
}

fn update(a: &Value) -> Result<Value, ToolError> {
    change(a.param_str_list("packages").unwrap_or_default(), |b, n| b.update(n, &mut |_| true))
}
