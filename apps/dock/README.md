# lite-dock

Pinned apps first, then the running apps that are not pinned. Left click opens the app, focuses it, or goes to its next window; middle click opens a new window; right click pins or unpins. With intellihide the dock slides away while a window covers it and comes back when the pointer touches the bottom edge.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-dock
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-dock.sock`): `reload`: settings or installed apps changed.
- **Needs at run time:** a wlr-layer-shell compositor (sway), sway (window list and focus through its IPC socket).
- **Build:** `cargo build --release -p lite-dock`
- **Package:** `scripts/package.sh lite-dock`

See [docs/apps.md](../../docs/apps.md#lite-dock). Licensed under GPL-3.0, like LiteAura.
