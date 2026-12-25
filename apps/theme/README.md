# lite-theme

The theme editor: it picks a theme, changes any key of it (colors, sizes, switches) and saves the result as a new theme. Every Lite app repaints at once, so the whole desktop is the preview. See [docs/theming.md](../../docs/theming.md).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-theme [open|close|toggle]
```

## Use

- Themes page: a click applies a theme as it is; saved ones have a delete button; a field saves the current look.
- One page per section (Colors, Style, Controls, Chat, Icons, Glass, Bar, Dock, Panels, Windows, Lock screen, Widget): a row per key. Colors open an editor (square, hue and opacity bars, a text field for any value such as `#6fa8ff` or `@accent/20%`, palette colors). A changed key has a reset button.
- Under 700 px the sections are a page of their own, with Back. Esc goes back, then closes.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

## Files and settings

Writes `~/.config/lite/theme.json`; saved themes go to `~/.config/lite/themes/<id>.json`.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-theme.sock`: `open`, `close`, `toggle`.

## Needs

A wlr-layer-shell compositor (sway).

## Build

```sh
cargo build --release -p lite-theme
cargo test -p lite-theme
scripts/package.sh lite-theme
```

See [docs/apps.md](../../docs/apps.md#lite-theme). Licensed under GPL-3.0, like LiteAura.
