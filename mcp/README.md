# lite-mcp

The Model Context Protocol for Lite, with no async runtime. HTTP goes through the
`curl` program:

- **server**: an app declares its tools (name, title, description, JSON Schema,
  hints, handler) and calls `lite_mcp::serve_stdio`; `lite-<app> --mcp` runs it.
- **client**: start a server command, `initialize`, list tools (paged), call one
  with a timeout, shut it down.
- **catalog**: the apps whose desktop entries carry `X-Lite-MCP=<args>`, with
  their `initialize` answers and tool lists cached in `~/.cache/lite/mcp/`.
- **pool**: servers started on the first call and stopped after an idle time.
- **servers**: the one list of servers, Lite's and the user's, and what is off
  (`~/.config/lite/mcp.json`).
- **import**: servers from pasted JSON, an address or a command line.
- **http**, **signin**: servers at an address, and OAuth.
- **testing**: a private home to run an app's server in, for tests.

The `lite-mcp` command (`apps`, `tools <app>`, `call <app> <tool> [json]`,
`size`) is a developer tool. See [docs/mcp.md](../docs/mcp.md).
