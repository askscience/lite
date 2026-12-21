# lite-ui

A small UI toolkit for Wayland clients drawn on the CPU, made for machines without
a usable GPU (an Atom netbook with 1 GB of RAM is the reference). It knows nothing
of the Lite shell: any layer-shell or xdg-shell client can use it.

- `app`: a ready runtime for layer-shell apps. Implement `App` (paint, pointer, keys,
  messages, timers, extra file descriptors), call `app::run`, and get windows,
  damage tracking, frame pacing and a message socket.
- `Canvas`: a drawing target for any rectangle of a surface. Painting code uses
  surface coordinates; calls outside the clip are skipped, so one painting function
  serves full frames and small damaged areas.
- `Text`: ab_glyph fonts mapped from disk and loaded on first use, glyphs cached per
  (weight, char, size), integer blending, cached advances, a fallback font for
  symbols.
- `app`: the runtime for layer surfaces and ordinary windows drawn as rounded cards.
- `icons`, `widgets`: vector icons and the Lite controls (card, rounded window,
  switch, slider, highlight, icon tile, segmented choice, color swatch).
- Controls named after LiteAura's web UI components: `button` (buttons with icons),
  `field` (text field, check boxes, number spinner), `textarea` (a multi-line
  editor with selection and undo), `tabs`, `menu` (select and drop-down),
  `datepicker`, `data` (chips, list rows), `editorial` (headings, hairlines),
  `feedback` (toast, snackbar, progress, badge, empty state), `overlay` (veil,
  popover placement) and `dialog` (dialogs, confirmation).
- `filechooser`: a file chooser drawn inside the app's window (open files, save
  as, choose a folder), with its strings built in for 26 languages.
- `clipboard`: copy and paste through wlr-data-control.
- `picker`, `scroll`: a color picker and gliding scroll with a scrollbar.
- `theme`: every color, size and switch from JSON theme files, with references
  (`@accent/20%`), inheritance and a file watch so edits show at once.
- `i18n`: translations from flat JSON catalogs (LiteAura's format), plural forms,
  placeholders, only the active language read.
- `anim`: time-based animations with easing (`Anim`) and hover fades (`Fades`).
- `Surface`: wl_shm surface with a persistent back buffer, per-buffer damage, up to
  three buffers, RGBA upload with no conversion when the compositor supports
  `ABGR8888`, and frame callbacks for animations.
- `Keymap`: keys through the XKB keymap (kbvm, pure Rust).

```rust
use lite_ui::app::{self, App, Cx, Id, LayerSpec};
use lite_ui::{rgba, Canvas, Text, Weight};

struct Hello { text: Text }

impl App for Hello {
    fn paint(&mut self, _id: Id, cv: &mut Canvas) {
        cv.fill(rgba(20, 23, 32, 1.0));
        self.text.draw(cv, "Hello", 12.0, 20.0, 14.0, Weight::Regular, rgba(255, 255, 255, 1.0));
    }
}

fn main() {
    app::run("hello", |cx: &mut Cx<Hello>| {
        cx.create(LayerSpec::bar(30));
        Hello { text: Text::new() }
    });
}
```

Clients with their own Wayland loop (xdg-shell windows) use `Surface` directly and
route lite-ui's events with `lite_ui::delegate_ui!(State);`.

Full guide: [docs/lite-ui.md](../docs/lite-ui.md). Licensed under GPL-3.0, like LiteAura.
