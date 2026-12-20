//! The server side: an app declares its tools and answers MCP on stdin/stdout.
//!
//! ```no_run
//! use lite_mcp::{serve_stdio, Args, ServerInfo, Tool};
//! use serde_json::json;
//!
//! let tools = vec![Tool::new("echo", |a| Ok(json!({ "text": a.require_str("text")? })))
//!     .title("Echo")
//!     .description("Returns the text it is given.")
//!     .schema(json!({
//!         "type": "object",
//!         "properties": { "text": { "type": "string", "description": "Any text." } },
//!         "required": ["text"]
//!     }))
//!     .read_only()];
//! serve_stdio(&ServerInfo::new("lite-echo", "0.1.0"), "Echoes text.", tools).unwrap();
//! ```
//!
//! Everything runs on the calling thread: a request is read, answered, and the
//! next one is read. The server ends when its input closes.

use std::fmt::Display;
use std::io::{self, BufRead, Write};

use serde_json::{json, Map, Value};

use crate::jsonrpc::{self, Incoming, INVALID_PARAMS, INVALID_REQUEST, METHOD_NOT_FOUND, PARSE_ERROR};
use crate::{PROTOCOL_VERSION, SUPPORTED_VERSIONS};

/// What a server says about itself in `initialize` (`serverInfo`).
#[derive(Clone, Debug)]
pub struct ServerInfo {
    pub name: String,
    pub version: String,
    pub title: Option<String>,
}

impl ServerInfo {
    pub fn new(name: impl Into<String>, version: impl Into<String>) -> Self {
        Self { name: name.into(), version: version.into(), title: None }
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    fn to_json(&self) -> Value {
        let mut v = json!({ "name": self.name, "version": self.version });
        if let Some(t) = &self.title {
            v["title"] = json!(t);
        }
        v
    }
}

/// A tool's behaviour hints (`annotations`). Every hint is written out, since
/// MCP's defaults (destructive, open world) suit few Lite tools.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Annotations {
    /// Changes nothing.
    pub read_only: bool,
    /// May delete or overwrite data (or LiteAura asked the user first).
    pub destructive: bool,
    /// Calling it twice with the same arguments does no more than once.
    pub idempotent: bool,
    /// Reaches outside the machine (a network service).
    pub open_world: bool,
}

/// A failed tool call. Its message goes back to the client as the text of an
/// `isError` result, so the model can read it and try again.
///
/// Any error that can be shown converts into one, so `?` works on the cores'
/// `AppError`, `io::Error`, `String` and `&str`.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolError(String);

impl ToolError {
    pub fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl<E: Display> From<E> for ToolError {
    fn from(e: E) -> Self {
        Self(e.to_string())
    }
}

pub type Handler = Box<dyn Fn(&Value) -> Result<Value, ToolError>>;

/// One tool: what the client lists, and the function that runs it.
pub struct Tool {
    pub name: String,
    /// Other names a call may use (LiteAura's aliases). Not listed.
    pub aliases: Vec<String>,
    pub title: String,
    pub description: String,
    /// JSON Schema of the arguments object.
    pub input_schema: Value,
    pub annotations: Annotations,
    handler: Handler,
}

impl Tool {
    pub fn new(name: impl Into<String>, handler: impl Fn(&Value) -> Result<Value, ToolError> + 'static) -> Self {
        Self {
            name: name.into(),
            aliases: Vec::new(),
            title: String::new(),
            description: String::new(),
            input_schema: json!({ "type": "object" }),
            annotations: Annotations::default(),
            handler: Box::new(handler),
        }
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = description.into();
        self
    }

    pub fn aliases(mut self, aliases: &[&str]) -> Self {
        self.aliases = aliases.iter().map(|a| a.to_string()).collect();
        self
    }

    /// The arguments' JSON Schema (an object schema).
    pub fn schema(mut self, schema: Value) -> Self {
        self.input_schema = schema;
        self
    }

