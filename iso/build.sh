#!/bin/sh
# Builds the live image: Debian 13 reduced to what Lite needs, Lite from its own
# repository, and lite-installer (iso/README.md). Needs podman or docker, no root.
#
#   iso/build.sh [-r URL] [-d FOLDER] [-o OUT]
#
#   -r  Lite's package repository (default: the public one)
#   -d  a folder of .deb files installed over the repository's: packages not published yet
#   -o  where the image goes (default dist/iso)
#
# Everything happens in a container: nothing is installed on this computer. The Debian
# half is kept in LITE_ISO_CACHE (~/.cache/lite-iso) and made again when its list
# changes or every week.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
URL=https://askscience.github.io/lite-packages
DEBS=
OUT=$ROOT/dist/iso
while getopts r:d:o: opt; do
    case $opt in
        r) URL=${OPTARG%/} ;;
        d) DEBS=$(cd "$OPTARG" && pwd) ;;
        o) OUT=$OPTARG ;;
        *) sed -n '2,15p' "$0"; exit 2 ;;
    esac
done
CACHE=${LITE_ISO_CACHE:-$HOME/.cache/lite-iso}
# The image is put together here (some 6 GB): the fastest disk is worth it.
WORK=${LITE_ISO_WORK:-$CACHE/work}
mkdir -p "$WORK"
mkdir -p "$OUT" "$CACHE/work"
OUT=$(cd "$OUT" && pwd)
[ -n "$DEBS" ] || { DEBS=$CACHE/none; mkdir -p "$DEBS"; }
engine=$(command -v podman || command -v docker)
VERSION=$(sed -n '/^\[package.lite-desktop\]/,/^version/s/^version = "\(.*\)"/\1/p' "$ROOT/packaging/packages.toml")
# --privileged: chroot, /proc and loop-free mounts inside; without root here it gives
# no right over this computer.
exec "$engine" run --rm --privileged --network host \
    -v "$ROOT":/src:ro -v "$DEBS":/debs:ro -v "$CACHE":/cache -v "$WORK":/work -v "$OUT":/out --tmpfs /tmp \
    -e URL="$URL" -e VERSION="$VERSION" -e LEVEL="${LEVEL:-15}" docker.io/library/debian:trixie \
    sh -eu -c "$(cat "$ROOT/iso/inside.sh")"
