# lite-overview

The open windows at a glance over your own background (`Super+Tab`, or three fingers up): click one to go to it, drag it to another workspace or to a new one, close it, or type to find it.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-overview [open|close|toggle|down]
lite-overview next|prev               # the next or previous window (Alt+Tab)
```

- **Pictures:** every window shows itself, also a covered one and one on another workspace, where the compositor can take a single window (sway 1.12, lite-swayfx); elsewhere the last picture seen of it, or a card with the app's icon. They stay in memory.
- **Movement:** the windows fly from the desktop to their places and back, moved by the compositor. Without a GPU the same picture only fades in.
- **Keys:** arrows and Tab choose, Enter goes there, Delete closes the window, Ctrl+1 to 9 sends it to that workspace, Page Up and Page Down change the workspace, Esc closes.
- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-overview.sock`): `open`, `close`, `toggle`, `down` (the swipe: closes it, or opens the launcher).
- It does not start with the session: the first use starts it. Hidden it does nothing.
- **Needs at run time:** sway (its IPC, wlr-layer-shell, ext-image-copy-capture or wlr-screencopy for the pictures).
- **Build:** `cargo build --release -p lite-overview`
- **Package:** `scripts/package.sh lite-overview`

See [docs/apps.md](../../docs/apps.md#lite-overview). Licensed under GPL-3.0, like LiteAura.
