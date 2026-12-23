# lite-theme

The theme editor of the Lite shell. It picks a theme, changes any key of it (colors, sizes, switches) and saves the result as a new theme. Every change is written to `~/.config/lite/theme.json` and every Lite app repaints at once, so the whole desktop is the preview.

- **Themes page:** the themes with a small preview each; a click applies one as it is. Themes you saved have a delete button on hover. A field at the bottom saves the current look as a new theme.
- **One page per section** (Colors, Style, Controls, Bar, Dock, App, Panels, Power menu, Chat): a row per key. Colors open an editor with a color square, hue and opacity bars, a field for any value (`#6fa8ff`, `#000000/35%`, `@accent/20%`) and the palette colors to refer to. Numbers have a slider, switches a switch. A key you changed shows its value in full color and a reset button.
- **Any size:** the column of sections scrolls by itself and keeps the open one in view. Under 700 px the sections are a page of their own and a key page slides in over them, with a Back button.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-theme [open|close|toggle]
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-theme.sock`): `open`, `close`, `toggle`.
- **Files:** writes `~/.config/lite/theme.json`; saved themes go to `~/.config/lite/themes/<id>.json`.
- **Needs at run time:** a wlr-layer-shell compositor (sway), nothing.
- **Build:** `cargo build --release -p lite-theme`
- **Package:** `scripts/package.sh lite-theme`

See [docs/theming.md](../../docs/theming.md) and [docs/apps.md](../../docs/apps.md#lite-theme). Licensed under GPL-3.0, like LiteAura.
