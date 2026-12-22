#!/bin/sh
# Builds lite-browser for one distribution and packs it as its archive.
#
#   packaging/browser/build.sh deb|rpm|apk OUT
#
# Runs as root inside that distribution's own container (debian:13, fedora,
# alpine:3.24). The browser's pages are drawn by Qt WebEngine (Chromium),
# which is never static and never the same build on two distributions, so
# unlike the rest of Lite this one app links the distribution's Qt 6 and is
# built once per distribution, like lite-swayfx (docs/packaging.md#browser).
# It installs the build tools and Qt's -dev packages with the distribution's
# package manager, Rust with rustup, runs scripts/package.sh for lite-browser
# with the system's own target and writes to OUT:
#
#   lite-browser-<version>-<fmt>.tar.gz   the files, laid out from /
#   lite-browser-<version>-<fmt>.depends  the system packages it needs, one per line
set -eu
umask 022
export LC_ALL=C.UTF-8

FMT=${1:?usage: build.sh deb|rpm|apk OUT}
OUT=${2:?OUT}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
WORK=${LITE_BROWSER_WORK:-$(mktemp -d)}

die() { echo "error: $*" >&2; exit 1; }

# Build tools, Qt 6 WebEngine's development files. The run-time pieces the
# binary does not link but needs are named in EXTRA: Chromium's helper
# process (QtWebEngineProcess) and Qt's Wayland platform plugin.
case $FMT in
deb)
    export DEBIAN_FRONTEND=noninteractive
    apt-get update -qq
    apt-get install -y -qq --no-install-recommends ca-certificates curl gcc g++ libc6-dev make pkgconf python3 file \
        qt6-base-dev qt6-webengine-dev dpkg-dev >/dev/null
    TARGET=x86_64-unknown-linux-gnu
    EXTRA="libqt6webenginecore6-bin qt6-wayland"
    ;;
rpm)
    dnf install -y -q --setopt=install_weak_deps=False curl gcc gcc-c++ make pkgconf-pkg-config python3 file \
        qt6-qtbase-devel qt6-qtwebengine-devel >/dev/null
    TARGET=x86_64-unknown-linux-gnu
    EXTRA="qt6-qtwebengine qt6-qtwayland"
    ;;
apk)
    # GNU tar: scripts/package.sh sets the owner and modes in the archive.
    apk add -q curl build-base pkgconf python3 file bash tar qt6-qtbase-dev qt6-qtwebengine-dev
    TARGET=x86_64-unknown-linux-musl
    EXTRA="qt6-qtwebengine qt6-qtwayland"
    # Qt is a shared library: the program links musl dynamically too.
    export RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=-crt-static"
    # .cargo/config.toml links this target with rust-lld for the static build;
    # against the system's libraries the compiler driver must link.
    export CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=cc
    ;;
*) die "unknown format: $FMT" ;;
esac

# Rust: the stable toolchain, as the static build uses.
export CARGO_HOME="$WORK/cargo" RUSTUP_HOME="$WORK/rustup"
if [ ! -x "$CARGO_HOME/bin/cargo" ]; then
    curl -fsSL --retry 3 https://sh.rustup.rs | sh -s -- -y -q --profile minimal --default-toolchain stable --no-modify-path >/dev/null
fi
export PATH="$CARGO_HOME/bin:$PATH"

# Without Qt the crate builds a window-less binary (only --mcp): refuse that here.
export LITE_BROWSER_REQUIRE_QT=1
export CARGO_TARGET_DIR="$WORK/target"
rm -rf "$WORK/dist"
sh "$ROOT/scripts/package.sh" -t "$TARGET" -p /usr -o "$WORK/dist" lite-browser
archive=$(ls "$WORK"/dist/lite-browser-*-x86_64.tar.gz) || die "no archive"
version=${archive##*/lite-browser-}
version=${version%-x86_64.tar.gz}

D="$WORK/dest"
rm -rf "$D"
mkdir -p "$D"
tar -xzf "$archive" -C "$D"
BIN="$D/usr/bin/lite-browser"
[ -x "$BIN" ] || die "$BIN missing"
missing=$(ldd "$BIN" 2>&1 | grep 'not found' || true)
[ -z "$missing" ] || die "unresolved libraries: $missing"

# What the program links directly (DT_NEEDED), as dependencies the package
# manager resolves (the same rule as packaging/swayfx/build.sh): the packages
# that own them on Debian, the sonames on Fedora and Alpine.
needed=$(readelf -d "$BIN" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | sort -u)
deps=$( (for n in $needed; do
    case $FMT in
    deb) case $n in libc.so.*|libm.so.*|ld-linux*|libgcc_s.so.*) continue ;; esac
        l=$(ldd "$BIN" | awk -v n="$n" '$1 == n && $2 == "=>" {print $3; exit}')
        o=$(dpkg -S "$l" 2>/dev/null || dpkg -S "$(readlink -f "$l")" 2>/dev/null) || die "no package owns $n ($l)"
        o=${o%%:*} ;;
    rpm) case $n in libc.so.*|libm.so.*|ld-linux*|libgcc_s.so.*) continue ;; esac
        o="$n()(64bit)"
        rpm -q --whatprovides "$o" >/dev/null 2>&1 || die "nothing provides $o" ;;
    apk) case $n in libc.musl*|ld-musl*) continue ;; esac
        o="so:$n"
        apk info -e "$o" >/dev/null 2>&1 || apk search -q -x "$o" 2>/dev/null | grep -q . || die "nothing provides $o" ;;
    esac
    echo "$o"
done; for e in $EXTRA; do echo "$e"; done) | sort -u)

mkdir -p "$OUT"
name="lite-browser-$version-$FMT"
if tar --version 2>/dev/null | grep -q GNU; then
    tar --sort=name --owner=0 --group=0 --numeric-owner -C "$D" -czf "$OUT/$name.tar.gz" .
else # busybox tar (Alpine): runs as root, so the files are root's already
    tar -C "$D" -czf "$OUT/$name.tar.gz" .
fi
echo "$deps" > "$OUT/$name.depends"
echo "$OUT/$name.tar.gz ($(du -h "$OUT/$name.tar.gz" | cut -f1)), depends on: $(echo "$deps" | tr '\n' ' ')"
[ -z "${HOST_UID:-}" ] || chown -R "$HOST_UID" "$OUT"
