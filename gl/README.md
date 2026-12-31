# lite-gl

Draws the dots of [the thread's first screen](../docs/thread.md) with the graphics card, on buffers
that the compositor shows as they are.

A Lite program is one static file, and a static program cannot open a graphics driver, which is a
library of the system. So the drawing is in this small program, which `lite_ui::gpu` starts when there
is something to draw and stops after. The two share a list of dots in memory and say a few numbers to
each other on a socket (`src/lib.rs`). It knows nothing of windows, files or the network.

- OpenGL ES 2 on a render node, opened with `libgbm`, `libEGL` and `libGLESv2` by name: any card with
  a Mesa driver, and NVIDIA's own where it has `gbm`. The card is the one the compositor uses.
- A card that is not there or is too slow (it tries six thousand dots at the start), a driver that
  draws with the processor (llvmpipe), a missing extension, a crash or a picture that takes more than
  a second: the program that asked draws the dots by itself from then on, and they look the same.
- It uses the system's C library, because the driver does: there is one for glibc and one for musl,
  both in the `lite-experimental` package (`/usr/lib/lite/lite-gl-gnu` and `-musl`).

`LITE_GL=/path` uses another one, `LITE_GL=none` none.

    cargo build --release -p lite-gl --example speed --bin lite-gl
    target/release/examples/speed target/release/lite-gl 8000      # how long 8000 dots take
