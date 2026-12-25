# lite-launcher

The whole screen in the tone of the window in use: a search in large words, the running apps, then all the others. Typing also finds settings and the files and folders of the home.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-launcher [open|close|toggle]
lite-launcher up|down              # the three-finger swipes: up opens the overview, down the launcher;
                                   # each closes the other one
```

## Use

- `Super+D` or a tap of `Super`. Typing filters, arrows choose, Enter opens, Esc or a click outside closes.
- A dot marks a running app: opening it goes to its window; middle click or Shift+Enter opens another.
- Right click pins an app to the dock or unpins it. The wheel scrolls.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

## Files and settings

Reads desktop entries and `settings.conf` (pins; a pin writes it). The settings it finds come from `lite-settings index`.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-launcher.sock`: `open`, `close`, `toggle`, `up`, `down`.

## Needs

A wlr-layer-shell compositor (sway).

## Build

```sh
cargo build --release -p lite-launcher
cargo test -p lite-launcher
scripts/package.sh lite-launcher
```

See [docs/apps.md](../../docs/apps.md#lite-launcher). Licensed under GPL-3.0, like LiteAura.
