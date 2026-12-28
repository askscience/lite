# Architecture

## The pieces

```
lite/                    Cargo workspace
├── ui/          lite-ui      library: drawing, text, controls, animations, app runtime
├── core/        lite-core    library: settings, apps, sway IPC, status, messages
├── compat/      lite-compat  the host-free parts of LiteAura's SDK, for ported cores
├── office/      lite-office  what Word, Calc and Impress share: files, versions, recovery, passwords, XML edited in place
├── mcp/         lite-mcp     MCP over stdio: app servers, client, catalog cache, lazy pool
├── audio/       lite-audio   playback and recording: symphonia decoding, ALSA through the kernel, HTTP streams
├── video/       lite-video   video playback for Videos and the preview of Files: ffmpeg child, A/V clock, frame pacing
├── tailscale/   lite-tailscale  Tailscale: the shared assistant with Lite's paths, the daemon's supervisor, Funnel for apps
├── ai/          lite-ai      the assistant's models: settings, saved setups, Ollama, local servers, the local model
├── hw/          lite-hw      the machine's tier: processor, memory, graphics cards and VRAM
├── voice/       lite-voice   speech: Vosk and eSpeak NG linked in, remote engines, the voice daemon
├── sys/         lite-sys     the machine behind the top bar: Wi-Fi, Bluetooth, mixer, rfkill, links, battery, weather
├── crates/      LiteAura library crates copied as they are (tsassist); crates/sync.py refreshes them
├── apps/
│   ├── background/  lite-background   the desktop background
│   ├── bar/         lite-bar          the top bar
│   ├── dock/        lite-dock         the dock
│   ├── launcher/    lite-launcher     app search and grid
│   ├── quick/       lite-quick        the top bar's menus: calendar, weather, Wi-Fi, Bluetooth, sound, battery
│   ├── power/       lite-power        the power menu
│   ├── lock/        lite-lock         lock screen, idle, sleep, screens off (lock.md)
│   ├── overview/    lite-overview     the windows of every workspace
│   ├── clipboard/   lite-clipboard    the clipboard's history
│   ├── sync/        lite-sync         settings, themes, AI services and the browser the same on one's computers (core/ = all but the network, net/ = the network; sync.md)
│   ├── sync-server/ lite-sync-server  keeps the sealed documents, without a desktop (sync-server.md)
│   ├── phone/       lite-phone        the Lite app for Android and its service here (link/ = the network, same/ = the apps' data in both, shell/ = the Wayland screen inside the app, android/ = the app; phone.md)
│   ├── installer/   lite-installer    puts Lite on a disk from the live USB stick (core/ = plan, probe, engine, helper protocol)
│   ├── settings/    lite-settings     the settings window
│   ├── chat/        lite-chat         chat with OpenAI-compatible services
│   ├── theme/       lite-theme        the theme editor
│   ├── happywalk/   lite-happywalk    a game (Bevy), a workspace of its own (docs/games.md)
│   ├── oorbit/      lite-oorbit       a game (Godot, game/) and the program that holds its planet
│   └── calculator/  lite-calculator   ported from LiteAura (core/ = its logic)
├── session/     lite-session sway config, session script, login screen, system rules
├── scripts/package.sh        one archive per package
├── scripts/port-plugin.py    detaches a LiteAura plugin's core (docs/porting.md)
├── games/                    lite-games: what the two games share, the window shown without a graphics card
├── scripts/sync-game.py      copies a LiteAura game's sources into its app (docs/games.md)
├── scripts/i18n-fill.py      fills app catalogs from LiteAura's translations
├── scripts/sync-icons.py     copies LiteAura's icon library into icons/ (docs/icons.md)
├── icons/       lite-icons   the icon library: base catalog and sets, drawn by lite-ui's icon
└── docs/
```

Dependencies only go downwards:

```
 apps (9 binaries)
   │ └──────────────┐
   ▼                ▼
lite-core ──────► lite-ui ──► wayland-client, tiny-skia (via resvg), ab_glyph, kbvm
```

- **lite-ui** knows nothing about Lite: no settings, no app names. Any Wayland
  client can use it. Its controls (buttons, fields, a text editor, menus,
  dialogs, toasts, ...) are shared by every app, in modules named after
  LiteAura's web UI components ([lite-ui.md](lite-ui.md)); an app never draws a
  control of its own. The rules for narrow windows live there too (`compact`,
  `panes`, `back`): a window made small switches to the same compact layout as
  LiteAura's, without code of its own for it.
- **lite-core** holds what two or more apps need: the settings file, installed
  apps, which app opens what ([default-apps.md](default-apps.md)), sway IPC, machine status, strings, the shell's theme keys and built-in
  themes, the panel host and the message helpers.
- **lite-mcp** is the Model Context Protocol for the apps
  ([mcp.md](mcp.md)): it depends on `serde_json` only, not on lite-ui. Every
  ported app links it to serve its tools with `lite-<app> --mcp`; lite-chat
  links it as the client.
- **lite-audio** plays sound ([audio/README.md](../audio/README.md)): the
  decoders, the ALSA kernel interface (no libasound, so static musl binaries
  play), HTTP streams, the playback engine and the microphone
  (`lite_audio::capture`). Music's player process and lite-voice use it; it
  depends on neither lite-ui nor lite-core.
- **lite-video** plays videos ([video.md](video.md)): an ffmpeg child decodes
  into the shared memory of a subsurface (`lite_ui::video`), lite-audio's sink
  keeps the time. Videos and Files use it.
