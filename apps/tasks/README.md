# lite-tasks

Tasks: to-dos with due dates and reminders

Ported from LiteAura's `tasks` plugin: see PORTING.md.

## Narrow windows

The window can be made as small as 320 x 400 px (in sway: Super and the right
button drag). Up to 760 px wide (LiteAura's Tasks window uses the same width)
the rail, the tasks and the open task are a pane stack: the window opens on the
tasks, choosing a view in the rail slides the tasks in, opening a task slides
its detail in, and the header's Back button (or Escape) slides the top pane out;
leaving the detail closes the task. Up to 700 px the header is compact: New task
shows its icon alone.

Wider, the layout is the one it always had: rail, tasks and detail side by side
from 860 px, the detail in place of the tasks with a Back button below that.

## MCP server

`lite-tasks --mcp` serves the Tasks tools to AI clients over MCP on stdin and
stdout (see `docs/mcp.md`); the desktop entry says so with `X-Lite-MCP=--mcp`.
The tools are LiteAura's Tasks agent tools, with the same names, parameters and
results, on the window's `tasks.db`. After a change the window and the widgets
get `refresh`.

- `tasks_add`: add a task or reminder (fields, `quick` words, or several `tasks`).
- `tasks_list`: tasks by view, list, due dates or text, with today's date.
- `tasks_complete`: mark done or reopen (`undo`); a repeating task gets its next one.
- `tasks_update`: change fields, subtasks, position, snooze the reminder.
- `tasks_delete`: delete for good, with `confirm: true` (destructive).
- `tasks_lists`: list, create, update, delete (`confirm: true`) or reorder lists (destructive).

The server's instructions are in `mcp/instructions.md`. Reminders still fire
only while the window or its widgets run, as before.
