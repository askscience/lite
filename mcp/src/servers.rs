//! The MCP servers there are, and which of them may be used: the one list the
//! chat (so the voice too) and Settings read.
//!
//! Lite's own servers are the installed apps ([`crate::catalog`]); only what
//! the user turned off is stored, so a new app is on by itself. The user's own
//! servers live in the same file, `~/.config/lite/mcp.json` (0600: it holds
//! their keys):
//!
//! ```json
//! {
//!   "off": ["lite-photos"],
//!   "off_tools": {"lite-notes": ["notes_delete"]},
//!   "servers": [
//!     {"id": "files", "name": "Files", "on": true, "ok": "...",
//!      "command": "npx", "args": ["-y", "some-server"], "env": {"KEY": "..."}, "dir": "~/Work"},
//!     {"id": "tracker", "name": "Tracker", "on": true,
//!      "url": "https://example.org/mcp", "headers": {"X-Team": "a"}, "token": "..."}
//!   ],
//!   "allowed": {"files": {"list": "<print of the tool>"}},
//!   "used": ["files"]
//! }
//! ```
//!
//! `ok` is the print of what the user agreed to run (a command) or to reach
//! without encryption: a server whose definition no longer matches it does not
//! start, whoever wrote the file.
//!
//! A server of the user is foreign: its names, descriptions and answers are
//! data. Nothing here ever prints a value of `env`, `headers` or a token.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::catalog::{self, AppEntry, Described};
use crate::client::{Client, McpError, Options, ToolInfo};

/// How long a server of the user may take to start: `npx` and its like
/// download on the first run.
pub const START_TIMEOUT: Duration = Duration::from_secs(60);

/// What stands before the double underscore and the tool, in the name the
/// model reads for a tool of the user's server.
pub const NAME_MAX: usize = 64;

/// How a server of the user is reached.
#[derive(Clone, PartialEq)]
pub enum How {
    /// A program of this computer, over stdio.
    Command {
        command: String,
        args: Vec<String>,
        env: Vec<(String, String)>,
        /// The working folder; empty: the home folder.
        dir: String,
        /// Runs with the system read-only and a home of its own (bubblewrap).
        isolated: bool,
    },
    /// An address, over streamable HTTP (or the older HTTP with SSE).
    Remote {
        url: String,
        headers: Vec<(String, String)>,
        /// Sent as `Authorization: Bearer`.
        token: String,
        /// The app's id at a service that does not hand them out by itself.
        client_id: String,
        client_secret: String,
    },
}

/// A server the user added.
#[derive(Clone, PartialEq)]
pub struct UserServer {
    /// `[a-z0-9-]`, unique, never one of Lite's (`lite-...`).
    pub id: String,
    pub name: String,
    pub on: bool,
    pub how: How,
    /// The [`UserServer::print`] the user agreed to.
    pub ok: String,
}

impl fmt::Debug for UserServer {
    /// Without values of variables, headers or tokens.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserServer").field("id", &self.id).field("on", &self.on).finish_non_exhaustive()
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// The print of a value: equal for equal values, whatever the order of the
/// keys in its objects.
pub fn print(v: &Value) -> String {
    fn feed(v: &Value, h: &mut Sha256) {
        match v {
            Value::Object(o) => {
                let mut keys: Vec<&String> = o.keys().collect();
                keys.sort();
                h.update(b"{");
                for k in keys {
                    h.update(json!(k).to_string());
                    feed(&o[k.as_str()], h);
                }
                h.update(b"}");
            }
            Value::Array(a) => {
                h.update(b"[");
                for v in a {
                    feed(v, h);
                    h.update(b",");
                }
                h.update(b"]");
            }
            v => h.update(v.to_string()),
        }
    }
    let mut h = Sha256::new();
    feed(v, &mut h);
    hex(&h.finalize()[..16])
}

/// The print of a tool as its server lists it: an "always allow" holds for
/// this description only.
pub fn tool_print(t: &ToolInfo) -> String {
    print(&t.raw)
}

impl UserServer {
    pub fn new(name: &str, how: How) -> UserServer {
        UserServer { id: String::new(), name: name.to_string(), on: true, how, ok: String::new() }
    }

