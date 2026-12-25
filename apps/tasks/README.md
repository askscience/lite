# lite-tasks

To-dos with due dates, repeats, subtasks, priorities, lists and reminders.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-tasks              # the window
lite-tasks open ID      # with that task open
lite-tasks --widgets    # the To do widget
lite-tasks --mcp        # the MCP server
```

## Use

- Three panes: smart views with their counts and your lists; the tasks, grouped
  by day, under the quick-add field; the open task, edited in place.
- **Quick add** reads English and Italian: `buy milk tomorrow 9am !high
  #shopping`, also repeats ("every 2 weeks") and "remind me to …".
- Keys: Ctrl+N new task, Ctrl+F search, Ctrl+R reload, Up and Down open the
  previous or next task, Alt+Up and Alt+Down reorder it in a list, Space
  completes it, Delete deletes it, Esc closes what is open.
- Drag the top of the window to move it.
- Reminders show as cards at the top right with Done and "In 10 minutes",
  **only while the window is open**.
- Narrow: at 760 px and under the panes are a stack (Back or Esc to return);
  below 900 px the open task takes the place of the list. Minimum 320 x 400 px.
- **Widget** To do (2x2, 2x4, 4x2): open tasks, those due first; tick the box to
  complete (again at once to undo), press a title to open it. `config.list`
  limits it to one list.

## Files and settings

`~/.local/share/lite/tasks/tasks.db`.

## Messages

Bus name `lite-tasks`: `show`, `open <task id>`, `refresh`.

## MCP

`lite-tasks --mcp`: `tasks_add`, `tasks_list`, `tasks_complete`, `tasks_update`,
`tasks_delete` (`confirm: true`), `tasks_lists` (deleting a list needs
`confirm: true`). Instructions in `mcp/instructions.md`; see
[docs/mcp.md](../../docs/mcp.md).

## Needs

`fonts`, `lite-icons`.

## Build

```sh
cargo build --release -p lite-tasks
cargo test -p lite-tasks -p lite-tasks-core
scripts/package.sh lite-tasks
```

See [docs/apps.md](../../docs/apps.md#lite-tasks). The port from LiteAura is described in PORTING.md. Licensed under GPL-3.0, like LiteAura.
