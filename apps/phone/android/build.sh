#!/bin/sh
# Builds the app: the Rust library for each processor, then the package.
#   build.sh [arm64-v8a armeabi-v7a x86_64]     (arm64-v8a without arguments)
# Needs ANDROID_HOME (with the ndk) and `gradle` on the PATH, and Roboto (ROBOTO: its folder).
set -eu
cd "$(dirname "$0")"
: "${ANDROID_HOME:?}"
NDK=${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | tail -n 1)}
BIN=$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin
export PATH="$BIN:$PATH"
[ $# -gt 0 ] || set -- arm64-v8a
# Lite's home and the apps that come with it: the same programs as on a computer.
APPS="thread notes tasks calendar contacts"
root=../../..
# (native/out too: a processor built before and not asked for now would stay in.)
rm -rf native/assets native/out
mkdir -p native/assets/lite/fonts native/assets/lite/i18n
cp -r $root/icons native/assets/lite/
rm -rf native/assets/lite/icons/store native/assets/lite/icons/README.md
# PHONE_TRIAL: the phone.json of a phone paired ahead (link/examples/pair.rs). Whoever has
# such an app is that phone: only for a test computer, never to publish.
[ -z "${PHONE_TRIAL:-}" ] || cp "$PHONE_TRIAL" native/assets/trial.json
for f in Regular Medium Light Bold Italic MediumItalic; do
    cp "${ROBOTO:-/usr/share/fonts/truetype/roboto/unhinted/RobotoTTF}/Roboto-$f.ttf" native/assets/lite/fonts/
done
for a in $APPS; do
    mkdir -p native/assets/lite/i18n/lite-$a
    cp $root/apps/$a/i18n/*.json native/assets/lite/i18n/lite-$a/
done
for abi; do
    case $abi in
        arm64-v8a) t=aarch64-linux-android cc=$t ;;
        armeabi-v7a) t=armv7-linux-androideabi cc=armv7a-linux-androideabi ;;
        x86_64) t=x86_64-linux-android cc=$t ;;
        *) echo "unknown processor: $abi" >&2; exit 2 ;;
    esac
    low=$(echo $t | tr - _) up=$(echo $t | tr a-z- A-Z_)
    # From Android 15 on, memory may come in pages of 16 KB.
    export "CC_$low=${cc}26-clang" "AR_$low=llvm-ar" "CARGO_TARGET_${up}_LINKER=${cc}26-clang" \
        "CARGO_TARGET_${up}_RUSTFLAGS=-Clink-arg=-Wl,-z,max-page-size=16384"
    cargo build --release --manifest-path native/Cargo.toml --target $t
    mkdir -p native/out/$abi
    cp native/target/$t/release/liblitephone.so native/out/$abi/
    # (One call for all of them: what they share is compiled in parallel.)
    cargo build --release --manifest-path $root/Cargo.toml --target $t $(for a in $APPS; do echo "-p lite-$a --bin lite-$a"; done)
    for a in $APPS; do
        cp "${CARGO_TARGET_DIR:-$root/target}/$t/release/lite-$a" "native/out/$abi/liblite_$a.so"
        llvm-strip "native/out/$abi/liblite_$a.so"
    done
done
gradle --console=plain -q :app:assembleDebug
ls -l app/build/outputs/apk/debug/app-debug.apk
