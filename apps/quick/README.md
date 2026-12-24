# lite-quick

The top bar's menus, as LiteAura's: the clock menu (month, today, the day's events from lite-calendar), the weather (the next hours and days), Wi-Fi (switch, networks, password, saved networks), Bluetooth (switch, the devices known and those nearby), sound (the volume as a big percentage, output and input sliders, mute, devices) and battery (charge, time left, the screen's and the keyboard's light, power modes). One process shows one menu at a time under the bar button that asked, in the tone of the window in use.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-quick [open|close|toggle] [calendar|weather|network|bluetooth|sound|battery] [x w [app]]
lite-quick volume up|down|mute        # a step and a card that says the level; also
                                      # mic mute, brightness up|down, keyboard up|down
```

The machine is found at run time, with no per-distribution code ([lite-sys](../../sys/README.md)): Wi-Fi through NetworkManager, iwd or wpa_supplicant; Bluetooth through BlueZ; sound through a sound server's `pactl` when one runs, else ALSA's mixer through the kernel's control device (no libasound). Each menu reads its state when it opens and watches it only while open.

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-quick.sock`): `open`, `close`, `toggle` with a menu, the bar button's place and the app of the window in use; `refresh <menu>` (from its worker threads). A bare `open` or `toggle` opens the sound menu.
- **Needs at run time:** a wlr-layer-shell compositor (sway); for brightness, write access to the backlight (udev rule in lite-session); for the radio switches without write access to `/dev/rfkill`, `lite-powerctl` and its doas rule; for the clock menu's events, lite-calendar.
- **Build:** `cargo build --release -p lite-quick`
- **Package:** `scripts/package.sh lite-quick`

See [docs/apps.md](../../docs/apps.md#lite-quick). Licensed under GPL-3.0, like LiteAura.