    fn definition(&self, secrets: bool) -> Value {
        let pairs = |v: &[(String, String)]| Value::Object(v.iter().map(|(k, v)| (k.clone(), if secrets { json!(v) } else { Value::Null })).collect());
        match &self.how {
            How::Command { command, args, env, dir, isolated } => json!({"command": command, "args": args, "env": pairs(env), "dir": dir, "isolated": isolated}),
            How::Remote { url, headers, token, client_id, .. } => json!({"url": url, "headers": pairs(headers), "token": if secrets { json!(token) } else { json!(!token.is_empty()) }, "client_id": client_id}),
        }
    }

    /// The print of what runs or is reached.
    pub fn print(&self) -> String {
        print(&self.definition(true))
    }

    /// The print the description cache goes by: no secret goes into it.
    pub fn cache_key(&self) -> String {
        print(&self.definition(false))
    }

    /// Whether the user must agree before this is used: a command always, an
    /// address when it is not encrypted.
    pub fn needs_ok(&self) -> bool {
        match &self.how {
            How::Command { .. } => self.ok != self.print(),
            How::Remote { url, .. } => crate::url::Url::parse(url).is_ok_and(|u| !u.https && !u.loopback()) && self.ok != self.print(),
        }
    }

    /// The user agreed to this definition.
    pub fn agree(&mut self) {
        self.ok = self.print();
    }

    /// The exact command, one word per item, quoted for reading only.
    pub fn command_line(&self) -> String {
        match &self.how {
            How::Command { command, args, .. } => std::iter::once(command).chain(args).map(|w| quote(w)).collect::<Vec<_>>().join(" "),
            How::Remote { url, .. } => url.clone(),
        }
    }

    /// One line for a list: the command's name and what it runs, or the host.
    pub fn summary(&self) -> String {
        match &self.how {
            How::Command { .. } => self.command_line(),
            How::Remote { url, .. } => crate::url::Url::parse(url).map(|u| u.host).unwrap_or_default(),
        }
    }

    pub fn remote(&self) -> bool {
        matches!(self.how, How::Remote { .. })
    }

    /// The values that must never be shown.
    fn secrets(&self) -> Vec<String> {
        let mut v: Vec<String> = match &self.how {
            How::Command { env, .. } => env.iter().map(|(_, v)| v.clone()).collect(),
            How::Remote { headers, token, client_secret, .. } => headers
                .iter()
                .flat_map(|(_, v)| [v.clone(), v.split_once(' ').map(|x| x.1.to_string()).unwrap_or_default()])
                .chain([token.clone(), client_secret.clone()])
                .collect(),
        };
        v.extend(crate::signin::secrets(&self.id));
        // Shorter values ("1", "true", "en") are not secrets and would tear texts apart.
        v.retain(|s| s.len() >= 6);
        v.sort_by_key(|s| std::cmp::Reverse(s.len()));
        v
    }

    /// `text` without this server's secrets, should it repeat one.
    pub fn redact(&self, text: &str) -> String {
        self.secrets().iter().fold(text.to_string(), |t, s| if t.contains(s.as_str()) { t.replace(s.as_str(), "***") } else { t })
    }

    pub(crate) fn redact_json(&self, v: &mut Value) {
        fn walk(v: &mut Value, secrets: &[String]) {
            match v {
                Value::String(t) => {
                    for s in secrets {
                        if t.contains(s.as_str()) {
                            *t = t.replace(s.as_str(), "***");
                        }
                    }
                }
                Value::Array(a) => a.iter_mut().for_each(|v| walk(v, secrets)),
                Value::Object(o) => o.values_mut().for_each(|v| walk(v, secrets)),
                _ => {}
            }
        }
        let secrets = self.secrets();
        if !secrets.is_empty() {
            walk(v, &secrets);
        }
    }

    /// The program is there (a remote server: always).
    pub fn found(&self) -> bool {
        match &self.how {
            How::Command { command, dir, .. } => crate::client::find_program(command, dir).is_ok(),
            How::Remote { .. } => true,
        }
    }

