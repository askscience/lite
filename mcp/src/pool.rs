//! Servers started on first use and stopped when idle, and the one place where
//! calls run: what is off in Settings does not get past it.
//!
//! A client keeps one [`Pool`]. [`Pool::call`] reads the user's choices again
//! when their file changed ([`crate::servers`]), refuses a server or tool that
//! is off, starts the server when it is not running, then calls the tool.
//! Nothing runs in the background: the owner calls [`Pool::reap`] from its own
//! timer, waking at [`Pool::next_reap`], and every server idle for
//! [`Pool::idle`], turned off or changed is stopped.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::catalog::{AppEntry, Described};
use crate::client::{never, CallResult, Client, McpError, Options, Stop};
use crate::servers::{self, Choices, Stamp, UserServer, START_TIMEOUT};

pub const DEFAULT_IDLE: Duration = Duration::from_secs(60);
pub const DEFAULT_START_TIMEOUT: Duration = Duration::from_secs(8);
pub const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a stopped server gets to exit after its stdin closes.
pub const STOP_GRACE: Duration = Duration::from_secs(3);

struct Running {
    client: Client,
    last_used: Instant,
    /// The definition a server of the user was started from.
    print: String,
}

pub struct Pool {
    entries: Vec<AppEntry>,
    running: HashMap<String, Running>,
    /// The choices as last read; `None`: the file could not be read, and
    /// nothing runs, for nobody knows what is off.
    choices: Option<Choices>,
    stamp: Option<Stamp>,
    /// A server unused this long is stopped by [`Pool::reap`].
    pub idle: Duration,
    /// Start and `initialize` (and the `tools/list` of a stale cache).
    pub start_timeout: Duration,
    /// One `tools/call`.
    pub call_timeout: Duration,
}

impl Pool {
    pub fn new(entries: Vec<AppEntry>) -> Self {
        Self {
            entries,
            running: HashMap::new(),
            choices: None,
            stamp: None,
            idle: DEFAULT_IDLE,
            start_timeout: DEFAULT_START_TIMEOUT,
            call_timeout: DEFAULT_CALL_TIMEOUT,
        }
    }

    pub fn with_idle(mut self, idle: Duration) -> Self {
        self.idle = idle;
        self
    }

    pub fn entries(&self) -> &[AppEntry] {
        &self.entries
    }

    /// The apps as they are installed now.
    pub fn set_entries(&mut self, entries: Vec<AppEntry>) {
        self.entries = entries;
    }

    pub fn entry(&self, app: &str) -> Option<&AppEntry> {
        self.entries.iter().find(|e| e.id == app)
    }

    /// Every app's description from the cache, starting (and stopping) only the
    /// servers whose cache is missing or stale. Apps that fail are left out and
    /// reported on stderr.
    pub fn describe_all(&self) -> Vec<(&AppEntry, Described)> {
        self.entries
            .iter()
            .filter_map(|e| match e.describe(self.start_timeout) {
                Ok(d) => Some((e, d)),
                Err(err) => {
                    eprintln!("lite-mcp: {}: {err}", e.id);
                    None
                }
            })
            .collect()
    }

    /// The ids of the servers running now.
    pub fn running(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self.running.keys().map(String::as_str).collect();
        ids.sort_unstable();
        ids
    }

    fn choices(&mut self) -> Result<&Choices, McpError> {
        let now = servers::stamp();
        if self.stamp != Some(now) {
            self.choices = Choices::load().ok();
            self.stamp = Some(now);
        }
        self.choices.as_ref().ok_or(McpError::Off)
    }

    /// The server `id` may be used (and `tool` of it); the user's definition
    /// when it is not one of Lite's.
    fn gate(&mut self, id: &str, tool: Option<&str>) -> Result<Option<UserServer>, McpError> {
        let c = self.choices()?;
        let user = c.user(id).cloned();
        if user.as_ref().is_some_and(|s| s.on && s.needs_ok()) {
            return Err(McpError::Approval);
        }
        if !c.is_on(id) || tool.is_some_and(|t| !c.tool_on(id, t)) {
            return Err(McpError::Off);
        }
        if user.is_none() && self.entry(id).is_none() {
            return Err(McpError::Protocol(format!("unknown app {id}")));
        }
        Ok(user)
    }

    /// The running client of `app`, started first when needed.
    pub fn client(&mut self, app: &str) -> Result<&mut Client, McpError> {
        self.client_until(app, &never)
    }

    fn client_until(&mut self, app: &str, stop: Stop) -> Result<&mut Client, McpError> {
        let user = match self.gate(app, None) {
            Ok(u) => u,
            Err(e) => {
                self.stop(app);
                return Err(e);
            }
        };
        let print = user.as_ref().map(UserServer::print).unwrap_or_default();
        if let Some(r) = self.running.get_mut(app) {
            if !r.client.is_alive() || r.print != print {
                self.running.remove(app);
            }
        }
        if !self.running.contains_key(app) {
            let client = match &user {
                Some(s) => self.start_user(s, stop)?,
                None => self.start_app(app)?,
            };
            self.running.insert(app.to_string(), Running { client, last_used: Instant::now(), print });
        }
        let r = self.running.get_mut(app).expect("just started");
        r.last_used = Instant::now();
        Ok(&mut r.client)
    }

