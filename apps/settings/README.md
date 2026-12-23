# lite-settings

Lite's settings, as an ordinary window: a sidebar of categories with icons (Appearance, Desktop, Mouse and keyboard, Display, Sound, Network, Assistant, Voice, Language and region, Updates, About), a search field that finds any setting and jumps to it, settings as rows of grouped cards (title, description, control; `lite_ui::layout`), and under 700 px a pane stack (the list, then a page with back). Every change is saved at once and announced to the dock and the background.

Settings > Tailscale is LiteAura's Tailscale setup assistant (system Tailscale or a private copy for this user, sign-in with a QR code, Funnel for an app's port), drawn natively on [lite-tailscale](../../tailscale/README.md); see [docs/apps.md](../../docs/apps.md#tailscale).

Settings > Assistant is LiteAura's Settings > Assistant: AI on or off, the assistant's name, saved setups (context window, start and stop commands), the model for summaries, thinking, the provider (Ollama, the machine's or a private copy Lite downloads and supervises; a known service such as OpenAI, DeepSeek, OpenRouter, Groq, Mistral, Gemini, xAI, Together, or LM Studio, llama.cpp, vLLM on this computer; or any OpenAI-compatible endpoint, offered by hardware class), the model picked from the endpoint's list and the local model's card where the hardware can run it. The logic is [lite-ai](../../ai/README.md); see [docs/ai.md](../../docs/ai.md).

Settings > Voice is LiteAura's Settings > Voice for Lite's engines: the language, speech recognition (engine, the language's Vosk models with download and delete, a saved setup as the service, how long to wait) and speech output (engine, service, speed, when the chat reads replies aloud). It writes `voice.json` and asks the voice daemon what it chose ([lite-voice](../../voice/README.md), [docs/voice.md](../../docs/voice.md#settings)).

Settings > Assistant > Tools lists the MCP servers the assistant may use: Lite's apps with a switch each, and servers of the user's own (a command or an address, also from pasted JSON) with a test, sign-in and removal. The list is [lite-mcp](../../mcp/README.md)'s; see [docs/mcp.md](../../docs/mcp.md#the-users-servers).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-settings [open|close|toggle] [CATEGORY]
lite-settings tailscale [PORT[:HTTPS_PORT][/PATH]]   # the Tailscale page, with the Funnel switch for that port
lite-settings --tailscale-daemon                     # the private Tailscale's supervisor (session, Start)
lite-settings assistant                              # the Assistant page
lite-settings tools                                  # the assistant's tools (MCP servers)
lite-settings voice                                  # the Voice page
lite-settings --ollama-daemon                        # the supervisor of the Ollama Lite downloaded (Start, the chat)
lite-settings --models-daemon                        # downloads of models and engines, while there are any
lite-settings --llama-daemon MODEL                   # llama.cpp with a model of this computer (the chat)
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-settings.sock`): `open [CATEGORY]`, `close`, `toggle [CATEGORY]`, `reload` (pins changed from the dock or the launcher), `tailscale [TARGET]` (the Tailscale page), `assistant` (the Assistant page; it sends lite-chat `reload` after each change), `tools` (the MCP servers), `voice` (the Voice page), `voice ...` (the voice daemon's answers to that page), `debug cat NAME|search TEXT|click X Y|scroll DY|type TEXT|key enter|esc|backspace|tab` (screenshot tests in a headless sway, which has no pointer).
- **Translations:** `i18n/`, the shell's own keys plus LiteAura's `settings.remote.ts.*` and the `settings.remote.*` keys the Tailscale page shows, and `settings.assistant.*`, `settings.models.*`, `common.*` for the Assistant page, with the same keys and texts (the Install hint names Lite). The few lines Lite adds (`lite.settings.ai.*`: no glibc, no build for this processor, a machine too slow or with too little RAM, the local model's engine not portable yet) are in all 26 languages; so are the Voice page's (`settings.voice.*` from LiteAura, `lite.settings.voice.*` added).
- **Needs at run time:** a Wayland compositor (sway); for the Tailscale and Assistant pages nothing more (the private copies are downloaded on request), `xdg-open` to open links in a browser.
- **Build:** `cargo build --release -p lite-settings`
- **Package:** `scripts/package.sh lite-settings`

See [docs/apps.md](../../docs/apps.md#lite-settings). Licensed under GPL-3.0, like LiteAura.
