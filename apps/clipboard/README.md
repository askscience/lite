# lite-clipboard

The clipboard's history. It runs with the session, remembers what was copied, text, files and pictures, and shows it in a panel under the bar (`Super+V`): type to search, click or press Enter to copy an item again, pin what should stay, remove one item or all that is not pinned.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-clipboard [open|close|toggle|clear]
```

- **Private:** the history is in memory only and ends with the session, unless "Keep after logging out" is on (Settings, Desktop); then it is in `~/.local/state/lite/clipboard`, readable by the user only, not encrypted. What a password manager marks as secret is not even read. The switch in the panel stops everything and empties the history.
- **Limits:** 16 MB in all (4, 16 or 64 in Settings) and 200 items; the oldest go first, pinned ones stay. A single copy larger than the limit is not kept.
- When the program that copied something ends, the copy stays on the clipboard.
- **Keys in the panel:** arrows, Enter, Delete (removes the chosen item), Ctrl+P (pins it), Esc.
- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-clipboard.sock`): `open`, `close`, `toggle`, `clear`, `reload`.
- **Needs at run time:** a compositor with wlr-layer-shell and `ext-data-control-v1` or `wlr-data-control-unstable-v1` (sway).
- **Build:** `cargo build --release -p lite-clipboard`
- **Package:** `scripts/package.sh lite-clipboard`

See [docs/apps.md](../../docs/apps.md#lite-clipboard). Licensed under GPL-3.0, like LiteAura.