    fn start_app(&self, app: &str) -> Result<Client, McpError> {
        let entry = self.entry(app).ok_or_else(|| McpError::Protocol(format!("unknown app {app}")))?;
        let mut client = Client::spawn(&entry.command(), self.start_timeout)?;
        if entry.cached().is_none() {
            // The program changed since the cache was written: it is running
            // now anyway, so read its tools again.
            if let Ok(tools) = client.list_tools(self.start_timeout) {
                let _ = entry.store(&Described { init: client.init.clone(), tools });
            }
        }
        Ok(client)
    }

    /// Starts a server of the user and reads its tools: they may be others
    /// than last time.
    fn start_user(&self, s: &UserServer, stop: Stop) -> Result<Client, McpError> {
        let opt = Options { timeout: START_TIMEOUT, stop, errors: None };
        let r = Client::connect(s, opt).and_then(|mut c| {
            let tools = c.list_tools(START_TIMEOUT)?;
            let d = Described { init: c.init.clone(), tools };
            if s.cached().as_ref() != Some(&d) {
                let _ = s.store(&d);
            }
            Ok(c)
        });
        match &r {
            Ok(_) => s.note(None),
            Err(McpError::Stopped) => {}
            Err(e) => s.note(Some(e.kind())),
        }
        r
    }

    /// Starts `app` when it is not running and returns what it says about
    /// itself now: for a server of the user that was never described.
    pub fn describe(&mut self, app: &str, stop: Stop) -> Result<Described, McpError> {
        self.client_until(app, stop)?;
        let Some(s) = self.gate(app, None)? else {
            return self.entry(app).ok_or(McpError::Off)?.describe(self.start_timeout);
        };
        s.cached().ok_or(McpError::Closed)
    }

    /// Calls `tool` of `app` with `arguments`, starting the server if needed.
    pub fn call(&mut self, app: &str, tool: &str, arguments: Value) -> Result<CallResult, McpError> {
        self.call_until(app, tool, arguments, &never)
    }

    /// [`Pool::call`] that can be given up. A server that times out is stopped
    /// (it may be stuck), as is one whose call was given up; one that closed is
    /// forgotten and started again on the next call.
    pub fn call_until(&mut self, app: &str, tool: &str, arguments: Value, stop: Stop) -> Result<CallResult, McpError> {
        let user = self.gate(app, Some(tool))?;
        let timeout = self.call_timeout;
        // Turned off or changed while a call runs: that call ends too.
        let (then, print) = (servers::stamp(), user.as_ref().map(UserServer::print));
        let gone = || print.is_some() && servers::stamp() != then && !Choices::load().is_ok_and(|c| c.is_on(app) && c.tool_on(app, tool) && c.user(app).map(UserServer::print) == print);
        let halt = || stop() || gone();
        let mut r = self.client_until(app, &halt).and_then(|c| c.call_until(tool, arguments, Instant::now() + timeout, &halt));
        if matches!(r, Err(McpError::Stopped)) && !stop() {
            self.stop(app);
            return Err(McpError::Off);
        }
        match &r {
            // Stuck, or given up: it is not waited for.
            Err(McpError::Timeout(_) | McpError::Stopped) => {
                if let Some(run) = self.running.remove(app) {
                    run.client.shutdown(Duration::from_millis(300));
                }
            }
            Err(McpError::Closed | McpError::Io(_) | McpError::Unreachable(_) | McpError::SignIn) => self.stop(app),
            _ => {
                if let Some(run) = self.running.get_mut(app) {
                    run.last_used = Instant::now();
                }
            }
        }
        if let Some(s) = &user {
            // What a server of the user says never carries its own secrets.
            match &mut r {
                Ok(c) => {
                    c.content.iter_mut().for_each(|v| s.redact_json(v));
                    c.structured.iter_mut().for_each(|v| s.redact_json(v));
                }
                Err(McpError::Rpc { message, .. }) => *message = s.redact(message),
                Err(e @ (McpError::SignIn | McpError::Unreachable(_))) => s.note(Some(e.kind())),
                Err(_) => {}
            }
        }
        r
    }

    /// Stops the servers that are no longer on, or defined otherwise.
    pub fn sync(&mut self) -> usize {
        let gone: Vec<String> = self.running.keys().cloned().collect();
        let gone: Vec<String> = gone
            .into_iter()
            .filter(|id| match self.gate(id, None) {
                Ok(user) => user.map(|s| s.print()).unwrap_or_default() != self.running[id].print,
                Err(_) => true,
            })
            .collect();
        for app in &gone {
            self.stop(app);
        }
        gone.len()
    }

    /// Stops the servers idle for longer than [`Pool::idle`] and those turned
    /// off; how many stopped.
    pub fn reap(&mut self) -> usize {
        let off = self.sync();
        let now = Instant::now();
        let idle: Vec<String> = self.running.iter().filter(|(_, r)| now.duration_since(r.last_used) >= self.idle).map(|(k, _)| k.clone()).collect();
        for app in &idle {
            self.stop(app);
        }
        off + idle.len()
    }

    /// When the next server becomes idle, for the owner's timer.
    pub fn next_reap(&self) -> Option<Instant> {
        self.running.values().map(|r| r.last_used + self.idle).min()
    }

    pub fn stop(&mut self, app: &str) {
        if let Some(r) = self.running.remove(app) {
            r.client.shutdown(STOP_GRACE);
        }
    }

    pub fn stop_all(&mut self) {
        for (_, r) in self.running.drain() {
            r.client.shutdown(STOP_GRACE);
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.stop_all();
    }
}
