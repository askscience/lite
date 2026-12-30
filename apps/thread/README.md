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
| `src/talks.rs` | the assistant's chats: a client of lite-chat's private socket (`apps/chat/src/far.rs`), one more screen of it like the phone |
| `core/src/lay.rs` | the first screen: which things stand on the line, and where |
| `src/day.rs` | the four parts of the day and what is in them, from the apps' data |
| `src/light.rs` | the first screen: opening, clumps, sentence, writing, answers, signals |
| `src/signs.rs` | what becomes a signal: sound and light keys, headphones, USB disks |
| `../../ui/src/scene.rs` | the scenes of light, in lite-ui: for a point and a time, how much light |
| `core/src/board.rs` | a screen of widgets: the short JSON it is made of, the grid, the points and strands |
| `src/mcp.rs` | `lite-thread --mcp`: `board_show`, with which the assistant builds a screen, and `light_show`, with which it shows an answer on the first one |
| `src/search.rs` | `web_search`, from LiteAura: DuckDuckGo, or Brave Search with the user's key |
| `src/stage.rs` | the screen: widgets, thread below, sides, corners, keys |
| `src/cards.rs` | the drawing of each kind of widget, in the three looks |
| `src/feeds.rs` | what widgets read from Lite's apps: tasks, photos, weather, maps, music |
| `src/desk.rs` | windows, through sway: each on a workspace of its own, or two side by side |
| `src/notices.rs` | notifications, in place of lite-notifications (same messages, same history) |
| `src/rows.rs` | colours, icons and words of a moment |
| `src/strip.rs` | time, sound, network, battery and power, small on top |
| `src/main.rs` | the surfaces and what the hand does |
| `../../ui/src/thread.rs` | the drawing, in lite-ui: dots, card, names, places |

Messages (`lite-thread MESSAGE`): `show`, `hide`, `toggle`, `search WORDS`, `go`, `step N`,
`ask` (write to the assistant), `chats`, `chat ID`, `listen`, `board` (the last screen), `board JSON`,
`look color|dark|light`, `far`, `near`, `light JSON` (a scene on the first screen), `key volume up` (a key of the keyboard: `volume up\|down\|mute`, `brightness up\|down`, `record`),
`capture JSON` (a recording began or ended, from lite-capture), `wake` (read again whether to wait for the name), `home` (this network is home; `home off`).

lite-chat runs with `LITE_CHAT_ON=lite-thread` in this session: it keeps its engine and opens
no window, and what would show one (Super+C, a notification) comes here as a message.

It is part of the experimental session only (`experimental/`), and is linked with the
branch's own lite-ui, so the published library and apps are not touched.

## On a phone

In Lite's Android app the same program is the home (`LITE_UI_PHONE=1`, `src/phone.rs`): one
window on the whole screen. What opens, what is said aloud and what goes to the assistant is
asked of the Android app, one JSON line each on standard output; the Android app tells the
computer it is paired with, its music, the files that went and the names of the apps with
`phone <json>`. An empty search lists the apps. A finger moves the thread, held it lifts a
thing, quickly sideways it goes to the subject and back.
