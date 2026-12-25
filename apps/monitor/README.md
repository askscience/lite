# lite-monitor

CPU, memory, GPU, temperatures, disks, network, batteries and processes.

Part of the Lite shell; it runs on its own and can be packaged on its own.

```sh
lite-monitor              # the window (a second start reads again)
lite-monitor --widgets    # the System widget
lite-monitor --mcp        # the MCP server
```

## Use

- **Overview**: the processor's live graph, tiles for the rest of the machine
  (including local AI) and the busiest processes. A tile with nothing to read is
  left out.
- **Processes**: a sortable list or tree with search, and the chosen process
  beside it. It can be ended (or force quit, from the menu) after a
  confirmation; the shell, the session, system and other users' processes are
  refused.
- Pause stops the readings. Keys: Ctrl+F search, Ctrl+R or F5 read now, Up,
  Down, PageUp and PageDown in the list, Enter and Esc in the confirmation, Esc
  goes back. A right click on a column head lists the sort orders.
- Narrow: at 640 px and under list and detail are a pane stack. Minimum
  320 x 400 px.
- **Widget** System (2x1, 4x1, 4x2): CPU and memory; 4x2 adds disk, CPU
  temperature, network and battery (or GPU). Figures turn warm from 75 % and hot
  from 90 %. A tap opens the window.

The window reads `/proc` and `/sys` once a second in Overview and every two
seconds in Processes, only while it is on screen; the widget every three seconds
while shown. Measured on an i9-9980HK: Overview 2.1 % of one core, Processes
0.8 %, hidden 0.

## Files and settings

`~/.local/share/lite/monitor/prefs`: the page, the sort and the tree choice.

## Messages

Bus name `lite-monitor`: `show` and `refresh` (both read again), `debug …`
(tests).

## MCP

`lite-monitor --mcp`: `monitor_status` (with `findings`; `detail` adds
temperatures, disks or network), `monitor_processes`, `monitor_kill`
(destructive: the MCP client asks the user, and the same guard applies).
Readings are taken only during a call. Instructions in `mcp/instructions.md`.

## Needs

`fonts`, `lite-icons`. Optional: `nvidia-smi` for NVIDIA's proprietary driver.

## Build

```sh
cargo build --release -p lite-monitor
cargo test -p lite-monitor -p lite-monitor-core
scripts/package.sh lite-monitor
```

See [docs/apps.md](../../docs/apps.md#lite-monitor). The port from LiteAura is described in PORTING.md. Licensed under GPL-3.0, like LiteAura.
