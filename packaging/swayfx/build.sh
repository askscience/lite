#!/bin/sh
# Builds SwayFX for one distribution and packs it as the lite-swayfx archive.
#
#   packaging/swayfx/build.sh deb|rpm|apk OUT
#
# Runs as root inside that distribution's own container (debian:13, fedora,
# alpine:3.24): SwayFX links the system's libraries (libinput, libdrm, Mesa,
# pango...), so unlike the rest of Lite it is built once per distribution.
# It installs the build tools with the distribution's package manager,
# downloads the pinned sources below (checked by SHA-256), builds them with
# meson and writes to OUT:
#
#   lite-swayfx-<version>-<fmt>.tar.gz   the files, laid out from /
#   lite-swayfx-<version>-<fmt>.depends  the system packages the binaries
#                                        link, one per line (nfpm-configs.py)
#
# Everything goes under /usr/lib/lite/swayfx, plus the launcher
# /usr/bin/lite-swayfx and the licenses in /usr/share/licenses/lite-swayfx/,
# so it never conflicts with the distribution's own sway.
#
# wlroots and scenefx are built into the sway binary as static libraries
# unless Alpine ships the exact wlroots series the pinned SwayFX needs.
# Fedora's never counts: one package serves every Fedora, and each has a
# wlroots of another series; scenefx is in no distribution. Xwayland is off, as in
# Lite's sway config. See docs/packaging.md#swayfx.
set -eu
umask 022
export LC_ALL=C.UTF-8

FMT=${1:?usage: build.sh deb|rpm|apk OUT}
OUT=${2:?OUT}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
PREFIX=/usr/lib/lite/swayfx
WORK=${LITE_SWAYFX_WORK:-$(mktemp -d)}
JOBS=${JOBS:-$(nproc)}

die() { echo "error: $*" >&2; exit 1; }

# The pins. Debian 13 has wayland 1.23 and libdrm 2.4.124, older than what
# SwayFX 0.6 (wlroots 0.20, scenefx 0.5) needs, so it gets SwayFX 0.5.3, the
# last release on wlroots 0.19. Fedora and Alpine get the current one.
# Raise a pin: new version, URL and sum here, then check the build in each
# container (docs/packaging.md#swayfx).
case $FMT in
deb)
    SWAYFX=0.5.3 SWAYFX_SHA=e6345e198f128520cf422b458ac8ad9759c3a6c8f633d7b722655309f8a14b9e
    SCENEFX=0.4.1 SCENEFX_SHA=fa23f6ff509168d4a5eb0c5a7ef3b8cf3d39e3fba18320c28256e6c91c85d9ff
    WLROOTS=0.19.3 WLROOTS_SHA=5d02693175e5afd9af5f10e3e4976d6e9249dc39a90eb17d23fa5f54b125ccc5
    WLROOTS_URL=https://gitlab.freedesktop.org/-/project/12103/uploads/d988b4ea6ff89afc14fb36de8e5366bc/wlroots-0.19.3.tar.gz
    ;;
rpm | apk)
    SWAYFX=0.6.2 SWAYFX_SHA=2d1c1438a30f8d8362f98ee70d5cbe30516952ab35143bf08a77a75cbca6a72e
    SCENEFX=0.5 SCENEFX_SHA=0fa8ecca0e310f813efd052624c5ed7d9153d6a0fdead5cc957d34c07f9a86c6
    WLROOTS=0.20.3 WLROOTS_SHA=461111b1642392c274d09b661147ed53e71e557c096ff63c9ff1ee1831b9fb62
    WLROOTS_URL=https://gitlab.freedesktop.org/-/project/12103/uploads/60e59d6a314832f8bf3bd7c754650a26/wlroots-0.20.3.tar.gz
    ;;
*) die "unknown format: $FMT" ;;
esac
SWAYFX_URL=https://github.com/WillPower3309/swayfx/archive/refs/tags/$SWAYFX.tar.gz
SCENEFX_URL=https://github.com/wlrfx/scenefx/archive/refs/tags/$SCENEFX.tar.gz
WLR_SERIES=${WLROOTS%.*}
# Fedora only, built in: each Fedora has another series of it (43: .so.2,
# 45: .so.3), and the package is one for all.
LDI=0.2.0 LDI_SHA=5a2f002a16f42dd3540c8846f80a90b8f4bdcd067a94b9d2087bc2feae974176
LDI_URL=https://gitlab.freedesktop.org/emersion/libdisplay-info/-/releases/$LDI/downloads/libdisplay-info-$LDI.tar.xz

