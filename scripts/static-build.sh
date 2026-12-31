#!/bin/sh
# Builds whole programs, lite-ui inside, that need a C++ compiler for musl (lite-mail draws
# mails with litehtml), which few distributions have.
#
#   scripts/static-build.sh [-c CPU] [-d] -o OUTDIR PACKAGE...
#
# With -d they use the system's C library, musl: only what opens a graphics driver (lite-gl).
# In the container of scripts/shared-build.sh, with its cache.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
IMAGE=$(sed -n 's/^IMAGE=//p' "$ROOT/scripts/shared-build.sh")
CPU=
OUT=
STATIC=+
while getopts c:do: opt; do
    case $opt in
        c) CPU=$OPTARG ;;
        d) STATIC=- ;;
        o) OUT=$OPTARG ;;
        *) sed -n '2,9p' "$0"; exit 2 ;;
    esac
done
shift $((OPTIND - 1))
[ -n "$OUT" ] && [ $# -gt 0 ] || { sed -n '2,9p' "$0"; exit 2; }
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)
CACHE=${LITE_SHARED_CACHE:-$HOME/.cache/lite-shared}
mkdir -p "$CACHE/static-${CPU:-generic}" "$CACHE/registry" "$CACHE/git"
engine=$(command -v podman || command -v docker)
"$engine" run --rm -i \
    -v "$ROOT":/src:ro -v "$OUT":/out \
    -v "$CACHE/static-${CPU:-generic}":/target \
    -v "$CACHE/registry":/usr/local/cargo/registry -v "$CACHE/git":/usr/local/cargo/git \
    -e CPU="$CPU" -e STATIC="$STATIC" -e PKGS="$*" -e OWNER="$(id -u):$(id -g)" -e ENGINE="${engine##*/}" \
    "$IMAGE" sh -eu <<'IN'
apk add -q musl-dev gcc g++ make >/dev/null
mkdir /work
tar -C /src --exclude=./target --exclude=./.git --exclude=./dist -cf - . | tar -C /work -xf -
cd /work
export CFLAGS_x86_64_unknown_linux_musl="-march=${CPU:-x86-64} -mtune=${CPU:-generic}"
export CXXFLAGS_x86_64_unknown_linux_musl="$CFLAGS_x86_64_unknown_linux_musl"
# Rust asks for LLVM's unwinder; the C++ runtime inside has GCC's, one for both.
mkdir /gcc
echo 'INPUT(-lgcc_eh -lgcc)' > /gcc/libunwind.a
export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=gcc
export CARGO_TARGET_DIR=/target RUSTFLAGS="-C target-feature=${STATIC}crt-static -C linker=gcc -C link-self-contained=no -L native=/gcc ${CPU:+-C target-cpu=$CPU}"
for p in $PKGS; do
    cargo build --release --locked --target x86_64-unknown-linux-musl -p "$p"
    cp "/target/x86_64-unknown-linux-musl/release/$p" /out/
    needs=$(readelf -d "/out/$p" | grep NEEDED || true)
    [ "$STATIC" = - ] && needs=$(echo "$needs" | grep -Ev 'libc[.]musl-|libgcc_s[.]' || true)
    [ -z "$needs" ] || { echo "$p is not a whole program: $needs" >&2; exit 1; }
done
[ "$ENGINE" = podman ] || chown -R "$OWNER" /out /target
IN
