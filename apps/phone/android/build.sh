#!/bin/sh
# Builds the app: the Rust library for each processor, then the package.
#   build.sh [arm64-v8a armeabi-v7a x86_64]     (arm64-v8a without arguments)
# Needs ANDROID_HOME (with the ndk) and `gradle` on the PATH.
set -eu
cd "$(dirname "$0")"
: "${ANDROID_HOME:?}"
NDK=${ANDROID_NDK_HOME:-$(ls -d "$ANDROID_HOME"/ndk/* | tail -n 1)}
BIN=$NDK/toolchains/llvm/prebuilt/linux-x86_64/bin
export PATH="$BIN:$PATH"
[ $# -gt 0 ] || set -- arm64-v8a
for abi; do
    case $abi in
        arm64-v8a) t=aarch64-linux-android cc=$t ;;
        armeabi-v7a) t=armv7-linux-androideabi cc=armv7a-linux-androideabi ;;
        x86_64) t=x86_64-linux-android cc=$t ;;
        *) echo "unknown processor: $abi" >&2; exit 2 ;;
    esac
    low=$(echo $t | tr - _) up=$(echo $t | tr a-z- A-Z_)
    # From Android 15 on, memory may come in pages of 16 KB.
    env "CC_$low=${cc}26-clang" "AR_$low=llvm-ar" "CARGO_TARGET_${up}_LINKER=${cc}26-clang" \
        "CARGO_TARGET_${up}_RUSTFLAGS=-Clink-arg=-Wl,-z,max-page-size=16384" \
        cargo build --release --manifest-path native/Cargo.toml --target $t
    mkdir -p native/out/$abi
    cp native/target/$t/release/liblitephone.so native/out/$abi/
done
gradle --console=plain -q :app:assembleDebug
ls -l app/build/outputs/apk/debug/app-debug.apk
