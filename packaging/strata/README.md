# The local model's engine

[Strata](https://github.com/Niko1221/Strata) (MIT) for AMD RDNA1 Radeons
(gfx1010-1012, 8 GB), in one archive that runs on Debian, Fedora, Alpine and
the others: Settings › Assistant downloads it ([docs/ai.md](../../docs/ai.md)).

```sh
packaging/strata/build.sh OUT      # OUT/strata-rdna1-x86_64.tar.gz, some 320 MB
```

- The program is the one of LiteAura's package `liteaura-strata-rdna1`, taken
  by its SHA-256: built there from the pinned commit with the RDNA1 patches.
- With it: the ROCm libraries of Debian 13 (rocBLAS' kernels for these cards
  only), the Python of its server and tools, and the C library. Both programs
  start through that library's own loader, so the system's does not matter,
  musl included. hipBLAS is left out: linked, never called, and it would bring
  1.6 GB of rocSOLVER.
- Of the system it needs the `amdgpu` driver with `/dev/kfd`, and the user
  allowed to open it.
- `licenses/` has the notice of each library.

A new one: build it, publish it as `strata-rdna1-N`, then put its address, size
and SHA-256 in `ai/src/strata_install.rs`.

Without a card `strata --help` may crash as it ends, after answering; LiteAura's
package does it too.
