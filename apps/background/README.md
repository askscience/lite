# lite-background

The desktop background: one of the gradient presets (Night, Dawn, Forest) or a picture of yours, also a moving one (GIF, WebP). It also gives sway the input settings and looks after the screens.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-background [reload]                 # run on the background layer, or tell the running one to reload
lite-background picture FILE             # a PNG, JPEG, WebP, GIF or BMP as the wallpaper
lite-background input                    # give sway the mouse, touchpad and keyboard settings
lite-background fix-outputs              # the screens as saved, at least one on; run once by the session
lite-background png FILE [W H [PRESET]]  # export preset 0, 1 or 2 as a PNG
```

## Use

A right click on the empty desktop opens its menu: leave full screen, new, remove and switch workspace, windows or tiling, background, edit widgets. A click elsewhere or Esc closes it. On a touch screen a tap is a click and a finger held still and lifted is a right click.

## Files and settings

Reads `settings.conf` (`wallpaper`, `wallpaper_moves`) and `input.conf` in `~/.config/lite`. A chosen picture is kept there as `wallpaper-<number>.png`, with a `.film` beside it when it moves.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-background.sock`: `reload` (read the settings again).

## Needs

A wlr-layer-shell compositor (sway).

## Build

```sh
cargo build --release -p lite-background
cargo test -p lite-background
scripts/package.sh lite-background
```

See [docs/apps.md](../../docs/apps.md#lite-background). Licensed under GPL-3.0, like LiteAura.
