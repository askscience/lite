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
| lite-background | `reload` | settings changed, or the film of a moving picture is ready | settings, dock, launcher |
| lite-bar | `opened <app>` | a panel opened: light its button; `opened lite-quick:<menu>` lights the chip of that menu | panels, lite-quick |
| lite-bar | `closed <app>` | a panel closed: unlight its button (`closed lite-quick` unlights any of its chips) | panels |
| lite-bar | `app-menu items <app> <json>` | the focused window's menus, the answer to `app-menu watch` or `ask` ([Window menus](#window-menus)) | any lite-ui window app |
| lite-bar | `reload` | the settings changed: windows or tiling, the gap, the window's menus | lite-settings, `lite-bar tiling` |
| lite-bar | `status` | volume or network changed | lite-quick |
| lite-bar | `weather` | a menu found the weather reading old: fetch one now if online; or the place changed | lite-quick, lite-settings |
| lite-bar | `keyboard <0\|1\|off>` | the on-screen keyboard is hidden or shown (its button, lit while shown), or off (no button) | lite-keyboard |
| lite-bar | `notifications <unread> <dnd>` | the bell's dot and do-not-disturb icon (`dnd` is 0 or 1) | lite-notifications |
| lite-dock | `reload` | settings or installed apps changed | settings, launcher |
| lite-dock | `ai state <disabled\|warming\|idle\|listening\|conversation\|processing\|speaking\|error>` | the assistant's state, drawn by the assistant's dots (an error turns back to idle after two seconds by itself) | lite-chat |
| lite-dock | `ai asks <0\|1>` | the assistant waits for an answer while the chat is closed: the dots are livelier | lite-chat |
| lite-dock | `ai open <0\|1>` | the chat panel is shown or hidden (the menu's Close chat) | lite-chat |
| lite-dock | `ai think <on\|off\|unsupported>` | the menu's Thinking switch | lite-chat |
| lite-dock | `ai name <text>` | the assistant's name, the menu's heading | lite-chat |
| lite-touchbar | `locked`, `unlocked` | the session was locked or unlocked, also the answer to `touchbar`: over a locked session the Touch Bar shows only sound, light and clock | lite-lock |
| lite-touchbar | `reload`, `status`, `ai ...`, `player <json>`, `app-menu items ...` | the same as for the dock and the bar | settings, lite-quick, lite-chat, lite-music-player, any lite-ui window app |
| lite-lock | `touchbar` | a Touch Bar started: is the session locked? | lite-touchbar |
| lite-dock | `player <json>` | what plays, for the right end of the dock ([The music player](#the-music-player)) | lite-music-player |
| lite-dock, lite-bar, lite-quick, lite-power, lite-notifications, lite-launcher | `tone is <app> <hue> <chroma>`, `tone is <app> none` | the tone of an app's window, the answer to `tone watch` or `ask` ([The tone of a window](#the-tone-of-a-window)) | any lite-ui window app |
| lite-launcher | `open`, `close`, `toggle` | show or hide | bar, sway keys |
| lite-launcher | `up`, `down` | the three-finger swipes: `up` closes it or opens lite-overview, `down` closes lite-overview or opens it | sway gestures and keys |
| lite-overview | `open`, `close`, `toggle` | show or hide | sway keys, lite-launcher |
| lite-overview | `down` | closes it, else opens the launcher | lite-launcher |
| lite-clipboard | `open`, `close`, `toggle` | show or hide | sway keys |
| lite-clipboard | `clear`, `reload` | forget what is not pinned; read the settings again | command line; lite-settings |
| lite-lock | `reload` | read the settings again (none of its messages locks or unlocks) | lite-settings |
| lite-lock | `locked`, `unlocked` | the state changed: its daemon times the screens | lite-lock |
| lite-lock-screen | `player <json>`, `notifications <n>` | the music and the number of notifications on the lock screen | the music player, lite-notifications |
| lite-quick | `open\|toggle <menu> [x w [app]]`, `close` | show or hide a menu (`calendar`, `weather`, `network`, `bluetooth`, `sound`, `battery`) under the bar button at `x`, `w` wide, in the tone of the window of `app` (asked of sway when it is not said); a bare `open` or `toggle` is the sound menu | bar |
| lite-quick | `refresh <menu>` | a worker thread finished (a scan, a connection, the month's events) or a new weather reading came: repaint that menu if it shows | lite-quick's threads, lite-bar |
| lite-quick | `volume up\|down\|mute`, `mic mute`, `brightness up\|down`, `keyboard up\|down` | the sound and light keys: change it and show the value for a moment | sway keys |
| lite-power | `open`, `close`, `toggle` | show or hide | bar |
| lite-settings | `open [CATEGORY]`, `close`, `toggle [CATEGORY]` | open the window (on a category: `appearance`, `desktop`, `input`, `display`, `sound`, `network`, `sync`, `assistant`, `tools`, `voice`, `apps`, `language`, `updates`, `about`) or bring it forward; close it (the process stays) | quick panel, desktop entry |
| lite-settings | `debug cat NAME`, `debug search TEXT`, `debug click X Y`, `debug scroll DY`, `debug type TEXT`, `debug key enter\|esc\|backspace\|tab` | drive the window in headless screenshot tests | test scripts |
| lite-settings | `reload` | pins changed elsewhere | dock, launcher |
| lite-settings | `tailscale [PORT[:HTTPS_PORT][/PATH]]` | show the Tailscale page, with the Funnel switch for an app's local port when one is given | `lite_tailscale::open_settings` (Files) |
| lite-settings | `assistant` | show the Assistant page | lite-chat (settings button), `lite-settings assistant` |
| lite-settings | `tools` | show the assistant's MCP servers ([mcp.md](mcp.md#the-users-servers)) | `lite-settings tools` |
| lite-settings | `background` | show the wallpapers, on the Appearance page | lite-background (the desktop's menu) |
| lite-settings | `music` | show who writes AI songs, on the Assistant page | lite-studio (its AI song page) |
| lite-settings | `downloads` | a download of a model moved or ended: read where it is again | `lite-settings --models-daemon` |
| lite-settings | `sync status` | the state of sync is new: read it again ([Sync](#sync)) | lite-sync |
| lite-sync | `on`, `pair`, `item …`, … | see [Sync](#sync) | lite-settings (Sync page), `lite-sync <message>` |
| lite-phone | `show`, `yes`, `no`, `cancel`, `ring`, `send …`, `forget …`, `closed`, `copied <text>` | see [phone.md](phone.md#messages) | lite-phone's window, lite-clipboard |
| lite-models | an `Ask` as JSON (`{"add": …}`, `{"pause": ID}`, `{"resume": ID}`, `{"cancel": ID}`), `ping` | the downloads of YuE2 and Qwen3-TTS ([ai.md](ai.md#downloads)); nothing (is it running?) | lite-settings (Assistant and Voice pages) |
| lite-ollama | `quit`, `ping` | stop Lite's Ollama and its supervisor; nothing (is it running?) | lite-settings (Assistant page) |
| lite-tailscale | `quit`, `ping` | stop the private Tailscale and its supervisor; nothing (is it running?) | lite-settings (Tailscale page) |
| lite-chat | `toggle`, `show`, `hide` (`open`, `close`) | show or hide | bar, sway keys, the assistant's dots |
| lite-chat | `new`, `history` | start a new chat, show the chat history | the menu of the assistant's dots |
| lite-chat | `think <on\|off>` | thinking on or off (ignored when the service refuses it) | the menu of the assistant's dots |
| lite-chat | `ask <text>` | show the panel and send `<text>` (steers the running turn if one works) | `lite-chat ask`, any app |
| lite-chat | `listen <single\|wake>`, `stop-listening` | start listening once (or for the wake word), stop listening; no voice yet: the chat shows itself, says voice is unavailable and answers `ai state error` | the assistant's dots |
| lite-chat | `stop` | stop the running answer | the assistant's dots (double tap during an answer) |
| lite-chat | `wake-word <on\|off>` | the wake word switch (ignored until there is voice) | the menu of the assistant's dots |
| lite-chat | `reload` | the assistant's settings changed: read `ai.json` again | lite-settings (Assistant page) |
| lite-chat | `ai sync` | the dock (re)started: send it the whole `ai ...` state again | lite-dock, lite-touchbar |
| lite-theme | `open`, `close`, `toggle` | show or hide | settings, desktop entry |
| lite-widgets | `edit`, `add`, `done` | widget edit mode (see [widgets.md](widgets.md)) | background (right click) |
| lite-calculator | `refresh` | the history changed: read it again | its MCP server |
| lite-contacts | `show`, `open <id>`, `new`, `refresh` | raise the window, open a contact, start a new one, read the data again | its widget |
| lite-calendar | `show`, `open <id> [date]`, `refresh` | raise the window, open an event (on that occurrence), read the data again | its widget, a reminder |
| lite-calendar | `remind` | a reminder is due: show it (starts the app windowless when needed) | its widget process |
| lite-calendar | `synced` | its CalDAV thread finished: read what it wrote | itself |
| lite-files-share | `wake`, `restart`, `quit` | start Gokapi now, stop it so the next request starts it with a new config, stop the share daemon | lite-files (window) |
| lite-studio | `show`, `open <id>`, `play`, `stop`, `track <id>`, `changed <id>`, `refresh`, `song <id>`, `provider` | raise the window, open a project, play or stop it, put a saved pattern on a new track, take in a project the assistant changed (asks first when there are unsaved edits), read the lists again, take in an AI song that moved on or ended, read who writes AI songs | its widget, its MCP server, its own `--song-job` process, lite-settings (Assistant page) |
| lite-music | `show`, `open <path>`, `refresh`, `refresh recent`, `scan`, `scan full`, `roots`, `debug …` | raise the window, play a file, read the library again, scan (`roots`: the folders changed), tests | its widget, its MCP server, the player |
| lite-music, lite-music-widgets, lite-dock, lite-touchbar | `player <json>` | the player's state changed (see below) | lite-music-player |
| lite-music-player | the commands below | play, pause, queue, tune in | lite-music, its widget, its MCP server, lite-feeds |
| lite-videos | `show`, `refresh`, `scan`, `scan full`, `open <json paths>`, `play <json>`, `control <json>`, `debug …` | raise the window, read the library again, scan, play files, play videos by id (`video_ids`, `start`, `start_at_s`, `fullscreen`), a player command (`command`, `value`: the `videos_control` commands), tests | its widget, its MCP server |
| lite-store | `search <q>`, `app <id>`, `updates`, `installed`, `reload` | search, show an app (package or AppStream id), show a tab; read the installed packages, updates and catalogue again | `lite-store` on the command line, its MCP server |
| lite-keyboard | `toggle`, `open`, `close`, `settings`, `reload`, `forget`, `state` | show or hide the keyboard, open its settings window, read `keyboard.json` again, forget the learned words, tell the bar its state | lite-bar, sway keys, the command line |
| lite-notifications | `notify <json>`, `withdraw <app> <key>` | show a notification (replacing the one with the same `app` and `key`), take one back ([notifications.md](notifications.md#from-lite-apps)) | lite-store `--check-updates`, lite-contacts `--check-birthdays`, lite-mail |
| lite-notifications | `toggle [x w [app]]`, `open [x w [app]]`, `close`, `dnd on\|off\|toggle`, `hold <pid>\|off`, `clear`, `state`, `check <name>` | the center under the bell at `x` (width `w`) in the tone of the window of `app`, do not disturb, no banners while that process records the screen (lite-capture sends it; urgent ones still show), clear the history, send the bar its state, run a periodic check now | lite-bar, the command line |
| any lite-ui window app | `app-menu ask\|watch <reply-to>`, `app-menu unwatch [reply-to]`, `app-menu run <n>` | send the focused window's menus to `<reply-to>` (`watch`: again whenever they change); run row `n` ([Window menus](#window-menus)). Several may watch; `unwatch` without a name means lite-bar | lite-bar, lite-touchbar |
| any lite-ui window app | `tone ask\|watch <reply-to>`, `tone unwatch <reply-to>` | send the tone of the window to `<reply-to>` (`watch`: again whenever it changes) ([The tone of a window](#the-tone-of-a-window)) | lite-dock (`watch`), lite-launcher and the bar's menus (`ask`) |
| `<app>-widgets` | `reload`, `refresh` | layout or data changed | lite-widgets, the app |
| lite-voice | `listen <app>`, `hear <app>`, `wake <app> [name]`, `speak <app> <text>`, `say <app> <text>`, `stop`, `preload`, `download <app> <lang> [small\|large]`, `remove <app> <lang> [small\|large]`, `download <app> piper <voice>`, `download <app> whisper <model>`, `remove <app> whisper <model>`, `remove <app> piper <voice>`, `status <app>`, `unload`, `reload`, `state`, `ping`, `quit` | listen once (`hear`: with the shape of the sound), wait for "hey" and a name (no name: no more), speak (`say`: with its shape), stop, load the model, download or delete one, report the status, free the model, read the settings | lite-chat (for the assistant's dots in the dock), lite-settings (Voice), lite-thread, `lite-voice` on the command line |
| `<app>` | `voice state <s>`, `voice level <0..1>`, `voice wave <-127..127,...>` (a point for 3.75 ms), `voice woke`, `voice partial <text>`, `voice text <text>`, `voice none`, `voice spoken`, `voice download <pct>`, `voice status`, `voice error <code> <message>` | what the voice daemon does for the app that asked (below) | lite-voice |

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
`player <json>` to `lite-music`, `lite-music-widgets`, `lite-dock`, `lite-touchbar` and the subscribers:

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

## The voice daemon

`lite-voice --daemon` ([voice.md](voice.md), [voice/README.md](../voice/README.md))
listens on `lite-voice`. `lite_voice::client` sends its requests and starts it
when it is not running; `lite_voice::client::Reply::parse` reads the answers.
One job at a time: a request while another runs gets `voice error busy ...`,
except `listen`, which stops speaking first.

| Request | Does |
|---|---|
| `listen <app>` | listen once in the voice language; `<app>` gets the answers |
| `speak <app> <text>`, `speak <app> @<file>` | speak (Markdown is fine); a long text in a file of the runtime folder, read and removed |
| `stop` | stop listening or speaking within 50 ms (`voice error cancelled`) |
| `preload` | load the Vosk model now if it is on disk (a press on the assistant's dots: the words come next) |
| `download <app> <lang> [small\|large]` | download a model with `voice download <pct>` to `<app>` |
| `remove <app> <lang> [small\|large]` | delete a model (unloaded first), then the status to `<app>` |
| `download <app> piper <voice>` | download a Piper voice (`it_IT-paola-medium`; the engine too the first time) with `voice download <pct>` to `<app>` |
| `download <app> whisper <model>` | download Faster Whisper's `tiny` or `small` (the engine too the first time), with the same progress |
| `remove <app> whisper <model>` | delete it (the downloaded engine goes with the last model), then the status to `<app>` |
| `remove <app> piper <voice>` | delete a Piper voice (its helper stopped first; the downloaded engine goes with the last voice), then the status to `<app>` |
| `status <app>` | write `$XDG_RUNTIME_DIR/lite/voice-status.json` (`lite_voice::status::Status`), then `voice status` to `<app>` (Settings › Voice) |
| `unload`, `reload`, `state`, `ping`, `quit` | free the model, read `voice.json` again, write the state file, nothing, leave |

Answers, to `<app>`'s own socket:

| Answer | Meaning |
|---|---|
| `voice state <s>` | `downloading`, `loading`, `listening`, `processing`, `speaking`, then `idle` at the end of every job |
| `voice level <0..1>` | the voice level for the dots, about 15 times a second while listening or speaking (the chat does not use it) |
| `voice partial <text>` | the words so far (Vosk), about three times a second |
| `voice text <text>` | the words heard: listening ended |
| `voice none` | nothing was said within the wait |
| `voice spoken` | speaking ended |
| `voice download <pct>` | a model download's progress |
| `voice error <code> <message>` | `no-engine`, `microphone`, `model`, `remote`, `audio`, `cancelled` or `busy`, and a sentence in English for logs |

After each job the daemon writes `$XDG_RUNTIME_DIR/lite/voice.json`
(`job`, `model`, `tier`, `language`, `stt`, `tts`, `pid`).

## Sync

lite-sync ([sync.md](sync.md)) runs only while sync is on, so `on` is sent with
`send_or_start`. How things are is in `$XDG_RUNTIME_DIR/lite/sync.json`
(`lite_sync_core::status`), and lite-settings gets `sync status` each time it changes.

| Message | Meaning |
|---|---|
| `off` | switch sync off: the service ends |
| `quit` | end, without switching off |
| `name NAME` | this computer's name for the others |
| `item settings\|themes\|ai\|ai-keys\|bookmarks\|history\|passwords 0\|1` | share it and take it, or not |
| `net local`, `net public`, `net own [ADDRESS]` | the local network only, iroh's public relays, a relay of one's own |
| `pair` | show a code |
| `join CODE` | go to the computer that shows this code (or the QR code's link) |
| `yes`, `no` | the two numbers are the same, or not |
| `pair-stop` | enough of the pairing, or its result was read |
| `remove ID` | take a computer or a server out of the group |
| `leave` | take this one out |
| `undo N` | bring back what a change from elsewhere replaced |
| `now` | look for the others now |
| `browser bookmarks\|history\|passwords` | the browser changed them (sent by lite-browser) |
| `paper`, `paper-seen`, `paper-drop` | make a new recovery code, it was written down, there is to be none |
| `recover CODE [lite-sync-server:…]` | get the group back with a recovery code |
| `restore ITEM YYYY-MM-DD` | the item as a server had it at the end of that day |
| `hand-sites` | which sites have sign-ins here |
| `hand ID SITE…`, `hand ID *` | offer the sign-ins of these sites, or of all, to that computer |
| `hand-yes`, `hand-no` | take what another computer offers, or not |
| `hand-stop` | enough of it, or its result was read |
| `status` | write the state again |

## The tone of a window

The dock stands in the tone of the window in use. A Lite window app tells its own through
the runtime of lite-ui, only to who asked:

```
lite-dock ──tone watch lite-dock──► lite-music           (its window takes the focus)
lite-music ──tone is lite-music 25 0.05──► lite-dock    (a hue in degrees and a chroma, OKLCH)
lite-music ──tone is lite-music 160 0.04──► lite-dock    (another cover: another tone)
lite-dock ──tone unwatch lite-dock──► lite-music         (another app has the focus)
```

`tone is <app> none` is a window in the theme's own tone; no answer means the same.
`tone ask <reply-to>` gets one answer and no more: the launcher and the menus of the bar
show for a moment, so they ask once as they open, start in the tone that app had the last
time and take the answer when it comes (`lite_core::tone`).
The asking side is `lite_ui::tone` ([lite-ui.md](lite-ui.md#tone)).

## Window menus

The top bar shows the focused window's menus ([apps.md](apps.md#lite-bar)). A Lite
window app publishes them through the runtime of lite-ui, on the socket it
already has, and only to who asked:

```
lite-bar ──app-menu watch lite-bar──► lite-notes        (its window takes the focus)
lite-notes ──app-menu items lite-notes [{"id":0,"label":"New note","in":["@file"],"keys":"Ctrl+N"}, ...]──► lite-bar
lite-notes ──app-menu items lite-notes [...]──► lite-bar  (a note was opened: its actions are there now)
a row chosen: lite-bar ──app-menu run 4──► lite-notes    (App::window_menu_run)
lite-bar ──app-menu unwatch──► lite-notes                (another app has the focus)
```

`app-menu ask <reply-to>` gets one answer and no more (the bar with `single`).

The JSON is a list of rows: `id` (what `run` sends back), `label`, `icon` (a
catalog name such as `ui/plus`), `section` (a view, tab or place), `on` (the shown
section, or a switch that is on), `off` (disabled), and its place: `in` (the menu,
then the submenus in it; left out when it is the row before's), `keys` (the
shortcut shown at the right), `line` (a line before it). The shared menus are
`@app` (the window's name), `@file`, `@edit`, `@insert`, `@format`, `@view`,
`@go`, `@playback`, `@sections` and `@tools`, named by the bar in the user's
language; any other word is the title as the app writes it. An answer fits one
datagram: rows past 16 KB are left out.

The app looks at its menus again at most 200 ms after something happened in it (a
press, a key, a message) and sends them only when they differ: at rest nothing
runs. An app that publishes nothing, or is not a Lite app (foot, Flatpak apps), has
only Full screen and Close, which lite-bar asks of sway itself (`[con_id=N]
fullscreen toggle`, `[con_id=N] kill`). An app with several windows answers for
the one that last had the keyboard. lite-browser, whose window is Qt's, speaks the
same messages, and gets `tiled on|off` from the bar, for Qt does not tell it.

## Exchanges

**A click on a chip of the bar (here the network chip at x 868, 30 wide)**

```
lite-bar ──toggle network 868 30 lite-music──► lite-quick   (started with the same words if not running)
lite-quick ──close──► lite-launcher, lite-power, lite-settings
lite-quick ──opened lite-quick──► lite-bar
lite-quick ──opened lite-quick:network──► lite-bar     (lights that chip)
a scan or a connection ends: lite-quick's thread ──refresh network──► lite-quick
a click on another chip:     lite-bar ──toggle sound 838 30──► lite-quick   (switches menus)
Esc or a click outside:      lite-quick ──closed lite-quick──► lite-bar
```

**The weather**

```
the cached reading is 30 min old and a default route exists (minute tick, network event):
lite-bar runs "lite-bar-weather"; the child writes ~/.cache/lite/weather.json and exits
lite-bar ──refresh weather──► lite-quick          (the menu, if it shows, reads the cache)
the menu opens with an old reading: lite-quick ──weather──► lite-bar
```

**A pin from the dock**

```
lite-dock writes settings.conf
lite-dock ──reload──► lite-dock, lite-background, lite-settings
```

**The assistant's dots**

```
lite-dock starts ──ai sync──► lite-chat         (if it runs; else nothing)
lite-chat ──ai think on|off|unsupported, ai name Lite, ai asks 0, ai open 0|1, ai state idle──► lite-dock
tap:         lite-dock ──show──► lite-chat       (started as "lite-chat show" if not running)
lite-chat ──ai open 1──► lite-dock
a question:  lite-chat ──ai state processing──► lite-dock   ... ──ai state idle (or error)──►
an approval while closed: lite-chat ──ai asks 1──► lite-dock  ... answered ──ai asks 0──►
double tap:  lite-dock ──stop (during an answer), listen single──► lite-chat
lite-chat ──ai state error──► lite-dock          (no voice yet: red for two seconds)
```

lite-chat sends an `ai ...` message only when its value changed; `ai sync`
makes it send them all again.

**Settings**

```
lite-settings ──close──► lite-quick, ...     (it is a panel too)
```

## Adding a message

1. Handle it in the app's `App::message`.
2. If other apps send it, add a helper in `lite_core::bus` rather than spelling
   the message in several places.
3. List it in the table above.
