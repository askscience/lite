# lite-calc

Spreadsheets: opens and saves Excel (`.xlsx`), OpenDocument (`.ods`) and CSV,
with formulas, formats, filters, frozen panes and charts.

Ported from LiteAura's `calc` plugin: see PORTING.md.

```sh
lite-calc                 # the window (Spreadsheets menu: recent files)
lite-calc FILE            # with this file (a running window opens it)
lite-calc --widgets       # the Recent spreadsheets widget process
lite-calc --mcp           # the MCP server
```

## The window

- **Grid** (`lite_ui::grid`): only the rows and columns on screen are laid out
  and painted, at any zoom; frozen panes, column and row sizes by dragging,
  a double click on an edge fits the column.
- **Formula bar**: the address and the cell's content.
  Typing starts an edit; while a formula is being typed, a click or a drag on
  the grid puts in the reference, and a list offers the functions and names that begin
  with the word at the cursor (Tab or a click takes one).
- **Filling**: the corner of the selection dragged over more cells goes on with what it
  holds (`core/src/fill.rs`): numbers by their step, dates by days or months, names of days
  and months, `Item 1`, formulas moved along. A double click fills down as far as the
  cells beside it; with Ctrl one number counts and a series repeats.
- **Merged cells** show as one.
- **Formulas** (`core/src/eval.rs`, `core/src/functions.rs`): 194 functions, names, tables
  (`Sales[Q1]`), whole columns, lists (`{1;2}`), references into other sheets.
- A spreadsheet file dropped on the window opens.
- **Numbers and dates** in the user's language, both shown and typed
  (`1.234,5`, `12/3/2026`, `15%`, a currency), stored without it.
- **Format codes** of files (`core/src/numfmt.rs`), in cells, `TEXT` and MCP: sections,
  conditions and colors (`[Red]`, `[<100]`), places (`000-00-0000`, `??.??`), thousands
  (`0.0,,"M"`), exponents, fractions (`# ??/16`), time that goes on (`[h]:mm`), parts of
  a second, names of months and days in the user's language, signs at the left edge
  (`_($* #,##0.00_)`), text sections. They go from `.xlsx` to `.ods` and back.
- Dates that count **from 1904**, as in the workbooks of old Macs.
- **Formatting row**: bold, italic, underline, strike, colors, fill, borders,
  alignment both ways, wrap, number formats, decimals. It folds when narrow.
- **Data**: sort a range or the table around the cell, filter by values or a
  condition (`>100`, `ap*`); a sort can go on by further columns; charts (`lite_ui::plot`: columns, bars, lines,
  areas, pie) placed on the sheet, moved and sized by hand.
- **Sheets**: tabs at the bottom; add, rename, duplicate, move, delete.
- **Status**: sum, average and count of the selection.
- **Clipboard**: cells as text with tabs, also from and to other programs;
  formulas pasted inside Calc move their references.
- **Print** (Ctrl+P, with lite-scanprint installed): the sheet on A4 pages,
  without the rows a filter hides, frozen rows on every page; a wide sheet turns
  the paper, shrinks to 60 %, then goes on over more pages.
- **Keys**: Ctrl+S, Shift+S, O, N, Z, Y, B, I, U, A, C, X, V, arrows with Ctrl to
  the edge of the data, Ctrl+PageUp and PageDown between sheets, F2 to edit.

## What a save keeps

A file made elsewhere is edited, not written anew: only the cells, styles, sheets and
charts that changed get new XML inside the file as it was (`src/splice/`), and every
other byte stays: pivot tables, macros, conditional formats, drawings, comments,
validations, names, tables, extensions. The result is read back and compared with what
the window shows before it replaces the file. If that ever fails, or the format changes,
the window names what the new file cannot hold and asks first. CSV keeps values only and
says so. Protected files are opened with their password and stay protected. Saves are
atomic, with versions and recovery copies as in
[lite-word](../word/README.md#what-a-save-keeps).

A damaged file opens with what is left of it as a new workbook, as in lite-word; the file
itself is not touched.

A formula with a function Calc does not know keeps showing the value the file has for it,
as long as the cells it reads stay the same.

## Data

`~/.local/share/lite/calc/`: `recent.json`, `versions/`, `recovery/`.

## MCP server

`calc_create`, `calc_read`, `calc_write` and 11 more:
[docs/mcp.md](../../docs/mcp.md).
