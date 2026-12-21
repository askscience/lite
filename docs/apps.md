# The apps

Every app is a single static binary. It runs on its own, listens on
`$XDG_RUNTIME_DIR/lite/<name>.sock` and can be packaged on its own
([packaging.md](packaging.md)). The shell parts need a compositor with
wlr-layer-shell (sway, or another wlroots compositor); ordinary apps such as
lite-calculator only need xdg-shell.

Command-line commands of a running app are sent to it as messages and the command
exits at once.

The apps ported from LiteAura (calculator, clock, notes, tasks, monitor,
contacts, calendar, files, feeds, editor) also run as MCP servers: `lite-<app> --mcp` serves the
app's tools to AI clients on stdin and stdout, opens no window and tells a
running window to `refresh` after a change. Their desktop entries say so with
`X-Lite-MCP=--mcp`. Tools per app: [mcp.md](mcp.md#per-app-tools). A panel that is not running starts in the asked state:
`lite-launcher open` with no launcher running starts one, already open.

## lite-background

The desktop background: one of three gradient presets (Night, Dawn, Forest), two
soft lights each, dithered against banding. It is painted once per preset and
output size, then only copied to the screen.

```sh
lite-background [reload]                 # run, or tell the running one to reload
lite-background png FILE [W H [PRESET]]  # export preset 0, 1 or 2 as a PNG and exit
```

- Messages: `reload` (read the settings: the preset may have changed).
- Reads: `settings.conf` (`wallpaper`).
- The login screen uses a PNG export of the Night preset.

## lite-bar

The top bar, 30 px high, kept free of windows.

- Left: launcher button, chat button.
- Center: the clock (repainted once a minute, nothing in between).
- Right: the date, the status button (Wi-Fi level, volume, battery only when it is
  in use) and the power button.

`lite-bar status` tells the running bar to read the status again.

A click on a button sends `toggle` to its app, starting the app if needed
(`bus::send_or_start`). The button of the open panel stays lit.

- Messages: `opened <app>`, `closed <app>` (from the panels), `status` (volume or
  network changed: read them again).
- Opens: lite-launcher, lite-chat, lite-quick, lite-power.

## lite-dock

The AI button first (when lite-chat is installed), then the pinned apps in the
user's order, then running apps that are not pinned. Under a running app, one dot
per window (up to three), blue when it has the focus.

| Input | Action |
|---|---|
| left click | open the app; if it runs, focus it; if focused, go to its next window |
| middle click | open a new window of the app |
| right click | pin or unpin |

### The AI button

LiteAura's sphere, icon-sized and round (lite-ui `orb`, [lite-ui.md](lite-ui.md#orb-and-dots)):
a plate in the `orb.style` of the theme with the dots of LiteAura's voice bar on
it. The gestures follow LiteAura (primary button only):

| Input | Action |
|---|---|
| tap (fires 500 ms after the release, when no second tap comes) | open the chat; a chat closed during an answer shows again; listening stops first |
| double tap | listening: cancel; during an answer: stop it, then listen; else listen once |
| long press (400 ms) | start listening (for the wake word when it is on); the release keeps listening |
| right click | the menu: the assistant's name, New chat, History, Type a message, Thinking (checked; faint when the service has none), Close chat (only while open), Voice (Listen now, Stop listening, Wake word), Settings |

What it shows, from lite-chat's `ai ...` messages:

| State | Look |
|---|---|
| disabled, warming | muted dots at 45% |
| idle | one still frame of faint dots, then no frames at all |
| listening, conversation, speaking | the audio look: the dots follow `ai level` |
| processing | three hopping dots, or the glyph of the running tool (`ai step`) |
| error | the error color for two seconds, then idle |
| the assistant asks (`ai asks 1`) | an accent ring that breathes (still under reduced motion) |

Pressed, it shrinks a little and sinks one pixel. lite-chat has no voice yet: a
listen request opens the chat, says so, and turns the button red for two
seconds. lite-settings sets the plate, effect, what the dots react to and the
roundness under Appearance, Assistant, with a live preview.

With intellihide on, the dock slides away 0.7 s after a window starts to cover it,
and comes back when the pointer touches the bottom edge. It slides by its layer
margin, so sway moves the picture and nothing is repainted. Hidden, it is a
transparent strip along the bottom edge that catches the pointer.

- Messages: `reload` (settings or installed apps changed); `ai ...` from
  lite-chat ([messages.md](messages.md)). Sends `ai sync` to lite-chat at start and
  the button's commands (`show`, `new`, `listen single`, ...).
- Reads: `settings.conf` (`dock`, `intellihide`, `dock_size`, `pinned`), desktop
  entries, sway's window list and events.
- Writes: `settings.conf` (pins), then sends `reload` to the others.

## lite-launcher

A full-screen panel: a search field and the grid of installed apps (from desktop
entries, Flatpak exports included).

| Input | Action |
|---|---|
| typing | filters by name |
| arrows | move the selection |
| Enter | opens the selected app |
| Esc, click outside | closes |
| right click on an app | pin to the dock or unpin |

```sh
lite-launcher [open|close|toggle]
```

The sway config binds Super (on release) and Super+D to `lite-launcher toggle`.

## lite-quick

The quick panel under the status button:

- Wi-Fi card: network name and signal.
- Volume slider; the speaker icon mutes. Changes go through `amixer`, at most one
  every 80 ms while dragging.
- Brightness slider, only when there is a backlight to drive (none with simpledrm).
- Battery, only when one is in use.
- A gear button that opens lite-settings.

```sh
lite-quick [open|close|toggle]
```

Needs `amixer` (alsa-utils) and, for brightness, the udev rule of lite-session.

## lite-power

The power menu under the power button: Lock, Suspend, Log out, Restart, Shut down.

- Lock runs swaylock.
- Suspend locks first, then suspends.
- Log out ends sway (`swaymsg exit`), so the login screen comes back.
- Restart, Shut down and Suspend run `doas -n <prefix>/sbin/lite-powerctl`; the
  doas rule of lite-session allows exactly that script without a password.

```sh
lite-power [open|close|toggle]
```

## lite-settings

The settings panel:

- Dock: show it, intellihide, icon size (small, medium, large).
- Background: Night, Dawn, Forest.
- Appearance: the icon set (Slot-Beauty, Infinity, FrostedGlass, each shown
  with a few of its glyphs) and accent-tinted icons. These are theme keys
  (`icons.set`, `icons.tint`, [icons.md](icons.md)), written to the user's
  theme: every running app follows.
- Apps in the dock: every installed app; click to pin or unpin.
- Remote > Tailscale: LiteAura's Tailscale setup assistant on a page of its own
  (below).
- Assistant: the row under the AI button's look opens LiteAura's Settings >
  Assistant on a page of its own: AI on or off, name, saved setups, the model
  for summaries, thinking, Ollama or an OpenAI-compatible endpoint, the local
  model ([ai.md](ai.md)).
- The body scrolls under the header when it does not fit.
- The palette button in the header opens the theme editor (lite-theme).

Every other change is saved at once to `settings.conf` and announced with
`reload` to the dock, the background and the settings itself.

```sh
lite-settings [open|close|toggle]
lite-settings tailscale [PORT[:HTTPS_PORT][/PATH]]   # the Tailscale page
lite-settings --tailscale-daemon                     # the private Tailscale's supervisor
lite-settings assistant                              # the Assistant page
lite-settings --ollama-daemon                        # the supervisor of the Ollama Lite downloaded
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
  tailnet admin's approval link show as a QR code with Open link (xdg-open; the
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


The theme editor (see [theming.md](theming.md)). A panel like lite-settings:

- **Themes:** every theme with a small preview of the desktop drawn in its
  colors; a click applies it as it is (your changes are dropped). Themes you saved
  show a delete button on hover. The field at the bottom saves the current look,
  your changes included, as a new theme.
- **One page per section of keys**, in the order the apps register them: Colors,
  Style, Controls, Bar, Dock, Launcher, Panels, Power menu, Chat. Each key is a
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
a floating window; dragging its header moves the window. How a turn works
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
  a Thinking fold; each tool call shows as a card (app, what it did, the main
  fields of the result, a button that opens the app). Identical calls in a row
  fold into one card with ×N.
- Approval, question, plan and choice cards wait for an answer; typing while it
  works steers the next step. Stop (the Send button turns into it, or Escape)
  keeps what was written, marked Stopped.
- Header: settings, new chat, thinking on or off, history, detach or dock,
  close. History lists the chats (title, last message, time); a click shows one,
  Continue opens it, the bin deletes it after a confirmation.
- Composer: grows to six lines; Enter sends, Shift+Enter starts a new line,
  Ctrl+V pastes, Ctrl+N starts a new chat, Page Up and Down scroll. Under it the
  model name opens the service's model list, and a gauge shows how full the
  model's context window is.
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

It keeps lite-dock's AI button up to date: panel open or not, working, the tool
it runs, a card waiting while closed, thinking on, off or unsupported, the
assistant's name ([messages.md](messages.md)). Voice is not there yet: `listen`
says voice is unavailable and `wake-word` is ignored.

Requests go through `curl`, so the binary has no TLS stack. The API key is passed
in a private header file, never on a command line. Files: see
[configuration.md](configuration.md) and [chat.md](chat.md#files).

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

- Places sidebar (a rail until opened), crumbs, list and gallery views, type
  filter, search, sorting; selection by click, Ctrl, Shift and rubber band;
  context menu; copy, cut and paste, rename, new folder, Trash, compress and
  extract, properties, quick look; drag onto a folder or a place to move.
- Files open in the app their type belongs to (desktop entries and
  `mimeapps.list`, then `xdg-open`), else in the quick look.
- Thumbnails are made in a worker thread for the items on screen only and kept
  in `~/.cache/lite/thumbnails`.
- At 700 px and under the places and the folder are a pane stack.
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

- Side (views, folders, feeds with unread counts), article list, reader; at
  700 px and under the three are a pane stack.
- The reader draws the article with `lite_ui::richtext`: headings, lists,
  quotes, code, links, pictures decoded in a worker and cached on disk.
- Add a feed by address or site, feed settings, folders, mark read and starred,
  search, OPML import and export with the file chooser.
- Feeds refresh on worker threads on their schedule (ETag and Last-Modified);
  nothing else runs while idle. Audio episodes play in Music's player
  (`lite-music --player`), videos in the system's player.

```sh
lite-feeds                # the window
lite-feeds open ID        # with an article open
lite-feeds --widgets      # the Headlines widget
lite-feeds --mcp          # the MCP server: feeds_items, feeds_read, feeds_subscribe, ...
```

- Messages: `show`, `open <id>`, `refresh`, `download <id>`, `debug …` (tests).

Files: `~/.local/share/lite/feeds/feeds.db` and `settings.json`,
`~/.cache/lite/feeds/images`, `~/Podcasts`.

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

## lite-photos

The photo and video library, ported from LiteAura's Photos plugin
([apps/photos/README.md](../apps/photos/README.md)): the same core
(`lite-photos-core`: the index, EXIF, albums, places, trash, rotation) and
store, made synchronous, plus a non-destructive editor recipe in place of the
Image editor. The viewer's picture is lite-ui's `imageview` control, the
editor's dials `dial`.

- Timeline by day, month or year, Recent, Favourites, Videos, Albums, Places
  and Trash; search over names, folders, cameras, places, albums and dates;
  selection with favourite, album, rotate, copy, trash; import with the file
  chooser.
- An indexer thread at idle priority (nice 19, idle I/O), incremental, paced,
  following the folders with inotify; nothing runs while the library is still.
- Viewer with zoom and pan, next and previous, the info panel, slideshow;
  editor with the eight dials, turns, flips and crop, kept as a recipe per
  photo, Save a copy renders a new file.
- Thumbnails from the cache Files keeps (`~/.cache/lite/thumbnails`), JPEGs
  decoded at a DCT scale, only what is on screen; bounded LRU memory.
- At 700 px and under the rail shows icons, the tools fold into More, the info
  panel is a bottom sheet.

```sh
lite-photos               # the window
lite-photos --widgets     # the Photo frame widget
lite-photos --mcp         # the MCP server: photos_search, photos_show, ...
```

- Messages: `show`, `open <id>`, `view <json>` (from `photos_show`),
  `refresh`, `scan`, `debug …` (tests).

Files: `~/.local/share/lite/photos/photos.db` (index, albums, places, edit
recipes, settings) and `settings.json` (the timeline's size).

## lite-reader

The e-book reader, ported from LiteAura's Reader plugin
([apps/reader/README.md](../apps/reader/README.md)): the same core
(`lite-reader-core`: EPUB, TXT, Markdown and CBZ books, the CSS subset, PDF
reflow through PdfCraft, the library scan, search, the SQLite store, free
book discovery) and translations. Chapters become `lite_ui::richtext`
documents with the book's styles.

- Library with covers (decoded in a worker, cached on disk), filters, search,
  sort, import with the file chooser, card menu.
- Paginated (one or two columns) or scrolling reading; themes (auto, light,
  sepia, dark), font, size, line spacing, margins, justified text, publisher
  styles; contents, bookmarks, highlights with notes and export, search in
  the book, footnotes in a card, links, pictures.
- Only the current chapter and its neighbours are laid out, on a worker
  thread; a page turn paints in about 2 ms on the laptop.
- At 700 px and under the panel covers the book (pane stack).

```sh
lite-reader [FILE]        # the window (a running one opens the file)
lite-reader --widgets     # the Reading widget
lite-reader --mcp         # the MCP server: reader_library, reader_open, reader_read, ...
```

- Messages: `show`, `open <id> [chapter:offset]`, `open <path>`,
  `path <file>`, `refresh`, `debug …` (tests).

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

- Home (chips, hero, shelves), Library (albums, artists, songs, genres,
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
