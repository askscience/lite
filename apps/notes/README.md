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