- **lite-tailscale** is Tailscale for Lite ([tailscale/README.md](../tailscale/README.md)):
  LiteAura's distro-neutral setup assistant (`crates/tsassist`, copied) with
  Lite's paths, the supervisor of the private daemon (`lite-settings
  --tailscale-daemon`) and the calls an app uses to put a local port on Funnel.
- **lite-sys** is the machine behind the top bar ([sys/README.md](../sys/README.md)):
  Wi-Fi through NetworkManager, iwd or wpa_supplicant, Bluetooth through BlueZ
  (a small D-Bus client of its own), the mixer through a sound server or ALSA's
  kernel controls, rfkill, link events, the battery and the weather, all found
  at run time. lite-bar draws the chips from it and lite-quick the menus, so the
  logic is written once. No UI.
- **lite-ai** is the logic of the assistant's models ([ai/README.md](../ai/README.md),
  [ai.md](ai.md)): the settings Settings › Assistant writes and lite-chat
  reads, saved setups, model lists, context windows, Ollama (the machine's or
  a private copy supervised by `lite-settings --ollama-daemon`), local servers
  started on demand and the local model's hardware probe. No UI.
- **lite-hw** sorts the machine into a tier (minimal, mid, strong, GPU) from
  the processor's cores and vector extensions, the memory and the graphics
  cards with their VRAM ([hw/README.md](../hw/README.md)); lite-voice picks
  its engines by it and lite-ai decides where local models are offered. No UI.
- **lite-voice** is speech ([voice/README.md](../voice/README.md),
  [voice.md](voice.md)): Vosk and eSpeak NG linked statically, the remote
  engines on the assistant's saved setups, models on demand, and the daemon
  the dock and the chat talk to. No UI.
- **Each app** is one binary with one job, on lite-ui's runtime (layer surfaces
  and ordinary windows alike). lite-chat runs its agent loop on a worker thread
  per turn ([chat.md](chat.md)).

## One process per part

Each part of the shell is a separate process, started by the sway config
(one ordered `exec sh -c '... lite-bar & lite-dock & ...'`, see
[session.md](session.md#the-sway-config)). This gives:

- **Separate packages.** Install only the parts you want. Without lite-dock there
  is no dock; without lite-chat the bar's chat button starts nothing.
- **Separate failures.** A crash in the chat does not take the bar with it;
  sway keeps running and `swaymsg exec lite-chat` brings it back.
- **Separate updates.** Replace one binary and restart that one process.

The cost is memory: each process has its own Wayland connection and glyph cache.
Fonts are mapped from disk, so their pages are shared between processes; at
start the nine processes take about 22 MB together (see
[performance.md](performance.md)).

## Talking between apps

The apps never call each other's code. They send short text messages to Unix
datagram sockets at `$XDG_RUNTIME_DIR/lite/<app>.sock` (see
[messages.md](messages.md)). State that several apps read lives in files:
`~/.config/lite/settings.conf` is written by lite-settings, the dock and the
launcher, and read by the dock, the background and the settings; a `reload`
message tells them to read it again.

One exchange has an answer: the top bar's app menu. When it opens, lite-bar
sends `app-menu ask lite-bar` to the focused Lite window's app, whose lite-ui
runtime answers with the window's sections and actions as one JSON datagram and
later runs the row chosen (`app-menu run <n>`). Nothing is kept or sent while
the menu is closed. Windows of other apps get Full screen and Close through
sway's IPC ([messages.md](messages.md#window-menus)).

## Tools for AI clients

Each ported app is also an MCP server: `lite-<app> --mcp` serves the app's
tools (LiteAura's agent tools, ported) on stdin and stdout, with no window and
no Wayland connection. It works on the same files as the window and sends the
window `refresh` after a change. Clients find the servers through the
`X-Lite-MCP` key of the desktop entries and read their tool lists from a cache
in `~/.cache/lite/mcp/`, so no server runs until a tool is called. See
[mcp.md](mcp.md).

## Surfaces

All shell parts are wlr-layer-shell surfaces:

| App | Layer | Placement |
|---|---|---|
| lite-background | background | whole output |
| lite-bar | top | top edge, 30 px, keeps its height free of windows |
| lite-dock | top | bottom center; slides by its margin when it hides |
| lite-launcher, lite-quick, lite-power, lite-theme, lite-overview, lite-clipboard | overlay | whole output below the bar; unmapped when closed |
| lite-chat | top (docked) or xdg-shell window (detached) | left edge, keeps its width free; detached it floats (sway rule) |

Windows of Lite apps draw their own rounded card and shadow
(`lite_ui::widgets::window`): the surface keeps a transparent margin for the
shadow and only the card takes the pointer (input region). The window geometry
of a lite-ui window covers the shadow too, since sway clips a floating window
to its geometry (a shadow outside it was cut square at the corners). Close and
Full screen sit at the left of every window's header, drawn and run by the
lite-ui runtime ([lite-ui.md](lite-ui.md#window-controls)). The sway config
gives them no border and makes them float.

The overlay panels start 30 px down, so the bar stays visible and clickable while a
panel is open: clicking another bar button switches panel in one click.

## Panels

The four overlay panels share one pattern, from `lite_core::overlay::Overlay`:

- The surface is created at start, configured once, and unmapped while closed.
  Opening maps it again with the buffers it already had.
- Opening and closing fade: by the compositor when it supports
  `wp_alpha_modifier_v1` (no repaint at all while fading), otherwise by blending
  a cached picture of the panel each frame.
- On open the panel tells the others to close and the bar to light its button
  (`bus::panel_opened`); on close it tells the bar (`bus::panel_closed`).
- Esc or a click outside the panel's card closes it.
