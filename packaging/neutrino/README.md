# The engine of Neutrino-2

[llama.cpp](https://github.com/ggml-org/llama.cpp) (MIT) with the patches of
[neutrino2-vulkan](https://github.com/danslo/neutrino2-vulkan) (MIT), which teach it
the model's packed weights and add the shaders that read them, for the local model
of Settings › Assistant ([docs/ai.md](../../docs/ai.md#neutrino-2)). One archive for
every distribution on x86-64.

```sh
packaging/neutrino/build.sh OUT      # OUT/neutrino-engine-x86_64.tar.gz
```

- `patches/` are the port's, unmodified, for the llama.cpp commit in `build.sh`;
  `patches/series` is their order.
- It is built twice, on Debian 13 (glibc) and on Alpine (musl); `neutrino-server` is
  a small script that starts the one this system can run.
- The compiler's libraries are inside. Of the system it needs the C library and the
  Vulkan loader and driver.
- Beside the program are llama.cpp's licence, the patches', and the notices of what
  is built in (`licenses.sh`).
- The model is not in it, nor in this repository: it has a licence of its own and
  each computer downloads it from Hugging Face.
- Do not turn off integer dot products (`GGML_VK_DISABLE_INTEGER_DOT_PRODUCT`) as Lite does
  for its other Vulkan engines on Radeons: the patches' shaders need them.

A new one: build it, publish it as `neutrino-engine-N`, then put its address, size
and SHA-256 in `ai/src/neutrino/install.rs`.
