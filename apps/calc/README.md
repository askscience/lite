# lite-calc

Spreadsheets: opens and saves Excel (`.xlsx`), OpenDocument (`.ods`) and CSV,
with formulas, formats, filters, frozen panes and charts.
Ported from LiteAura's `calc` plugin: see [PORTING.md](PORTING.md).

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-calc                 # the window, on the recent files
lite-calc FILE            # with this file (a running window opens it)
lite-calc new             # with a new spreadsheet
lite-calc --widgets       # the Recent spreadsheets widget process
lite-calc --mcp           # the MCP server
```

## Use

- **Start page** (`lite_office::start`): the recent files as cards with a picture of
  their first page, Open and New. The window opens on it, and its tab stays beside
  the document's; a file asked for on the command line opens at once.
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
- **Formulas** (`core/src/eval.rs`, `core/src/functions.rs`, `core/src/more.rs`): 437
  functions, names (also relative ones), tables (`Sales[Q1]`), whole columns, lists
  (`{1;2}`), what ranges share (`A:A 3:3`) and several as one (`(A1:A3,C1)`), references
  into other sheets. A formula that comes to several values (`SORT`,
  `FILTER`, `UNIQUE`, `SEQUENCE`, `TRANSPOSE`, `LINEST`) fills the cells it needs when they
  are empty. It keeps that number of cells until it is typed again, as in LibreOffice.
  `B2#` stands for all of them; `.ods` files get the cells themselves.
- **Other files**: a formula that reads another workbook uses the values the file has of it
  (`core/src/outside.rs`); the other file is not opened.
- **Formulas that read themselves** are worked out again and again, and **numbers count as
  they show**, when the workbook asks for it.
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
  condition (`>100`, `ap*`); a sort can go on by further columns. Filters of files may have
  two conditions; what a filter of an unknown kind hides (by color, by icon) stays hidden.
- **Charts** (`lite_ui::plot`): columns, bars, lines, areas, pie, points by two numbers
  (scatter) and radar, placed on the sheet, moved and sized by hand. Those of files keep
  stacked series, lines over columns, a second axis, titles and ends of the axes, numbers
  or percentages by the parts, a ring's hole, and sheets that are one chart. Bubble charts show as
  points, stock charts as lines, surfaces as areas; the file keeps them as they are.
- **Sheets**: tabs at the bottom; add, rename, duplicate, move, delete.
- **Status**: sum, average and count of the selection.
- **Clipboard**: cells as text with tabs, also from and to other programs;
  formulas pasted inside Calc move their references.
- **From files**: notes (a tip over the cell), links (Ctrl+click), allowed values (a list
  at the cell, an entry that is not allowed is refused or asked about, as the file says),
  conditional formats with bars, scales and icons, the striped looks of tables
  (`core/src/banding.rs`), sparklines (`core/src/extras/sparks.rs`), letters of several looks in one cell,
  tab colors, sheets without grid lines or without headers, the zoom of each sheet, sheets
  that run from right to left, hidden sheets, pictures and drawn shapes on the sheet
  (`src/floats.rs`).
- **Dark theme**: letters and borders that a file wants dark are drawn lighter where they
  stand on the theme's ground; the file and the printed page keep their colors.
- **Print** (Ctrl+P, with lite-scanprint installed), as the file's page setup says
  (`core/src/setup/`): paper, margins, scale or fit to pages, print areas, repeated rows
  and columns, page breaks, order, centering, headings, grid, headers and footers with
  page numbers. A sheet without one goes on A4, frozen rows on every page; a wide one
  turns the paper, shrinks to 60 %, then goes on over more pages. Rows a filter hides
  stay out.
- **Keys**: Ctrl with S (Shift+S: save as), O, N, Z, Y, B, I, U, A, C, X, V, P,
  W or Q (close), 0, +, - (zoom); arrows with Ctrl to the edge of the data, Shift to
  select; Ctrl+PageUp and PageDown between sheets; Enter or F2 to edit; Delete
  empties the cells (or removes the chosen chart); Alt+Down opens a cell's list.
- **Touch**: a tap is a click, a finger held still and lifted is a right click, a
  swipe up or down scrolls, a sideways drag (or holding before moving) drags. There
  is no pinch yet ([lite-ui](../../docs/lite-ui.md#touch-screens)).

### What a save keeps

A file made elsewhere is edited, not written anew: only the cells, styles, sheets and
charts that changed get new XML inside the file as it was (`src/splice/`), and every
other byte stays: pivot tables, macros, conditional formats, drawings, comments,
validations, names, tables, extensions. The result is read back and compared with what
the window shows before it replaces the file. If that ever fails, the window names what
would be missing and asks first.

**In the other format** (`.ods` from `.xlsx` or the other way) the workbook is written new,
with cells, formulas, formats, conditional formats, allowed values, notes, links, charts,
pictures, shapes, filters, names, page setup, groups of rows and columns, protection, and
sparklines and letters of several looks. The look of a table goes along as cell looks
in `.ods`. What the other format has no place for is named in a question first:

- pivot tables (their cells stay, as values) and macros;
- form controls, which become drawings; pictures behind a sheet or in a header (Calc
  does not show these two either; its own save keeps them);
- of charts: fonts, trend lines, error bars and logarithmic axes;
- the key of a sheet locked in a way the other format does not know (keys are stored as
  one-way hashes; the older kind goes both ways). The sheet stays locked, without a key;
- a conditional format that stops icons or bars after it, `.xlsx` to `.ods`.

Strict Open XML files open as the usual kind.

A formula that no program can read (`=SUM(A1:`, a sheet that is not there, too few values
for a function) is written into an `.xlsx` as text: Excel would call the file damaged and
drop it. An `.ods` keeps it as it is typed. One the file brought itself stays a formula.

CSV keeps values only and says so. Protected files are opened with their password and stay protected. Saves are
atomic, with versions and recovery copies as in
[lite-word](../word/README.md#what-a-save-keeps).

A damaged file opens with what is left of it as a new workbook, as in lite-word; the file
itself is not touched.

Not among the functions: complex numbers (`IM...`), Bessel functions, `FORECAST.ETS`,
`LET`, `LAMBDA`, `GETPIVOTDATA`, prices of bonds (`PRICE`, `YIELD`, `COUP...`), and those that ask the network.
A formula with a function Calc does not know keeps showing the value the file has for it,
as long as the cells it reads stay the same.

## Files and settings

`~/.local/share/lite/calc/`: `recent.json`, `versions/`, `recovery/`,
`pages/` (pictures of the recent files, none of a file with a password).

## Messages

Single instance on the bus name `lite-calc`: `show`, `new`, `open <path>`, `changed <path>` (the MCP server wrote it: reload) and `debug …` (headless tests).

## MCP

`lite-calc --mcp`: 14 tools (`calc_create`, `calc_read`, `calc_write`, …), each in [docs/mcp.md](../../docs/mcp.md). A save that would remove content is refused until the tool is called with `allow_loss`.

## Needs

Installed with it: fonts and `lite-icons`. Optional: `lite-scanprint` (Print) ([packaging/packages.toml](../../packaging/packages.toml)).

## Build

```sh
cargo build --release -p lite-calc
cargo test -p lite-calc -p lite-calc-core -p lite-office
scripts/package.sh lite-calc
```

See [docs/apps.md](../../docs/apps.md#lite-calc). Licensed under GPL-3.0, like LiteAura.
