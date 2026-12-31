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
# PACKAGE is lite-<folder> for any app under apps/, lite-session, lite-icons (the
# icon library), lite-boot (boot menu and splash), lite-t2 (Macs with the T2 chip), lite-experimental or lite-voice (speech, voice/). None means all of them except
# lite-browser, which links Qt WebEngine and is built per distribution
# (packaging/browser/build.sh runs this script with the system's target), and the
# games lite-happywalk and lite-oorbit, built per C library
# (packaging/games/build.sh).
# lite-voice links Vosk and eSpeak NG from the native archive of
# voice/native/build.sh (LITE_VOICE_NATIVE, voice/README.md); LITE_VOICE_OFFLINE=0
# packages it without them (remote engines only).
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
        *) sed -n '2,20p' "$0"; exit 2 ;;
    esac
done
shift $((OPTIND - 1))

# Every app under apps/ (a folder with a Cargo.toml) is a package named lite-<folder>.
APPS=$(for d in "$ROOT"/apps/*/Cargo.toml; do n=${d%/Cargo.toml}; printf 'lite-%s ' "${n##*/}"; done)
# Apps that link the distribution's libraries are built per distribution
# (packaging/<name>/build.sh, packaging/games/build.sh): only when named, with
# that system's target.
PER_DISTRO="lite-browser lite-happywalk lite-oorbit"
DEFAULT=$(for a in $APPS; do case " $PER_DISTRO " in *" $a "*) ;; *) printf '%s ' "$a" ;; esac; done)
PACKAGES=${*:-$DEFAULT lite-ui lite-session lite-icons lite-boot lite-t2 lite-voice}
ARCH=${TARGET%%-*}
case " $PACKAGES " in *" lite-session "*) NEED_BG=1 ;; *) NEED_BG=0 ;; esac

# Apps that draw with lite-ui load it from the lite-ui package (scripts/shared-build.sh),
# so that a correction of the library updates the library alone. That build is for
# 64-bit musl; other targets link it in. LITE_SHARED=0 does the same here.
EXPERIMENTAL="lite-thread lite-phone lite-experimental"
# The applications that open as boards in the experimental session (docs/boards.md): it carries its own.
BOARDS="lite-capture lite-word lite-mail lite-calc lite-impress lite-photos lite-studio"
# The one with C++ inside (scripts/static-build.sh).
BOARDS_CXX=lite-mail
uses_ui() { case " $EXPERIMENTAL " in *" $1 "*) return 1 ;; esac; grep -Eq '^lite-ui *=' "$ROOT/apps/${1#lite-}/Cargo.toml"; }
SHARE=0
[ "$TARGET" = x86_64-unknown-linux-musl ] && SHARE=${LITE_SHARED:-1}
shared=""
if [ "$SHARE" = 1 ]; then
    for p in $PACKAGES; do
        case " $APPS " in *" $p "*)
            case " $PER_DISTRO " in *" $p "*) ;; *) uses_ui "$p" && shared="$shared $p" ;; esac ;;
        esac
    done
    # lite-session's wallpaper is painted by lite-background, built for it here.
    case " $PACKAGES " in *" lite-session "*)
        case " $shared " in *" lite-background "*) ;; *) shared="$shared lite-background" ;; esac ;;
    esac
    # Asked alone, the library still needs a program to be built for.
    case " $PACKAGES " in *" lite-ui "*) [ -n "$shared" ] || shared=" lite-background" ;; esac
    # Its archive comes with every build against it (the programs are tried with
    # it); only a release that names lite-ui publishes it.
    case " $PACKAGES " in *" lite-ui "*) ;; *) [ -z "$shared" ] || PACKAGES="$PACKAGES lite-ui" ;; esac
fi

