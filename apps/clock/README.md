# lite-clock

Clock: alarms, timers, stopwatch and world clock

Ported from LiteAura's `clock` plugin: see PORTING.md.

## Narrow windows

The window can be made as small as 340 x 420 px. Up to 700 px wide (its usual
size) it is compact, as LiteAura's: the Alarms, Timers, Stopwatch and World tabs
show their icons only; wider, they show their names when they fit. Editors
already open as a page over the tab, with a Back button and Escape.

## MCP server

`lite-clock --mcp` serves the Clock tools to AI clients over MCP on stdin and
stdout, without a window (see `docs/mcp.md`). They are LiteAura's agent tools,
with the same names, parameters and results, on the window's database:

- `clock_alarm`: create, list, delete, toggle or update alarms.
- `clock_timer`: start, list, cancel, pause, resume or extend timers.
- `clock_world`: add, list or remove world clock cities.
- `clock_time_in`: the time now in a city or time zone (read only).

The first three can delete, so they are marked destructive. After an alarm or a
timer changes, the widgets and the running app read the data again
(`refresh`); with no app running, `lite-clock background` starts it without a
window, so what was set rings, and it ends when nothing is left to ring. The
instructions the server gives the model are in `mcp/instructions.md`.
