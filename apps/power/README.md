# lite-power

The power menu under the bar's power button: lock, suspend, log out, restart, shut down. What the machine cannot do is not offered.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-power [open|close|toggle]
```

## Use

- Up, Down and Enter, or a click; Esc closes.
- Restart and shut down ask first (Enter confirms, Esc cancels).
- Lock runs lite-lock (swaylock if that fails). Suspend locks first, unless Settings > Display says not to.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

## Files and settings

Reads `lock_on_suspend` in `settings.conf`.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-power.sock`: `open`, `close`, `toggle`.

## Needs

sway, lite-lock. Restart, shut down and suspend use `systemctl` where systemd runs; elsewhere `lite-powerctl` (lite-session) through `doas -n`, else `sudo -n`. Log out runs `swaymsg exit`.

## Build

```sh
cargo build --release -p lite-power
cargo test -p lite-power
scripts/package.sh lite-power
```

See [docs/apps.md](../../docs/apps.md#lite-power). Licensed under GPL-3.0, like LiteAura.
