# Configuration

## Files

| File | Written by | Read by |
|---|---|---|
| `~/.config/lite/settings.conf` | lite-settings, lite-dock, lite-launcher | lite-dock, lite-background, lite-settings, lite-launcher |
| `~/.config/lite/chat.conf` | lite-chat (mode 0600) | lite-chat |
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

### chat.conf

```
base_url=https://api.openai.com/v1
api_key=...
model=gpt-4o-mini
name=Lite              # the assistant's name
think=0                # 1: ask the model to think
detached=0             # 1: a normal window instead of the left panel
current=1a2b3c4d5e6f   # the open chat
```

`base_url` is any OpenAI-compatible endpoint (`/chat/completions` and `/models`
are appended). The chat writes the file itself from its settings view.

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
