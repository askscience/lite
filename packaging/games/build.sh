#!/bin/sh
# Builds the two games, lite-happywalk and lite-oorbit, and packs their archives.
#
#   packaging/games/build.sh glibc OUT [happywalk] [oorbit]   # in debian:13, for deb and rpm
#   packaging/games/build.sh musl OUT [happywalk] [oorbit]    # in alpine:3.24, for apk
#
# Runs as root in a container of that system. The games draw with the graphics
# card through the system's own Vulkan and GL drivers, which are shared
# libraries: the one thing a static program cannot open. So they link the C
# library, one build for each C library, not one for each distribution: what is
# built on Debian 13 (glibc 2.41) runs on every later glibc, Fedora's too. All
# else is opened by name at run time or built in (docs/games.md).
#
# Written to OUT, for scripts/release/nfpm-configs.py (glibc writes deb and rpm):
#
#   lite-<game>-<version>-<fmt>.tar.gz   the files, laid out from /
#   lite-<game>-<version>-<fmt>.depends  the system packages it needs, one per line
#
# Oorbit's engine is Godot's own release template: the official one for glibc,
# and for musl the one of packaging/games/godot-musl.sh, whose archive
# LITE_GODOT_MUSL names (its SHA-256 is pinned below).
set -eu
umask 022
export LC_ALL=C.UTF-8

LIBC=${1:?usage: build.sh glibc|musl OUT [happywalk] [oorbit]}
OUT=${2:?OUT}
shift 2
GAMES=${*:-happywalk oorbit}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
HERE="$ROOT/packaging/games"
WORK=${LITE_GAMES_WORK:-$(mktemp -d)}
GODOT_MUSL_SHA256=714d81fc5cdd7a8126baf34e4b0116b703fbd6c808b52e97466985d4946671d1

die() { echo "error: $*" >&2; exit 1; }

# What each game opens or links, by package. Vulkan and its drivers: Happy
# Walk (GL when there is none); GL: Oorbit. Sound: lite-audio needs no library,
# the engine takes PulseAudio's client or ALSA's.
FONTS_deb="fonts-roboto-unhinted fonts-dejavu-core"
FONTS_rpm="google-roboto-fonts dejavu-sans-fonts dejavu-sans-mono-fonts"
FONTS_apk="font-roboto font-dejavu"
happywalk_deb="libc6 libgcc-s1 libwayland-client0 libxkbcommon0 libvulkan1 mesa-vulkan-drivers libegl1 ca-certificates"
happywalk_rpm="glibc libgcc libwayland-client libxkbcommon vulkan-loader mesa-vulkan-drivers libglvnd-egl ca-certificates"
happywalk_apk="libgcc wayland-libs-client libxkbcommon vulkan-loader mesa-vulkan-ati mesa-vulkan-intel mesa-egl mesa-dri-gallium ca-certificates"
oorbit_deb="libc6 libgcc-s1 libwayland-client0 libwayland-cursor0 libwayland-egl1 libxkbcommon0 libegl1 libgl1 libgl1-mesa-dri libfontconfig1 libasound2t64 ca-certificates"
oorbit_rpm="glibc libgcc libwayland-client libwayland-cursor libwayland-egl libxkbcommon libglvnd-egl libglvnd-glx mesa-dri-drivers fontconfig alsa-lib ca-certificates"
oorbit_apk="libgcc wayland-libs-client wayland-libs-cursor wayland-libs-egl libxkbcommon mesa-egl mesa-gl mesa-dri-gallium fontconfig alsa-lib ca-certificates"

case $LIBC in
glibc)
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    # fontconfig: the Godot editor packs Oorbit's data here.
    apt-get install -y -qq --no-install-recommends ca-certificates curl gcc libc6-dev pkgconf libwayland-dev python3 fontconfig >/dev/null
    TARGET=x86_64-unknown-linux-gnu
    FORMATS="deb rpm"
    ;;
musl)
    apk add -q curl build-base pkgconf wayland-dev python3 bash tar
    TARGET=x86_64-unknown-linux-musl
    FORMATS="apk"
    # The drivers are shared libraries: the programs link musl dynamically.
    export RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=-crt-static"
    # .cargo/config.toml links this target with rust-lld for the static build;
    # against the system's libraries the compiler driver must link.
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=cc
    ;;
