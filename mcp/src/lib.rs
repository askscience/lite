//! The Model Context Protocol (MCP) for Lite: the apps' own servers (revision
//! 2025-06-18 over stdio) and the servers a user adds (any revision up to
//! 2026-07-28, over stdio or HTTP).
//!
//! Every Lite app can serve its tools to an AI client with `lite-<app> --mcp`:
//! JSON-RPC 2.0 messages, one per line, on stdin and stdout. This crate holds
//! both sides, without an async runtime:
//!
//! - [`server`]: an app declares its tools ([`Tool`]) and calls [`serve_stdio`].
//! - [`client`]: start a server command or reach a remote one ([`http`],
//!   [`signin`]), list tools, call one with a timeout, shut it down.
//! - [`servers`]: which servers there are and which may be used, for the chat and
//!   Settings alike; [`import`]: servers from pasted text.
//! - [`catalog`]: the apps that serve MCP, found in installed desktop entries
//!   (`X-Lite-MCP=--mcp`), with their tool lists cached on disk so a client can
//!   index every tool without starting every server.
//! - [`pool`]: servers started on the first call and stopped after an idle time.
//! - [`testing`]: a private home to test an app's server in.
//!
//! See `docs/mcp.md`.

pub mod args;
pub mod catalog;
pub mod client;
mod curl;
pub mod http;
pub mod import;
pub mod jsonrpc;
pub mod pool;
pub mod server;
pub mod servers;
pub mod signin;
pub mod testing;
pub mod url;

pub use args::Args;
pub use catalog::{AppEntry, Described};
pub use client::{CallResult, Client, McpError, ToolInfo};
pub use pool::Pool;
pub use servers::{Choices, Server, UserServer};
pub use server::{serve, serve_stdio, Annotations, ServerInfo, Tool, ToolError};

/// The protocol revision this crate speaks first.
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// Revisions a server accepts from a client; anything else is answered with
/// [`PROTOCOL_VERSION`] (the client then decides whether to go on).
pub const SUPPORTED_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// The stateless revision, which a server of the user may speak.
pub const MODERN_VERSION: &str = "2026-07-28";

/// The command-line flag that turns a Lite app into its MCP server.
pub const FLAG: &str = "--mcp";

/// The desktop entry key naming the arguments that start an app's server.
pub const DESKTOP_KEY: &str = "X-Lite-MCP";

/// Writes a file a tool was asked for, and never over another: a taken name gets a
/// number, `name (2).ext`. Returns the path it wrote.
pub fn write_new(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let ext = path.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let mut to = path.to_path_buf();
    for n in 2..10_000 {
        // A link counts as taken too, also one that leads nowhere.
        match std::fs::OpenOptions::new().write(true).create_new(true).open(&to) {
            Ok(mut f) => return f.write_all(bytes).map(|_| to),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => to = path.with_file_name(format!("{stem} ({n}){ext}")),
            Err(e) => return Err(e),
        }
    }
    Err(std::io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_new_file_never_covers_another() {
        let d = std::env::temp_dir().join(format!("lite-mcp-new-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("a.ics");
        let _ = std::fs::remove_file(&p);
        assert_eq!(super::write_new(&p, b"1").unwrap(), p);
        let second = super::write_new(&p, b"2").unwrap();
        assert!(second.ends_with("a (2).ics"));
        assert_eq!((std::fs::read(&p).unwrap(), std::fs::read(&second).unwrap()), (b"1".to_vec(), b"2".to_vec()));
        let _ = std::fs::remove_dir_all(d);
    }
}
