# Performance

The shell is made for an Atom N2600 (two cores at 1.6 GHz, no usable 3D driver)
with 1 GB of RAM, where sway itself draws on the CPU. Every choice aims at three
things: little memory, no CPU while idle, small repaints.

## Memory

Measured on the netbook (PSS, which splits shared pages between processes):

| Process | At start | After opening its panel once |
|---|---|---|
| lite-background | 7.2 MB | |
| lite-bar | 2.1 MB | |
| lite-dock | 3.1 MB | |
| lite-launcher | 1.7 MB | 8.4 MB |
| lite-quick | 1.3 MB | 5.6 MB |
| lite-power | 1.3 MB | 5.6 MB |
| lite-settings | 1.8 MB | 9.4 MB |
| lite-chat | 1.6 MB | 2.7 MB |
| lite-theme | 1.6 MB | 8.7 MB |

About 22 MB for the nine at start. Before the split, one shell process took
35 MB and the chat 90 MB.

The biggest saving came from fonts. fontdue, used before, parses the outline of
every glyph when a font loads: about 1300 glyphs for Roboto, 6000 for DejaVu,
some 10 MB per face. lite-ui now maps the font files and lets ab_glyph read
outlines only for glyphs that are drawn; a face loads on first use. The mapped
pages are shared by all processes through the page cache.

The background keeps its picture (output size x 4 bytes) so that a redraw is a copy.
A panel keeps its buffers while hidden, so opening it costs no allocation.

## CPU

- **Idle is free.** Every app sleeps in `poll` until an event, a message or its own
  timer. The bar wakes once a minute for the clock.
- **Damage only.** Painting code runs against a canvas clipped to the changed
  rectangle; drawing outside it returns early. A hover repaints the hovered
  button, a slider drag its row.
- **Compositor fades.** Panels fade with `wp_alpha_modifier_v1`: sway changes the
  opacity and the app repaints nothing. The dock slides by moving its layer
  margin, also without repainting.
- **No pixel conversion.** When sway accepts `ABGR8888`, buffers go out in
  tiny-skia's RGBA order as they are.
- **Integer blending.** Solid fills, rounded rectangles, shadows and glyphs blend
  with integer math, not tiny-skia's float pipeline.
- **Caches.** Glyph bitmaps, advance widths, icons at each size, card frames,
  wallpaper thumbnails: each made once.
- **Theme edits.** When a theme file changes, an app with something on screen
  reads it again and repaints only if the look changed; an app with nothing on
  screen reads it only when it shows again; lite-background, which does not use
  the theme, does not watch. Temporary files written before a rename are
  ignored. 20 changes cost the whole desktop 0.38 s of CPU on the netbook (about
  19 ms each, almost all of it the bar and the dock repainting), against 1.18 s
  when every app read and repainted.
- **Atom build.** The netbook binaries are compiled with `-C target-cpu=bonnell`,
  fat LTO, one codegen unit.

## Measured paint times (netbook)

| Operation | Before | After |
|---|---|---|
| fill the whole screen | 19.1 ms | 2.7 ms |
| translucent rounded rectangle | 3.9 ms | 0.8 ms |
| card with shadow | 21 ms | 1.9 ms |
| large card with shadow | 56 ms | 3.2 ms |
| one icon | 0.154 ms | 0.031 ms |
| buffer upload to sway | 10 ms | 3.3 ms |
| launcher, full | 28 ms | 7 to 11 ms |
| quick panel, full | 62 ms | 8.5 ms |
| settings, full | 94 ms | 15 to 29 ms |
| chat, per key typed | | 2.5 to 7 ms |

`cargo run --release --example bench -p lite-ui` repeats the drawing benchmarks;
`LITE_UI_TRACE=1` prints the area and time of every frame of a running app.

## Icons from the library

Icons are SVG files from the icon library ([icons.md](icons.md)). A glyph is
rendered once per size and color with resvg, kept in memory, and written as a
PNG to `~/.cache/lite/icons/`, so the next start of any app reads the PNG and
parses no SVG. A line glyph is kept as a coverage mask: one rendering serves
every color (hover, disabled, pressed). Painting a frame does no SVG work.

`cargo run --release --example bench -p lite-ui` (a fast x86 laptop; the
netbook is about ten times slower):

| Row of glyphs | SVG (no cache) | disk cache | memory |
|---|---|---|---|
| toolbar, 10 line icons at 20 px | 0.58 ms | 0.16 ms | 0.007 ms |
| 10 FrostedGlass app tiles at 36 px | 33 ms | 0.30 ms | 0.04 ms |
| lite-settings' set previews, 3 x 4 glyphs at 22 px | 5.2 ms | 0.19 ms | |

Start to first frame and VmRSS in a headless sway (same laptop, median of 9
starts; "cold" is an empty icon cache, "warm" the second start):

