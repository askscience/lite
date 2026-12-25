# lite-chat

Lite's AI assistant: a chat with any OpenAI-compatible service that acts through every Lite app's MCP tools. Docked on the left edge, or detached as a window with the list of chats. See [docs/chat.md](../../docs/chat.md).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-chat [toggle|show|hide]   # open and close are accepted too
lite-chat ask <text>           # show the panel and send <text>
lite-chat new                  # also: history, stop, think on|off, listen single|wake, stop-listening, wake-word on|off
```

## Use

- `Super+C`, or the dots in the dock.
- Enter sends, Shift+Enter a new line, Ctrl+V pastes, Ctrl+N new chat, Ctrl+F searches the chats, Page Up/Down scroll. Esc closes menus and lists, then stops an answer, then hides the chat.
- The plus attaches files; pictures also reach models that can see them. A right click copies a message.
- Destructive tools ask for approval; questions, plans and choices come as cards.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

## Files and settings

The service is the one of Settings > Assistant (`~/.config/lite/ai.json`). `~/.config/lite/chat.conf` keeps the open chat and whether it is detached; the chats are in `~/.local/share/lite/chat/` ([docs/chat.md](../../docs/chat.md#files)).

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-chat.sock`: the commands above, `ai sync` from lite-dock, `reload` from lite-settings, and the voice daemon's `voice ...` answers. It sends `ai open|state|asks|think|name` to lite-dock ([docs/messages.md](../../docs/messages.md)).

## MCP

The chat is a client: the apps' servers (`lite-<app> --mcp`) are found through their desktop entries, started on first use and stopped after 60 s idle ([docs/mcp.md](../../docs/mcp.md)).

## Needs

A wlr-layer-shell compositor (sway); `curl` (requests go through it, so the binary has no TLS stack); lite-voice to listen and read aloud; `xdg-open` for links.

## Build

```sh
cargo build --release -p lite-chat
cargo test -p lite-chat
scripts/package.sh lite-chat
```

The tests need python3 (`tests/fake_openai.py`); build the apps first for the MCP test.

See [docs/apps.md](../../docs/apps.md#lite-chat). Licensed under GPL-3.0, like LiteAura.
