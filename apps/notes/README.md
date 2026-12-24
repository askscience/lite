# lite-notes

Notes: markdown notes with checklists, tags, pictures and full-text search

Ported from LiteAura's `notes` plugin: see PORTING.md.

## The window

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

## Files

Import (under More) opens lite-ui's file chooser on `~/Documents`: one or more `.md` or
`.txt` files (2 MB at most each) become notes, and the last one opens. Save as Markdown
(under More, or in a row's right-click menu) saves the note as `<title>.md` through the
same chooser, asking before it replaces a file.

## MCP server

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
