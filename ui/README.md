# aura-ui

A small UI toolkit for Wayland clients drawn on the CPU, made for machines without a
usable GPU (an Atom netbook with 1 GB of RAM is the reference).

- `Canvas`: a drawing target for any rectangle of a surface. Painting code uses
  surface coordinates; calls outside the clip are skipped, so one painting function
  serves full frames and small damaged areas.
- `Text`: fontdue glyphs cached per (font, char, size), integer blending, cached
  advances, fallback font for symbols.
- `icons`, `widgets`: vector icons and the Aura controls (card, switch, slider,
  highlight, icon tile).
- `anim`: time-based animations with easing (`Anim`) and hover fades (`Fades`).
- `Surface`: wl_shm surface with a persistent back buffer, per-buffer damage, up to
  three buffers, RGBA upload with no conversion when the compositor supports
  `ABGR8888`, and frame callbacks for animations.
- `Keymap`: keys through the XKB keymap (kbvm, pure Rust).

The client owns its shell objects (layer-shell, xdg-shell) and routes aura-ui's
events with `aura_ui::delegate_ui!(State);`.

```rust
let mut s = aura_ui::Surface::new(compositor.create_surface(&qh, ()));
// on configure:
s.resize(w, h);
// when something changes:
s.invalidate((x, y, w, h));
// in the loop:
s.draw(&shm, &qh, animating, |cv| paint(cv));
```

Licensed under MIT.
