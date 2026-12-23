//! The client side: start an MCP server command or reach a remote one, talk to
//! it, end it.
//!
//! A thread reads a local server's stdout line by line into a channel, so every
//! request can wait with a timeout; a remote one is spoken to through curl
//! ([`crate::http`]). The calls are blocking; a client that must stay
//! responsive (lite-chat, lite-settings) calls them from a worker thread.
//!
//! Lite's own servers ([`Client::spawn`]) are greeted with `initialize`. A
//! server of the user ([`Client::connect`]) may speak the stateless revision
//! 2026-07-28 or an older one: it is asked with `server/discover` first, as the
//! specification describes. It runs with few variables, in its own process
//! group, with a limit on its memory and on what is read from it.

use std::fmt;
use std::io::{self, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::curl::wait;
use crate::http::Http;
use crate::jsonrpc::{self, Incoming, METHOD_NOT_FOUND};
use crate::servers::{How, UserServer};
use crate::{MODERN_VERSION, PROTOCOL_VERSION, SUPPORTED_VERSIONS};
use crate::url::Url;

/// At most this many `tools/list` pages are read (as LiteAura's client).
pub const MAX_PAGES: usize = 50;
/// The longest message read from a server of the user.
const MAX_FOREIGN: usize = 4 << 20;
/// More tools than this of one foreign server are not read.
pub const MAX_TOOLS: usize = 500;
/// How long a foreign server gets to say that it speaks the newest revision,
/// before it is greeted the older way too.
const PROBE: Duration = Duration::from_secs(3);

/// Asked now and then while waiting; `true` gives the request up.
pub type Stop<'a> = &'a (dyn Fn() -> bool + Sync);

pub fn never() -> bool {
    false
}

/// How a server is started.
#[derive(Clone, Copy)]
pub struct Options<'a> {
    pub timeout: Duration,
    pub stop: Stop<'a>,
    /// Gets the last lines the server wrote on stderr, without its secrets.
    /// `None` (the chat): they go nowhere.
    pub errors: Option<&'a Mutex<String>>,
}

impl Options<'_> {
    pub fn new(timeout: Duration) -> Options<'static> {
        Options { timeout, stop: &never, errors: None }
    }
}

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
    /// The server or the tool is turned off in Settings.
    Off,
    /// What does not exist: `program`, `folder`, `curl`.
    NotFound(&'static str),
    /// The answer is longer than a client reads.
    TooLong,
    /// The user stopped it.
    Stopped,
    /// The address is not one.
    Address,
    /// A header's name or value that cannot be sent.
    Header,
    /// Plain http to a public address.
    Plain,
    /// The user has not agreed to this command or address yet.
    Approval,
    Unreachable(&'static str),
    /// The server wants the user to sign in (or a valid token).
    SignIn,
    /// The service hands out no app id by itself: one must be typed.
    ClientId,
    /// Another HTTP answer than a server gives.
    Http(u16),
}

impl McpError {
    /// The error's name, for a text in the user's language.
    pub fn kind(&self) -> &'static str {
        match self {
            McpError::Spawn(e) if e.kind() == io::ErrorKind::PermissionDenied => "not_program",
            McpError::Spawn(_) => "start",
            McpError::Io(_) | McpError::Closed => "closed",
            McpError::Timeout(_) => "timeout",
            McpError::Rpc { .. } => "answered",
            McpError::Protocol(_) => "protocol",
            McpError::Off => "off",
            McpError::NotFound("folder") => "folder",
            McpError::NotFound("curl") => "curl",
            McpError::NotFound(_) => "not_found",
            McpError::TooLong => "too_long",
            McpError::Stopped => "stopped",
            McpError::Address => "address",
            McpError::Header => "header",
            McpError::Plain => "plain",
            McpError::Approval => "approval",
            McpError::Unreachable("no valid certificate") => "certificate",
            McpError::Unreachable("no such address") => "no_address",
            McpError::Unreachable(_) => "refused",
            McpError::SignIn => "sign_in",
            McpError::ClientId => "client_id",
            McpError::Http(_) => "http",
        }
    }
}

