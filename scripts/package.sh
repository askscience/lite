#!/bin/sh
# Builds Lite packages, one archive per app, ready to unpack at /.
#
#   scripts/package.sh [-t TARGET] [-c CPU] [-p PREFIX] [-o DIR] [PACKAGE...]
#
#   -t  Rust target (default x86_64-unknown-linux-musl: static, runs on any distro)
#   -c  CPU to optimize for, passed as -C target-cpu (default: generic x86-64)
#   -p  install prefix inside the archive (default /usr/local; /usr for distros)
#   -o  output folder (default dist/)
#
# PACKAGE is lite-<folder> for any app under apps/, lite-session or lite-icons (the
# icon library). None means all of them.
# Each archive is dist/<name>-<version>-<arch>.tar.gz with a MANIFEST of its files.
# See docs/packaging.md.
set -eu
# Directories and files in the archives get standard modes (755 and 644), whatever
# the umask of the person building: unpacking into / must not widen /, /etc or /usr.
umask 022

ROOT=$(cd "$(dirname "$0")/.." && pwd)
TARGET=x86_64-unknown-linux-musl
CPU=
PREFIX=/usr/local
OUT="$ROOT/dist"
while getopts t:c:p:o: opt; do
    case $opt in
        t) TARGET=$OPTARG ;;
        c) CPU=$OPTARG ;;
        p) PREFIX=$OPTARG ;;
        o) OUT=$OPTARG ;;
        *) sed -n '2,16p' "$0"; exit 2 ;;
    esac
done
shift $((OPTIND - 1))

# Every app under apps/ (a folder with a Cargo.toml) is a package named lite-<folder>.
APPS=$(for d in "$ROOT"/apps/*/Cargo.toml; do n=${d%/Cargo.toml}; printf 'lite-%s ' "${n##*/}"; done)
PACKAGES=${*:-$APPS lite-session lite-icons}
ARCH=${TARGET%%-*}
case " $PACKAGES " in *" lite-session "*) NEED_BG=1 ;; *) NEED_BG=0 ;; esac

# One cargo call for every binary needed: the workspace shares the build.
crates=""
for p in $PACKAGES; do
    case " $APPS " in *" $p "*) crates="$crates -p $p" ;; esac
done
[ "$NEED_BG" = 1 ] && case "$crates" in *"-p lite-background"*) ;; *) crates="$crates -p lite-background" ;; esac
# Under CARGO_TARGET_DIR when set (CI caches, a separate build folder), else target/.
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}/package-${CPU:-generic}"

# Bundled C code (SQLite in the app cores) needs a C compiler for a musl target.
# Without a <arch>-linux-musl-gcc on PATH, use clang with a musl sysroot
# (LITE_MUSL_SYSROOT, default ~/.cache/lite-musl-sysroot; docs/packaging.md shows how to make it).
case "$TARGET" in *-linux-musl)
    cc_var="CC_$(echo "$TARGET" | tr - _)"
    triple="$ARCH-linux-musl"
    sysroot=${LITE_MUSL_SYSROOT:-$HOME/.cache/lite-musl-sysroot}
    if eval "[ -z \"\${$cc_var:-}\" ]" && ! command -v "$triple-gcc" >/dev/null 2>&1; then
        clang=$(command -v clang || ls /usr/bin/clang-[0-9]* 2>/dev/null | sort -V | tail -1 || true)
        if [ -n "$clang" ] && [ -f "$sysroot/usr/include/stdio.h" ]; then
            export "$cc_var=$clang --target=$triple --sysroot=$sysroot"
            export "AR_$(echo "$TARGET" | tr - _)=$(command -v llvm-ar || ls /usr/bin/llvm-ar-[0-9]* 2>/dev/null | sort -V | tail -1 || echo ar)"
        fi
    fi ;;
esac

if [ -n "$crates" ]; then
    flags=${CPU:+-C target-cpu=$CPU}
    # shellcheck disable=SC2086
    (cd "$ROOT" && RUSTFLAGS="${RUSTFLAGS:-} $flags" CARGO_TARGET_DIR="$TARGET_DIR" \
        cargo build --release --locked --target "$TARGET" $crates)
fi
BIN="$TARGET_DIR/$TARGET/release"

version_of() { sed -n 's/^version = "\(.*\)"/\1/p' "$1" | head -1; }

# stage <package> <version>: an empty root for the package's files.
stage() {
    STAGE="$OUT/stage/$1"
    rm -rf "$STAGE"
    mkdir -p "$STAGE"
    PKG=$1
    VER=$2
}

put() { # put <mode> <source> <path inside the root>
    mkdir -p "$STAGE$(dirname "$3")"
    install -m "$1" "$2" "$STAGE$3"
}