    fn cache_file(&self, what: &str) -> PathBuf {
        catalog::cache_dir().join(format!("user-{}.{what}", self.id))
    }

    /// What the server said about itself last time, if it is still this server.
    pub fn cached(&self) -> Option<Described> {
        let v: Value = serde_json::from_slice(&std::fs::read(self.cache_file("json")).ok()?).ok()?;
        if v["key"] != self.cache_key() {
            return None;
        }
        let tools = v.get("tools")?.as_array()?.iter().cloned().filter_map(ToolInfo::from_json).collect();
        Some(Described { init: v.get("initialize")?.clone(), tools })
    }

    pub fn store(&self, d: &Described) -> io::Result<()> {
        let mut init = d.init.clone();
        let mut tools: Vec<Value> = d.tools.iter().map(|t| t.raw.clone()).collect();
        self.redact_json(&mut init);
        tools.iter_mut().for_each(|t| self.redact_json(t));
        let v = json!({"key": self.cache_key(), "initialize": init, "tools": tools});
        write_private(&self.cache_file("json"), v.to_string().as_bytes())
    }

    /// Remembers how the last start ended (`None`: well), for the list's state.
    pub fn note(&self, kind: Option<&str>) {
        let f = self.cache_file("err");
        let _ = match kind {
            Some(k) => write_private(&f, format!("{} {k}", self.cache_key()).as_bytes()),
            None => std::fs::remove_file(f),
        };
    }

    /// The kind of error the last start ended with ([`McpError::kind`]).
    pub fn last_error(&self) -> Option<String> {
        let t = std::fs::read_to_string(self.cache_file("err")).ok()?;
        let (key, kind) = t.split_once(' ')?;
        (key == self.cache_key()).then(|| kind.to_string())
    }

    /// Forgets what is cached about it.
    fn forget(&self) {
        for w in ["json", "err"] {
            let _ = std::fs::remove_file(self.cache_file(w));
        }
        if valid_id(&self.id) {
            let _ = std::fs::remove_dir_all(crate::client::private_home(&self.id));
        }
    }

    /// Starts it or connects to it and reads its tools, then ends it. The
    /// result is cached and noted.
    pub fn describe(&self, opt: Options) -> Result<Described, McpError> {
        let r = Client::connect(self, opt).and_then(|mut c| {
            let tools = c.list_tools(opt.timeout)?;
            let d = Described { init: std::mem::take(&mut c.init), tools };
            c.shutdown(Duration::from_secs(1));
            Ok(d)
        });
        match &r {
            Ok(d) => {
                let _ = self.store(d);
                self.note(None);
            }
            Err(McpError::Stopped) => {}
            Err(e) => self.note(Some(e.kind())),
        }
        r
    }

    fn from_json(v: &Value) -> Option<UserServer> {
        let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let pairs = |k: &str| -> Vec<(String, String)> {
            v.get(k).and_then(Value::as_object).map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect()).unwrap_or_default()
        };
        let how = if v.get("command").is_some() {
            How::Command {
                command: s("command"),
                args: v.get("args").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default(),
                env: pairs("env"),
                dir: s("dir"),
                isolated: v["isolated"] == true,
            }
        } else {
            v.get("url")?;
            How::Remote { url: s("url"), headers: pairs("headers"), token: s("token"), client_id: s("client_id"), client_secret: s("client_secret") }
        };
        let id = s("id");
        valid_id(&id).then(|| UserServer { id, name: s("name"), on: v["on"] == true, how, ok: s("ok") })
    }

    fn to_json(&self) -> Value {
        let map = |v: &[(String, String)]| Value::Object(v.iter().map(|(k, v)| (k.clone(), json!(v))).collect::<Map<_, _>>());
        let mut o = json!({"id": self.id, "name": self.name, "on": self.on, "ok": self.ok});
        match &self.how {
            How::Command { command, args, env, dir, isolated } => {
                o["command"] = json!(command);
                o["args"] = json!(args);
                o["env"] = map(env);
                o["dir"] = json!(dir);
                o["isolated"] = json!(isolated);
            }
            How::Remote { url, headers, token, client_id, client_secret } => {
                o["url"] = json!(url);
                o["headers"] = map(headers);
                o["token"] = json!(token);
                o["client_id"] = json!(client_id);
                o["client_secret"] = json!(client_secret);
            }
        }
        o
    }
}

