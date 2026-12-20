//! What the model can call: every installed app's MCP tools (read from the
//! lite-mcp catalog cache, no server started) and the chat's own tools.
//!
//! Token-lean, like LiteAura's index mode: the system prompt carries only an
//! index (one line per app: what it is for and its tool names). The full
//! schemas of an app go into the request's `tools` once the model uses the app
//! (`use_app`, or a first call of one of its tools), together with the app's
//! instructions as that call's result.

use std::collections::HashMap;

use lite_mcp::catalog::AppEntry;
use lite_mcp::{Described, ToolInfo};
use serde_json::{json, Value};

/// The chat's own tools.
pub const USE_APP: &str = "use_app";
pub const ASK_USER: &str = "ask_user";
pub const PLAN_PROPOSE: &str = "plan_propose";
pub const CHOOSE: &str = "choose";
pub const BUILTINS: [&str; 4] = [USE_APP, ASK_USER, PLAN_PROPOSE, CHOOSE];

/// One installed app with its tools.
#[derive(Clone, Debug)]
pub struct App {
    /// `lite-notes`.
    pub id: String,
    /// English name for the model, `Notes`.
    pub name: String,
    /// The name in the user's language, for the cards.
    pub label: String,
    pub summary: String,
    /// The icon catalog name (`apps/notes`).
    pub icon: String,
    pub desc: Described,
}

#[derive(Default)]
pub struct Toolbox {
    pub apps: Vec<App>,
    by_tool: HashMap<String, usize>,
}

/// The icon of a desktop entry: its `X-Lite-Icon`, else `apps/<name>`.
fn entry_icon(e: &AppEntry) -> String {
    if let Ok(s) = std::fs::read_to_string(&e.desktop) {
        if let Some(v) = s.lines().find_map(|l| l.strip_prefix("X-Lite-Icon=")) {
            return v.trim().to_string();
        }
    }
    format!("apps/{}", e.id.trim_start_matches("lite-"))
}

impl Toolbox {
    /// The apps of `entries` (English, for the model) with their cached
    /// descriptions; `labels` gives each id's name in the user's language. An
    /// app whose cache is missing or stale is described now (its server starts
    /// once); one that fails is left out.
    pub fn load(entries: &[AppEntry], labels: &HashMap<String, String>) -> Toolbox {
        let mut tb = Toolbox::default();
        for e in entries {
            let desc = match e.cached() {
                Some(d) => d,
                None => match e.describe(lite_mcp::pool::DEFAULT_START_TIMEOUT) {
                    Ok(d) => d,
                    Err(err) => {
                        eprintln!("lite-chat: {}: {err}", e.id);
                        continue;
                    }
                },
            };
            tb.push(App {
                id: e.id.clone(),
                name: e.name.clone(),
                label: labels.get(&e.id).cloned().unwrap_or_else(|| e.name.clone()),
                summary: e.summary.clone(),
                icon: entry_icon(e),
                desc,
            });
        }
        tb
    }

    pub fn push(&mut self, app: App) {
        let i = self.apps.len();
        for t in &app.desc.tools {
            self.by_tool.entry(t.name.clone()).or_insert(i);
        }
        self.apps.push(app);
    }

    /// The app a tool belongs to.
    pub fn app_of(&self, tool: &str) -> Option<&App> {
        self.by_tool.get(tool).map(|&i| &self.apps[i])
    }

    pub fn tool(&self, name: &str) -> Option<(&App, &ToolInfo)> {
        let app = self.app_of(name)?;
        Some((app, app.desc.tool(name)?))
    }

    /// An app by its id, its id without `lite-`, or its name.
    pub fn app(&self, key: &str) -> Option<&App> {
        let k = key.trim().to_ascii_lowercase();
        let k = k.trim_start_matches("lite-");
        self.apps.iter().find(|a| a.id.trim_start_matches("lite-") == k || a.name.to_ascii_lowercase() == k)
    }

    /// Every name the model may call.
    pub fn names(&self) -> Vec<String> {
        let mut v: Vec<String> = BUILTINS.iter().map(|s| s.to_string()).collect();
        for a in &self.apps {
            v.extend(a.desc.tools.iter().map(|t| t.name.clone()));
        }
        v
    }

    /// The index for the system prompt: one line per app, in a stable order.
    pub fn index(&self) -> String {
        let mut apps: Vec<&App> = self.apps.iter().collect();
        apps.sort_by(|a, b| a.id.cmp(&b.id));
        let mut out = String::new();
        for a in apps {
            let names: Vec<&str> = a.desc.tool_names();
            out.push_str(&format!("- {} ({}): {} Tools: {}\n", a.id, a.name, a.summary.trim_end_matches('.').to_string() + ".", names.join(", ")));
        }
        out
    }