| App | Before (drawn icons) | Library, cold | Library, warm |
|---|---|---|---|
| lite-bar | 14.5 ms, 4.1 MB | 16.9 ms, 5.9 MB | 15.0 ms, 5.0 MB |
| lite-notes | 15.7 ms, 14.2 MB | 14.7 ms, 15.9 MB | 15.8 ms, 15.1 MB |
| lite-settings | 16.8 ms, 10.7 MB | 18.8 ms, 10.7 MB | 13.4 ms, 9.9 MB |

Most of the RSS rise is the code of resvg and the PNG decoder being paged in
(about 0.6 MB warm, 1.2 MB cold: file pages the kernel can drop and read
again); the private heap grows by about 0.16 MB in the bar. The bar's
first paint goes from 1.3 ms to 1.9 ms with a warm cache (3.6 ms cold); the
settings' first frame is shorter than before, because its dock grid now scrolls
below the fold.

## MCP servers

`lite-<app> --mcp` ([mcp.md](mcp.md)) reads no theme, fonts, icons or
translations and connects to no display; the database is opened on the first
tool call. `scripts/mcp-bench.py` starts each server in an empty home and times
it. On the development laptop (x86-64, glibc release build, median of 15 runs):

| App | Spawn to `initialize` answer | `tools/list` | VmRSS after `tools/list` | Binary growth |
|---|---|---|---|---|
| lite-calculator | 0.5 ms | 0.13 ms | 3.6 MB | +80 KB (4.0 MB) |
| lite-clock | 3.3 ms | 0.55 ms | 5.8 MB | +230 KB (8.4 MB) |
| lite-notes | 2.5 ms | 0.86 ms | 4.6 MB | +156 KB (7.0 MB) |
| lite-tasks | 2.4 ms | 0.86 ms | 4.4 MB | +141 KB (6.6 MB) |
| lite-monitor | 2.2 ms | 0.41 ms | 3.9 MB | +149 KB (4.5 MB) |
| lite-contacts | 2.5 ms | 0.96 ms | 4.3 MB | +208 KB (10.0 MB) |
| lite-calendar | 0.8 ms | 0.37 ms | 4.5 MB | +212 KB (9.2 MB) |

