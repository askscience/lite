//! The client side: start an MCP server command, talk to it, stop it.
//!
//! A thread reads the server's stdout line by line into a channel, so every
//! request can wait with a timeout. The calls are blocking; a client that must
//! stay responsive (lite-chat) calls them from a worker thread.

use std::fmt;
use std::io::{self, BufReader};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::jsonrpc::{self, Incoming, METHOD_NOT_FOUND};
use crate::{PROTOCOL_VERSION, SUPPORTED_VERSIONS};

/// At most this many `tools/list` pages are read (as LiteAura's client).
pub const MAX_PAGES: usize = 50;

#[derive(Debug)]
pub enum McpError {
    /// The command could not be started.
    Spawn(io::Error),
    /// Writing to the server failed (it is gone).
    Io(io::Error),
    /// No answer in time; the method that was waiting.
    Timeout(String),
    /// The server closed its output (it exited or crashed).
    Closed,
    /// A JSON-RPC error answer.
    Rpc { code: i64, message: String },
    /// An answer that breaks the protocol.
    Protocol(String),
}

impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            McpError::Spawn(e) => write!(f, "cannot start the server: {e}"),
            McpError::Io(e) => write!(f, "server I/O: {e}"),
            McpError::Timeout(m) => write!(f, "no answer to {m} in time"),
            McpError::Closed => write!(f, "the server closed the connection"),
            McpError::Rpc { code, message } => write!(f, "server error {code}: {message}"),
            McpError::Protocol(m) => write!(f, "protocol error: {m}"),
        }
    }
}

impl std::error::Error for McpError {}

/// A tool as a server lists it. `raw` is the whole object as received (it is
/// what the catalog caches).
#[derive(Clone, Debug, PartialEq)]
pub struct ToolInfo {
    pub name: String,
    pub title: Option<String>,
    pub description: String,
    pub input_schema: Value,
    pub annotations: Value,
    pub raw: Value,
}

impl ToolInfo {
    pub fn from_json(raw: Value) -> Option<Self> {
        let name = raw.get("name")?.as_str()?.to_string();
        let annotations = raw.get("annotations").cloned().unwrap_or(Value::Null);
        let title = raw
            .get("title")
            .and_then(Value::as_str)
            .or_else(|| annotations.get("title").and_then(Value::as_str))
            .map(str::to_string);
        Some(Self {
            name,
            title,
            description: raw.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
            input_schema: raw.get("inputSchema").cloned().unwrap_or_else(|| json!({ "type": "object" })),
            annotations,
            raw,
        })
    }

    fn hint(&self, key: &str, default: bool) -> bool {
        self.annotations.get(key).and_then(Value::as_bool).unwrap_or(default)
    }

    /// `readOnlyHint` (default false).
    pub fn read_only(&self) -> bool {
        self.hint("readOnlyHint", false)
    }

    /// `destructiveHint` (MCP's default is true; meaningless when read-only).
    pub fn destructive(&self) -> bool {
        !self.read_only() && self.hint("destructiveHint", true)
    }

    pub fn idempotent(&self) -> bool {
        self.hint("idempotentHint", false)
    }

    pub fn open_world(&self) -> bool {
        self.hint("openWorldHint", true)
    }
}

/// The answer to `tools/call`.
#[derive(Clone, Debug, PartialEq)]
pub struct CallResult {
    pub content: Vec<Value>,
    pub structured: Option<Value>,
    pub is_error: bool,
}

impl CallResult {
    fn from_json(v: &Value) -> Result<Self, McpError> {
        let content = v.get("content").and_then(Value::as_array).cloned().ok_or_else(|| McpError::Protocol("tools/call result without content".into()))?;
        Ok(Self { content, structured: v.get("structuredContent").cloned(), is_error: v.get("isError").and_then(Value::as_bool).unwrap_or(false) })
    }

    /// The text items joined by newlines.
    pub fn text(&self) -> String {
        self.content.iter().filter(|c| c["type"] == "text").filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
    }
}

/// A running server and its `initialize` answer.
pub struct Client {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<Value>,
    next_id: u64,
    /// The `initialize` result (protocolVersion, capabilities, serverInfo, instructions).
    pub init: Value,
}

impl Client {
    /// Starts `argv` (program and arguments) and initializes it within `timeout`.
    pub fn spawn(argv: &[String], timeout: Duration) -> Result<Self, McpError> {
        let (prog, args) = argv.split_first().ok_or_else(|| McpError::Spawn(io::Error::new(io::ErrorKind::InvalidInput, "empty command")))?;
        let mut cmd = Command::new(prog);
        cmd.args(args);
        Self::start(cmd, timeout)
    }