    /// The `tools` of a request: the chat's own, then the full schemas of the
    /// apps in `loaded`, in the order they were loaded (so a cached prompt only
    /// grows at its end).
    pub fn schemas(&self, loaded: &[String]) -> Vec<Value> {
        let mut out = builtin_schemas(self);
        for id in loaded {
            let Some(app) = self.apps.iter().find(|a| &a.id == id) else { continue };
            for t in &app.desc.tools {
                out.push(json!({
                    "type": "function",
                    "function": { "name": t.name, "description": t.description, "parameters": t.input_schema },
                }));
            }
        }
        out
    }

    /// What `use_app` answers: the app's instructions (its skill).
    pub fn app_doc(&self, app: &App) -> String {
        let names = app.desc.tool_names().join(", ");
        format!("{} ({}) is ready. Its tools are now available: {names}.\n\n{}", app.name, app.id, app.desc.instructions().trim())
    }

    /// One line on how to call `tool`, from its schema: `notes_create(body:
    /// string, title?: string, ...)`, required parameters first.
    pub fn usage(&self, tool: &str) -> Option<String> {
        if let Some(s) = builtin_usage(tool) {
            return Some(s.to_string());
        }
        let (_, t) = self.tool(tool)?;
        Some(usage_line(&t.name, &t.input_schema))
    }
}

pub fn usage_line(name: &str, schema: &Value) -> String {
    let required: Vec<&str> = schema.get("required").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    let mut parts: Vec<String> = Vec::new();
    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        let mut keys: Vec<&String> = props.keys().collect();
        keys.sort_by_key(|k| (!required.contains(&k.as_str()), k.to_string()));
        for k in keys {
            let p = &props[k];
            let ty = match p.get("enum").and_then(Value::as_array) {
                Some(e) => e.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("|"),
                None => p.get("type").and_then(Value::as_str).unwrap_or("any").to_string(),
            };
            let opt = if required.contains(&k.as_str()) { "" } else { "?" };
            parts.push(format!("{k}{opt}: {ty}"));
        }
    }
    let line = format!("{name}({})", parts.join(", "));
    if line.chars().count() > 400 {
        format!("{}…", line.chars().take(399).collect::<String>())
    } else {
        line
    }
}

fn builtin_usage(tool: &str) -> Option<&'static str> {
    Some(match tool {
        USE_APP => "use_app(app: string, an id from the index such as lite-notes)",
        ASK_USER => "ask_user(question: string, options?: array of strings, allow_text?: boolean, secret?: boolean)",
        PLAN_PROPOSE => "plan_propose(steps: array of strings, title?: string, text?: string)",
        CHOOSE => "choose(question: string, options: array of {label: string, hint?: string, available?: boolean})",
        _ => return None,
    })
}

fn builtin_schemas(tb: &Toolbox) -> Vec<Value> {
    let mut ids: Vec<&str> = tb.apps.iter().map(|a| a.id.as_str()).collect();
    ids.sort_unstable();
    vec![
        json!({"type": "function", "function": {
            "name": USE_APP,
            "description": "Load an app from the index before using it the first time in this chat: returns its rules and makes its tools callable.",
            "parameters": {"type": "object", "properties": {"app": {"type": "string", "enum": ids}}, "required": ["app"]}
        }}),
        json!({"type": "function", "function": {
            "name": ASK_USER,
            "description": "Ask the user a question you need answered to go on; shown as a card. Give options when there are few likely answers.",
            "parameters": {"type": "object", "properties": {
                "question": {"type": "string"},
                "options": {"type": "array", "items": {"type": "string"}},
                "allow_text": {"type": "boolean", "description": "a free answer too (default true)"},
                "secret": {"type": "boolean", "description": "a password: never shown back"}
            }, "required": ["question"]}
        }}),
        json!({"type": "function", "function": {
            "name": PLAN_PROPOSE,
            "description": "Propose a plan before long or risky multi-step work; the user approves, asks for changes or cancels.",
            "parameters": {"type": "object", "properties": {
                "title": {"type": "string"},
                "text": {"type": "string"},
                "steps": {"type": "array", "items": {"type": "string"}}
            }, "required": ["steps"]}
        }}),
        json!({"type": "function", "function": {
            "name": CHOOSE,
            "description": "Let the user pick one of a few alternatives.",
            "parameters": {"type": "object", "properties": {
                "question": {"type": "string"},
                "options": {"type": "array", "items": {"type": "object", "properties": {
                    "label": {"type": "string"}, "hint": {"type": "string"}, "available": {"type": "boolean"}
                }, "required": ["label"]}}
            }, "required": ["question", "options"]}
        }}),
    ]
}

