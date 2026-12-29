# lite-thread

The desktop as one line. Everything that happened, happens and will happen stands on a
thread of dots at the left of the screen: notes written, files changed, appointments,
open windows, music, notifications. It takes the place of the bar, the dock, the launcher
and the notification boxes, and shows only what it knows: nothing is asked twice, nothing
is moved from where the apps keep it. [docs/thread.md](../../docs/thread.md) explains how
it is used; this page is about the program.

| Part | What is in it |
|---|---|
| `core/` | the moments: reading the apps' own files (`sources.rs`), groups, days and months, places for later, requests, the thread's own small database |
| `src/data.rs` | a worker thread that asks `core` and keeps the index of files |
| `src/desk.rs` | windows, through sway: each on a workspace of its own, or two side by side |
| `src/notices.rs` | notifications, in place of lite-notifications (same messages, same history) |
| `src/rows.rs` | colours, icons and words of a moment |
| `src/strip.rs` | time, sound, network, battery and power, small on top |
| `src/main.rs` | the surfaces and what the hand does |
| `../../ui/src/thread.rs` | the drawing, in lite-ui: dots, card, names, places |

Messages (`lite-thread MESSAGE`): `show`, `hide`, `toggle`, `search WORDS`, `go`, `step N`,
`far`, `near`, `home` (this network is home; `home off`).

It is part of the experimental session only (`experimental/`), and is linked with the
branch's own lite-ui, so the published library and apps are not touched.
