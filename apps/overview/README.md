# lite-overview

The windows of the workspace at a glance over your own background, the workspaces in a row under them: go to a window, drag it to another workspace or a new one, close it, or type to find it.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-overview [open|close|toggle|down]
lite-overview next|prev               # the next or previous window (Alt+Tab)
```

## Use

- `Super+Tab`, `Ctrl+Alt+Up` or three fingers up.
- Click goes to a window or workspace; drag moves a window; the cross or a middle click closes it; the wheel changes workspace.
- Keys: typing searches, arrows and Tab choose, Enter goes there, Delete closes the window, Ctrl+1 to 9 sends it to that workspace, Page Up/Down or Ctrl+Left/Right change workspace, Esc closes.
- On a touch screen a tap is a click and a finger held still and lifted is a right click. To drag with a finger, hold a moment before moving.

Every window shows itself, also a covered one and one on another workspace, where the compositor can capture a single window (sway 1.12, lite-swayfx); elsewhere the last picture seen, or a card with the app's icon. Without a GPU the windows only fade in instead of flying. It does not start with the session: the first use starts it.

## Files and settings

Keeps the darkened wallpaper in `~/.cache/lite/overview`; window pictures are only in memory.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-overview.sock`: `open`, `close`, `toggle`, `down` (the swipe: closes it, or opens the launcher).

## Needs

sway (IPC, wlr-layer-shell, ext-image-copy-capture or wlr-screencopy for the pictures).

## Build

```sh
cargo build --release -p lite-overview
cargo test -p lite-overview
scripts/package.sh lite-overview
```

See [docs/apps.md](../../docs/apps.md#lite-overview). Licensed under GPL-3.0, like LiteAura.