# One cargo call for every binary needed: the workspace shares the build.
# An app with a workspace and a Cargo.lock of its own (lite-happywalk: Bevy) is
# built apart, from its folder.
crates=""
own=""
for p in $PACKAGES; do
    case " $shared " in *" $p "*) continue ;; esac
    case " $APPS " in *" $p "*)
        if grep -q '^\[workspace\]' "$ROOT/apps/${p#lite-}/Cargo.toml"; then own="$own $p"; else crates="$crates -p $p"; fi ;;
    esac
done
[ "$NEED_BG" = 1 ] && [ "$SHARE" != 1 ] && case "$crates" in *"-p lite-background"*) ;; *) crates="$crates -p lite-background" ;; esac
# The experimental session has its own Chat, clipboard and Settings, whole programs like the thread.
case " $PACKAGES " in *" lite-experimental "*) crates="$crates -p lite-chat -p lite-clipboard -p lite-settings"; for b in $BOARDS; do [ "$b" = "$BOARDS_CXX" ] || crates="$crates -p $b"; done ;; esac
# ... and its own voice, which waits for the assistant's name.
features=""
case " $PACKAGES " in *" lite-voice "*|*" lite-experimental "*)
    crates="$crates -p lite-voice"
    if [ "${LITE_VOICE_OFFLINE:-1}" != 0 ]; then
        native=${LITE_VOICE_NATIVE:-$HOME/.cache/lite-voice-native/1-${TARGET%%-*}-musl}
        [ -f "$native/lib/liblitevoice.a" ] || { echo "lite-voice: no native archive at $native (voice/README.md; LITE_VOICE_OFFLINE=0 to package without Vosk and eSpeak NG)" >&2; exit 2; }
        export LITE_VOICE_NATIVE="$native"
        features="--features lite-voice/offline"
    fi ;;
esac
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

flags=${CPU:+-C target-cpu=$CPU}
# The C code too (SQLite and others): said outright, because a distribution may
# build its compiler for newer processors by default (Ubuntu's amd64v3 does, and
# old ones then stop at the first AVX instruction). Last on the command line, so
# it wins.
case "$TARGET" in x86_64-*)
    cf_var="CFLAGS_$(echo "$TARGET" | tr - _)"
    eval "export $cf_var=\"\${$cf_var:-} -march=${CPU:-x86-64} -mtune=${CPU:-generic}\"" ;;
esac
# Not --locked: its Cargo.lock pins Bevy and the rest, but Lite's own crates it uses
# by path change their versions and dependencies without it, and a release must not
# stop on that. cargo then updates only their entries.
for p in $own; do
    (cd "$ROOT/apps/${p#lite-}" && RUSTFLAGS="${RUSTFLAGS:-} $flags" CARGO_TARGET_DIR="$TARGET_DIR" \
        cargo build --release --target "$TARGET" -p "$p")
done
if [ -n "$crates" ]; then
    # shellcheck disable=SC2086
    (cd "$ROOT" && RUSTFLAGS="${RUSTFLAGS:-} $flags" CARGO_TARGET_DIR="$TARGET_DIR" \
        cargo build --release --locked --target "$TARGET" $crates $features)
fi
BIN="$TARGET_DIR/$TARGET/release"
case " $PACKAGES " in *" lite-experimental "*) "$ROOT/scripts/static-build.sh" ${CPU:+-c "$CPU"} -o "$BIN" "$BOARDS_CXX"
    # What draws dots with the graphics card opens its driver, so it uses the system's C library: one for each (gl/README.md).
    "$ROOT/scripts/static-build.sh" ${CPU:+-c "$CPU"} -d -o "$BIN/musl" lite-gl
    (cd "$ROOT" && RUSTFLAGS="$flags" CARGO_TARGET_DIR="$TARGET_DIR" cargo build --release --locked --target "$ARCH-unknown-linux-gnu" -p lite-gl) ;;