impl fmt::Display for McpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            McpError::Spawn(e) => write!(f, "cannot start the server: {e}"),
            McpError::Io(e) => write!(f, "server I/O: {e}"),
            McpError::Timeout(m) if m.is_empty() => write!(f, "no answer in time"),
            McpError::Timeout(m) => write!(f, "no answer to {m} in time"),
            McpError::Closed => write!(f, "the server closed the connection"),
            McpError::Rpc { code, message } => write!(f, "server error {code}: {message}"),
            McpError::Protocol(m) => write!(f, "protocol error: {m}"),
            McpError::Off => write!(f, "turned off by the user in Settings"),
            McpError::NotFound(what) => write!(f, "{what} not found"),
            McpError::TooLong => write!(f, "the answer is too long to read; ask for less"),
            McpError::Stopped => write!(f, "stopped"),
            McpError::Address => write!(f, "not a valid address"),
            McpError::Header => write!(f, "a header that cannot be sent"),
            McpError::Plain => write!(f, "refused: the address is not encrypted (https)"),
            McpError::Approval => write!(f, "waits for the user's approval in Settings"),
            McpError::Unreachable(m) => write!(f, "cannot reach the server: {m}"),
            McpError::SignIn => write!(f, "the user must sign in to this server in Settings"),
            McpError::ClientId => write!(f, "the service needs a client id"),
            McpError::Http(s) => write!(f, "the server answered HTTP {s}"),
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

/// A running server and what it said about itself.
pub struct Client {
    link: Link,
    next_id: u64,
    /// It speaks [`MODERN_VERSION`]: every request says so itself.
    modern: bool,
    /// The `initialize` result (protocolVersion, capabilities, serverInfo,
    /// instructions); the same fields of `server/discover` for a modern server.
    pub init: Value,
}

enum Link {
    Stdio(Pipes),
    Http(Box<Http>),
}

struct Pipes {
    child: Child,
    stdin: Option<ChildStdin>,
    rx: Receiver<Heard>,
    /// The request someone waits for: the reader drops answers to others.
    awaited: Arc<AtomicU64>,
    foreign: bool,
}

/// What the reader passes on.
enum Heard {
    Answer(Value),
    /// A request from the server: its id and method.
    Asked(Value, String),
    TooLong,
}

pub(crate) fn home() -> PathBuf {
    std::env::var_os("HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| "/tmp".into())
}

/// `~/x` under the home folder.
fn expand(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => home().join(rest),
        None if p == "~" => home(),
        None => PathBuf::from(p),
    }
}

/// The working folder of a command: what was typed, else the home folder.
fn folder(dir: &str) -> Result<PathBuf, McpError> {
    let d = if dir.trim().is_empty() { home() } else { expand(dir.trim()) };
    (d.is_absolute() && d.is_dir()).then_some(d).ok_or(McpError::NotFound("folder"))
}

/// The program `command` names: a path (from `dir` when relative), or a name
/// on `PATH`.
pub fn find_program(command: &str, dir: &str) -> Result<PathBuf, McpError> {
    let command = command.trim();
    if command.is_empty() {
        return Err(McpError::NotFound("program"));
    }
    if command.contains('/') || command == "~" {
        let p = folder(dir)?.join(expand(command));
        return p.is_file().then_some(p).ok_or(McpError::NotFound("program"));
    }
    crate::catalog::resolve(command, &crate::catalog::path_dirs()).ok_or(McpError::NotFound("program"))
}

