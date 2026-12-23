# lite-power

The power menu under the bar's power button: lock, suspend, log out, restart, shut down. Suspend locks the screen first; restart and shut down ask first. What the machine cannot do is not offered.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-power [open|close|toggle]
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-power.sock`): `open`, `close`, `toggle`.
- **Needs at run time:** a wlr-layer-shell compositor (sway), lite-lock; `lite-powerctl` and its doas rule from lite-session for restart, shut down and suspend.
- **Build:** `cargo build --release -p lite-power`
- **Package:** `scripts/package.sh lite-power`

See [docs/apps.md](../../docs/apps.md#lite-power). Licensed under GPL-3.0, like LiteAura.
