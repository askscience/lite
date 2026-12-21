# lite-settings

The shell settings: dock on or off, intellihide, icon size, background preset and the apps pinned to the dock. Every change is saved at once and announced to the dock and the background.

Settings > Tailscale is LiteAura's Tailscale setup assistant (system Tailscale or a private copy for this user, sign-in with a QR code, Funnel for an app's port), drawn natively on [lite-tailscale](../../tailscale/README.md); see [docs/apps.md](../../docs/apps.md#tailscale).

Settings > Assistant is LiteAura's Settings > Assistant: AI on or off, the assistant's name, saved setups (context window, start and stop commands), the model for summaries, thinking, the provider (Ollama, the machine's or a private copy Lite downloads and supervises; or an OpenAI-compatible endpoint) and the local model's card where the hardware can run it. The logic is [lite-ai](../../ai/README.md); see [docs/ai.md](../../docs/ai.md).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-settings [open|close|toggle]
lite-settings tailscale [PORT[:HTTPS_PORT][/PATH]]   # the Tailscale page, with the Funnel switch for that port
lite-settings --tailscale-daemon                     # the private Tailscale's supervisor (session, Start)
lite-settings assistant                              # the Assistant page
lite-settings --ollama-daemon                        # the supervisor of the Ollama Lite downloaded (Start, the chat)
```

- **Messages** (on `$XDG_RUNTIME_DIR/lite/lite-settings.sock`): `open`, `close`, `toggle`, `reload` (pins changed from the dock or the launcher), `tailscale [TARGET]` (the Tailscale page), `assistant` (the Assistant page; it sends lite-chat `reload` after each change), `debug click X Y|scroll DY|type TEXT|key enter|esc|backspace` (screenshot tests in a headless sway, which has no pointer).
- **Translations:** `i18n/`, the shell's own keys plus LiteAura's `settings.remote.ts.*` and the `settings.remote.*` keys the Tailscale page shows, and `settings.assistant.*`, `settings.models.*`, `common.*` for the Assistant page, with the same keys and texts (the Install hint names Lite). The few lines Lite adds (`lite.settings.ai.*`: no glibc, no build for this processor, a machine too slow or with too little RAM, the local model's engine not portable yet) are in all 26 languages.
- **Needs at run time:** a wlr-layer-shell compositor (sway); for the Tailscale and Assistant pages nothing more (the private copies are downloaded on request), `xdg-open` to open links in a browser.
- **Build:** `cargo build --release -p lite-settings`
- **Package:** `scripts/package.sh lite-settings`

See [docs/apps.md](../../docs/apps.md#lite-settings). Licensed under GPL-3.0, like LiteAura.
