# lite-files

File browser: browse, preview and manage your home folders

Ported from LiteAura's `files` plugin: see PORTING.md.

```sh
lite-files              # the window, in the home folder
lite-files ~/Pictures   # the window there (a running one goes there)
lite-files --widgets    # the desktop widgets process
lite-files --mcp        # the MCP server
```

## The window

- **Places**: Home, Recent and Trash, the classic folders, folders pinned to
  the sidebar (rename, remove; a missing one is greyed) and the drives
  (USB sticks, disks) with Open and Eject. The sidebar is a rail of icons
  until opened with the arrow at its foot; the choice is kept. Drives come and
  go as they are plugged (inotify on `/dev` and the media folders); opening an
  unmounted drive mounts it through udisks2, and "Open drives automatically"
  is in the More menu.
- **Header**: back and forward, the path as crumbs (the parents that do not fit
  fold into "…", the last one opens the folder menu: parents, new folder, copy
  path, pin, hidden files, properties), the type filter (all, photos, videos,
  documents), search, the grid or list switch with its view menu, More.
- **List**: name, size (items for a folder) and modified columns, sorted by any
  of them (a click on the heading, or Sort by), folders first, natural order.
- **Grid** (LiteAura's gallery): subfolders as a strip of big folders, then the
  files grouped by the day (or the month) they changed. A group of mostly
  pictures is a justified gallery where every picture keeps its shape; a group
  of mostly documents shows each one under its page (PDF first pages) or glyph.
- **Selection**: click, Ctrl+click, Shift+click, a rubber band from empty
  space (Ctrl adds to the selection), Select mode for touch, Ctrl+A.
- **Commands** (context menu, keyboard, menus): open, open with (the desktop
  entries for the file's type, defaults from `mimeapps.list` first), preview,
  show in folder (search and Recent), copy, cut, paste (never overwrites:
  "name (copy)", "name (copy 2)"), new folder, rename, move to the Trash
  (deleted for good in the Trash and on drives), restore, empty the Trash,
  compress (zip, tar.gz, tar), extract here, show an archive's contents, pin
  to the sidebar, properties (type, size with a folder's total counted in the
  background, location, link target, modified, permissions, the app that
  opens it, free space).
- **Drag** inside the window: drop on a folder or a place to move, hold Ctrl
  to copy, drop on the Trash to delete.
- **Quick look** (Space, Preview): pictures fitted to the window, PDF first
  pages, video frames, text (the first 64 KB), archives browsed folder by
  folder with Extract; Left and Right step through the files.
- **Search** in the folder and below it (from two letters, 250 ms after the
  last key), up to 200 results.
- **Keyboard**: arrows (the grid moves by rows on screen), Home, End, Page Up,
  Page Down, Enter, Space, F2, Delete, Escape, Alt+Left/Right/Up, Ctrl+C/X/V,
  Ctrl+Shift+N, Ctrl+F or Ctrl+L, Ctrl+H (hidden files), Ctrl+D (pin),
  Ctrl+1 and Ctrl+2 (list, grid), Ctrl+R (reload); typing the first letters of
  a name jumps to it.
- The folder on screen follows changes made elsewhere (inotify, 150 ms debounce).

## Narrow windows

The window opens at 980 x 600 px and can be made as small as 320 x 360 px. At
700 px and under the panes are a stack: the folder is on top, its Back button
(or Escape) slides it off to show the places; the header shows the folder's
name (a tap opens the folder menu with the parents), search folds into an
icon, and the filter and the view switch move into the More menu. The list
drops its Modified column, the gallery uses smaller boxes.

## Thumbnails

Made in a worker thread, only for the items on screen (the queue is replaced as
the view scrolls). JPEGs are decoded at a reduced DCT scale with their EXIF
orientation, pictures over 50 megapixels are skipped, video frames come from
ffmpeg and PDF pages from `pdftoppm` when installed. Each is stored once at
256, 384 or 1024 px in `~/.cache/lite/thumbnails` (JPEG, PNG when
transparent), named after the file's path, size and time, so a changed file
gets a new one; the window keeps 10 MB of them in memory. Picture sizes for
the gallery are read from the file headers in the same worker, 200 at a time.

## Widgets

One widget, Recent (LiteAura's `recent`), in three sizes: 2 x 2 (the latest
files, one row each with the thumbnail or glyph and the folder), 4 x 2 (a strip
of square thumbnails with the names) and 4 x 4 (the folders of those files as
chips, then the files with folder and time). Every size ends with the free
space on the home's disk and a meter, red under 10 % free. A file opens in its
app (in the window's quick look when no app takes it), a folder or the head
opens the window. `lite-files --widgets` reads the list again on `refresh`
(sent by the window and the MCP server after a change) and every two minutes;
it shares the thumbnail cache with the window.

## Messages

Single instance on the bus name `lite-files`: `open <path>` shows a folder, or
a file selected in its folder (home-relative, `~/…` or absolute), `look <path>`
also opens the quick look on it, `refresh` lists the folder, the pinned folders
and the drives again. `debug …` messages drive the window for the screenshot
tests (see `Files::debug` in `src/input.rs`).

## MCP server

`lite-files --mcp` serves the home folder to AI clients over MCP (stdio, see
docs/mcp.md): `file_list`, `file_read`, `file_write`, `file_mkdir`,
`file_move`, `file_copy`, `file_delete`, `file_restore`, `file_search`,
`file_info`, `file_compress`, `file_extract`, `file_archive_contents`,
`file_bookmarks`. Write, move, copy, delete and bookmarks are marked
destructive. After a change the window and the widgets get `refresh`.

## Files

- `~/.local/share/lite/files/settings.json`: view, hidden files, sort, places rail.
- `~/.local/share/lite/files/files.db`: the folders pinned to the sidebar.
- `~/.Trash`: the Trash (LiteAura's); Restore puts an item back in the home.
- `~/.cache/lite/thumbnails`: thumbnails.
