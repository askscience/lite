# The engine that draws

[stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp) (MIT),
for the image models of Settings › Assistant › Images
([docs/ai.md](../../docs/ai.md#pictures-on-this-computer)), in one archive for
every distribution on x86-64.

```sh
packaging/image-engine/build.sh OUT      # OUT/image-engine-x86_64.tar.gz
```

- The commit is the one LiteAura's settings were measured with, unmodified.
- It is built twice, on Debian 13 (glibc) and on Alpine (musl); `sd-cli` is a
  small script that starts the one this system can run.
- Each has the processor's code for several generations and picks the best at
  start, and Vulkan as a file of its own: where there is no Vulkan loader it
  still draws, slowly, with the processor.
- Beside the program are its licence, ggml's, and the notices of what is built into
  both (`licenses.sh`). `image-engine-1` has these as a file of the release.
- The compiler's libraries are inside. Of the system it needs the C library and,
  for the card, the Vulkan loader and driver.

A new one: build it, publish it as `image-engine-N`, then put its address, size
and SHA-256 in `ai/src/image/local.rs`.
