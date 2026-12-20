//! Servers started on first use and stopped when idle.
//!
//! A client keeps one [`Pool`] for the catalog's apps. [`Pool::call`] starts an
//! app's server when it is not running (and refreshes its cache entry if the
//! program changed), then calls the tool. Nothing runs in the background: the
//! owner calls [`Pool::reap`] from its own timer, waking at
//! [`Pool::next_reap`], and every server idle for [`Pool::idle`] is stopped.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::catalog::{AppEntry, Described};
use crate::client::{CallResult, Client, McpError};

pub const DEFAULT_IDLE: Duration = Duration::from_secs(60);
pub const DEFAULT_START_TIMEOUT: Duration = Duration::from_secs(8);
pub const DEFAULT_CALL_TIMEOUT: Duration = Duration::from_secs(120);
/// How long a stopped server gets to exit after its stdin closes.
pub const STOP_GRACE: Duration = Duration::from_secs(3);

struct Running {
    client: Client,
    last_used: Instant,
}

pub struct Pool {
    entries: Vec<AppEntry>,
    running: HashMap<String, Running>,
    /// A server unused this long is stopped by [`Pool::reap`].
    pub idle: Duration,
    /// Start and `initialize` (and the `tools/list` of a stale cache).
    pub start_timeout: Duration,
    /// One `tools/call`.
    pub call_timeout: Duration,
}

impl Pool {
    pub fn new(entries: Vec<AppEntry>) -> Self {
        Self { entries, running: HashMap::new(), idle: DEFAULT_IDLE, start_timeout: DEFAULT_START_TIMEOUT, call_timeout: DEFAULT_CALL_TIMEOUT }
    }

    pub fn with_idle(mut self, idle: Duration) -> Self {
        self.idle = idle;
        self
    }

    pub fn entries(&self) -> &[AppEntry] {
        &self.entries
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

    /// The running client of `app`, started first when needed.
    pub fn client(&mut self, app: &str) -> Result<&mut Client, McpError> {
        if let Some(r) = self.running.get_mut(app) {
            if !r.client.is_alive() {
                self.running.remove(app);
            }
        }
        if !self.running.contains_key(app) {
            let entry = self.entries.iter().find(|e| e.id == app).ok_or_else(|| McpError::Protocol(format!("unknown app {app}")))?;
            let mut client = Client::spawn(&entry.command(), self.start_timeout)?;
            if entry.cached().is_none() {
                // The program changed since the cache was written: it is running
                // now anyway, so read its tools again.
                if let Ok(tools) = client.list_tools(self.start_timeout) {
                    let _ = entry.store(&Described { init: client.init.clone(), tools });
                }
            }
            self.running.insert(app.to_string(), Running { client, last_used: Instant::now() });
        }
        let r = self.running.get_mut(app).expect("just started");
        r.last_used = Instant::now();
        Ok(&mut r.client)
    }

    /// Calls `tool` of `app` with `arguments`, starting the server if needed.
    /// A server that times out is stopped (it may be stuck); one that closed is
    /// forgotten and started again on the next call.
    pub fn call(&mut self, app: &str, tool: &str, arguments: Value) -> Result<CallResult, McpError> {
        let timeout = self.call_timeout;
        let r = self.client(app)?.call(tool, arguments, timeout);
        match &r {
            Err(McpError::Timeout(_) | McpError::Closed | McpError::Io(_)) => self.stop(app),
            _ => {
                if let Some(run) = self.running.get_mut(app) {
                    run.last_used = Instant::now();
                }
            }
        }
        r
    }

    /// Stops the servers idle for longer than [`Pool::idle`]; how many stopped.
    pub fn reap(&mut self) -> usize {
        let now = Instant::now();
        let idle: Vec<String> = self.running.iter().filter(|(_, r)| now.duration_since(r.last_used) >= self.idle).map(|(k, _)| k.clone()).collect();
        for app in &idle {
            self.stop(app);
        }
        idle.len()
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
