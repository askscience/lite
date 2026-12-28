#!/bin/sh
# Builds Lite programs against the shared lite-ui library (docs/packaging.md).
#
#   scripts/shared-build.sh [-c CPU] [-t] -o OUTDIR PACKAGE...
#
# -t adds what the headless tests need: OUTDIR/test/lite-lock, which takes a made up
# password, and lite-ui's stand-ins for pointer and keyboard in OUTDIR/examples.
#
# OUTDIR gets the programs, and in OUTDIR/lib what they load from /usr/lib/lite:
# liblite_ui.so, Rust's libstd, and musl's loader and libgcc_s. The same files
# run on every distribution: the loader is ours.
#
# With lite-studio, OUTDIR/lib-host gets the program that runs its plug-ins, twice:
# a plug-in brings the distribution's C library with it, so this one program is
# linked to that, glibc or musl, and not to ours.
#
# The build always runs in one pinned container, so that the library has the
# same symbols wherever and whenever it is made. Changing IMAGE changes them:
# every program must then be released again (scripts/release/ui-abi.py sees it).
set -eu
IMAGE=docker.io/library/rust:1.100.1-alpine3.24
# An old glibc: what is built with it runs on every newer one.
GLIBC=docker.io/library/rust:1.100.1-slim-bookworm
ROOT=$(cd "$(dirname "$0")/.." && pwd)
CPU=
OUT=
TESTS=
while getopts c:to: opt; do
    case $opt in
        c) CPU=$OPTARG ;;
        o) OUT=$OPTARG ;;
        t) TESTS=1 ;;
        *) sed -n '2,20p' "$0"; exit 2 ;;
    esac
