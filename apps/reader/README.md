# lite-reader

Reader: EPUB e-books, plain text, Markdown and comics (CBZ), PDFs converted to
text, with bookmarks, highlights and notes.
Ported from LiteAura's `reader` plugin: see [PORTING.md](PORTING.md).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-reader                  # the window (the library)
lite-reader FILE             # with this book (a running window opens it)
lite-reader open ID [LOC]    # a library book, at a location (chapter:offset)
lite-reader library | store  # on that page
lite-reader --widgets        # the Reading widget process
lite-reader --mcp            # the MCP server
```

## Use

The desktop entry opens EPUB (`application/epub+zip`), CBZ and Markdown.
PDFs and plain text stay with lite-pdf and lite-editor, but `lite-reader
FILE.pdf` and `FILE.txt` work: a PDF asks whether to convert it to text
(reflow, once, cached) or to open it in the PDF app.

- **Library**: the book being read is the head of the page: its cover, title,
  author and chapter, how far it is and the hours left, with Continue, Contents
  and Read aloud. The other books are cards with their covers (decoded on a
  worker thread, cached on disk in `~/.cache/lite/reader` at the size shown; a
  book without one has a colour of its own), with New, the percentage or
  Finished, and the format when it is not EPUB. The button beside the title has
  the filters (all, reading, finished, and papers when there are any), the order
  (recent, title, author, added) and the rescan; search is by title and author,
  the plus imports (file chooser: the file is copied into `~/Books`). The card
  menu: open, mark finished, original PDF (reflowed papers), show in Files,
  remove from the library, delete the file; a right click on the head has it
  too. The library folders are scanned at start, on a rescan and when the window
  gets the focus (at most every 5 minutes).
- **Store**: Project Gutenberg (its lists, in the desktop's language or in all),
  Standard Ebooks (the newest releases), arXiv (by category) and OPDS catalogues
  the user adds with the plus (address, and a name and password for those that
  ask). No source is chosen beforehand, and nothing is asked over the network
  before one is. A press on a book downloads it into `~/Books` and opens it; the
  right click also has its page and, for a paper, its BibTeX.
- **Reading aloud**: from the page shown, by lite-voice, one passage after the
  other; the pages turn with the voice. A page turned by hand ends it.
- **Reading**: paginated (one column, two when the page is wide, like
  LiteAura's spread) or scrolling (a 44em column). Click or tap the left 30%
  for the previous page, the right 30% for the next; wheel, arrows, Page
  Up/Down, Space and Shift+Space, Home and End (chapter start and end), Esc
  (closes a popup, the selection or the panel, then goes back to the library),
  Ctrl+F (search), Ctrl+D (bookmark), Ctrl+C (copy), Ctrl+O (import). The footer
  shows the progress line (click to seek), the chapter, page of pages in the
  chapter and the percent of the book.
- **Touch**: a tap on the left or right of the page turns it, a swipe up or
  down turns or scrolls, a sideways drag selects text, a finger held still and
  lifted is a right click. No pinch.
- **Appearance**: theme (auto, light, sepia, dark), font (book, serif, sans,
  monospace), size, line spacing, margins (narrow, normal, wide), justified
  text, publisher styles on or off, paginated or scrolling.
- **Book styles**: the EPUB's CSS (classes, elements, inline) for alignment,
  indents, weight, style, font family, size and margins, as far as the core's
  CSS subset goes; pictures sized as the book asks, never wider than the
  column.
- **Panel** (Contents, Bookmarks, Highlights, Search): the table of contents
  with the current chapter marked, bookmarks with their excerpt (Ctrl+D adds
  or removes one at the page), highlights and notes with Export (Markdown in
  `~/Documents`), search in the whole book (Ctrl+F; case and accents ignored)
  with the passages; a click goes there and the match flashes.
- **Selection**: drag over text. A bar offers the five highlight colours, a
  note, copy (Ctrl+C) and Ask the assistant (lite-chat). A click on a
  highlight opens its menu (colour, note, copy, delete).
- **Links and footnotes**: links inside the book are followed, web links open
  in the default browser, footnotes (`epub:type="noteref"` or a link to a short note)
  open in a card with "Go to note".
- **Place saved**: 800 ms after the page stops moving, and on close; the
  Reading widget refreshes. A book reopens where it was left.
- At 700 px and under the header keeps the main buttons (the rest in More)
  and the panel covers the book (pane stack with Back).
- Dragging the empty part of the header moves the window.

### Netbook first

- Only the current chapter and its neighbours are laid out, on a worker
  thread; at most three chapters are kept. The next page is always ready, and
  crossing into the next chapter uses the neighbour laid out ahead.
- Chapter lengths (for the progress) are computed once per book and cached.
- Pictures and covers are decoded on a worker thread at the size drawn and
  kept in bounded LRU caches.
- Nothing runs while idle: no timers unless a save or a search is due; the
  library scan only on start, Rescan and focus.

Numbers on the laptop (release, 1024x600, headless sway): first frame 7 to 38
ms (cold), a 1 MB EPUB (60 chapters) parsed in 12 to 37 ms and its first page
on screen 15 to 43 ms after the click, a page turn painted in 1.9 ms (median,
at most 6.5 ms), PSS 20 to 23 MB with the library and 22 to 25 MB with the
big book open, no CPU while idle.

### Not ported

- Hyphenation, double click to select a word, drag and drop import, an
  inotify watch on the library folders.

## Files and settings

`~/.local/share/lite/reader/reader.db` (books, places, bookmarks, highlights,
settings, catalogues), `~/.cache/lite/reader` (covers, chapter lengths, reflowed
PDFs). The library is `~/Books` and the `Books` folder in Documents
(`XDG_DOCUMENTS_DIR`); imports and downloads go into `~/Books`, arXiv papers into
`~/Books/Papers`.

## Messages

Single instance on the bus name `lite-reader`: `show` (the library), `library`,
`store`, `open <id> [<chapter:offset>]`, `open <absolute path>`, `path <file>`,
`refresh` (or `reload`: the library or the marks after an MCP change), `voice …`
(from lite-voice, while reading aloud) and `debug …` (headless tests: `next`,
`prev`, `goto`, `seek`, `set <key> <json>`, `panel`, `find`, `select`,
`highlight`, `bookmark`, `appearance`, `menu`, `note`, `open <i>`, `library`,
`filter`, `query`, `import`, `rescan`, `ok`, `cancel`, `close`, `stats`, `quit`).

## MCP

`lite-reader --mcp`: `reader_library`, `reader_open`, `reader_read`,
`reader_search`, `reader_bookmarks`, `reader_highlights`, `reader_finished`,
`reader_remove`, `reader_settings`, `reader_discover`, `reader_download`,
`reader_catalogs`, `reader_arxiv` and `reader_read_aloud` (which only answers that
it is not available: reading aloud is in the window). See
[docs/mcp.md](../../docs/mcp.md#lite-reader).

## Needs

Installed with it: fonts and `lite-icons`. Optional: `xdg-open` (web links) and a serif font ([packaging/packages.toml](../../packaging/packages.toml)). At run time it uses, where installed, `lite-voice` (Read aloud), `lite-pdf` (a PDF as it is) and `lite-chat` (Ask the assistant).

## Build

```sh
cargo build --release -p lite-reader
cargo test -p lite-reader -p lite-reader-core
scripts/package.sh lite-reader
```

See [docs/apps.md](../../docs/apps.md#lite-reader). Licensed under GPL-3.0, like LiteAura.
