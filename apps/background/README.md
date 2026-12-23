# lite-background

The desktop background: one of the gradient presets (Night, Dawn, Forest), or a picture of yours, painted once per output size and then only copied. A right click opens the desktop's menu: new, remove and switch workspace, the layout, edit widgets.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-background                       # run, on the background layer
lite-background png FILE [W H [N]]    # write preset N (0, 1, 2) as a PNG
lite-background picture FILE          # make a picture (PNG, JPEG) the wallpaper
lite-background input                 # give sway the mouse, touchpad and keyboard settings
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-background.sock`): `reload`: read the settings again (the preset may have changed).
- **Needs at run time:** a wlr-layer-shell compositor (sway), nothing.
- **Build:** `cargo build --release -p lite-background`
- **Package:** `scripts/package.sh lite-background`

See [docs/apps.md](../../docs/apps.md#lite-background). Licensed under GPL-3.0, like LiteAura.
