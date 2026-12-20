# lite-core

The parts the Lite shell apps share. A library, not an app: each Lite package
links it statically.

- `apps`: installed apps from freedesktop desktop entries, their icons, launching.
- `settings`: `~/.config/lite/settings.conf` (dock, intellihide, icon size,
  wallpaper, pinned apps).
- `sway`: a minimal sway IPC client (windows with geometry, focus, events, output size).
- `system`: backlight, ALSA volume, Wi-Fi link, power actions.
- `status`: battery and Wi-Fi level as the bar shows them.
- `lang`: Italian and English strings, the bar date.
- `theme`: the shell's theme keys and built-in themes (`init`, `c`, `n`), the panel card, app icons, the bar height.
- `wallpaper`: the background presets.
- `bus`: app names and the messages between the apps.
- `overlay`: the host of a full-screen panel, with its fades.

See [docs/architecture.md](../docs/architecture.md) and
[docs/messages.md](../docs/messages.md). Licensed under GPL-3.0, like LiteAura.
