# lite-calculator

Scientific calculator: evaluate arithmetic and scientific expressions in the Calculator window

Ported from LiteAura's `calculator` plugin: see PORTING.md.

## MCP server

`lite-calculator --mcp` serves the Calculator's tools to AI clients over MCP on
stdin and stdout (see `docs/mcp.md`); it opens no window. The tools are
LiteAura's agent tools, with the same names, parameters and results:

- `calculator_eval {expression}`: evaluate and save to the history.
- `calculator_history {limit?}`: recent calculations, newest first (read only).
- `calculator_clear_history {}`: delete the history (destructive).

The history is the window's `history.json`; after a change the running window
gets `refresh` and reads it again.
