#!/bin/sh
# The engine that draws, for every distribution, in one archive: build.sh OUT
# Needs podman or docker, no root. Then: its size and SHA-256 go in ai/src/image/local.rs,
# the archive in a GitHub release of its own (README.md).
set -eu
# The one LiteAura's settings were measured with; unmodified.
COMMIT=2988060a4338a5dcd94721c964a8e87003c1ac8b
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${1:?where the archive goes}
E=$OUT/tmp/engine
engine=$(command -v podman || command -v docker)
mkdir -p "$E"
OUT=$(cd "$OUT" && pwd); E=$OUT/tmp/engine
# One already made the same way stays: a build takes many minutes.
one() {
    made="$COMMIT $2 $(cat "$HERE/Containerfile" "$HERE/compile.sh" | sha256sum | cut -c1-16)"
    [ "$(cat "$OUT/tmp/$1.made" 2>/dev/null)" != "$made" ] || return 0
    "$engine" build -q -t "lite-image-engine-$1" --build-arg "BASE=$2" --build-arg "COMMIT=$COMMIT" "$HERE" >/dev/null
    "$engine" run --rm -e JOBS -v "$HERE/compile.sh":/compile.sh:ro -v "$E":/out "lite-image-engine-$1" sh /compile.sh "$1"
    echo "$made" > "$OUT/tmp/$1.made"
}
one glibc docker.io/library/debian:13
one musl docker.io/library/alpine:3.25
"$engine" run --rm lite-image-engine-glibc cat /src/LICENSE > "$E/LICENSE"
"$engine" run --rm lite-image-engine-glibc cat /src/ggml/LICENSE > "$E/LICENSE.ggml"
"$engine" run --rm -v "$HERE/licenses.sh":/licenses.sh:ro lite-image-engine-glibc sh /licenses.sh /src > "$E/LICENSE.third-party"
echo "$COMMIT" > "$E/COMMIT"
cp "$HERE/sd-cli" "$E/sd-cli"
chmod 755 "$E/sd-cli"
tar -C "$OUT/tmp" --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -czf "$OUT/image-engine-x86_64.tar.gz" engine
ls -l "$OUT/image-engine-x86_64.tar.gz"; sha256sum "$OUT/image-engine-x86_64.tar.gz"
