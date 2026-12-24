# lite-calendar

Calendar: schedule, list and organize events in the Calendar window

Ported from LiteAura's `calendar` plugin: see PORTING.md.

## Views

Month, Week, Day and Agenda are the pages of the window's top, with the last one
chosen kept for the next start. Each has its dates as a large title, with Previous and
Next beside it. The month shows a dot under the days with events; a press selects a day,
and beside the month stand the coming days from that one (in a narrow window they slide
over it). A double press on a day makes a new event there, and an event dropped on a day
moves to it. Week and Day are a time grid from 07:00 with the all-day strip on top: a
press on an hour makes a one-hour event, blocks are moved by dragging and lengthened from
their lower edge, a weekday's head opens that day. Agenda lists 60 days from the selected
one, with "Show more days". A press on an event opens it; the pointer on it shows Delete.
A change to an event of a series asks whether it goes to this one, this and the following
ones, or all of them.

Search (Ctrl+F) looks in titles, places and notes from a year ago to two years ahead, and
shows a series once: its next event.

The Calendars panel (under More) shows, hides, renames, recolours,
deletes and exports calendars, makes new ones and imports a `.ics` file, and
keeps the CalDAV accounts. Import and export open lite-ui's file chooser over
the window, in `~/Documents` first (export saves as the event's or the
calendar's `.ics` name and asks before replacing a file).

Keys: Left and Right step, T goes to today, 1 to 4 choose the view, Ctrl+N
makes an event, Ctrl+R reads the data again, Escape goes back or closes; in the
editor Ctrl+S or Enter saves and Tab moves between fields.

## Reminders

Reminders fire with the window closed. While one is ahead the app stays
running without a window after its window closes; when it is not running, its
widget process wakes at the next reminder and starts it with `remind` (the way
Clock does for alarms). Lite has no notification daemon yet, so a reminder is
the app's own small card at the top right of the screen ("In 15 min", the
event, its time and place), up to three at a time, until closed or opened;
Open shows the event in the window. A reminder missed while nothing ran is
shown at the next start, as LiteAura's process did.

## CalDAV

Accounts are added, edited, removed and synced as in LiteAura (the password is
encrypted with `calendar.key` next to the database). Sync runs on a thread with
its own database connection; accounts sync on their interval while the app
runs. It has only been tested against the core's code paths, not a real server.

## Narrow windows

The window can be made as small as 340 x 420 px. Up to 700 px the header is
compact: New event shows its icon alone and the four views move into the More
(⋯) menu. In the month view the grid and the selected day are then a pane
stack: a press on a day slides its events in, Back (or Escape) slides them
out. Up to 620 px the week shows three days from the selected one; up to
560 px month cells show dots instead of chips and lists drop the place. The
editor, the panel and the dialogs become full-width cards whose body scrolls.

## Widgets

`today` (2x2, 2x3, 4x3), from LiteAura's `widgets.json`, drawn by
`lite-calendar --widgets`: today's events at 2x2, today and the next six days
grouped by day at 2x3, and the same beside a mini month at 4x3 (today in the
accent, a dot in the colour of a day's first event). Each event has its
calendar's colour bar, title, time and place; what is over today is dimmed and
left out first when rows do not fit, then the latest, and the head counts what
was left out. A press on an event opens it in the window, anywhere else opens
the app. The app sends `refresh` after each change; the widget also reads again
every minute.

## MCP server

`lite-calendar --mcp` serves the Calendar tools to AI clients over MCP on stdin
and stdout (see `docs/mcp.md`); the desktop entry says so with
`X-Lite-MCP=--mcp`. The tools are LiteAura's Calendar agent tools, with the same
names, parameters and results, on the window's `calendar.db`. After a change
the window and the widgets get `refresh` (they reload and plan reminders); when
neither runs and a reminder is ahead, the server starts `lite-calendar remind`,
which waits for it without a window.

- `calendar_create`, `calendar_update`, `calendar_delete` (`confirm: true`): events, with recurrence, reminders and the this/following/all scope.
- `calendar_list` (a period, occurrences expanded), `calendar_get` (a day, or one event's record).
- `calendar_calendars`, `calendar_calendar_create`, `calendar_calendar_update`, `calendar_calendar_delete` (`confirm: true`).
- `calendar_import` (a `.ics` in the home folder, or ICS text), `calendar_export` (to `Documents/<name>.ics` by default).
- `calendar_account_add`, `calendar_account_update`, `calendar_account_remove` (`confirm: true`), `calendar_sync`: CalDAV accounts (these reach the network).

The server's instructions are in `mcp/instructions.md`.
