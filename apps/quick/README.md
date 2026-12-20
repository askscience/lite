# lite-quick

The quick panel under the bar's status button: Wi-Fi network and signal, volume (the speaker mutes), brightness when there is a backlight to drive, battery when one is in use, and a button that opens the settings.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-quick [open|close|toggle]
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-quick.sock`): `open`, `close`, `toggle`.
- **Needs at run time:** a wlr-layer-shell compositor (sway), alsa-utils (`amixer`) for the volume; write access to the backlight (udev rule in lite-session).
- **Build:** `cargo build --release -p lite-quick`
- **Package:** `scripts/package.sh lite-quick`

See [docs/apps.md](../../docs/apps.md#lite-quick). Licensed under GPL-3.0, like LiteAura.