    pub fn read_only(mut self) -> Self {
        self.annotations.read_only = true;
        self.annotations.idempotent = true;
        self
    }

    pub fn destructive(mut self) -> Self {
        self.annotations.destructive = true;
        self
    }

    pub fn idempotent(mut self) -> Self {
        self.annotations.idempotent = true;
        self
    }

    pub fn open_world(mut self) -> Self {
        self.annotations.open_world = true;
        self
    }

    /// Runs the tool on `args` (checked against the schema first).
    pub fn call(&self, args: &Value) -> Result<Value, ToolError> {
        check_args(&self.input_schema, args)?;
        (self.handler)(args)
    }

    /// The tool as `tools/list` shows it. Hints equal to MCP's defaults
    /// (not read-only, destructive, not idempotent, open world) and hints that
    /// mean nothing for a read-only tool are left out: every character is read
    /// by the model.
    pub fn to_json(&self) -> Value {
        let a = &self.annotations;
        let mut ann = Map::new();
        if a.read_only {
            ann.insert("readOnlyHint".into(), json!(true));
        } else {
            if !a.destructive {
                ann.insert("destructiveHint".into(), json!(false));
            }
            if a.idempotent {
                ann.insert("idempotentHint".into(), json!(true));
            }
        }
        if !a.open_world {
            ann.insert("openWorldHint".into(), json!(false));
        }
        let mut v = json!({ "name": self.name });
        if !self.title.is_empty() {
            v["title"] = json!(self.title);
        }
        v["description"] = json!(self.description);
        v["inputSchema"] = self.input_schema.clone();
        v["annotations"] = Value::Object(ann);
        v
    }