done
shift $((OPTIND - 1))
[ -n "$OUT" ] && [ $# -gt 0 ] || { sed -n '2,20p' "$0"; exit 2; }
mkdir -p "$OUT/lib"
OUT=$(cd "$OUT" && pwd)
CACHE=${LITE_SHARED_CACHE:-$HOME/.cache/lite-shared}
mkdir -p "$CACHE/target-${CPU:-generic}" "$CACHE/registry" "$CACHE/git"
engine=$(command -v podman || command -v docker)

pkgs=
for p in "$@"; do pkgs="$pkgs -p $p"; done

"$engine" run --rm -i \
    -v "$ROOT":/src:ro -v "$OUT":/out \
    -v "$CACHE/target-${CPU:-generic}":/target \
    -v "$CACHE/registry":/usr/local/cargo/registry -v "$CACHE/git":/usr/local/cargo/git \
    -e CPU="$CPU" -e IMAGE="$IMAGE" -e PKGS="$pkgs" -e TESTS="$TESTS" -e OWNER="$(id -u):$(id -g)" -e ENGINE="${engine##*/}" \
    "$IMAGE" sh -eu <<'IN'
# g++: lite-mail draws mails with litehtml, and carries the C++ runtime in itself.
apk add -q musl-dev gcc g++ make python3 >/dev/null
# A copy with the same path everywhere (part of the symbols' names), where lite-ui
# can be told to be a shared library without touching the real tree.
mkdir /work
tar -C /src --exclude=./target --exclude=./.git --exclude=./dist -cf - . | tar -C /work -xf -
cd /work
# What programs built now depend on in the library (before the flags below, which
# are not for a tool that runs here).
CARGO_TARGET_DIR=/target/abi cargo run -q --release --locked --manifest-path crates/ui-abi/Cargo.toml -- /work "$IMAGE" > /out/lib/abi
# Compiled always as the same version (crates/ui-abi says which): Cargo puts it into the name
# of every symbol, and a program would find none of them in a library with a newer one.
as=$(sed -n 's/^const COMPILED_AS: &str = "\(.*\)";$/\1/p' crates/ui-abi/src/main.rs)
[ -n "$as" ]
sed -i "/^\[package\]/,/^version = /s/^version = .*/version = \"$as\"/" ui/Cargo.toml
sed -i "/^name = \"lite-ui\"\$/{n;s/.*/version = \"$as\"/}" Cargo.lock
printf '\n[lib]\ncrate-type = ["dylib"]\n' >> ui/Cargo.toml
flags="-C prefer-dynamic -C target-feature=-crt-static -C linker=gcc -C link-self-contained=no"
flags="$flags -C link-arg=-Wl,--dynamic-linker=/usr/lib/lite/ld-musl-x86_64.so.1 -C link-arg=-Wl,-rpath=/usr/lib/lite"
[ -z "$CPU" ] || flags="$flags -C target-cpu=$CPU"
export CFLAGS_x86_64_unknown_linux_musl="-march=${CPU:-x86-64} -mtune=${CPU:-generic}"
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=gcc RUSTFLAGS="$flags"
# A shared library allows no link-time optimization and needs unwinding panics.
export CARGO_PROFILE_RELEASE_LTO=off CARGO_PROFILE_RELEASE_PANIC=unwind CARGO_TARGET_DIR=/target
# A dependency with other features in this build would give another lite-ui.
python3 scripts/ui-features.py
cargo build --release --locked --target x86_64-unknown-linux-musl $PKGS
bin=/target/x86_64-unknown-linux-musl/release
# Those of this call: the folder keeps the programs of earlier ones, maybe of older sources.
cargo build --release --locked --target x86_64-unknown-linux-musl $PKGS --message-format json 2>/dev/null |
    python3 -c 'import json, sys
for line in sys.stdin:
    m = json.loads(line)
    if m.get("executable") and "bin" in m["target"]["kind"]:
        print(m["executable"])' | while read -r f; do cp "$f" /out/; done
cp "$bin"/liblite_ui.so "$(rustc --print target-libdir --target x86_64-unknown-linux-musl)"/libstd-*.so /out/lib/
cp /usr/lib/libgcc_s.so.1 /out/lib/
cp /lib/ld-musl-x86_64.so.1 /out/lib/
strip /out/lib/libstd-*.so /out/lib/liblite_ui.so
if [ -n "$TESTS" ]; then
    mkdir -p /out/test /out/examples
    cargo build --release --locked --target x86_64-unknown-linux-musl -p lite-ui --example typebot --example clickbot --example controls
    cp "$bin/examples/typebot" "$bin/examples/clickbot" "$bin/examples/controls" /out/examples/
    cargo build --release --locked --target x86_64-unknown-linux-musl -p lite-lock --features lite-lock/test-password
    cp "$bin/lite-lock" /out/test/
fi
# Rootful docker leaves root's files behind.
[ "$ENGINE" = podman ] || chown -R "$OWNER" /out /target
IN

case " $* " in *" lite-studio "*) ;; *) exit 0 ;; esac
rm -rf "$OUT/lib-host"
mkdir -p "$OUT/lib-host"
for libc in glibc musl; do
    image=$IMAGE
    [ $libc = musl ] || image=$GLIBC
    "$engine" run --rm -i \
        -v "$ROOT":/src:ro -v "$OUT/lib-host":/out \
        -v "$CACHE/target-${CPU:-generic}":/target \
        -v "$CACHE/registry":/usr/local/cargo/registry -v "$CACHE/git":/usr/local/cargo/git \
        -e CPU="$CPU" -e LIBC=$libc -e OWNER="$(id -u):$(id -g)" -e ENGINE="${engine##*/}" \
        "$image" sh -eu <<'IN'
[ "$LIBC" = glibc ] || apk add -q musl-dev gcc >/dev/null
mkdir /work
tar -C /src --exclude=./target --exclude=./.git --exclude=./dist -cf - . | tar -C /work -xf -
cd /work
# Rust asks for the shared libgcc_s, which a small Alpine does not have: give it the static one.
mkdir /gcc
echo 'INPUT(-lgcc_eh -lgcc)' > /gcc/libgcc_s.so
flags="-C linker=gcc -C linker-flavor=gcc -L native=/gcc -C strip=symbols"
[ "$LIBC" = glibc ] || flags="$flags -C target-feature=-crt-static"
[ -z "$CPU" ] || flags="$flags -C target-cpu=$CPU"
RUSTFLAGS="$flags" CARGO_TARGET_DIR="/target/host-$LIBC" cargo build --release --locked -p lite-studio-host --bin lite-studio-host
if readelf -d "/target/host-$LIBC/release/lite-studio-host" | grep NEEDED | grep -v 'libc\.'; then
    echo "lite-studio-host-$LIBC needs more than the C library" >&2; exit 1
fi
cp "/target/host-$LIBC/release/lite-studio-host" "/out/lite-studio-host-$LIBC"
[ "$ENGINE" = podman ] || chown -R "$OWNER" /out /target
IN
done
