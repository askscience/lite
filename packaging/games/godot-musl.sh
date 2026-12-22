#!/bin/sh
# Builds Godot's release template for musl (Alpine), only what Oorbit uses.
#
#   packaging/games/godot-musl.sh WORK OUT     # as root in alpine:3.24
#   # OUT/godot-<version>-<rev>-x86_64-musl.tar.gz (+ .sha256): the template and its licences
#
# Godot's own Linux template needs the GNU C library, and Alpine 3.24 does not
# package Godot 4 (4.7.2 is in edge/testing only). Wayland, GL, fontconfig,
# ALSA, PulseAudio and D-Bus are opened at run time, so the program links musl
# alone and does not depend on the Alpine release. Left out: X11, Vulkan, and
# every module the game does not use (docs/games.md). About 10 minutes on 16
# threads; the workflow builds it once per GODOT_VERSION and GODOT_REV and keeps it
# as a release asset. Raise GODOT_REV when this script changes.
set -eu
umask 022
GODOT_VERSION=4.7.2
GODOT_REV=1
SHA256=a18ce0ccec3ecc40b0dd6c4f5132ca934e9fb7c2979717940ff32aee1eb35481

WORK=${1:?usage: godot-musl.sh WORK OUT}
OUT=${2:?OUT}
JOBS=${JOBS:-$(nproc)}
apk add -q build-base scons pkgconf python3 curl tar xz linux-headers wayland-dev
mkdir -p "$WORK" "$OUT"
cd "$WORK"
src=godot-$GODOT_VERSION-stable
[ -f "$src.tar.xz" ] || curl -fsSL --retry 3 -o "$src.tar.xz" \
    "https://github.com/godotengine/godot/releases/download/$GODOT_VERSION-stable/$src.tar.xz"
echo "$SHA256  $src.tar.xz" | sha256sum -c -
rm -rf "$src"
tar -xf "$src.tar.xz"
cd "$src"

# gdscript: the game; freetype and text_server_adv: its text; svg and webp: its
# icons and imported pictures. Models and sounds are imported to Godot's own
# formats when the game is packed.
scons -j"$JOBS" platform=linuxbsd arch=x86_64 target=template_release production=yes \
    lto=none optimize=speed use_static_cpp=yes use_sowrap=yes \
    x11=no wayland=yes libdecor=no vulkan=no opengl3=yes speechd=no udev=no execinfo=no \
    accesskit=no \
    modules_enabled_by_default=no module_gdscript_enabled=yes module_freetype_enabled=yes \
    module_text_server_adv_enabled=yes module_svg_enabled=yes module_webp_enabled=yes \
    deprecated=no disable_physics_2d=yes disable_physics_3d=yes disable_navigation_2d=yes \
    disable_navigation_3d=yes disable_xr=yes

bin=bin/godot.linuxbsd.template_release.x86_64
strip "$bin"
if readelf -d "$bin" | grep NEEDED | grep -v 'libc.musl'; then
    echo "error: the template links more than musl" >&2
    exit 1
fi
name=godot-$GODOT_VERSION-$GODOT_REV-x86_64-musl
rm -rf "$WORK/$name"
mkdir -p "$WORK/$name"
install -m 755 "$bin" "$WORK/$name/linux_release.x86_64"
install -m 644 LICENSE.txt COPYRIGHT.txt "$WORK/$name/"
tar -C "$WORK/$name" --owner=0 --group=0 --numeric-owner -czf "$OUT/$name.tar.gz" .
(cd "$OUT" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
ls -la "$OUT"
