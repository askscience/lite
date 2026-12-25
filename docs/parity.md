# Shell parity with LiteAura

LiteAura's shell is a web desktop: its own window manager, top bar, dock,
overview and gestures, drawn in a browser. Lite is the same desktop on sway,
built from small Rust programs drawn on the CPU. This page lists every part
of LiteAura's shell, where Lite stands on it, how Lite should do it on sway,
and in what order. It is the porting roadmap for the shell; apps (plugins)
have their own in [porting.md](porting.md).

Sources compared: LiteAura's `web/js/hud*.js`, `*Menu.js`, `*Shared.js`,
`controlCenter.js`, `notificationCenter*.js`, `gestures.js`,
`gestureTransition.js`, `overview*.js`, `launcher.js`, `desktop/*.js`,
`display.js`, `powerMenu.js`, `clipboard*.js`, `lockScreen.js` and
`docs/core/desktop.md`; Lite's `apps/{bar,quick,dock,launcher,power,widgets,background}`,
`core/`, `sys/` and `session/sway-config`.

**Status**: *done* (as LiteAura, or as close as sway allows), *partial*,
*missing*, *n/a* (not applicable on sway, with the reason).
**Size**: S (a day or less), M (a few days), L (a week or more).

Every new part follows the same rules as the rest of Lite: one process per
part, events instead of polling (sway IPC, D-Bus signals, netlink, inotify),
nothing built until it is shown, and a cost measured on the netbook
([netbook.md](netbook.md), [performance.md](performance.md)).