# Build tools and the -dev packages of every library SwayFX, scenefx and
# wlroots link (with the options below: DRM and libinput backends, GLES2,
# GBM, libseat; no Xwayland, Vulkan, libliftoff or color management).
case $FMT in
deb)
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends ca-certificates curl patch gcc libc6-dev meson ninja-build pkgconf \
        libwayland-dev libwayland-bin wayland-protocols libdrm-dev libxkbcommon-dev libinput-dev libevdev-dev \
        libseat-dev libpixman-1-dev libgbm-dev libegl-dev libgles-dev libdisplay-info-dev hwdata libudev-dev \
        libjson-c-dev libpcre2-dev libcairo2-dev libpango1.0-dev dpkg-dev file >/dev/null
    ;;
rpm)
    dnf install -y -q --setopt=install_weak_deps=False curl patch gcc meson ninja-build pkgconf-pkg-config \
        wayland-devel wayland-protocols-devel libdrm-devel libxkbcommon-devel libinput-devel libevdev-devel \
        libseat-devel pixman-devel mesa-libgbm-devel mesa-libEGL-devel mesa-libGLES-devel xz \
        hwdata-devel systemd-devel json-c-devel pcre2-devel cairo-devel pango-devel file >/dev/null
    ;;
apk)
    apk add -q curl patch build-base meson ninja pkgconf wayland-dev wayland-protocols libdrm-dev libxkbcommon-dev \
        libinput-dev libevdev-dev libseat-dev pixman-dev mesa-dev libdisplay-info-dev hwdata-dev eudev-dev \
        json-c-dev pcre2-dev cairo-dev pango-dev file
    ;;
esac

fetch() { # fetch <url> <sha256> <file>
    [ -f "$WORK/$3" ] || curl -fsSL --retry 3 -o "$WORK/$3" "$1"
    echo "$2  $WORK/$3" | sha256sum -c - >/dev/null || die "$3: wrong SHA-256"
}
mkdir -p "$WORK"
fetch "$SWAYFX_URL" "$SWAYFX_SHA" "swayfx-$SWAYFX.tar.gz"
fetch "$SCENEFX_URL" "$SCENEFX_SHA" "scenefx-$SCENEFX.tar.gz"
fetch "$WLROOTS_URL" "$WLROOTS_SHA" "wlroots-$WLROOTS.tar.gz"

SRC="$WORK/src"
rm -rf "$SRC" "$WORK/build" "$WORK/build-ldi" "$WORK/ldi" "$WORK/dest"
mkdir -p "$SRC"
tar -xzf "$WORK/swayfx-$SWAYFX.tar.gz" -C "$SRC"
S="$SRC/swayfx-$SWAYFX"
mkdir -p "$S/subprojects"
tar -xzf "$WORK/scenefx-$SCENEFX.tar.gz" -C "$S/subprojects"
mv "$S/subprojects/scenefx-$SCENEFX" "$S/subprojects/scenefx"
for p in "$ROOT/packaging/swayfx/patches"/*.patch; do
    case ${p##*/} in
    "scenefx-$SCENEFX"-*) d="$S/subprojects/scenefx" ;;
    "swayfx-$SWAYFX"-*) d="$S" ;;
    *) continue ;;
    esac
    patch -d "$d" -p1 -s < "$p" || die "${p##*/} does not apply"
done
# wlroots: the distribution's when it ships the pinned series (0.20.x, any
# patch release: same ABI), else built in. A distribution wlroots of another
# version must not be visible to meson then, or scenefx would link it next
# to the built-in one.
if [ "$FMT" != rpm ] && pkg-config --atleast-version="$WLR_SERIES.0" "wlroots-$WLR_SERIES" 2>/dev/null; then
    WLR_FROM="system $(pkg-config --modversion "wlroots-$WLR_SERIES")"
    tar -xzf "$WORK/wlroots-$WLROOTS.tar.gz" -C "$WORK" "wlroots-$WLROOTS/LICENSE"
    WLR_LICENSE="$WORK/wlroots-$WLROOTS/LICENSE"