*) die "unknown C library: $LIBC" ;;
esac

export CARGO_HOME="${CARGO_HOME:-$WORK/cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$WORK/rustup}"
if [ ! -x "$CARGO_HOME/bin/cargo" ]; then
    curl -fsSL --retry 3 https://sh.rustup.rs | sh -s -- -y -q --profile minimal --default-toolchain stable --no-modify-path >/dev/null
fi
export PATH="$CARGO_HOME/bin:$PATH" CARGO_TARGET_DIR="$WORK/target"
mkdir -p "$OUT"

for game in $GAMES; do
    name="lite-$game"
    [ -f "$ROOT/apps/$game/Cargo.toml" ] || die "no game $game"
    rm -rf "$WORK/dist" "$WORK/dest"
    sh "$ROOT/scripts/package.sh" -t "$TARGET" -p /usr -o "$WORK/dist" "$name"
    archive=$(ls "$WORK/dist/$name"-*-x86_64.tar.gz) || die "no archive"
    version=${archive##*/"$name"-}
    version=${version%-x86_64.tar.gz}
    D="$WORK/dest"
    mkdir -p "$D"
    tar -xzf "$archive" -C "$D"
    L="$D/usr/share/licenses/$name"
    python3 "$ROOT/scripts/release/crate-licenses.py" "$ROOT/apps/$game/Cargo.toml" --target "$TARGET" > "$L/LICENSES.crates.txt"
    missing=$(ldd "$D/usr/bin/$name" 2>&1 | grep -i 'not found\|error loading' || true)
    [ -z "$missing" ] || die "$name: $missing"
    case $game in
    happywalk)
        install -m 644 "$ROOT/apps/happywalk/game/assets/DejaVu-LICENSE.txt" "$L/LICENSE.DejaVu.txt"
        ;;
    oorbit)
        E="$D/usr/lib/lite/oorbit"
        mkdir -p "$E"
        if [ "$LIBC" = musl ]; then
            [ -f "${LITE_GODOT_MUSL:-}" ] || die "LITE_GODOT_MUSL: no musl template (packaging/games/godot-musl.sh)"
            echo "$GODOT_MUSL_SHA256  $LITE_GODOT_MUSL" | sha256sum -c - || die "not the pinned musl template"
            mkdir -p "$WORK/godot"
            tar -xzf "$LITE_GODOT_MUSL" -C "$WORK/godot"
            install -m 755 "$WORK/godot/linux_release.x86_64" "$E/oorbit"
        else
            python3 "$HERE/fetch-godot.py" template "$WORK/template"
            install -m 755 "$WORK/template" "$E/oorbit"
        fi
        # The game's data is the same everywhere, but the editor that packs it
        # needs glibc: the musl build takes it from the glibc one.
        pck=${LITE_OORBIT_PCK:-}
        if [ -z "$pck" ]; then
            [ "$LIBC" = glibc ] || die "LITE_OORBIT_PCK: no game data (OUT/oorbit.pck of the glibc build)"
            pck="$OUT/oorbit.pck"
            sh "$HERE/pack-oorbit.sh" "$pck"
        fi
        install -m 644 "$pck" "$E/oorbit.pck"
        install -m 644 "$pck.licenses" "$L/LICENSES.godot.txt"
        ;;
    esac
    # As root the files are root's already: GNU and busybox tar both do.
    tar -C "$D" -czf "$WORK/$name.tar.gz" .
    for fmt in $FORMATS; do
        cp "$WORK/$name.tar.gz" "$OUT/$name-$version-$fmt.tar.gz"
        eval "deps=\"\$${game}_$fmt \$FONTS_$fmt lite-icons\""
        # shellcheck disable=SC2154
        printf '%s\n' $deps | sort -u > "$OUT/$name-$version-$fmt.depends"
    done
    echo "$name $version for $FORMATS: $(du -h "$WORK/$name.tar.gz" | cut -f1)"
done
[ -z "${HOST_UID:-}" ] || chown -R "$HOST_UID" "$OUT"
