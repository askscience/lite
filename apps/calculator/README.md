# lite-calculator

A basic and scientific calculator with a history, ported from LiteAura's Calculator plugin (see [PORTING.md](PORTING.md)).

```sh
lite-calculator           # the window
lite-calculator --mcp     # the MCP server, no window
```

## Use

- Digits and operators type, Enter or `=` evaluates, Backspace deletes, Delete or Esc clears.
- `f(x)` shows the scientific keys; DEG/RAD switches the angle unit.
- The history button shows past calculations (beside the keypad from 560 px wide, else over it; Esc closes it there); a click reuses a result.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

## Files and settings

`~/.local/share/lite/calculator/history.json` (the last 200) and `settings.json` (angle unit, scientific keys).

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-calculator.sock`: `refresh` (the history changed).

## MCP

`lite-calculator --mcp` serves LiteAura's tools on stdin and stdout ([docs/mcp.md](../../docs/mcp.md#lite-calculator)):

- `calculator_eval {expression}`: evaluate and save to the history.
- `calculator_history {limit?}`: recent calculations, newest first (read only).
- `calculator_clear_history {}`: delete the history (destructive).

## Needs

A Wayland compositor.

## Build

```sh
cargo build --release -p lite-calculator
cargo test -p lite-calculator
scripts/package.sh lite-calculator
```

See [docs/apps.md](../../docs/apps.md#lite-calculator). Licensed under GPL-3.0, like LiteAura.
