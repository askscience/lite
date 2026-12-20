# lite-ui

A UI library for Wayland clients drawn on the CPU. It has no Lite-specific code:
a new program can use it without lite-core.

## Modules

| Module | What it gives |
|---|---|
| `app` | the runtime for layer-shell apps: windows, input, message socket, loop |
| `canvas` | `Canvas`, fills, rounded rectangles, circles, shadows, fast blends, `clipped` (draw inside a rectangle only, for scrolled content), `round_corners` |
| `text` | `Text`: fonts, glyph cache, measuring, ellipsis, drawing |
| `icons` | hand-drawn vector icons (gear, wifi, speaker, power, moon, ...) |
| `image` | SVG and PNG icon loading at a given size |
| `widgets` | card, `window` (a whole surface drawn as a rounded card), highlight, switch, slider, separator, icon tile, `button`, `icon_button`, `segmented`, `swatch`, `checkerboard` |
| `field` | `TextField`: a one-line text field (typing, cursor keys, delete, allowed chars, length) and its drawing |
| `picker` | `ColorPicker`: saturation and brightness square, hue and opacity bars, keeping the hue on greys |
| `scroll` | `Scroll`: gliding scroll, scrollbar, `reveal` to bring rows into view |
| `theme` | the theme engine: keys, JSON files, references, watching ([theming.md](theming.md)) |
| `anim` | `Anim` (a value moving over time with easing), `Fades` (hover fades) |
| `keys` | `Keymap`, `Key`: keyboard through the XKB keymap (kbvm), key codes |
| `surface` | `Surface`: wl_shm buffers, damage, frame callbacks |
| `color` | `rgba`, `mix`, `fade`, `over`, HSV (`to_hsv`, `from_hsv`) |
| `geom` | `R` = `(x, y, w, h)`, `inside`, `overlaps`, `inflate`, `union` |

It re-exports `resvg`, `tiny_skia`, `wayland_client`, `wayland_protocols` and
`wayland_protocols_wlr`, so apps use the same versions.

## The app runtime

Implement `App` and call `app::run`:

```rust
pub trait App {
    fn paint(&mut self, id: Id, cv: &mut Canvas);                    // required
    fn configured(&mut self, cx: &mut Cx<Self>, id: Id, w: u32, h: u32) {}
    fn closed(&mut self, cx: &mut Cx<Self>, id: Id) {}
    fn pointer(&mut self, cx: &mut Cx<Self>, id: Id, ev: Pointer) {}
    fn key(&mut self, cx: &mut Cx<Self>, key: Key) {}
    fn message(&mut self, cx: &mut Cx<Self>, msg: &str) {}
    fn tick(&mut self, cx: &mut Cx<Self>) {}
    fn animating(&self, id: Id) -> bool { false }
    fn wake_in(&self) -> Option<Duration> { None }
    fn fds(&self) -> Vec<BorrowedFd<'_>> { Vec::new() }
    fn fd_ready(&mut self, cx: &mut Cx<Self>, index: usize) {}
    fn uses_theme(&self) -> bool { true }                            // false: no theme watch
    fn theme_changed(&mut self, cx: &mut Cx<Self>) { cx.mark_all() } // drop cached drawings here
}

app::run("my-app", |cx: &mut Cx<MyApp>| {
    let bar = cx.create(LayerSpec::bar(30));
    MyApp { /* ... */ }
});
```

`run` connects to the compositor, binds the globals, opens the message socket
`$XDG_RUNTIME_DIR/lite/my-app.sock`, builds the app and loops:

1. `tick`: the app advances its animations and marks what changed.
2. Painting: each surface with damage is painted, only inside the damaged area.
3. Waiting: on the Wayland socket, the message socket and the app's `fds`, until
   an event, the app's `wake_in`, or the next frame while something animates.
4. Dispatching: pointer and keys to `pointer` and `key`, datagrams to `message`,
   readable descriptors to `fd_ready`.

Nothing runs while nothing happens: an idle app sleeps in `poll` and uses no CPU.

### Cx

