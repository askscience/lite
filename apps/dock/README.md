# lite-dock

One strip at the bottom, in the tone of the window in use: the assistant's dots (when lite-chat is installed), the pinned apps, the running ones and what plays.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-dock
```

## Use

- Left click: open the app, focus it, or go to its next window. Middle click: a new window. Drag a pinned app to another place.
- Right click: the app's menu (a picture of its window, Open or New window, Keep in the dock, Full screen, Close window, Close all windows).
- The assistant's dots: tap opens the chat, double tap listens once (or cancels, or stops an answer first), long press listens, right click opens its menu.
- What plays (Lite Music, Lite Videos or an MPRIS player): its title and cover, with a round pause button on the cover; a click beside it opens Lite Music when that is what plays.
- With intellihide, or over a full screen window, the dock slides away and comes back when the pointer touches the bottom edge.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

## Files and settings

Reads `~/.config/lite/settings.conf` (`dock`, `intellihide`, `dock_size`, `pinned`), desktop entries and sway's window list. Pinning and reordering write `settings.conf`.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-dock.sock`: `reload`, `ai state|asks|open|think|name ...` from lite-chat, `player ...` from Music's player, `tone is ...` from the window in use ([docs/messages.md](../../docs/messages.md)). It sends `ai sync` to lite-chat and `state` to the player at start.

## Needs

sway (wlr-layer-shell and its IPC). The window picture in the menu needs `ext-image-copy-capture-v1` with window capture (sway 1.12, Lite's SwayFX); without it the app's icon shows.

## Build

```sh
cargo build --release -p lite-dock
cargo test -p lite-dock
scripts/package.sh lite-dock
```

See [docs/apps.md](../../docs/apps.md#lite-dock). Licensed under GPL-3.0, like LiteAura.
