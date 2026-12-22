# lite-notes

Notes: markdown notes with checklists, tags, pictures and full-text search

Ported from LiteAura's `notes` plugin: see PORTING.md.

## Narrow windows

The window can be made as small as 360 x 420 px (in sway: Super and the right
button drag). It follows LiteAura's rules for narrow windows, from lite-ui:

- Up to 700 px wide the list and the open note are a pane stack: the list fills
  the window, opening a note slides it in from the right, and the Back button at
  the start of the note's bar (or Escape) slides it out again. The sidebar stays
  a drawer over the list (the menu button), as it is under 900 px.
- The toolbars are compact: New note shows its icon alone, Write | Read shows
  two icons, the save status steps back, and the note's actions and the
  formatting row fold what does not fit into a "More" (⋯) menu at their end.

Wider than 700 px the window keeps its side by side layout.

## Files

Import (the upload button in the header, as LiteAura's list bar) opens
lite-ui's file chooser on `~/Documents`: one or more `.md` or `.txt` files
(2 MB at most each) become notes, and the last one opens. Export as Markdown
(the note's Export menu, or a row's right-click menu) saves the note as
`<title>.md` through the same chooser, asking before it replaces a file.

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
