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
