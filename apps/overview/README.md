# lite-overview

The windows of every workspace at a glance (`Super+Tab`, or three fingers up): click one to go to it, drag it to another workspace or to a new one, close it, or type to find it.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-overview [open|close|toggle|down]
lite-overview next|prev               # the next or previous window (Alt+Tab)
```

- **Pictures:** windows on screen show a picture, taken once as the overview opens; a window that sway does not draw (another workspace, or behind others) keeps the last picture seen, or its app's icon. A machine too slow to copy its screen in 120 ms shows icons only.
- **Keys:** arrows and Tab choose, Enter goes there, Delete closes the window, Ctrl+1 to 9 sends it to that workspace, Esc closes.
- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-overview.sock`): `open`, `close`, `toggle`, `down` (the swipe: closes it, or opens the launcher).
- It does not start with the session: the first use starts it. Hidden it does nothing.
- **Needs at run time:** sway (its IPC, wlr-layer-shell, wlr-screencopy for the pictures).
- **Build:** `cargo build --release -p lite-overview`
- **Package:** `scripts/package.sh lite-overview`

See [docs/apps.md](../../docs/apps.md#lite-overview). Licensed under GPL-3.0, like LiteAura.
