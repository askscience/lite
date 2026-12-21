# Configuration

## Files

| File | Written by | Read by |
|---|---|---|
| `~/.config/lite/settings.conf` | lite-settings, lite-dock, lite-launcher | lite-dock, lite-background, lite-settings, lite-launcher |
| `~/.config/lite/ai.json` | lite-settings (Assistant), lite-chat (mode 0600) | lite-chat, lite-settings ([ai.md](ai.md)) |
| `~/.config/lite/chat.conf` | lite-chat (mode 0600) | lite-chat |
| `~/.local/share/lite/ollama/` | lite-settings (the Ollama Lite downloaded, its models and log) | `lite-settings --ollama-daemon` |
| `~/.config/lite/theme.json` | lite-theme, the user | every Lite app (watched) |
| `~/.config/lite/themes/<id>.json` | lite-theme (save as), the user | every Lite app (watched) |
| `~/.local/share/lite/chat/` | lite-chat (mode 0600) | lite-chat |
| `~/.config/lite/sway-config` | the user (optional) | lite-session |
| `~/.local/share/lite/calculator/history.json`, `settings.json` | lite-calculator (and its MCP server: history) | lite-calculator |
| `~/.cache/lite/mcp/<app>.json` | MCP clients (lite-mcp's catalog) | MCP clients: each app's instructions and tool list, keyed by its binary ([mcp.md](mcp.md)) |
| `/etc/lite/sway-config` | lite-session package | lite-session |

`XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` replace `~/.config`,
`~/.local/share` and `~/.cache` when set.

### settings.conf

```
dock=1                 # show the dock
intellihide=1          # hide it while a window covers it
dock_size=0            # icon size: 0 small (36 px), 1 medium (44), 2 large (52)
wallpaper=0            # 0 Night, 1 Dawn, 2 Forest
pinned=ai.storyteller.artcraft-launcher,lite-settings,foot
```

`pinned` lists desktop entry names (the file name without `.desktop`), in dock
order. After editing it by hand, tell the apps:

```sh
lite-dock reload; lite-background reload
```

### ai.json

The assistant's models, written by Settings › Assistant and read by the chat
(mode 0600: it holds the API key). The fields and their meaning are in
[ai.md](ai.md#files); a short example:

```json
{
  "enabled": true,
  "name": "Lite",
  "provider": "openai",
  "openai_base_url": "https://api.openai.com/v1",
  "openai_api_key": "...",
  "openai_model": "gpt-4o-mini",
  "think_level": "medium",
  "idle_minutes": 10,
  "profiles": []
}
```

`openai_base_url` is any OpenAI-compatible endpoint (`/chat/completions` and
`/models` are appended). `LITE_AI_CONFIG` moves the file.

### chat.conf

```
detached=0             # 1: a normal window instead of the left panel
current=1a2b3c4d5e6f   # the open chat
```

An older chat.conf also has `base_url`, `api_key`, `model`, `name` and
`think`: the first time `ai.json` is missing they are imported into it, and
the chat stops writing them to chat.conf.

`~/.local/share/lite/chat/` holds the chats: `chats.json` (the history list) and
one `<id>.json` per chat ([chat.md](chat.md#files)). The single `chat.json` of
earlier versions becomes the first chat of the history.

## Installed apps

The launcher and the dock read desktop entries from `XDG_DATA_DIRS`
(`/usr/local/share:/usr/share` when unset, plus the Flatpak exports added by
lite-session) and `~/.local/share/applications`. Icons come from the hicolor,
Adwaita and AdwaitaLegacy themes and `/usr/share/pixmaps`, SVG or PNG.

## Language

Every Lite app uses `lite_ui::i18n` and the same 26 languages as LiteAura:
`LITE_LANG`, else `LC_ALL`, `LC_MESSAGES`, `LANG`, falling back to English
([porting.md](porting.md#translations)). The bar's date uses the weekday and month
names of the language (`lite.bar.weekdays`, `lite.bar.months`, `lite.bar.date`).

## Environment variables

| Variable | Effect |
|---|---|
| `LITE_UI_FONT_DIR` | folder searched first for the Roboto files |
| `LITE_UI_TRACE=1` | every frame's area and time on stderr |
| `LITE_UI_SWIZZLE=1` | always convert buffers to BGRA |
| `LITE_UI_CPU_FADE=1` | panels fade on the CPU instead of by the compositor |
| `LITE_UI_RESERVE_TOP` | height in px of a top bar (lite-session sets 30): a window that picks its own size stays small enough not to slide under it, because sway centers new floating windows on the whole output |
| `LITE_LANG` | interface language of apps using `lite_ui::i18n` |
| `LITE_I18N_DIR` | folder of catalogs (`<app>/<code>.json`) used instead of the installed ones |
| `LITE_AI_CONFIG` | the assistant's settings file instead of `~/.config/lite/ai.json` |
| `LITE_OLLAMA_DIR` | the folder of the Ollama Lite downloads instead of `~/.local/share/lite/ollama` |
| `LITE_STRATA_DIR`, `LITE_STRATA_MODEL` | an engine and a model of the local model (Strata) to adopt, besides LiteAura's places |
