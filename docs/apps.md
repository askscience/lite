# The apps

Every app is a program that loads lite-ui from the shared library
([packaging.md](packaging.md#the-shared-library); except lite-browser, which links the
distribution's Qt WebEngine: [lite-browser](#lite-browser), and the two games, which
need the graphics card's drivers: [games.md](games.md)). It runs on its own, listens on
`$XDG_RUNTIME_DIR/lite/<name>.sock` and can be packaged on its own
([packaging.md](packaging.md)). The shell parts need a compositor with
wlr-layer-shell (sway, or another wlroots compositor); ordinary apps such as
lite-calculator only need xdg-shell.

Command-line commands of a running app are sent to it as messages and the command
exits at once.

The apps ported from LiteAura (calculator, clock, notes, tasks, monitor,
contacts, calendar, files, feeds, editor, mail, word, calc, impress) also run as MCP servers: `lite-<app> --mcp` serves the
app's tools to AI clients on stdin and stdout, opens no window and tells a
running window to `refresh` after a change. Their desktop entries say so with
`X-Lite-MCP=--mcp`. Tools per app: [mcp.md](mcp.md#per-app-tools). A panel that is not running starts in the asked state:
`lite-launcher open` with no launcher running starts one, already open.

## lite-background

The desktop background: one of three gradient presets (Night, Dawn, Forest), two
soft lights each, dithered against banding. It is painted once per preset and
output size, then only copied to the screen. Or a picture of the user's (Settings,
Appearance, Background): it is turned upright, made no larger than the largest screen
needs and kept as `~/.config/lite/wallpaper-<number>.png`, so the lock screen and the
glass show it too and the original may go. Every screen has it. "Set as background" is
also in the menus of Files and Photos. It also looks after
the screens that come and go ([session.md](session.md#screens)).

An animated GIF or WebP moves. Its first frame is on screen at once, as the still that
the lock screen, the glass and the thumbnails show; meanwhile the frames are decoded one
by one, scaled once and written as a *film* beside it (`wallpaper-<number>.film`), each
frame only what it changes, packed with LZ4. The desktop then plays the film on a
subsurface over the still: one picture in memory however long the GIF is, and the
compositor redraws only the areas that changed. The frames' own times, the number of
rounds, transparency and disposal are kept (a time of next to nothing is 100 ms, as in
browsers).

It moves only while somebody can see it. It rests when windows fill the screens (tiles, a
maximized or fullscreen one), when a screen is off or locked (the compositor asks for no
frames then) and after two minutes without input, and goes on from the same frame. sway does
not tell when a floating window is moved or resized, so with one on screen the windows are
looked at every two seconds, only while the film plays or such a window covers it.

The session has sway enlarge smoothly (`scale_filter linear` in
[the sway config](session.md#the-sway-config)): by itself it shows hard blocks where a film
smaller than the screen meets a whole scale.

| | Two cores or fewer | Others |
|---|---|---|
| Frames a second, at most | 10, else 5 | 30, else 20, else 12 |
| Size | the screen's, cut to its shape: showing it is a copy | its own, at most 1920 x 1200 pixels; the compositor scales it |
| Pixels changed in a second | 3.5 million | 72 million |
| File | 48 MB | 128 MB |
| Largest picture read | 3 million pixels | 9 million pixels |

What does not fit even at the lowest step stays a still. Settings, Appearance has a switch,
Animated, under the backgrounds of a picture that moves (`wallpaper_moves`).

A right click on the empty desktop opens LiteAura's menu: the way out of a fullscreen
window on another screen, a new workspace, remove this one, switch to another, the
layout (windows or tiling), the background (Settings opens on it), edit the widgets. A click elsewhere or Esc closes it.

```sh
lite-background [reload]                 # run, or tell the running one to reload
lite-background picture FILE             # a PNG, JPEG, WebP, GIF or BMP as the wallpaper
lite-background input                    # give sway the mouse, touchpad and keyboard settings
lite-background fix-outputs              # the screens as saved, at least one on; run once by the session
lite-background png FILE [W H [PRESET]]  # export preset 0, 1 or 2 as a PNG and exit
```

- Messages: `reload` (read the settings: the preset may have changed).
- Reads: `settings.conf` (`wallpaper`, `wallpaper_moves`), `input.conf`.
- The login screen uses a PNG export of the Night preset.

## lite-bar

The top bar, 30 px high, kept free of windows. Laid out as LiteAura's.

Over a full screen window, the pointer held at the top edge brings the bar: the
window leaves full screen and sits below it (a tile in its place, a floating
window fitted to the room under the bar), and takes the screen again half a
second after the pointer has left the bar and its menus. The program sees the
change: a video full screen inside another browser may not come back to it.

- Left: the launcher button, then the focused window's name and menus.
- Center: the date and time (repainted once a minute); a click opens the clock
  menu. The weather after it: icon and temperature, a click opens the forecast.
- Right: the workspaces as numbered pills (shown from two workspaces on; the
  focused one in the accent; a click switches), then the sound, network,
  Bluetooth and battery chips, the notifications bell (when lite-notifications
  is installed: a dot for unread ones, bell-off during Do not disturb; a click
  opens the center), the on-screen keyboard's button (when it is on in its
  settings; lit while it shows), a red dot while lite-capture records the
  screen (a pause sign while paused; a click stops and saves, a right click opens
  the controls), then the power
  button. A chip shows only what
  the machine has: no Bluetooth chip without an adapter, the battery chip as a
  brightness button on a desktop with a backlight, nothing without either.

The chips, the clock and the weather open their menus in lite-quick:
`lite-quick toggle <menu> <x> <w>`, with the button's place so the menu opens
under it. The launcher and power buttons send `toggle` to their apps. The
button of the open panel or menu stays lit.

The window's menus (LiteAura's `window_menu`, Settings > Appearance, Windows): in the menu
bar (the default), the focused window's icon and name, then a title
for each of its menus: File, Edit, View, Go, and an app's own. The name's menu
holds what belongs to the app (its settings) and to the window (full screen,
close). A press opens a menu and a press on its title closes it; with one open the
pointer over another title opens that one, Left and Right go from one to the next,
Up, Down, Enter and Esc work inside. Titles without room before the clock go into
a last More menu. `single` puts everything in the name's menu, `off` shows
nothing.

A Lite app sends its menus when its window takes the focus and again when they
change (`app-menu watch`, [messages.md](messages.md#window-menus)), and runs the
row chosen; what an app gives no place goes under Sections and Tools. Another
program's window (foot, a Flatpak app) has the name's menu alone, done through
sway. The name follows sway's `window` events on the connection the workspaces
already use; a menu is built when it opens, and the desktop files are read the
first time a name is needed.

The bar also runs the tiles of Settings > Appearance, Windows
([session.md](session.md#windows-and-tiling)): `lite-bar tiling on|off|toggle`.

Nothing polls. The network chip follows the kernel (an rtnetlink socket and
`/dev/rfkill`), the volume the mixer's events (ALSA's control device, or `pactl
subscribe` when a sound server runs), Bluetooth BlueZ's D-Bus signals (only when
the kernel has an adapter), the workspaces sway's `workspace` events. The minute
tick also reads the Wi-Fi signal and the battery (two small files). The weather
is fetched by a short-lived `lite-bar-weather` child when the cached
reading is 30 minutes old and a default route exists, and never while offline.

```sh
lite-bar [status|weather]
lite-bar workspace next|prev|new|remove   # one step through sway, the bar need not run
lite-bar tiling on|off|toggle
lite-bar-weather                   # one reading into ~/.cache/lite/weather.json
```

`workspace next` goes as LiteAura's: past the last workspace a new one when the
current holds windows (up to 9), else back to the first; `prev` from the first
goes to the last. `new` opens the lowest free number; `remove` moves the windows
to the workspace before (else after) and goes there. The touchpad gestures and
keys of `session/sway-config` run these ([session.md](session.md#gestures)).

- Messages: `opened <app>`, `closed <app>` (from the panels; lite-quick also
  sends `opened lite-quick:<menu>`), `status` (volume or network changed: read
  them again), `weather` (a menu found the reading old: fetch one now if online),
  `notifications <unread> <dnd>` (the bell's state, from lite-notifications),
  `capture recording|paused|off` (from lite-capture; read from its live file
  when the bar starts during a recording), `keyboard 0|1|off` (the keyboard's
  button, from lite-keyboard), `reload` (the settings changed), `app-menu ...`
  ([messages.md](messages.md#window-menus)).
- Opens: lite-launcher, lite-quick, lite-power. The chat is the dock's AI
  button and Super+C.
- Reads: `~/.config/lite/weather.conf`, `~/.cache/lite/weather.json`
  ([configuration.md](configuration.md)).

## lite-dock

One strip in the tone of the window in use, with bare icons. From the left: the
assistant's dots melting into the strip (when lite-chat is installed), the pinned
apps in the user's order, the running apps that are not pinned, and what plays. The
app in use shows its name in the accent, the other open ones have a dot; under the
pointer an icon grows and its name shows over the strip.

The tone is the one the window in use wears, asked from its app
([lite-ui.md](lite-ui.md#tone)); with a sober app, another program's window or no
window it is the theme's own.

| Input | Action |
|---|---|
| left click | open the app; if it runs, focus it; if focused, go to its next window |
| middle click | open a new window of the app |
| drag a pinned app | give it another place in the row (kept at the release) |
| right click | the app's menu (LiteAura's tray menu): a picture of its window with a close button (only its name when it is not open), Open (New window when it runs), Keep in the dock (checked when pinned), then Full screen (Exit full screen) and Close window for its focused window, Close all windows when it has several |

### The assistant's dots

A field of dots with a wave through it (lite-ui `assistant`,
[lite-ui.md](lite-ui.md#assistant)), without a text or a button. The gestures follow
LiteAura (primary button only):

| Input | Action |
|---|---|
| tap (fires 500 ms after the release, when no second tap comes) | open the chat; a chat closed during an answer shows again; listening stops first |
| double tap | listening: cancel; during an answer: stop it, then listen; else listen once |
| long press (400 ms) | start listening (for the wake word when it is on); the release keeps listening |
| right click | the menu: the assistant's name, New chat, History, Type a message, Thinking (checked; faint when the service has none), Close chat (only while open), Voice (Listen now, Stop listening, Wake word), Settings |

What it shows, from lite-chat's `ai ...` messages:

| State | Look |
|---|---|
| idle | a calm wave, 10 steps a second (6 on a machine with two cores or fewer) |
| under the pointer, or the assistant waits for an answer (`ai asks 1`) | a livelier wave |
| listening, conversation, processing, speaking | the full wave |
| disabled, warming | faint dots that do not move |
| error | the danger color for two seconds, then idle |

The wave stands still while the dock is hidden, the screen is off, a window is full
screen or motion is reduced. In plain greys (`style.content_color` `grey`) it stands still
at rest too, and moves under the pointer and while the assistant is busy. Listening and speaking are lite-chat's, through the voice
daemon ([lite-voice](#lite-voice)); without it a listen request opens the chat, says
voice is unavailable, and the dots turn red for two seconds.

### What plays

Lite Music, Lite Videos, or another player on the session bus (MPRIS): the title and the
artist, and the cover melting into the strip with a round pause button on it, as large as
an icon. A click beside the button opens Lite
Music when it is the one that plays. Nothing plays: nothing is there. The dock reads
covers from files only; of a cover from the network it shows the copy Lite Music keeps.

### Room

The strip is as wide as what is on it. On a screen up to 1240 px, and while the chat is
open, the music has no title; up to 1100 px the icons are closer; when it still does not
fit, the dots' end gets shorter, then the whole strip smaller. The three sizes in
Settings are the same strip smaller and larger.

In plain greys the strip is one opaque grey with a small shadow, the dots' end is a little
shorter and does not fade out, and the cover is a small square instead of melting in.

With intellihide on, the dock slides away 0.7 s after a window starts to cover it,
and comes back when the pointer touches the bottom edge. It slides by its layer
margin, so sway moves the picture and nothing is repainted. Hidden, it is a
transparent strip along the bottom edge that catches the pointer.
With a full screen window on show the dock waits in the same way on the overlay
layer, so that it comes over the window.

- Messages: `reload` (settings or installed apps changed); `ai ...` from
  lite-chat, `player ...` from Music's player, `tone is ...` from the window in use
  ([messages.md](messages.md)). Sends `ai sync` to lite-chat at start and
  the gestures' commands (`show`, `new`, `listen single`, ...).
- Reads: `settings.conf` (`dock`, `intellihide`, `dock_size`, `pinned`), desktop
  entries, sway's window list and events.
- Writes: `settings.conf` (pins), then sends `reload` to the others.

## lite-launcher

The whole screen under the bar, in the tone of the window in use going over to the
page: the search in large words, the running apps, then all the others (from desktop
entries, Flatpak exports included) with their icons in the person's icon set. A dot marks
the ones that are running. Eight apps a line, smaller on a low screen (1024x600 shows
them all), four on a narrow one.

| Input | Action |
|---|---|
| typing | filters by name and chooses the first; under the apps, the settings and the files and folders of the home whose name matches, in two columns |
| arrows | move the choice, from the apps to what is under them too |
| Enter, click, the round button | opens what is chosen, or goes to its window when it is running |
| Shift+Enter, middle click | opens another copy |
| wheel | scrolls, when not all of it fits |
| Esc, click outside | closes |
| right click on an app | pin to the dock or unpin |

```sh
lite-launcher [open|close|toggle]
lite-launcher up|down      # the three-finger swipes (up: the overview; each closes the other)
```

Settings come from `lite-settings index`; a file opens with the app of its type, a
folder in Files. The names are read when the first letter is typed, hidden and build
folders left out, for six seconds or 60 000 names at most; nothing is written, and
closing the launcher frees them.

Super+D runs `lite-launcher toggle`; a tap of Super does the same through lite-bar
([session.md](session.md#the-super-key)).

## lite-overview

The windows of the workspace, as large as they all fit, over your own background; the
workspaces are a row of small desktops under them, with a place for a new one at the
end. Super+Tab, Ctrl+Alt+Up or three fingers up open it; each screen shows its own.

- A click goes to a window or a workspace. A drag moves a window onto another
  workspace, between two, or onto the plus: a new one. The cross, a middle click or
  Delete close a window. Typing searches titles and apps on every workspace.
- The wheel, a swipe, Page Up and Page Down, Ctrl+Left and Ctrl+Right change the
  workspace; the arrows and Tab choose a window (past the last one the next workspace
  comes), Enter goes to it, Ctrl+1 to Ctrl+9 send it there, Esc closes.
- **Movement:** every window flies from its place on the desktop to its place in the
  overview and back, and any motion turns around halfway. The compositor moves the
  pictures (`lite_ui::sprites`); the app paints nothing meanwhile. Without a GPU, on
  the lowest machine class (lite-hw) or after three flights in a row slower than 45 ms
  a frame it only fades in; after two fades slower than 33 ms a frame it is there at
  once. Every twentieth opening tries again. The
  theme's animation speed is honoured (0: no motion).
- **Background:** the wallpaper (the still of a moving one), darkened in every theme, a
  dark one less. Blurred only where the compositor blurs too (SwayFX, with the theme's
  blur on), sharp everywhere else. Made once and kept in
  `~/.cache/lite/overview`; a wallpaper seen for the first time comes in under the
  windows as soon as it is ready.
- **Pictures:** each window's own, also a covered one and one on another workspace, and
  new ones while it changes, at most 30 a second and fewer when they are expensive: with
  `ext-image-copy-capture-v1`, which sway has from 1.12 and lite-swayfx through a patch
  ([packaging.md](packaging.md#swayfx)). Elsewhere the screen is copied as the overview
  opens, which gives the windows that are whole on it; the others keep the last picture
  of when they were (at most 24 MB, 6 MB on the lowest class) or show a card in the
  app's color. A copy slower than 120 ms is the last one. Pictures are only in memory,
  and none is taken while the session is locked.
- Alt+Tab and Alt+Shift+Tab (`lite-overview next|prev`) go to the next window of the
  workspace at once, without the panel.
- Not started with the session; the first use starts it. Closed it does nothing and
  keeps no pictures, but for the two cases above: without single window capture it
  follows sway's events, and without flights the last pictures show at the next opening.
- For tests: `LITE_OVERVIEW=fly|plain` sets the way it moves,
  `LITE_OVERVIEW_NO_CAPTURE=1` leaves the capture of single windows out, and
  `LITE_UI_TRACE_INPUT=1` prints how long openings, paints and frames take.

```sh
lite-overview [open|close|toggle|down|next|prev]
```

## lite-clipboard

The clipboard's history (Super+V): text, files and pictures, the newest first. Type to
search, click or Enter to copy again; a pin keeps an item, the cross removes it, the
bin removes all that is not pinned, the switch stops it and empties it.

- In memory only, unless Settings (Appearance, Clipboard history) says to keep it after
  logging out: then in `~/.local/state/lite/clipboard`, a file per item, mode 0600,
  not encrypted. Turning that off, or the history off, deletes the files.
- 16 MB in all by default (4, 16, 64) and 200 items. A copy larger than the limit is
  not kept; reading stops at the limit.
- What a password manager marks (`x-kde-passwordManagerHint` and its like) is not
  read at all. The process cannot be traced or dumped.
- When the program that copied ends, the copy is offered on, with its other forms
  (HTML, file lists), so it can still be pasted.

- `subscribe <app>` on its socket: the app is told each text as it is copied (`copied
  <text>`, 8000 bytes at most, also while the history is off), and `take <text>` puts a
  text on the clipboard. lite-phone uses both for a phone that shares its clipboard.

```sh
lite-clipboard [open|close|toggle|clear]
```

## lite-quick

The top bar's menus, as LiteAura's (`clockMenu.js`, `weatherMenu.js`,
`networkMenu.js`, `bluetoothMenu.js`, `audioMenu.js`, `batteryMenu.js`). One
process hosts them and shows one at a time, under the bar button that asked; a
click outside or Esc closes it. Each is a list of lite-ui's `hudmenu` parts (a large
figure with a line under it and a switch or round buttons beside it, small headings,
sliders, rows, the chosen one filled), so they look alike, and only the parts that
changed are painted again. They stand in the tone of the window in use; where the
blur is in use (`style.blur`) they are glass and what is behind them shows through.

- **calendar**: the time now with its seconds, the day and the zone, the month with today
  filled and a dot on days with events, the chosen day's events in their calendars'
  colors and Open Calendar. Events come from lite-calendar's own store through `lite-calendar
  --mcp` (`calendar_list` for the month), asked on a thread when the menu opens
  or the month changes. Page Up and Page Down change the month. Without
  lite-calendar the menu says so. The next alarm stands under the time: lite-clock
  leaves it in `~/.local/share/lite/clock/next-alarm`.
- **weather**: the temperature, the conditions and what it feels like, the next six
  hours and four days, from the cache the bar writes. Opened with an old reading, or by
  its round button, it asks the bar for a new one.
- **network**: the network in use and its signal with the Wi-Fi switch, the networks
  around (the one in use with its security, band and address) with a password dialog for a secured one,
  the saved networks with Forget, and a wired line. The plus joins a network that
  hides its name. Works with NetworkManager,
  iwd or wpa_supplicant, found at run time.
- **bluetooth**: the device in use and its battery with the switch, the devices the
  machine knows and the nearby ones (a scan of 12 s), connect, disconnect, forget with a confirmation. A device being paired may
  ask to compare a number, to type one on it, or for its PIN. BlueZ over D-Bus.
- **sound**: the output volume as a big percentage, the output, input and apps'
  sliders with their mute buttons, and the devices. A sound server through `pactl`
  when one runs, else ALSA's mixer through the kernel's control device; with
  ALSA, choosing a device writes `~/.config/lite/audio.conf`, which lite-audio
  reads.
- **battery**: the charge, its state and time left, the brightness of the screen and
  of the keyboard's light, and the power mode where power-profiles-daemon runs (the
  brightness alone without a battery).

The keyboard's sound and light keys run it too, also while the screen is locked, and it
shows the new value for a moment in a card that takes no clicks:

```sh
lite-quick volume up|down|mute
lite-quick mic mute
lite-quick brightness up|down
lite-quick keyboard up|down      # the keyboard's light
```

```sh
lite-quick [open|close|toggle] [calendar|weather|network|bluetooth|sound|battery] [x w [app]]
lite-quick refresh <menu>     # a worker thread finished: repaint that menu
```

A bare `open` or `toggle` opens the sound menu. Each menu reads its state when
it opens and watches it only while open (the mixer's events, NetworkManager's
or BlueZ's signals); scans, connections and the calendar run on threads that
wake the host with `refresh <menu>`. Radios are switched through
`/dev/rfkill`, else `lite-powerctl rfkill` through doas or sudo.

- Messages: `open`, `close`, `toggle` with a menu and the button's place,
  `refresh <menu>`.
- Sends: `opened lite-quick:<menu>` to lite-bar, `weather` to lite-bar,
  `status` to lite-bar after a volume change.
- Needs: for brightness, the udev rule of lite-session; for the calendar,
  lite-calendar.

## lite-power

The power menu under the power button, in the look of the app menus of the bar: Lock,
Suspend, Log out, Restart, Shut down.

- Restart and Shut down ask first. What the machine cannot do (sleep in a virtual
  machine) is not listed: the kernel's `/sys/power/state` and logind tell.
- Up, Down and Enter work too.
- Lock runs lite-lock ([lock.md](lock.md)), swaylock where it is missing or fails.
- Suspend locks first, unless Settings (Devices, Lock screen) says not to.
- Log out ends sway (`swaymsg exit`), so the login screen comes back.
- Restart, Shut down and Suspend run `systemctl` where systemd runs; elsewhere
  `doas -n <prefix>/sbin/lite-powerctl` (else `sudo -n`): the doas rule of
  lite-session allows exactly that script without a password.

```sh
lite-power [open|close|toggle]
```

## lite-settings

Settings is an ordinary window (`app_id` `lite-settings`, the window menu) with a strip of
six pages in its top and the search beside it. It opens on the Overview: the computer's
name (the one of Sync, else the host's) over the wallpaper, and a tile each for network,
sound, screen, theme, assistant, updates and sync, with the switches one reaches for.
Every other page has its title, a chip for each of its parts and their cards, in two
columns from 700 px of room and in one below. The color is the wallpaper's.
Closing the window keeps the process, so the next open is instant; the session
starts it with no window.

| Page | Categories |
|---|---|
| Overview | what is on now, and the way to the rest |
| Appearance | Appearance, Desktop |
| Devices | Display, Sound, Mouse & touchpad, Keyboard |
| Network | Network, Sync |
| Assistant | Assistant, Voice, Tools |
| System | Updates, Language, Default apps, About |

A category is the word of `lite-settings open` and of the search:

| Category | What it holds |
|---|---|
| Appearance | Color from the content (grey, soft, full), animations, blur (where the graphics card does it, or off; always on is in the theme editor); Text size (80% to 160%, every app at once); Theme & colours (theme, theme editor, icon set, accent-tinted icons); window opacity; Background (Add photo, the picture kept from before, Night, Dawn, Forest; Animated for one that moves) |
| Desktop | Layout (windows or tiling), Gap, Window menu (menu bar, one item, off), Dock (show it, intellihide, icon size), Apps in the dock (click to pin or unpin), Clipboard history (on, kept after logging out, size), Widgets (arrange, add: they open lite-widgets) |
| Mouse & touchpad | Of the devices there are: the touchpad's and the mouse's speed, scroll direction, tapping, typing guard, left hand |
| Keyboard | The physical keyboard's layout, a second one, repeat delay and rate |
| Display | Screen brightness (the backlight); for each screen its scale with the room it leaves, resolution, refresh rate, on or off, and a map to drag them into place when there are several ([session.md](session.md#screens)); Lock screen (when to lock, screens off, lock before sleep, music and notifications on it) |
| Sound | Volume, mute and where the sound goes (lite-sys mixer); Sound devices opens the quick menu's sound page |
| Network | Wi-Fi and Bluetooth (their switches; the rows open the quick menu's pages), Remote: Tailscale and its public URL (below) |
| Sync | Settings, themes, AI services and the browser the same on one's computers ([sync.md](sync.md)): the switch, this computer's name, the computers, the servers and adding one, the recovery code, what to sync, handing over sign-ins, how they find each other, what other computers replaced |
| Assistant | AI providers and models ([ai.md](ai.md)), and a row to Voice |
| Voice | Lite's speech engines ([voice.md](voice.md#settings)) |
| Language | The interface language: Automatic (the system's) or one of the 26; the place of the weather |
| Default apps | Which program opens each kind of file and link ([default-apps.md](default-apps.md)) |
| Updates | Check for updates, open the Store (lite-store) |
| About | Hardware class (lite-hw tier), processor, memory, graphics; system, kernel, compositor, version |

- **Rows.** Every setting is a row of a card: title, an optional description under it,
  the control on the right (under the text when there is no room for it). A slider lies
  under its name, as wide as the card. The rows and cards are `lite_ui::layout`.
- **Search.** The field in the top (Ctrl+F, or just type) shows its results in the
  place of the page; it matches
  every word of the query against category names and every setting's title,
  accents and case folded. A result opens its category, scrolls the setting
  into view and highlights it for a moment.
- **Compact.** Up to 640 px the strip shows its icons, the cards are in one column and the
  search is a button.
- **Off the window's thread.** Networks, sound devices, the hardware's names and the small
  wallpapers are read by a thread, when the page that shows them opens; nothing is asked
  again while the window rests.
- **Quick menu.** Networks, Bluetooth devices and the sound's inputs are chosen in the quick
  menu (lite-quick), not in a second copy.
- **Language.** The choice is written to `~/.config/lite/language` (absent =
  Automatic); every app reads it at start (`LITE_LANG` still wins).

Every change is saved at once (`settings.conf`, the user theme, `ai.json`,
`voice.json`) and announced with `reload` to the dock, the background and the
settings itself.

```sh
lite-settings [open|close|toggle] [CATEGORY]          # appearance, desktop, display, sound, network,
                                                     # sync, assistant, voice, input, keyboard,
                                                     # language, apps, updates, about
lite-settings tailscale [PORT[:HTTPS_PORT][/PATH]]   # the Tailscale page
lite-settings --tailscale-daemon                     # the private Tailscale's supervisor
lite-settings assistant                              # the Assistant page
lite-settings music                                  # who writes AI songs, on the Assistant page
lite-settings voice                                  # the Voice page
lite-settings tools                                  # the assistant's tools (MCP servers)
lite-settings background                             # Appearance, at the background
lite-settings index                                  # the settings by name, for the launcher's search
lite-settings --ollama-daemon                        # the supervisor of the Ollama Lite downloaded
lite-settings --models-daemon                        # downloads of YuE2 and Qwen3-TTS, while there are any
lite-settings debug cat|search|click|scroll|type|key ...   # drives the window in screenshot tests
```

### Tailscale

The page is LiteAura's Settings > Remote > Public URL, drawn natively on the
shared `tsassist` crate (through [lite-tailscale](../tailscale/README.md)). It
works the same on every distribution: no package manager, no init system.

- **Which Tailscale.** The machine's own when its daemon runs (system mode);
  otherwise a private copy for this user: the official static tarball (pinned
  version and SHA-256) in `~/.local/share/lite/tailscale`, run as
  `tailscaled --tun=userspace-networking` with no root.
- **Steps**, one card each with its actions: Tailscale (Install, a progress
  bar while it downloads), Service (private copy: Start, Stop, Use this
  machine's Tailscale), Permission (system mode, when this user is not its
  operator: Allow through pkexec, doas or sudo, Copy command, Use a private copy
  instead), Account (Sign in or Connect, Cancel, Rename, Disconnect, Sign out;
  on the machine's Tailscale the last two ask first). The sign-in link and the
  tailnet admin's approval link show as a QR code with Open link (in the default browser; the
  panel closes to make room for the browser) and Copy link.
- **Funnel.** With an app's port (`lite-settings tailscale 4242:8443`, or
  `lite_tailscale::open_settings`) the page has the Public URL switch for it,
  then the `https://…ts.net` URL with its QR code and Copy URL. Without one it
  lists what the node publishes.
- **The private daemon** is supervised by `lite-settings --tailscale-daemon`,
  a separate small process: started by Start and by the session while the user
  wants it, ended by Stop. Closing or restarting Settings leaves it running.
- **Cost.** The page asks for the status only while it is on screen (every
  second while something moves, every three seconds otherwise), on a worker
  thread made the first time the page opens. Nothing runs while it is closed.

## lite-theme

The theme editor (see [theming.md](theming.md)). A panel:

- **Themes:** every theme with a small preview of the desktop drawn in its
  colors; a click applies it as it is (your changes are dropped). Themes you saved
  show a delete button on hover. The field at the bottom saves the current look,
  your changes included, as a new theme.
- **One page per section of keys**, in the order the apps register them: Colors,
  Style, Controls, Chat, Icons, Glass, Bar, Dock, Panels, Windows, Lock screen,
  Widget. Each key is a
  row: a color has a swatch and its value as written (`@accent/22%`), a number a
  slider, a switch a switch. A changed key shows its value in full color and a
  reset button; the header counts the changes and has a button to reset them all.
- **Color editor** (click a color row): a saturation and brightness square, hue
  and opacity bars, a field that takes any value a theme file takes
  (`#6fa8ff`, `#00000059`, `@danger/40%`, checked as you type) and the palette
  colors, to make the key follow one of them.

Every change is written to `~/.config/lite/theme.json` at most about ten times a
second while dragging, and every Lite app follows it at once.

```sh
lite-theme [open|close|toggle]
```

## lite-chat

The AI assistant: a chat with any OpenAI-compatible service that acts through
every Lite app's MCP tools. It is a rounded card like the panels, docked on the
left edge (a layer surface that keeps its width free of windows) or detached as
a window with the list of chats beside the open one; dragging its top moves it. How a turn works
(tools, approvals, thinking, the context window) is in [chat.md](chat.md).

- Answers stream in and show as Markdown (pulldown-cmark): headings, bold, italic,
  strikethrough, inline code, code blocks, quotes, lists, task lists, tables (as
  cards when the panel is too narrow), links, footnotes.
- LaTeX math (`$…$`, `$$…$$`, `\(…\)`, `\[…\]`, `\begin{aligned}` and the
  like) shows as Unicode text in DejaVu Sans, without a TeX engine: `\frac{a}{b}`
  as a/b, `x^{2}` as x², `\approx` as ≈, Greek letters, roots, arrows. Display
  math gets its own centered lines, with fractions stacked over a rule and the
  limits of ∑, ∏ and lim above and below; a row too wide for the panel breaks
  between its pieces. Dollars follow pandoc's rules, so "5$ e 10$" stays text; code
  is left alone; a span still being written shows raw until it closes.
- Opening takes the keyboard: the docked panel holds it (exclusive) until sway
  reports a click on a window, a new window or another workspace, then lets it
  go; a click on the panel takes it back, and closing gives it back at once.
  `show` on an open chat gives it the keyboard again (the detached window is
  focused through sway).
- While it works, a spinner and a status line say what it does (Thinking,
  Writing with the size so far, the app it uses); the model's reasoning goes into
  a Thinking fold; what the apps do is one slim line that opens to the steps, and
  what was made or changed a row that opens its app ([chat.md](chat.md)).
- Approval, question, plan and choice cards wait for an answer; typing while it
  works steers the next step. Stop (the Send button turns into it, or Escape)
  keeps what was written, marked Stopped.
- The top is the one of every app ([lite-ui.md](lite-ui.md#the-look-of-an-app)):
  thinking on or off, More (keep at the side, delete), settings and New chat; at
  the side Close and the button that takes it out into a window stand at its left,
  history beside the rest. The top bar's menu has New chat, History, Thinking and
  Settings.
- The chats, by day, with a search over their titles, last words and apps: beside
  the open chat in a window, over it at the side and in narrow windows. A click
  opens one; while the assistant works, the other one is only read, and Continue
  goes on with it. The bin on a row deletes it after a confirmation.
- The box one writes in grows to six lines; Enter sends, Shift+Enter starts a new
  line, Ctrl+V pastes, Ctrl+N starts a new chat, Ctrl+F searches the chats, Page
  Up and Down scroll. The plus attaches files: they show over the box as
  pictures or cards, each with a button that takes it away, and in the chat
  over the message's bubble; a click opens one. The model reads their paths, and
  a model that sees pictures gets them too ([chat.md](chat.md#attached-files)).
  The model's name opens the service's model list,
  and a gauge comes up when the model's context window fills.
- A right click copies a message; the copy button copies an answer.
- The settings button opens Settings › Assistant, where the service, model,
  name and thinking level are chosen for the chat and the rest of Lite
  ([ai.md](ai.md)). Only without lite-settings does the chat ask for the base
  URL, the API key (stored with mode 0600, left empty to keep the saved one),
  the model and the assistant's name itself.

```sh
lite-chat [toggle|show|hide]     # open and close mean show and hide
lite-chat ask <text>             # open the panel and send <text>
lite-chat new                    # also: history, stop, think on|off, listen single, ...
```

It keeps the assistant's dots in lite-dock up to date: panel open or not, working, a card waiting while closed, thinking on, off or unsupported, the
assistant's name ([messages.md](messages.md)). Voice goes through lite-voice:
`listen` asks the daemon to listen once (the dots show the full wave), the words heard are the question, and the answer is read aloud
after a spoken question (or always, or never: Settings › Voice). Without
lite-voice installed `listen` says voice is unavailable; `wake-word` is
ignored for now ([voice.md](voice.md#the-chat-and-the-dock)).

Requests go through `curl`, so the binary has no TLS stack. The API key is passed
in a private header file, never on a command line. Files: see
[configuration.md](configuration.md) and [chat.md](chat.md#files).

## lite-clock

Alarms, timers, stopwatch and world clock, ported from LiteAura's Clock plugin.
What rings shows at the top of every tab with Snooze and Stop; closing the window
keeps the process while something is left to ring. It has a desktop widget,
Alarms & timers. Keys, files and MCP tools: [apps/clock](../apps/clock).

```sh
lite-clock [show [alarms|timers|stopwatch|world]]
lite-clock background    # no window, only to ring
lite-clock --mcp         # clock_alarm, clock_timer, clock_world, clock_time_in
```

## lite-calculator

A basic and scientific calculator, ported from LiteAura's Calculator plugin
([porting.md](porting.md)): the same evaluator (`lite-calculator-core`), keys and
translations.

- The display shows the expression over the result; while typing, the result line
  previews the answer, muted. Errors are said in the interface language.
- `f(x)` shows the scientific keys, DEG/RAD switches the angle unit; both are
  remembered.
- The history button shows past calculations over the keypad, or beside it in a
  window at least 560 px wide; a click on one reuses its result.
- Keyboard: digits and operators type, Enter or `=` evaluates, Backspace deletes
  (a function name as a whole), Delete or Esc clears.

```sh
lite-calculator           # the window
lite-calculator --mcp     # the MCP server: calculator_eval, calculator_history, calculator_clear_history
```

- Messages: `refresh` (the history changed: read it again).

Files: `~/.local/share/lite/calculator/history.json` (the last 200 calculations,
with their UTC time) and `settings.json`.

## lite-files

The file browser, ported from LiteAura's Files plugin
([apps/files/README.md](../apps/files/README.md)): the same core
(`lite-files-core`: listing, search, Recent, Trash, archives, drives,
bookmarks), gallery and translations.

- Places sidebar with the disk's free space (or a rail of icons), crumbs, grid and
  list, type filter, search, sorting; selection by click, Ctrl, Shift and rubber band;
  context menu; copy, cut and paste, rename, new folder, Trash, compress and
  extract, properties, quick look; drag onto a folder or a place to move.
- Files open in the app their type belongs to ([default-apps.md](default-apps.md)),
  else in the preview. "Always open with" in the context menu chooses it.
- The preview (Space over the window, or at the side from the More menu) plays
  videos and sounds and shows pictures, PDF pages, text and code, Markdown,
  DOCX and ODT, archives, folders and fonts.
- Thumbnails are made in a worker thread for the items on screen only and kept
  in `~/.cache/lite/thumbnails`.
- At 640 px and under the places and the folder are a pane stack.
- Share links (context menu, Share link…; More, Shared links; More, File
  sharing) served by a Gokapi server Lite downloads, checks and runs as a
  separate program, made public through Tailscale Funnel or the user's own
  URL. The share daemon keeps them reachable with the window closed and
  starts Gokapi only when a link is opened.

```sh
lite-files [PATH]         # the window (a running one shows PATH)
lite-files --widgets      # the Recent widget
lite-files --mcp          # the MCP server: file_list, file_read, file_write, file_move, ...
lite-files --share-daemon # the share links' gate and Gokapi (the session starts it)
```

- Messages: `open <path>`, `look <path>` (with the quick look), `refresh`.

Files: `~/.local/share/lite/files/settings.json` and `files.db` (pinned
folders, share links), `~/.local/share/lite/gokapi/` (Gokapi and its data),
`~/.Trash`, `~/.cache/lite/thumbnails`.

## lite-feeds

The news and podcast reader, ported from LiteAura's Feeds plugin
([apps/feeds/README.md](../apps/feeds/README.md)): the same core
(`lite-feeds-core`: RSS, Atom and JSON parsing, feed discovery, conditional
fetches, full-text extraction, OPML, the SQLite store) and translations.

- Three pages: For you (what is not read, or the newest when all is), Sources
  (a column with views, folders and feeds and their unread counts, and the
  articles of the chosen one; at 640 px and under the column is a page before
  them) and Saved. The first article stands in the head with its picture, the
  others are rows; an article opens as a page of its own.
- The article is drawn with `lite_ui::richtext`: headings, lists,
  quotes, code, links, pictures decoded in a worker and cached on disk.
- Add a feed by address or site, feed settings, folders, mark read and starred,
  search, OPML import and export with the file chooser. In Sources, folders and
  feeds also sit behind the topics button; the ones the user pins stay in a line.
- Feeds refresh on worker threads on their schedule (ETag and Last-Modified);
  nothing else runs while idle. Audio episodes play in Music's player
  (`lite-music --player`), videos in the system's player.

```sh
lite-feeds                # the window
lite-feeds open ID        # with an article open
lite-feeds --widgets      # the Headlines widget
lite-feeds --mcp          # the MCP server: feeds_items, feeds_read, feeds_subscribe, ...
```

- Messages: `show`, `open <id>`, `refresh`, `download <id>`, `pins`, `debug …`
  (tests).

Files: `~/.local/share/lite/feeds/feeds.db` and `settings.json`,
`~/.cache/lite/feeds/images`, `~/Podcasts`, `~/.config/lite/pins/`.

## lite-mail

The mail client, ported from LiteAura's Mail plugin
([apps/mail/README.md](../apps/mail/README.md)): the same core
(`lite-mail-core`: IMAP and SMTP, the incremental sync, the SQLite cache with
full-text search, compose, drafts, attachments, encrypted passwords) and
translations.

- Folders, message list (threads, unread and starred filters, search), reader;
  at 700 px and under the three are a pane stack.
- HTML mail as its sender laid it out (litehtml, a small HTML and CSS engine
  with no scripts, in a confined process of its own), mail that is only words
  in Lite's own type; remote pictures blocked until the user allows them for
  the message or the sender.
- Compose, reply, reply all, forward, drafts, attachments through the file
  chooser, recipients from Contacts; the formatting bar writes light markup and
  the message goes out as HTML and text.
- Account setup with the provider presets (Gmail, Outlook, Yahoo, iCloud, Zoho,
  Fastmail, Proton Bridge, other), signatures.
- Network on a small worker runtime; IMAP IDLE on INBOX while the window runs.
  New mail raises a notification through lite-notifications.

```sh
lite-mail                 # the window
lite-mail compose         # with a new message
lite-mail mailto:ADDRESS  # from a mail link
lite-mail --widgets       # the Inbox widget
lite-mail --mcp           # the MCP server: mail_list, mail_read, mail_send, ...
```

- Messages: `show`, `open <account> <folder> <id>`, `folder <account> <folder>`,
  `compose`, `mailto:…`, `refresh`, `debug …` (tests).

Files: `~/.local/share/lite/mail/mail.db`, `mail.key` (0600) and
`settings.json`, `~/.cache/lite/mail/images`.

## lite-tasks

To-dos with due dates, repeats, subtasks, priorities and lists, and a quick-add
field that reads English and Italian. Reminders show while the window is open.
Ported from LiteAura's Tasks plugin (`lite-tasks-core`, the same tables).
([apps/tasks/README.md](../apps/tasks/README.md))

```sh
lite-tasks              # the window
lite-tasks --widgets    # the To do widget
lite-tasks --mcp        # the MCP server: tasks_add, tasks_list, tasks_complete, ...
```

- Messages: `show`, `open <task id>`, `refresh`.

Files: `~/.local/share/lite/tasks/tasks.db`.

## lite-contacts

The address book: groups, favourites, birthdays, duplicates, vCard import and
export, CardDAV accounts. Ported from LiteAura's Contacts plugin
(`lite-contacts-core`, the same tables). Mail takes recipients from it.
([apps/contacts/README.md](../apps/contacts/README.md))

```sh
lite-contacts                     # the window (FILE.vcf imports it)
lite-contacts --widgets           # the Favourites widget
lite-contacts --check-birthdays   # run hourly by lite-notifications
lite-contacts --mcp               # the MCP server: contacts_search, contacts_create, ...
```

- Messages: `show`, `open <id>`, `new`, `import <path>`, `refresh`, `pins`.

Files: `~/.local/share/lite/contacts/contacts.db`, `contacts.key` and `settings.json`.

## lite-calendar

Month, week, day and agenda views, repeating events, reminders that fire with
the window closed, `.ics` import and export, CalDAV accounts. Ported from
LiteAura's Calendar plugin (`lite-calendar-core`, the same tables). The bar's
calendar menu reads its events.
([apps/calendar/README.md](../apps/calendar/README.md))

```sh
lite-calendar                    # the window (FILE.ics imports it)
lite-calendar open ID [DATE]     # with an event open
lite-calendar remind             # due reminders, no window
lite-calendar --widgets          # the Today widget
lite-calendar --mcp              # the MCP server: calendar_create, calendar_list, ...
```

- Messages: `show`, `open <event id> [date]`, `import <path>`, `refresh`, `remind`.

Files: `~/.local/share/lite/calendar/calendar.db`, `calendar.key` and `view`.

## lite-editor

The text and code editor, ported from LiteAura's Editor plugin
([apps/editor/README.md](../apps/editor/README.md)): the same core
(`lite-editor-core`: home sandbox, encodings and line endings, atomic writes,
the agent's edits, the SQLite session), languages and translations. The text
area is lite-ui's `code` control.

- Tabs of open files (restored with their unsaved drafts), line numbers,
  syntax highlighting for 18 languages (only the lines on screen, from
  checkpoints), find and replace (case, whole word, regular expression), go to
  line, undo and redo, comment, indent, word wrap, text size, Markdown preview.
- UTF-8 (with BOM) and Latin-1 files, LF and CRLF line endings kept on save; a
  file changed on disk reloads, or shows a banner when the tab has edits.
- A 5 MB file opens at once and types without delay: chunked text, line
  index, only visible lines painted, no reflow per key.
- At 700 px and under the toolbar keeps its main buttons (the rest in More),
  the preview covers the text, the find bar wraps.

```sh
lite-editor [FILE…]       # the window (a running one opens the files)
lite-editor new           # with a new untitled tab
lite-editor --widgets     # the Recent files widget
lite-editor --mcp         # the MCP server: editor_open, editor_read, editor_patch, ...
```

- Messages: `show`, `new`, `open <path>[<TAB><line>]`, `pending` (open what
  the MCP server queued), `refresh` (check the open files on disk),
  `changed <start>-<end>,… <path>` (from the MCP server: reload and flash),
  `debug …` (tests).

Files: `~/.local/share/lite/editor/editor.db` (tabs, drafts, recent files,
the open queue) and `prefs.json` (wrap, text size, preview).

## lite-notes

Notes in Markdown with checklists, tags, colours and full-text search, ported
from LiteAura's Notes plugin (`lite-notes-core`, the same tables).
([apps/notes/README.md](../apps/notes/README.md))

- A column of notes and the open note as a page of its colour; a note opens
  rendered and a press on the text writes there (or, under More, every note
  opens in its source). Views: notes, pinned, archive, trash. Import of `.md`
  and `.txt`, save as Markdown. Pictures are not shown.
- Two widgets: one note (its boxes tick in place) and the recent notes.
- At 640 px and under the list and the note are a pane stack.

```sh
lite-notes [new | open ID]   # the window
lite-notes --widgets         # the Note and Recent notes widgets
lite-notes --mcp             # the MCP server: notes_create, notes_search, notes_update, ...
```

- Messages: `show`, `new`, `open <id>`, `refresh`, `pins`.

Files: `~/.local/share/lite/notes/notes.db` and `settings.json`.

## lite-pdf

The PDF viewer and editor, ported from LiteAura's PDF plugin
([apps/pdf/README.md](../apps/pdf/README.md)): the same core (`lite-pdf-core`:
page operations, annotations, header and footer, watermark, text replace, the
version history) and translations. Pages are drawn by PdfCraft's renderer on
worker threads instead of pdf.js; the page area is lite-ui's `pages`
control, the thumbnail rail `pagestrip`.

- Continuous pages with zoom (fit width, fit page, 25 to 400%), page thumbnails
  (drag to reorder), bookmarks, find with highlights, text selection (double
  click a word, triple a line) and copy, links followed.
- Highlight, underline, strike, notes, text boxes, boxes, ovals, freehand ink,
  links; a Comments panel with replies. Rotate, delete, duplicate, insert a
  blank page, extract a page, append a PDF, header and footer, watermark, find
  and replace; undo and redo, Save and Save a copy.
- Only the pages on screen are rendered, at the zoom shown, a blurred
  thumbnail first; a bounded cache of rendered pages (LRU). A 300-page file
  shows page 1 in about 50 ms on the laptop.
- At 700 px and under the toolbar keeps its main buttons (the rest in More),
  the side panes cover the pages.
- Print (Ctrl+P) with lite-scanprint installed. Password-protected PDFs do not
  open yet.

```sh
lite-pdf [FILE]           # the window (a running one opens the file)
lite-pdf --widgets        # the Recent PDFs widget
lite-pdf --mcp            # the MCP server: pdf_list, pdf_read, pdf_rotate, ...
```

- Messages: `show`, `open <path>`, `changed <path>` (from the MCP server:
  reload), `debug …` (tests).

Files: `~/.local/share/lite/pdf/recent.json` (the PDFs opened lately) and
`history/<key>/` (the versions a save replaced, which `pdf_undo` steps back
through).

## lite-word

The word processor, ported from LiteAura's Word plugin
([apps/word/README.md](../apps/word/README.md)). The page typed on is the page
that prints: WordCraft lays the document out into real pages.

- Opens and saves `.odt` and `.docx`, reads `.rtf`, Markdown, HTML and text,
  exports PDF, Word, OpenDocument, Markdown and HTML.
- Styles, fonts, colors, lists, tables, pictures, links, footnotes, comments,
  outline, find and replace, page design, templates, preview.
- Rulers with the margins, indents and tab stops to drag; headers and footers
  written in place (double click above or below the text); pictures dropped into
  the page, documents dropped to open.
- A save changes only what was edited in the file: what Word does not know stays
  in it untouched. Saves are atomic; earlier versions and unsaved work are kept.
- Documents with a password open after asking for it and are saved with it.
- Under 700 px the text is reflowed to the window and the tools fold.

```sh
lite-word [FILE]          # the window (a running one opens the file)
lite-word --widgets       # the Recent documents widget
lite-word --mcp           # the MCP server: doc_create, doc_read, doc_edit, ...
```

Print (Ctrl+P, here and in the other two) hands the pages to lite-scanprint when it
is installed. Messages (also of lite-calc and lite-impress): `show`, `new`, `open <path>`,
`changed <path>` (from the MCP server: reload), `debug …` (tests). Files:
`~/.local/share/lite/word/` with `recent.json`, `versions/` and `recovery/`;
the other two have the same folder under `calc/` and `impress/`.

## lite-calc

Spreadsheets, ported from LiteAura's Calc plugin
([apps/calc/README.md](../apps/calc/README.md)).

- `.xlsx`, `.ods` and CSV; formulas with 437 functions, number formats in the user's
  language, borders and colors, sort, filter, frozen panes, charts, several sheets.
- Shows what files carry: notes, links, lists of allowed values, conditional formats,
  sparklines, table looks, pictures, shapes, tab colors, sheets from right to left; prints with their page setup.
- A save changes only what was edited inside the original file; saving in the other
  format names what that one cannot hold before writing.
- Workbooks with a password open after asking for it and are saved with it.
- Only the cells on screen are laid out and painted.

```sh
lite-calc [FILE]          # the window (a running one opens the file)
lite-calc --widgets       # the Recent spreadsheets widget
lite-calc --mcp           # the MCP server: calc_create, calc_read, calc_write, ...
```

## lite-impress

Presentations, ported from LiteAura's Impress plugin
([apps/impress/README.md](../apps/impress/README.md)).

- `.odp` and `.pptx`; six layouts, five themes, pictures, tables, text boxes and
  shapes with handles and guides, notes, transitions, lists point by point.
- Full screen with F5; PDF export, a page a slide.
- A deck of another program keeps its design: it is edited in its own file, or
  written with its masters, layouts and effects in the other format.
- Decks with a password open after asking for it and are saved with it.

```sh
lite-impress [FILE]       # the window (a running one opens the file)
lite-impress --widgets    # the Recent presentations widget
lite-impress --mcp        # the MCP server: slide_create, slide_read, slide_edit, ...
```

## lite-photos

The photo and video library, ported from LiteAura's Photos plugin
([apps/photos/README.md](../apps/photos/README.md)): the same core
(`lite-photos-core`: the index, EXIF, albums, places, trash, rotation) and
store, made synchronous, plus a non-destructive editor recipe in place of the
Image editor. The viewer's picture is lite-ui's `imageview` control, the
editor's dials `dial`.

- Timeline by day, month or year, Recent, Favourites, Videos, Albums, Places
  and Trash; search over names, folders, cameras, places, albums and dates;
  selection with favourite, album, export, trash; import with the file
  chooser. Albums, places and saved searches also sit behind the tags button;
  the ones the user pins stay in a line. The newest photo, or an album's cover,
  is the head of the page and gives the window its tint; Places and Albums are
  pages of cards; while photos are chosen the top is their bar.
- An indexer thread at idle priority (nice 19, idle I/O), incremental, paced,
  following the folders with inotify; nothing runs while the library is still.
- Viewer with zoom and pan, next and previous, the info panel, slideshow;
  editor with the eight dials, turns, flips and crop, kept as a recipe per
  photo, Save a copy renders a new file.
- Thumbnails from the cache Files keeps (`~/.cache/lite/thumbnails`), JPEGs
  decoded at a DCT scale, only what is on screen; bounded LRU memory.
- In a narrow window the sections are a line of chips, the tools fold into More,
  the info panel is a bottom sheet.

```sh
lite-photos               # the window
lite-photos FILE          # that picture in the viewer
lite-photos --widgets     # the Photo frame widget
lite-photos --mcp         # the MCP server: photos_search, photos_show, ...
```

- Messages: `show`, `open <id>`, `file <path>`, `view <json>` (from
  `photos_show`), `refresh`, `scan`, `pins`, `debug …` (tests).

Files: `~/.local/share/lite/photos/photos.db` (index, albums, places, edit
recipes, settings) and `settings.json` (the timeline's size).

## lite-reader

The e-book reader, ported from LiteAura's Reader plugin
([apps/reader/README.md](../apps/reader/README.md)): the same core
(`lite-reader-core`: EPUB, TXT, Markdown and CBZ books, the CSS subset, PDF
reflow through PdfCraft, the library scan, search, the SQLite store, free
book discovery) and translations. Chapters become `lite_ui::richtext`
documents with the book's styles.

- Library: the book being read in the head (its cover, chapter, what is left to
  read; Continue, Contents, Read aloud) and the others as cards with their covers
  (decoded in a worker, cached on disk). Filters, order and the rescan are behind
  the button beside the title; search, import with the file chooser, card menu.
- Store: free books from Project Gutenberg, Standard Ebooks, arXiv and the OPDS
  catalogues the user adds. It opens on the sources, none chosen: nothing goes to
  the network before one is. A press on a book downloads it into `~/Books` and
  opens it.
- Paginated (one or two columns) or scrolling reading; themes (auto, light,
  sepia, dark), font, size, line spacing, margins, justified text, publisher
  styles; contents, bookmarks, highlights with notes and export, search in
  the book, footnotes in a card, links, pictures.
- Only the current chapter and its neighbours are laid out, on a worker
  thread; a page turn paints in about 2 ms on the laptop.
- Reading aloud from the page shown, through [lite-voice](#lite-voice), a passage
  at a time; the pages turn with it, and turning one by hand ends it.
- At 700 px and under the panel covers the book (pane stack).

```sh
lite-reader [FILE]        # the window (a running one opens the file)
lite-reader --widgets     # the Reading widget
lite-reader --mcp         # the MCP server: reader_library, reader_open, reader_read, ...
```

- Messages: `show`, `library`, `store`, `open <id> [chapter:offset]`, `open <path>`,
  `path <file>`, `refresh`, `voice …` (from lite-voice), `debug …` (tests).

Files: `~/.local/share/lite/reader/reader.db` (books, places, bookmarks,
highlights, settings), `~/.cache/lite/reader` (covers, chapter lengths,
reflowed PDFs), `~/Books`.

## lite-music

The music player, ported from LiteAura's Music plugin
([apps/music/README.md](../apps/music/README.md)): the same core
(`lite-music-core`: the library scan with lofty, covers, playlists,
favourites, Radio Browser, Discover with Audius, the Internet Archive and
Jamendo, MusicBrainz lookups, tag writing, the SQLite store) and
translations. Playback is Lite's own: a player process on
[lite-audio](../audio/README.md) (symphonia, ALSA through the kernel
interface, HTTP streams) that keeps playing with the window closed.

- Home (hero, shelves), genres and moods behind one button with the ones the
  user pins in a line, Library (albums, artists, songs, genres,
  folders, playlists, favourites, recent), Radio, Discover, search; album,
  artist and playlist pages; song menus and playlists.
- Player bar (a mini player at 700 px and under), Now playing, the queue
  panel, shuffle and repeat, gapless changes between tracks.
- An indexer thread at idle priority, incremental, paced, following the
  folders with inotify; covers decoded in a worker and cached on disk.
- The progress bar repaints only its own area, four times a second while
  playing; nothing runs while paused.

```sh
lite-music [FILE]         # the window (a running one plays the file)
lite-music --player       # the player (started by any command that needs it)
lite-music --widgets      # the Now playing widget
lite-music --mcp          # the MCP server: music_play, music_search, music_radio_play, ...
```

- Messages: `show`, `open <path>`, `refresh`, `scan`, `scan full`, `roots`,
  `player <json>` (from the player), `debug …` (tests). The player's commands
  and state: [messages.md](messages.md#the-music-player).

Files: `~/.local/share/lite/music/music.db` (library, playlists, favourites,
stations, settings), `queue.json`, `player.json` and `window.json` beside it,
`~/.cache/lite/music` (covers and thumbnails),
`$XDG_RUNTIME_DIR/lite/music-player.json` (the player's state),
`~/.config/lite/audio.conf` (the sound output, see lite-audio).

## lite-videos

The video player, ported from LiteAura's Videos plugin
([apps/videos/README.md](../apps/videos/README.md)), with YouTube inside it
(LiteAura's separate YouTube plugin is not ported): the same core
(`lite-videos-core`: the library scan with ffprobe, shows and episodes,
lists and Watch later, Discover with YouTube, the Internet Archive,
PeerTube, Wikimedia Commons, NASA, TED and video podcasts, the SQLite
store) and translations. Playback is Lite's own: ffmpeg decodes, the frames
go to a subsurface, the sound to lite-audio ([video.md](video.md)).

- Three pages: Home (the video to go on with in the head, then Resume,
  Recently added and the shelves of the online source and your shows),
  Library (a column with overview, continue, shows, films, folders, recent,
  favourites and Lists) and the online source, called by its name (YouTube
  and six others, with their views and topics); search over the page shown;
  show, folder, list, topic and video pages with their picture in the head;
  card menus (Watch later, add to a list, favourite, open the show).
- The player: header with the title, picture, progress, back and forward
  10 s, previous and next, volume, subtitles (beside the file, inside it,
  YouTube and Discover captions), speed, full screen (the bar and the
  subtitles on an overlay that hides after a few seconds); YouTube "up
  next" follows the end of a video. Keys: Space or K, arrows or J/L, Up and
  Down, F, M, C, Shift+N and Shift+P, Escape.
- Resume where you stopped, watched marks, counted plays; the Continue
  watching widget.
- Narrow (640 px and under): the library's column is a line of chips, the
  pages in the top keep the name of the open one.

```sh
lite-videos [FILE...]     # the window (plays the files given)
lite-videos --widgets     # the Continue watching widget
lite-videos --mcp         # the MCP server: videos_play, videos_search, videos_discover, ...
```

- Messages: `show`, `refresh`, `scan`, `scan full`, `open <json paths>`,
  `play <json>`, `control <json>` (its MCP server), `debug …` (tests).

Files: `~/.local/share/lite/videos/videos.db` (library, lists, watch
positions, settings), `window.json` beside it, `bin/yt-dlp` (Lite's own
copy, see [video.md](video.md#youtube)), `~/.cache/lite/videos`
(thumbnails), `$XDG_RUNTIME_DIR/lite/videos-state.json` (what plays, for the
MCP server and the widget).

## lite-terminal

The terminal, ported from LiteAura's Terminal plugin
([apps/terminal/README.md](../apps/terminal/README.md)): LiteAura's shell
integration scripts, settings, palettes, guard and agent tools, with Lite's
own VT/xterm emulator (`lite-terminal-core`, on `vte`) in place of xterm.js.
Super+Return opens it (foot when it is not installed).

- Tabs, splits (right and down, up to 8 panes per tab), find in the
  scrollback, font size zoom, eight palettes or the theme's `terminal.*`
  keys, links opened with Ctrl+click.
- 256 colours and truecolor, alternate screen, mouse reporting, bracketed
  paste, the window title, OSC 7 and OSC 133 marks from the bash and zsh
  hooks.
- One process for every window; the PTYs are polled in its loop, so idle
  shells cost nothing. Only changed rows are repainted, output is coalesced
  to the frame clock and a flood is paced to about half a core.
- The status line and the find bar's options hide under 700 px.

```sh
lite-terminal [-d DIR] [-e COMMAND...]   # a window (a running one opens another)
lite-terminal --widgets                  # the Command widget
lite-terminal --mcp                      # the MCP server: terminal_exec, terminal_find, ...
```

- Messages: `window {"cwd":…,"command":[…]}`, `show`, `run {"command":…,"enter":…}`,
  `find {...}`, `pane {...}`, `widget-edit {...}`, `refresh`.

Files: `~/.local/share/lite/terminal/settings.json` (font size, palette,
scrollback), `last-run.json` (the Command widget's last run), `agent-cwd` (the
MCP shell's directory).

## lite-monitor

CPU, memory, GPU, temperatures, disks, network, batteries and processes: an
overview and a sortable list or tree where a process of yours can be ended.
Reads only while on screen. Ported from LiteAura's Monitor plugin
(`lite-monitor-core`).
([apps/monitor/README.md](../apps/monitor/README.md))

```sh
lite-monitor              # the window
lite-monitor --widgets    # the System widget
lite-monitor --mcp        # the MCP server: monitor_status, monitor_processes, monitor_kill
```

- Messages: `show`, `refresh`, `debug …` (tests).

Files: `~/.local/share/lite/monitor/prefs`.

## lite-voice

Speech for the whole desktop: a daemon with no window
([voice/README.md](../voice/README.md), [voice.md](voice.md)). It hears with
Vosk offline or an OpenAI-compatible `/audio/transcriptions` endpoint and
speaks with eSpeak NG offline or `/audio/speech`; Vosk and eSpeak NG are
linked into the static binary, so nothing else is installed. The engines are
chosen by the machine's tier ([lite-hw](../hw/README.md)) and can be set in
`voice.json`. The dock and the chat start it on demand; it loads the model
only while listening and drops it after an idle time.

```sh
lite-voice listen --once [--source SPEC]   # listen until a pause, print the text
lite-voice transcribe FILE.wav [--stats]   # a file to text (load time, real-time factor, peak RSS)
lite-voice transcribe FILE --words [--lang LANG]   # a ["word", start, end] a line, for Capture
lite-voice say TEXT [--out SPEC]           # speak (to a WAV with --out file:PATH)
lite-voice tier [--json]                   # the machine and the engines chosen for it
lite-voice models                          # Vosk models: installed, size, RAM
lite-voice download LANG [small|large]     # fetch a model (pinned SHA-256)
lite-voice remove LANG [small|large]
lite-voice --daemon                        # the daemon (started by any request)
```

- Messages: `listen <app>`, `speak <app> <text>` (or `@<file>`), `stop`,
  `download <app> <lang> [small|large]`, `remove <app> <lang> [small|large]`,
  `status <app>`, `preload`, `unload`, `reload`, `state`, `ping`, `quit`; it
  answers `<app>` with `voice ...`
  ([messages.md](messages.md#the-voice-daemon)).

Files: `~/.config/lite/voice.json` (engines, language, rate, pitch),
`~/.local/share/lite/voice/vosk/` (models), `<prefix>/share/lite/voice/espeak-ng-data`,
`$XDG_RUNTIME_DIR/lite/voice.json` (the daemon's state),
`~/.config/lite/audio.conf` (`source =` for the microphone, `sink =` for the
output).

## lite-store

The app store: every app the distribution packages (GIMP, LibreOffice...) and
Lite's own, installed, updated and removed through the system's package
service (PackageKit; apk-polkit-rs on Alpine), with the password asked by
lite-polkit-agent. Lite's counterpart of LiteAura's Plugins window. Backends,
AppStream catalogues, Lite's repository and what each distribution needs:
[store.md](store.md).

- Explore: notices (no package service, no catalogue, Lite's repository to
  add), today's featured app as the head, Lite's apps first, picks that fit
  this machine (lite-hw tiers); the categories behind the tags button, the ones
  the user pins in a line. Installed and Updates (Update all, Check for
  updates) are tabs; progress shows on the page with Cancel.
- An app's page: icon, summary, Install, Update, Open, Remove, Keep in the dock,
  screenshots (a click enlarges them), description, What's new, About.
- Typing anywhere searches; Ctrl+F focuses the search; Escape and Backspace go
  back. Under 700 px: icon tabs, a search button, one column.

```sh
lite-store                 # the window
lite-store search WORDS    # searching
lite-store app PKG|ID      # one app's page
lite-store updates         # the Updates tab
lite-store installed       # the Installed tab
lite-store --check-updates # post "N updates available" to lite-notifications and exit
lite-store --mcp           # the MCP server: store_search, store_app, store_updates, store_install, store_update, store_remove, store_pins
```

- Messages: `search <q>`, `app <id>`, `updates`, `installed`, `show` (reads
  again what is installed), `pins`, `reload` (the MCP server changed something).

Files: `~/.cache/lite/store/` (the catalogue index, Lite's catalogue,
screenshots), pins in `~/.config/lite/settings.json`; without a package
service, Lite's apps for this user in `~/.local/share/lite/apps/`.

## lite-polkit-agent

The session's polkit authentication agent, started by the sway config: when an
app needs administrator rights (installing with lite-store, `pkexec`), it shows
a small window with polkit's message, the program that asks, the identity
(when several may answer) and the password, and talks to polkit's helper for
the check. Idle it only waits on the system bus. A supervisor restarts it when
it crashes; it exits when another agent serves the session and retries later
when polkit is missing or refuses ([store.md](store.md#lite-polkit-agent)).

```sh
lite-polkit-agent            # the supervisor and its agent
```

## lite-notifications

The notification daemon: banners at the top right, the history under the bar's
bell, Do not disturb, `org.freedesktop.Notifications` for every program, and
the periodic checks (Store updates, Contacts birthdays)
([notifications.md](notifications.md)).

```sh
lite-notifications                    # the daemon
lite-notifications post TITLE [BODY]  # post one from a shell
```

## lite-lock

The lock screen, the idle lock and turning the screens off ([lock.md](lock.md)).

```sh
lite-lock [--daemon|--status|--check]
```

## lite-login

The login screen in front of greetd, run by lite-session's `lite-greeter`
([session.md](session.md#login-screen), [apps/login](../apps/login)).

## lite-widgets

The desktop widget manager: starts the widgets of the apps and edits where they
are ([widgets.md](widgets.md)).

```sh
lite-widgets [start|edit|add|done]
```

## lite-browser

The web browser, ported from LiteAura's Browser plugin: Qt WebEngine
(Chromium) draws the pages, lite-ui draws the tabs, the address bar, the menus,
the panels and the start page in the Lite theme, with the window controls on
the left. Qt owns the window and the menus are real popups over the page, so
no picture of the page is ever made ([apps/browser/README.md](../apps/browser/README.md)).

- Tabs, incognito tabs, the address bar with suggestions and inline
  completion, back, forward, reload, the ad blocking shield with its count,
  the bookmark star, downloads, More and the gear. At 640 px and under downloads,
  the list of pages and More are in the gear's menu. The window wears the color of the
  site shown, or of the start page's picture; private tabs are neutral.
- The start page: the time over the desktop's picture, a search field, the bookmarks
  and a cell that adds one, news related to the user's searches with their pictures.
- Panels: History, Bookmarks, Downloads, Passwords (locked by the login
  password), Tabs, Import (Firefox, Chrome, Chromium, Brave, Edge, Vivaldi,
  Opera, LibreWolf).
- Find in page, zoom per site, print to PDF, link previews, a right-click menu
  on pages, Widevine, ad blocking with the shared filter lists.
- Small machines: no page process until a page is opened, hidden tabs frozen
  after a minute and discarded after five on the minimal tier, Chromium's
  low-end switches, a notice to keep few tabs.

```sh
lite-browser [URL]          # the window (one per session; a second start hands it the URL)
lite-browser search WORDS   # a search with the chosen engine
lite-browser --mcp          # the MCP server: browser_open, browser_search, browser_read, browser_find, browser_zoom, browser_print
```

- Messages: `open <url>`, `search <words>`, `find <text>`, `find-back <text>`,
  `zoom in|out|reset|<percent>`, `zoom-refresh`, `print`, `refresh`, `raise`.
- On plain sway the window draws its rounded card and shadow itself, as
  lite-ui windows do; under SwayFX the compositor draws them. It opens inside
  the usable area (under the top bar) and shrinks with the output.
- The start page shows the bookmarks, one row of recent sites (the latest
  visits, one per site, not bookmarked) and the news; nothing is suggested.
- `scripts/browser-test.py` checks it end to end in a private headless sway:
  on the netbook's 1024x600 output with a 30 px bar, the window's place, an
  opaque body under a translucent theme panel color, ad blocking read from
  the page's computed style (restored and new tabs), the link preview, the
  card's corners.

Built once per distribution against its Qt 6 WebEngine
([packaging.md](packaging.md#browser)). Files: `~/.local/share/lite/browser/`
(the database, the session, the profile, the compiled filter, Widevine) and
`~/.cache/lite/browser/`.

## lite-keyboard

The on-screen keyboard, LiteAura's Keyboard plugin: a layer surface at the
bottom of the screen that types into whatever has the focus and never takes it.
27 layouts, accents behind a long press, three suggestions over the keys from a
dictionary per language, a row of desktop controls (full screen, workspaces,
next window, settings, hide). It opens with a text field in programs that speak
text-input, and from Super+K, the bar's button or the launcher. Passwords are
neither suggested for nor learned. How it decides, its files and tests:
[apps/keyboard](../apps/keyboard).

```sh
lite-keyboard [toggle|open|close|settings|forget]
lite-keyboard --daemon   # the session: stays only when it is on in its settings
```

## lite-screenshot

Screenshots, LiteAura's Screenshot plugin: the whole screen, a region or a
window, read straight from the compositor with wlr-screencopy (no grim or
slurp), with a delay; the history and an editor (crop, arrow, rectangle,
highlighter, pen, text, pixelate) whose annotations stay editable; copy
(`wl-copy`) and save to `~/Pictures/Screenshots`. The session binds Print
(whole screen), Shift+Print (region) and Alt+Print (focused window): a
quick shot saves, copies, announces and quits. Widget "Screenshot" (1x1,
2x2, 4x2). Details: [apps/screenshot](../apps/screenshot/README.md).

```sh
lite-screenshot [full|region|window|focused] [delay N]
lite-screenshot --widgets | --mcp
```

## lite-recorder

Voice memos, LiteAura's Recorder plugin: lite-audio's microphone capture
written as FLAC while recording (pure Rust, synced every second, repaired
after a crash), a live waveform and meter (`lite_ui::waveform`), the player
on lite-audio's engine, trimming and export (FLAC and WAV without ffmpeg),
searchable Whisper transcripts (from a Whisper server at
`WHISPER_URL`, which Lite does not ship), tags. Widget "Record" (1x1, 2x2, 4x2).
Details: [apps/recorder](../apps/recorder/README.md).

```sh
lite-recorder [record|stop|pause|arm TITLE|open ID]
lite-recorder --widgets | --mcp
```

## lite-studio

A music studio, LiteAura's Studio plugin: an arranger with automation, a clip
launcher, a step grid and a piano roll, 27 instruments, a drum kit of 16 pads,
SynthMe (an instrument builder), WaveMe (modular patches), a mixer with
inserts, sends and a master, audio files of every common kind and MIDI files
read and written (exports go to `~/Music/Studio`), and AI songs
written by whoever the user chooses ([ai.md](ai.md#music)): nobody at first. LiteAura renders
on its server and plays the result in the browser; here a real-time engine in
Rust plays the same instruments and effects the export is rendered with,
sample for sample. CLAP and VST3 plug-ins play too, each
in a process of its own, with Studio's knobs. The window opens on a new, empty project. A song too heavy to synthesize live is played from
recordings of its clips and tracks rendered just before, at full quality; how
much is decided by the measured load, on every machine. The player at the foot shows it.
Stopped, it uses no CPU.

A new track or clip is empty: the instrument with nothing written (a pattern
from the library keeps its notes). Clips of one track never overlap: a copy
takes the first free room after its source, and what a moved or stretched clip
covers is trimmed, cut in two or removed (undo brings it back). Del removes the
selected note while the editor was pressed last, else the selected clip. "Send
to Launcher" uses the launcher track of the same name, else one with the same
instrument, else a new one. The question about unsaved work also offers to
save. Where the editor's tools do not fit beside the pages they take a second
row. Widget "Studio"
(2x2, 4x2). Engine, threads, rendering ahead and numbers:
[apps/studio](../apps/studio/README.md).

```sh
lite-studio [open ID|play|stop]
lite-studio --widgets | --mcp
lite-studio --song-job ID                            # writes one AI song (started by the window)
```

## lite-capture

Screen recording, live streaming and video editing, LiteAura's Capture plugin: a
live preview of the screen, a window (followed when it moves) or a region, the microphone and the desktop sound with level meters and the webcam
in a bubble that is dragged over the screen, live streams to the user's own
destinations (YouTube, Twitch, Kick, Facebook, any RTMP server), recordings into
`~/Videos/Screen recordings` as MP4. wlr-screencopy damage, NV12 conversion
of what changed only, a variable frame rate stream piped to ffmpeg (VA-API,
else libx264, else OpenH264): a still screen costs nothing. On a slow CPU
it records at 15 fps and the window warns that recording is heavy. A pill at
the top right shows the time, a marker, pause, stop and the window while recording. Widget
"Recording" (2x2, 4x2). The editor cuts recordings and any video, sound or picture
on tracks, with effects, keyframes, transitions, captions, graphics drawn from HTML
(by lite-browser), a transcript that edits the video, voices, proposals of the
assistant and export, all rendered by ffmpeg. Why ffmpeg and the numbers:
[apps/capture](../apps/capture/README.md).

```sh
lite-capture [record [screen|window [NAME]|region]|live|toggle|stop|pause|marker LABEL|open|controls]
lite-capture edit [ID|file PATH]                                 # the editor
lite-capture --widgets | --mcp
```

## lite-traveler

Maps, directions, turn-by-turn navigation, trips and the assistant's travel
plans, ported from LiteAura's Traveler
([apps/traveler/README.md](../apps/traveler/README.md)). Vector tiles drawn on the
CPU by a worker into one picture the window moves; places from Nominatim, routes
from Valhalla, positions from gpsd.

- Messages: `show`, `place LAT LON [NAME]`, `directions LAT LON PROFILE [NAME]`,
  `navigate LAT LON PROFILE [NAME]`, `trip ID`, `card ID`, `refresh`.
- Files: `~/.local/share/lite/traveler/` (`traveler.db`, `settings.json`),
  `~/.cache/lite/traveler` (tiles, the widget's place names).

## lite-scanprint

Printers, the print queue and scanning without drivers, ported from LiteAura's
Scan & Print ([apps/scanprint/README.md](../apps/scanprint/README.md)): IPP
Everywhere and eSCL spoken by the app itself, CUPS and SANE used where they run.
Every print is confirmed in the window.

- Messages: `show`, `print FILE` (other apps: `lite_core::print`), `devices`,
  `queue`, `scan`, `ask-print JSON` and `ask-scan JSON` (from its MCP server),
  `refresh`.
- Files: `~/.local/share/lite/scanprint/`, `~/.cache/lite/scan`.

## lite-happywalk and lite-oorbit

LiteAura's games, native, for machines with a graphics card
([games.md](games.md)). Happy Walk: a detective story in a voxel city whose
people are played by the assistant's model. Oorbit: a tiny planet whose society
grows from the stone age to space. Each is a package of its own, not in
`lite-desktop`; each has a widget "Play" (2x2, 4x2) and no MCP server, as in
LiteAura.

```sh
lite-happywalk [show] | --widgets | --import [FILE]
lite-oorbit [show] | --widgets | --import [SHINY_DB]
```

- Messages: `show` (comes forward), the window menu's.
- Files: `~/.local/share/lite/happywalk/save.json`;
  `~/.local/share/lite/oorbit/` (`planet.json`, `prefs.json`, the engine's own
  cache in `engine/`).

## lite-phone

A phone or a tablet with the Lite app for Android and this computer together: the
chat, files, notes, tasks, events, contacts and, when switched on in the app, the
clipboard. The window shows the code to scan, then the paired phones: make one ring,
send files (also dropped on the window), forget it. What travels and who sees what:
[phone.md](phone.md) ([apps/phone/README.md](../apps/phone/README.md)).

## lite-sync

Settings, themes, AI services, bookmarks, history and passwords the same on a
person's own computers, directly from one to the other, with no account. A
service with no window: Settings, Sync is where it is used; off until it is
switched on there. How it works, what travels and who sees what:
[sync.md](sync.md) ([apps/sync/README.md](../apps/sync/README.md)).

## lite-sync-server

Keeps the sealed documents of lite-sync for computers that are not on together;
it cannot read them. For any machine, without a desktop, and not part of
`lite-desktop`: [sync-server.md](sync-server.md)
([apps/sync-server/README.md](../apps/sync-server/README.md)).

## lite-installer

Puts Lite on a disk from the live USB stick, one thing a page, with the steps in
the top bar: language, keyboard and time zone, disk (the whole disk, free space
or one partition, drawn before and after), how to use it, account, assistant,
voice and music, drivers (NVIDIA cards and T2 Macs only), review, progress. What
is chosen for the assistant is downloaded at the first sign-in. On a T2 Mac the
Wi-Fi firmware comes from the Mac's own macOS. A root helper started with pkexec
does the writing. Debian only, on hold until it has installed on real machines
(`apps/installer/README.md`, live image in `iso/`).

```sh
lite-installer                       # in the live session
lite-installer simulate pc           # a made-up computer, nothing written
```