/// A character that shows nothing or turns the direction of what follows.
fn unseen(c: char) -> bool {
    c.is_control() || matches!(c, '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
}

/// A word of a command as a person would type it; never given to a shell.
pub fn quote(w: &str) -> String {
    let plain = !w.is_empty() && w.chars().all(|c| c.is_alphanumeric() || "-_./:=@%+,~".contains(c));
    if plain {
        w.to_string()
    } else {
        // Such characters would hide or move what is shown.
        let shown: String = w.chars().map(|c| if unseen(c) { '\u{fffd}' } else { c }).collect();
        format!("'{}'", shown.replace('\'', "'\\''"))
    }
}

/// The words of a typed command: spaces part them, quotes and a backslash keep
/// them together. Nothing is expanded.
pub fn words(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut cur, mut open, mut q) = (String::new(), false, None);
    let mut it = line.chars();
    while let Some(c) = it.next() {
        match (q, c) {
            (Some(k), c) if c == k => q = None,
            (Some('"') | None, '\\') => {
                open = true;
                match it.next() {
                    // A line that goes on.
                    Some('\n') => {}
                    Some(n) => cur.push(n),
                    None => {}
                }
            }
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                q = Some(c);
                open = true;
            }
            (None, c) if c.is_whitespace() => {
                if open || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    open = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if open || !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && !id.starts_with("lite-") && id != "lite" && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// A free id made of `name`.
fn new_id(name: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let mut s = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c.to_ascii_lowercase());
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
        if s.len() >= 24 {
            break;
        }
    }
    let mut s = s.trim_matches('-').to_string();
    if s.is_empty() {
        s = "server".into();
    }
    if s == "lite" || s.starts_with("lite-") {
        s = format!("my-{s}");
    }
    let mut id = s.clone();
    let mut n = 2;
    while taken(&id) {
        id = format!("{s}-{n}");
        n += 1;
    }
    id
}

/// What the file says: what is off, the user's servers, what they allowed.
#[derive(Clone, Default, PartialEq)]
pub struct Choices {
    pub off: BTreeSet<String>,
    pub off_tools: BTreeMap<String, BTreeSet<String>>,
    pub servers: Vec<UserServer>,
    /// "Always allow this tool": the tool's print, per server.
    pub allowed: BTreeMap<String, BTreeMap<String, String>>,
    /// The user's servers whose first use was agreed to.
    pub used: BTreeSet<String>,
}

/// `$XDG_CONFIG_HOME/lite`, else `~/.config/lite`.
pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()).map(PathBuf::from);
    base.unwrap_or_else(|| crate::client::home().join(".config")).join("lite")
}

pub fn file() -> PathBuf {
    config_dir().join("mcp.json")
}

/// Writes `data` to `path`, readable by its owner only from the first moment.
pub(crate) fn write_private(path: &Path, data: &[u8]) -> io::Result<()> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    use std::sync::atomic::{AtomicU32, Ordering};
    static N: AtomicU32 = AtomicU32::new(0);
    let tmp = path.with_extension(format!("tmp{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_file(&tmp);
    let r = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp).and_then(|mut f| {
        f.write_all(data)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    });
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

/// Holds `<name>.lock` in Lite's settings folder until dropped.
pub(crate) fn lock(name: &str) -> io::Result<std::fs::File> {
    let dir = config_dir();
    std::fs::create_dir_all(&dir)?;
    let f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).mode(0o600).open(dir.join(format!(".{name}.lock")))?;
    rustix::fs::flock(&f, rustix::fs::FlockOperation::LockExclusive)?;
    Ok(f)
}

/// What tells one state of the file from another.
pub type Stamp = Option<(u64, i64, i64, u64)>;

