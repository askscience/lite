# lite-pdf

PDF viewer: read any PDF, comment on it (highlight, underline, strike, notes,
text boxes, drawing, shapes, links), add a header and footer or a watermark,
organise its pages, undo every change.
Ported from LiteAura's `pdf` plugin: see [PORTING.md](PORTING.md).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-pdf                    # the window (the empty state lists the recent PDFs)
lite-pdf FILE.pdf           # with this file (a running window opens it)
lite-pdf --widgets          # the Recent PDFs widget process
lite-pdf --mcp              # the MCP server
lite-pdf --page N PX FILE   # one page's pixels on stdout, N from 0 (Files previews with it)
lite-pdf --bench FILE [N]   # times reading, page sizes and rendering of N pages
```

## Use

The desktop entry opens `application/pdf` (`%f`, `file://` URIs work too).

- **Columns**: the thumbnails or the bookmarks at the left and the comments at the
  right go from the window's top to its foot, as in every app of Lite; the pages lie
  between them on calm ground, the bar over them.
- **Bar**: the documents menu (open, recent PDFs, save, save a copy, append
  another PDF, header and footer, watermark, find and replace, bookmarks), the
  title with a dot for unsaved changes and a spinner while an edit runs, then
  page rail, previous and next page, the page box (click: go to a page), zoom
  out, the zoom box (fit width, fit page, 50 to 300 %), zoom in, find, the
  note, text and pen tools, Comments, undo, redo, save; More holds shapes, links,
  print and open. What a narrower window has no room for goes into More too: at
  700 px and under the bar keeps the rail, Comments and Save.
- **Pages** (`lite_ui::pages::PageView`): one scrolling column, fit width by
  default (at most 200 %), Ctrl+wheel and Ctrl+= / Ctrl+- zoom about the
  pointer, Shift+wheel or the arrows scroll sideways when the page is wider,
  middle drag pans. Links are followed (pages inside the document, web and
  mail addresses in the default app).
  Scrolling moves the pixels already on screen and draws only what came into
  view (`PageView::shows`, `PageView::mark_scrolled`).
- **Rail** (`lite_ui::pagestrip::PageStrip`): thumbnails with the document's
  page labels down the side, across the top when narrow; a click goes to the
  page, a drag moves it (one undo step), right click opens the page menu.
- **Bookmarks**: the outline as an indented list with page numbers, the entry
  for the page being read marked; a click goes to its page and place.
- **Find** (Ctrl+F): all pages, case-insensitive, matches highlighted (the
  current one in orange), "n of total" counted as the pages' text arrives,
  Enter, F3 and Shift+F3 step.
- **Selection**: drag over text, double click a word, triple click a line,
  Ctrl+A the page; Ctrl+C copies. A bar over the selection highlights,
  underlines, strikes, comments, links or copies it.