    /// Starts `cmd` with piped stdin and stdout (stderr is inherited) and
    /// initializes it within `timeout`.
    pub fn start(mut cmd: Command, timeout: Duration) -> Result<Self, McpError> {
        let deadline = Instant::now() + timeout;
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(McpError::Spawn)?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("lite-mcp-reader".into())
            .spawn(move || {
                let mut r = BufReader::new(stdout);
                let mut buf = Vec::new();
                // Lines that are not JSON are skipped: a server's stray print must
                // not end the session.
                while let Ok(Some(line)) = jsonrpc::read_line(&mut r, &mut buf) {
                    if let Incoming::Message(v) = line {
                        if tx.send(v).is_err() {
                            break;
                        }
                    }
                }
            })
            .map_err(McpError::Spawn)?;
        let mut c = Client { child, stdin, rx, next_id: 1, init: Value::Null };
        let params = json!({
            "protocolVersion": PROTOCOL_VERSION,
            "capabilities": {},
            "clientInfo": { "name": "lite", "version": env!("CARGO_PKG_VERSION") },
        });
        let init = c.request_until("initialize", params, deadline)?;
        let version = init.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
        if !SUPPORTED_VERSIONS.contains(&version) {
            return Err(McpError::Protocol(format!("unsupported protocol version {version:?}")));
        }
        c.notify("notifications/initialized", None)?;
        c.init = init;
        Ok(c)
    }

    pub fn server_info(&self) -> &Value {
        &self.init["serverInfo"]
    }

    pub fn instructions(&self) -> &str {
        self.init.get("instructions").and_then(Value::as_str).unwrap_or("")
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// Whether the server process still runs.
    pub fn is_alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn notify(&mut self, method: &str, params: Option<Value>) -> Result<(), McpError> {
        self.send(&jsonrpc::notification(method, params))
    }

    fn send(&mut self, msg: &Value) -> Result<(), McpError> {
        let stdin = self.stdin.as_mut().ok_or(McpError::Closed)?;
        jsonrpc::write_message(stdin, msg).map_err(McpError::Io)
    }

    /// Sends a request and waits for its answer for at most `timeout`.
    pub fn request(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value, McpError> {
        self.request_until(method, params, Instant::now() + timeout)
    }

    fn request_until(&mut self, method: &str, params: Value, deadline: Instant) -> Result<Value, McpError> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&jsonrpc::request(id, method, params))?;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            let msg = match self.rx.recv_timeout(left) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => {
                    let _ = self.notify("notifications/cancelled", Some(json!({ "requestId": id, "reason": "timeout" })));
                    return Err(McpError::Timeout(method.to_string()));
                }
                Err(RecvTimeoutError::Disconnected) => return Err(McpError::Closed),
            };
            if let Some(m) = msg.get("method").and_then(Value::as_str) {
                // A request from the server: answer what a client must (ping).
                if let Some(rid) = msg.get("id") {
                    let reply = if m == "ping" { jsonrpc::result(rid, json!({})) } else { jsonrpc::error(rid, METHOD_NOT_FOUND, "Method not found") };
                    self.send(&reply)?;
                }
                continue;
            }
            if msg.get("id").and_then(Value::as_u64) != Some(id) {
                continue; // a late answer to a request that timed out
            }
            if let Some(err) = msg.get("error") {
                return Err(McpError::Rpc {
                    code: err.get("code").and_then(Value::as_i64).unwrap_or(0),
                    message: err.get("message").and_then(Value::as_str).unwrap_or("").to_string(),
                });
            }
            return msg.get("result").cloned().ok_or_else(|| McpError::Protocol("answer without result".into()));
        }
    }

    /// Every tool, following `nextCursor` (at most [`MAX_PAGES`] pages), all
    /// within `timeout`.
    pub fn list_tools(&mut self, timeout: Duration) -> Result<Vec<ToolInfo>, McpError> {
        let deadline = Instant::now() + timeout;
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let page = self.request_until("tools/list", params, deadline)?;
            let items = page.get("tools").and_then(Value::as_array).ok_or_else(|| McpError::Protocol("tools/list without tools".into()))?;
            tools.extend(items.iter().cloned().filter_map(ToolInfo::from_json));
            match page.get("nextCursor").and_then(Value::as_str) {
                Some(c) if !c.is_empty() => cursor = Some(c.to_string()),
                _ => break,
            }
        }
        Ok(tools)
    }

    /// Calls tool `name` with `arguments` (an object) and waits up to `timeout`.
    pub fn call(&mut self, name: &str, arguments: Value, timeout: Duration) -> Result<CallResult, McpError> {
        let r = self.request("tools/call", json!({ "name": name, "arguments": arguments }), timeout)?;
        CallResult::from_json(&r)
    }

    /// Stops the server: closes its stdin (MCP's stdio shutdown), waits up to
    /// `grace` for it to exit, then kills it.
    pub fn shutdown(mut self, grace: Duration) {
        self.stop(grace);
    }

    fn stop(&mut self, grace: Duration) {
        self.stdin = None;
        let deadline = Instant::now() + grace;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) if Instant::now() >= deadline => break,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop(Duration::from_millis(200));
    }
}