else
    WLR_FROM="built in $WLROOTS"
    [ "$FMT" != rpm ] || dnf remove -y -q 'pkgconfig(wlroots-*)' >/dev/null 2>&1 || true
    tar -xzf "$WORK/wlroots-$WLROOTS.tar.gz" -C "$S/subprojects"
    mv "$S/subprojects/wlroots-$WLROOTS" "$S/subprojects/wlroots"
    WLR_LICENSE="$S/subprojects/wlroots/LICENSE"
    # scenefx carries its own copy of two wlroots-internal helpers
    # (types/output/output.c, the same code). libwlroots.so hides them; the
    # static archive does not, so the link would see them twice.
    export LDFLAGS="${LDFLAGS:-} -Wl,--allow-multiple-definition"
fi
echo "SwayFX $SWAYFX, scenefx $SCENEFX, wlroots $WLR_FROM"

# musl has no glibc's __always_inline (sys/cdefs.h), which scenefx uses.
if [ "$FMT" = apk ]; then
    printf '#ifndef __always_inline\n#define __always_inline __inline __attribute__((__always_inline__))\n#endif\n' > "$WORK/musl-compat.h"
    export CFLAGS="${CFLAGS:-} -include $WORK/musl-compat.h"
fi

if [ "$FMT" = rpm ]; then
    fetch "$LDI_URL" "$LDI_SHA" "libdisplay-info-$LDI.tar.xz"
    tar -xJf "$WORK/libdisplay-info-$LDI.tar.xz" -C "$SRC"
    {
        meson setup "$WORK/build-ldi" "$SRC/libdisplay-info-$LDI" --prefix="$WORK/ldi" --libdir=lib \
            --buildtype=release --default-library=static && meson install -C "$WORK/build-ldi"
    } >"$WORK/ldi.log" 2>&1 || { tail -40 "$WORK/ldi.log" >&2; die "libdisplay-info: build failed"; }
    LDI_LINE="libdisplay-info $LDI  $LDI_URL  (MIT, LICENSE.libdisplay-info; built in)"
    export PKG_CONFIG_PATH="$WORK/ldi/lib/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}"
fi

# Static subprojects (wlroots, scenefx) linked into sway; no downloads: a
# library the system lacks fails the build instead of being fetched.
cd "$S"
meson setup "$WORK/build" --prefix="$PREFIX" --buildtype=release \
    --wrap-mode=nodownload --default-library=static -Dwerror=false -Dwlroots:werror=false -Dscenefx:werror=false \
    -Dswaybar=false -Dtray=disabled -Dgdk-pixbuf=disabled -Dman-pages=disabled -Ddefault-wallpaper=false \
    -Dbash-completions=false -Dzsh-completions=false -Dfish-completions=false \
    -Dwlroots:examples=false -Dwlroots:xwayland=disabled -Dwlroots:renderers=gles2 \
    -Dwlroots:backends=drm,libinput -Dwlroots:allocators=gbm -Dwlroots:session=enabled \
    -Dwlroots:libliftoff=disabled -Dwlroots:color-management=disabled -Dwlroots:xcb-errors=disabled \
    -Dscenefx:examples=false \
    > "$WORK/meson.log" 2>&1 || { cat "$WORK/meson.log" >&2; die "meson setup failed"; }
grep -E "^ *(wlroots|scenefx|Subproject|  xwayland)" "$WORK/meson.log" || true
ninja -C "$WORK/build" -j "$JOBS" >"$WORK/ninja.log" 2>&1 || { tail -60 "$WORK/ninja.log" >&2; die "build failed"; }
D="$WORK/dest"
DESTDIR="$D" meson install -C "$WORK/build" --no-rebuild --quiet >/dev/null

