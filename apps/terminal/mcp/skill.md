# Terminal

This plugin adds a **Terminal** window: a real login shell running on the host
machine, connected to the app through a pseudo-terminal (PTY). It is not a
sandbox — commands run as the same user the Shiny server runs as.

## Tools

- `terminal_exec` — Run a shell command and return its output.
  params: `{ command: string }`
  returns: `{ command, output, timed_out }` — `output` is the cleaned text
  (ANSI codes stripped, long output cut in the middle).

The command runs in a persistent shell of its own (never the Terminal window's
shells), so successive calls share `cd`/environment state and nothing is ever
typed into a shell the user is working in. Use it for short, non-interactive
commands when the user asks for something on the machine (`ls`, `cat`, `grep`,
`df -h`, `git status`, …). It returns once the shell has been quiet for a
moment; a command still running after ~10 seconds returns the output so far
(`timed_out: true`) and keeps running. Don't use it for interactive programs
(editors, `htop`, REPLs) — open the Terminal window instead so the user can
drive them.

- `terminal_find` — Highlight text in the focused pane's scrollback (the
  window's search bar, with a match counter). params:
  `{ query: string, backwards?: bool, regex?: bool, case_sensitive?: bool }`;
  an empty query closes the bar.
- `terminal_pane` — Split or close panes in the window's current tab; each new
  pane runs its own shell. params: `{ action: "split_right" | "split_down" |
  "close" | "focus_next" | "focus_previous" }`.
- `terminal_appearance` — Font size and colour palette of the window,
  remembered per user. params: `{ font_size?: number | "in" | "out" | "reset",
  palette?: "theme" | "classic-dark" | "classic-light" | "solarized-dark" |
  "solarized-light" | "dracula" | "gruvbox" | "nord" }` (`theme` follows the
  desktop theme; font size 8 to 32, default 13). Returns the current settings.

These three change only the window; to run something use `terminal_exec`.

Every command is shown to the user in the chat with **Allow / Deny / Allow for
this chat** before it runs; the turn waits for that answer. A command that could
destroy the system — wiping root or a system directory, writing raw to a disk,
repartitioning, rebooting, a fork bomb — is refused by a hard-coded guard and
never offered at all, even in a chat where commands are allowed automatically.
When a command is denied or blocked, nothing ran: do not retry it.

## Window

The window keeps its shells alive while it is closed: the tab list lives in
`sessionStorage`, and reopening the window (or reloading the page) replays each
tab's recent output and reattaches to the same session. The tabs sit in the
window's top bar; a tab can be split into panes, one shell each. Closing a tab
terminates its shells, a shell that exits closes its pane, and closing the last
tab opens a fresh one. The user's keys: Ctrl+Shift+E / Ctrl+Shift+O split right /
down, Ctrl+Shift+W closes a pane, Ctrl+Shift+Arrow moves between panes,
Ctrl+Shift+F searches, Ctrl +/-/0 changes the font size.