## Top bar

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Clock and date (`hudLeft.js`) | done | lite-bar, centered; repaints once a minute | |
| Clock menu: month grid, today, the day's events, Open Calendar (`clockMenu.js`) | done | lite-quick `calendar`; events from `lite-calendar --mcp` (`calendar_list`) on open and on a month change | |
| Next alarm in the clock menu (`clockMenu.js`, clock plugin) | done | lite-clock leaves it in a file, the menu reads it when it opens | |
| Weather chip and menu: now and five days, Open-Meteo (`weatherMenu.js`, `weatherShared.js`) | done | lite-bar starts the short-lived `lite-bar-weather` every 30 min while online; `~/.cache/lite/weather.json`; place from `weather.conf` or the time zone | |
| Weather place | done | Settings, Language and region: a city; empty, the time zone's. GeoClue: see [Not ported](#not-ported) | |
| Sound chip and menu: big percentage, slider, mute, outputs, inputs (`hudAudio.js`, `audioMenu.js`) | done | lite-sys `mixer`: a sound server through `pactl` when one runs, else ALSA's kernel controls (no libasound) | |
| Sound: a volume for each app | done | in the Sound menu, with a sound server (`pactl` sink-inputs); ALSA alone has no such thing | |
| Sound: test chime | missing | through lite-audio | S |
| Network chip and menu: Wi-Fi on/off, networks, password, saved networks, forget, wired (`hudNetwork.js`, `networkMenu.js`) | done | lite-sys `wifi`: NetworkManager, else iwd, else wpa_supplicant's control socket; chip from the kernel (rtnetlink, rfkill) | |
| Network: hidden network | done | the plus in the Network menu, with each of the three managers. LiteAura joins no enterprise networks and has no VPN or hotspot in its menu either | |
| Bluetooth chip and menu: on/off, connected, paired, nearby, connect, forget (`hudBluetooth.js`, `bluetoothMenu.js`) | done | lite-sys `bt`: BlueZ over D-Bus, only when the kernel has an adapter | |
| Bluetooth: pairing PIN or passkey confirm, device battery | done | an `org.bluez.Agent1` object while a device is paired | |
| Battery chip and menu: charge, state, time left, brightness (`hudBattery.js`, `batteryMenu.js`) | done | lite-sys `power` and `lite_core::system::Backlight` | |
| Battery: power profiles, keyboard backlight | done | power-profiles-daemon over D-Bus where it runs; `/sys/class/leds/*kbd_backlight*` | |
| Power menu: restart, power off, suspend (`powerMenu.js`) | done | lite-power: logind, else `lite-powerctl` through doas | |
| Power menu: confirm step, hide what the machine cannot do | done | the kernel's sleep states and logind's `Can…` | |
| Workspace bar: numbers, the active one marked, a click switches (`#workspace-bar`) | done | lite-bar, sway workspaces through IPC events | |
| Workspace bar: page arrows past `workspace_dots`, the app icon of a fullscreen workspace, the focused-window accent | missing | the arrows only matter past nine; app icons from the window tree's `app_id` | S |
| Focused window's name and menus, `menubar`, `single` and `off` (`hudWindowMenu.js`) | done | lite-bar `appmenu` (lite-ui `chrome`, `menu`) | |
| Plugin tray: pinned app icons in the bar (`hudPlugins.js`) | n/a | see [Not ported](#not-ported) | |
| Notifications chip and center (`notificationCenter.js`) | done | the bell in lite-bar, see [Notifications](#notifications) | |
| Clipboard menu (`clipboardMenu.js`) | done | a panel by key (Super+V), see [Clipboard](#clipboard) | |
| Theme switch (light/dark) | done | Settings, Appearance | |
| Bar position (top, bottom, left, right, split) and styles (`hudDock.js`, `barStyles.css`) | missing | layer-shell anchors; a vertical layout of the same chips | M |
| Bar autohide and intellihide, fullscreen bubble (`fullscreenBubble.js`) | missing | the dock's intellihide (window rects from sway) applied to the bar; over a full screen window the top edge already brings the bar (the window leaves full screen meanwhile) | M |
| Hairline dividers between groups (`hudDivider.js`) | missing | a thin separator between the workspaces and the chips | S |
| Live updates of chips through the server stream (`hudStream.js`) | done | each chip has its own event source; see [performance.md](performance.md#top-bar-and-status-menus-lite-bar-lite-quick) | |
| Phone status bar and control center (`controlCenter.js`, `phoneShell.js`) | n/a | Lite targets laptops and netbooks; sway has no phone shell | |

## Workspaces and windows

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Workspaces 1 to 9, switch with keys (`Alt+1..9`) | done | `$mod+1..9` in `session/sway-config` | |
| Move a window to workspace 1 to 9 | done | `$mod+Shift+1..9` | |
| Previous and next with the wrap and new-workspace rule (`Alt+,`/`Alt+.`) | done | `lite-bar workspace prev/next` (`$mod+comma`/`$mod+period`) | |
| New workspace (`Alt+N`) | done | `lite-bar workspace new` (`$mod+n`): the lowest free number | |
| Remove workspace (`Alt+Shift+N`) | done | `lite-bar workspace remove` (`$mod+Shift+n`): its windows go to the one before, else after | |
| Workspace slide animation (`workspaceSlide.js`) | n/a | sway switches at once and has no hook to animate surfaces; a compositor feature | |
| Save and restore workspaces across sessions | missing | sway's `get_tree` at logout into a file; at login start the apps and `for_window` rules to place them | M |
| Tiling with gaps, floating, fullscreen | done | sway itself; Lite apps float at their own size | |
| Layout: windows or tiling (`settings.desktop.mode`) | done | Settings > Desktop, Super+T; lite-bar `tiling` | |
| Autotiler (Hyprland-style dwindle) | done | lite-bar `tiling`: splits the focused tile along its longer side, on sway's events | |
| Resize a window from its edges and corners | done | lite-ui `edges`, for every window | |
| Drag the gap between two tiles to resize them | done | lite-bar `seams`; Super and the right button too | |
| Gap setting | done | Settings > Desktop: `gaps inner` through lite-bar | |
| Border setting | missing | `default_border`, for other programs' windows | S |
| Cycle focus (`Alt+H`/`Alt+L`) | done | Alt+Tab, Alt+Shift+Tab: `lite-overview next\|prev` | |
| Real fullscreen (`Alt+Enter`, the window button) | done | `$mod+f`; the window button in lite-ui's chrome | |
| Dedicated fullscreen workspace for an app | missing | move the window to a new workspace and fullscreen it; back on exit | M |
| Desktop right-click menu (`contextMenu.js`) | done | lite-background, the same entries: new and remove workspace, switch to workspace, layout (with the bar's tiling), edit widgets, and the way out of a fullscreen window on another screen | |
| Window context menu on the title bar | partial | the bar's window menu covers it; sway draws no title bars | |

## Overview and launcher

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Launcher: grid, search, open (`launcher.js`) | done | lite-launcher | |
| Launcher: settings and files in the search | done | `lite-settings index`, and the names in the home, read while the launcher is open | |
| Launcher: the contents of apps in the search | missing | each app's MCP search, or its store read directly | M |
| Launcher: running dot, focus the running app instead of a second copy | done | sway's window list when it opens; a middle click opens a copy | |
| Launcher: badges and recent files | missing | from each app's state files | S |
| Window overview: every window of every workspace as cards (`overview.js`, `overviewGrid.js`) | done | lite-overview: the real windows over the darkened wallpaper, flying to their places; the workspaces as small desktops. Drag to move, close, search | |

## Gestures

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Three-finger swipe left/right: next/previous workspace | done | `bindgesture swipe:3:left/right exec lite-bar workspace next/prev` | |
| Three-finger swipe down: launcher; up: overview, or pull an open overlay back | done | `lite-launcher up\|down` | |
| `Ctrl+Alt+arrows` mirror the swipes | done | bindings in `session/sway-config` | |
| Continuous gestures: the target follows the fingers, release past half or a flick commits (`gestureTransition.js`) | missing | sway's `bindgesture` fires once at the end. Following the fingers needs the gesture events themselves: either a client reading libinput through `zwp_pointer_gestures_v1` (only for the surface under the pointer, so only while an overlay is up) or a small daemon reading the touchpad with libinput as a member of the `input` group. The launcher and overview could then take a progress like LiteAura's `set…Progress(p)` | L |
| Pinch zoom in apps (photos, PDF) | missing | `zwp_pointer_gestures_v1` pinch events in lite-ui's runtime, given to the app as a zoom factor | M |
| Two-finger back/forward | missing | the same protocol, horizontal swipe with two fingers, as a key to the app | S after pinch |

Three-finger swipes need a touchpad that reports three fingers. Many netbook
touchpads (the Atom N2600's included, if it is a two-finger Synaptics pad)
report two only: there the keys are the way, and `libinput list-devices` tells.

## Keyboard shortcuts

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Workspaces, steps, new (see above) | done | `session/sway-config` | |
| Lock (`Super+L`) | done | lite-lock | |
| Volume, brightness, keyboard light and mute keys | done | `lite-quick volume up` and its like, also while locked | |
| On-screen display for those keys | done | lite-quick, a card that takes no clicks | |
| Clipboard history (`Ctrl+Shift+V`) | done | Super+V: Ctrl+Shift+V is paste in the terminal | |

## Notifications

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Notification banners | done | `lite-notifications` owns `org.freedesktop.Notifications` on the session bus; banners on a layer surface at the top right ([notifications.md](notifications.md)) | |
| Notification center: history, clear, open the app (`notificationCenter.js`) | done | lite-notifications keeps the history; the bar's bell opens its panel | |
| Do not disturb | done | the bell-off button in the center; banners suppressed (critical ones still show), history kept | |
| App push notifications and ring tones (`pluginNotify.js`, `notifySounds.js`) | partial | Store updates, Contacts birthdays and Mail send notifications; calendar and clock still show their own window; no tones yet (lite-audio) | M |

## Lock, idle and login

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Lock screen (`lockScreen.js`) | done | lite-lock through `ext-session-lock-v1` ([lock.md](lock.md)) | |
| Idle lock and screen off | done | `lite-lock --daemon` through `ext-idle-notify-v1`; Settings, Display | |
| Login screen and desktop picker (`sessionPicker.js`) | done | `session/greeter` (greetd), with the other desktops installed | |

## Clipboard

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Clipboard history and menu (`clipboard.js`, `clipboardMenu.js`) | done | lite-clipboard through `ext-data-control-v1` or wlroots' own ([apps.md](apps.md#lite-clipboard)) | |

## Displays and input

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Interface scale (`display.js`) | done | Settings, Display ([session.md](session.md)) | |
| Touchpad, mouse and keyboard settings | done | Settings, Mouse, touchpad, keyboard: speed, tapping, scrolling, two layouts, key repeat | |
| Several monitors | done | Settings, Display: arrangement, mode, scale, on and off; the lock screen and the wallpaper are on all of them | |
| Virtual keyboard (`keyboard.js`) | done: [lite-keyboard](../apps/keyboard) | Lite's own windows do not speak text-input-v3 yet: there it opens by hand, and neither corrects nor learns | S (text-input in the lite-ui runtime) |

## Look and desktop

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Wallpaper presets and colors | done | lite-background | |
| Wallpaper image | done | `lite-background picture FILE`; Settings, Appearance; the menus of the desktop, Files and Photos; animated GIF and WebP move | |
| Desktop widgets | done | lite-widgets ([widgets.md](widgets.md)) | |
| Theme editor | done | lite-theme | |
| Dock: pinned, running, the assistant, what plays, intellihide | done | lite-dock | |
| Dock: badges, magnify | missing | the context menu is done; badges from apps' state, magnify as an animation of the icon size | S / M |
| Startup splash (`bootScreen.js`) | n/a | sway starts in well under a second on the netbook; nothing to cover | |
| Touch Bar (`touchbar*`) | n/a | MacBook hardware with its own driver; out of scope for sway on a netbook | |
| AI desktop snapshot (what is on screen for the assistant) | missing | `get_tree` plus each Lite app's state through its MCP server | S |
| Plugin store and plugin windows | n/a | Lite apps are packages ([packaging.md](packaging.md)) | |

## Not ported

- **Plugin tray in the bar**: the dock already shows the pinned and the running apps,
  and the launcher all of them. A second row of icons would say the same twice.
- **GeoClue**: most of its installations have no location source any more (Mozilla
  closed the service it asked). The time zone gives the city without telling anybody
  where the machine is, and Settings takes another.
- **Workspace slide**: sway switches at once and has no way to move two workspaces
  together.
- **Phone shell, Touch Bar, startup splash, plugin windows**: other machines, or
  nothing to cover.

## What remains

1. **Launcher**: apps' contents in the search; badges and recent files.
2. **Workspace save and restore** across sessions.
3. **Continuous gestures** and **pinch zoom**: L, after measuring what they cost on
   the netbook. Text input (text-input-v3) in lite-ui, for the on-screen keyboard.
4. **Sound**: a test chime, notification tones.
5. **Dock**: badges, magnify. **AI desktop snapshot**.
6. The bar's own rows above (position, autohide, dividers, page arrows), tiling and
   gaps belong with the work on the menu bar and tiling.
