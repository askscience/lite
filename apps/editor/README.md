# lite-editor

Editor: plain text and code

Ported from LiteAura's `editor` plugin: see PORTING.md.

```sh
lite-editor                 # the window (the last session's tabs)
lite-editor FILE…           # with these files open (a running window opens them)
lite-editor new             # with a new Untitled tab
lite-editor --widgets       # the desktop widgets process
lite-editor --mcp           # the MCP server
```

A path is taken as given, then relative to the current folder, then to the
home; `file://` URIs work too, so Files and the desktop entry (`%F`, MimeType
for text, source, config and markup types) open files here.

## The window

- **Tabs**: one per file, at most 30; mono capitals as in LiteAura, a dot for
  unsaved changes, the close button on the active or hovered tab, middle click
  closes, + adds an Untitled tab. The tabs, their cursors and the unsaved
  drafts (up to 2 MB a tab) are kept in the database and come back at the next
  start; only the tab on screen is read then, the others when shown.
- **Text area** (`lite_ui::code`): line numbers, current line, selection with
  the mouse (double click a word, triple click a line, a click in the numbers
  selects lines) and Shift, word moves, smart Home, auto-indent (after `:` in
  Python and YAML, between tags in HTML and XML), Tab and Shift+Tab on blocks,
  comment toggling, bracket matching, undo and redo, word wrap (off by itself
  over 4,000 lines or 250 KB, as in LiteAura), text size 10 to 28 px.
- **Syntax highlighting** for JavaScript, TypeScript, JSON, Rust, Python, C,
  C++, Java, Go, shell, SQL, TOML, YAML, CSS, HTML (with its scripts and
  styles), XML, Markdown (with fenced code) and diffs: LiteAura's tokenizer
  (`core.js`) in Rust (`src/syntax.rs`), run only for the lines on screen from
  a checkpoint every 32 lines (`src/highlight.rs`). The language comes from
  the name, then the first line (`#!`, `<?xml`, `{`); the status line changes it.
- **Find and replace** (Ctrl+F, Ctrl+H): match case, whole word and regular
  expression chips, "n of total" (20,000 at most, then "20000+"), previous and
  next, replace one or all (one undo step), an invalid expression outlined in
  red. Enter next, Shift+Enter previous, Ctrl+Enter replace all, Escape closes.
- **Go to line** (Ctrl+G): `line` or `line:column`.
- **Files**: open several at once and save as through `lite_ui::filechooser`;
  UTF-8 (a BOM is kept), Latin-1 when the bytes are not UTF-8, LF or CRLF kept
  on save; atomic writes that keep the permissions. A save over a file changed
  since it was read asks first.
- **Changes on disk** (inotify on the open files' folders): a tab without edits
  reloads; one with edits shows a banner with Reload (asks first) and Keep
  mine; a deleted file says so. An MCP change reloads the tab and flashes the
  changed lines for 1.6 s.
- **Markdown preview** (the eye button, Ctrl+Shift+M): beside the text from
  640 px, over it in a narrow window; headings, lists with task boxes, quotes,
  code, tables, links (opened in the default browser). Parsed 150 ms after typing
  stops, up to 1 MB.
- **Recent files**: the history button, the empty state (no tab open) and the
  widget; Clear recent files in the menu.
- **Unsaved changes**: closing a tab asks; closing the window keeps the drafts
  (it asks only for a tab too big for a draft).
- **Context menu**: undo, redo, cut, copy, paste, select all, comment, indent,
  outdent, find, go to line, word wrap, Markdown preview, save, save as, close
  tab.
- **Status line**: line and column (and the selected characters), the language
  menu, line endings, encoding and text size (hidden under 520 px).
- **Keyboard**: Ctrl+S, Ctrl+Shift+S, Ctrl+O, Ctrl+N, Ctrl+W, Ctrl+F, Ctrl+H,
  Ctrl+G, F3 and Shift+F3, Ctrl+= and Ctrl+- and Ctrl+0 (text size), Alt+Z
  (wrap), Ctrl+Shift+M (preview), Ctrl+Tab (next tab), Ctrl+/ (comment).

## Narrow windows

The window opens at 900 x 620 px and can be made as small as 320 x 360 px. The
files and the toolbar share the top of the window: what does not fit beside the
files goes under More, in a narrow window all but one or two buttons. At
700 px and under the toolbar keeps Open, Save, Find, Go to line, Wrap and the
preview; Save as, Recent, text size, New, Save all, Replace and Show in Files
go into More. The preview covers the text, and the find bar puts its chips and
buttons under the field when the field would be under 140 px.

## Widgets

One widget, Recent files (LiteAura's `recent`), in three sizes: 2 x 2 (the
files opened last: name and when it changed), 4 x 2 (two columns, with the
folder), 4 x 4 (the latest file's first 24 lines when it is a text up to
256 KB, the others under it). The + opens a new tab, a row its file, the head
or the empty state the window. It reads again on `refresh` (sent by the window
and the MCP server), on `reload` and every minute.

## MCP server

`editor_open`, `editor_read`, `editor_write`, `editor_patch`, `editor_find`,
`editor_list_open`: LiteAura's six tools with their parameters and results
([docs/mcp.md](../../docs/mcp.md#lite-editor)). The server works in the home
only; the window learns of its changes through messages (`pending`,
`changed <ranges> <path>`).

## Data

`~/.local/share/lite/editor/editor.db` (SQLite: tabs, drafts, recent files,
the open queue, LiteAura's migrations) and `prefs.json` (`wrap`, `fontSize`,
`preview`).

## Tests

`cargo test -p lite-editor` (syntax, highlighter, find, files, inotify,
Markdown preview, widget labels; `tests/mcp.rs`: every tool through the real
server) and `cargo test -p lite-editor-core`. `lite-editor "debug …"` drives a
running window for screenshots (`find`, `replace`, `ctx`, `lang`, `goto`,
`more`, `banner`, `keys N` for keystroke timings, ...).
