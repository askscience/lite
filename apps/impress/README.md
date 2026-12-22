# lite-impress

Presentations: opens and saves OpenDocument (`.odp`) and PowerPoint (`.pptx`)
decks, presents full screen, exports PDF.

Ported from LiteAura's `impress` plugin: see PORTING.md.

```sh
lite-impress                 # the window (Presentations menu: recent files)
lite-impress FILE            # with this file (a running window opens it)
lite-impress --widgets       # the Recent presentations widget process
lite-impress --mcp           # the MCP server
```

## The window

- **Stage**: the slide, typed on directly (`lite_ui::boxtext`): title, lists,
  columns, quote, free text, table cells. Text shrinks to its box as in the
  exported file.
- **Objects** (`lite_ui::objects`): pictures, text boxes, tables, rectangles,
  ellipses, lines and arrows, moved and sized by their handles with guides to
  the slide's edges and middle and to other objects; order, behind the text,
  colors from the theme, alternative text.
- **Slides**: thumbnails down the side, on top when narrow; drag to reorder,
  right click for the menu.
- **Layouts** title, section, content, two columns, quote, blank; five themes;
  a picture on the left, the right or the whole slide; transitions (fade,
  slide, push, zoom) and lists revealed point by point.
- **Notes** under the stage.
- **Present** (F5, Shift+F5 from this slide): full screen, arrows, Space, click
  or wheel, Escape ends. Transitions follow the theme's animation speed.
- **Print** (Ctrl+P, with lite-scanprint installed): a page a slide.
- **Keys**: Ctrl+S, Shift+S, O, N, M (new slide), D (duplicate), Z, Y, C, X, V,
  arrows move an object by 1 or, with Shift, 10; Tab goes to the next object.

## What a save keeps

A deck made here comes back the same from `.odp` and `.pptx`: layout, objects,
notes, transitions, lists point by point. Text the chosen layout does not show
(a list on a slide turned into a title) stays in the `.odp`, in a part of its own
(`lite/deck.json`); `.pptx` has no place for it, so a save asks first. A deck made by another program is read as closely as the
slide model allows, and its design (master slides, exact places, fonts) is lost
when it is written: the window says so and offers a copy before the first save
over the file. Saves are atomic, with versions and recovery copies as in
[lite-word](../word/README.md#what-a-save-keeps).

## Not here

The picture generator, dragging files into the window, letter spacing.

## Data

`~/.local/share/lite/impress/`: `recent.json`, `versions/`, `recovery/`.

## MCP server

`slide_create`, `slide_read`, `slide_edit` and 9 more:
[docs/mcp.md](../../docs/mcp.md).
