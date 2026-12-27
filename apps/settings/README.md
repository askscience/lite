# lite-settings

Lite's settings, an ordinary window: a strip of six pages in its top, an Overview of the computer, pages of cards in one or two columns, and a search that finds any setting. Every change is saved at once.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-settings [open|close|toggle] [CATEGORY]         # home appearance desktop display sound network sync assistant
                                                     # voice input keyboard language apps updates about
lite-settings assistant|tools|voice|music|background # that page or setting
lite-settings tailscale [PORT[:HTTPS_PORT][/PATH]]   # the Tailscale page, with Funnel for that port
lite-settings index                                  # the settings by name (for the launcher's search)
lite-settings --tailscale-daemon                     # the private Tailscale's supervisor
lite-settings --ollama-daemon                        # the supervisor of the Ollama Lite downloaded
lite-settings --models-daemon                        # song and speech model downloads
```

## Use

- Ctrl+F, or just type, to search. The chips under a title go to that part of the page. The cards are in two columns where there is room, in one on a narrow window.
- Pages: Overview (network, sound, screen, theme, assistant, updates and sync at a glance, with their switches); Appearance (themes, background, icons, effects, windows, dock, clipboard history, widgets); Devices (screens, brightness, lock screen, sound, mouse and touchpad, keyboard); Network (Wi-Fi, Bluetooth, [Tailscale](../../docs/apps.md#tailscale)), sync ([docs/sync.md](../../docs/sync.md)); Assistant ([docs/ai.md](../../docs/ai.md)), images, music, tools (MCP servers, [docs/mcp.md](../../docs/mcp.md#the-users-servers)) and voice ([docs/voice.md](../../docs/voice.md#settings)); System (updates, language, default apps, about).
- The window takes its color from the wallpaper, as much as Appearance, Effects says.
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

## Files and settings

Writes in `~/.config/lite`: `settings.conf`, `theme.json`, `ai.json`, `voice.json`, `language`, `input.conf`, `displays.conf`, `weather.conf`; default apps go to `~/.config/mimeapps.list`. It tells the other parts with `reload`.

Translations (`i18n/`) are the shell's own keys plus LiteAura's `settings.*` and `common.*` keys for the pages taken from it; lines Lite adds are `lite.settings.*`, in all 26 languages.

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-settings.sock`: `open [CATEGORY]`, `close`, `toggle [CATEGORY]`, `reload`, `assistant`, `tools`, `voice`, `music`, `background`, `tailscale [TARGET]`, `sync status`, the voice daemon's `voice ...` answers, and `debug cat|search|click|scroll|type|key ...` (screenshot tests).

## Needs

A Wayland compositor (sway); `curl` (trying and signing in to MCP servers); lite-sync for the Sync page; `xdg-open` to open links. Tailscale and Ollama private copies are downloaded on request.

## Build

```sh
cargo build --release -p lite-settings
cargo test -p lite-settings
scripts/package.sh lite-settings
```

See [docs/apps.md](../../docs/apps.md#lite-settings). Licensed under GPL-3.0, like LiteAura.