esac
SHARED="$TARGET_DIR/shared"
if [ -n "$shared" ] && [ -n "${LITE_SHARED_PREBUILT:-}" ]; then
    # What scripts/shared-build.sh made of these sources before (the check of the branch).
    SHARED=$(cd "$LITE_SHARED_PREBUILT" && pwd)
    for p in $shared; do [ -x "$SHARED/$p" ] || { echo "$p is not in $SHARED" >&2; exit 2; }; done
elif [ -n "$shared" ]; then
    rm -rf "$SHARED"
    # shellcheck disable=SC2086
    "$ROOT/scripts/shared-build.sh" ${CPU:+-c "$CPU"} -o "$SHARED" $shared
fi

# Where the programs of a package are.
bin_of() { case " $shared " in *" $1 "*) echo "$SHARED" ;; *) echo "$BIN" ;; esac; }
# Runs a program built against the shared library before it is installed.
run_built() {
    if [ "$SHARE" = 1 ]; then
        "$SHARED/lib/ld-musl-x86_64.so.1" --library-path "$SHARED/lib" "$SHARED/$1" "$2" "$3" "$4" "$5" "$6"
    else
        program=$1
        shift
        "$BIN/$program" "$@"
    fi
}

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

# The licences of the crates inside a program, which are linked statically.
crate_licenses() { # crate_licenses <Cargo.toml> [file name]
    L="$STAGE$PREFIX/share/licenses/$PKG"
    mkdir -p "$L"
    python3 "$ROOT/scripts/release/crate-licenses.py" "$1" --target "$TARGET" > "$L/${2:-LICENSES.crates.txt}"
    gzip -9nf "$L/${2:-LICENSES.crates.txt}"
    chmod 644 "$L/${2:-LICENSES.crates.txt}.gz"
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
            # SwayFX's part of it, included only when lite-session starts lite-swayfx.
            put 644 "$S/sway-swayfx.conf" /etc/lite/sway-swayfx.conf
            put_text 644 "$S/lite.desktop" /usr/share/wayland-sessions/lite.desktop
            # What opens what until the user chooses (docs/default-apps.md).
            put 644 "$ROOT/core/data/lite-mimeapps.list" "$PREFIX/share/applications/lite-mimeapps.list"
            put_text 755 "$S/greeter/lite-greeter" "$PREFIX/bin/lite-greeter"
            put_text 644 "$S/greeter/sway-greeter.conf" /etc/greetd/sway-greeter.conf
            put_text 644 "$S/greeter/gtkgreet.css" /etc/greetd/gtkgreet.css
            # greetd's own config.toml and environments belong to greetd: shipped as
            # examples, copied by hand (docs/session.md).
            put_text 644 "$S/greeter/greetd-config.toml" "$PREFIX/share/lite/greetd/config.toml"
            put 644 "$S/greeter/environments" "$PREFIX/share/lite/greetd/environments"
            put_text 755 "$S/system/lite-powerctl" "$PREFIX/sbin/lite-powerctl"
            put_text 644 "$S/system/lite-doas.conf" "$PREFIX/share/lite/doas/lite.conf"
            put 644 "$S/system/90-lite-backlight.rules" /usr/lib/udev/rules.d/90-lite-backlight.rules
            put 644 "$S/system/90-lite-gpu-clock.rules" /usr/lib/udev/rules.d/90-lite-gpu-clock.rules
            # The login screen's background: the Night preset at the netbook's size.
            mkdir -p "$STAGE$PREFIX/share/lite"
            run_built lite-background png "$STAGE$PREFIX/share/lite/wallpaper.png" 1024 600 0 2>/dev/null ||
                echo "note: $TARGET binaries do not run here, wallpaper.png left out" >&2
            put 644 "$S/README.md" "$PREFIX/share/doc/lite-session/README.md"
            finish
            ;;
        lite-experimental)
            # The session where the thread is the desktop (docs/thread.md).
            S="$ROOT/experimental"
            stage lite-experimental "$(version_of "$S/VERSION.toml")"
            put_text 755 "$S/lite-experimental" "$PREFIX/bin/lite-experimental"
            put_text 644 "$S/sway-config" /etc/lite/sway-config-experimental
            put_text 644 "$S/lite-experimental.desktop" /usr/share/wayland-sessions/lite-experimental.desktop
            # A prefix of its own: a program finds its translations beside its bin/.
            for b in lite-chat lite-clipboard lite-settings lite-voice $BOARDS; do
                put 755 "$BIN/$b" "$PREFIX/lib/lite/experimental/bin/$b"
                dir="$ROOT/apps/${b#lite-}"
                for f in "$dir"/i18n/*.json; do
                    [ -e "$f" ] && [ "${f##*/}" != en.json ] && put 644 "$f" "$PREFIX/lib/lite/experimental/share/lite/i18n/$b/${f##*/}"
                done
                for f in "$dir"/licenses/*; do
                    [ -e "$f" ] && put 644 "$f" "$PREFIX/share/licenses/lite-experimental/${b#lite-}-${f##*/}"
                done
            done
            put 755 "$BIN/musl/lite-gl" "$PREFIX/lib/lite/lite-gl-musl"
            put 755 "$TARGET_DIR/$ARCH-unknown-linux-gnu/release/lite-gl" "$PREFIX/lib/lite/lite-gl-gnu"
            for b in $BOARDS; do crate_licenses "$ROOT/apps/${b#lite-}/Cargo.toml" "LICENSES.${b#lite-}-crates.txt"; done
            crate_licenses "$ROOT/apps/chat/Cargo.toml"
            crate_licenses "$ROOT/gl/Cargo.toml" LICENSES.gl-crates.txt
            crate_licenses "$ROOT/apps/settings/Cargo.toml" LICENSES.settings-crates.txt
            crate_licenses "$ROOT/voice/Cargo.toml" LICENSES.voice-crates.txt
            for f in "$ROOT"/voice/native/licenses/*.txt; do
                put 644 "$f" "$PREFIX/share/licenses/lite-experimental/LICENSE.$(basename "$f")"
            done
            put 644 "$S/README.md" "$PREFIX/share/doc/lite-experimental/README.md"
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
        lite-boot)
            # The boot menu's theme and the splash (docs/boot.md): their images are kept in boot/.
            stage lite-boot "$(version_of "$ROOT/boot/VERSION.toml")"
            (cd "$ROOT/boot/grub" && find . -type f | sort) | while read -r f; do put 644 "$ROOT/boot/grub/$f" "$PREFIX/share/lite/boot/grub/${f#./}"; done
            for f in "$ROOT"/boot/plymouth/*; do put 644 "$f" "$PREFIX/share/plymouth/themes/lite/${f##*/}"; done
            put 755 "$ROOT/boot/lite-boot-setup" "$PREFIX/sbin/lite-boot-setup"
            put 755 "$ROOT/boot/31_lite" /etc/grub.d/31_lite
            put 755 "$ROOT/boot/initramfs/hook" "$PREFIX/share/initramfs-tools/hooks/zz-lite-graphics"
            put 755 "$ROOT/boot/initramfs/early" "$PREFIX/share/initramfs-tools/scripts/init-top/lite-graphics"
            put 644 "$ROOT/boot/NOTICE" "$PREFIX/share/licenses/lite-boot/NOTICE"
            finish
            ;;
        lite-t2)
            # Macs with the T2 chip (docs/t2.md): each part is put to use at the start, by model.
            stage lite-t2 "$(version_of "$ROOT/t2/VERSION.toml")"
            S="$ROOT/t2"
            for f in setup is-t2 audio-watchdog touchbar screen-resume; do put 755 "$S/$f" "$PREFIX/lib/lite/t2/$f"; done
            for f in bluetooth.conf speakers-16_1.conf screen.conf screen.modules; do put 644 "$S/$f" "$PREFIX/share/lite/t2/$f"; done
            for f in "$S"/16_1/*; do put 644 "$f" "$PREFIX/share/lite/t2/16_1/${f##*/}"; done
            for f in lite-t2 lite-t2-touchbar lite-t2-screen; do put 644 "$S/$f.service" "$PREFIX/lib/systemd/system/$f.service"; done
            for f in t2fanrd tiny-dfr kait2en-t2-touchid; do put 644 "$S/only-on-t2.conf" "$PREFIX/lib/systemd/system/$f.service.d/lite.conf"; done
            put 644 "$S/lite-t2-audio.service" "$PREFIX/lib/systemd/user/lite-t2-audio.service"
            # On without a postinst, so nothing stays behind when the package goes.
            wants() { unit=$1; kind=$2; shift 2; for t in "$@"; do mkdir -p "$STAGE$PREFIX/lib/systemd/$kind/$t.wants"; ln -s "../$unit" "$STAGE$PREFIX/lib/systemd/$kind/$t.wants/$unit"; done; }
            sleeps="suspend.target hibernate.target hybrid-sleep.target suspend-then-hibernate.target"
            wants lite-t2.service system multi-user.target
            wants lite-t2-touchbar.service system multi-user.target $sleeps
            wants lite-t2-screen.service system $sleeps
            wants lite-t2-audio.service user default.target
            put 644 "$S/90-lite-t2.rules" /usr/lib/udev/rules.d/90-lite-t2.rules
            put 755 "$S/initramfs-hook" "$PREFIX/share/initramfs-tools/hooks/zz-lite-t2"
            for f in LICENSE.mit LICENSE.asahi-audio; do put 644 "$S/$f" "$PREFIX/share/licenses/lite-t2/$f"; done
            finish
            ;;
        lite-ui)
            # The library every app draws with, and what it needs to load on any
            # distribution. Programs name these paths, whatever the prefix.
            stage lite-ui "$(version_of "$ROOT/ui/Cargo.toml")"
            for f in "$SHARED"/lib/liblite_ui.so "$SHARED"/lib/libstd-*.so "$SHARED"/lib/libgcc_s.so.1; do
                put 644 "$f" "/usr/lib/lite/${f##*/}"
            done
            put 755 "$SHARED/lib/ld-musl-x86_64.so.1" /usr/lib/lite/ld-musl-x86_64.so.1
            put 644 "$SHARED/lib/abi" "$PREFIX/share/lite/ui/abi"
            put 644 "$ROOT/ui/README.md" "$PREFIX/share/doc/lite-ui/README.md"
            put 644 "$ROOT/ui/NOTICE" "$PREFIX/share/licenses/lite-ui/NOTICE"
            crate_licenses "$ROOT/ui/Cargo.toml"
            finish
            ;;
        lite-voice)
            # The voice daemon and eSpeak NG's data (Lite's languages); Vosk
            # models are downloaded on demand into ~/.local/share/lite/voice.
            stage lite-voice "$(version_of "$ROOT/voice/Cargo.toml")"
            put 755 "$BIN/lite-voice" "$PREFIX/bin/lite-voice"
            if [ -n "${LITE_VOICE_NATIVE:-}" ]; then
                (cd "$LITE_VOICE_NATIVE/share" && find espeak-ng-data -type f | sort) |
                    while read -r f; do put 644 "$LITE_VOICE_NATIVE/share/$f" "$PREFIX/share/lite/voice/$f"; done
                put 644 "$LITE_VOICE_NATIVE/VERSION" "$PREFIX/share/doc/lite-voice/NATIVE-VERSION"
            fi
            put 644 "$ROOT/voice/README.md" "$PREFIX/share/doc/lite-voice/README.md"
            for f in "$ROOT"/voice/native/licenses/*.txt; do
                put 644 "$f" "$PREFIX/share/licenses/lite-voice/LICENSE.$(basename "$f")"
            done
            crate_licenses "$ROOT/voice/Cargo.toml"
            finish
            ;;
        lite-*)
            dir="$ROOT/apps/${p#lite-}"
            [ -d "$dir" ] || { echo "unknown package: $p" >&2; exit 2; }
            stage "$p" "$(version_of "$dir/Cargo.toml")"
            from=$(bin_of "$p")
            put 755 "$from/$p" "$PREFIX/bin/$p"
            # The library it was built against: nfpm-configs.py makes it depend on it.
            [ "$from" = "$BIN" ] || put 644 "$SHARED/lib/abi" "$PREFIX/share/lite/ui/built-against/$p"
            crate_licenses "$dir/Cargo.toml"
            if [ "$p" = lite-studio ] && [ "$from" != "$BIN" ] && [ ! -d "$from/lib-host" ]; then
                echo "lite-studio: no program for its plug-ins in $from (scripts/shared-build.sh)" >&2; exit 2
            fi
            # What runs Studio's plug-ins, one for each C library (scripts/shared-build.sh).
            for f in "$from"/lib-host/"$p"-host-*; do
                [ -e "$f" ] && put 755 "$f" "/usr/lib/lite/${f##*/}"
            done
            # Helper programs of the app (other [[bin]] targets, as lite-bar-weather).
            for b in $(sed -n 's/^name = "\(lite-[a-z0-9-]*\)"$/\1/p' "$dir/Cargo.toml" | sort -u); do
                [ "$b" != "$p" ] && [ -e "$from/$b" ] && put 755 "$from/$b" "$PREFIX/bin/$b"
            done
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
            # Programs the app runs as root through pkexec, their polkit actions,
            # and files they read (lite-store: the repository keys).
            for f in "$dir"/data/libexec/*; do
                [ -e "$f" ] && put_text 755 "$f" "$PREFIX/libexec/lite/${f##*/}"
            done
            for f in "$dir"/data/*.policy; do
                [ -e "$f" ] && put_text 644 "$f" "/usr/share/polkit-1/actions/${f##*/}"
            done
            for f in "$dir"/data/keys/*; do
                [ -e "$f" ] && put 644 "$f" "$PREFIX/share/lite/${p#lite-}/keys/${f##*/}"
            done
            # A service of the machine (lite-sync-server): its configuration, a systemd
            # unit and an OpenRC script. nfpm-configs.py gives each distribution its own.
            for f in "$dir"/data/*.conf; do
                [ -e "$f" ] && put 644 "$f" "/etc/${f##*/}"
            done
            for f in "$dir"/data/*.service; do
                [ -e "$f" ] && put_text 644 "$f" "$PREFIX/lib/systemd/system/${f##*/}"
            done
            for f in "$dir"/data/*.rules; do
                [ -e "$f" ] && put_text 644 "$f" "/usr/lib/udev/rules.d/${f##*/}"
            done
            for f in "$dir"/data/*.openrc; do
                [ -e "$f" ] && put_text 755 "$f" "/etc/init.d/$(basename "$f" .openrc)"
            done
            # Licences of C and C++ code inside the program (lite-mail: litehtml, gumbo).
            for f in "$dir"/licenses/*; do
                [ -e "$f" ] && put 644 "$f" "$PREFIX/share/licenses/$p/${f##*/}"
            done
            # AppStream metainfo, for lite-store and every software centre (docs/store.md).
            if command -v python3 >/dev/null 2>&1; then
                mkdir -p "$STAGE$PREFIX/share/metainfo"
                python3 "$ROOT/scripts/release/appstream.py" metainfo "$p" > "$STAGE$PREFIX/share/metainfo/io.github.askscience.$(echo "$p" | tr - _).metainfo.xml"
            fi
            put 644 "$dir/README.md" "$PREFIX/share/doc/$p/README.md"
            finish
            ;;
        *) echo "unknown package: $p" >&2; exit 2 ;;
    esac
done
rm -rf "$OUT/stage"
