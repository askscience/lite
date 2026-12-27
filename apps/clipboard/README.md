# lite-clipboard

The clipboard's history: text, files and pictures, in a panel under the bar. It runs with the session and remembers what is copied.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-clipboard [open|close|toggle|clear]
```

## Use

- `Super+V`. Type to search; click or Enter copies an item again. A pin keeps it, the cross or a middle click removes it, the bin removes all that is not pinned, the switch stops the history and empties it.
- Keys: arrows, Enter, Delete (remove), Ctrl+P (pin), Esc (clears the search, then closes).
- On a touch screen a tap is a click and a finger held still and lifted is a right click.
- When the program that copied ends, the copy stays on the clipboard. What a password manager marks as secret is not read.

## Files and settings

Settings > Appearance, Clipboard history: on or off, keep after logging out, size (`clipboard`, `clipboard_keep`, `clipboard_mb` in `settings.conf`). The history is in memory only, unless kept: then in `~/.local/state/lite/clipboard`, readable by the user only, not encrypted. 16 MB (4, 16 or 64) and 200 items; the oldest go first, pinned ones stay.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-clipboard.sock`: `open`, `close`, `toggle`, `clear`, `reload`.

## Needs

A compositor with wlr-layer-shell and `ext-data-control-v1` or `wlr-data-control-unstable-v1` (sway).

## Build

```sh
cargo build --release -p lite-clipboard
cargo test -p lite-clipboard
scripts/package.sh lite-clipboard
```

See [docs/apps.md](../../docs/apps.md#lite-clipboard). Licensed under GPL-3.0, like LiteAura.
