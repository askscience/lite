# lite-session

The files that turn sway into the Lite session. No code: configuration and small
scripts.

| File | Installed as | What it does |
|---|---|---|
| `lite-session` | `<prefix>/bin/lite-session` | picks the renderer (GPU or CPU) and the compositor (SwayFX with a GPU and `lite-swayfx` installed, else sway), starts it with a D-Bus session |
| `session-env.sh` | `<prefix>/share/lite/session-env.sh` | the system's language and keyboard layout, read by the session and the login screen |
| `sway-config` | `/etc/lite/sway-config` | keys, looks, and the `exec` of every Lite app |
| `sway-swayfx.conf` | `/etc/lite/sway-swayfx.conf` | SwayFX only (included by `sway-config` under `lite-swayfx`): blur behind Lite's windows, bar, dock, menus and panels |
| `lite.desktop` | `/usr/share/wayland-sessions/` | the session entry login screens list |
| `greeter/lite-greeter` | `<prefix>/bin/lite-greeter` | the login screen: a small sway with gtkgreet |
| `greeter/sway-greeter.conf`, `gtkgreet.css` | `/etc/greetd/` | its sway config and style |
| `greeter/greetd-config.toml`, `environments` | `<prefix>/share/lite/greetd/` | examples for greetd |
| `system/lite-powerctl` | `<prefix>/sbin/lite-powerctl` | restart, shut down, suspend as root (systems without systemd-logind); `rfkill block\|unblock wlan\|bluetooth` turns a radio off or on when `/dev/rfkill` is not writable by the user. Any other argument is refused (exit 2) |
| `system/lite-doas.conf` | `<prefix>/share/lite/doas/lite.conf` | the doas rule, to copy into `/etc/doas.d/` |
| `system/90-lite-backlight.rules` | `/usr/lib/udev/rules.d/` | brightness writable by the `video` group |

See [docs/session.md](../docs/session.md) and [docs/install.md](../docs/install.md).