Binary growth is against the same tree without the servers. Most of the RSS is
the binary's own pages (file pages, shared with a running window of the same
app); the private memory is 0.3 to 0.5 MB, except Clock: 1.2 MB of its binary's
relocated read-only data (chrono-tz's tables, written once at start by the
dynamic loader), which its window pays too. A server runs only while a client
uses it and stops after 60 s idle ([mcp.md](mcp.md#the-client-and-the-lazy-pool)).
Not measured on the netbook yet.

## The AI button (lite-dock)

Measured on the development laptop (16 threads, release build, a 44 px button
with a 6×6 grid, sway headless), not yet on the netbook:

| | 60 frames/s (the display) | 30 frames/s (`LITE_DOTS_FPS=30`) |
|---|---|---|
| idle | 0 % CPU, no frame after the first | same |
| processing (thinking dots) | dock 2.1 %, sway 5.9 % | dock 1.0 %, sway 2.9 % |
| tool glyph | dock 2.0 %, sway 5.7 % | dock 1.0 %, sway 3.0 % |
| audio (level every 50 ms) | dock 2.5 %, sway 5.9 % | dock 1.2 %, sway 2.8 % |
| paint per frame (48×48 area) | about 0.10 ms, upload 0.01 ms | same |

- The dots sleep: after the still frame of a state, `animating` is false and
  nothing runs until a message changes something. The error look ends on a timer.
- At 30 frames a second the dock and sway do half the work and the dots, which
  move slowly and ease by elapsed time, look the same. Machines with two physical
  cores or fewer (the netbook) take 30 by themselves.
- Dots are painted straight into the canvas pixels: 9.5, 13.5 and 17.7 µs for 25,
  36 and 49 dots, against 73, 106 and 145 µs with tiny-skia circles under a mask
  (`cargo test --release -p lite-ui bench_paint -- --ignored --nocapture`). The
  whole button paints in 14 µs, its step in 0.4 µs (`bench_orb`).
- The plate is drawn once per size, theme and state into a cached pixmap.
- The dock background under the button (shadow, edge and body layers) is kept
  for the button's frames: on a frame every 16 ms the layers cost about 0.27 ms
  (cold caches, low clock), the copy almost nothing. The frame went from 0.29 ms
  to 0.10 ms, the dock's CPU from 3.3 % to 2.1 %.
- A level message does not paint by itself: the next paced frame shows it.
- Memory: dock RSS 6.1 MB without the button, 6.2 MB with it, 6.3 MB after the
  animations ran (PSS 3.9 MB, 4.0 MB, 4.1 MB).
- lite-settings' preview plays LiteAura's demo loop only while the panel is open
  and the preview is on screen: 2.8 % CPU while visible, 0 % once closed.

## The assistant (lite-chat)

Measured on the development laptop (release build, headless sway 1024×600, the
docked 384×600 panel, the fake service of `apps/chat/tests`), not yet on the
netbook, where the numbers in the memory table above are from the chat before
the assistant:

| | |
|---|---|
| RSS, panel shown, idle | 9.4 MB |
| RSS / PSS after a turn with two apps (Notes, Tasks) | 13.8 MB / 10.5 MB |
| the two MCP servers while running | about 11 MB RSS each (debug builds), stopped 60 s after their last call |
| CPU while idle, panel open, after a turn | 0 ticks in 10 s |
| full repaint of the panel | 5.8 to 10.6 ms |
| a streaming answer (4.3K characters, 150 pieces) | 122 tail frames, 3.9 ms on average, 8.0 ms at most |
| the spinner (40×40) and the status line | 0.15 to 0.2 ms a frame, at most 15 frames a second |

- **Streaming.** The live answer is laid out at most every 50 ms. The part up to
  the last blank line outside a code block is laid out once and kept; only the
  tail is laid out again, and only the lines from the first one that changed
  are repainted. While streaming, the view scrolls with a margin of 0.4 of its
  height, so it does not scroll every frame.
- **The worker thread** sends events through a channel and a wake pipe; the UI
  thread stays in `poll` between them. The pool's reap is a timer, not a thread.
- **Partial repaints keep their hits.** A frame that repaints only a part of the
  card keeps the click areas of the parts it skipped (the header, the composer,
  the thread), so a click is never lost after a hover repaint.
- Request sizes, token by token, are in [chat.md](chat.md#tools-and-tokens).

## Budgets and measuring

The netbook (Atom N2600 1.6 GHz, 2 cores, 953 MB, no GPU, pixman sway) is the
reference machine: every app is measured there, and a change that breaks a
budget is fixed before it is installed. On a faster PC the same numbers become
negligible.

`scripts/bench.sh` runs on the target machine (POSIX sh, busybox is enough).
It starts each app twice, cold and warm, in a temporary HOME and runtime
directory (real data is never touched), and also its widgets process with a
one-widget layout. For each run it reports the time to the first frame, the
first paint, VmRSS, PSS and the CPU used while idle with the window open
(utime + stime over `-i` seconds, default 30). Copy it over and run it:

```sh
scp scripts/bench.sh netbook:/tmp/ && ssh netbook 'sh /tmp/bench.sh'
sh scripts/bench.sh -i 10 lite-notes lite-tasks     # some apps, shorter idle
```

`apps/monitor/core/examples/sample_cost.rs` times each source Monitor reads
(`cargo build --release --target x86_64-unknown-linux-musl -p lite-monitor-core
--example sample_cost`, then run it on the netbook).

### Budgets per app (netbook)

| | Budget |
|---|---|
| First frame, cold | under 150 ms |
| First paint | under 50 ms |
| PSS, app window | under 12 MB |
| PSS, widgets process | under 8 MB |
| Idle CPU, window open | 0 % for apps that show nothing live; under 3 % for live views (Monitor) |
| Interaction frame (hover, click) | under 16 ms |

### Results, 2026-12-20

| App | First frame cold / warm (ms) | First paint (ms) | PSS (MB) | Idle CPU |
|---|---|---|---|---|
| Calculator | 50 / 60 | 31 | 5.2 | 0 % |
| Clock | 80 / 60 | 25 | 7.1 | 0.1 % (the seconds) |
| Clock widgets | 40 | 8 | 4.7 | 0 % |
| Notes | 100 / 90 | 40 | 9.4 | 0 % |
| Notes widgets | 50 | 10 | 3.7 | 0 % |
| Tasks | 100 / 90 | 44 | 8.4 | 0 % |
| Tasks widgets | 50 | 10 | 3.3 | 0 % |
| Monitor | 90 / 140 | 28 | 8.9 | about 3 % (see below) |
| Monitor widgets | 60 | 8 | 2.6 | 0.5 % |
| Contacts | 110 / 90 | 52 cold, 33 warm | 11.7 | 0 % |
| Contacts widgets | 50 | 12 | 6.9 | 0 % |
| Calendar | 110 / 90 | 37 | 9.6 | 0 % |
| Calendar widgets | 50 | 9 | 4.0 | 0 % |

The icon library added about 1 MB of PSS per app (resvg and PNG code pages) and
5 to 10 ms of first paint on a cold icon cache; the disk cache brings warm starts
back.

**Monitor**, the only live view, reads the system every second:

| Step | Before | After |
|---|---|---|
| Repaint of the overview | 34 ms (whole body) | about 9.5 ms (only the figures, charts and rows that changed, as separate areas) |
| Upload to the compositor | 2.4 ms (bounding box) | under 1 ms (only the changed areas) |
| Reading `/proc` and `/sys` | about 40 ms | about 20 ms (each process's command line, owner and name read once, not every second) |
| Idle CPU, overview open | 6.5 % | 2.2 % (measured after start-up: the overview refreshes every 2 s on machines with two physical cores or fewer, `lite_ui::machine::is_slow`) |

Two changes in lite-ui made this possible and help every app: a frame now
repaints up to eight separate damaged areas instead of their bounding box, and
each buffer uploads only the areas it misses.
