# lite-terminal

The terminal: a shell on a pseudo-terminal, drawn by Lite's own VT/xterm emulator, with tabs,
splits, find in the scrollback and shell integration. One process owns the shells of every
window.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-terminal                          # a window (a running one opens another)
lite-terminal -d DIR                   # a window whose shell starts in DIR
lite-terminal -e COMMAND [ARGS...]     # a window running COMMAND (also -x, --command)
lite-terminal --widgets                # the Command widget
lite-terminal --mcp                    # the MCP server
```

## Use

`-d DIR`, `--working-directory DIR` and `--working-directory=DIR` work as in foot. The session's
Super+Return opens it (foot when it is not installed).

- Tabs in the top strip, each with its title; the window
  menu lists them as sections.
- Splits: right (Ctrl+Shift+E) and down (Ctrl+Shift+O), up to 8 panes per
  tab; drag a gap to resize; the focused pane has an accent ring.
- Find in the scrollback (Ctrl+Shift+F): text or regex, case, Enter for the
  next older match, Shift+Enter for newer, the count in the bar.
- Status line: the shell, the working directory, the size in cells. Under
  700 px it is hidden, as are the find bar's Aa and .* chips.
- Shell integration (LiteAura's scripts, `core/shell`): bash and zsh start
  with hooks that print OSC 133 and OSC 7; the window marks each prompt (red
  when the command failed) and new tabs and splits open in the current
  directory.
- Closing a pane, tab or window with a program still running asks first.
- Settings (`~/.local/share/lite/terminal/settings.json`): the font size, 8
  to 32 px (Ctrl+= and Ctrl+-, Ctrl+0 resets), and the palette; shared with
  the MCP server.

| Keys | Does |
|---|---|
| Ctrl+Shift+C, Ctrl+C with a selection | copy |
| Ctrl+Shift+V, Ctrl+V outside full-screen programs, middle click | paste (bracketed when the program asks) |
| Ctrl+Shift+T / N | new tab / new window |
| Ctrl+Shift+W | close the pane (the tab with its last pane) |
| Ctrl+Shift+E / O | split right / down |
| Ctrl+Shift+arrows | focus the previous or next pane |
| Ctrl+Tab, Ctrl+PageDown / Ctrl+Shift+Tab, Ctrl+PageUp | next / previous tab |
| Ctrl+Shift+F | find |
| Ctrl+Shift+A | select all |
| Shift+PageUp, PageDown, Home, End | scroll the scrollback |
| Ctrl+click | open the link |

The mouse selects (double click a word, triple click a line, Shift+click
extends); while a program takes the mouse, Shift keeps it for the window. The
right button opens the context menu (links, copy, paste, find, tabs, splits,
font size, palette, clear scrollback, close).

Touch: a tap clicks, a finger held still and lifted is the right click, a swipe up or down
scrolls, and a sideways move (or holding, then moving) drags
([lite-ui](../../docs/lite-ui.md#touch-screens)).

### The Command widget

LiteAura's Command widget: buttons that run saved commands in the Terminal
window (2x2: one button per row; 4xN: two columns; 4x2: the last line of the
last run; 4x4: its output). A click runs the command in a new tab, a right
click edits it, + adds one. Widgets take no keyboard, so editing opens a
small form in the Terminal window, which saves the list in
`~/.config/lite/widgets.json` and reloads the widget.

## Files and settings

`~/.local/share/lite/terminal/settings.json` (font size, palette,
scrollback), `last-run.json` (the widget's last run) and `agent-cwd` (the MCP
shell's directory) beside it; the shell hook scripts in
`$XDG_RUNTIME_DIR/lite/terminal-integration`.

## Messages

`window {"cwd":…,"command":[…]}` (a new window), `show`, `run
{"command":…,"enter":true}` (the widget: a new tab that types the command),
`find {...}` and `pane {...}` (the MCP tools), `widget-edit
{"item":…,"index":…}`, `refresh` (the settings changed).

## MCP

`lite-terminal --mcp` serves `terminal_exec` (a persistent bash of its own,
never the window's shells; marked destructive, so the chat asks before each
command), `terminal_appearance`, `terminal_find` and `terminal_pane`.
Commands that would destroy the system are refused by LiteAura's guard
(`core/src/guard.rs`) whatever the user allowed. Tools and hints:
[docs/mcp.md](../../docs/mcp.md#lite-terminal).

## Needs

The package depends on the fonts (Roboto, DejaVu) and `lite-icons` (DejaVu Sans Mono draws the text);
`xdg-utils` is recommended, for Ctrl+click on links.

## Build

```sh
cargo build --release -p lite-terminal
cargo test -p lite-terminal -p lite-terminal-core
scripts/package.sh lite-terminal
```

### One process, many windows

The first `lite-terminal` keeps running; the next ones send it `window {...}`
and exit, so every window, tab and pane shares one glyph cache and one event
loop. The PTY masters are non-blocking and sit in lite-ui's `poll` beside the
Wayland socket: no thread waits on them and an idle shell costs nothing.

### The emulator (`core/src/term`)

`vte` parses the bytes; the grid, the modes and the replies are Lite's own
(no alacritty_terminal: smaller, and the grid is shaped for this renderer):

- 16-byte cells (character, colours, flags, link), 256 colours and
  truecolor; bold, faint, italic, underline (single, double, curly), inverse,
  hidden, strikethrough, overline.
- Wide characters (two cells, a spacer behind); combining marks dropped.
- Scrollback of 5000 lines (up to 100 000 in the settings file) kept compact,
  a line stores its text and its style runs; reflowed on resize, with the
  cursor and the prompt marks moved along.
- Alternate screen (1049, 1047, 47), scroll regions, origin, insert and
  autowrap modes, tab stops, DECSC/DECRC, the line drawing charset, DECALN.
- Mouse reporting (X10, press, button and any motion; SGR and UTF-8
  encodings), focus events, bracketed paste, application cursor and keypad,
  synchronized output (2026), cursor shapes, OSC 0/2 title, OSC 7 cwd, OSC 8
  links, OSC 52 copy, OSC 133 marks, OSC 4/104 palette, OSC 10/11/12 colour
  queries, DA, DSR, DECRQM, XTVERSION.

A link is found in the text (http, https, file, mailto, ftp) or given by OSC 8;
Ctrl+click opens it in the default app.

### Drawing

DejaVu Sans Mono through `lite_ui::text` and its glyph cache; box drawing and
block characters are drawn as shapes, so lines join across cells at any size.
A frame repaints only the rows the emulator marked as changed and the rows the
cursor left or reached. Output is read in slices of 128 KB; while a program
writes, painting follows the compositor's frame clock (one paint per frame,
whatever arrived), and a pane that fills a slice waits as long as parsing it
took before reading again, so a flood takes about half a core and the session
keeps its share. Ctrl+C reaches the program within a frame.

The colours are theme keys (`terminal.background`, `terminal.foreground`,
`terminal.cursor`, `terminal.selection`, `terminal.black` to
`terminal.bright_white`) that follow the theme by default; the Palette menu
picks one of LiteAura's fixed palettes instead (Classic dark and light,
Solarized dark and light, Dracula, Gruvbox, Nord).

See [docs/apps.md](../../docs/apps.md#lite-terminal). Ported from LiteAura's `terminal`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
