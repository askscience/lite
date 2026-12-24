# lite-dock

One strip in the tone of the window in use: the assistant's dots (when lite-chat is installed), the pinned apps, the running apps that are not pinned, and what plays. The app in use shows its name, the other open ones have a dot. Left click opens the app, focuses it, or goes to its next window; middle click opens a new window; a pinned app is dragged to another place; right click opens the app's menu (a picture of its window, Open or New window, Keep in the dock, Full screen, Close window, Close all windows). With intellihide the dock slides away while a window covers it and comes back when the pointer touches the bottom edge.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-dock
```

On the assistant's dots (lite-ui's `assistant`) a tap opens the chat, a double tap listens once (or cancels listening, or stops a running answer first), a long press starts listening; a right click opens its menu (new chat, history, type a message, thinking, close chat, voice, settings). The wave follows the state that lite-chat reports: calm at rest, full while it listens, thinks or speaks.

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-dock.sock`): `reload`: settings or installed apps changed; `ai state|asks|open|think|name ...` from lite-chat, `player ...` from Music's player, `tone is ...` from the window in use ([docs/messages.md](../../docs/messages.md)). It sends `ai sync` to lite-chat and `state` to the player when it starts.
- **Needs at run time:** a wlr-layer-shell compositor (sway), sway (window list and focus through its IPC socket). The menu's picture needs `ext-image-copy-capture-v1` with window capture (sway 1.12, Lite's SwayFX); without it the menu shows the app's icon.
- **Build:** `cargo build --release -p lite-dock`
- **Package:** `scripts/package.sh lite-dock`

See [docs/apps.md](../../docs/apps.md#lite-dock). Licensed under GPL-3.0, like LiteAura.