    fn answers_to(&self, name: &str) -> bool {
        self.name == name || self.aliases.iter().any(|a| a == name)
    }
}

/// Checks the top-level shape of `args` against `schema`: the `required` keys,
/// and the `type` and `enum` of each property given. Deeper rules (ranges,
/// item types) are left to the tool, which clamps like LiteAura's did.
pub fn check_args(schema: &Value, args: &Value) -> Result<(), ToolError> {
    let Some(obj) = args.as_object() else {
        return Err(ToolError::new("arguments must be an object"));
    };
    if let Some(req) = schema.get("required").and_then(Value::as_array) {
        let missing: Vec<&str> = req.iter().filter_map(Value::as_str).filter(|k| obj.get(*k).is_none_or(Value::is_null)).collect();
        if !missing.is_empty() {
            return Err(ToolError::new(format!("{} required", missing.join(", "))));
        }
    }
    let Some(props) = schema.get("properties").and_then(Value::as_object) else { return Ok(()) };
    for (key, value) in obj {
        let Some(prop) = props.get(key) else { continue };
        if value.is_null() {
            continue; // an explicit null means "not given"
        }
        if let Some(ty) = prop.get("type") {
            let types: Vec<&str> = match ty {
                Value::String(s) => vec![s.as_str()],
                Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            if !types.is_empty() && !types.iter().any(|t| has_type(value, t)) {
                return Err(ToolError::new(format!("{key} must be {}", types.join(" or "))));
            }
        }
        if let Some(choices) = prop.get("enum").and_then(Value::as_array) {
            if !choices.contains(value) {
                let list: Vec<String> = choices.iter().map(|c| c.as_str().map(str::to_string).unwrap_or_else(|| c.to_string())).collect();
                return Err(ToolError::new(format!("{key} must be one of: {}", list.join(", "))));
            }
        }
    }
    Ok(())
}

fn has_type(v: &Value, ty: &str) -> bool {
    match ty {
        "string" => v.is_string(),
        "number" => v.is_number(),
        "integer" => v.is_i64() || v.is_u64() || v.as_f64().is_some_and(|f| f.fract() == 0.0),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        "null" => v.is_null(),
        _ => true,
    }
}

/// A server: its description and tools. [`serve_stdio`] is the usual way in;
/// [`Server::serve`] takes any reader and writer (tests).
pub struct Server {
    pub info: ServerInfo,
    pub instructions: String,
    pub tools: Vec<Tool>,
    /// Tools per `tools/list` page.
    pub page_size: usize,
}

impl Server {
    pub fn new(info: ServerInfo, instructions: impl Into<String>, tools: Vec<Tool>) -> Self {
        Self { info, instructions: instructions.into(), tools, page_size: 100 }
    }

    /// Answers requests from `input` on `output` until `input` ends.
    pub fn serve<R: BufRead, W: Write>(&self, mut input: R, mut output: W) -> io::Result<()> {
        let mut buf = Vec::new();
        while let Some(incoming) = jsonrpc::read_line(&mut input, &mut buf)? {
            let reply = match incoming {
                Incoming::Garbage(e) => Some(jsonrpc::error(&Value::Null, PARSE_ERROR, &format!("Parse error: {e}"))),
                Incoming::Message(msg) => self.handle(&msg),
            };
            if let Some(r) = reply {
                jsonrpc::write_message(&mut output, &r)?;
            }
        }
        Ok(())
    }

    /// The answer to one message; `None` for notifications and responses.
    pub fn handle(&self, msg: &Value) -> Option<Value> {
        let Some(obj) = msg.as_object() else {
            let why = if msg.is_array() { "Invalid Request: batches are not supported" } else { "Invalid Request" };
            return Some(jsonrpc::error(&Value::Null, INVALID_REQUEST, why));
        };
        let id = obj.get("id").cloned();
        let valid_id = id.as_ref().is_none_or(|i| i.is_string() || i.is_i64() || i.is_u64());
        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") || !valid_id {
            return Some(jsonrpc::error(id.as_ref().unwrap_or(&Value::Null), INVALID_REQUEST, "Invalid Request"));
        }
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            // A response to a request this server never sends, or junk without a method.
            return if obj.contains_key("result") || obj.contains_key("error") {
                None
            } else {
                Some(jsonrpc::error(id.as_ref().unwrap_or(&Value::Null), INVALID_REQUEST, "Invalid Request: no method"))
            };
        };
        // Notifications (initialized, cancelled, ...) need no answer.
        let id = id?;
        let empty = Value::Object(Map::new());
        let params = match obj.get("params") {
            None | Some(Value::Null) => &empty,
            Some(p) if p.is_object() => p,
            Some(_) => return Some(jsonrpc::error(&id, INVALID_PARAMS, "params must be an object")),
        };
        Some(match method {
            "initialize" => jsonrpc::result(&id, self.initialize(params)),
            "ping" => jsonrpc::result(&id, json!({})),
            "tools/list" => match self.list(params) {
                Ok(r) => jsonrpc::result(&id, r),
                Err(e) => jsonrpc::error(&id, INVALID_PARAMS, &e),
            },
            "tools/call" => match self.call(params) {
                Ok(r) => jsonrpc::result(&id, r),
                Err(e) => jsonrpc::error(&id, INVALID_PARAMS, &e),
            },
            _ => jsonrpc::error(&id, METHOD_NOT_FOUND, &format!("Method not found: {method}")),
        })
    }

    fn initialize(&self, params: &Value) -> Value {
        let asked = params.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
        let version = if SUPPORTED_VERSIONS.contains(&asked) { asked } else { PROTOCOL_VERSION };
        let mut r = json!({
            "protocolVersion": version,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": self.info.to_json(),
        });
        if !self.instructions.is_empty() {
            r["instructions"] = json!(self.instructions);
        }
        r
    }

