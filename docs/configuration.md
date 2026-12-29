# Configuration

## Files

| File | Written by | Read by |
|---|---|---|
| `~/.config/lite/settings.conf` | lite-settings, lite-dock, lite-launcher, lite-clipboard | lite-dock, lite-background, lite-settings, lite-launcher, lite-lock, lite-clipboard |
| `~/.local/state/lite/clipboard/` (0700, files 0600) | lite-clipboard, only with `clipboard_keep=1` | lite-clipboard: the history, one file per item, not encrypted |
| `~/.config/mimeapps.list` | lite-settings (Default apps), lite-files (Always open with), other desktops and programs | every program that opens files ([default-apps.md](default-apps.md)) |
| `~/.config/lite/ai.json` | lite-settings (Assistant), lite-chat (mode 0600) | lite-chat, lite-settings ([ai.md](ai.md)) |
| `~/.config/lite/chat.conf` | lite-chat (mode 0600) | lite-chat |
| `~/.local/share/lite/ollama/` | lite-settings (the Ollama Lite downloaded, its models and log) | `lite-settings --ollama-daemon` |
| `~/.local/share/lite/yue2/`, `qwen-tts/`, `downloads.json` | lite-settings (YuE2, Qwen3-TTS, the downloads under way, [ai.md](ai.md#downloads)) | `lite-settings --models-daemon`, lite-studio, lite-voice |
| `~/.config/lite/theme.json` | lite-theme, the user | every Lite app (watched) |
| `~/.config/lite/themes/<id>.json` | lite-theme (save as), the user | every Lite app (watched) |
| `~/.local/share/lite/chat/` | lite-chat (mode 0600) | lite-chat |
| `~/.config/lite/sway-config` | the user (optional) | lite-session |
| `~/.local/share/lite/calculator/history.json`, `settings.json` | lite-calculator (and its MCP server: history) | lite-calculator |
| `~/.cache/lite/mcp/<app>.json` | MCP clients (lite-mcp's catalog) | MCP clients: each app's instructions and tool list, keyed by its binary ([mcp.md](mcp.md)) |
| `~/.config/lite/input.conf` | lite-settings (Mouse, touchpad, keyboard) | `lite-background input`: the touchpad, the mouse and the keyboard; only what was changed there |
| `~/.config/lite/sync.json` (0600) | lite-sync | lite-sync, lite-settings: whether sync is on, the name, the items, the network, the relay ([sync.md](sync.md)) |
| `/etc/lite-sync-server.conf`, `/var/lib/lite-sync-server/` | the administrator, lite-sync-server | the sync server's settings and what it keeps ([sync-server.md](sync-server.md#configuration)) |
| `~/.local/share/lite/sync/` (0700, files 0600) | lite-sync | lite-sync: this computer's key, its group and what was synced ([sync.md](sync.md#files)) |
| `~/.local/share/lite/phone/` | lite-phone | lite-phone: this computer's key, the paired phones, what each phone had last, files that wait ([phone.md](phone.md#files)) |
| `~/.config/lite/wallpaper-<number>.png` | `lite-background picture` | everything that draws the wallpaper: the user's picture |
| `~/.config/lite/wallpaper-<number>.film` | `lite-background picture` | lite-background: the frames of a picture that moves ([apps.md](apps.md#lite-background)) |
| `~/.local/share/lite/clock/next-alarm` | lite-clock | lite-quick (the clock's menu) |
| `/etc/lite/sway-config` | lite-session package | lite-session |
| `~/.config/lite/weather.conf` | lite-settings (Language and region), the user | lite-bar (the weather's place) |
| `~/.local/share/lite/studio/songs/*.json` (0600) | lite-studio (its window and `--song-job` process) | the same: AI songs under way, with no key; gone once the song is on its track |
| `~/.cache/lite/studio/stems/*.stem` | lite-studio | lite-studio (window, MCP server): clips and tracks rendered ahead ([apps/studio](../apps/studio/README.md)); at most a quarter of the free disk or 2 GB, safe to delete |
| `~/.cache/lite/weather.json` | `lite-bar-weather` (started by lite-bar) | lite-bar, lite-quick (the last reading, 30 min) |
| `~/.config/lite/audio.conf` | lite-quick's sound menu (ALSA: the chosen output and input), the user | lite-audio, lite-quick |
| `~/.config/lite/language` | lite-settings (Language and region) | every app using `lite_ui::i18n`, at start |
| `~/.config/lite/voice.json` | lite-settings (Voice), the user | lite-voice (engines, language, speed, pitch), lite-chat (`speak_replies`) ([voice.md](voice.md#settings)) |
| `~/.local/share/lite/voice/vosk/` | lite-voice (`download`) | lite-voice: the Vosk models |

`XDG_CONFIG_HOME`, `XDG_DATA_HOME` and `XDG_CACHE_HOME` replace `~/.config`,
`~/.local/share` and `~/.cache` when set.

### settings.conf

```
dock=1                 # show the dock
intellihide=1          # hide it while a window covers it
dock_size=0            # icon size: 0 small (36 px), 1 medium (44), 2 large (52)
windows=windows        # windows, or tiling: Lite's windows share the screen
gap=8                  # pixels between tiles, 0 to 40; without it the sway config's
window_menu=menubar    # the focused window's menus in the bar: menubar, single, off
wallpaper=0            # 0 Night, 1 Dawn, 2 Forest, or the number of a picture
wallpaper_moves=1      # a picture that can move does
pinned=ai.storyteller.artcraft-launcher,lite-settings,foot
lock_after=5           # minutes without input before the lock (0: never)
screen_off_after=10    # and before the screens turn off (0: never)
lock_on_suspend=1      # lock before sleep
lock_music=1           # the music's controls on the lock screen
lock_notifications=1   # how many notifications wait, never their text
clipboard=1            # remember what is copied
clipboard_keep=0       # keep it after logging out, on disk, not encrypted
clipboard_mb=16        # the most it takes, in MB
```

`pinned` lists desktop entry names (the file name without `.desktop`), in dock
order. After editing it by hand, tell the apps:

```sh
lite-dock reload; lite-background reload; lite-settings reload
```

### weather.conf

```
place = Bologna            # the name shown, and geocoded when no coordinates
latitude = 44.49           # optional: skips the geocoding
longitude = 11.34
```

Without the file the place is the city of the system's time zone
(`Europe/Rome` → Rome), geocoded once through Open-Meteo and kept in the cache.
The bar fetches a reading when the last one is 30 minutes old and a default
route exists, and never while offline.

### audio.conf

```
sink = alsa:hw:1,0         # the output lite-audio plays to and the sound menu shows
source = alsa:hw:0,0       # the input the sound menu shows and lite-voice records from
```

Written by the sound menu when the mixer is ALSA's (no sound server); with a
sound server the menu sets the server's default device instead. Other lines
are kept.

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
  "profiles": [],
  "music": {
    "active": "a1",
    "profiles": [
      { "id": "a1", "name": "Studio PC", "kind": "server", "url": "http://192.168.1.10:8085", "api_key": "" }
    ]
  }
}
```

`music` is who writes AI songs ([ai.md](ai.md#music)); without `active`, nobody.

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
`LITE_LANG`, else the code in `~/.config/lite/language` (written by Settings ›
Language and region; absent means Automatic), else `LC_ALL`, `LC_MESSAGES`,
`LANG`, falling back to English
([porting.md](porting.md#translations)). The bar's date uses the weekday and month
names of the language (`lite.bar.weekdays`, `lite.bar.months`, `lite.bar.date`).

The other programs of the session follow at the next login: lite-session reads
the same file and sets `LANGUAGE`, and `LC_MESSAGES` where that locale exists
(always on musl). Only messages change: dates, numbers and the rest of the
system keep their locale, and nothing needs root. `LITE_SYSTEM_LANG` holds the
system's own locale, so Automatic still means that one.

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
| `LITE_QWEN_TTS` | the `tts-server` Qwen3-TTS speaks with, before LiteAura's and Lite's own ([voice.md](voice.md#qwen3-tts)) |
| `LITE_STRATA_DIR`, `LITE_STRATA_MODEL` | an engine and a model of the local model (Strata) to adopt, besides LiteAura's places |
| `LITE_NEUTRINO_DIR`, `LITE_NEUTRINO_DATA` | another engine for Neutrino 2, and the folder of its model instead of `~/.local/share/lite/neutrino` |
| `LITE_AUDIO`, `LITE_AUDIO_IN` | lite-audio's output and input instead of `audio.conf` (`null`, `file:<path>` for tests; [audio/README.md](../audio/README.md)) |
| `GPSD_HOST`, `GPSD_PORT` | lite-traveler: where gpsd is (default 127.0.0.1:2947) |
| `LITE_MDNS_ADDR`, `LITE_CUPS_SOCKET`, `LITE_SCANIMAGE` | lite-scanprint, for tests: a simulator's responder instead of the network, another CUPS socket, another `scanimage` ([apps/scanprint/README.md](../apps/scanprint/README.md)) |
| `LITE_VIDEOS_HWDEC=0`, `LITE_VIDEOS_TRACE`, `LITE_YTDLP`, `LITE_FFMPEG`, `LITE_FFPROBE` | lite-videos: no VA-API decoding; print the ffmpeg command and the steps to the first frame; the yt-dlp, ffmpeg and ffprobe to run ([video.md](video.md)) |
| `LITE_STORE_ROOT`, `LITE_STORE_REPO`, `LITE_STORE_OFFLINE`, `LITE_STORE_TIMING` | lite-store: the root its catalogues are read under, Lite's repository, no downloads, start times on stderr ([store.md](store.md)) |
| `LITE_HAPPYWALK_LOG`, `LITE_HAPPYWALK_SEED`, `LITE_HAPPYWALK_TEST`, `LITE_OORBIT_ENGINE`, `LITE_OORBIT_ARGS`, `OORBIT_QUERY` | the games, for measuring and tests ([games.md](games.md#measuring-and-tests)) |
| `LITE_OVERPASS` | lite-traveler: the Overpass servers asked for the places of a category (addresses with commas between) instead of the public ones |
| `LITE_POLKIT_HELPER` | the program lite-polkit-agent runs instead of polkit's helper (tests) |
| `LITE_SYNC_SERVER_CONFIG`, `LITE_SYNC_SERVER_DATA`, `LITE_SYNC_SERVER_SOCKET` | lite-sync-server: other places for its configuration, its data and its command line's socket |
| `LITE_SYNC_NET`, `LITE_SYNC_MINUTE_MS` | lite-sync, for tests: `loopback` only 127.0.0.1, `relay` only through the relay; how long its minute is |
| `LITE_HW_TIER` | the machine's tier for lite-hw (`minimal`, `mid`, `strong`, `gpu`) instead of the probe |
| `LITE_VOICE_CONFIG`, `LITE_VOICE_DIR` | lite-voice's settings file and data folder instead of `~/.config/lite/voice.json` and `~/.local/share/lite/voice` |
| `LITE_VOICE_ESPEAK_DATA` | the `espeak-ng-data` folder lite-voice uses before the installed one |