# Only the programs and the default config: no headers, static libraries,
# pkg-config files, session entries or man pages of the subprojects.
P="$D$PREFIX"
for f in sway swaymsg swaynag; do [ -x "$P/bin/$f" ] || die "$P/bin/$f missing"; done
find "$P" -mindepth 1 -maxdepth 1 ! -name bin ! -name etc -exec rm -rf {} +
find "$P/bin" -type f ! -name sway ! -name swaymsg ! -name swaynag -delete
strip --strip-unneeded "$P"/bin/* 2>/dev/null || true
rm -rf "$D/usr/share" "$D/usr/local" 2>/dev/null || true

# The launcher: SwayFX's own swaymsg and swaynag first on PATH, so the
# commands sway runs talk to the same compositor version.
mkdir -p "$D/usr/bin"
cat > "$D/usr/bin/lite-swayfx" <<EOF
#!/bin/sh
# SwayFX $SWAYFX (scenefx $SCENEFX, wlroots $WLROOTS) for Lite, kept apart
# from the distribution's sway (docs/session.md#compositor).
PATH="$PREFIX/bin:\$PATH"
export PATH
exec $PREFIX/bin/sway "\$@"
EOF
chmod 755 "$D/usr/bin/lite-swayfx"

# MIT licenses with their copyright notices, one file per project.
L="$D/usr/share/licenses/lite-swayfx"
mkdir -p "$L"
cp "$S/LICENSE" "$L/LICENSE.swayfx"
cp "$S/subprojects/scenefx/LICENSE" "$L/LICENSE.scenefx"
cp "$WLR_LICENSE" "$L/LICENSE.wlroots"
[ "$FMT" != rpm ] || cp "$SRC/libdisplay-info-$LDI/LICENSE" "$L/LICENSE.libdisplay-info"
cat > "$L/README" <<EOF
lite-swayfx: SwayFX $SWAYFX for the Lite desktop.

SwayFX  $SWAYFX  $SWAYFX_URL  (MIT, LICENSE.swayfx; based on sway by Drew DeVault and contributors)
scenefx $SCENEFX  $SCENEFX_URL  (MIT, LICENSE.scenefx)
wlroots $WLROOTS  $WLROOTS_URL  (MIT, LICENSE.wlroots; $WLR_FROM)

${LDI_LINE:+$LDI_LINE

}SwayFX and scenefx carry the changes in packaging/swayfx/patches (a cheaper blur, pictures of windows).

Built by packaging/swayfx/build.sh of the Lite source repository, installed in
$PREFIX so that it never replaces the distribution's sway.
EOF

# What the programs link directly (DT_NEEDED), as dependencies the package
# manager resolves: the shared-library names on Fedora (`libfoo.so.1()(64bit)`,
# rpm's automatic provides) and Alpine (`so:libfoo.so.1`), so a library that
# moves to another package still resolves; on Debian the packages that own
# them (Debian's package names carry the soname).
"$P/bin/sway" --version
missing=$(for f in "$P"/bin/*; do ldd "$f" 2>&1; done | grep 'not found' || true)
[ -z "$missing" ] || die "unresolved libraries: $missing"
needed=$(for f in "$P"/bin/*; do readelf -d "$f"; done | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | sort -u)
path_of() { # the file ldd resolves soname $1 to
    for f in "$P"/bin/*; do ldd "$f"; done | awk -v n="$1" '$1 == n && $2 == "=>" {print $3; exit}'
}
deps=$(for n in $needed; do
    case $FMT in
    # The C library itself is no dependency to name.
    deb) case $n in libc.so.*|libm.so.*|ld-linux*) continue ;; esac
        l=$(path_of "$n")
        o=$(dpkg -S "$l" 2>/dev/null || dpkg -S "$(readlink -f "$l")" 2>/dev/null) || die "no package owns $n ($l)"
        o=${o%%:*} ;;
    rpm) case $n in libc.so.*|libm.so.*|ld-linux*) continue ;; esac
        o="$n()(64bit)"
        rpm -q --whatprovides "$o" >/dev/null 2>&1 || die "nothing provides $o" ;;
    apk) case $n in libc.musl*|ld-musl*) continue ;; esac
        o="so:$n"
        apk info -e "$o" >/dev/null 2>&1 || apk search -q -x "$o" 2>/dev/null | grep -q . || die "nothing provides $o" ;;
    esac
    echo "$o"
done | sort -u)

mkdir -p "$OUT"
name="lite-swayfx-$SWAYFX-$FMT"
if tar --version 2>/dev/null | grep -q GNU; then
    tar --sort=name --owner=0 --group=0 --numeric-owner -C "$D" -czf "$OUT/$name.tar.gz" usr
else # busybox tar (Alpine): runs as root, so the files are root's already
    tar -C "$D" -czf "$OUT/$name.tar.gz" usr
fi
echo "$deps" > "$OUT/$name.depends"
echo "$OUT/$name.tar.gz ($(du -h "$OUT/$name.tar.gz" | cut -f1)), depends on: $(echo "$deps" | tr '\n' ' ')"
[ -z "${HOST_UID:-}" ] || chown -R "$HOST_UID" "$OUT"
