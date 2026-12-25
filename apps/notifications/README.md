# lite-notifications

The session's notification daemon: banners at the top right, the history the bar's bell opens, Do not disturb, `org.freedesktop.Notifications` on the session bus and the periodic checks (Store updates, Contacts birthdays). See [docs/notifications.md](../../docs/notifications.md).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-notifications                    # the daemon (started with the session)
lite-notifications post TITLE [BODY]  # post one from a shell
lite-notifications toggle             # open or close the center of the running daemon
```

## Use

- A click on a banner or a row opens what it is about; a banner's buttons run its actions; the cross removes.
- The pointer over the banners holds them. In the center: Do not disturb, Clear all, wheel to scroll, Esc or a click outside closes.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

## Files and settings

`~/.local/share/lite/lite-notifications/history.json`: the last 100 and the Do not disturb switch.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-notifications.sock`: `notify {json}`, `update {json}`, `withdraw <app> <key>`, `open|toggle|close [x w [app]]`, `dnd [on|off]`, `hold <pid>|off` (no banners while recording), `clear`, `state`, `check <name>`.

## Needs

sway and a session bus. Without a bus, Lite's apps can still post through the socket.

## Build

```sh
cargo build --release -p lite-notifications
cargo test -p lite-notifications
scripts/package.sh lite-notifications
```

Source: `src/main.rs` (banners, center, messages), `src/model.rs` (mapping, history), `src/server.rs` (D-Bus), `src/checks.rs` (periodic checks).

See [docs/apps.md](../../docs/apps.md#lite-notifications). Licensed under GPL-3.0, like LiteAura.
