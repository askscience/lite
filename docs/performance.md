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
| launcher, full (up to 0.1.9; [now](#launcher-and-the-bars-menus-020)) | 28 ms | 7 to 11 ms |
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
| lite-files | 0.8 ms | 0.19 ms | 3.7 MB | +1.4 MB (4.9 MB), see below |
| lite-files, with the window | 3.3 ms (800 MHz) | 0.86 ms (800 MHz) | 4.4 MB | 9.9 MB in all |
| lite-feeds | 3.3 ms | 1.36 ms | 4.2 MB | 10.0 MB in all (with the window) |
| lite-editor | 0.7 ms | 0.15 ms | 4.0 MB | 8.4 MB in all (with the window) |
| lite-reader | 11 ms | 4.3 ms | 4.8 MB | 13.4 MB in all (with the window) |
| lite-mail | 3.6 ms | 1.45 ms | 5.3 MB | 12.1 MB in all (with the window) |

Binary growth is against the same tree without the servers. For lite-files the
growth is against a window that did not call the core yet (the skeleton of
2026-12-20): most of the 1.4 MB is the Files core the window now shares
(tokio, zip, tar, flate2 for the archives), not the 14 tools. With the finished
window the binary is 9.9 MB; its second row was measured on the same laptop
held at 800 MHz by its thermal limit, so its times are not comparable with
the rows above. Most of the RSS is
the binary's own pages (file pages, shared with a running window of the same
app); the private memory is 0.3 to 0.5 MB, except Clock: 1.2 MB of its binary's
relocated read-only data (chrono-tz's tables, written once at start by the
dynamic loader), which its window pays too. A server runs only while a client
uses it and stops after 60 s idle ([mcp.md](mcp.md#the-client-and-the-lazy-pool)).
Not measured on the netbook yet.

## The dock (lite-dock)

CPU in % of one core, the dock and the sway that shows it, 13 pinned apps, a window open and
music shown. Builds of check.yml in a private headless sway: the development laptop at
1536x960 under SwayFX (15 s for each row), the netbook (Atom N2600) at 1024x600 with sway's
software renderer (30 s).

| | laptop | netbook |
|---|---|---|
| at rest | dock 0.3, sway 0.7 | dock 2.0, sway 1.3 |
| at rest in plain greys, or with reduced motion | 0, 0 | 0, 0 |
| the assistant at work | dock 0.9, sway 2.1 | dock 9.3, sway 5.0 |
| pointer on the dots | dock 0.9, sway 2.0 | dock 8.3, sway 4.9 |
| pointer going over the icons without a pause | dock 8.3, sway 6.3 | dock 49, sway 28 |
| hidden, under a full screen window, or the screen off | 0, 0 | 0, 0 |

- At rest the wave takes 10 steps a second, 6 on two cores or fewer, and only the field's
  rectangle (134x62) is painted and shown; at work and under the pointer 25.
- No step is taken while the last one was not shown, so a screen that is off stops the field
  without a message about it. After work or the pointer the wave needs about two seconds to
  calm down at the lively pace, in plain greys too.
- The dots are written straight into the pixels, without paths: 270 dots paint in 0.06 ms on
  the laptop.
- The ground (shadow, edge and strip) is painted once and copied: under the field alone at
  rest, all of it while the pointer is on the dock.
- An icon that grows is one picture made at its largest size and scaled down by
  `image::blend_scaled`; no size in between is made.
- Hiding moves the surface by its margin and paints nothing.
- Memory: RSS 7.0 MB on the laptop, 7.2 MB on the netbook (private and written: 1.5 MB).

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

## The file chooser (lite-ui)

`lite_ui::filechooser` lists a folder once when it opens (one `read_dir` and
one stat per entry, then the natural sort), keeps the size and date texts of
the rows painted so far, and paints only the visible rows. A damage inside the
list or the sidebar (a scroll frame, a hover) paints straight into the window
buffer, clipped by the damage; only a repaint wider than the list goes through
a layer cut to it (`canvas::clipped`). Measured on the development laptop
(release build, headless sway, 1024 x 600, a folder of 2,000 files,
`LITE_FC_TIMING=1 cargo run --release -p lite-ui --example filechooser -- multi DIR`):

| | Laptop |
|---|---|
| Open (list and sort 2,000 entries, warm dentries) | 1.7 to 5.6 ms |
| First frame after start (fonts, theme, listing, paint) | 6 ms warm, 10 to 17 ms with a cold icon cache |
| First full paint (1024 x 600) | 1.9 to 2.3 ms |
| Scroll frame (the list, 621 x 406) | 0.8 to 1.0 ms mean, 1.3 ms max (1.35 to 1.9 ms through a layer) |
| Hover frame (two rows) | 0.1 to 0.5 ms (1.4 ms through a layer) |
| Hover frame (two sidebar rows) | 0.2 to 0.4 ms |
| RSS / PSS of the demo window | 14 MB / 11 MB |

The netbook is about ten times slower on these paths, so a scroll frame stays
near 10 ms, inside the 16 ms budget. The built-in strings of the 26 languages
add 34 KB to a binary that uses the chooser. The chooser has no thumbnails
(LiteAura's picker showed live ones for images): file type glyphs only.

## Files (lite-files)

The window lists a folder in one pass (`read_dir`, one `stat` per entry, the
item count of the first 24 subfolders), sorts it once and keeps the order; a
frame paints only the rows (list) or cells (gallery, laid out once per folder
and width, looked up by binary search) inside the damaged area, with the size
and date texts made once per row. Slow work runs in two threads: thumbnails
and picture sizes (the queue is replaced by what is on screen at each frame,
so scrolled-past items are never made) and file operations, archives, search,
Recent, drives and folder sizes. Page sheets and their shadows are drawn once
per size and copied. Measured on the development laptop (i9-9980HK, release
build, headless sway at 1024 x 600):

| | Full clock | Held at 800 MHz |
|---|---|---|
| First frame, empty home, cold / warm | 10 / 40 ms | 70 / 60 ms |
| First paint | 7 to 23 ms | 20 to 25 ms |
| VmRSS / PSS, empty home | 19 to 21 / 16 to 18 MB | same |
| List a folder of 2,040 entries | 5.3 ms | 19 ms |
| Scroll frame, list of 2,040 (1048 x 496) | 2.3 to 10 ms (before the row copy) | 4.2 ms median, 4.5 ms p90 |
| Scroll frame, gallery of 2,040 pages (1048 x 526) | 4.7 to 8.4 ms (before) | 5.6 ms median, 6.3 ms p90 |
| VmRSS with the 2,040 entries, list / gallery | 20.8 / 21.5 MB | 21.9 / 23.9 MB |
| VmRSS after a folder of 9 pictures' thumbnails | 29.3 MB | 34.7 MB |
| Thumbnail of a 1600 x 1200 JPEG (DCT scaling) | 8 to 12 ms | 40 to 63 ms |
| Thumbnail of a 1920 x 1080 PNG | 17 ms | 62 to 88 ms |
| Thumbnail of a PDF page (`pdftoppm`) | 18 ms | 100 ms |
| Thumbnail of a video frame (`ffmpeg`) | 146 ms | 767 ms |
| Thumbnail read back from the disk cache | 2.7 ms | |
| Widgets process (three Recent widgets), VmRSS | | 15.1 MB |
| Widget first paint, 2 x 2 / 4 x 2 / 4 x 4 | | 3.6 / 4.7 / 7.6 ms, then 0.8 to 2.7 ms |

The scroll frames were measured with the window's `debug scroll` message,
twelve 900 px glides each; at full clock a frame got slower along each glide
as the CPU clocked down between 60 Hz frames (its upload, a plain copy, slowed
in step). Three changes, each measured at 800 MHz on the same scroll:

| Change | List frame | Gallery frame |
|---|---|---|
| Before (the body painted through a `clipped` layer) | 13.3 ms | 27.6 ms |
| Body painted straight when the damage stays inside its height | 9.6 ms | 22.5 ms |
| `blend_pixmap_px` copies opaque runs whole; page sheets cached | 4.2 ms | 5.6 ms |

`blend_pixmap_px` is lite-ui's (it copies every window's inside into its
buffer), so every app's frames gain from it. Two thirds of the PSS is the
binary's own pages (8 MB, shared with the widgets process and the MCP server
of the same binary), the rest the heap, glyph and icon caches and the window
buffers (980 x 600 opens larger than Contacts). The netbook numbers are still
to be taken there.

### Share links

The share daemon (`lite-files --share-daemon`) and Gokapi, measured on the
development laptop (release build, 2026-12-21):

| | |
|---|---|
| Daemon with Gokapi stopped: VmRSS / own memory (anonymous) | 5.1 MB / 0.4 MB (the rest are the binary's shared pages) |
| Daemon threads, wakeups while idle | 3 (socket, gate accept, idle timer), none: 0 CPU ticks and 1 context switch in 10 s |
| Gokapi 2.2.4 running idle: VmRSS / PSS / anonymous | 32 MB / 32 MB / 14.6 MB, 15 threads |
| Gokapi idle CPU | 0 ticks in 10 s and in 15 s |
| First link request with Gokapi stopped (start included) | 0.10 s, then 2 ms |
| Gokapi stopped after the last use | 10 min (`LITE_SHARE_IDLE_SECS`), with no download open |

So with sharing on and no visitor the cost is the daemon's half megabyte;
Gokapi's 32 MB are paid only for ten minutes after a link is used. The
netbook has not been measured: its Gokapi start will be slower than 0.1 s.

## HiDPI, text, window bodies and frame pacing (lite-ui)

Changes of 2026-12-21 ([lite-ui.md](lite-ui.md#hidpi-logical-and-device-pixels)):
surfaces drawn at the output's scale (integer, or fractional through
`wp_fractional_scale_v1` and `wp_viewporter`), x-height snapping and a
contrast curve for text, opaque window bodies, animations sampled at the
frame callback's time, and `LITE_UI_TRACE` showing the gap between frames.
Screenshots before and after are in the change's report.

**Moving a window.** A move is compositor work only: no Lite client repaints
(0 CPU ticks for lite-music over every run below, `LITE_UI_TRACE` shows no
frame). What a move costs the compositor depends on whether it has to scale
the client's buffers:

| Machine | Renderer, scale | 60 moves (laptop) / 30 moves (netbook), sway CPU | Before | After |
|---|---|---|---|---|
| laptop, headless sway | pixman, 2 | sway CPU | 18.3 s (31.7 s wall) | 0.85 s (3.7 s wall) |
| laptop, headless sway | GLES2 (GPU), 2 | sway CPU | 0.08 s | 0.09 s |
| laptop, headless sway | pixman, 1 | sway CPU | 0.26 s | 0.38 s (noise: other builds were running) |
| netbook, live session | pixman, 1 | sway CPU | 0.58 s | 0.51 s |

Before, at scale 2 every buffer was 1x and pixman scaled each one on every
composite (the slow path): 20 times the CPU of a move. With buffers at the
output's scale nothing is scaled. With the GPU renderer scaling is free
either way, so the Mac's high CPU on moves came from the renderer, which
lite-session now picks (not from the clients).

**Cost of drawing at scale 2.** Four times the pixels: a Music frame that
repaints the hero artwork (356 x 356 device pixels) takes about 12 ms on the
laptop (loaded by parallel builds) against 2 to 3 ms at scale 1. Machines
with a scale 2 screen have the CPU for it; the netbook (scale 1) runs the
exact code paths of before.

**Text.** The glyph cache keeps the same bytes per glyph (raw coverage; the
curve is applied while blending, one table lookup per pixel), so its memory
is unchanged. `bench` (laptop): "text 30 chars 14px" 0.005 to 0.03 ms with or
without the curve (`LITE_UI_TEXT_PLAIN=1`), no measurable difference. Subpixel
smoothing (`style.text_antialias` `rgb`) costs three bytes per pixel in the
cache, only when chosen.

**Window bodies.** The runtime's opaque base replaces the clearing of the
card area it did before: no added pass.

Netbook (Atom N2600, live session, scale 1, release `bonnell` builds of the
same tree with and without the change; Music with the Discover page; numbers
per frame, paint plus upload):

| | Before | After |
|---|---|---|
| launcher, first open (full 1024 x 570) | 42.6 + 10.0 ms | 42.7 + 9.8 ms |
| launcher, next opens (full repaint) | 12.7 to 14.6 + 3.0 ms | 13.7 to 16.7 + 3.0 ms |
| launcher, second frame of an open (hover, full upload of the other buffer) | 1.6 to 2.3 + 3.1 to 5.3 ms | 1.2 to 2.1 + 5.3 ms |
| Music, list scroll frame (760 x 318) | 23.2 ms avg, 32.2 max | 21.2 ms avg, 27.9 max |
| Music, upload of a scroll frame | 1.5 ms | 1.1 ms |
| dock hide and show | no repaint (layer margin) | no repaint |

The worst stalls left on the netbook, by the traces:

- **Reopening a panel repaints all of it** (13 to 17 ms for the launcher),
  and the next frame uploads the whole buffer again (3 to 5 ms): the overlay
  marks the whole surface on open, and the buffer the compositor still holds
  is the only one up to date. A free buffer is now chosen by how little it
  misses (helps where the compositor gives buffers back early, as the GPU
  renderers do); keeping the picture across an unmap would remove the
  repaint itself.
- **First opens** (launcher 43 ms, Music's first frame 30 to 74 ms) are
  icon and cover loading.

## Glass (lite-ui, SwayFX)

Background blur ([theming.md](theming.md#glass)) costs nothing in the clients
where the compositor blurs (SwayFX on a GPU): they paint their bodies with an
alpha, as before. Where it does not (the netbook), `style.blur` `on` copies a
blurred wallpaper, made once and kept on disk; the default `auto` leaves glass
off there, so the netbook pays nothing unless it is turned on.

Microbenchmarks (laptop, release, one core):

| Step | Time |
|---|---|
| blur of the quarter-size wallpaper (256 x 150, 3 box passes per axis) | 2.55 ms |
| bar slice baked (1024 x 30: enlarge, tint, body) | 0.165 ms |
| dock slice baked and rounded | 0.19 ms |

Netbook (Atom N2600, live session, pixman, 1024 x 600; release `bonnell`
builds; CPU in ticks of 10 ms; memory in KB):

| Process | Run | RSS / anon at start | CPU at start | CPU after 120 s idle |
|---|---|---|---|---|
| lite-bar | glass off (`auto`) | 4864 / 772 | 7 | 9 |
| lite-bar | `style.blur` `on` | 5316 / 1044 | 15 | 16 |
| lite-dock | glass off (`auto`) | 3556 / 656 | 6 | 6 |
| lite-dock | `style.blur` `on` | 4772 / 1064 | 9 | 9 |
| lite-quick (sound panel open) | `on` | 10100 / 3548 | 9 | |

| lite-calculator window | RSS / anon | CPU at start | CPU after 60 s idle | 10 resizes |
|---|---|---|---|---|
| glass off | 7392 / 2188 | 7 | +0 | 17 |
| `on`, `style.window_opacity` 0.7 | 8856 / 2352 | 26 (made the frost file: no cache yet) | +0 | 16 |

- `on` costs no idle CPU: the slices are baked once and copied on repaint,
  as cheaply as a plain fill. About 300 to 400 KB more anonymous memory per
  process (the quarter-size image and the slices). The first process to need
  the frost makes it (about 0.2 s on the netbook) and writes the 150 KB file;
  the others read it.
- A window over the wallpaper copy repaints only when sway's places change
  (a drag ending, a binding that moves it, a new size): one `get_tree` and a
  full repaint, as a resize already costs. Standing still costs nothing; the
  IPC connection is opened only in that mode.
- Laptop, headless sway with pixman, bar / dock RSS: 7072 / 6428 KB off,
  7792 / 6504 KB on.
- SwayFX itself (GPU) blurs in the compositor's shaders: no client cost.

## Input and shadows (lite-ui, 2026-12-21)

**Clicks.** `scripts/click-test.py` starts a private headless sway (pixman) or
SwayFX (gles2 on the Intel render node), runs an app with
`LITE_UI_TRACE_INPUT=1`, clicks with a virtual mouse (`ui/examples/clickbot.rs`,
`zwlr_virtual_pointer_v1` on the compositor's own seat) and counts the clicks
the app reports as acted. Six ways of clicking, 20 each: slow, quick (15 ms),
touchpad taps (no motion before), during a hover fade elsewhere, coming in from
outside the window, and with a 6 px wobble while pressed.

| App, targets | sway 1 | sway 1.5 | sway 2 | SwayFX 2 / 1.5 |
|---|---|---|---|---|
| Music section tabs, before | 114/120 | 97/120 | 113/120 | |
| Music section tabs, after | 120/120 | 120/120 | 120/120 | 120/120 |
| Music Home chips, before | 100/120 (wobble 0/20) | | | |
| Music Home chips, after | 120/120 | | | |
| Calculator keys (+2 header checks), after | 122/122 | 122/122 | | 122/122 |

Causes: a hit list rebuilt by a partial paint without the parts it skipped
(Music's bar, rail; Files' places, folder and columns; Photos' bar, rail,
head, body, viewer and editor bars, dialogs; Theme's sliders and reset
buttons; Chat's history list; see lite-ui.md, "Hit lists and partial paints"),
a press with no hit under it on the header starting sway's move at once (sway
then took the release), and chip rows that took any 4 px wobble for a drag even
when they did not scroll (now: no drag when the row fits, 8 px otherwise).
Fixes cost nothing at idle and nothing per frame: hits pushed before the skip,
or the last list kept in a second `Vec` swapped each paint.

**Shadows.** `canvas::soft_shadow` computes a smooth falloff per device pixel
instead of stacking 2 px rings (4 bands at scale 1, 4 px bands at scale 2).
Cards (menus, panels, windows without SwayFX) take it from the cached frame,
so their cost is unchanged; it is computed directly only at fractional scales
and for the dock. Laptop, release, under load (ratios hold):

| Step | Time |
|---|---|
| old shadow: 4 rings around 600 x 520 | 4.1 to 4.3 ms |
| `shadow` 600 x 520 (same reach, smooth) | 2.2 to 2.6 ms |
| `soft_shadow` around the dock (600 x 70) | 1.2 ms |
| card 320 x 330 / 600 x 520 (cached frame) | 0.53 / 0.9 ms |

Under SwayFX a layer surface is blurred under every pixel that is not fully
transparent, its shadow too, and SwayFX's default blur colors (brightness and
contrast 0.9, noise 0.02) darkened that area: the dock's and the menus' shadows
ended in a hard dark band. sway-swayfx.conf sets them neutral (1.0, 1.0, 1.0,
0), which costs nothing.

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

## A moving background (lite-background)

An animated GIF or WebP plays from a film made once ([apps.md](apps.md#lite-background)).
Measured on the laptop in a headless sway with software rendering (pixman),
`scripts/shell-test.py moving`, 2026-12-23; percent of one core, not yet on the netbook:

| | lite-background | sway |
|---|---|---|
| 480 x 270, a square that wanders, 20 a second, 1024x600 | 0.5 % | 0.8 % |
| 960 x 540, all of it new 25 times a second, 1024x600 | 6.0 % | 4.8 % |
| the same, made for two cores or fewer (10 a second, the screen's size) | 4.0 % | 0.2 % |
| the same, 1536x960 at scale 1.5 | 5.5 % | 9.0 % |
| 1920 x 1080, all of it new 30 times a second, 1024x600 | 12.3 % | |
| covered by a tile or a fullscreen window, screen off, locked, nobody there | 0.0 % | |
| a still | 0 ticks in 5 s | |

| | Resident | Of its own |
|---|---|---|
| a still, 1024x600 | 14.8 to 20 MB | 5.5 MB |
| the 960 x 540 film, 1024x600 | 21.4 MB | 8.1 MB, and 8.9 MB of buffers |
| the 1920 x 1080 film, 1024x600 | 43.6 MB | 15.7 MB, the rest buffers |

Memory depends on the size of a frame, never on how many there are. Making a film: 1.0 s
for a 2.8 MB GIF of 960 x 540, 12 s and 67 MB at most for one of 35 MB, 1920 x 1080, in a
program of its own at low priority that ends with it, while the still is already shown.

- **The canvas is whole pixels.** Copying one pixel as four bytes went through `memcpy` for
  each: 38.8 % for what now takes 5 to 6 %.

## Launcher and the bar's menus, 0.2.0

Netbook, headless sway at 1024x600, 2026-12-23, the same test for every build:
from the request to the first frame, median of eight openings after the first.
"Tone" is `style.content_color` `full`, "greys" is `grey`.

| | 0.1.9 | Tone | Greys |
|---|---|---|---|
| launcher opens | 65 ms | 43 ms | 40 ms |
| launcher, first time after login | 137 ms | 128 ms | 125 ms |
| a letter typed in it | 43 ms, 5 frames | 19 ms, 1 frame | 18 ms, 1 frame |
| an arrow in it | 8.0 ms | 7.8 ms | 7.5 ms |
| sound menu | 95 ms | 79 ms | 71 ms |
| calendar menu | 34 ms | 20 ms | 18 ms |
| network menu | 48 ms | 28 ms | 22 ms |
| weather menu | 44 ms | 26 ms | 19 ms |
| launcher, resident (its own) | 12.9 (3.4) MB | 13.3 (3.2) MB | 13.2 (3.2) MB |
| lite-quick, resident (its own) | 13.7 (3.1) MB | 15.2 (4.0) MB | 14.8 (3.7) MB |

- **A panel opens in one frame, and nothing is drawn at rest**: no frame and no
  clock tick in 6 s, open or closed. Only the calendar draws while open: its
  figure, once a second, about 4 ms.
- **Half of every opening went into nothing**: `panel.menu_backdrop` is a clear
  color, and it was blended over the whole screen. A clear color now returns at
  once, and the loop for translucent ones is counted loops over arrays, which the
  compiler turns into SSE2 lanes (before, half of it went byte by byte). It is in
  `blend_px`, so every program has it.
- **The wide shadow of a menu** reaches 68 px and cost more than the menu itself.
  `widgets::popup_shadow` computes it once around a small body, then copies the
  corners and repeats a row and a column. At a fractional scale it is still
  computed whole.
- **The tone is not waited for.** The menu opens in the tone that window had the
  last time, or in none, and takes the answer in the fade.
- **Most of the sound menu's time** passes before it draws: with a sound server
  it asks `pactl` four times, as in 0.1.9 (here a stand-in script). Its drawing
  takes 29 ms of the 79.

## Top bar and status menus (lite-bar, lite-quick)

Measured on the laptop in a headless sway at 1024x600, release builds, 2026-12-21
(not yet on the netbook; the netbook numbers in [Memory](#memory) are older):

| | First frame | PSS | Idle CPU |
|---|---|---|---|
| lite-bar before (clock, Wi-Fi, battery, volume, chat) | 10 to 100 ms | 3.1 to 3.5 MB | 0 % |
| lite-bar after (workspaces, weather, five chips) | 30 to 40 ms | 3.5 to 3.6 MB | 0 % |
| lite-quick before, hidden / after one opening | | 2.2 / 7.5 MB | 0 % |
| lite-quick after, hidden / after opening several menus | | 2.8 / 8.5 MB | 0 % |

- **The bar polls nothing.** The chips follow rtnetlink, `/dev/rfkill`, the
  mixer (ALSA's control device, or `pactl subscribe` when a sound server runs:
  about 1 MB more PSS in that child), BlueZ's signals (only with an adapter) and
  sway's workspace events. The minute tick reads the Wi-Fi signal and the
  battery: two small files.
- **The weather download is its own program.** reqwest and rustls linked into
  lite-bar cost about 0.5 MB of PSS (4.0 against 3.5 MB) even though the bar
  never runs them: the pages around the code it does run are faulted in with
  them. `lite-bar-weather` fetches one reading into `~/.cache/lite/weather.json`
  and exits, at most every 30 minutes and only with a default route.
- **Menus cost nothing until opened.** lite-quick builds a menu when it opens;
  the Wi-Fi and Bluetooth watchers are threads that wait for D-Bus signals and
  end within 2 s of the menu closing. The calendar asks lite-calendar's MCP
  server once per month shown. The menus' extra memory over the old panel is
  the D-Bus, ALSA and calendar code (about 0.6 MB of text); like every panel,
  the overlay keeps its buffers while hidden.

## Editor (lite-editor)

The text is a `lite_ui::code::Buffer`: chunks of about 4 KB of whole lines,
each counting its newlines when made; where a chunk's lines start is worked out
when one of them is first asked for. A key edits one chunk and brings the chunk
offsets up to date from there; the view repaints the edited row (all rows below
when a line is added or removed), and the highlighter is asked only for the
rows on screen: it restarts from a checkpoint every 32 lines before the edit, a
far jump (a go to line in a 5 MB file) starts from a guess, never from the top.
Find runs per chunk with a cap of 20,000 matches, 80 ms after the last key (300
ms in a big file); the Markdown preview parses 150 ms after typing stops.
Changes on disk come through inotify on the open files' folders, not polling.
Tabs restored from the last session are read only when shown. Measured on the
development laptop (i9-9980HK, release build, headless sway at 1024 x 600):

| | Laptop |
|---|---|
| First frame, an Untitled tab, cold / warm | 20 / 30 ms |
| First frame with a 5 MB, 84,000-line file given on the command line | 25 ms |
| PSS / RSS idle, one Untitled tab | 10.5 / 13.5 MB |
| PSS / RSS with the 5 MB file open, after 300 keys typed | 23 / 26 MB |
| A key in the middle of the 5 MB file (edit, highlight, paint the damage), 300 keys | 0.5 ms mean, 0.6 to 0.9 ms p95, 2.8 ms max |
| Find in 5 MB (to the 20,000 cap; literal or regex) | 2 ms |
| Load a 5 MB text into the buffer | 3.4 ms |
| Idle CPU | 0 (no timer while nothing is due) |
| The widget process (three sizes shown) | PSS 8.4 MB |

The netbook is about ten times slower on these paths: a key in a 5 MB file
stays near 5 to 9 ms, inside one frame. `lite-editor "debug keys N"` types N
characters into the active tab and prints the timings (stderr).

## PDF (lite-pdf)

Pages are rendered by PdfCraft (hayro) on a pool of worker threads (two on
the Atom, three at most), most urgent first: the window lists the pages on
screen on every scroll, at the zoom shown, and the pool drops what scrolled
away. A page first shows its 96 px thumbnail scaled up, then the sharp
render; pages over 3 megapixels come in 512 px tiles. Rendered pages are kept
within 28 MB (about seven A4 pages at 120%; more in a large window, `picture_budget`), thumbnails within 6 MB, both
LRU. Opening reads only the page sizes; text, outline and comments are read
in the background. The heap is trimmed (`malloc_trim`) when the workers go
idle. `LITE_PDF_TIMING=1` prints the timings to stderr. Measured on the
development laptop (i9-9980HK, release build, headless sway at 1024 x 600),
not yet on the netbook:

| | Laptop |
|---|---|
| First frame, a 310-page PDF given on the command line | 4 ms |
| Read it and its 310 page sizes | 3 ms |
| Its page 1 sharp, from start | 49 ms (render 35 ms) |
| A text page at 100% (a 246-page manual, page 2; a paper, page 1) | 5.3 ms; 9.4 ms |
| An image-heavy page at 100% (two brochures) | 61 to 63 ms; 107 to 151 ms |
| The manual's page 1 as a thumbnail, at 100%, at 150% | 32, 18, 20 ms (the first render loads its fonts) |
| PSS idle, no file | 12.4 MB |
| PSS with the 310-page file open, page 1 shown | 49 to 50 MB (anon 40, shmem 10) |
| Idle CPU | 0 (no timer while nothing is due) |
| The MCP server: start, `tools/list`, RSS | 0.8 ms, 0.24 ms, 4.7 MB |

The PSS with a file open is mostly the page cache and PdfCraft's parsed
document (fonts, images of the pages shown); `debug stats` prints the cache
sizes.

## Word, Calc and Impress

Only what shows is laid out for the screen: Word paints the pages in view from
WordCraft's layout, glyph by glyph out of a 3 MB cache
(`lite_ui::glyphs`), and repaints the lines a change touched; Calc finds the
rows and columns in view by binary search and keeps each cell's text until it
changes; Impress draws the thumbnails in view and the stage. Reading, checking
and writing files run on a thread, so the window never waits for the disk. The
heap is trimmed after each. Measured on the development laptop, which was busy
with builds (load average 20 to 40), release build, headless sway at 1024 x 600,
pixman:

| | Word | Calc | Impress |
|---|---|---|---|
| Binary (x86_64, 2026-12-23) | 50.0 MB | 21.1 MB | 17.0 MB |
| PSS idle (its own memory) | 22 to 27 MB (7.4), one page | 19.7 MB (5.4), a chart | 15.5 MB (7.8), 9 slides with pictures |
| After editing | 42 to 50 MB (28), 70 pages | 20.1 MB (11.9) | 20.2 MB (10.1) |
| Idle CPU | 0 ticks in 15 s | 0 in 15 s | 0 in 15 s, also while presenting |
| Repaint of an edit | the header and status: 1.2 ms, plus the line | cell, headers and status: 1.4 ms | the stage: 25 ms |
| The widget (PSS) | | 5.9 MB | 6.4 MB |

Word, a 138-page document: read and checked in 131 ms, first layout 0.7 s, a key
with its layout about 20 ms, .odt written in 93 ms, .docx in 46 ms, PDF in 1.1 s.
WordCraft lays out the whole text after a change; keys typed faster than that
are laid out once.

Calc, a workbook of 175,000 cells: read in 0.76 s with a peak of 136 MB, two
saves of 2.9 s each with a peak of 266 MB. A typed key costs about 1.5 ms of CPU,
an arrow key 9 ms; a key in Impress about 4 ms.

Word on the netbook (Atom N2600, headless sway, 1024 x 600, pixman, the portable
x86-64 build, 2026-12-23):

| | Empty | About 10 pages | About 40 pages | 1,400 paragraphs, 56 tables |
|---|---|---|---|---|
| First frame | 453 ms cold, 120 ms warm | | | 163 to 232 ms |
| PSS | 30 to 31 MB | 44 MB | 57 MB | 116 to 119 MB, 139 to 176 MB while editing |
| Idle CPU | 0 | 0 | 0 | 0 |
| A key (CPU of the main thread) | | 28 ms | 60 ms | about 150 ms |

Over the budgets: the memory (WordCraft with its fonts and dictionaries), and a
repaint of the whole page, 65 to 75 ms. A second run with opaque fills that write
16 bytes at a time (`canvas::fill_px`) gave the same times for a key (21, 56 and
155 ms) and for a whole repaint (69 to 75 ms). A slow machine shows the caret's
page at once instead of gliding there over several full frames
(`Scroll::reveal_page`), and the recovery copy waits 20 times as long as the last
one took, between 5 seconds and a minute (`lite_office::files::recovery_after`);
these two were not measured there. A key in a long document costs the layout of
all its pages: WordCraft keeps the lines of each paragraph and places them all
again.

Calc and Impress there, in the look of 0.2.0 (2026-12-24). The big workbook has
4,000 rows, 12,000 formulas and a chart; the big deck 30 slides with ten photos of
1.5 MB:

| | Calc, start page | Small .ods | Big .ods, .xlsx | Impress, start page | Small .odp | Big .odp, .pptx |
|---|---|---|---|---|---|---|
| First frame | 84 to 142 ms | 206 ms | 93 to 99 ms | 98 to 202 ms | 268 ms | 247 to 283 ms |
| Ready | 0.6 s | 0.3 s | 2.1 to 2.5 s | 0.5 to 0.7 s | 0.7 s | 2.2 to 2.4 s |
| PSS | 20 to 23 MB | 22 MB | 28 to 29 MB | 20 to 21 MB | 21 to 27 MB | 55 to 60 MB |
| Peak while it opens | 24 MB | 24 MB | 45 MB | 23 MB | 29 MB | 147 to 165 MB |
| A key: CPU, paint | | 18, 11 ms | 19, 11 ms | | 78, 53 ms | 134 to 151, 28 ms |
| Paint while scrolling, longest | | 15, 33 ms | 25, 55 ms | | 44, 206 ms | 18, 81 ms |
| CPU and paints in 15 s at rest | 0, 0 | 0, 0 | 0, 0 | 0, 0 | 0, 0 | 0, 0 |

The first start page after a big file takes 4 to 5 s of one core once, on a thread,
for the picture of its first page. Impress reads and scales pictures away from the
window, photos at a fraction of their size (`stage::Stage::patient`): before, the
longest paint while scrolling the big deck was 1.5 to 2.1 s. A key in a text box
paints the stage and its thumbnail again.

## Photos (lite-photos)

The library is held as 20 bytes a photo (id, date, kind, favourite, length)
and laid out once per listing and width into rows found by binary search; a
frame paints only the rows in the damaged area. Thumbnails are asked for the
cells on screen only (the worker's list is replaced on every frame) and come
from the cache Files keeps; a miss decodes the JPEG at a DCT scale. Grid
pixmaps are kept within 12 MB, the viewer's decodes within three pictures and
40 MB (LRU); closing the viewer or the editor drops them and trims the heap,
and pictures get their own mappings (`M_MMAP_THRESHOLD` 256 KB on glibc) so a
freed one goes back to the system. The indexer runs at nice 19 and in the idle
I/O class, sleeps as long as each batch took, and waits in `poll` on inotify
while nothing changes. Measured on the development laptop (i9-9980HK, release
build, headless sway at 1024 x 600) with a generated library of 5,005 JPEGs
(5,000 at 1024 x 768 and 5 at 4000 x 3000, EXIF dates, cameras and GPS:
`cargo run --release -p lite-photos-core --example gen_library`), not yet on
the netbook:

| | Laptop |
|---|---|
| First frame, empty home | 12 to 18 ms (first paint 2.9 to 3.7 ms) |
| First frame, 5,005 photos indexed | 20 ms (first paint 5 ms; the listing 3.4 to 5.2 ms) |
| Indexing 5,005 new photos (EXIF, paced, idle priority) | 3 s, 1 s of CPU |
| PSS idle, empty home / 5,005 photos | 14.2 MB / 23.8 MB |
| PSS after scrolling the whole timeline (grid cache full) | 34.8 MB |
| PSS with the viewer open / after closing it | 39.6 MB / 30.2 MB |
| PSS with the editor open / after closing it | 33.3 MB / 30.2 MB |
| Idle CPU, window open (5,005 photos) | 0 |
| Scroll frame (paint + upload), day / month / year grid | 2.3 / 2.4 / 2.9 ms median, 5.4 / 3.8 / 3.8 ms p90 |
| Thumbnail made, 1024 x 768 JPEG, 256 / 384 px | 3.3 / 10 ms |
| Thumbnail made, 12 MP JPEG, 256 / 384 px | 22 / 27 ms |
| Thumbnail read back from the shared cache | 0.4 to 0.6 ms (1.4 ms in the window, with the crop to the cell) |
| Viewer decode for the 1024 x 600 screen, 1024 x 768 / 12 MP | 4 / 22 ms |
| Viewer decode at 4x zoom, 12 MP (2923 x 2192) | 274 ms |
| Full-size decode, 12 MP | 38 ms |
| Editor preview render (547 x 410, three dials) | 8 to 16 ms |
| Album of 563, search "Oslo", search "2022" | 1.0, 4.9, 1.8 ms |
| Widgets process (three Photo frames), first frame, PSS | 12 ms, 12 MB |
| Widgets process, CPU with slides every 5 and 10 s | 2.3 % (8-step crossfades) |
| The MCP server: start, `tools/list`, RSS | 0.8 ms, 0.33 ms, 4.2 MB |

The generated pictures are smooth gradients, so they compress and decode
faster than camera photos (a 12 MP one is 390 KB here, 3 to 5 MB from a
phone): real decodes are a few times slower, and the netbook about ten times
slower again. `debug stats` prints the decode counts and averages and the
memory held; `LITE_UI_TRACE=1` also prints every decode.

## Reader (lite-reader)

A book is parsed once on open (the core reads the EPUB's spine, the CSS and
the chapter texts); each chapter becomes a `richtext` document and is laid out
into pages on a worker thread. Only the chapter shown and its two neighbours
are kept laid out, so the next page, and the first page of the next chapter,
are always ready when the reader turns. Chapter lengths for the progress are
counted once per book and cached on disk. Covers and pictures are decoded on
another worker at the size drawn, kept in bounded LRU caches; covers are also
cached on disk. Nothing runs while idle: a save waits 800 ms after the last
turn, the library scan runs on start, Rescan and focus (at most every 5
minutes). `LITE_READER_TIMING=1` prints the timings to stderr. Measured on the
development laptop (i9-9980HK, release build, headless sway at 1024 x 600),
not yet on the netbook; a generated 1 MB EPUB of 60 chapters:

| | Laptop |
|---|---|
| First frame, library of five books | 7 to 10 ms (25 to 130 ms with other builds loading the machine) |
| The 1 MB EPUB parsed | 12 ms (37 ms cold) |
| A chapter laid out (750 to 850 lines, 45 to 51 pages) | 2 to 5 ms |
| Its first page on screen, from the click | 15 ms (43 ms cold) |
| Page turn painted | 1.9 ms median, 6.5 ms at most; into the next chapter 1.5 ms |
| PSS idle, library | 20 to 23 MB |
| PSS with the 1 MB book open | 22 to 25 MB |
| Idle CPU | 0 |
| The MCP server: start, `tools/list`, RSS | 11 ms (it opens and migrates the store), 4.3 ms, 4.8 MB |

The binary is 13.4 MB (14,085,064 bytes): PdfCraft (reflow) and the HTTP client (Discover in the
MCP tools) are most of it. `debug stats` prints the chapters laid out (lines and
pages) and whether the layout worker is busy.

## Mail (lite-mail)

The window reads the SQLite cache on the UI thread, 60 rows at a time, and
draws fixed-height rows, so a folder's size changes neither the first frame
nor the memory. IMAP and SMTP run on a small Tokio runtime (one worker thread,
up to four blocking threads); the IDLE sessions wait in the kernel, so the
window takes no CPU while nothing arrives. Each SQLite connection keeps 512 KB
of pages (the default is 2 MB; the window and the worker have one each) and the
worker threads share two glibc arenas: together they took the PSS with a
5,000-message folder from 24.5 to 18.2 MB. `LITE_MAIL_TIMING=1` prints the
start-up time to stderr.

Measured on the development laptop (i9-9980HK, glibc release build, headless
sway at 1024 x 600, `LITE_UI_TRACE=1`), not yet on the netbook, against the
in-process fake IMAP server (`cargo run -p lite-mail-core --features
fake-server --example fake_mail -- --bulk 5000`) with 5,000 messages cached in
one folder:

| | Laptop |
|---|---|
| First frame, cold / warm | 50 to 60 ms / 10 to 20 ms |
| State ready (database, accounts, folders, first page) | 2.4 ms warm, 10 ms cold |
| First paint | 4 to 5 ms warm, 20 to 24 ms cold (icon and font caches) |
| Opening a message, painted | 2.8 ms; its scroll 0.7 to 0.9 ms a frame (only the reader) |
| Changing folder, full repaint | 9 to 11 ms |
| PSS: INBOX / an HTML mail open / the 5,000-message folder with a message open | 15.8 / 16.0 / 18.2 MB |
| Idle CPU, IDLE sessions connected | 0 (no tick in 60 s) |
| Inbox widget (2x2): first frame, PSS, idle CPU | 30 ms, 8.3 MB, 0 |
| The MCP server: start, `tools/list`, RSS | 3.6 ms, 1.45 ms, 5.3 MB |

The binary is 12.1 MB: rustls, the IMAP and SMTP clients, mail-parser and the
image decoders are most of it. The PSS is over the 12 MB window budget: about
9.7 MB are the binary's code pages and 2.4 MB the window's buffers; the netbook
numbers will tell whether the TLS stack needs to be loaded later.

## Music (lite-music, lite-audio)

Three processes: the window, the player (`lite-music --player`) and the
widgets. The player decodes on its own thread and writes to ALSA through the
kernel interface with a 500 ms buffer in four periods, so the CPU wakes about
eight times a second; its loop sleeps in `poll` and publishes its state only
on changes (a listener moves its progress bar from `position` and `at`). The
window repaints only the progress bar's area, four times a second while
playing and shown; the widgets only the progress strip, once a second;
nothing runs while paused. The indexer runs at nice 19 in the idle I/O
class, sleeps as long as each batch took, and follows the folders with
inotify. Covers are decoded by a worker (JPEG at a DCT scale) at the size
drawn, kept within 6 MB, or twice the window's pixels when that is more
(`lite_ui::canvas::picture_budget`: what is on show never throws itself out), and on disk (40 MB); pictures get their own mappings
and the heap is trimmed after a listing and after the network answers
(glibc; two malloc arenas). Measured on the development laptop (i9-9980HK,
release build, headless sway at 1024 x 600, `LITE_AUDIO=null` except where
ALSA is named), not yet on the netbook; the 5,000 songs are generated tagged
MP3s (250 artists, 1,000 albums):

| | Laptop |
|---|---|
| First frame, empty home (`scripts/bench.sh`) | 80 ms cold, 60 ms warm (first paint 30 / 23 ms) |
| First frame, 5,000 songs indexed | 19 to 23 ms (paint 5.4 to 6.2 ms) |
| Indexing 5,000 new songs (tags, paced, idle priority) | 3.1 s, 1.3 s of CPU |
| PSS idle, empty home, offline / online home page | 19 / 20 MB (anonymous 7 / 8 MB) |
| PSS, 5,000 songs: home / Songs, Albums, Artists, search | 25 / 22 MB |
| Idle CPU, window open | 0 (0.3 % in the first seconds while the home page's network answers arrive) |
| Player CPU, MP3 320 kbit/s / FLAC / 128 kbit/s station | 0.3 to 0.7 % / 0.2 to 0.3 % / 0.6 % of one core |
| Player CPU, paused | 0 |
| Window CPU while playing (progress bar) | 0.2 % |
| Widgets CPU while playing (four widgets) | under 0.05 % |
| Player PSS | 4 to 8 MB |
| Widgets process (four sizes): first frame, PSS | 10 ms, 10.7 MB (anonymous 2.5 MB) |
| The MCP server: start, `tools/list`, RSS | 0.9 ms, 0.43 ms, 5.8 MB |

The engine alone (`audio/examples/cpu.rs`, ALSA `hw` at volume 0, the whole
path to the card): MP3 320 kbit/s 0.32 %, FLAC 0.18 %, Vorbis 0.60 %, AAC
0.51 % (glibc); the static musl build for the netbook (`target-cpu=bonnell`)
0.56 % and 0.34 %. At about 11.6 million instructions per second of MP3 the
N2600 should spend 1 to 3 % of a core on an MP3 and less on a FLAC
([audio/README.md](../audio/README.md)). The test station sends a new title
every second, so there the window and the widgets repaint every second; a
real station changes it with the song.

### The look of 0.2.0 on the netbook

Music with a page tone and a head, Atom N2600, a private headless sway (pixman) at
1024 x 600, a release build, eight albums, `night` theme. "Tone" is
`style.content_color` `full`, "greys" is `grey`. Medians, two runs of each:

| | 0.1.9 | Tone | Greys |
|---|---|---|---|
| First paint | 101 ms | 109 to 120 ms | 101 to 105 ms |
| First frame on screen, from the start of the program | | 169 to 173 ms | 167 ms |
| Scroll frame, album page | 20.9 ms | 7.7 to 8.2 ms | 8.1 to 8.2 ms |
| Scroll frame, songs | 20.5 ms | 7.1 ms | 6.7 ms |
| the same before the rows moved | | 22.5 / 24.9 ms | 20.2 to 28.8 / 23.8 to 30.4 ms |
| Frames shown in the same twelve scrolls, album / songs (before) | | 118 / 110 (73 / 60) | 120 / 111 (59 to 74 / 50 to 60) |
| CPU to open an album | | 330 ms | 280 to 290 ms |
| CPU to go home again | | 430 ms | 320 to 330 ms |
| PSS | 28.8 MB | 33 MB | 29 to 33 MB |
| Idle | 0 | 0 | 0 |

What it took:

- **A scroll moves the rows that are there** (`lite_ui::slide`, [how an app uses
  it](lite-ui.md#scrolling)): a `memmove` inside the back buffer, then a paint of the strip
  that came in, of the top and of the scrollbar. The picture is the same as a whole paint,
  pixel by pixel: a unit test and `LITE_UI_CHECK_SCROLL=1` compare them.
- **A page is one opaque fill**, its tone in runs of rows with one colour each; in greys the
  ground is flat.
- **`canvas::clipped` paints in place** when the clip is whole rows, and only otherwise in a
  copy that goes back.
- **Round boxes** are plain rectangles with four small corners; nothing as large as a card
  goes through the path rasterizer.

The first paint is still above the 50 ms budget, as in 0.1.9: covers and glyphs are read
the first time.

## Desktop widgets (lite-ui `widget` and `backdrop`)

A picture ground is made once per picture, size and theme on a worker thread and then
copied: 4 bytes per device pixel of the card (a 4x2 card 0.3 MB at scale 1, 0.7 MB at
1.5; a 4x4 one 0.7 and 1.5 MB), shared pages of the surface not counted. One is kept per
card, and the decoded picture is dropped once the ground is made. A plain ground is one
fill and one blended row per pixel row; its color is worked out once per color and theme.

Measured on the netbook (Atom N2600, pixman, 1024 x 600, scale 1, 2026-12-23), one widget
per app on the desktop, GitHub's test build against the release before it. "Own" is
RssAnon, "peak" VmHWM:

| Widget | Own before / now (MB) | Peak before / now (MB) | CPU before / now |
|---|---|---|---|
| Music 4x2, playing | 1.2 / 1.9 | 8.9 / 16.2 | 0.2 to 0.4 % / 0.2 to 0.3 % |
| Headlines 4x2 | 1.3 / 1.9 | 13.0 / 16.2 | 0 / 0 |
| Alarms 2x2, a timer running | 1.9 / 2.0 | 8.3 / 8.4 | 0.2 % / 0.2 % |
| System 2x1 | 0.7 / 0.7 | 4.4 / 4.5 | 0.2 to 0.4 % / 0.3 to 0.5 % |
| Tasks, Today, Inbox | 1.0 to 1.2 / 1.0 to 1.3 | 7 to 9 / 7 to 10.2 | 0 / 0 |
| Photo frame 2x2, 4x2 and 4x4 together | 2.2 / 2.3 | 20.4 / 21.3 | 0 between pictures |
| Continue watching 2x2 and 4x2 | 1.6 / 1.8 | 11.0 / 13.1 | 0 / 0 |
| Reading 2x2 and 4x2 | 1.5 / 2.1 | 11.1 / 12.0 | 0 / 0 |

Paused or with nothing running every widget but System uses no CPU. A playing song
repaints the progress strip once a second; a timer its digits once a second and its ring
only when that has moved by half a pixel.

## Tailscale (lite-settings, lite-tailscale)

Laptop, headless sway 1024x600, release build, 2026-12-21. The netbook has
not been measured yet.

| | |
|---|---|
| `lite-settings tailscale`: first frame, first paint | 15 ms, 5.8 ms (the status follows from the worker) |
| One status probe (LocalAPI reads) | 0.3 to 0.5 ms |
| Settings PSS, Tailscale page open | 8.8 MB (anonymous 3.4 MB) |
| Settings PSS, main page | 8.5 MB; 6.9 MB before the page (all of the difference is file pages of the larger binary: reqwest, rustls and tar for the download; anonymous +0.1 MB) |
| Settings CPU, page open and idle | 0 to 1 tick in 20 s (a 0.3 ms probe every 3 s, no repaint when nothing changed) |
| Settings CPU, panel closed | 0 (nothing is asked) |
| Supervisor (`--tailscale-daemon`), idle | RSS 4.9 MB, PSS 2.7 MB (anonymous 0.4 MB), 0 CPU |
| Private `tailscaled` (userspace), idle, not signed in | RSS 49 MB (anonymous 21 MB), 0.05 % CPU |

The private daemon costs only while the user wants it: Stop ends it and the
session starts nothing when it is off. A machine with its own Tailscale runs
no second daemon.

## Sync (lite-sync)

The release build for the Atom (LTO, 8.7 MB), 2026-12-23, `scripts/sync-test.py --cost`. Off, nothing runs.

| At rest | Netbook | Laptop | Laptop, iroh's public relay |
|---|---|---|---|
| on, nobody paired: resident, its own | 3.0 MB, 0.3 MB | 3.5 MB, 0.3 MB | the same: no endpoint yet |
| CPU, wakeups a minute | 0, 0 | 0, 0 | |
| paired: resident, its own | 9.4 MB, 2.8 MB | 7.9 MB, 0.8 MB | 9.4 MB, 1.7 MB |
| CPU, wakeups a minute, just after an exchange | 0.13 %, 46 | 0.017 %, 38 | 0.15 %, 99 |
| the same, the other away | 0.005 %, 24 | 0.003 %, 25 | 0.35 %, 128 |

| At work | Netbook | Laptop | Laptop, iroh's public relay |
|---|---|---|---|
| a setting until it is on the other (0.7 s of it is the wait for more) | 1.24 s | 0.76 s | 1.01 s |
| CPU for it | 96 ms | 11 ms | 14 ms |
| a pairing code's keys (Argon2id) | 0.42 s, 19.3 MB for that time | | |

Both computers were two processes on one machine, over 90 s on the netbook, 60 s on the
laptop and 40 s with the relay. A relay is held on to while somebody is paired, which is
what its column pays for: a ping every 15 s and a look at the network every 20 to 26 s.
That is why connections to the other computers are not held: with one open, a prototype
of the endpoint woke 88 times a minute instead of 20.

## The sync server

lite-sync-server 0.1.0 from its Debian package, on a small Debian 13 machine (one CPU,
3 GB), 2026-12-23. Two computers on the home network, settings and a theme shared.

| | Not paired | Paired, two computers, nothing changing |
|---|---|---|
| CPU | 0 in 60 s | 37 ms in 11 minutes (0.006 %), with one look round of the computers |
| Wakeups | 0 in 60 s | 25 a minute |
| Memory of its own (anonymous) | 0.25 MB | 0.8 MB |
| Resident, with the program's pages | 2.6 MB | 7.0 MB |
| Network | no socket | one UDP port |
| Disk, data | 32 bytes | 8 KB (four documents) |

- The highest its memory went is 23 MB, for a moment while a code is shown: making keys
  of a code takes 19 MB on purpose.
- The program is 8.0 MB, the package 3.9 MB.
- A change made while the other computer was off was there in the first second after it
  came back, from the server alone.

## Assistant settings (lite-settings, lite-ai)

Laptop, headless sway 1024x600, release build, 2026-12-21, an
OpenAI-compatible test endpoint on loopback. The netbook has not been
measured yet.

| | |
|---|---|
| `lite-settings assistant`: first frame, first paint | 13.6 ms, 5.8 ms (the page fills in from the worker) |
| `lite-settings open` (main page): first frame, first paint | 12.6 ms, 9.9 ms |
| Settings PSS, main page | 9.8 MB (anonymous 3.4 MB) |
| Settings PSS, Assistant page open | 12.2 MB (anonymous 5.3 MB): the worker thread, the snapshot, the model lists |
| Settings PSS, panel closed again | 11.4 MB (the worker sleeps on its channel) |
| Settings CPU, Assistant page open and idle | 2 ticks in 20 s (the local state every 8 s) |
| Settings CPU, panel closed | 0 (nothing is asked) |
| A full repaint of the page | 5 to 8 ms; a hover or the switch repaints only its rectangle |
| lite-chat binary | 5.6 MB, no TLS stack: HTTPS in lite-ai is a switch only Settings turns on (`lite_ai::http::enable_https`), so a workspace build that enables `net` for Settings does not pull reqwest and rustls into the chat |

The page reads the model lists when it opens and after a change, and the
state of Ollama and of the local model every 8 seconds while it is on screen
(every second during a download). The chat reads `ai.json` (a few hundred
bytes) before a turn and when Settings sends `reload`; a remote service costs
it nothing more. On a slow machine or one with less than 7 GB of RAM the
local options say so and offer no download.

## Voice (lite-voice)

Laptop (i9-9980HK, other builds running, load average about 12), static musl
release build with the offline engines (`--features lite-voice/offline`,
`target-cpu=atom`, the C and C++ code at `-march=bonnell`), 2026-12-21. The
netbook has not been measured with this binary yet; Vosk's own Python wheel
there gave a load of 4.9 s, a real-time factor of 0.88 to 1.09 and a peak RSS
of 247 MB with the small Italian model, fed in 30 ms frames (lite-voice feeds
250 ms, which on the laptop is four times faster for the same audio).

| | Laptop |
|---|---|
| lite-voice binary, stripped (Vosk, Kaldi, OpenFst, OpenBLAS, CLAPACK, eSpeak NG, reqwest, rustls) | 22.8 MB |
| eSpeak NG data, 26 languages (`share/lite/voice/espeak-ng-data`) | 12 MB |
| Daemon idle, no model | RSS 4 MB, 0 CPU ticks in 5 s; exits after 180 s (minimal tier) or 600 s with nothing loaded |
| Daemon with the small Italian model loaded | RSS 169 MB |
| Daemon after the idle unload | RSS 16 MB, no model |
| Load of vosk-model-small-it-0.22 | 0.40 to 0.41 s (Python glibc wheel: 0.32 s) |
| `transcribe` k1, k2, k3 (Italian, 16 kHz) | real-time factor 0.081, 0.086, 0.059 (wheel: 0.06 to 0.08), all three word for word |
| `transcribe` peak RSS | 191 to 213 MB (wheel: 265 MB) |
| `listen --once` from a WAV at real pace (k2) | text, partials on the way, ended 6.16 s after the start of a 6.0 s clip |
| `listen --once` from a WAV as fast as it reads (k3) | 1.44 s in all, model load included |
| `listen --once`, silence | "nothing heard" after 8.07 s, 0.51 s of CPU |
| `say`, three Italian sentences into a file | 0.019 s for 7.06 s of audio (22,050 Hz) |

Nothing is loaded while idle: the daemon starts on the first request, loads
the model while the microphone is already recording (the first words are not
lost), and drops it after `unload_seconds` (60 s on the minimal tier, 300 s
mid, 600 s strong). eSpeak NG keeps no model in memory.

### Faster Whisper (lite-voice-whisper)

2026-12-27, eleven seconds of English (`jfk.flac`, Whisper's own sample), int8, the words
right on all; the same static file ran on Debian 13, Fedora 45 and Alpine 3.25.

| Machine | Model | Load | Whole utterance (beam 5) | While speaking (beam 1) | Memory |
|---|---|---:|---:|---:|---:|
| Core i3-4130 (2 cores, AVX2) | tiny | 0.2 s | 0.8-1.0 s | 0.7 s | 168 MB |
| Core i3-4130 | small | 0.8 s | 4.7 s | 3.9-4.5 s | 522 MB |
| AMD E1-2500 (2 cores, AVX, 1.4 GHz) | tiny | 0.7 s | 5.4 s | 4.7-5.0 s | 168 MB |

One thread per core: with the second threads too tiny takes 1.2 s on the i3, small 4.4 s.

### Piper (lite-voice-piper)

The helper is a separate download, so lite-voice itself grew only by the
voice catalogue and the NFD tables (22.8 to 23.1 MB stripped, laptop
build of 2026-12-21). Without Piper chosen nothing of it is on disk or in
memory; with it, the helper runs only from the first sentence to the end
of the idle time, and its threads do not spin while it waits.

| | Laptop |
|---|---|
| `lite-voice-piper` 2 (ONNX Runtime 1.24.4 with the planner patch, CPU, standard operators, static musl, stripped) | 18.1 MB; the download (zip) 6.7 MB |
| ONNX Runtime build on Alpine (`voice/native/piper.sh`, 16 threads) | about 35 minutes with other builds running, 1.1 GB of build tree and sources (deleted after) |
| `say`, one Italian sentence, `it_IT-riccardo-x_low`, helper start and model load included | helper 1: 8.75 s for 2.79 s of audio (load average 10 to 14 from other builds); helper 2 with the optimized graph: load 0.25 s |

Netbook (Atom N2600, 2 cores / 4 threads, 0.9 GiB), `it_IT-riccardo-x_low`,
2026-12-22, page cache warm. Helper 1 is lite-voice 0.1.4's; helper 2 has
the planner patch and loads the optimized graph (docs/voice.md).

| | Helper 1 (0.1.4) | Helper 2 |
|---|---|---|
| Loading the voice (helper start to `ready`) | 20.1 s: env 0.13, model read 0.6, graph optimization 2.3, memory planner 16.9 | 1.02 s from `<voice>.ort` (env 0.13, read 0.43, planner 0.15, the rest kernels and weights); 3.0 s from the `.onnx` |
| `lite-voice say "Ciao, sono Lite."` (1.4 s of audio), all included | 21.8 s (0.1.4's lite-voice) | 2.1 to 2.4 s; 3.9 s before the graph is optimized |
| Two sentences, 4.6 s of audio, all included | | 4.6 s |
| Optimizing the graph (`--optimize`, right after the download) | | 3.4 to 3.7 s, a 27.8 MB `.ort` |
| Synthesis, real-time factor | 1.05 to 1.10 (2 threads, arena), 1.16 to 1.22 (2 threads, no arena: 0.1.4 on the netbook) | 0.77 to 0.81 (4 threads, arena) |
| Peak RSS of the helper | 113 to 124 MB | 121 MB |

The sound is bit for bit the same with either helper (compared with the
noise scales at 0). Earlier, the official Piper binary: x_low 1.1 to 1.45
times real time and about 217 MB; eSpeak NG 0.14 s for a sentence. On the
netbook Piper stays an option (x_low and low, "slow on this machine"),
eSpeak NG the default.

## Terminal (lite-terminal)

One process holds every window, tab and pane; the PTY masters are
non-blocking and polled in the window's own loop, so idle shells cost
nothing and no thread waits on them. The emulator keeps 16-byte cells and
compacts each line that scrolls off into its text and style runs (5000 lines
by default). Each frame repaints only the rows the emulator marked and the
rows the cursor left or reached; while output arrives, painting follows the
frame clock, so a flood costs one paint per frame whatever its size.

A flood is read in slices of at most 128 KB and 8 ms; a slice that stops on
the budget (more is waiting) is followed by a rest as long as the slice took,
so the terminal takes about half a core and the compositor, the other apps
and a key press keep their turn. The rest is woken to the millisecond
(lite-ui's poll counts whole milliseconds, so the wake time is rounded up,
never down to a busy loop). Short lines are the costly case (`yes` scrolls
65,000 lines per 128 KB), hence the time bound.

Measured on the development laptop (i9-9980HK, release build, headless sway
at 1024 x 600, one tab), not yet on the netbook:

| | Laptop |
|---|---|
| First frame (`scripts/bench.sh`) | 140 ms cold, 50 ms warm (first paint 42 / 14 ms) |
| PSS, one tab, idle / after 5000 lines of scrollback | 9.7 to 10.7 MB / 13.0 MB |
| Idle CPU, window open | 0 (no wake-ups) |
| `cat` of a 30 MB text file | 1.1 to 1.5 s, 0.6 to 0.8 s of CPU, a frame every 16 ms (1.0 to 1.4 ms paint, the whole pane) |
| `yes` | the terminal about 60 % of a core, `yes` 45 %, sway under 1 %; 33 frames a second |
| Ctrl+C during `yes` | the program ends 20 to 60 ms after the key |
| The MCP server: start and `initialize`, `tools/list`, RSS | 7 ms, 3 ms (1.7 KB of tool schemas), 3.6 MB |

The laptop's numbers spread widely while other builds ran (the same `cat`
took 5 to 19 s with every step, paint included, 5 to 15 times slower: the
CPU was throttled), so the table keeps the runs on a quiet machine.

## Store (lite-store, lite-polkit-agent)

Opening the store must not wait for the catalogue: a Debian-sized AppStream
catalogue (about 4,000 components, 6 MB of YAML) takes far too long to parse at
every start on the netbook. So:

- The window paints at once; a worker thread opens the index
  (`~/.cache/lite/store/index-<lang>.bin`, the entries only, names in the
  user's language) and the page fills in when it is there. The index is built
  once and again only when a catalogue file changes (paths, sizes, times);
  descriptions, screenshots and releases are in a second file read for one app
  at a time.
- Lite's own catalogue is fetched at most every six hours; the indexed copy is
  replaced only when its content changed, so a warm start never rebuilds.
- Screenshots and remote icons are fetched and decoded only when on screen, on
  a thread that ends after 30 s idle; JPEGs are decoded at a reduced DCT scale,
  at most 640 px wide, and kept on disk that size (60 MB, oldest out); 8 MB of
  decoded pictures stay in memory.
- Nothing runs while the window is idle: no timers, no polling of the package
  service (an operation's progress comes as D-Bus signals).
- The polkit agent is one thread blocked on the system bus; the password dialog
  is a separate process that exists only while it asks.

Measured on the development laptop (release build, headless sway at 1024 x
600, a synthetic 4,000-component DEP-11 catalogue from
`apps/store/core/tests/large.rs`, other agents' builds running), not yet on the
netbook:

| | Laptop |
|---|---|
| First frame | 3 to 17 ms |
| Index build, 4,000 components (worker) | 300 to 360 ms quiet, 1.8 s under load; XML 280 ms |
| Index load, warm start | 5 to 22 ms |
| Search over 4,000 entries | 0.5 to 4 ms |
| Index files | 3.3 MB (DEP-11), 2.2 MB (XML) |
| PSS, home page | 19.7 MB warm, 32 MB right after a cold build |
| Idle CPU, window open | 0 (no wake-ups); 3 threads |
| lite-polkit-agent, idle | 2.1 MB PSS, one thread, no wake-ups |
| The MCP server: start, `tools/list`, RSS | 3 ms, 0.6 ms, 4.1 MB |

## On-screen keyboard (lite-keyboard)

- Hidden, it only waits: no sway subscription, the dictionary dropped 20 s
  after hiding. Shown, nothing repaints until a key or the pointer moves; a key
  repaints its cap, an answer its three slots, the slide moves the surface by
  its margin and draws nothing.
- Dictionary loading and ranking run on their own thread, asked only for the
  newest word. A loaded dictionary is a few buffers (one for all the letters)
  instead of an allocation per word, which musl makes slow.

Measured on the development laptop (the static bonnell build, headless sway on
pixman at 1024 x 600, other agents' builds running), not yet on the netbook:

| | Laptop |
|---|---|
| Binary, package | 7.2 MB, 3.4 MB (rustls for the dictionaries' HTTPS included) |
| Memory hidden (RSS, private) | 6.4 MB, 2.6 MB |
| Memory shown with a 40,000 word dictionary | 11.7 MB, 5.4 MB |
| Idle CPU, hidden or shown | 0 |
| Opening, dictionary load on the worker included | about 0.2 s of CPU |

## Moving windows under SwayFX

A window with blur moved without pause over others, MacBook Pro (UHD 630,
3072x1920 at scale 2), refreshes missed at 60 Hz, app CPU about 0 throughout:

| | Calculator | Music | Browser |
|---|---|---|---|
| SwayFX 0.5.3 as released | 30 to 44 % | 50 % | 50 % |
| with Lite's patches (packaging.md#swayfx) | 5 % | 50 % | 50 % |
| patches and `90-lite-gpu-clock.rules` | 0 to 1 % | 0 % | 0 % |

50 % is a steady 30 fps. The last rows need both changes: the released SwayFX
still missed 35 % at the GPU's 1200 MHz. The rule costs nothing at idle: the GPU
sleeps 97 % of the time with and without it.

## Motion (lite-ui)

2026-12-23, lite-tasks and lite-settings in a private headless compositor,
`scripts/motion-test.py`; before is the same step without motion, one frame.
"First" is the frame that paints the finished picture, the others only blend
([lite-ui.md](lite-ui.md#animations)). p50 is of all frames of a step.

Netbook (Atom N2600, pixman, 1024x600), full rate (16.5 ms between frames):

| | Before | First | p50 | Frames | App CPU before, after |
|---|---|---|---|---|---|
| Menu opens (264x148) | 42 to 74 ms | 69 to 74 ms | 1.2 ms | 12 | 43 to 72, 97 ms |
| Page of Tasks (617x253) | 30 to 32 ms | 53 to 56 ms | 2.5 to 3.3 ms | 9 | 36, 86 ms |
| Page of Calendar (900x551) | 29 to 44 ms | 51 to 56 ms | 7.2 ms | 9 | 44, 135 ms |
| Dialog over its veil (924x564) | 59 to 71 ms | 80 to 125 ms | 9 to 17 ms | 10 | 63, 209 ms |

The same paint takes 42 or 72 ms there with the clock at one step or the next,
with motion or without. Whole-window motion fits a frame, so it is allowed at
first and dropped only when fewer than 18 frames a second come out.

MacBook Pro (3072x1920 at scale 2):

| | Before | p50 | p95 | App CPU | Compositor |
|---|---|---|---|---|---|
| Page, sway on pixman | 8 to 19 ms | 1.2 ms | 11 to 37 ms | 22 to 49 ms | 22 to 28 ms |
| Dialog, sway on pixman | 13 to 16 ms | 4.1 to 4.9 ms | 19 to 49 ms | 62 to 96 ms | 43 to 61 ms |
| Page, SwayFX | | 1.0 to 1.7 ms | 11 ms | 23 to 26 ms | 14 ms |
| Dialog growing, SwayFX | | 5.6 to 8.5 ms | 23 to 30 ms | 99 to 119 ms | 17 ms |

At rest: 0.00 ms of CPU in 2 s, before and after. The copy of the old pixels
lives as long as the motion. Loading blocks step 12 times a second.

## Overview (lite-overview, 2026-12-23)

Six windows on three workspaces and a photo as wallpaper (five windows on the netbook),
each in a private headless session. "Before" is the overview of 0.1.8, which showed only
the windows whole on the screen. First frame: from the message to the first visible
commit, read from the protocol log, which costs some of the time itself.

| | Laptop, SwayFX, 3072x1920 | Netbook, sway 1.12 (pixman), 1024x600 |
|---|---|---|
| First frame, before | 55 to 98 ms | 151 to 181 ms |
| First frame, now | 64 to 73 ms (31 to 56 ms without the log) | 149 to 166 ms |
| The very first one, now | 92 ms | 200 ms (373 ms with the log) |
| Windows with a picture, before and now | those whole on the screen; all | the same |
| Frames of the opening, now | 16 to 18 ms each, windows flying | no flight; the fade is dropped once it proves slower than 33 ms a frame |
| CPU of one opening, before and now | 80 ms; 60 to 90 ms | 100 to 130 ms; 440 to 500 ms (every window is taken and made small) |
| Open and at rest | no CPU | no CPU |
| Closed | no CPU, no wakeups; 6 MB resident (53 before) | no CPU, no wakeups; 7 MB resident (12 before) |

- The laptop slows down to a fifth for seconds when it is hot (a fixed loop took 68 ms
  instead of 13); an opening just then took 150 to 570 ms. 23 warm openings out of 24
  took 31 to 38 ms.
- A flight repaints nothing: the pictures are surfaces the compositor moves. A window
  that changes all the time cost the overview 30 ms of CPU in 3 s.
- On the netbook the pictures of the last opening are shown at once and the windows
  taken after the first frame; waiting for them cost 80 ms.
- A wallpaper seen for the first time is read and darkened on a thread, once: about
  2.5 s of CPU for a 3072x1920 PNG on the netbook, while the windows are there already.

## Scrolling in the everyday apps, 0.2.0

2026-12-24, netbook, 1024x600 in a private headless sway, release build of
51527767911 against 0.1.9. Twenty turns of the wheel down and up over the page; the
median of a painted frame, the frames shown and the CPU of the whole scroll. Two runs
each, invented data. At rest none of them uses CPU (Files 0.8 ms a second in one run of six).

| | 0.1.9 | Full colour | Grey |
|---|---|---|---|
| Calendar, month and coming days | 17.6 ms, 139 frames, 2,890 ms | 7.6 ms, 200, 1,670 ms | 7.3 ms, 200, 1,675 ms |
| Contacts, the list | 13.1 ms, 178, 2,590 ms | 5.9 ms, 200, 1,475 ms | 5.8 ms, 200, 1,440 ms |
| Notes, the open note | 6.0 ms, 199, 1,855 ms | 9.3 ms, 178, 2,170 ms | 8.3 ms, 179, 2,040 ms |
| Files, the pictures | 15.7 ms, 157, 2,890 ms | 5.9 ms, 200, 2,105 ms | 5.8 ms, 200, 2,095 ms |
| Settings, a page | 51.0 ms, 60, 3,205 ms | 7.6 ms, 180, 1,965 ms | 6.9 ms, 179, 1,860 ms |
| Chat, a conversation | 51.0 ms, 60, 3,175 ms | 24.4 ms, 106, 2,850 ms | 13.6 ms, 177, 2,765 ms |

Notes is not the same picture: 0.1.9 opens a note as its source in a narrower pane, now
it opens as a page to read, over the full width. The chat keeps its tone and the box one
writes in while the talk goes under them, so both are painted again with each step; grey
has no tone. Memory (PSS) stays within 2 MB of 0.1.9 in each, 3 MB in Files by the
thumbnails it holds.

## Scrolling at every scale, 2026-12-26

What was wrong: moving the pixels that are there only works by whole device pixels. At a
scale with a fraction (1.25, 1.5, 1.75) a step of one logical pixel is not one, so every step
of every scroll painted the whole page again. Some views never moved their pixels at any scale
(the grid of Calc, code, text areas, page strips, Clock, Recorder), and two apps made pictures
twice: PDF dropped pages it had made ahead, Feeds asked again for the one that was being made.

What changed, almost all of it in lite-ui:

- `Scroll::offset` stands on a grid of whole device pixels, and the views above move theirs.
- A bar that nothing shows through hides the tone under it, so those rows are not painted
  with each step; what stays over a page may be told in several parts, one solid, one not.
- Chat tells the foot of its page in two parts: the talk shows through the first third only,
  so of the box one writes in only the top edge is painted with each step.
- PDF and Feeds count what is wanted and already made as used. Feeds makes a picture once,
  reads its copy on disk at a small scale for a small box, and makes thumbnails at the size of
  the screen's pixels: sharper at 1.5, and copied instead of filtered.
- Rounded corners are drawn from whole device pixels, so they are the same wherever a scroll
  puts them.

Measured on the test server (Debian, four cores, no graphics card), 1280x800 logical, the
wheel turned 15 px every 60 ms. CPU of the app in percent of one core, and frames a second; the
published build against this one. **These numbers are not the netbook's**: they compare two
builds on one machine. sway draws on the CPU here, and its share is not in the table.

| | Scale 1.5, before | after | Scale 1, before | after |
|---|---|---|---|---|
| PDF | 97%, 10 fps | 29%, 42 fps | 9%, 57 fps | 14%, 49 fps |
| Feeds | 151%, 37 | 67%, 48 | 87%, 54 | 55%, 53 |
| Chat, a long talk | 67%, 48 | 31%, 53 | 34%, 54 | 17%, 57 |
| Calc | 55%, 45 | 18%, 49 | 33%, 52 | 11%, 55 |
| Photos * | 92%, 52 | 28%, 52 | 10%, 60 | 14%, 58 |
| Calendar * | 74%, 52 | 33%, 48 | 12%, 58 | 18%, 54 |
| Settings * | 72%, 48 | 33%, 41 | 15%, 55 | 19%, 49 |
| Monitor * | 69%, 45 | 37%, 39 | 26%, 53 | 23%, 49 |
| Store * | 66%, 57 | 35%, 51 | 21%, 60 | 27%, 57 |
| Mail, the list * | 64%, 55 | 15%, 54 | 10%, 58 | 9%, 58 |
| Music * | 56%, 52 | 28%, 53 | 31%, 57 | 16%, 58 |
| Contacts * | 47%, 52 | 21%, 53 | 16%, 55 | 12%, 58 |
| Impress, the strip * | 44%, 59 | 8%, 60 | 23%, 61 | 6%, 62 |
| Word * | 37%, 46 | 29%, 41 | 15%, 55 | 21%, 50 |
| Recorder * | 22%, 17 | 30%, 53 | 14%, 17 | 18%, 58 |

\* Measured in the middle of the work, before and after on a machine that was not equally quiet;
the last steps in lite-ui (the solid bar, the corners) are not in them.

What did not improve:

- At scale 1 the pixels moved before as well: Photos, Calendar, Settings, Store, Word and PDF gain
  nothing there and measured a little higher, by up to 6 points; not looked into further.
- Word gains the least at 1.5, and shows fewer frames than before, as do Settings and Monitor.
- Recorder uses more CPU because it now shows three times the frames.
- PDF used to make pages again under a touchpad (32% at scale 1): 17% now.
- Editor, Notes, Clock, Reader, Tasks and Terminal have no number from before: the content of the test did not
  scroll. After it, Notes takes 35% at 41 fps and Clock 41% at 39 fps at scale 1.5.
- With a new page of Feeds most of its CPU is the thread that makes new pictures (38%): each is
  made once. Over rows already seen the app went from 137% to 32% (touchpad, scale 1.5).

Every moved frame was compared with a whole one (`LITE_UI_CHECK_SCROLL`) at 1, 1.25 and 1.5:
Feeds and Calc are the same, Chat and PDF differ by one level of 255 in under a hundred pixels.

## The thread's first screen

CPU in % of one core on a laptop with two slow cores (AMD E1-2500, Radeon HD 8240) at 1366x768,
each row some seconds long. With the card: lite-thread, then lite-gl.

| | drawn by the processor | with the graphics card |
|---|---|---|
| the hour, or a scene, at rest | 28, sway 8 | 8 + 4, sway 5 |
| the things of the day, one of them moving | 35, sway 7 | 11 + 4, sway 5 |
| from the hour to the things of the day, and a signal | 87, 47 pictures a second | 57 + 6, 50 pictures a second |

- The dots are a list of 16 bytes each. The card draws eight thousand on the whole screen in 2 ms
  there, 6 ms on an Intel HD 4400; the processor rests meanwhile (`ui/src/gpu.rs`, `gl/`).
- The cards of the board are surfaces that the compositor moves and fades (`sprites`), so on
  their way nothing of them is painted. Under both, the picture is painted again only when a word,
  the light of the scene or a card changes.
- The dots of a thing that stands still are kept as they were made. Things on the board move on
  twenty times a second, also while a signal makes the thread move at the screen's pace.
- `lite-gl` takes about 22 MB of its own while the first screen is there, and none after.
- Without a card the same dots are painted by the processor, only in the bands that changed.
