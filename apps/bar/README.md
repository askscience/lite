# lite-bar

The top bar, laid out as LiteAura's. Left: the launcher button and the focused window's menu. Center: the date and time (a click opens the clock menu with the calendar) and the weather (a click opens the forecast). Right: the workspaces as numbered pills (a click switches), the sound, network, Bluetooth and battery chips (each opens its menu in lite-quick) and the power button. The button of the open panel or menu stays lit.

The app menu at the left shows the focused window's icon and name; a click opens its sections and actions (a Lite app sends them when asked, `app-menu ask`), then Full screen and Close window, which go through sway for any app. The name follows sway's window events; the menu is built only when it opens.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-bar [status|weather]
lite-bar workspace next|prev|new    # one step through sway (gestures, keys)
lite-bar-weather                   # one weather reading into the cache
```

Nothing polls: the chips follow the kernel (rtnetlink, `/dev/rfkill`), the mixer's events, BlueZ's signals (only with an adapter) and sway's workspace events; the minute tick reads the clock, the Wi-Fi signal and the battery. The weather is fetched by a short-lived child every 30 minutes while a default route exists ([lite-sys](../../sys/README.md)).

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-bar.sock`): `opened <app>`, `closed <app>` (a panel opened or closed; lite-quick adds `opened lite-quick:<menu>`), `status` (volume or network changed elsewhere), `weather` (fetch a reading now if online), `app-menu items <app> <json>` (the focused Lite window's menu, [docs/messages.md](../../docs/messages.md#window-menus)).
- **Needs at run time:** a wlr-layer-shell compositor (sway), lite-launcher, lite-quick, lite-power (each started on the first click if it is not running); for the weather, network access to api.open-meteo.com.
- **Reads:** `~/.config/lite/weather.conf` (the place), `~/.cache/lite/weather.json` (the last reading).
- **Build:** `cargo build --release -p lite-bar`
- **Package:** `scripts/package.sh lite-bar`

See [docs/apps.md](../../docs/apps.md#lite-bar) and [docs/parity.md](../../docs/parity.md). Licensed under GPL-3.0, like LiteAura.
