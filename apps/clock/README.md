# lite-clock

Clock: alarms, timers, stopwatch and world clock, ported from LiteAura's Clock plugin (see [PORTING.md](PORTING.md)).

```sh
lite-clock [show [alarms|timers|stopwatch|world]]   # the window, or that tab of the running one
lite-clock background                              # no window, only to ring
lite-clock --widgets                               # the desktop widgets (started by lite-widgets)
lite-clock --mcp                                   # the MCP server, no window
```

## Use

- Left and Right change tab; `n` or `+` adds; on Timers, Space starts or stops the stopwatch and `l` takes a lap. In dialogs Enter confirms, Esc cancels.
- What rings shows at the top of every tab, with Snooze and Stop. Closing the window keeps the process while something is left to ring.
- The window goes down to 340 x 420 px. Up to 700 px wide the tabs show icons only; editors open as a page with Back and Esc.
- Desktop widget: Alarms & timers (2x1, 2x2, 4x2).
- On a touch screen a tap is a click and a finger held still and lifted is a right click.

## Files and settings

In `~/.local/share/lite/clock/`: `clock.db` (SQLite), `window.txt` (tab and stopwatch), `next-alarm` (read by the bar's clock menu).

## Messages

On `$XDG_RUNTIME_DIR/lite/lite-clock.sock`: `show [tab]`, `refresh`, `pins`.

## MCP

LiteAura's tools, on the window's database ([docs/mcp.md](../../docs/mcp.md)); the server's instructions are in `mcp/instructions.md`:

- `clock_alarm`: create, list, delete, toggle or update alarms.
- `clock_timer`: start, list, cancel, pause, resume or extend timers.
- `clock_world`: add, list or remove cities.
- `clock_time_in`: the time now in a city or time zone (read only).

The first three are marked destructive. With no app running, a new alarm or timer starts `lite-clock background`.

## Needs

A Wayland compositor. For sound, one of `pw-play`, `paplay` or `aplay`.

## Build

```sh
cargo build --release -p lite-clock
cargo test -p lite-clock
scripts/package.sh lite-clock
```

See [docs/apps.md](../../docs/apps.md#lite-clock). Licensed under GPL-3.0, like LiteAura.
