# lite-files

File browser: browse, search, preview, manage and share the files of your home folder and drives.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-files              # the window, in the home folder
lite-files ~/Pictures   # the window there (a running one goes there)
lite-files --widgets    # the desktop widgets process
lite-files --mcp        # the MCP server
lite-files --share-daemon   # keeps share links reachable (the session starts it)
```

## Use

The window is one of the sober ones: neutral greys and the accent, no colour taken
from what it shows (docs/lite-ui.md, "The look of an app").

- **Places**, at the side: Home, Recent, the classic folders (the desktop, the public
  folder and the templates once something is in them) and the Trash, folders pinned to
  the sidebar (rename, remove; a missing one is greyed) and the drives
  (USB sticks, disks) with Open and Eject. Under them how much is free on the disk of
  the folder on screen. "Show place names" under More folds them into a rail of icons;
  the choice is kept. Drives come and
  go as they are plugged (inotify on `/dev` and the media folders); opening an
  unmounted drive mounts it through udisks2, and "Open drives automatically"
  is in the More menu.
- **Top**: Back while there is somewhere to go back to, search, the grid or list
  switch, and More: forward, new folder, paste, select, view, sort by, the type filter
  (all, photos, videos, documents), hidden files, the names of the places, the preview
  at the side, what the folder itself has (copy path, pin, properties), drives,
  sharing, empty the Trash. A scrolled folder is named there.
- **Path**: in a folder that is none of the places its path stands over it; each crumb
  opens its folder (the parents that do not fit fold into "…"), the last one the folder
  menu: parents, new folder, copy path, pin, hidden files, properties.
- **List**: name, size (items for a folder) and modified columns, sorted by any
  of them (a click on the heading, or Sort by), folders first, natural order.
- **Grid**: cells of one size, as many in a row as fit, with the picture, a video's
  frame, a PDF's first page or a glyph over the name (two lines at the most). In the
  same order as the list; in the order of the last change, and in Recent, the files
  stand under the day (or the month) they changed.
- **Selection** (how many and how big shows at the foot once there are two): click, Ctrl+click, Shift+click, a rubber band from empty
  space (Ctrl adds to the selection), Select mode for touch, Ctrl+A.
- **Commands** (context menu, keyboard, menus): open, open with and always
  open with (the apps for the file's type, [default apps](../../docs/default-apps.md)), preview,
  show in folder (search and Recent), copy, cut, paste (never overwrites:
  "name (copy)", "name (copy 2)"), new folder, rename, move to the Trash
  (deleted for good in the Trash and on drives), restore, empty the Trash,
  compress (zip, tar.gz, tar), extract here, show an archive's contents, pin
  to the sidebar, properties (type, size with a folder's total counted in the
  background, location, link target, modified, permissions, the app that
  opens it, free space).
- **Drag** inside the window: drop on a folder or a place to move, hold Ctrl
  to copy, drop on the Trash to delete.
- **Preview**, one card in two places: over the window (Space, Preview: the
  quick look; the arrows step through the folder) and in a column at the side
  (Preview under More, from 760 px), following the selection. The head has the icon,
  the name, a line of facts and buttons; what the file is decides the rest:
  - *video*: plays by itself, without sound until the sound button is pressed;
    play, seek bar, volume (P and M). Without ffmpeg it says so and offers Open.
  - *sound*: cover, title, artist, waveform to seek in; plays when asked.
  - *picture*: fitted; the wheel or + and - zoom, a double click toggles, a drag
    moves; GIFs move.
  - *PDF*: pages with the wheel, Page Up and Page Down; Ctrl and the wheel zoom.
  - *text and code* highlighted, *Markdown*, *DOCX* and *ODT* as text.
  - *archive*: browsed folder by folder, with Extract; *folder*: what is in it and
    its size; *font*: samples; anything else: its icon and Open.
- **Search** in the folder and below it (from two letters, 250 ms after the
  last key), up to 200 results.
- **Keyboard**: arrows (the grid moves by rows on screen), Home, End, Page Up,
  Page Down, Enter, Space, F2, Delete, Escape, Alt+Left/Right/Up, Ctrl+C/X/V,
  Ctrl+Shift+N, Ctrl+F or Ctrl+L, Ctrl+H (hidden files), Ctrl+D (pin),
  Ctrl+1 and Ctrl+2 (list, grid), Ctrl+R (reload); typing the first letters of
  a name jumps to it.
- The folder on screen follows changes made elsewhere (inotify, 150 ms debounce).

Touch: a tap is a click, a finger held still is a right click, a finger moved up or down scrolls, moved sideways it drags.

### Share links

"Share link…" in the context menu (one file or folder) makes a public
download link, as in LiteAura: expiry (1 day, 7 days, 30 days, never), a
download limit, an optional password, the sender's name and a message, and
end-to-end encryption (on by default). The upload shows its progress; the
dialog can be closed meanwhile and the link then goes to the clipboard. More,
Shared links lists the live links with their downloads, Copy and Revoke. More,
File sharing turns it on or off and picks how recipients reach the links:

- **Tailscale Funnel**: `https://<machine>.ts.net:8443/`, on the Tailscale
  that Settings › Remote › Tailscale set up (the machine's own or Lite's
  private copy, through lite-tailscale). Files only reads the tailnet and turns
  the Funnel on or off; when Tailscale is not ready the dialog says so, offers
  "Set up Tailscale" (that Settings page) and Funnel cannot be picked.
