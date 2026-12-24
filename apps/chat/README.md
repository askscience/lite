# lite-chat

Lite's AI assistant: a chat with any OpenAI-compatible service (OpenAI, DeepSeek, OpenRouter, a local server) that acts through every Lite app's MCP tools. Docked on the left edge, where it pushes windows aside, or detached as a window with the chats beside the open one. Answers stream in as full Markdown (pulldown-cmark); tool calls show as one line of steps, results as rows with their picture; destructive tools ask for approval; questions, plans and choices come as cards; thinking goes into a fold; chats are kept by day and can be searched.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-chat [toggle|show|hide]   # open and close are accepted too
lite-chat ask <text>           # show the panel and send <text>
lite-chat new                  # also: history, stop, think on|off, listen single|wake, stop-listening, wake-word on|off
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-chat.sock`): the commands above, `ai sync` from lite-dock and `reload` from lite-settings (the shared settings changed). It sends `ai open`, `ai state`, `ai step`, `ai asks`, `ai think`, `ai name`, `ai level` to lite-dock's AI button ([docs/messages.md](../../docs/messages.md)); `src/ai.rs` holds all of it. The voice daemon's answers (`voice ...`) arrive here too.
- **Voice:** `listen` asks [lite-voice](../../voice/README.md) to listen once; the words heard are the question and the answer is read aloud after a spoken question (or always, or never: Settings › Voice). `src/voice.rs` holds it; lite-voice is linked without its engines, so the binary still has no audio or TLS code.
- **Service:** the one chosen in Settings › Assistant (`~/.config/lite/ai.json`, shared through [lite-ai](../../ai/README.md); an older `chat.conf` is imported once). The settings button opens that page; a small form of its own is left for systems without lite-settings. A local server Lite knows how to start is started before a turn and stopped when idle ([docs/ai.md](../../docs/ai.md)).
- **Tools:** the apps' MCP servers (`lite-<app> --mcp`), found through their desktop entries, started on first use and stopped after 60 s idle ([docs/mcp.md](../../docs/mcp.md)).
- **Needs at run time:** a wlr-layer-shell compositor (sway), curl (requests go through it: no TLS stack in the binary); wl-clipboard is not needed.
- **Build:** `cargo build --release -p lite-chat`
- **Test:** `cargo test -p lite-chat` (needs python3 for `tests/fake_openai.py`; build the apps first for the MCP test)
- **Package:** `scripts/package.sh lite-chat`

See [docs/chat.md](../../docs/chat.md) and [docs/apps.md](../../docs/apps.md#lite-chat). Licensed under GPL-3.0, like LiteAura.