/// Variables a foreign server gets from the session; the rest may hold what is
/// none of its business.
const PASSED: [&str; 22] = [
    "HOME", "LOGNAME", "PATH", "SHELL", "TERM", "USER", "LANG", "LANGUAGE", "TZ", "TMPDIR", "XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME", "SSL_CERT_FILE", "SSL_CERT_DIR", "http_proxy",
    "https_proxy", "no_proxy", "HTTP_PROXY", "HTTPS_PROXY", "NO_PROXY", "NODE_EXTRA_CA_CERTS",
];

/// The home of an isolated server: it stays, so that `npx` downloads once.
pub(crate) fn private_home(id: &str) -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".local/share"));
    base.join("lite/mcp").join(id)
}

/// Whether servers can be isolated here.
pub fn can_isolate() -> bool {
    crate::catalog::resolve("bwrap", &crate::catalog::path_dirs()).is_some()
}

/// The command of a foreign server, without a shell: words are words.
fn foreign_command(s: &UserServer) -> Result<Command, McpError> {
    let How::Command { command, args, env, dir, isolated } = &s.how else { return Err(McpError::Address) };
    let cwd = folder(dir)?;
    let program = find_program(command, dir)?;
    let mut cmd;
    if *isolated {
        let bwrap = crate::catalog::resolve("bwrap", &crate::catalog::path_dirs()).ok_or(McpError::NotFound("program"))?;
        let own = private_home(&s.id);
        std::fs::create_dir_all(&own).map_err(McpError::Spawn)?;
        cmd = Command::new(bwrap);
        cmd.args(["--die-with-parent", "--unshare-pid", "--unshare-ipc", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"]);
        if PathBuf::from("/run/user").is_dir() {
            cmd.args(["--tmpfs", "/run/user"]);
        }
        cmd.arg("--bind").arg(&own).arg(home());
        if program.starts_with(home()) {
            cmd.arg("--ro-bind").arg(&program).arg(&program);
        }
        if !dir.trim().is_empty() {
            cmd.arg("--bind").arg(&cwd).arg(&cwd);
        }
        cmd.arg("--chdir").arg(&cwd).arg("--").arg(&program);
    } else {
        cmd = Command::new(&program);
        cmd.current_dir(&cwd);
    }
    cmd.args(args).env_clear();
    for (k, v) in std::env::vars_os() {
        if k.to_str().is_some_and(|k| PASSED.contains(&k) || k.starts_with("LC_")) {
            cmd.env(k, v);
        }
    }
    for (k, v) in env.iter().filter(|(k, v)| !k.is_empty() && !k.contains(['=', '\0']) && !v.contains('\0')) {
        cmd.env(k, v);
    }
    cmd.process_group(0);
    Ok(cmd)
}

/// How much memory a foreign server may ask for: half of the machine's, within
/// bounds.
fn memory_limit() -> u64 {
    let kb = std::fs::read_to_string("/proc/meminfo").ok().and_then(|t| t.lines().next()?.split_whitespace().nth(1)?.parse::<u64>().ok()).unwrap_or(2 << 20);
    (kb * 1024 / 2).clamp(768 << 20, 4 << 30)
}

impl Pipes {
    fn start(mut cmd: Command, foreign: bool) -> Result<Pipes, McpError> {
        let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(McpError::Spawn)?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("piped stdout");
        if foreign {
            let limit = Some(memory_limit());
            let _ = rustix::process::prlimit(Some(rustix::process::Pid::from_child(&child)), rustix::process::Resource::Data, rustix::process::Rlimit { current: limit, maximum: limit });
            // When memory ends, this goes before the desktop.
            let _ = std::fs::write(format!("/proc/{}/oom_score_adj", child.id()), "500");
        }
        if let Some(i) = &stdin {
            // Writing waits with a deadline: a server that does not read cannot hold us.
            let _ = rustix::fs::fcntl_setfl(i, rustix::fs::OFlags::NONBLOCK);
        }
        let awaited = Arc::new(AtomicU64::new(0));
        let waiting = awaited.clone();
        // Few places: a server that floods waits, it does not fill the memory.
        let (tx, rx) = mpsc::sync_channel(16);
        let max = if foreign { MAX_FOREIGN } else { jsonrpc::MAX_LINE };
        let reader = std::thread::Builder::new().name("lite-mcp-reader".into()).spawn(move || {
            let mut r = BufReader::new(stdout);
            let mut buf = Vec::new();
            // Lines that are not JSON are skipped: a server's stray print must
            // not end the session.
            while let Ok(Some(line)) = jsonrpc::read_line_max(&mut r, &mut buf, max) {
                let id = waiting.load(Ordering::Acquire);
                let heard = match line {
                    Incoming::Garbage(e) if e == jsonrpc::TOO_LONG && id != 0 => Heard::TooLong,
                    Incoming::Garbage(_) => continue,
                    Incoming::Message(v) => match (v.get("method").and_then(Value::as_str), v.get("id")) {
                        (Some(m), Some(rid)) if (rid.is_u64() || rid.is_i64() || rid.is_string()) && m.len() < 200 => Heard::Asked(rid.clone(), m.to_string()),
                        (Some(_), _) => continue,
                        // An answer nobody waits for any more.
                        (None, rid) if rid.and_then(Value::as_u64) != Some(id) || id == 0 => continue,
                        _ => Heard::Answer(v),
                    },
                };
                if tx.send(heard).is_err() {
                    break;
                }
            }
        });
        let s = Pipes { child, stdin, rx, awaited, foreign };
        reader.map_err(McpError::Spawn)?;
        Ok(s)
    }

    fn write(&mut self, msg: &Value, deadline: Instant, stop: Stop) -> Result<(), McpError> {
        let stdin = self.stdin.as_mut().ok_or(McpError::Closed)?;
        let mut line = Vec::new();
        jsonrpc::write_message(&mut line, msg).map_err(McpError::Io)?;
        let mut left = &line[..];
        while !left.is_empty() {
            match stdin.write(left) {
                Ok(0) => return Err(McpError::Closed),
                Ok(n) => left = &left[n..],
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    if let Err(e) = wait(&*stdin, true, deadline, stop) {
                        // Half a message is out: nothing can follow it.
                        self.stdin = None;
                        return Err(e);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(McpError::Io(e)),
            }
        }
        Ok(())
    }

    /// Sends request `id` and returns its whole answer.
    fn exchange(&mut self, id: u64, msg: &Value, deadline: Instant, stop: Stop) -> Result<Value, McpError> {
        self.awaited.store(id, Ordering::Release);
        self.write(msg, deadline, stop)?;
        loop {
            if stop() {
                return Err(McpError::Stopped);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left.min(Duration::from_millis(150))) {
                Ok(Heard::Answer(v)) if v.get("id").and_then(Value::as_u64) == Some(id) => return Ok(v),
                Ok(Heard::Answer(_)) => {}
                Ok(Heard::TooLong) => return Err(McpError::TooLong),
                // Answer what a client must (ping).
                Ok(Heard::Asked(rid, m)) => {
                    let reply = if m == "ping" { jsonrpc::result(&rid, json!({})) } else { jsonrpc::error(&rid, METHOD_NOT_FOUND, "Method not found") };
                    self.write(&reply, deadline, stop)?;
                }
                Err(RecvTimeoutError::Timeout) if left.is_zero() => return Err(McpError::Timeout(String::new())),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(McpError::Closed),
            }
        }
    }

    fn signal(&self, s: rustix::process::Signal) {
        let pid = rustix::process::Pid::from_child(&self.child);
        let _ = if self.foreign { rustix::process::kill_process_group(pid, s) } else { rustix::process::kill_process(pid, s) };
    }

    /// Whether it ended within `grace`.
    fn ended(&mut self, grace: Duration) -> bool {
        let deadline = Instant::now() + grace;
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) | Err(_) => return true,
                Ok(None) if Instant::now() >= deadline => return false,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    /// Closes stdin (MCP's stdio shutdown), then insists.
    fn stop(&mut self, grace: Duration) {
        self.stdin = None;
        self.awaited.store(0, Ordering::Release);
        if !self.ended(grace) {
            if self.foreign {
                self.signal(rustix::process::Signal::Term);
                self.ended(grace.min(Duration::from_millis(500)));
            }
            if matches!(self.child.try_wait(), Ok(None)) {
                self.signal(rustix::process::Signal::Kill);
                let _ = self.child.wait();
            }
        }
        if self.foreign {
            // What it left behind (npx starts another program), if anything.
            self.signal(rustix::process::Signal::Kill);
        }
    }
}

/// The result of an answer, or its error.
pub(crate) fn result_of(msg: &Value) -> Result<Value, McpError> {
    if let Some(err) = msg.get("error") {
        return Err(McpError::Rpc { code: err.get("code").and_then(Value::as_i64).unwrap_or(0), message: err.get("message").and_then(Value::as_str).unwrap_or("").chars().take(2000).collect() });
    }
    let r = msg.get("result").cloned().ok_or_else(|| McpError::Protocol("answer without result".into()))?;
    // 2026-07-28: absent means complete. We offer nothing a server could ask
    // more for, so "input_required" is as wrong as an unknown one.
    match r.get("resultType").and_then(Value::as_str) {
        None | Some("complete") => Ok(r),
        Some(_) => Err(McpError::Protocol("the server asks for something this client does not offer".into())),
    }
}

/// What an answer to `server/discover` means.
pub(crate) enum Era {
    Modern(Value),
    /// Greet it with `initialize`.
    Legacy,
}

pub(crate) fn era_of(msg: &Value) -> Result<Era, McpError> {
    let versions = |v: &Value| v.as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect::<Vec<_>>()).unwrap_or_default();
    let (code, supported) = match (msg.get("result"), msg.get("error")) {
        (Some(r), _) if r.get("supportedVersions").is_some_and(Value::is_array) => (0, versions(&r["supportedVersions"])),
        (_, Some(e)) => (e.get("code").and_then(Value::as_i64).unwrap_or(0), versions(&e["data"]["supported"])),
        _ => return Ok(Era::Legacy),
    };
    if code == 0 && msg.get("result").is_some() && supported.iter().any(|v| v == MODERN_VERSION) {
        let r = result_of(msg)?;
        return Ok(Era::Modern(json!({
            "protocolVersion": MODERN_VERSION,
            "capabilities": r["capabilities"],
            "serverInfo": r["_meta"]["io.modelcontextprotocol/serverInfo"],
            "instructions": r.get("instructions").cloned().unwrap_or(Value::Null),
        })));
    }
    if (code == 0 && msg.get("result").is_some() || code == -32022) && !supported.iter().any(|v| v == MODERN_VERSION) {
        return if supported.iter().any(|v| legacy(v)) || supported.is_empty() { Ok(Era::Legacy) } else { Err(McpError::Protocol("no protocol version in common".into())) };
    }
    if matches!(code, -32020 | -32021) {
        return result_of(msg).map(|_| Era::Legacy);
    }
    Ok(Era::Legacy)
}

/// The older revisions a server of the user may answer with.
fn legacy(v: &str) -> bool {
    v == "2025-11-25" || SUPPORTED_VERSIONS.contains(&v)
}

/// Adds what every request of revision 2026-07-28 says about itself.
fn with_meta(mut params: Value) -> Value {
    if let Some(o) = params.as_object_mut() {
        o.insert(
            "_meta".into(),
            json!({
                "io.modelcontextprotocol/protocolVersion": MODERN_VERSION,
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": client_info(),
            }),
        );
    }
    params
}

fn client_info() -> Value {
    json!({ "name": "lite", "version": env!("CARGO_PKG_VERSION") })
}

fn hello(version: &str) -> Value {
    json!({ "protocolVersion": version, "capabilities": {}, "clientInfo": client_info() })
}

impl Client {
    /// Starts `argv` (program and arguments), one of Lite's servers, and
    /// initializes it within `timeout`.
    pub fn spawn(argv: &[String], timeout: Duration) -> Result<Self, McpError> {
        let (prog, args) = argv.split_first().ok_or_else(|| McpError::Spawn(io::Error::new(io::ErrorKind::InvalidInput, "empty command")))?;
        let mut cmd = Command::new(prog);
        cmd.args(args);
        Self::start(cmd, timeout)
    }

    /// Starts `cmd` with piped stdin and stdout (stderr is inherited) and
    /// initializes it within `timeout`.
    pub fn start(cmd: Command, timeout: Duration) -> Result<Self, McpError> {
        let mut c = Client { link: Link::Stdio(Pipes::start(cmd, false)?), next_id: 1, modern: false, init: Value::Null };
        c.greet(PROTOCOL_VERSION, Instant::now() + timeout, &never)?;
        Ok(c)
    }

    /// Starts or reaches a server of the user. Refused when the user has not
    /// agreed to what it runs ([`UserServer::needs_ok`]).
    pub fn connect(s: &UserServer, opt: Options) -> Result<Self, McpError> {
        if let How::Remote { url, .. } = &s.how {
            // Nothing to agree to: this is refused either way.
            let u = Url::parse(url)?;
            if !u.https && !u.loopback() && !u.plain_private() {
                return Err(McpError::Plain);
            }
        }
        if s.needs_ok() {
            return Err(McpError::Approval);
        }
        if s.remote() {
            let deadline = Instant::now() + opt.timeout;
            let mut http = Http::new(s)?;
            let msg = jsonrpc::request(1, "server/discover", with_meta(json!({})));
            let mut c = match http.discover(1, &msg, deadline, opt.stop)? {
                Era::Modern(init) => Client { link: Link::Http(Box::new(http)), next_id: 2, modern: true, init },
                Era::Legacy => Client { link: Link::Http(Box::new(http)), next_id: 2, modern: false, init: Value::Null },
            };
            if !c.modern {
                c.greet("2025-11-25", deadline, opt.stop)?;
            }
            return Ok(c);
        }
        let tail = Mutex::new(Arc::new(Mutex::new(Vec::new())));
        let r = Self::connect_stdio(s, opt, &tail);
        if let (Some(to), Err(_)) = (opt.errors, &r) {
            // The thread that reads it may be a moment behind.
            std::thread::sleep(Duration::from_millis(50));
            let text = tail.lock().ok().and_then(|t| t.lock().ok().map(|t| String::from_utf8_lossy(&t).into_owned())).unwrap_or_default();
            if let Ok(mut to) = to.lock() {
                *to = s.redact(&text);
            }
        }
        r
    }

    fn connect_stdio(s: &UserServer, opt: Options, tail: &Mutex<Tail>) -> Result<Self, McpError> {
        let deadline = Instant::now() + opt.timeout;
        let start = || -> Result<Client, McpError> {
            let mut cmd = foreign_command(s)?;
            cmd.stderr(if opt.errors.is_some() { Stdio::piped() } else { Stdio::null() });
            let mut link = Pipes::start(cmd, true)?;
            if let Some(e) = link.child.stderr.take() {
                // Of this start only: one that is greeted twice says it twice.
                let own = Tail::default();
                if let Ok(mut t) = tail.lock() {
                    *t = own.clone();
                }
                let _ = std::thread::Builder::new().name("lite-mcp-errors".into()).spawn(move || keep_tail(e, &own));
            }
            Ok(Client { link: Link::Stdio(link), next_id: 1, modern: false, init: Value::Null })
        };
        let mut c = start()?;
        // What it was last time, so that it is greeted once.
        let known = s.cached().map(|d| d.protocol_version().to_string()).filter(|v| !v.is_empty());
        if known.as_deref().is_some_and(|v| v != MODERN_VERSION) && c.greet("2025-11-25", deadline, opt.stop).is_ok() {
            return Ok(c);
        }
        if known.is_some_and(|v| v != MODERN_VERSION) {
            c = start()?;
        }
        let ask = |c: &mut Client, deadline| -> Result<Era, McpError> { era_of(&c.exchange("server/discover", with_meta(json!({})), deadline, opt.stop)?) };
        match ask(&mut c, deadline.min(Instant::now() + PROBE)) {
            Ok(Era::Modern(init)) => {
                c.modern = true;
                c.init = init;
                return Ok(c);
            }
            Ok(Era::Legacy) => {}
            // Some older servers end on a request before `initialize`.
            Err(McpError::Closed | McpError::Io(_)) => {
                c.shutdown(Duration::ZERO);
                c = start()?;
            }
            // Slow to start, or it ignores what it does not know.
            Err(McpError::Timeout(_)) => {}
            Err(e) => return Err(e),
        }
        match c.greet("2025-11-25", deadline, opt.stop) {
            Err(e @ McpError::Rpc { .. }) => match ask(&mut c, deadline) {
                Ok(Era::Modern(init)) => {
                    c.modern = true;
                    c.init = init;
                    Ok(c)
                }
                _ => Err(e),
            },
            r => r.map(|_| c),
        }
    }

    /// The older handshake.
    fn greet(&mut self, version: &str, deadline: Instant, stop: Stop) -> Result<(), McpError> {
        let init = result_of(&self.exchange("initialize", hello(version), deadline, stop)?)?;
        let version = init.get("protocolVersion").and_then(Value::as_str).unwrap_or("");
        if !legacy(version) {
            return Err(McpError::Protocol(format!("unsupported protocol version {:?}", version.chars().take(20).collect::<String>())));
        }
        if let Link::Http(h) = &mut self.link {
            h.version(version);
        }
        self.tell(&jsonrpc::notification("notifications/initialized", None), deadline, stop)?;
        self.init = init;
        Ok(())
    }

    pub fn server_info(&self) -> &Value {
        &self.init["serverInfo"]
    }

    pub fn instructions(&self) -> &str {
        self.init.get("instructions").and_then(Value::as_str).unwrap_or("")
    }

    /// The server's process; 0 for a remote one.
    pub fn pid(&self) -> u32 {
        match &self.link {
            Link::Stdio(l) => l.child.id(),
            Link::Http(_) => 0,
        }
    }

    /// Whether the server process still runs (a remote one: nobody knows
    /// before the next request).
    pub fn is_alive(&mut self) -> bool {
        match &mut self.link {
            Link::Stdio(l) => matches!(l.child.try_wait(), Ok(None)),
            Link::Http(_) => true,
        }
    }

    pub fn notify(&mut self, method: &str, params: Option<Value>) -> Result<(), McpError> {
        self.tell(&jsonrpc::notification(method, params), Instant::now() + Duration::from_secs(5), &never)
    }

    fn tell(&mut self, msg: &Value, deadline: Instant, stop: Stop) -> Result<(), McpError> {
        match &mut self.link {
            Link::Stdio(l) => l.write(msg, deadline, stop),
            Link::Http(h) => h.tell(msg, deadline, stop),
        }
    }

    /// Sends a request and waits for its answer for at most `timeout`.
    pub fn request(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value, McpError> {
        self.request_until(method, params, Instant::now() + timeout, &never)
    }

    fn request_until(&mut self, method: &str, params: Value, deadline: Instant, stop: Stop) -> Result<Value, McpError> {
        let params = if self.modern { with_meta(params) } else { params };
        result_of(&self.exchange(method, params, deadline, stop)?)
    }

    /// One request and its whole answer, error or not.
    fn exchange(&mut self, method: &str, params: Value, deadline: Instant, stop: Stop) -> Result<Value, McpError> {
        let id = self.next_id;
        self.next_id += 1;
        let msg = jsonrpc::request(id, method, params);
        let modern = self.modern;
        let r = match &mut self.link {
            Link::Stdio(l) => l.exchange(id, &msg, deadline, stop),
            Link::Http(h) => h.exchange(id, &msg, modern, deadline, stop),
        };
        if let (Err(e @ (McpError::Timeout(_) | McpError::Stopped)), Link::Stdio(l)) = (&r, &mut self.link) {
            let reason = if matches!(e, McpError::Stopped) { "stopped" } else { "timeout" };
            // Not for the greeting, which may not be cancelled.
            if method != "initialize" && method != "server/discover" {
                let _ = l.write(&jsonrpc::notification("notifications/cancelled", Some(json!({ "requestId": id, "reason": reason }))), Instant::now() + Duration::from_millis(100), &never);
            }
        }
        match r {
            Err(McpError::Timeout(_)) => Err(McpError::Timeout(method.to_string())),
            r => r,
        }
    }

    /// Every tool, following `nextCursor` (at most [`MAX_PAGES`] pages), all
    /// within `timeout`.
    pub fn list_tools(&mut self, timeout: Duration) -> Result<Vec<ToolInfo>, McpError> {
        let deadline = Instant::now() + timeout;
        let mut tools: Vec<ToolInfo> = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let params = match &cursor {
                Some(c) => json!({ "cursor": c }),
                None => json!({}),
            };
            let page = self.request_until("tools/list", params, deadline, &never)?;
            let items = page.get("tools").and_then(Value::as_array).ok_or_else(|| McpError::Protocol("tools/list without tools".into()))?;
            for t in items.iter().cloned().filter_map(ToolInfo::from_json) {
                // The first of two with one name is the one a call reaches.
                if !tools.iter().any(|o| o.name == t.name) {
                    tools.push(t);
                }
            }
            match page.get("nextCursor").and_then(Value::as_str) {
                Some(c) if !c.is_empty() && tools.len() < MAX_TOOLS => cursor = Some(c.to_string()),
                _ => break,
            }
        }
        tools.truncate(MAX_TOOLS);
        if let Link::Http(h) = &mut self.link {
            if self.modern {
                h.learn(&mut tools);
            }
        }
        Ok(tools)
    }

    /// Calls tool `name` with `arguments` (an object) and waits up to `timeout`.
    pub fn call(&mut self, name: &str, arguments: Value, timeout: Duration) -> Result<CallResult, McpError> {
        self.call_until(name, arguments, Instant::now() + timeout, &never)
    }

    /// [`Client::call`] that can be given up.
    pub fn call_until(&mut self, name: &str, arguments: Value, deadline: Instant, stop: Stop) -> Result<CallResult, McpError> {
        let r = self.request_until("tools/call", json!({ "name": name, "arguments": arguments }), deadline, stop)?;
        CallResult::from_json(&r)
    }

    /// Ends the server: closes its stdin (MCP's stdio shutdown), waits up to
    /// `grace` for it to exit, then kills it.
    pub fn shutdown(mut self, grace: Duration) {
        self.stop(grace);
    }

    fn stop(&mut self, grace: Duration) {
        match &mut self.link {
            Link::Stdio(l) => l.stop(grace),
            Link::Http(h) => h.end(),
        }
    }
}

/// The end of what one start of a server wrote on stderr.
type Tail = Arc<Mutex<Vec<u8>>>;

/// Keeps the last 2 KB of what a server writes on stderr.
fn keep_tail(mut from: impl Read, to: &Mutex<Vec<u8>>) {
    let mut chunk = [0u8; 4096];
    while let Ok(n @ 1..) = from.read(&mut chunk) {
        if let Ok(mut t) = to.lock() {
            t.extend_from_slice(&chunk[..n]);
            let over = t.len().saturating_sub(2048);
            t.drain(..over);
        }
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        self.stop(Duration::from_millis(200));
    }
}
