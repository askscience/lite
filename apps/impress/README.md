# lite-impress

Presentations: opens and saves OpenDocument (`.odp`) and PowerPoint (`.pptx`)
decks, presents full screen, exports PDF.
Ported from LiteAura's `impress` plugin: see [PORTING.md](PORTING.md).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-impress                 # the window, on the recent files
lite-impress FILE            # with this file (a running window opens it)
lite-impress new             # with a new presentation
lite-impress --widgets       # the Recent presentations widget process
lite-impress --mcp           # the MCP server
```

## Use

- **Start page** (`lite_office::start`): the recent files as cards with a picture of
  their first page, Open and New. The window opens on it, and its tab stays beside
  the document's; a file asked for on the command line opens at once.
- **Stage**: the slide, typed on directly (`lite_ui::boxtext`): title, lists,
  columns, quote, free text, table cells. Text shrinks to its box as in the
  exported file. Pictures are read and scaled away from the window, photos at a fraction
  of their size, and show as soon as they are ready.
- **Objects** (`lite_ui::objects`): pictures, text boxes, tables, rectangles,
  ellipses, lines and arrows, moved and sized by their handles with guides to
  the slide's edges and middle and to other objects; order, behind the text,
  colors from the theme, alternative text.
- **Slides**: thumbnails down the side, on top when narrow; drag to reorder,
  right click for the menu.
- **Layouts** title, section, content, two columns, quote, blank; five themes;
  a picture on the left, the right or the whole slide; transitions (fade,
  slide, push, zoom) and lists revealed point by point.
- **Decks of other programs** open with their own design: masters, layouts,
  theme colors, rich text, tables, charts, diagrams, groups, bent text, films
  (their picture). A bar for text looks, bullets, numbers, levels, rows and
  columns shows while one of their objects is chosen; the layout menu lists the
  layouts of the file.
- **Notes** under the stage.
- **Present** (F5, Shift+F5 from this slide): full screen, arrows, Space, click
  or wheel, Escape ends. Transitions follow the theme's animation speed.
- **Print** (Ctrl+P, with lite-scanprint installed): a page a slide.
- **Keys**: Ctrl with S (Shift+S: save as), O, N, M (new slide), D (duplicate),
  Z, Y, C, X, V, B, I, U (on the chosen object), P, W or Q (close). Arrows move
  the chosen object by 1 or, with Shift, 10; with none chosen they change slide
  (also Page Up and Down, Home, End). Tab goes to the next object, Enter or F2
  writes in it, Delete removes the object or, with none chosen, the slide.

- **Drag and drop**: pictures go on the slide where they are let go, a deck
  opens.
- **Touch**: a tap is a click, a finger held still and lifted is a right click, a
  swipe up or down scrolls, a sideways drag (or holding before moving) drags. There
  is no pinch yet ([lite-ui](../../docs/lite-ui.md#touch-screens)).

### What a save keeps

Everything, for a deck made here and for one of another program.

- **Made here**: layout, objects, notes, transitions and lists point by point
  come back the same from `.odp` and `.pptx`. Text the chosen layout does not
  show (a list on a slide turned into a title) is kept too, in a part of its
  own.
- **Made elsewhere** (`src/foreign`): the file that was opened stays, and only
  the XML of what was edited changes in it. Animations, macros, embedded
  objects, unknown elements and parts go through untouched; a deck nobody edited
  is written back byte for byte. New slides stand on the file's own layouts. The
  result is read back and compared before it replaces anything.
- **In the other format** (`foreign::convert`): a deck of another program saved
  as `.odp` from `.pptx`, or the other way, is written new with its design:
  masters and layouts, text and lists, shapes, tables, charts with their values,
  pictures, films, links, notes, comments, hidden objects, and objects of other
  programs with what they hold. What moves on a slide goes over as a tree of times
  (`foreign::timing`): effects with their names, ways, speeds and sounds, paths,
  letters one by one, steps that wait for a click on an object. How a slide comes
  in goes over too: its kind, how long it takes, the sound with it, and after how
  many seconds the next one follows by itself. What one format has
  no words for is named in a question first: macros, 3D scenes, equations, effects
  on parts of a chart, falling and bouncing objects of `.odp`.

A diagram whose file holds no drawing of it (Office 2007) is laid out here in
one of seven plain arrangements; the diagram in the file stays as it is.

Saves are atomic, with versions, recovery copies, passwords and repair of
damaged files as in [lite-word](../word/README.md#what-a-save-keeps).
`scripts/office-corpus.py` runs the edits over a folder of files.

### Not here

The picture generator (Lite makes no pictures). Films do not play. 3D scenes and
form controls of `.odp` files show only their outline; they are kept in the file.

## Files and settings

`~/.local/share/lite/impress/`: `recent.json`, `versions/`, `recovery/`,
`pages/` (pictures of the recent files, none of a file with a password).

## Messages

Single instance on the bus name `lite-impress`: `show`, `new`, `open <path>`, `changed <path>` (the MCP server wrote it: reload) and `debug …` (headless tests).

## MCP

`lite-impress --mcp`: 12 tools (`slide_create`, `slide_read`, `slide_edit`, …), each in [docs/mcp.md](../../docs/mcp.md). A save that would remove content is refused until the tool is called with `allow_loss`.

## Needs

Installed with it: fonts and `lite-icons`. Optional: `lite-scanprint` (Print) ([packaging/packages.toml](../../packaging/packages.toml)).

## Build

```sh
cargo build --release -p lite-impress
cargo test -p lite-impress -p lite-impress-core -p lite-office
scripts/package.sh lite-impress
```

See [docs/apps.md](../../docs/apps.md#lite-impress). Licensed under GPL-3.0, like LiteAura.
