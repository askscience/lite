# lite-settings

The shell settings: dock on or off, intellihide, icon size, background preset and the apps pinned to the dock. Every change is saved at once and announced to the dock and the background.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-settings [open|close|toggle]
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-settings.sock`): `open`, `close`, `toggle`, `reload` (pins changed from the dock or the launcher).
- **Needs at run time:** a wlr-layer-shell compositor (sway), nothing.
- **Build:** `cargo build --release -p lite-settings`
- **Package:** `scripts/package.sh lite-settings`

See [docs/apps.md](../../docs/apps.md#lite-settings). Licensed under GPL-3.0, like LiteAura.