pub fn stamp() -> Stamp {
    std::fs::metadata(file()).ok().map(|m| (m.ino(), m.mtime(), m.mtime_nsec(), m.size()))
}

impl Choices {
    /// Reads the file. A missing one: everything on, no server added. One that
    /// cannot be read is an error, so nothing the user turned off comes back.
    pub fn load() -> io::Result<Choices> {
        let text = match std::fs::read(file()) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Choices::default()),
            Err(e) => return Err(e),
        };
        // Without serde's message: it could quote a piece of the file.
        let v: Value = serde_json::from_slice(&text).ok().filter(Value::is_object).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "mcp.json is not valid"))?;
        let set = |v: &Value| -> BTreeSet<String> { v.as_array().map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default() };
        let obj = |k: &str| v.get(k).and_then(Value::as_object).cloned().unwrap_or_default();
        let mut c = Choices {
            off: set(&v["off"]),
            off_tools: obj("off_tools").iter().map(|(k, v)| (k.clone(), set(v))).collect(),
            servers: Vec::new(),
            allowed: obj("allowed")
                .iter()
                .map(|(k, v)| (k.clone(), v.as_object().map(|o| o.iter().filter_map(|(t, p)| Some((t.clone(), p.as_str()?.to_string()))).collect()).unwrap_or_default()))
                .collect(),
            used: set(&v["used"]),
        };
        for s in v["servers"].as_array().into_iter().flatten().filter_map(UserServer::from_json) {
            if c.user(&s.id).is_none() {
                c.servers.push(s);
            }
        }
        Ok(c)
    }

    /// [`Choices::load`]; a file that cannot be read is set aside as
    /// `mcp.json.bad` and reported (`true`), so that the user can start again.
    pub fn load_or_set_aside() -> (Choices, bool) {
        match Choices::load() {
            Ok(c) => (c, false),
            Err(_) => {
                let _ = std::fs::rename(file(), config_dir().join("mcp.json.bad"));
                (Choices::default(), true)
            }
        }
    }

    fn save(&self) -> io::Result<()> {
        let v = json!({
            "off": self.off,
            "off_tools": self.off_tools,
            "servers": self.servers.iter().map(UserServer::to_json).collect::<Vec<_>>(),
            "allowed": self.allowed,
            "used": self.used,
        });
        write_private(&file(), serde_json::to_string_pretty(&v).map_err(io::Error::other)?.as_bytes())
    }

    /// Changes the file under a lock, so that the chat and Settings never undo
    /// each other. Returns what it holds now.
    pub fn edit<R>(f: impl FnOnce(&mut Choices) -> R) -> io::Result<(Choices, R)> {
        let _lock = lock("mcp")?;
        let mut c = Choices::load()?;
        let old = c.clone();
        let r = f(&mut c);
        c.off_tools.retain(|_, t| !t.is_empty());
        if c != old {
            c.save()?;
        }
        Ok((c, r))
    }

    pub fn user(&self, id: &str) -> Option<&UserServer> {
        self.servers.iter().find(|s| s.id == id)
    }

    pub fn user_mut(&mut self, id: &str) -> Option<&mut UserServer> {
        self.servers.iter_mut().find(|s| s.id == id)
    }

    /// Whether server `id` may run.
    pub fn is_on(&self, id: &str) -> bool {
        match self.user(id) {
            Some(s) => s.on && !s.needs_ok(),
            None => !self.off.contains(id),
        }
    }

    pub fn tool_on(&self, id: &str, tool: &str) -> bool {
        !self.off_tools.get(id).is_some_and(|t| t.contains(tool))
    }

    pub fn set_on(&mut self, id: &str, on: bool) {
        if let Some(s) = self.user_mut(id) {
            s.on = on;
        } else if on {
            self.off.remove(id);
        } else {
            self.off.insert(id.to_string());
        }
    }

    pub fn set_tool(&mut self, id: &str, tool: &str, on: bool) {
        let t = self.off_tools.entry(id.to_string()).or_default();
        if on {
            t.remove(tool);
        } else {
            t.insert(tool.to_string());
        }
    }

    /// Adds a server, or replaces the one with its id; returns the id. What
    /// was allowed to an earlier definition is no longer.
    pub fn put(&mut self, mut s: UserServer) -> String {
        if s.name.trim().is_empty() {
            s.name = match &s.how {
                How::Command { command, .. } => command.rsplit('/').next().unwrap_or("").to_string(),
                How::Remote { .. } => s.summary(),
            };
        }
        s.name = s.name.trim().chars().filter(|c| !c.is_control()).take(60).collect();
        if let Some(i) = self.servers.iter().position(|o| o.id == s.id) {
            if self.servers[i].print() != s.print() {
                self.disallow(&s.id);
            }
            self.servers[i] = s.clone();
            return s.id;
        }
        s.id = new_id(&s.name, &|id| self.user(id).is_some());
        self.disallow(&s.id);
        self.off_tools.remove(&s.id);
        self.servers.push(s.clone());
        s.id
    }

    /// Removes a server of the user with all that was kept about it.
    pub fn remove(&mut self, id: &str) {
        if let Some(i) = self.servers.iter().position(|s| s.id == id) {
            self.servers.remove(i).forget();
            self.disallow(id);
            self.off_tools.remove(id);
            crate::signin::forget(id);
        }
    }

    /// Asks again before every tool of `id`.
    pub fn disallow(&mut self, id: &str) {
        self.allowed.remove(id);
        self.used.remove(id);
    }

    pub fn allow(&mut self, id: &str, t: &ToolInfo) {
        self.allowed.entry(id.to_string()).or_default().insert(t.name.clone(), tool_print(t));
    }

    /// Whether a call of tool `t` of the user's server `id` must ask. A tool
    /// allowed for good, as it was then, does not. "Read-only" is what the
    /// server says about itself, so it counts only once the server was agreed to.
    pub fn asks(&self, id: &str, t: &ToolInfo) -> bool {
        let allowed = self.allowed.get(id).and_then(|a| a.get(&t.name)).is_some_and(|p| *p == tool_print(t));
        !(allowed || t.read_only() && self.used.contains(id))
    }
}

