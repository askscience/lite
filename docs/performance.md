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
