# lite-dock

The AI button first (when lite-chat is installed), then the pinned apps, then the running apps that are not pinned. Left click opens the app, focuses it, or goes to its next window; middle click opens a new window; right click opens the app's menu (Open or New window, Keep in the dock, Full screen, Close window, Close all windows). With intellihide the dock slides away while a window covers it and comes back when the pointer touches the bottom edge.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-dock
```

The AI button is LiteAura's sphere: a round plate with the voice bar's dots, drawn by lite-ui's `orb`. A tap opens the chat, a double tap listens once (or cancels listening, or stops a running answer first), a long press starts listening; a right click opens its menu (new chat, history, type a message, thinking, close chat, voice, settings). Its look follows the assistant's state that lite-chat reports.

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-dock.sock`): `reload`: settings or installed apps changed; `ai state|step|asks|open|think|name|level ...` from lite-chat ([docs/messages.md](../../docs/messages.md)). It sends `ai sync` to lite-chat when it starts.
- **Needs at run time:** a wlr-layer-shell compositor (sway), sway (window list and focus through its IPC socket).
- **Build:** `cargo build --release -p lite-dock`
- **Package:** `scripts/package.sh lite-dock`

See [docs/apps.md](../../docs/apps.md#lite-dock). Licensed under GPL-3.0, like LiteAura.
