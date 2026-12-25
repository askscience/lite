# lite-word

Word processor: opens and saves OpenDocument (`.odt`) and Word (`.docx`)
documents, reads `.rtf`, Markdown, HTML and plain text, exports PDF.
Ported from LiteAura's `word` plugin: see [PORTING.md](PORTING.md).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-word                 # the window, on the recent files
lite-word FILE            # with this file (a running window opens it)
lite-word new             # with a new document
lite-word --widgets       # the Recent documents widget process
lite-word --mcp           # the MCP server
```

## Use

- **Pages**: the real pages, laid out by WordCraft (`wordcraft-engine`,
  `wordcraft-layout`), so what you type on is what the PDF prints: footnotes,
  endnotes, tables, pictures, headers, cover and contents in place. Under
  700 px the text is reflowed to the window's width instead.
- **Start page** (`lite_office::start`): the recent files as cards with a picture of
  their first page, Open and New. The window opens on it, and its tab stays beside
  the document's; a file asked for on the command line opens at once.
- **Bar**: the start page's tab, the document's tab (its menu: open, templates,
  save as, title, delete), undo, redo, save, find, preview, outline, comments, design, the
  assistant, export (PDF, Word, OpenDocument, Markdown, HTML), new.
- **Formatting row** (`lite_ui::formatbar`): style, font, size, bold, italic,
  underline, strike, colors (`lite_ui::swatches`), alignment, lists and
  levels, link, picture, table, page break, clear. What does not fit folds
  into a panel behind the last button.
- **Panes**: the outline (a click goes to the heading) and the comments
  (threads, answers, resolve); one at a time over the page when narrow.
- **Find and replace**: every match marked, count, match case, whole word.
- **Design**: template, accent, cover, contents, header, page numbers, paper,
  margins, subtitle, author, date.
- **Print** (Ctrl+P): the finished pages go to Scan & Print, which asks first;
  the button shows only where lite-scanprint is installed (otherwise Ctrl+P is
  the preview).
- **Rulers** (`lite_ui::ruler`) over and beside the page when the window is
  wide: drag the margins, the first line, the indents and the tab stops; a click
  sets a stop, a click on one changes its kind, dragging it off takes it away; a
  double click on a margin resets it. Ctrl leaves the small marks. On and off in
  the zoom menu. The one at the side measures the page being read and moves with
  it; scrolling moves the pixels already drawn instead of drawing the pages again.
- **Headers and footers** in place: a double click above or below the text (or
  the right button) writes there, with the page number in the menu; a click on
  the text or Esc goes back.
- **Drag and drop**: pictures go into the page where they are let go, a document
  opens.
- **Keys**: Ctrl with S (Shift+S: save as), O, N, F, H (replace), Z, Y, B, I, U,
  K (link), L, E, R, J (alignment), A, C, X, V, P, W or Q (close); Ctrl and 0, +, -
  or the wheel to zoom; Ctrl+Alt with 1, 2, 3 (headings), 0 (normal text), F
  (footnote), D (endnote), M (comment); Ctrl+arrows by word and paragraph,
  Ctrl+Enter for a new page, Shift+Enter for a new line, F3 to the next match,
  Ctrl+click follows a link.
- **Touch**: a tap is a click, a finger held still and lifted is a right click, a
  swipe up or down scrolls, a sideways drag (or holding before moving) drags. There
  is no pinch yet ([lite-ui](../../docs/lite-ui.md#touch-screens)).

### What a save keeps

Everything. The file that was opened stays, and only the bytes of what was
edited change in it: the model as opened is compared with the one now, letter by
letter, and the differences are written into the original XML in place. Unknown
elements, attributes, parts and relationships go through untouched, custom
styles and tab stops stay styles and tab stops, and a file nobody edited is
written back byte for byte. The result is read back and its text compared before
it may replace anything.

- `.docx` (`src/splice`): marks put into a copy of the file show, through the
  reader itself, where every paragraph and run lands.
- `.odt` (`src/odf`): an own reader that notes the place of every letter, and an
  own writer for what is new, page kinds (portrait and landscape in one
  document) and columns included.

Only a change that cannot be placed makes the file be written anew; what that
would drop is then named in a question first. `scripts/office-corpus.py` runs
this over a folder of files of other programs: open and save, and 24 kinds of
edit on each.

Saved in the other of the two formats, shapes, lines, freehand outlines and
groups stay what they are (`src/odf/drawing.rs`); a chart or diagram of a `.docx`
becomes a drawing of itself in an `.odt`. What the other format does not take
(an embedded object, form controls, macros, some fields) is named before saving,
and as `left_out` in the reply of `doc_export`.

Every save goes through a temporary file and a rename and leaves the replaced
version in `versions/`. Unsaved work is copied to `recovery/` every few seconds
of change and offered at the next start. A file changed by another program since
it was opened is never replaced without asking.

**Documents with a password** (`lite_office::crypt`) open after asking for it and
are saved closed with the same one: Word's agile and Office 2007 schemes, and
OpenDocument's, LibreOffice's whole-package form included. Old weak schemes are
written back as AES-256. The recovery copies are closed too; the open document
is never on the disk. The assistant's tools cannot open such a file.

**A damaged file** (`lite_office::repair`), such as a download that stopped
halfway, opens with what is left of it as a new document; the file itself is
not touched. When only its list of parts is gone everything is still there and
the save keeps it all.

### Not here

The picture generator in the insert menu. Setting a password on a document that
has none, or taking it off (save as Markdown or text does, after asking). Files
closed with a certificate, or with a password by programs from before Office
2007.

## Files and settings

`~/.local/share/lite/word/`: `recent.json`, `versions/<file>/` (8 a file, 64 MB
in all), `recovery/`,
`pages/` (pictures of the recent files, readable by the user alone; none of a file
with a password). Documents are ordinary files, by default in Documents.

## Messages

Single instance on the bus name `lite-word`: `show`, `new`, `open <path>`, `changed <path>` (the MCP server wrote it: reload) and `debug …` (headless tests).

## MCP

`lite-word --mcp`: 17 tools (`doc_create`, `doc_read`, `doc_edit`, …), each in [docs/mcp.md](../../docs/mcp.md). A change that could not be written without removing content is refused until the tool is called with `allow_loss`.

## Needs

Installed with it: fonts and `lite-icons`; the document fonts are in the binary. Optional: `lite-scanprint` (Print) and `xdg-open` (links) ([packaging/packages.toml](../../packaging/packages.toml)). The assistant button uses `lite-chat` where installed.

## Build

```sh
cargo build --release -p lite-word
cargo test -p lite-word -p lite-word-core -p lite-office
scripts/package.sh lite-word
```

See [docs/apps.md](../../docs/apps.md#lite-word). Licensed under GPL-3.0, like LiteAura.
