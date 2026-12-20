# Building

Needs stable Rust (edition 2021). No system libraries are linked: Wayland is spoken in
pure Rust (wayland-client with its Rust backend), fonts are parsed by ab_glyph,
the keymap by kbvm.

```sh
cargo build --release                        # every crate
cargo build --release -p lite-dock           # one app
cargo test --workspace                       # lite-ui and Markdown tests
cargo clippy --workspace
cargo run --example hello -p lite-ui         # inside a sway session
cargo run --release --example bench -p lite-ui   # drawing benchmarks
```

The release profile is set for small, fast binaries: `opt-level = 3`, fat LTO, one
codegen unit, `panic = "abort"`, stripped.

## Static binaries

Built for musl, the binaries run on any Linux distribution of the same CPU
architecture, Alpine included:

```sh
rustup target add x86_64-unknown-linux-musl
cargo build --release --target x86_64-unknown-linux-musl
```

## For an old CPU

Tell the compiler which CPU to optimize for. For the Atom N2600 of the reference
netbook:

```sh
RUSTFLAGS="-C target-cpu=bonnell" CARGO_TARGET_DIR=target/netbook \
    cargo build --release --target x86_64-unknown-linux-musl
```

A separate `CARGO_TARGET_DIR` keeps those builds from overwriting the normal ones.
A binary built for `bonnell` runs on later x86-64 CPUs too, but one built for a
newer CPU may not run on the Atom.

32-bit x86 builds with `--target i686-unknown-linux-musl`.

## Where things end up

`target/<triple>/release/lite-*`: eight binaries, between 1.7 and 3.9 MB each.
The dock, launcher and settings are the largest because they load SVG app icons
(resvg).
