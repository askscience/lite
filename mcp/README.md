# lite-mcp

The Model Context Protocol (revision 2025-06-18) over stdio for Lite, with no
async runtime and `serde_json` as its only dependency:

- **server**: an app declares its tools (name, title, description, JSON Schema,
  hints, handler) and calls `lite_mcp::serve_stdio`; `lite-<app> --mcp` runs it.
- **client**: start a server command, `initialize`, list tools (paged), call one
  with a timeout, shut it down.
- **catalog**: the apps whose desktop entries carry `X-Lite-MCP=<args>`, with
  their `initialize` answers and tool lists cached in `~/.cache/lite/mcp/`.
- **pool**: servers started on the first call and stopped after an idle time.
- **testing**: a private home to run an app's server in, for tests.

The `lite-mcp` command (`apps`, `tools <app>`, `call <app> <tool> [json]`,
`size`) is a developer tool. See [docs/mcp.md](../docs/mcp.md).
