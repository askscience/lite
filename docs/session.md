# Session and login screen

## Start

`lite-session` (from the lite-session package) prepares the environment and starts
sway:

- `XDG_RUNTIME_DIR` (created under `/tmp` when the login did not make one);
- `WLR_RENDERER=pixman`: sway draws on the CPU;
- `LIBSEAT_BACKEND=seatd` when seatd runs (`/run/seatd.sock`, as on Alpine);
  otherwise libseat uses systemd-logind (Debian, Fedora);
- `LANG` and `XKB_DEFAULT_LAYOUT` (with `XKB_DEFAULT_VARIANT`) from the system's
  settings (`session-env.sh`: `/etc/locale.conf`, `/etc/default/locale`,
  `/etc/default/keyboard`, `/etc/vconsole.conf`, `/etc/conf.d/loadkmap`),
  English with a US keyboard when the system names none; sway takes the layout from them because
  the system sway config sets none;
- `XDG_CURRENT_DESKTOP=sway`, `XDG_SESSION_TYPE=wayland`;
- `XDG_DATA_DIRS` with the Flatpak export folders, so Flatpak apps show in the
  launcher and the dock;
- a D-Bus session bus (`dbus-run-session`) as long as sway lives.

The sway config is `~/.config/lite/sway-config` when the user has one,
otherwise `/etc/lite/sway-config`.

## The sway config

Looks: thin borders, small gaps, no title bars, no Xwayland, no swaybg (lite-background
draws the background).

| Keys | Action |
|---|---|
| Super (released alone), Super+D | launcher |
| Super+C | chat |
| Super+Return | terminal (foot) |
| Super+Q | close the window |
| Super+F | full screen |
| Super+Shift+Space | floating on or off |
| Super+arrows, Super+Shift+arrows | focus, move |
| Super+1..4, Super+Shift+1..4 | workspaces |
| Super+Shift+C | reload the config |
| Super+Shift+E | leave the session |

Then it starts the shell, one `exec` per app. Remove a line to run without that
part.

```
exec lite-background
exec lite-bar
exec lite-dock
exec lite-launcher
exec lite-quick
exec lite-power
exec lite-settings
exec lite-chat
```

Two more lines start helpers that are not panels: `exec lite-widgets` starts the
widget process of each app with widgets on the desktop, and
`exec lite-files --share-daemon` keeps the Files share links reachable. The
share daemon quits at once when file sharing is off; when it is on it holds only
a small gate on the share port and starts Gokapi on the first request (see
[apps/files/README.md](../apps/files/README.md#share-links)). Without the line,
the links answer only after Files has shared or listed links in the session.
`exec lite-settings --tailscale-daemon` keeps Lite's private Tailscale running
when the user started it in Settings > Tailscale (it supervises a user-level
`tailscaled`, see [tailscale/README.md](../tailscale/README.md)); it quits at
once when the private Tailscale is off or the machine's own Tailscale is used.

The panels could also start on demand (the bar starts a panel that is not running
on the first click), at the cost of a slower first opening.

## Login screen

greetd runs `lite-greeter` as its greeter user (`greetd`; `_greetd` on Debian): a sway with
`/etc/greetd/sway-greeter.conf` that shows gtkgreet full screen, styled by
`/etc/greetd/gtkgreet.css` (the Night background from
`<prefix>/share/lite/wallpaper.png`, a dark card, a blue button).

gtkgreet asks for the user, then the password, and starts the session named in
`/etc/greetd/environments` (`lite-session`). Then the greeter's sway exits and
greetd starts the user's session on the same VT.

The greeter's labels are in English: gtkgreet has no Italian translation.

To change the login background, write a new PNG:

```sh
lite-background png /usr/local/share/lite/wallpaper.png 1024 600 1   # Dawn
```