    fn list(&self, params: &Value) -> Result<Value, String> {
        let start = match params.get("cursor") {
            None | Some(Value::Null) => 0,
            Some(c) => c.as_str().and_then(|c| c.parse::<usize>().ok()).filter(|n| *n <= self.tools.len()).ok_or("Invalid cursor")?,
        };
        let end = (start + self.page_size.max(1)).min(self.tools.len());
        let mut r = json!({ "tools": self.tools[start..end].iter().map(Tool::to_json).collect::<Vec<_>>() });
        if end < self.tools.len() {
            r["nextCursor"] = json!(end.to_string());
        }
        Ok(r)
    }

    fn call(&self, params: &Value) -> Result<Value, String> {
        let name = params.get("name").and_then(Value::as_str).ok_or("name required")?;
        let tool = self.tools.iter().find(|t| t.answers_to(name)).ok_or_else(|| format!("Unknown tool: {name}"))?;
        let args = match params.get("arguments") {
            None | Some(Value::Null) => Value::Object(Map::new()),
            Some(a) if a.is_object() => a.clone(),
            Some(_) => return Err("arguments must be an object".into()),
        };
        Ok(match tool.call(&args) {
            Ok(value) => {
                let text = serde_json::to_string(&value).unwrap_or_default();
                let mut r = json!({ "content": [{ "type": "text", "text": text }], "isError": false });
                if value.is_object() {
                    r["structuredContent"] = value;
                }
                r
            }
            Err(e) => json!({ "content": [{ "type": "text", "text": e.message() }], "isError": true }),
        })
    }
}

/// Serves `tools` on stdin and stdout until stdin closes.
pub fn serve_stdio(info: &ServerInfo, instructions: &str, tools: Vec<Tool>) -> io::Result<()> {
    let server = Server::new(info.clone(), instructions, tools);
    let stdin = io::stdin();
    let stdout = io::stdout();
    server.serve(stdin.lock(), stdout.lock())
}

