# lite-widgets

The desktop widget manager: it starts the widget process of every app with placed widgets, and has the edit mode to move, resize, remove and add them. See [docs/widgets.md](../../docs/widgets.md).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-widgets [start]     # start <app> --widgets for the placed widgets, then quit (run by the session)
lite-widgets edit        # edit mode
lite-widgets add         # edit mode with the list of widgets open
lite-widgets done        # leave edit mode
```

## Use

- Also from the desktop's right-click menu and Settings > Appearance.
- Drag a card to move it, drag its corner handle to resize, the cross removes it. A drop that does not fit is refused.
- Add widgets: type to search, click or arrows and Enter to place. Esc closes the list, then leaves (as Done).
- On a touch screen a tap is a click; hold a moment before dragging.

## Files and settings

`~/.config/lite/widgets.json`; the apps' manifests in `share/lite/widgets/`.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-widgets.sock` (while editing): `add`, `done`. The apps concerned are told to `reload`.

## Needs

A wlr-layer-shell compositor (sway).

## Build

```sh
cargo build --release -p lite-widgets
cargo test -p lite-widgets
scripts/package.sh lite-widgets
```

See [docs/apps.md](../../docs/apps.md#lite-widgets). Licensed under GPL-3.0, like LiteAura.
