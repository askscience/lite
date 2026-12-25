#!/bin/sh
# The local model's engine for every distribution, in one archive: build.sh OUT
# Needs podman or docker, no root. Then: its size and SHA-256 go in ai/src/strata_install.rs,
# the archive in a GitHub release of its own (README.md).
set -eu
HERE=$(cd "$(dirname "$0")" && pwd)
OUT=${1:?where the archive goes}
engine=$(command -v podman || command -v docker)
mkdir -p "$OUT/tmp"
OUT=$(cd "$OUT" && pwd)
"$engine" build -q -t lite-strata "$HERE" >/dev/null
"$engine" run --rm -v "$HERE/bundle.sh":/bundle.sh:ro -v "$OUT":/out -v "$OUT/tmp":/tmp lite-strata sh -c 'sh /bundle.sh; rm -rf /tmp/*'
rmdir "$OUT/tmp"
