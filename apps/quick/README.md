# lite-quick

The top bar's menus, as LiteAura's: clock and calendar, weather, Wi-Fi, Bluetooth, sound and battery. One process shows one menu at a time under the bar button that asked. It also handles the sound and light keys.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-quick [open|close|toggle] [calendar|weather|network|bluetooth|sound|battery] [x w [app]]
lite-quick volume up|down|mute        # also: mic mute, brightness up|down, keyboard up|down
```

## Use

- Open a menu from the bar; a click outside or Esc closes it. In the calendar, Page Up and Page Down change the month.
- The sound and light keys change the value and show a card that takes no clicks, also while the screen is locked.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

The machine is found at run time ([lite-sys](../../sys/README.md)): Wi-Fi through NetworkManager, iwd or wpa_supplicant; Bluetooth through BlueZ; sound through `pactl` when a sound server runs, else ALSA's control device. Each menu reads its state when it opens and watches it only while open.

## Files and settings

Reads `~/.cache/lite/weather.json` and `~/.local/share/lite/clock/next-alarm`. With ALSA, choosing a sound device writes `~/.config/lite/audio.conf`.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-quick.sock`: `open`, `close`, `toggle` (menu, button place, app of the window in use), `refresh <menu>`, and the `volume`, `mic`, `brightness`, `keyboard` commands above. A bare `open` or `toggle` opens the sound menu.

## Needs

sway. Brightness needs write access to the backlight (udev rule in lite-session); radio switches without write access to `/dev/rfkill` use `lite-powerctl` through doas or sudo; the calendar's events need lite-calendar; power modes need power-profiles-daemon.

## Build

```sh
cargo build --release -p lite-quick
cargo test -p lite-quick
scripts/package.sh lite-quick
```

See [docs/apps.md](../../docs/apps.md#lite-quick). Licensed under GPL-3.0, like LiteAura.
