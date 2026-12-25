# lite-calendar

Events in coloured calendars, with repeats, reminders, `.ics` import and export
and CalDAV accounts.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-calendar                    # the window
lite-calendar FILE.ics           # import it
lite-calendar open ID [DATE]     # with that event open
lite-calendar remind             # show what is due, no window
lite-calendar --widgets          # the Today widget
lite-calendar --mcp              # the MCP server
```

## Use

- **Pages**: Month, Week, Day, Agenda (the last one is kept). Today and the
  Calendars panel are under More; New event is in the top.
- **Month**: dots under days with events, the coming days beside it. A press
  selects a day, a double press makes an event, an event dragged onto a day
  moves there.
- **Week and Day**: a time grid (opened at 07:00) under an all-day strip. A
  press on a free hour makes a one-hour event; drag a block to move it, its
  lower edge to lengthen it.
- **Agenda**: 60 days at a time, "Show more days".
- A change to a repeating event asks: this one, this and the following, or all.
- **Search** (Ctrl+F): titles, places and notes from a year ago to two years
  ahead; a series shows once.
- Keys: Left and Right step, Up, Down, PageUp and PageDown scroll, T today, 1 to
  4 the pages, Ctrl+N new event, Ctrl+R reload, Esc back or close; in the editor
  Ctrl+S or Enter saves.
- The **Calendars** panel shows, hides, renames, recolours, deletes and exports
  calendars, imports `.ics` and manages CalDAV accounts.
- Narrow: at 640 px and under the month and the selected day are a pane stack;
  under 620 px the week shows three days. Minimum 340 x 420 px.

**Reminders** are the app's own cards at the top right (up to three, until
closed or opened). The process stays without a window while one is ahead; when
it is not running, the widget process starts it with `remind` at the due time. A
reminder missed while nothing ran shows at the next start.

**CalDAV** accounts sync on their interval while the app runs. It has not been
tested against a real server.

**Widget** Today (2x2, 2x3, 4x3): today's events; 2x3 adds the next six days,
4x3 a mini month. A press on an event opens it.

## Files and settings

- `~/.local/share/lite/calendar/calendar.db`, and `calendar.key` next to it for
  the account passwords.
- `~/.local/share/lite/calendar/view`: the last page.

## Messages

Bus name `lite-calendar`: `show`, `open <event id> [date]`, `import <path>`,
`refresh`, `remind`.

## MCP

`lite-calendar --mcp`:

- Events: `calendar_create`, `calendar_update`, `calendar_delete`
  (`confirm: true`), `calendar_list`, `calendar_get`.
- Calendars: `calendar_calendars`, `calendar_calendar_create`,
  `calendar_calendar_update`, `calendar_calendar_delete` (`confirm: true`).
- Files: `calendar_import`, `calendar_export` (default `Documents/<name>.ics`).
- CalDAV: `calendar_account_add`, `calendar_account_update`,
  `calendar_account_remove` (`confirm: true`), `calendar_sync`.

The server starts `lite-calendar remind` when a reminder is ahead and nothing is
running. Instructions in `mcp/instructions.md`.

## Needs

`fonts`, `lite-icons`.

## Build

```sh
cargo build --release -p lite-calendar
cargo test -p lite-calendar -p lite-calendar-core
scripts/package.sh lite-calendar
```

See [docs/apps.md](../../docs/apps.md#lite-calendar). The port from LiteAura is described in PORTING.md. Licensed under GPL-3.0, like LiteAura.
