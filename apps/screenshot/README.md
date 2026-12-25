# lite-screenshot

Screenshot: capture the whole screen, a region or a window, annotate the shot, copy it or save
it. The screen is read straight from the compositor (wlr-screencopy): no grim or slurp.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-screenshot                    # the window (history and editor)
lite-screenshot full [delay N]     # a quick shot of the whole screen
lite-screenshot region [delay N]   # drag an area over the frozen screen
lite-screenshot window [delay N]   # click a window
lite-screenshot focused [delay N]  # the focused window, no picking
lite-screenshot edit <id>          # the window with that shot in the editor
lite-screenshot --widgets          # the desktop widget process
lite-screenshot --mcp              # the MCP server
```

## Use

The session binds Print (whole screen), Shift+Print (region) and Alt+Print (focused window). In
the region and window picker, drag an area or click a window; Enter takes the selection, Esc or
a right click cancels.

Touch: a tap clicks, a finger held still and lifted is the right click, a swipe up or down
scrolls, and a sideways move (or holding, then moving) drags
([lite-ui](../../docs/lite-ui.md#touch-screens)).

### Capturing

The screen is read straight from the compositor with **wlr-screencopy**
(`crates/shiny-wlcapture`, pure Rust, LiteAura's crate): no grim or slurp.
The frame is BGRX in shared memory; the region is cut in buffer pixels, so a
HiDPI output is captured at full resolution (the scale is the buffer width
over sway's layout width). Mixed scales across several outputs are not
handled: such a layout is cut as if it had one scale.

- **Quick shots** (keys, widget, `full`/`region`/`window`/`focused`): saved to
  `~/Pictures/Screenshots/Screenshot <date> <time>.png`, copied to the
  clipboard as `image/png` (through `wl-copy`: lite-ui's clipboard is text
  only) and announced with `notify-send` when it is installed. When the
  window was open, it comes back with the shot in the editor instead.
- **From the window**: the window leaves the screen first (it is destroyed
  and waits 220 ms for the compositor), then the shot opens in the editor.
- **Region and window picking**: a full-screen overlay (layer shell, exclusive
  keyboard) on the focused output shows that output's part of the frozen
  frame (a whole-screen shot holds every output, placed by xdg-output); drag a rectangle or click a window (from
  sway's tree, topmost first); Enter takes the current selection, Esc or a
  right click cancels.
- **Delay** 0, 3, 5 or 10 seconds (the window's clock button, kept in
  `prefs`): a small round countdown at the top of the screen, a click or Esc
  cancels; it leaves the screen 120 ms before the grab.

### The window

The history on the left (newest first, at most 100: thumbnail, what was
captured, when, size, saved), the editor on the right; on a narrow window the
two are one pane stack with a back button. Window controls on the left, the
capture buttons (whole screen, region, window, delay) and the shot's actions
(copy, save, delete) in the top bar, folding into a menu when compact.
A right click on a row: edit, copy, save, delete.

**Editor**: LiteAura's tools (crop, arrow, rectangle, highlighter, pen, text,
pixelate), eight colours, three line widths scaled to the picture, undo and
redo (Ctrl+Z, Ctrl+Shift+Z, Ctrl+Y). Annotations stay editable: the original
is never changed, and the edit is written to the database half a second after
the last change. The picture shown is rendered by the core's rasteriser (the
one that exports), so what you see is what is saved. Ctrl+C copies, Ctrl+S
saves, Delete removes the shot (asking first).

### Widget

"Screenshot" (`data/widgets.json`): 1x1 one capture button (`config.mode`:
full, region or window); 2x2 the last shot's thumbnail over three capture
buttons; 4x2 the thumbnail, what and when, and the buttons. The thumbnail
opens the shot in the editor. It reads the history again on `refresh` (sent
by the window and the MCP tools); it has no timer.

## Files and settings

- `~/.local/share/lite/screenshot/screenshot.db`: the history (LiteAura's
  `screenshot_shots` table).
- `~/.local/share/lite/screenshot/local/`: the originals (fast PNG
  compression) and 360 px thumbnails.
- `~/.local/share/lite/screenshot/prefs`: the delay.
- `~/Pictures/Screenshots/`: saved shots (never overwritten).

## Messages

The command line's words, sent to a running copy (`show`, `full`, `region`, `window`, `focused`,
each with an optional `delay N`, and `edit <id>`), plus `refresh`.

## MCP

`lite-screenshot --mcp` serves LiteAura's agent tools, with the same names,
parameters and results:

- `screenshot_take {mode?, window?, delay?}`: only *asks*: the window opens a
  dialog and the user confirms before anything is captured (`pending: true`).
- `screenshot_list {limit?}` (read only), `screenshot_annotate {shot_id?, add?,
  crop?, undo?, clear?}`, `screenshot_save {shot_id?, folder?, name?}`,
  `screenshot_copy {shot_id?}`, `screenshot_open {shot_id?, in?}` (the editor,
  or the saved PNG in the default app), `screenshot_delete {shot_id,
  delete_file?}` (destructive).

## Needs

A wlroots compositor (wlr-screencopy; layer-shell for the picker).

`wl-copy` (wl-clipboard) for copying pictures; `notify-send` optional; a TTF
font (DejaVu, Liberation, Noto) for text annotations in the export,
`LITE_SCREENSHOT_FONT` to choose one. Idle, the window uses no CPU: it wakes
only for the countdown, a pending save and toasts.

## Build

```sh
cargo build --release -p lite-screenshot
cargo test -p lite-screenshot -p lite-screenshot-core
scripts/package.sh lite-screenshot
```

See [docs/apps.md](../../docs/apps.md#lite-screenshot). Ported from LiteAura's `screenshot`
plugin: see PORTING.md. Licensed under GPL-3.0, like LiteAura.
