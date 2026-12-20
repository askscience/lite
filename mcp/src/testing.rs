//! Helpers for the apps' MCP tests: run `lite-<app> --mcp` in a private home
//! and see the messages it sends to the (absent) window.
//!
//! ```ignore
//! let sb = lite_mcp::testing::Sandbox::new("calculator");
//! let window = sb.listen("lite-calculator");
//! let mut c = sb.start(env!("CARGO_BIN_EXE_lite-calculator"));
//! let r = sb.ok(&mut c, "calculator_eval", serde_json::json!({"expression": "1+1"}));
//! assert_eq!(r["result_text"], "2");
//! assert_eq!(window.messages(), ["refresh"]);
//! ```

use std::os::unix::net::UnixDatagram;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

use serde_json::Value;

use crate::client::Client;

pub const TIMEOUT: Duration = Duration::from_secs(20);

/// A home folder of its own: `HOME`, `XDG_DATA_HOME`, `XDG_CONFIG_HOME`,
/// `XDG_CACHE_HOME` and `XDG_RUNTIME_DIR` all inside one temporary folder,
/// removed on drop.
pub struct Sandbox {
    pub root: PathBuf,
}

impl Sandbox {
    pub fn new(name: &str) -> Self {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!("lite-mcp-sb-{name}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "data", "config", "cache", "run/lite"] {
            std::fs::create_dir_all(root.join(d)).expect("sandbox folder");
        }
        Self { root }
    }

    pub fn home(&self) -> PathBuf {
        self.root.join("home")
    }

    /// `$XDG_DATA_HOME/lite/<app>`: where an app keeps its data.
    pub fn data_dir(&self, app: &str) -> PathBuf {
        self.root.join("data/lite").join(app)
    }

    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join("run")
    }

    /// `program` with the sandbox's environment (and no display).
    pub fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new(program);
        cmd.env("HOME", self.home())
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_CACHE_HOME", self.root.join("cache"))
            .env("XDG_RUNTIME_DIR", self.runtime_dir())
            .env("LANG", "C")
            .env("TZ", "UTC")
            .env_remove("LC_ALL")
            .env_remove("LITE_LANG")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("SWAYSOCK");
        cmd
    }

    /// Starts `<program> --mcp` and initializes it.
    pub fn start(&self, program: &str) -> Client {
        let mut cmd = self.command(program);
        cmd.arg(crate::FLAG);
        Client::start(cmd, TIMEOUT).expect("the MCP server starts")
    }

    /// Calls `tool` and returns its structured result; panics on any error.
    pub fn ok(&self, c: &mut Client, tool: &str, args: Value) -> Value {
        let r = c.call(tool, args, TIMEOUT).unwrap_or_else(|e| panic!("{tool}: {e}"));
        assert!(!r.is_error, "{tool} failed: {}", r.text());
        let text = r.text();
        r.structured.unwrap_or_else(|| serde_json::from_str(&text).expect("JSON text"))
    }

    /// Calls `tool` expecting a tool error; returns its text.
    pub fn err(&self, c: &mut Client, tool: &str, args: Value) -> String {
        let r = c.call(tool, args, TIMEOUT).unwrap_or_else(|e| panic!("{tool}: {e}"));
        assert!(r.is_error, "{tool} should fail, got {}", r.text());
        r.text()
    }

    /// Takes the message socket of app `name`, as its running window would.
    pub fn listen(&self, name: &str) -> Listener {
        let path = self.runtime_dir().join("lite").join(format!("{name}.sock"));
        let _ = std::fs::remove_file(&path);
        let sock = UnixDatagram::bind(&path).expect("message socket");
        sock.set_nonblocking(true).ok();
        Listener { sock }
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A stand-in for a running app: collects the messages sent to it.
pub struct Listener {
    sock: UnixDatagram,
}

impl Listener {
    /// The messages received so far (each taken once).
    pub fn messages(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        while let Ok(n) = self.sock.recv(&mut buf) {
            out.push(String::from_utf8_lossy(&buf[..n]).into_owned());
        }
        out
    }
}

