# Messages between the apps

Every app listens on a Unix datagram socket:

```
$XDG_RUNTIME_DIR/lite/<app>.sock      e.g. /run/user/1000/lite/lite-dock.sock
```

A message is one datagram of UTF-8 text, a word and optional arguments separated
by a space. There are no replies: an app that wants to know something reads the
shared files or waits for a message back.

Send one from code with `lite_ui::app::send(name, msg)` (false when the app is
not running) or `lite_core::bus::send_or_start(name, msg)`, which starts the app
as `<name> <msg>` when it is not running. From a shell, an app's own command line
sends its commands:

```sh
lite-launcher toggle
lite-settings open
```

or any datagram tool:

```sh
printf reload | socat - UNIX-SENDTO:$XDG_RUNTIME_DIR/lite/lite-dock.sock
```

## Messages by app

| App | Message | Meaning | Sent by |
|---|---|---|---|
| lite-background | `reload` | settings changed | settings, dock, launcher |
| lite-bar | `opened <app>` | a panel opened: light its button | panels |
| lite-bar | `closed <app>` | a panel closed: unlight its button | panels |
| lite-bar | `status` | volume or network changed | lite-quick |
| lite-dock | `reload` | settings or installed apps changed | settings, launcher |
| lite-dock | `ai state <disabled\|warming\|idle\|listening\|conversation\|processing\|speaking\|error>` | the assistant's state, drawn by the AI button (an error turns back to idle after two seconds by itself) | lite-chat |
| lite-dock | `ai step <action>`, `ai step` | the tool the assistant runs (its glyph on the button), or none | lite-chat |
| lite-dock | `ai asks <0\|1>` | the assistant waits for an answer while the chat is closed: the button's ring breathes | lite-chat |
| lite-dock | `ai open <0\|1>` | the chat panel is shown or hidden (the menu's Close chat) | lite-chat |
| lite-dock | `ai think <on\|off\|unsupported>` | the menu's Thinking switch | lite-chat |
| lite-dock | `ai name <text>` | the assistant's name, the menu's heading | lite-chat |
| lite-dock | `ai level <0..1> <pan>` | the voice level (and pan, -1..1) for the dots while listening or speaking | lite-chat |
| lite-launcher | `open`, `close`, `toggle` | show or hide | bar, sway keys |
| lite-quick | `open`, `close`, `toggle` | show or hide | bar |
| lite-power | `open`, `close`, `toggle` | show or hide | bar |
| lite-settings | `open`, `close`, `toggle` | show or hide | quick panel, desktop entry |
| lite-settings | `reload` | pins changed elsewhere | dock, launcher |
| lite-settings | `tailscale [PORT[:HTTPS_PORT][/PATH]]` | show the Tailscale page, with the Funnel switch for an app's local port when one is given | `lite_tailscale::open_settings` (Files) |
| lite-settings | `assistant` | show the Assistant page | lite-chat (settings button), `lite-settings assistant` |
| lite-ollama | `quit`, `ping` | stop Lite's Ollama and its supervisor; nothing (is it running?) | lite-settings (Assistant page) |
| lite-tailscale | `quit`, `ping` | stop the private Tailscale and its supervisor; nothing (is it running?) | lite-settings (Tailscale page) |
| lite-chat | `toggle`, `show`, `hide` (`open`, `close`) | show or hide | bar, sway keys, AI button |
| lite-chat | `new`, `history` | start a new chat, show the chat history | AI button menu |
| lite-chat | `think <on\|off>` | thinking on or off (ignored when the service refuses it) | AI button menu |
| lite-chat | `ask <text>` | show the panel and send `<text>` (steers the running turn if one works) | `lite-chat ask`, any app |
| lite-chat | `listen <single\|wake>`, `stop-listening` | start listening once (or for the wake word), stop listening; no voice yet: the chat shows itself, says voice is unavailable and answers `ai state error` | AI button |
| lite-chat | `stop` | stop the running answer | AI button (double tap during an answer) |
| lite-chat | `wake-word <on\|off>` | the wake word switch (ignored until there is voice) | AI button menu |
| lite-chat | `reload` | the assistant's settings changed: read `ai.json` again | lite-settings (Assistant page) |
| lite-chat | `ai sync` | the dock (re)started: send it the whole `ai ...` state again | lite-dock |
| lite-theme | `open`, `close`, `toggle` | show or hide | settings, desktop entry |
| lite-widgets | `edit`, `add`, `done` | widget edit mode (see [widgets.md](widgets.md)) | background (right click) |
| lite-calculator | `refresh` | the history changed: read it again | its MCP server |
| lite-contacts | `show`, `open <id>`, `new`, `refresh` | raise the window, open a contact, start a new one, read the data again | its widget |
| lite-calendar | `show`, `open <id> [date]`, `refresh` | raise the window, open an event (on that occurrence), read the data again | its widget, a reminder |
| lite-calendar | `remind` | a reminder is due: show it (starts the app windowless when needed) | its widget process |
| lite-calendar | `synced` | its CalDAV thread finished: read what it wrote | itself |
| lite-files-share | `wake`, `restart`, `quit` | start Gokapi now, stop it so the next request starts it with a new config, stop the share daemon | lite-files (window) |
| lite-music | `show`, `open <path>`, `refresh`, `refresh recent`, `scan`, `scan full`, `roots`, `debug …` | raise the window, play a file, read the library again, scan (`roots`: the folders changed), tests | its widget, its MCP server, the player |
| lite-music, lite-music-widgets | `player <json>` | the player's state changed (see below) | lite-music-player |
| lite-music-player | the commands below | play, pause, queue, tune in | lite-music, its widget, its MCP server, lite-feeds |
| `<app>-widgets` | `reload`, `refresh` | layout or data changed | lite-widgets, the app |

Each panel, when it opens, sends `close` to the other panels: one panel is open
at a time.

Every app's MCP server (`lite-<app> --mcp`, [mcp.md](mcp.md)) sends `refresh` to
its app and to `<app>-widgets` after a tool changed data, so the window and the
widgets show the change.

The theme is not a message: every app watches the theme files itself (inotify),
see [theming.md](theming.md).

## The music player

`lite-music --player` is the process that plays (on
[lite-audio](../audio/README.md)); it keeps playing with the Music window
closed and leaves after ten minutes stopped. A command sent while it is not
running starts it with the command (`setsid lite-music --player <command>`).
It listens on `lite-music-player`:

| Command | Does |
|---|---|
| `play` (`resume`), `pause`, `toggle`, `stop` | the transport; a paused station tunes in again on play |
| `next`, `previous` | the queue (previous restarts a track past 3 s) |
| `seek <s>`, `seek +<s>`, `seek -<s>` | absolute or relative, in seconds |
| `volume <0..100>`, `volume +<n>`, `volume -<n>`, `mute`, `unmute` | applied by the engine (heard after about 0.5 s) |
| `shuffle on\|off\|toggle`, `repeat off\|all\|one\|cycle` | the modes |
| `jump <i>`, `remove <i>`, `move <a> <b>`, `clear` | the queue |
| `load {"tracks":[ids],"start":i,"shuffle":b,"play":b}` | replace the queue with library or stored Discover tracks |
| `enqueue {"tracks":[ids],"position":"next"\|"end"}` | add without interrupting |
| `station {"stationuuid","name","stream_url","favicon",...}` | tune in a radio station |
| `url {"url","title","artist","album","cover","at"}` | play an address or a file outside the library (Feeds' episodes) from `at` seconds |
| `open <path>`, `open {"paths":[...]}` | play files or folders |
| `refresh` | the store changed: read the current track again (a favourite) |
| `state` | publish the state now |
| `subscribe <name>`, `unsubscribe <name>` | also send `player <json>` to another app |
| `quit` | stop and leave |

A JSON longer than one datagram goes as `<verb> @<file>` (a file in the
runtime folder the player reads and deletes).

On every change (track, state, a seek, volume, modes, the queue, a station's
title) the player writes `$XDG_RUNTIME_DIR/lite/music-player.json` and sends
`player <json>` to `lite-music`, `lite-music-widgets` and the subscribers:

```json
{"state":"playing","kind":"track","track_id":"…","title":"…","artist":"…","album":"…",
 "station":"","stationuuid":"","stream_title":"","cover":"/…/cover.png","position":12.5,
 "duration":215.0,"at":1797842287265,"live":false,"volume":80,"muted":false,"shuffle":false,
 "repeat":"off","index":3,"length":12,"queue_gen":7,"favorite":false,"error":""}
```

`state` is `playing`, `paused`, `loading` or `stopped`; `kind` is `track`,
`stream` (an address) or `station`. `position` was taken at `at` (ms since
the epoch): a listener moves its progress bar on its own while playing, so
nothing is sent while the sound just goes on. The queue itself is in
`~/.local/share/lite/music/queue.json` (`queue_gen` moves when it changes);
volume, modes and the place in the queue are kept in `player.json` beside it.
This is the MPRIS-like interface the bar or the quick panel can use to show
and drive what plays.

## Exchanges

**A click on the bar's status button**

```
lite-bar ──toggle──► lite-quick            (started as "lite-quick toggle" if not running)
lite-quick ──close──► lite-launcher, lite-power, lite-settings
lite-quick ──opened lite-quick──► lite-bar
```

**A pin from the dock**

```
lite-dock writes settings.conf
lite-dock ──reload──► lite-dock, lite-background, lite-settings
```

**The AI button**

```
lite-dock starts ──ai sync──► lite-chat         (if it runs; else nothing)
lite-chat ──ai think on|off|unsupported, ai name Lite, ai step, ai asks 0, ai open 0|1, ai state idle──► lite-dock
tap:         lite-dock ──show──► lite-chat       (started as "lite-chat show" if not running)
lite-chat ──ai open 1──► lite-dock
a question:  lite-chat ──ai state processing──► lite-dock   ... ──ai state idle (or error)──►
a tool:      lite-chat ──ai step notes_create──► lite-dock  ... ──ai step──►   (none)
an approval while closed: lite-chat ──ai asks 1──► lite-dock  ... answered ──ai asks 0──►
double tap:  lite-dock ──stop (during an answer), listen single──► lite-chat
lite-chat ──ai state error──► lite-dock          (no voice yet: red for two seconds)
```

lite-chat sends an `ai ...` message only when its value changed; `ai sync`
makes it send them all again.

**The gear in the quick panel**

```
lite-quick ──open──► lite-settings
lite-settings ──close──► lite-quick, ...     (it is a panel too)
```

## Adding a message

1. Handle it in the app's `App::message`.
2. If other apps send it, add a helper in `lite_core::bus` rather than spelling
   the message in several places.
3. List it in the table above.