- **My own public URL**: a reverse proxy the user already has, forwarding to
  the local share gate whose address the dialog shows.

The links are served by [Gokapi](https://github.com/Forceu/Gokapi) (AGPL-3),
run as a separate program and never linked. On first use the dialog offers to
download the pinned release (Gokapi 2.2.4 and gokapi-cli 1.1.3 from GitHub);
both archives are checked against their SHA-256 before anything is written.
`GOKAPI_BIN` and `GOKAPI_CLI_BIN` point at other binaries,
`LITE_GOKAPI_RELEASE_URL` at another release mirror.

Gokapi binds `127.0.0.1` only. In front of it the share gate passes only the
download pages and their assets; Gokapi's admin pages and API stay private.
The gate and Gokapi belong to the share daemon, so links keep working when the
window is closed:

- The session starts `lite-files --share-daemon` (docs/session.md); it quits
  at once when sharing is off. Files starts it too when it needs the server.
- The daemon holds the gate's port, two sleeping threads and nothing else
  (about 0.5 MB of its own memory, no wakeups). Gokapi starts on the first
  request for a link or when the window needs it, and stops after 10 minutes
  without use (`LITE_SHARE_IDLE_SECS`) and with no download going on.
- The trade-off: the first visitor after a quiet spell waits for Gokapi to
  start (0.1 s on the laptop, more on the netbook), and Gokapi deletes
  expired files only while it runs; an expired link is still refused when
  opened.
- Messages on `$XDG_RUNTIME_DIR/lite/lite-files-share.sock`: `wake` (start
  Gokapi now), `restart` (stop it, the next request starts it with a new
  config), `quit`. Its state is in `lite-files-share.json` next to it.

Gokapi refuses uploads when the disk holding its data is short of space
("not enough space on server").

### Narrow windows

The window opens at 1000 x 660 px and can be made as small as 320 x 360 px. At
640 px and under the panes are a stack: the folder is on top, its Back button
(or Escape) slides it off to show the places; everywhere but in the home its path
stands over it. The list drops its Modified column. The share dialogs fill
the width, put their paired fields one under the other when narrow, and scroll
when the window is short.

### Widgets

One widget, Recent (LiteAura's `recent`), in three sizes: 2 x 2 (the latest
files, one row each with the thumbnail or glyph and the folder), 4 x 2 (a strip
of square thumbnails with the names) and 4 x 4 (the folders of those files as
chips, then the files with folder and time). Every size ends with the free
space on the home's disk and a meter, red under 10 % free. A file opens in its
app (in the window's quick look when no app takes it), a folder or the head
opens the window. `lite-files --widgets` reads the list again on `refresh`
(sent by the window and the MCP server after a change) and every two minutes;
it shares the thumbnail cache with the window.

### How the preview works

`src/look/`: `mod.rs` is the state, `load.rs` reads, `paint.rs` draws with
lite-ui's `preview`, `transport`, `imageview`, `code`, `richtext`, `waveform` and
`fontsample`.

- One reader thread with one slot: a newer request replaces the one waiting and
  the one running gives up at its next step (a helper program is stopped). While
  an arrow is held nothing is read; the file stayed on for 90 ms is (180 ms for
  a video or a sound). The thumbnail, at any size, or the icon shows meanwhile.
- Videos play with lite-video, sounds with lite-audio; both are freed when the
  selection moves, the preview closes, or the window is not seen for two seconds
  (no frame callback came), and go on where they were when it is seen again.
- A PDF page is drawn by `lite-pdf --page`, or poppler's `pdftoppm`: the
  renderer's code and memory stay out of the file manager.
- Zoomed pictures are decoded again, finer, 200 ms after the last step.
- `lite-files "debug preview state"` prints what it does on stderr (tests).

### Thumbnails

Made in a worker thread, only for the items on screen (the queue is replaced as
the view scrolls). JPEGs are decoded at a reduced DCT scale with their EXIF
orientation, pictures over 50 megapixels are skipped, video frames come from
ffmpeg and PDF pages from `pdftoppm` when installed. Each is stored once at
256, 384 or 1024 px in `~/.cache/lite/thumbnails` (JPEG, PNG when
transparent), named after the file's path, size and time, so a changed file
gets a new one; the window keeps 10 MB of them in memory.

## Files and settings

- `~/.local/share/lite/files/settings.json`: view, hidden files, sort, names of the places.
- `~/.local/share/lite/files/files.db`: the folders pinned to the sidebar and
  the share links made (`file_shares`).
- `~/.local/share/lite/gokapi/` (`LITE_GOKAPI_DIR`): the Gokapi binaries
  (`bin/`), its config, database and uploaded copies, `lite.json` (port, API
  key, public URL, mode), `gokapi.log`.
- `~/.Trash`: the Trash (LiteAura's); Restore puts an item back in the home.
- `~/.cache/lite/thumbnails`: thumbnails.

## Messages

Single instance on the bus name `lite-files`: `open <path>` shows a folder, or
a file selected in its folder (home-relative, `~/…` or absolute), `look <path>`
also opens the quick look on it, `refresh` lists the folder, the pinned folders
and the drives again. `debug …` messages drive the window for the screenshot
tests (see `Files::debug` in `src/input.rs`).

## MCP

`lite-files --mcp` serves the home folder to AI clients over MCP (stdio, see
docs/mcp.md): `file_list`, `file_read`, `file_write`, `file_mkdir`,
`file_move`, `file_copy`, `file_delete`, `file_restore`, `file_search`,
`file_info`, `file_compress`, `file_extract`, `file_archive_contents`,
`file_bookmarks`. Write, move, copy, delete and bookmarks are marked
destructive. After a change the window and the widgets get `refresh`.

## Needs

Installed with it: fonts and `lite-icons`. Optional ([packaging/packages.toml](../../packaging/packages.toml)): `xdg-open`, `pdftoppm` (poppler: PDF pictures when `lite-pdf` is not there) and `ffmpeg` (video frames, previews and facts).

At run time, where present: `lite-pdf` (PDF pages), udisks2 and `lsblk` (drives), `lite-tailscale` (Tailscale Funnel links). Gokapi is downloaded on first use of share links.

## Build

```sh
cargo build --release -p lite-files
cargo test -p lite-files -p lite-files-core
scripts/package.sh lite-files
```

See [docs/apps.md](../../docs/apps.md#lite-files). Ported from LiteAura's `files` plugin: see [PORTING.md](PORTING.md). Licensed under GPL-3.0, like LiteAura.