/// [`Server::serve`] on any reader and writer.
pub fn serve<R: BufRead, W: Write>(input: R, output: W, info: &ServerInfo, instructions: &str, tools: Vec<Tool>) -> io::Result<()> {
    Server::new(info.clone(), instructions, tools).serve(input, output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Args;
    use std::io::Cursor;

    fn server() -> Server {
        let tools = vec![
            Tool::new("add", |a| Ok(json!({ "sum": a.require_f64("a")? + a.require_f64("b")? })))
                .title("Add")
                .description("Adds two numbers.")
                .aliases(&["plus"])
                .schema(json!({
                    "type": "object",
                    "properties": { "a": { "type": "number" }, "b": { "type": "number" }, "mode": { "type": "string", "enum": ["x", "y"] } },
                    "required": ["a", "b"]
                }))
                .read_only(),
            Tool::new("fail", |_| Err(ToolError::new("it failed"))).destructive(),
            Tool::new("list", |_| Ok(json!([1, 2]))),
        ];
        Server::new(ServerInfo::new("test", "1.0").title("Test"), "Use it.", tools)
    }

    fn run(s: &Server, input: &str) -> Vec<Value> {
        let mut out = Vec::new();
        s.serve(Cursor::new(input.as_bytes().to_vec()), &mut out).unwrap();
        String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }

    #[test]
    fn initialize_and_notifications() {
        let s = server();
        let out = run(&s, concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}"#, "\n",
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, "\n",
            r#"{"jsonrpc":"2.0","id":"p","method":"ping"}"#, "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}"#, "\n",
        ));
        assert_eq!(out.len(), 3, "the notification has no answer");
        let r = &out[0]["result"];
        assert_eq!(out[0]["id"], 1);
        assert_eq!(r["protocolVersion"], "2025-03-26");
        assert_eq!(r["serverInfo"], json!({"name": "test", "version": "1.0", "title": "Test"}));
        assert_eq!(r["instructions"], "Use it.");
        assert_eq!(r["capabilities"]["tools"]["listChanged"], false);
        assert_eq!(out[1], json!({"jsonrpc": "2.0", "id": "p", "result": {}}));
        assert_eq!(out[2]["result"]["protocolVersion"], PROTOCOL_VERSION);
    }

    #[test]
    fn json_rpc_errors() {
        let s = server();
        let out = run(&s, concat!(
            "{oops\n",
            "[1,2]\n",
            r#"{"jsonrpc":"1.0","id":1,"method":"ping"}"#, "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"nope"}"#, "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"missing"}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"add","arguments":[1]}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/list","params":{"cursor":"zz"}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/list","params":[1]}"#, "\n",
            r#"{"jsonrpc":"2.0","id":{"x":1},"method":"ping"}"#, "\n",
            r#"{"jsonrpc":"2.0","method":"nope/notification"}"#, "\n",
            r#"{"jsonrpc":"2.0","id":9,"result":{}}"#, "\n",
        ));
        let codes: Vec<i64> = out.iter().map(|m| m["error"]["code"].as_i64().unwrap()).collect();
        assert_eq!(codes, vec![PARSE_ERROR, INVALID_REQUEST, INVALID_REQUEST, METHOD_NOT_FOUND, INVALID_PARAMS, INVALID_PARAMS, INVALID_PARAMS, INVALID_PARAMS, INVALID_REQUEST]);
        assert_eq!(out[0]["id"], Value::Null);
        assert_eq!(out[3]["id"], 2);
        assert!(out[4]["error"]["message"].as_str().unwrap().contains("Unknown tool"));
    }

    #[test]
    fn calls_results_and_tool_errors() {
        let s = server();
        let out = run(&s, concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"add","arguments":{"a":2,"b":3}}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"plus","arguments":{"a":1,"b":1}}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"add","arguments":{"a":2}}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"add","arguments":{"a":"2","b":1}}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{"name":"add","arguments":{"a":2,"b":1,"mode":"z"}}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{"name":"fail"}}"#, "\n",
            r#"{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":"list"}}"#, "\n",
        ));
        let r = &out[0]["result"];
        assert_eq!(r["isError"], false);
        assert_eq!(r["structuredContent"], json!({"sum": 5.0}));
        assert_eq!(r["content"][0]["type"], "text");
        assert_eq!(serde_json::from_str::<Value>(r["content"][0]["text"].as_str().unwrap()).unwrap(), json!({"sum": 5.0}));
        assert_eq!(out[1]["result"]["structuredContent"]["sum"], 2.0, "aliases are called");
        for (i, text) in [(2, "b required"), (3, "a must be number"), (4, "mode must be one of: x, y"), (5, "it failed")] {
            assert_eq!(out[i]["result"]["isError"], true, "{i}");
            assert_eq!(out[i]["result"]["content"][0]["text"], text);
        }
        assert_eq!(out[6]["result"]["content"][0]["text"], "[1,2]");
        assert!(out[6]["result"].get("structuredContent").is_none(), "structured content is an object");
    }

    #[test]
    fn list_pages_and_annotations() {
        let mut s = server();
        s.page_size = 2;
        let out = run(&s, concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#, "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{"cursor":"2"}}"#, "\n",
        ));
        let first = &out[0]["result"];
        assert_eq!(first["tools"].as_array().unwrap().len(), 2);
        assert_eq!(first["nextCursor"], "2");
        let add = &first["tools"][0];
        assert_eq!(add["name"], "add");
        assert_eq!(add["title"], "Add");
        assert_eq!(add["inputSchema"]["required"], json!(["a", "b"]));
        assert_eq!(add["annotations"], json!({"readOnlyHint": true, "openWorldHint": false}));
        assert_eq!(first["tools"][1]["annotations"], json!({"openWorldHint": false}), "destructive is the default");
        let second_page_tool = json!({"destructiveHint": false, "openWorldHint": false});
        let second = &out[1]["result"];
        assert_eq!(second["tools"][0]["name"], "list");
        assert_eq!(second["tools"][0]["annotations"], second_page_tool);
        assert!(second.get("nextCursor").is_none());
    }
}
