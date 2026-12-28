# Lite documentation

Lite is a desktop shell for sway made of small, separate Rust programs drawn on the
CPU. These pages explain how it is built, how the parts talk, how to build and
package each part, and how to install the whole session.

| Page | For |
|---|---|
| [architecture.md](architecture.md) | how the workspace is split: libraries, apps, session |
| [apps.md](apps.md) | every app: what it does, command line, messages, files |
| [messages.md](messages.md) | the message protocol between the apps |
| [default-apps.md](default-apps.md) | which program opens a file or a link, the standard files behind it, Settings › Default apps |
| [notifications.md](notifications.md) | the notification daemon: banners, the history, Do not disturb, the Store updates and birthday checks |
| [store.md](store.md) | the app store: package backends, AppStream catalogues, Lite's repository, the polkit agent, what each distribution needs |
| [mcp.md](mcp.md) | every app's MCP server: tools for AI clients, the catalog cache, the lazy pool |
| [chat.md](chat.md) | the assistant: its agent loop, tools, approvals, thinking, files |
| [ai.md](ai.md) | the assistant's models: Settings › Assistant, Ollama, saved setups, the local model, lite-ai |
| [voice.md](voice.md) | speech: hardware tiers (lite-hw), Vosk and eSpeak NG offline, remote engines, the voice daemon, the upper tiers |
| [video.md](video.md) | video playback: the ffmpeg engine, subsurfaces, VA-API, YouTube through yt-dlp, measurements |
| [games.md](games.md) | Happy Walk and Oorbit, native: engines, saves, LiteAura's sources, tests, frame rates |
| [lite-ui.md](lite-ui.md) | the UI library and its app runtime |
| [touchbar.md](touchbar.md) | the Touch Bar of a MacBook Pro: what it shows, how it gets the panel and the keys |
| [development.md](development.md) | writing a new app or panel |
| [porting.md](porting.md) | turning a LiteAura plugin into a Lite app, translations |
| [widgets.md](widgets.md) | desktop widgets: the grid, edit mode, manifests, writing an app's widgets |
| [building.md](building.md) | building, testing, cross-building for old CPUs |
| [packaging.md](packaging.md) | one package per app; deb, rpm and apk repositories, releases, keys |
| [install.md](install.md) | installing the session on a machine |
| [session.md](session.md) | session start, sway config, login screen |
| [boot.md](boot.md) | the boot menu and the splash: themes, when the menu hides, drawing them again |
| [t2.md](t2.md) | Macs with the T2 chip: what lite-t2 adds, for which models |
| [lock.md](lock.md) | the lock screen: how it stays locked, how the password is checked, the way back in |
| [phone.md](phone.md) | the Lite app for Android and the computer: pairing, what travels, who sees what, the apps on the phone, building |
| [sync.md](sync.md) | sync between a person's computers: what travels, who sees what, pairing, keys, merging, the browser, threats |
| [sync-server.md](sync-server.md) | a server of one's own that keeps the sealed documents: setting it up, what it can see |
| [configuration.md](configuration.md) | user files and environment variables |
| [theming.md](theming.md) | colors and looks: where they live today |
| [icons.md](icons.md) | the icon library: sets, names, resolution, tint, caches |
| [performance.md](performance.md) | the optimizations and measured numbers |
| [netbook.md](netbook.md) | the reference machine (Atom N2600, 1 GB, GMA 3600) |
| [parity.md](parity.md) | the shell compared with LiteAura's, part by part: what is done, what is missing, the order |
