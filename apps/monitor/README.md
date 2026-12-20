# lite-monitor

Monitor: CPU, memory, GPU and processes

Ported from LiteAura's `monitor` plugin: see PORTING.md.

Two views on one window bar: Overview (cards with live histories: processor,
memory, graphics, temperatures, disks, network, batteries, local AI and the
busiest processes) and Processes (a sortable list or tree with search, and a
detail pane that can end a process after a confirmation). A card the machine
has nothing for is left out: with no readable GPU (an Intel GMA 3600, say)
there is no graphics card and no GPU figure anywhere.

## Readings

The window reads `/proc` and `/sys` once a second in Overview and every two
seconds in Processes, only while it is on screen: a reading waits until the
compositor has shown the frame of the previous one, and sway sends nothing to
a window on a hidden workspace, so a hidden window reads nothing and uses no
CPU. Pause stops the readings; Refresh (also Ctrl+R and F5) reads now. Processes
reads no disks, network or sensors; the guard's verdict on each process is kept
until its command line changes; sensor names are read once (again every 30 s).

Measured on an i9-9980HK (Mac with a T2 chip), 30 s with the window open:
Overview 2.1 % of one core (two thirds of it in the kernel, mostly reading the
SMC's 57 sensors), Processes 0.8 %, hidden 0. The view, the sort and the tree
choice are kept in `~/.local/share/lite/monitor/prefs`.

## Narrow windows

The window can be made as small as 320 x 400 px. Up to 700 px wide the bar is
compact: the two views show their icons alone, the search takes the room left,
Pause stays and Tree and Refresh go into the More menu. Processes is then a pane
stack: the list fills the window with each row's user and PID under its name,
choosing a process slides its detail in, and Back (or Escape) slides it out.
Wider, list and detail are side by side. The overview's cards fall into one
column.

## Widgets

`lite-monitor --widgets` draws the "System" widget (`data/widgets.json`): one
resident process for every placed one, started by the desktop.

- 2x1: CPU and memory, the figure and a meter;
- 4x1: the figures beside bars of the last readings;
- 4x2: taller bars, and under them disk use of `/`, the CPU temperature,
  network down and up, and the battery (or the GPU when there is no battery).

Figures turn warm from 75 % and hot from 90 %. The widget reads every three
seconds while it is shown, CPU and memory alone unless a 4x2 is placed (then
disks, network and sensors too, never the processes). A tap opens the window.

## MCP server

`lite-monitor --mcp` serves live readings to AI clients over MCP (stdio, see
docs/mcp.md). Ported from LiteAura's agent tools:

- `monitor_status`: CPU, memory, GPUs, temperatures, fans, battery, top and
  local AI processes, and plain `findings`; `detail` adds sensors, disks or
  network (read only)
- `monitor_processes`: the top processes, sorted and filtered (read only)
- `monitor_kill`: end one of the user's processes by pid or name (destructive)

Readings are taken only during a call. Unlike LiteAura, `monitor_kill` does not
ask on screen: the MCP client asks the user before a destructive tool, and the
guard refuses the shell, the session, system and other users' processes. After
it, the window and the widgets get `refresh`. The instructions are in
`mcp/instructions.md`.
