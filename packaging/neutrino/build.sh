#!/bin/sh
# The engine of Neutrino-2 for every distribution, in one archive: build.sh OUT
# Needs podman or docker, no root. Then: its size and SHA-256 go in ai/src/neutrino/install.rs,
# the archive in a GitHub release of its own (README.md).
set -eu
# llama.cpp v1.1.1, what the patches are for.
COMMIT=731c011799cf4944c5655e333ff055c5b6a29902
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${1:?where the archive goes}
E=$OUT/tmp/engine
engine=$(command -v podman || command -v docker)
mkdir -p "$E"
OUT=$(cd "$OUT" && pwd); E=$OUT/tmp/engine
# One already made the same way stays: a build takes many minutes.
one() {
    made="$COMMIT $2 $(cat "$HERE/Containerfile" "$HERE/compile.sh" "$HERE"/patches/* | sha256sum | cut -c1-16)"
    [ "$(cat "$OUT/tmp/$1.made" 2>/dev/null)" != "$made" ] || return 0
    "$engine" build -q -t "lite-neutrino-$1" --build-arg "BASE=$2" --build-arg "COMMIT=$COMMIT" "$HERE" >/dev/null
    "$engine" run --rm -e JOBS -v "$HERE/compile.sh":/compile.sh:ro -v "$E":/out "lite-neutrino-$1" sh /compile.sh "$1"
    echo "$made" > "$OUT/tmp/$1.made"
}
one glibc docker.io/library/debian:13
one musl docker.io/library/alpine:3.25
"$engine" run --rm lite-neutrino-glibc cat /src/LICENSE > "$E/LICENSE"
"$engine" run --rm -v "$HERE/licenses.sh":/licenses.sh:ro lite-neutrino-glibc sh /licenses.sh /src /patches > "$E/LICENSE.third-party"
echo "$COMMIT" > "$E/COMMIT"
cp "$HERE/neutrino-server" "$E/neutrino-server"
chmod 755 "$E/neutrino-server"
tar -C "$OUT/tmp" --sort=name --owner=0 --group=0 --numeric-owner --mtime=@0 -czf "$OUT/neutrino-engine-x86_64.tar.gz" engine
ls -l "$OUT/neutrino-engine-x86_64.tar.gz"; sha256sum "$OUT/neutrino-engine-x86_64.tar.gz"