| Method | Does |
|---|---|
| `create(LayerSpec) -> Id` | a new layer surface |
| `destroy(id)`, `exists(id)` | |
| `win(id)` | the `Win` (its `Surface` and layer object), e.g. to change margins |
| `mark(id)` | repaint the whole surface |
| `mark_all()` | repaint every surface |
| `any_shown()` | whether any surface is on screen |
| `mark_area(id, r)` | repaint only `r` |
| `alpha_manager()` | `wp_alpha_modifier_v1`, for fades done by the compositor |
| `pointer()` | which surface the pointer is on, and where |
| `quit()` | leave the loop |

### LayerSpec

`LayerSpec::background(ns)`, `LayerSpec::bar(height)` and
`LayerSpec::overlay(ns, top)` cover the usual cases; the fields (layer, anchor,
size, exclusive zone, margins, keyboard) can be set directly for anything else.

### Command line and messages

```rust
if app::command_line("my-app", &["reload"]) {   // false: a command was sent, exit
    app::run("my-app", init);
}
app::send("other-app", "reload");               // false: not running
```

## Drawing

Painting code uses surface coordinates and paints everything; the `Canvas` stands
for the damaged rectangle only, and calls that fall outside it return early. So
one `paint` function serves a full frame and a 20 x 20 px repaint.

```rust
fn paint(&mut self, _id: Id, cv: &mut Canvas) {
    widgets::card(cv, (16.0, 16.0, 300.0, 200.0), 16.0, rgba(26, 29, 39, 1.0));
    self.text.draw(cv, "Title", 32.0, 44.0, 16.0, Weight::Medium, rgba(232, 235, 242, 1.0));
    widgets::switch(cv, 260.0, 30.0, self.on.value());
}
```

Colors and sizes come from the theme: `theme::current().color("palette.accent")`,
`theme::current().num("style.radius")`. An app adds its own keys with
`theme::register` (see [theming.md](theming.md)).

To repaint less, mark only what changed:

```rust
cx.mark_area(id, lite_ui::geom::inflate(button_rect, 2.0));
```

## Text

`Text::new()` reads nothing from disk until the first character. Each face
(Regular, Medium, Italic, MediumItalic, Mono, MonoBold) is mapped from its font
file the first time that weight is used; characters missing from a face come from
DejaVu Sans. Glyphs are rasterized once per (weight, char, size) and kept.

| Call | Does |
|---|---|
| `draw(cv, s, x, baseline, size, weight, color) -> end_x` | draws one line |
| `width(s, size, weight)` | its width in pixels |
| `fit(s, size, weight, max)` | `s` cut with an ellipsis to fit `max` |
| `advance(c, size, weight)` | one character |

Fonts are looked up in `LITE_UI_FONT_DIR`, then the Roboto folders of Alpine,
Debian and Arch; DejaVu is the fallback and the source of the monospace faces.

## Animations

```rust
let mut a = Anim::new(0.0);
a.to(1.0, anim::NORMAL, Ease::OutCubic);   // start moving
a.value();                                  // where it is now (by the clock)
a.running();                                // still moving?
```

Values follow the clock, not frames: a slow frame skips ahead instead of slowing
the animation. Return `true` from `animating` while one runs and the runtime
paces frames by the compositor's frame callbacks.

`Fades<K>` keeps a hover fade per key: `hover(Some(k))` starts fading `k` in and
the previous one out, `get(k)` gives 0..1, `running()` lists the keys still
moving (to mark their areas).

## Surface without the runtime

lite-chat has its own loop (it can be an xdg-shell window). Such a client creates
`Surface::new(wl_surface)`, calls `resize`, `invalidate(r)` and
`draw(&shm, &qh, animating, |cv| paint(cv))`, and routes lite-ui's Wayland events
with `lite_ui::delegate_ui!(State);`.

## Environment

| Variable | Effect |
|---|---|
| `LITE_UI_FONT_DIR` | a folder searched first for the Roboto files |
| `LITE_UI_TRACE=1` | prints the area and time of every frame on stderr |
| `LITE_UI_SWIZZLE=1` | converts buffers to BGRA even when RGBA upload is possible |
| `LITE_UI_CPU_FADE=1` | panels fade on the CPU even when the compositor could do it |
