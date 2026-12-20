//! The Model Context Protocol (MCP, revision 2025-06-18) over stdio for Lite.
//!
//! Every Lite app can serve its tools to an AI client with `lite-<app> --mcp`:
//! JSON-RPC 2.0 messages, one per line, on stdin and stdout. This crate holds
//! both sides, without an async runtime:
//!
//! - [`server`]: an app declares its tools ([`Tool`]) and calls [`serve_stdio`].
//! - [`client`]: start a server command, `initialize`, list tools, call one with a
//!   timeout, shut it down.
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
pub mod jsonrpc;
pub mod pool;
pub mod server;
pub mod testing;

pub use args::Args;
pub use catalog::{AppEntry, Described};
pub use client::{CallResult, Client, McpError, ToolInfo};
pub use pool::Pool;
pub use server::{serve, serve_stdio, Annotations, ServerInfo, Tool, ToolError};

/// The protocol revision this crate speaks first.
pub const PROTOCOL_VERSION: &str = "2025-06-18";

/// Revisions a server accepts from a client; anything else is answered with
/// [`PROTOCOL_VERSION`] (the client then decides whether to go on).
pub const SUPPORTED_VERSIONS: &[&str] = &["2025-06-18", "2025-03-26", "2024-11-05"];

/// The command-line flag that turns a Lite app into its MCP server.
pub const FLAG: &str = "--mcp";

/// The desktop entry key naming the arguments that start an app's server.
pub const DESKTOP_KEY: &str = "X-Lite-MCP";
