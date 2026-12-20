# lite-bar

The top bar. Left: launcher and chat buttons. Center: the clock. Right: the date, the status button (Wi-Fi, volume, battery; opens the quick panel) and the power button. The button of the open panel stays lit.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-bar
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-bar.sock`): `opened <app>`, `closed <app>` (a panel opened or closed, from the panels), `status` (volume or network changed elsewhere).
- **Needs at run time:** a wlr-layer-shell compositor (sway), lite-launcher, lite-chat, lite-quick, lite-power (each started on the first click if it is not running).
- **Build:** `cargo build --release -p lite-bar`
- **Package:** `scripts/package.sh lite-bar`

See [docs/apps.md](../../docs/apps.md#lite-bar). Licensed under GPL-3.0, like LiteAura.