# Text files name their own paths: /usr/local becomes the chosen prefix.
put_text() {
    put "$1" "$2" "$3"
    [ "$PREFIX" = /usr/local ] || sed -i "s#/usr/local#$PREFIX#g" "$STAGE$3"
}

finish() {
    put 644 "$ROOT/LICENSE" "$PREFIX/share/licenses/$PKG/LICENSE"
    (cd "$STAGE" && find . -type f -o -type l | sed 's#^\.##' | sort > "$OUT/$PKG-$VER-$ARCH.MANIFEST")
    tar -C "$STAGE" --owner=0 --group=0 --numeric-owner --mode=go-w -czf "$OUT/$PKG-$VER-$ARCH.tar.gz" .
    printf '%-17s %s\n' "$PKG" "$OUT/$PKG-$VER-$ARCH.tar.gz"
}

mkdir -p "$OUT"
for p in $PACKAGES; do
    case $p in
        lite-session)
            S="$ROOT/session"
            stage lite-session "$(version_of "$ROOT/session/VERSION.toml")"
            put_text 755 "$S/lite-session" "$PREFIX/bin/lite-session"
            put 644 "$S/session-env.sh" "$PREFIX/share/lite/session-env.sh"
            put_text 644 "$S/sway-config" /etc/lite/sway-config
            put_text 644 "$S/lite.desktop" /usr/share/wayland-sessions/lite.desktop
            put_text 755 "$S/greeter/lite-greeter" "$PREFIX/bin/lite-greeter"
            put_text 644 "$S/greeter/sway-greeter.conf" /etc/greetd/sway-greeter.conf
            put_text 644 "$S/greeter/gtkgreet.css" /etc/greetd/gtkgreet.css
            # greetd's own config.toml and environments belong to greetd: shipped as
            # examples, copied by hand (docs/session.md).
            put_text 644 "$S/greeter/greetd-config.toml" "$PREFIX/share/lite/greetd/config.toml"
            put 644 "$S/greeter/environments" "$PREFIX/share/lite/greetd/environments"
            put_text 755 "$S/system/lite-powerctl" "$PREFIX/sbin/lite-powerctl"
            put_text 400 "$S/system/lite-doas.conf" "$PREFIX/share/lite/doas/lite.conf"
            put 644 "$S/system/90-lite-backlight.rules" /etc/udev/rules.d/90-lite-backlight.rules
            # The login screen's background: the Night preset at the netbook's size.
            mkdir -p "$STAGE$PREFIX/share/lite"
            "$BIN/lite-background" png "$STAGE$PREFIX/share/lite/wallpaper.png" 1024 600 0 2>/dev/null ||
                echo "note: $TARGET binaries do not run here, wallpaper.png left out" >&2
            put 644 "$S/README.md" "$PREFIX/share/doc/lite-session/README.md"
            finish
            ;;
        lite-icons)
            # The icon library every app draws from (docs/icons.md): the base
            # catalog and the sets, with their indexes and notices.
            stage lite-icons "$(version_of "$ROOT/icons/VERSION.toml")"
            (cd "$ROOT/icons" && find base infinity infinity-dark frostedglass -type f \( -name '*.svg' -o -name '*.json' -o -name '*.md' \) | sort) |
                while read -r f; do put 644 "$ROOT/icons/$f" "$PREFIX/share/lite/icons/$f"; done
            put 644 "$ROOT/icons/README.md" "$PREFIX/share/doc/lite-icons/README.md"
            finish
            ;;
        lite-*)
            dir="$ROOT/apps/${p#lite-}"
            [ -d "$dir" ] || { echo "unknown package: $p" >&2; exit 2; }
            stage "$p" "$(version_of "$dir/Cargo.toml")"
            put 755 "$BIN/$p" "$PREFIX/bin/$p"
            for f in "$dir"/data/*.desktop; do
                [ -e "$f" ] && put_text 644 "$f" "$PREFIX/share/applications/$(basename "$f")"
            done
            for f in "$dir"/data/*.svg; do
                [ -e "$f" ] && put 644 "$f" "$PREFIX/share/icons/hicolor/scalable/apps/$(basename "$f")"
            done
            # Translations: English is built into the binary, the others are read
            # at start (only the active language).
            for f in "$dir"/i18n/*.json; do
                [ -e "$f" ] && [ "${f##*/}" != en.json ] && put 644 "$f" "$PREFIX/share/lite/i18n/$p/${f##*/}"
            done
            # Desktop widgets the app draws (`<app> --widgets`), for lite-widgets.
            [ -e "$dir/data/widgets.json" ] && put 644 "$dir/data/widgets.json" "$PREFIX/share/lite/widgets/$p.json"
            put 644 "$dir/README.md" "$PREFIX/share/doc/$p/README.md"
            finish
            ;;
        *) echo "unknown package: $p" >&2; exit 2 ;;
    esac
done
rm -rf "$OUT/stage"
