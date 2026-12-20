# lite-chat

A chat with any OpenAI-compatible service (OpenAI, DeepSeek, OpenRouter, a local server). Docked on the left edge, where it pushes windows aside, or detached as a normal window. Answers stream in and are shown as full Markdown (pulldown-cmark): headings, emphasis, code, quotes, lists, tables, links.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-chat [toggle|show|hide]   # open and close are accepted too
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-chat.sock`): `toggle`, `show`, `hide` (and `open`, `close`).
- **Needs at run time:** a wlr-layer-shell compositor (sway), curl (requests go through it: no TLS stack in the binary); wl-clipboard is not needed.
- **Build:** `cargo build --release -p lite-chat`
- **Package:** `scripts/package.sh lite-chat`

See [docs/apps.md](../../docs/apps.md#lite-chat). Licensed under GPL-3.0, like LiteAura.
