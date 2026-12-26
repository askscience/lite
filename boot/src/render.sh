#!/bin/sh
# Draws the images of grub/ and plymouth/ again: src/render.sh [OUT]. Needs podman, installs nothing here.
# The background is the desktop's own: made again only when src/wallpaper.png is there
# (lite-background png boot/src/wallpaper.png 1920 1080 0; not kept in the repository).
set -e
S=$(cd "$(dirname "$0")" && pwd); OUT=${1:-$S/..}; mkdir -p "$OUT"; OUT=$(cd "$OUT" && pwd)
podman image exists localhost/lite-boot-render || printf '%s\n' 'FROM docker.io/library/debian:13' \
    'RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends chromium python3-pil grub-common fonts-roboto-unhinted fonts-dejavu-core >/dev/null && apt-get clean' |
    podman build -q -t localhost/lite-boot-render -
podman run --rm --network none -v "$S":/src:ro -v "$OUT":/out localhost/lite-boot-render python3 /src/render.py /out /src/wallpaper.png
