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
| Next alarm in the clock menu, dot on the clock (`clockMenu.js`, clock plugin) | missing | lite-clock publishes its next alarm (a file under `$XDG_RUNTIME_DIR/lite/` written when alarms change, or a `clock_next` MCP tool); the bar reads it on an inotify event | S |
| Weather chip and menu: now and five days, Open-Meteo (`weatherMenu.js`, `weatherShared.js`) | done | lite-bar starts the short-lived `lite-bar-weather` every 30 min while online; `~/.cache/lite/weather.json`; place from `weather.conf` or the time zone | |
| Weather place from GeoClue | missing | GeoClue over D-Bus where it runs; today the place is `~/.config/lite/weather.conf` or the time zone's city. A place field in Settings | S |
| Sound chip and menu: big percentage, slider, mute, outputs, inputs (`hudAudio.js`, `audioMenu.js`) | done | lite-sys `mixer`: a sound server through `pactl` when one runs, else ALSA's kernel controls (no libasound) | |
| Sound: test chime, per-app volumes | missing | a chime through lite-audio once it has a player; per-app volume only with a sound server (`pactl` sink-inputs) | S / M |
| Network chip and menu: Wi-Fi on/off, networks, password, saved networks, forget, wired (`hudNetwork.js`, `networkMenu.js`) | done | lite-sys `wifi`: NetworkManager, else iwd, else wpa_supplicant's control socket; chip from the kernel (rtnetlink, rfkill) | |
| Network: hidden network, enterprise (802.1X), VPN, hotspot | missing | NetworkManager and iwd take them over D-Bus; wpa_supplicant through `SET_NETWORK`. A form per kind | M |
| Bluetooth chip and menu: on/off, connected, paired, nearby, connect, forget (`hudBluetooth.js`, `bluetoothMenu.js`) | done | lite-sys `bt`: BlueZ over D-Bus, only when the kernel has an adapter | |
| Bluetooth: pairing PIN or passkey confirm, device battery | partial | an `org.bluez.Agent1` object (the D-Bus client already answers calls, as for iwd's agent); `Battery1` is read already | S |
| Battery chip and menu: charge, state, time left, brightness (`hudBattery.js`, `batteryMenu.js`) | done | lite-sys `power` and `lite_core::system::Backlight` | |
| Battery: power profiles, keyboard backlight | missing | power-profiles-daemon over D-Bus where it runs; `/sys/class/leds/*kbd_backlight*` through the helper | S |
| Power menu: restart, power off, suspend (`powerMenu.js`) | done | lite-power: logind, else `lite-powerctl` through doas | |
| Power menu: confirm step, hide what the machine cannot do | missing | logind's `CanPowerOff`/`CanSuspend`; a second click to confirm | S |
| Workspace bar: numbers, the active one marked, a click switches (`#workspace-bar`) | done | lite-bar, sway workspaces through IPC events | |
| Workspace bar: page arrows past `workspace_dots`, the app icon of a fullscreen workspace, the focused-window accent | missing | the arrows only matter past nine; app icons from the window tree's `app_id` | S |
| Focused window's name and menus, `menubar`, `single` and `off` (`hudWindowMenu.js`) | done | lite-bar `appmenu` (lite-ui `chrome`, `menu`) | |
| Plugin tray: pinned app icons in the bar (`hudPlugins.js`) | missing | the dock already holds pinned and running apps; a bar tray would reuse its model | M |
| Notifications chip and center (`notificationCenter.js`) | done | the bell in lite-bar, see [Notifications](#notifications) | |
| Clipboard chip and menu (`clipboardMenu.js`) | missing | see [Clipboard](#clipboard) | |
| Theme switch button (light/dark) | missing | flip the theme file lite-theme writes; every app already reloads on its inotify event | S |
| Bar position (top, bottom, left, right, split) and styles (`hudDock.js`, `barStyles.css`) | missing | layer-shell anchors; a vertical layout of the same chips | M |
| Bar autohide and intellihide, fullscreen bubble (`fullscreenBubble.js`) | missing | the dock's intellihide (window rects from sway) applied to the bar; a fullscreen window already covers it in sway | M |
| Hairline dividers between groups (`hudDivider.js`) | missing | a thin separator between the workspaces and the chips | S |
| Live updates of chips through the server stream (`hudStream.js`) | done | each chip has its own event source; see [performance.md](performance.md#top-bar-and-status-menus) | |
| Phone status bar and control center (`controlCenter.js`, `phoneShell.js`) | n/a | Lite targets laptops and netbooks; sway has no phone shell | |

## Workspaces and windows

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Workspaces 1 to 9, switch with keys (`Alt+1..9`) | done | `$mod+1..9` in `session/sway-config` | |
| Move a window to workspace 1 to 9 | done | `$mod+Shift+1..9` | |
| Previous and next with the wrap and new-workspace rule (`Alt+,`/`Alt+.`) | done | `lite-bar workspace prev/next` (`$mod+comma`/`$mod+period`) | |
| New workspace (`Alt+N`) | done | `lite-bar workspace new` (`$mod+n`): the lowest free number | |
| Remove workspace (`Alt+Shift+N`) | n/a | sway removes an empty workspace by itself when it loses the focus; one with windows would need them moved first (a command could move them to the previous one) | S |
| Workspace slide animation (`workspaceSlide.js`) | n/a | sway switches at once and has no hook to animate surfaces; a compositor feature | |
| Save and restore workspaces across sessions | missing | sway's `get_tree` at logout into a file; at login start the apps and `for_window` rules to place them | M |
| Tiling with gaps, floating, fullscreen | done | sway itself; Lite apps float at their own size | |
| Layout: windows or tiling (`settings.desktop.mode`) | done | Settings > Desktop, Super+T; lite-bar `tiling` | |
| Autotiler (Hyprland-style dwindle) | done | lite-bar `tiling`: splits the focused tile along its longer side, on sway's events | |
| Resize a window from its edges and corners | done | lite-ui `edges`, for every window | |
| Drag the gap between two tiles to resize them | partial | sway resizes tiles with Super and the right button; tiles have no border to pull | M |
| Gap setting | done | Settings > Desktop: `gaps inner` through lite-bar | |
| Border setting | missing | `default_border`, for other programs' windows | S |
| Cycle focus (`Alt+H`/`Alt+L`) | missing | `focus prev`/`focus next` bindings (sway 1.10 has them for siblings; across the workspace through a small IPC step) | S |
| Real fullscreen (`Alt+Enter`, the window button) | done | `$mod+f`; the window button in lite-ui's chrome | |
| Dedicated fullscreen workspace for an app | missing | move the window to a new workspace and fullscreen it; back on exit | M |
| Desktop right-click menu (`contextMenu.js`) | missing | lite-background's surface takes the click; a lite-ui menu with New workspace, Settings, Change wallpaper | S |
| Window context menu on the title bar | partial | the bar's window menu covers it; sway draws no title bars | |

## Overview and launcher

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Launcher: grid, search, open (`launcher.js`) | done | lite-launcher | |
| Launcher: settings search, files and app content search | missing | Settings exposes its pages as data; lite-files has a search MCP tool to ask | M |
| Launcher: running dot, focus the running app instead of a second copy | missing | the dock's sway window list, shared through lite-core | S |
| Launcher: badges and recent files | missing | from each app's state files | S |
| Window overview: every window of every workspace as cards (`overview.js`, `overviewGrid.js`) | missing | an overlay listing `get_tree` windows by workspace with app icon and title; a click runs `[con_id=N] focus`. Live thumbnails need screencopy per window (`ext-image-copy-capture`, sway 1.11), too heavy for the Atom: icon cards there | M (L with thumbnails) |

## Gestures

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Three-finger swipe left/right: next/previous workspace | done | `bindgesture swipe:3:left/right exec lite-bar workspace next/prev` | |
| Three-finger swipe down: launcher; up: overview, or pull an open overlay back | partial | down opens the launcher, up closes it; up opens nothing until the overview exists | S after the overview |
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
| Lock (`Super+L`) | missing | `bindsym $mod+l exec swaylock` (lite-power already runs swaylock); `$mod+l` is free in the config | S |
| Volume, brightness and mute keys | missing | `bindsym XF86AudioRaiseVolume exec lite-quick volume +5` and the like: a few commands on lite-quick using lite-sys (mixer, backlight), with `status` to the bar | S |
| On-screen display for those keys | missing | a small layer surface in lite-quick showing the big percentage for a second | M |
| Clipboard history (`Ctrl+Shift+V`) | missing | see [Clipboard](#clipboard) | |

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
| Lock screen (`lockScreen.js`) | partial | swaylock from lite-power; Lite's own look needs an `ext-session-lock-v1` client in lite-ui | L |
| Idle lock and screen off | missing | `swayidle` started by the session with the user's timeouts from Settings | S |
| Login screen and desktop picker (`sessionPicker.js`) | done | `session/greeter` (greetd), with the other desktops installed | |

## Clipboard

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Clipboard history and menu (`clipboard.js`, `clipboardMenu.js`) | missing | a `lite-clip` daemon through `wlr-data-control` (sway has it): keeps the last items, offers them back; a chip and a menu in lite-quick | M |

## Displays and input

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Interface scale (`display.js`) | missing | `output * scale` through `swaymsg`, saved in the user's sway include; lite-ui follows the output scale | M |
| Touchpad, mouse and keyboard settings | missing | `input type:touchpad` options and `xkb_layout` through `swaymsg`, saved the same way | M |
| Several monitors | n/a | the netbook has one screen; the bar and dock open on the first output | |
| Virtual keyboard (`keyboard.js`) | done: [lite-keyboard](../apps/keyboard) | Lite's own windows do not speak text-input-v3 yet: there it opens by hand, and neither corrects nor learns | S (text-input in the lite-ui runtime) |

## Look and desktop

| Feature (LiteAura) | Lite | How on sway | Size |
|---|---|---|---|
| Wallpaper presets and colors | done | lite-background | |
| Wallpaper image | missing | lite-background decoding a picture once into its buffer | S |
| Desktop widgets | done | lite-widgets ([widgets.md](widgets.md)) | |
| Theme editor | done | lite-theme | |
| Dock: pinned, running, AI button, intellihide | done | lite-dock | |
| Dock: context menu, badges, magnify | partial | right click pins and unpins; a menu with the window list, badges from apps' state, magnify as an animation of the icon size | S / M |
| Startup splash (`bootScreen.js`) | n/a | sway starts in well under a second on the netbook; nothing to cover | |
| Touch Bar (`touchbar*`) | n/a | MacBook hardware with its own driver; out of scope for sway on a netbook | |
| AI desktop snapshot (what is on screen for the assistant) | missing | `get_tree` plus each Lite app's state through its MCP server | S |
| Plugin store and plugin windows | n/a | Lite apps are packages ([packaging.md](packaging.md)) | |

## Recommended order

1. **Keys that cost nothing**: lock (`$mod+l`), volume and brightness keys
   through lite-quick, cycle focus. S each, used every day.
2. **Idle lock** with swayidle. S.
3. **Notifications**: done (lite-notifications); tones and calendar/clock
   reminders remain.
4. **Overview** from the window tree, then swipe up opens it. M.
5. **Clipboard history** (lite-clip). M.
6. **Power menu confirm** and the capability check; **next alarm** in the
   clock menu; **Bluetooth agent** for PIN pairing. S each.
7. **Display and input settings** (scale, touchpad, keyboard). M.
8. **Desktop right-click menu**, **wallpaper image**, **theme switch** in
   the bar. S each.
9. **Workspace save and restore**, **autotiler**. M each.
10. **Continuous gestures**, **pinch zoom**, **own lock screen**:
    L each, after measuring what they cost on the netbook.

## Done in this round

The top bar's status chips, the clock and weather menus, the workspace bar
and the discrete gestures; see [apps.md](apps.md#lite-bar),
[apps.md](apps.md#lite-quick), [session.md](session.md#gestures) and the
lite-sys crate ([sys/README.md](../sys/README.md)).