- **Markup tools** (LiteAura's keys C, T, D, R, L): comment at a point, text
  box, freehand drawing (Save drawing or Discard), box or oval, link over an
  area; five colours.
- **Comments panel**: the watermark and the header and footer (Remove), then
  every comment by page with its kind, author and text; a click shows it on
  the page; edit, reply, delete.
- **Page menu** (right click on a page or a thumbnail): rotate left and right,
  duplicate, insert a blank page after, move earlier or later, extract to a new
  PDF, delete.
- **Edits** run on a worker thread and are kept in memory with their undo
  steps (25 steps, 64 MB at most) until Save (Ctrl+S) writes the file; Save a
  copy (Ctrl+Shift+S) writes elsewhere. Print (Ctrl+P, when Scan & Print is
  installed) opens its print dialog with the pages as they are, edits included. Edits asked for while one runs follow
  in order. Closing or opening another file with unsaved changes asks first.
- **Changes from outside**: the MCP server writes the file and sends
  `changed <path>`; a window with no unsaved changes reloads (also when the
  file changed on disk while the window was away).

Keyboard: Ctrl+O, Ctrl+S, Ctrl+Shift+S, Ctrl+F, Ctrl+Z, Ctrl+Y (Ctrl+Shift+Z),
Ctrl+=, Ctrl+-, Ctrl+0 (fit width), Ctrl+C, Ctrl+A, Page Up and Down, Space,
Home and End, the arrows, F3 and Shift+F3, Ctrl+P, Ctrl+W or Ctrl+Q (close),
C T D R L, Escape (selection, tool, find, pane).

**Touch**: a tap is a click, a finger held still and lifted is a right click, a
swipe up or down scrolls, a sideways drag (or holding before moving) drags. There is
no pinch yet ([lite-ui](../../docs/lite-ui.md#touch-screens)). Dragging the empty
part of the header moves the window.

### Widget

"Recent PDFs" (2x2, 4x2, 4x4): the PDFs opened last with their page count
(and folder on wide cards); at 4x4 the latest one's first page, drawn once by
the same renderer about 480 px wide and kept until the file changes. A row
opens its PDF, the head the window.

### Rendering

PdfCraft's renderer (`pdfcraft-render`, the hayro interpreter on vello_cpu)
draws the pages on a pool of worker threads (two on the Atom, three at most)
that shares one parsed document. The window lists what it wants after every
scroll and zoom, most urgent first: the thumbnail of each visible page (it
stands in, stretched, at once), then the visible pages sharp at the zoom
(512 px tiles above 3 MP, only the visible ones), the rail's thumbnails, the
pages before and after, the text of the visible pages (selection, links) and
the next pages to search. Requests no longer listed are dropped. Pixels live in
an LRU: 28 MB of pages (14 MB on a slow machine, two physical cores or fewer) and 6 MB of thumbnails; 12 pages of text. After an edit
the old pictures stay until the new ones come, so nothing flashes.

Opening reads the file and only the page sizes (hayro, about 2 ms for 300
pages) before the first page is asked for; bookmarks, links, page labels,
comments and marks come from workers after. The window polls the pool every
8 ms only while something is wanted; idle it sleeps, and the workers' scratch
memory goes back to the system (`malloc_trim`).

### Not yet

- Password-protected PDFs (the renderer takes a password; the window does not
  ask for one).
- Editing text in place (LiteAura's "Change text" line editor and "Add text"
  mode) and the "New PDF" composer; find and replace covers changing text.
- Moving a comment by dragging it on the page (the core has `move_comment`).
- `pdf_to_word` (LiteAura's old built-in editor kept the text of the PDFs it
  wrote; files here have none).
- Dropping files onto the window.

## Files and settings

- `~/.local/share/lite/pdf/recent.json`: the PDFs opened lately (the
  documents menu, the empty state, the widget, `pdf_list`).
- `~/.local/share/lite/pdf/history/<key>/`: the versions a save replaced
  (window or assistant), 25 steps and 128 MB per file, for `pdf_undo`.

## Messages

`show`, `open <path>`, `changed <path>` (the MCP server wrote it: reload a
clean copy), `refresh` (the recent list), `debug …` for headless tests:
`zoom <pct|width|page>`, `page <n>`, `scroll <px>`, `find <text>`, `next`,
`select <page> <from> <to>` (glyphs), `side <pages|outline|off>`, `comments`,
`outline`, `focus <comment>`, `mode <note|text|draw|shape|link|select>`, `ink`,
`menu <doc|page|zoom|more>`, `dialog <hf|replace|watermark|open>`,
`edit <rotate|highlight|watermark>`, `undo`, `save`, `close`, `stats`, `quit`.

## MCP

`lite-pdf --mcp`: `pdf_list`, `pdf_read`, `pdf_rotate`, `pdf_delete_pages`,
`pdf_reorder`, `pdf_merge`, `pdf_delete` (to the Trash), `pdf_replace_text`,
`pdf_annotate`, `pdf_add_note`, `pdf_watermark`, `pdf_undo`. A `pdf_id` is
the file's path (or a recent PDF's title); without one the tools use the PDF
opened last. Each tool is in [docs/mcp.md](../../docs/mcp.md#lite-pdf).

## Needs

Installed with it: fonts and `lite-icons`. Optional: `lite-scanprint` (Print) and `xdg-open` (links) ([packaging/packages.toml](../../packaging/packages.toml)). The PDF engine (PdfCraft) is built into the binary.

## Build

```sh
cargo build --release -p lite-pdf
cargo test -p lite-pdf -p lite-pdf-core
scripts/package.sh lite-pdf
```

See [docs/apps.md](../../docs/apps.md#lite-pdf). Licensed under GPL-3.0, like LiteAura.
