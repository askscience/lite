# lite-launcher

The whole screen in the tone of the window in use: a search in large words, the running apps, then all the others. Typing filters, arrows move, Enter opens, Esc or a click outside closes. A dot marks the apps that run: opening one goes to its window, a middle click or Shift+Enter opens another. A right click pins an app to the dock or unpins it.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-launcher [open|close|toggle]
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-launcher.sock`): `open`, `close`, `toggle`.
- **Needs at run time:** a wlr-layer-shell compositor (sway), nothing.
- **Build:** `cargo build --release -p lite-launcher`
- **Package:** `scripts/package.sh lite-launcher`

See [docs/apps.md](../../docs/apps.md#lite-launcher). Licensed under GPL-3.0, like LiteAura.