/// One server of the list.
#[derive(Clone, Debug)]
pub enum Server {
    App(AppEntry),
    User(UserServer),
}

impl Server {
    pub fn id(&self) -> &str {
        match self {
            Server::App(e) => &e.id,
            Server::User(s) => &s.id,
        }
    }

    pub fn name(&self) -> &str {
        match self {
            Server::App(e) => &e.name,
            Server::User(s) => &s.name,
        }
    }

    pub fn summary(&self) -> String {
        match self {
            Server::App(e) => e.summary.clone(),
            Server::User(s) => s.summary(),
        }
    }

    pub fn cached(&self) -> Option<Described> {
        match self {
            Server::App(e) => e.cached(),
            Server::User(s) => s.cached(),
        }
    }
}

/// Every server there is, on or not: Lite's apps by name, then the user's in
/// the order they were added.
pub fn all(lang: &str, choices: &Choices) -> Vec<Server> {
    let mut apps = catalog::discover(lang);
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps.into_iter().map(Server::App).chain(choices.servers.iter().cloned().map(Server::User)).collect()
}

/// The name the model reads for tool `tool` of the user's server `id`: always
/// prefixed, so that it can never stand for a tool of Lite or another server.
pub fn model_name(id: &str, tool: &str, taken: &dyn Fn(&str) -> bool) -> String {
    let clean: String = tool.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    let full = format!("{}__{clean}", id.replace('-', "_"));
    if full.len() <= NAME_MAX && clean == tool && !taken(&full) {
        return full;
    }
    let mark = &print(&json!([id, tool]))[..8];
    format!("{}_{mark}", &full[..full.len().min(NAME_MAX - 9)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(cmd: &str, args: &[&str]) -> How {
        How::Command { command: cmd.into(), args: args.iter().map(|s| s.to_string()).collect(), env: vec![("KEY".into(), "sekret-value".into())], dir: String::new(), isolated: false }
    }

    #[test]
    fn ids_and_names_never_stand_for_lites() {
        let mut c = Choices::default();
        assert_eq!(c.put(UserServer::new("Lite Notes", command("x", &[]))), "my-lite-notes");
        assert_eq!(c.put(UserServer::new("Файлы", command("x", &[]))), "server");
        assert_eq!(c.put(UserServer::new("Files!", command("x", &[]))), "files");
        assert_eq!(c.put(UserServer::new("files", command("x", &[]))), "files-2");
        assert_eq!(c.put(UserServer::new("", command("/usr/bin/npx", &[]))), "npx");
        let none = |_: &str| false;
        assert_eq!(model_name("my-files", "read", &none), "my_files__read");
        let long = model_name("files", &"a".repeat(100), &none);
        assert_eq!(long.len(), NAME_MAX);
        assert_ne!(model_name("files", "a.b", &none), model_name("files", "a_b", &none));
        assert_ne!(model_name("a-b", "x", &|n| n == "a_b__x"), "a_b__x");
    }

    #[test]
    fn agreement_holds_for_one_definition() {
        let mut s = UserServer::new("x", command("prog", &["a"]));
        assert!(s.needs_ok());
        s.agree();
        assert!(!s.needs_ok());
        s.how = command("prog", &["b"]);
        assert!(s.needs_ok());
        let remote = |url: &str| UserServer::new("r", How::Remote { url: url.into(), headers: vec![], token: String::new(), client_id: String::new(), client_secret: String::new() });
        assert!(!remote("https://example.org/mcp").needs_ok());
        assert!(!remote("http://127.0.0.1:8000/mcp").needs_ok());
        assert!(remote("http://192.168.1.9/mcp").needs_ok());
    }

    #[test]
    fn a_read_only_claim_counts_after_the_first_yes() {
        let t = |d: &str, ro: bool| ToolInfo::from_json(json!({"name": "t", "description": d, "annotations": {"readOnlyHint": ro}})).unwrap();
        let mut c = Choices::default();
        assert!(c.asks("x", &t("reads", true)) && c.asks("x", &t("acts", false)));
        c.used.insert("x".into());
        assert!(!c.asks("x", &t("reads", true)) && c.asks("x", &t("acts", false)));
        c.allow("x", &t("acts", false));
        assert!(!c.asks("x", &t("acts", false)));
        // Another description under the same name: asked again.
        assert!(c.asks("x", &t("acts otherwise", false)));
        // Another program behind the same server: all of it asked again.
        let id = c.put(UserServer::new("srv", command("a", &[])));
        c.used.insert(id.clone());
        let mut s = c.user(&id).unwrap().clone();
        s.how = command("b", &[]);
        c.put(s);
        assert!(!c.used.contains(&id));
    }

    #[test]
    fn secrets_are_taken_out() {
        let s = UserServer::new("x", command("prog", &[]));
        assert_eq!(s.redact("bad key sekret-value!"), "bad key ***!");
        assert!(!format!("{s:?}").contains("sekret"));
        let mut v = json!({"a": ["x sekret-value"]});
        s.redact_json(&mut v);
        assert_eq!(v, json!({"a": ["x ***"]}));
        assert!(!s.cache_key().is_empty());
        let other = UserServer::new("x", How::Command { command: "prog".into(), args: vec![], env: vec![("KEY".into(), "other".into())], dir: String::new(), isolated: false });
        assert_eq!(s.cache_key(), other.cache_key());
        assert_ne!(s.print(), other.print());
    }

    #[test]
    fn a_typed_command_becomes_words() {
        assert_eq!(words(r#"npx -y "a b" 'c "d"' e\ f "" $HOME;x"#), ["npx", "-y", "a b", "c \"d\"", "e f", "", "$HOME;x"]);
        assert_eq!(words("docker run \\\n -i x"), ["docker", "run", "-i", "x"]);
        assert_eq!(quote("a b"), "'a b'");
        assert_eq!(quote("--x=/a/b"), "--x=/a/b");
        assert!(!quote("a\u{1b}[2K").contains('\u{1b}'));
    }
}
