# Messages between the apps

Every app listens on a Unix datagram socket:

```
$XDG_RUNTIME_DIR/lite/<app>.sock      e.g. /run/user/1000/lite/lite-dock.sock
```

A message is one datagram of UTF-8 text, a word and optional arguments separated
by a space. There are no replies: an app that wants to know something reads the
shared files or waits for a message back.

Send one from code with `lite_ui::app::send(name, msg)` (false when the app is
not running) or `lite_core::bus::send_or_start(name, msg)`, which starts the app
as `<name> <msg>` when it is not running. From a shell, an app's own command line
sends its commands:

```sh
lite-launcher toggle
lite-settings open
```

or any datagram tool:

```sh
printf reload | socat - UNIX-SENDTO:$XDG_RUNTIME_DIR/lite/lite-dock.sock
```

## Messages by app

| App | Message | Meaning | Sent by |
|---|---|---|---|
| lite-background | `reload` | settings changed | settings, dock, launcher |
| lite-bar | `opened <app>` | a panel opened: light its button | panels |
| lite-bar | `closed <app>` | a panel closed: unlight its button | panels |
| lite-bar | `status` | volume or network changed | lite-quick |
| lite-dock | `reload` | settings or installed apps changed | settings, launcher |
| lite-dock | `ai state <disabled\|warming\|idle\|listening\|conversation\|processing\|speaking\|error>` | the assistant's state, drawn by the AI button (an error turns back to idle after two seconds by itself) | lite-chat |
| lite-dock | `ai step <action>`, `ai step` | the tool the assistant runs (its glyph on the button), or none | lite-chat |
| lite-dock | `ai asks <0\|1>` | the assistant waits for an answer while the chat is closed: the button's ring breathes | lite-chat |
| lite-dock | `ai open <0\|1>` | the chat panel is shown or hidden (the menu's Close chat) | lite-chat |
| lite-dock | `ai think <on\|off\|unsupported>` | the menu's Thinking switch | lite-chat |
| lite-dock | `ai name <text>` | the assistant's name, the menu's heading | lite-chat |
| lite-dock | `ai level <0..1> <pan>` | the voice level (and pan, -1..1) for the dots while listening or speaking | lite-chat |
| lite-launcher | `open`, `close`, `toggle` | show or hide | bar, sway keys |
| lite-quick | `open`, `close`, `toggle` | show or hide | bar |
| lite-power | `open`, `close`, `toggle` | show or hide | bar |
| lite-settings | `open`, `close`, `toggle` | show or hide | quick panel, desktop entry |
| lite-settings | `reload` | pins changed elsewhere | dock, launcher |
| lite-chat | `toggle`, `show`, `hide` (`open`, `close`) | show or hide | bar, sway keys, AI button |
| lite-chat | `new`, `history` | start a new chat, show the chat history | AI button menu |
| lite-chat | `think <on\|off>` | thinking on or off (ignored when the service refuses it) | AI button menu |
| lite-chat | `ask <text>` | show the panel and send `<text>` (steers the running turn if one works) | `lite-chat ask`, any app |
| lite-chat | `listen <single\|wake>`, `stop-listening` | start listening once (or for the wake word), stop listening; no voice yet: the chat shows itself, says voice is unavailable and answers `ai state error` | AI button |
| lite-chat | `stop` | stop the running answer | AI button (double tap during an answer) |
| lite-chat | `wake-word <on\|off>` | the wake word switch (ignored until there is voice) | AI button menu |
| lite-chat | `ai sync` | the dock (re)started: send it the whole `ai ...` state again | lite-dock |
| lite-theme | `open`, `close`, `toggle` | show or hide | settings, desktop entry |
| lite-widgets | `edit`, `add`, `done` | widget edit mode (see [widgets.md](widgets.md)) | background (right click) |
| lite-calculator | `refresh` | the history changed: read it again | its MCP server |
| lite-contacts | `show`, `open <id>`, `new`, `refresh` | raise the window, open a contact, start a new one, read the data again | its widget |
| lite-calendar | `show`, `open <id> [date]`, `refresh` | raise the window, open an event (on that occurrence), read the data again | its widget, a reminder |
| lite-calendar | `remind` | a reminder is due: show it (starts the app windowless when needed) | its widget process |
| lite-calendar | `synced` | its CalDAV thread finished: read what it wrote | itself |
| `<app>-widgets` | `reload`, `refresh` | layout or data changed | lite-widgets, the app |

Each panel, when it opens, sends `close` to the other panels: one panel is open
at a time.

Every app's MCP server (`lite-<app> --mcp`, [mcp.md](mcp.md)) sends `refresh` to
its app and to `<app>-widgets` after a tool changed data, so the window and the
widgets show the change.

The theme is not a message: every app watches the theme files itself (inotify),
see [theming.md](theming.md).

## Exchanges

**A click on the bar's status button**

```
lite-bar ──toggle──► lite-quick            (started as "lite-quick toggle" if not running)
lite-quick ──close──► lite-launcher, lite-power, lite-settings
lite-quick ──opened lite-quick──► lite-bar
```

**A pin from the dock**

```
lite-dock writes settings.conf
lite-dock ──reload──► lite-dock, lite-background, lite-settings
```

**The AI button**

```
lite-dock starts ──ai sync──► lite-chat         (if it runs; else nothing)
lite-chat ──ai think on|off|unsupported, ai name Lite, ai step, ai asks 0, ai open 0|1, ai state idle──► lite-dock
tap:         lite-dock ──show──► lite-chat       (started as "lite-chat show" if not running)
lite-chat ──ai open 1──► lite-dock
a question:  lite-chat ──ai state processing──► lite-dock   ... ──ai state idle (or error)──►
a tool:      lite-chat ──ai step notes_create──► lite-dock  ... ──ai step──►   (none)
an approval while closed: lite-chat ──ai asks 1──► lite-dock  ... answered ──ai asks 0──►
double tap:  lite-dock ──stop (during an answer), listen single──► lite-chat
lite-chat ──ai state error──► lite-dock          (no voice yet: red for two seconds)
```

lite-chat sends an `ai ...` message only when its value changed; `ai sync`
makes it send them all again.

**The gear in the quick panel**

```
lite-quick ──open──► lite-settings
lite-settings ──close──► lite-quick, ...     (it is a panel too)
```

## Adding a message

1. Handle it in the app's `App::message`.
2. If other apps send it, add a helper in `lite_core::bus` rather than spelling
   the message in several places.
3. List it in the table above.
