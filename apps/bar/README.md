# lite-bar

The top bar, laid out as LiteAura's: the launcher button and the focused window's name and menus; the date, time and weather; the workspaces, the status chips (sound, network, Bluetooth, battery), the notifications bell, the keyboard button, the recording dot and the power button. It also does the tiling of Settings > Desktop.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-bar [status|weather]
lite-bar workspace next|prev|new|remove   # one step through sway; the bar need not run
lite-bar tiling on|off|toggle             # windows or tiling, for the whole desktop
lite-bar-weather                          # one weather reading into the cache
```

## Use

- A click opens the launcher, the clock and weather menus, a chip's menu, the notification center, the keyboard or the power menu; a click on a workspace pill switches to it.
- On the recording dot a click stops the recording, a right click opens its controls.
- With a window menu open, the pointer over another title opens it; Left, Right, Up, Down, Enter and Esc work inside.
- Over a full screen window, holding the pointer at the top edge brings the bar.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

Nothing polls: the chips follow the kernel (rtnetlink, `/dev/rfkill`), the mixer's events, BlueZ's signals and sway's events. The weather is fetched by the short-lived `lite-bar-weather` every 30 minutes while a default route exists.

## Files and settings

Reads `~/.config/lite/settings.conf` (`window_menu`: `menubar`, `single`, `off`; tiling), `~/.config/lite/weather.conf` (the place) and `~/.cache/lite/weather.json`. `tiling` writes `settings.conf`.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-bar.sock`: `opened <app>`, `closed <app>` (panels), `status`, `weather`, `reload`, `notifications <unread> <dnd>`, `capture recording|paused|off`, `keyboard 0|1|off`, and the focused Lite window's menu ([docs/messages.md](../../docs/messages.md#window-menus)).

## Needs

sway. lite-launcher, lite-quick, lite-power and the others are started on the first click. The weather needs access to api.open-meteo.com.

## Build

```sh
cargo build --release -p lite-bar
cargo test -p lite-bar
scripts/package.sh lite-bar
```

See [docs/apps.md](../../docs/apps.md#lite-bar). Parity notes: [docs/parity.md](../../docs/parity.md). Licensed under GPL-3.0, like LiteAura.
