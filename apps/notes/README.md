# lite-notes

Notes: Markdown notes with checklists, tags, colours and full-text search.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-notes              # the window (a running one takes the command)
lite-notes new          # with a new note
lite-notes open ID      # with that note open
lite-notes --widgets    # the desktop widgets process
lite-notes --mcp        # the MCP server
```

## Use

The look of every app (`docs/lite-ui.md`, "The look of an app"): the notes in the
column at the side, each with a bar of its colour, and the open note as a page that
wears that colour. A note opens to be read, rendered; a press on its text writes at
that place and Escape goes back. Under More: Write (every note then opens in its
source, with the formatting row over it, and Read goes back), archive, export, delete,
the views with their counts, the tags, the search and Import. A view other than the
notes shows as a tag over the rows; its cross goes back. The search has its field in
the column from eight notes on, and always while it is used (Ctrl+F, or just type).
A page of 860 px and more shows the rendered note beside the source.

Up to 640 px wide the list and the open note are a pane stack: opening a note slides it
in from the right, and Back in the top (or Escape) slides it out again. The window can
be made as small as 360 x 420 px.

- **Views**: Notes, Pinned, Archive and Trash. Pin and colour are in the top; the rest of a note's actions (write or read, archive, save as Markdown, copy as Markdown, delete; restore or delete for good in the Trash) are under More. Right click on a row for its menu.
- **Markdown**: headings, bold, italic, struck, links, lists, checklists, quotes, code, tables. Pictures are not shown: an image appears as its description after a ▣.
- **Keyboard**: Ctrl+N new note, Ctrl+F search (typing outside the editors searches too), Ctrl+S save now (notes also save on their own), Up/Down step through the rows, Enter writes, Escape goes back. In the text: Ctrl+B bold, Ctrl+I italic, Ctrl+K link, Ctrl+Shift+X strike, Ctrl+Enter checklist item, Tab and Shift+Tab indent, Enter continues a list.
- Touch: a tap is a click, a finger held still is a right click, a finger moved up or down scrolls, moved sideways it drags.

### Widgets

Note (one note on its colour, its checklist boxes tick in place) and Recent notes (the latest, pinned first), each 2 x 2, 4 x 2 and 4 x 4.

### Import and export

Import (under More) opens lite-ui's file chooser on `~/Documents`: one or more `.md` or
`.txt` files (2 MB at most each) become notes, and the last one opens. Save as Markdown
(under More, or in a row's right-click menu) saves the note as `<title>.md` through the
same chooser, asking before it replaces a file.

## Files and settings

`~/.local/share/lite/notes/notes.db` (the notes) and `settings.json` (whether notes open to be read or written); the pinned tags are in `~/.config/lite/pins/`.

## Messages

`show`, `new`, `open <id>`, `refresh`, `pins` (read the pinned tags again).

## MCP

`lite-notes --mcp` serves the Notes tools to AI clients over MCP on stdin and
stdout, without a window (see `docs/mcp.md`). They are LiteAura's agent tools,
with the same names, parameters and results, on the window's database; after a
change the window and the widgets read it again (`refresh`).

- `notes_create`: a new note (body, title, tags, pinned, color).
- `notes_list`: notes of a view (notes, pinned, archive, trash, all), a tag.
- `notes_search`: full-text search, with the passage that matched.
- `notes_read`: one note in full.
- `notes_update`: replace, append to or prepend to the body; title, color.
- `notes_check`: tick or untick a checklist item (text or number).
- `notes_tag`: add or remove tags.
- `notes_pinned_tags`: the tags the user keeps pinned over the list.
- `notes_pin`, `notes_archive`: pin or archive, or undo.
- `notes_delete`: to the trash; for good with `permanent` and `confirm` (destructive).
- `notes_restore`: out of the trash.
- `notes_empty_trash`: delete the trash for good, needs `confirm` (destructive).
- `notes_tags`: tags in use with their counts.
- `notes_export`: save a note as `.md` in the home (default `Documents`).
- `notes_import`: a note from a home `.md` or `.txt` file.

The instructions the server gives the model are in `mcp/instructions.md`.

## Needs

Installed with it: fonts and `lite-icons`. Optional ([packaging/packages.toml](../../packaging/packages.toml)): `xdg-open` (links).

## Build

```sh
cargo build --release -p lite-notes
cargo test -p lite-notes -p lite-notes-core
scripts/package.sh lite-notes
```

See [docs/apps.md](../../docs/apps.md#lite-notes). Ported from LiteAura's `notes` plugin: see [PORTING.md](PORTING.md). Licensed under GPL-3.0, like LiteAura.
