# Session and login screen

## Start

`lite-session` (from the lite-session package) prepares the environment and starts
sway, or SwayFX ([Compositor](#compositor)):

- `XDG_RUNTIME_DIR` (created under `/tmp` when the login did not make one);
- the renderer: the GPU when a render node belongs to a driver Mesa (or
  NVIDIA's) can draw with, else `WLR_RENDERER=pixman` (the CPU: a firmware
  framebuffer, the netbook); `LITE_RENDERER=gpu|pixman` overrides;
- `LITE_COMPOSITOR=swayfx` or `sway`, the compositor it chose;
- `LIBSEAT_BACKEND=seatd` when seatd runs (`/run/seatd.sock`, as on Alpine);
  otherwise libseat uses systemd-logind (Debian, Fedora);
- `LANG` and `XKB_DEFAULT_LAYOUT` (with `XKB_DEFAULT_VARIANT`) from the system's
  settings (`session-env.sh`: `/etc/locale.conf`, `/etc/default/locale`,
  `/etc/default/keyboard`, `/etc/vconsole.conf`, `/etc/conf.d/loadkmap`),
  English with a US keyboard when the system names none; sway takes the layout from them because
  the system sway config sets none;
- `XDG_CURRENT_DESKTOP=Lite:sway` (Lite for its default apps,
  [default-apps.md](default-apps.md); sway for the portals), `XDG_SESSION_TYPE=wayland`;
- `XDG_DATA_DIRS` with the Flatpak export folders, so Flatpak apps show in the
  launcher and the dock;
- a D-Bus session bus (`dbus-run-session`) as long as sway lives.

The sway config is `~/.config/lite/sway-config` when the user has one,
otherwise `/etc/lite/sway-config`.

## Compositor

| Machine | Compositor |
|---|---|
| GPU renderer and `lite-swayfx` installed | SwayFX (`lite-swayfx`): blur behind Lite's translucent surfaces |
| GPU renderer, no `lite-swayfx` | sway |
| CPU renderer (pixman) | sway: SwayFX draws with the GPU only |

`LITE_COMPOSITOR=sway` or `swayfx` in the environment of `lite-session`
overrides the choice (forcing SwayFX on a machine without a GPU leaves nothing
on screen; without `lite-swayfx` installed the session falls back to sway).
`lite-swayfx` is SwayFX built for each distribution and kept in
`/usr/lib/lite/swayfx`, so the distribution's sway stays as it is
([packaging.md](packaging.md#swayfx)); lite-session recommends it.

Both read the same config. Its line

```
include /etc/lite/sway-$LITE_COMPOSITOR.conf
```

loads `/etc/lite/sway-swayfx.conf` under SwayFX only (sway skips a missing
include quietly; plain sway would refuse SwayFX's commands). That file turns
blur and SwayFX's shadow on for Lite's windows (`for_window [app_id="^lite-"]
blur enable, shadows enable`) and blur on for the layer surfaces (`layer_effects`
for `lite-bar`, `lite-dock`, their menus, the panels and the widget editor, with
`blur_ignore_transparent` so only painted pixels blur). Under SwayFX the
compositor draws the corners and the shadow of Lite's windows: a window has no
shadow margin, its geometry is its card ([lite-ui.md](lite-ui.md#windows)),
because SwayFX blurs and dims a window's whole geometry and a shadow drawn by
the window showed as a dark blurred box around it. `corner_radius`,
`shadow_blur_radius`, `shadow_offset` and `shadow_color` match the theme's
card; SwayFX's `corner_radius` is global, so other programs' windows get the
same corners (no blur, no shadow). Windows have no `blur_ignore_transparent`
in SwayFX: the corner radius keeps the blur inside the card, and `blur_xray`
stays off so a window blurs what is really behind it. Layer surfaces keep
their own corners and shadows. Lite's SwayFX leaves what is under a shadow sharp
(`scenefx-*-sharp-shadows.patch`: black and less than half opaque counts as
transparent), as around windows; unpatched it blurs under every pixel that is
not fully transparent, and the shadow of the dock and the menus is a halo. The
blur's colors stay neutral (`blur_brightness`, `blur_contrast`,
`blur_saturation` 1.0, `blur_noise` 0): SwayFX's defaults darken the blurred
area. A copied `~/.config/lite/sway-config` needs the
`include` line too. lite-bar sends the theme's blur radius and passes (and blur
off for `style.blur` off), corner radius and shadow (color alpha 0 with
`style.shadows` off) to SwayFX when it starts and whenever the theme changes
([theming.md](theming.md#glass)). The apps and this file go together: apps
built before it keep their shadow margin (the dark box), and with an older
file the windows' corners show square blurred patches.

The apps read `LITE_COMPOSITOR` to know that the compositor blurs; on other
compositors they look for `ext-background-effect-v1` instead.

## The sway config

Looks: thin borders, small gaps, no title bars, no Xwayland, no swaybg (lite-background
draws the background). A window takes the focus on a click, not when the
pointer passes over it (`focus_follows_mouse no`). Over a full screen window the
top edge brings [lite-bar](apps.md#lite-bar) and the bottom edge the
[dock](apps.md#lite-dock).

| Keys | Action |
|---|---|
| Super (released alone), Super+D | launcher |
| Super+C | chat |
| Super+Return | terminal (lite-terminal, else foot) |
| Super+Q | close the window |
| Super+F | full screen |
| Super+Shift+Space | the focused window: floating, or a tile |
| Super+T | windows or tiling, for the whole desktop (`lite-bar tiling toggle`) |
| Super+arrows, Super+Shift+arrows | focus, move |
| Super+1..9, Super+Shift+1..9 | go to a workspace, move the window there |
| Super+. and Super+, (or Ctrl+Alt+Left and Ctrl+Alt+Right) | next and previous workspace (`lite-bar workspace next\|prev`) |
| Super+N | a new workspace (`lite-bar workspace new`) |
| Super+Shift+N | remove this workspace: its windows go to the one before, else after (`lite-bar workspace remove`) |
| Super+Tab | every window of every workspace (`lite-overview toggle`) |
| Alt+Tab, Alt+Shift+Tab | the next and the previous window of the workspace (`lite-overview next\|prev`) |
| Super+V | the clipboard's history (`lite-clipboard toggle`) |
| Super+L | lock ([lock.md](lock.md)) |
| Super+K | show or hide the on-screen keyboard (`lite-keyboard toggle`) |
| Print, Shift+Print, Alt+Print | a screenshot of the whole screen, a region, the focused window (`lite-screenshot full\|region\|focused`): saved to `~/Pictures/Screenshots` and copied |
| Ctrl+Print | start a screen recording, or stop the one that is on (`lite-capture toggle`) |
| Ctrl+Alt+Down, Ctrl+Alt+Up | as the swipes down and up below |
| the sound, microphone and light keys | volume, mute, the screen's and the keyboard's light, with a card that shows the value (`lite-quick volume up` and its like); also while locked |
| Super+Space | the other keyboard layout, when Settings has two |
| Super+Shift+C | reload the config |
| Super+Shift+E | leave the session |

### Windows and tiling

Settings > Appearance > Windows > Layout, one choice for every workspace as in LiteAura:

- **Windows** (the default): Lite's windows float. The plain mouse moves one by its
  header and resizes it from any side or corner
  ([lite-ui.md](lite-ui.md#windows)). Other programs' windows are tiled by sway.
- **Tiling**: Lite's windows are tiles too. A new one takes half of the focused
  tile, split along its longer side. The password dialog stays floating, and so
  does a window put so with Super+Shift+Space.

The config has the rule for Windows (`for_window [app_id="^lite-"] ... floating
enable`); with Tiling on, lite-bar adds one after it, at its start and whenever
sway reads its config again, and follows the focus on the sway events it already
gets. Switching moves the open windows: into tiles in the order they stand on the
screen, and back to the size and place each had (a window opened as a tile goes
around the middle). Gap is `gaps inner`, left at the config's 4 px until it is set.

Dragging the gap between two tiles resizes them. lite-bar keeps a see-through
strip in every gap of the workspace on screen (`apps/bar/src/seams.rs`), 12 px wide
with the usual gap: the gap and the 4 px that Lite's tiles leave to it on each side.
It lies under the windows, so what floats is never covered. The strips are looked at
once, 60 ms after a window or workspace event, and not otherwise. Super with the right
button resizes a tile from anywhere in it; Super with the left one moves it onto
another tile, to swap or split it.

### The Super key

sway sees no difference between a tap of Super and Super held to drag a window: the
binding on its release runs in both cases. So the config binds Super going down and up
to commands that do nothing (`nop lite-super down`, `up`), lite-bar hears both as
binding events and opens the launcher for a tap only: when no window changed its place
or size in between and, over tiles, when it was shorter than 0.6 s (a tile stays in
its place until it is dropped).

### Gestures

LiteAura's touchpad gestures, as sway's `bindgesture` lines:

| Three-finger swipe | Action |
|---|---|
| left | next workspace |
| right | previous workspace |
| down | open the launcher, or close the overview |
| up | open the overview (lite-overview), or close the launcher |

The steps run `lite-bar workspace next|prev`, which follows LiteAura's rule:
past the last workspace a new one when the current holds windows (up to 9),
else back to the first; from the first, back to the last. It talks to sway
directly, so it works without the bar.

sway runs a gesture once, when the fingers lift: the workspace does not follow
the fingers as in LiteAura (continuous gestures need the touchpad's events
themselves; see [parity.md](parity.md#gestures)). A touchpad that reports two
fingers only (many netbook pads; `libinput list-devices` shows it) has the keys
instead.

Then it starts the shell with one ordered command. Remove a name to run
without that part.

```
exec sh -c 'lite-background fix-outputs; \
    lite-background & lite-bar & lite-dock & lite-launcher & lite-quick & \
    lite-power & lite-settings & lite-chat & lite-theme & lite-widgets & \
    lite-files --share-daemon & lite-settings --tailscale-daemon & \
    lite-polkit-agent & lite-notifications & lite-keyboard --daemon & lite-lock --daemon & \
    lite-clipboard & lite-sync --daemon &'
```

### Screens

Settings > Devices sets each screen's scale, resolution and refresh rate, turns it on
or off and says where it stands beside the others. A change goes to sway at once and
asks "Keep these settings?": without an answer in 15 seconds the screens go back to
how they were, and so do the windows it moved. What is kept is written to
`~/.config/lite/displays.conf`, one `output` line of sway configuration per screen,
which the sway config includes, so it holds from the first frame of the next login,
after a reload and when a screen is plugged in again:

```
output "Dell Inc. U2720Q ABC123" enable mode 3840x2160@59.997Hz scale 1.5 position 1536 0
output "Apple Computer Inc Color LCD Unknown" enable mode 3072x1920@60.000Hz scale 2 position 0 0
```

- A screen is named by make, model and serial, so it keeps its settings on another
  connector; by the connector when it says none of them, or when two equal screens
  are connected. Lines of screens that are not there are kept.
- One screen always stays on. A laptop whose own panel is turned off beside a monitor
  gets it back when the monitor is not there: `lite-background` hears sway's output
  events, brings a screen that comes or goes to its saved settings and turns one on
  when none is left. Windows left outside the screens are brought back in.
- The bar, the dock and the widgets go to a screen that is there when theirs is
  turned off; every screen has the wallpaper.
- A copy of the sway config made before this (`~/.config/lite/sway-config`) lacks the
  `include ~/.config/lite/displays.conf` line: `fix-outputs` sets the saved screens at
  login all the same.

The logic is `lite_core::displays`; the map of the screens is `lite_ui::screenmap`.

### fix-outputs

`lite-background fix-outputs` runs first and the shell waits for it: it turns
off outputs that sway reports active with no mode (`0x0`). Some Macs show such a
phantom `eDP-2` next to the real panel, and it would take the focus and the
new windows. It asks sway once and changes nothing on machines whose outputs
all have a mode, so on one screen it only costs that query. One command keeps
the order: separate `exec` lines start at the same time, so the bar could
place itself on the phantom output before it is gone. sway reads the `\` line
continuations as one line.

Some names start helpers that are not panels: `lite-widgets` starts the
widget process of each app with widgets on the desktop, and
`lite-files --share-daemon` keeps the Files share links reachable. The
share daemon quits at once when file sharing is off; when it is on it holds only
a small gate on the share port and starts Gokapi on the first request (see
[apps/files/README.md](../apps/files/README.md#share-links)). Without it, the
links answer only after Files has shared or listed links in the session.
When NVIDIA's own driver is loaded, `lite-session` and `lite-greeter` start sway
with `--unsupported-gpu`, without which it refuses to run on it.

`lite-settings --tailscale-daemon` keeps Lite's private Tailscale running
when the user started it in Settings > Network (it supervises a user-level
`tailscaled`, see [tailscale/README.md](../tailscale/README.md)); it quits at
once when the private Tailscale is off or the machine's own Tailscale is used.
`lite-polkit-agent` is the session's polkit agent: it asks the password
when an app needs administrator rights (lite-store installing apps, `pkexec`),
and otherwise only waits on the system bus. It is a small supervisor that runs
the agent as its child and starts it again when it crashes (2 s, doubling to
a minute; the delay resets after five minutes up), and ends with the session
(it watches the Wayland socket). The agent quits for good when another agent
(a desktop's own) serves the session; when polkit is missing or refuses the
registration it tries again later instead of quitting. On Alpine, polkit needs
elogind for it ([store.md](store.md#what-each-distribution-needs)).
`lite-notifications` is the notification daemon (banners, the bell's center,
do not disturb) and runs the periodic checks: Store updates and Contacts
birthdays ([notifications.md](notifications.md)).
`lite-lock --daemon` locks the session when nobody is there and before sleep and
turns the screens off ([lock.md](lock.md)). `lite-clipboard` remembers what is copied
([apps.md](apps.md#lite-clipboard)).
`lite-sync --daemon` keeps settings and themes the same on one's computers; it quits at
once while sync is off, as it is at first ([sync.md](sync.md)).
`lite-phone --daemon` keeps a paired phone and the computer together; it quits at once with
no phone paired, and is started only where it is installed ([phone.md](phone.md)).
`lite-keyboard --daemon` keeps the on-screen keyboard ready to open with a text
field; it quits at once when the keyboard is off in its settings, as it is by
default without a touch screen ([apps/keyboard](../apps/keyboard)).

The panels could also start on demand (the bar starts a panel that is not running
on the first click), at the cost of a slower first opening.

## Login screen

greetd runs `lite-greeter` as its greeter user (`greetd`; `_greetd` on Debian): a sway with
`/etc/greetd/sway-greeter.conf` that runs [`lite-login`](../apps/login) (package
`lite-login`). It looks like the lock screen, and adds the choice of user and
session, restart and shut down. greetd checks the password and starts the
session; then the greeter's sway exits and the session takes the same VT.

Where `lite-login` is missing or fails, gtkgreet is shown instead, when
installed (styled by `/etc/greetd/gtkgreet.css`; in English only).

lite-login shows the Lite wallpaper. To change gtkgreet's background, write a new PNG:

```sh
lite-background png /usr/local/share/lite/wallpaper.png 1024 600 1   # Dawn
```
