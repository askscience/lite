# lite-sys

The machine behind Lite's top bar: Wi-Fi, Bluetooth, the mixer, radios, links,
the battery and the weather. Shared by lite-bar (the chips) and lite-quick (the
menus), so the logic is written once.

Everything is found at run time, with no per-distribution code: the same static
binary works on Debian with systemd and NetworkManager, and on Alpine with
OpenRC and wpa_supplicant.

| Module | What | How |
|---|---|---|
| `dbus` | a small blocking D-Bus client | the wire protocol over the bus socket, SASL EXTERNAL; method calls, properties, `GetManagedObjects`, signal matches, answering calls (an agent) |
| `wifi` | status, scan, connect with a password, disconnect, forget, the radio | NetworkManager over D-Bus when it owns its name, else iwd over D-Bus (with a passphrase agent), else wpa_supplicant's control socket in `/run/wpa_supplicant` |
| `bt` | adapter, devices, power, discovery, pair, connect, disconnect, forget | BlueZ over D-Bus, only when `/sys/class/bluetooth` has an adapter |
| `mixer` | outputs and inputs, volume, mute, the default device | a sound server through `pactl` when its socket exists, else ALSA's kernel control interface (`/dev/snd/controlC*` ioctls, no libasound: a static musl binary cannot load it); events from `pactl subscribe` or the control device |
| `rfkill` | radio state and switch | `/sys/class/rfkill`, events and switching through `/dev/rfkill`, else `lite-powerctl rfkill` |
| `link` | interfaces, Wi-Fi signal, online, the bar's network chip | sysfs, `/proc/net/wireless`, `/proc/net/route`; events from an rtnetlink socket |
| `mpris` | what this app plays, for the dock, the lock screen and media keys (Videos) | an MPRIS player on the session bus |
| `media` | what plays: title, artist, cover, play and pause (the lock screen, the dock) | Lite Music's messages, else MPRIS on the session bus |
| `power` | battery charge, state, time left | `/sys/class/power_supply` |
| `helper` | privileged actions | `doas -n` then `sudo -n` on `<prefix>/sbin/lite-powerctl` |
| `weather` | the reading and its cache | Open-Meteo (forecast, and geocoding of the place); `~/.cache/lite/weather.json`; the fetch only with the `fetch` feature |

Calls block: the apps run them on worker threads (lite-quick) or only on an
event (lite-bar). The `fetch` feature pulls reqwest in; lite-bar uses it in its
short-lived `lite-bar-weather` program only, so the TLS code is not mapped in
the bar itself (about 0.5 MB less PSS).

```sh
cargo test -p lite-sys
```

The tests use fake sysfs trees, a fake wpa_supplicant and recorded answers;
two read the real system bus and mixer without changing anything.

Licensed under GPL-3.0, like LiteAura.