/// The `n` names closest to `name`: shared words first, then fewest edits
/// (LiteAura's `tool_hints::closest`).
pub fn closest(name: &str, names: &[String], n: usize) -> Vec<String> {
    let name = name.to_ascii_lowercase();
    let words: Vec<&str> = name.split(['_', '.', '-', ':']).filter(|w| w.len() > 2).collect();
    let mut scored: Vec<(usize, usize, &String)> = names
        .iter()
        .filter(|c| c.to_ascii_lowercase() != name)
        .filter_map(|c| {
            let lower = c.to_ascii_lowercase();
            let shared = words.iter().filter(|w| lower.contains(*w)).count();
            let edits = edit_distance(&name, &lower);
            (shared > 0 || edits <= name.len().max(4) / 3).then_some((usize::MAX - shared, edits, c))
        })
        .collect();
    scored.sort();
    let mut out: Vec<String> = Vec::new();
    for (_, _, c) in scored {
        if !out.contains(c) {
            out.push(c.clone());
        }
        if out.len() == n {
            break;
        }
    }
    out
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut row = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = usize::from(ca != cb);
            row.push((prev[j] + cost).min(prev[j + 1] + 1).min(row[j] + 1));
        }
        prev = row;
    }
    prev[b.len()]
}

/// The tool a broken call meant: the value after `"action"`/`"name"`/
/// `<function=`, else the longest known name the text mentions.
pub fn guess_tool(text: &str, names: &[String]) -> Option<String> {
    for key in ["\"action\"", "\"name\"", "'action'", "<function="] {
        if let Some(i) = text.find(key) {
            let rest = text[i + key.len()..].trim_start().trim_start_matches([':', '=']).trim_start();
            let value: String = rest.trim_start_matches(['"', '\'']).chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-').collect();
            if names.contains(&value) {
                return Some(value);
            }
        }
    }
    names.iter().filter(|n| n.len() > 3 && text.contains(n.as_str())).max_by_key(|n| n.len()).cloned()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A toolbox with a small Notes app, for tests.
    pub fn sample() -> Toolbox {
        let tools = vec![
            ToolInfo::from_json(json!({"name": "notes_create", "description": "Create a note.", "inputSchema": {"type": "object", "properties": {"body": {"type": "string"}, "title": {"type": "string"}}, "required": ["body"]}, "annotations": {"destructiveHint": false, "openWorldHint": false}})).unwrap(),
            ToolInfo::from_json(json!({"name": "notes_list", "description": "List notes.", "inputSchema": {"type": "object", "properties": {"limit": {"type": "integer"}}}, "annotations": {"readOnlyHint": true}})).unwrap(),
            ToolInfo::from_json(json!({"name": "notes_delete", "description": "Delete a note.", "inputSchema": {"type": "object", "properties": {"note_id": {"type": "string"}}, "required": ["note_id"]}})).unwrap(),
        ];
        let desc = Described { init: json!({"instructions": "Notes rules."}), tools };
        let mut tb = Toolbox::default();
        tb.push(App { id: "lite-notes".into(), name: "Notes".into(), label: "Note".into(), summary: "Notes: write things down".into(), icon: "apps/notes".into(), desc });
        tb
    }

    #[test]
    fn index_is_one_line_per_app_and_schemas_follow_loading() {
        let tb = sample();
        assert_eq!(tb.index(), "- lite-notes (Notes): Notes: write things down. Tools: notes_create, notes_list, notes_delete\n");
        assert_eq!(tb.schemas(&[]).len(), 4);
        let s = tb.schemas(&["lite-notes".into()]);
        assert_eq!(s.len(), 7);
        assert_eq!(s[4]["function"]["name"], "notes_create");
        assert!(tb.app("notes").is_some() && tb.app("Notes").is_some() && tb.app("lite-notes").is_some());
        assert!(tb.tool("notes_delete").unwrap().1.destructive());
        assert!(!tb.tool("notes_create").unwrap().1.destructive());
        assert!(!tb.tool("notes_list").unwrap().1.destructive());
    }

    #[test]
    fn hints_name_the_use_and_the_closest_tools() {
        let tb = sample();
        assert_eq!(tb.usage("notes_create").unwrap(), "notes_create(body: string, title?: string)");
        let near = closest("note_create", &tb.names(), 3);
        assert_eq!(near.first().map(String::as_str), Some("notes_create"));
        assert_eq!(guess_tool("{\"action\": \"notes_list\", params", &tb.names()).as_deref(), Some("notes_list"));
    }
}
