#!/bin/sh
# Builds lite-voice-whisper, the helper that runs Whisper for lite-voice: a
# static musl binary with CTranslate2 (the engine of faster-whisper) and oneDNN
# linked in, for the processor, once, on Alpine.
#
#   whisper.sh WORK OUT
#
# WORK holds the sources and the build tree (about 1 GB); OUT receives
#   lite-voice-whisper-<WHISPER_VERSION>-<arch>-musl.zip and its .sha256
#   LICENSE-whisper.txt
# The zip's size and SHA-256 are pinned in voice/src/whisper.rs.
#
# Why a helper: as Piper's (piper.sh), most machines never use it, and its
# memory goes back to the system when it ends. Why not faster-whisper itself:
# it is Python, and CTranslate2 publishes no build for musl; this one file runs
# on every distribution, with the same engine and the same models.
#
# Runs in any Alpine with build-base, cmake, samurai, git, linux-headers, zip.
# The objects target x86-64 (SSE2); CTranslate2 and oneDNN choose SSE4.1, AVX,
# AVX2 or AVX-512 code when they run.

set -eu

WHISPER_VERSION=1
WORK=$(mkdir -p "$1" && cd "$1" && pwd)
OUT=$(mkdir -p "$2" && cd "$2" && pwd)
JOBS=${JOBS:-$(nproc)}
ARCH=$(uname -m)
HERE=$(cd "$(dirname "$0")" && pwd)

CT2_TAG=v4.9.5
CT2_COMMIT=9682411cc1fe1251617838ea02e70fa91112159b
DNNL_TAG=v3.5.3
DNNL_COMMIT=66f0cb9eb66affd2da3bf5f8d897376f04aae6af
FLAGS="-O2 -ffunction-sections -fdata-sections -U_FORTIFY_SOURCE"

# fetch DIR URL TAG COMMIT
fetch() {
    [ -d "$1/.git" ] || git clone -q --depth 1 --recurse-submodules --shallow-submodules -b "$3" "$2" "$1"
    git config --global --add safe.directory "$1"
    [ "$(git -C "$1" rev-parse HEAD)" = "$4" ] || { echo "$1 is not at $4" >&2; exit 1; }
}
fetch "$WORK/onednn" https://github.com/uxlfoundation/oneDNN "$DNNL_TAG" "$DNNL_COMMIT"
fetch "$WORK/ctranslate2" https://github.com/OpenNMT/CTranslate2 "$CT2_TAG" "$CT2_COMMIT"

# build NAME: what went wrong, not the whole log.
build() {
    cmake --build "$WORK/$1-build" -j "$JOBS" --target install >"$WORK/$1.log" 2>&1 && return
    grep -A12 -i "error" "$WORK/$1.log" | head -60 >&2
    exit 1
}
# Only what CTranslate2 calls: products of matrices, convolutions, reorders.
CFLAGS="$FLAGS" CXXFLAGS="$FLAGS" cmake -S "$WORK/onednn" -B "$WORK/onednn-build" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX="$WORK/prefix" -DCMAKE_INSTALL_LIBDIR=lib \
    -DONEDNN_LIBRARY_TYPE=STATIC -DONEDNN_BUILD_EXAMPLES=OFF -DONEDNN_BUILD_TESTS=OFF -DONEDNN_BUILD_GRAPH=OFF \
    -DONEDNN_ENABLE_WORKLOAD=INFERENCE -DONEDNN_ENABLE_PRIMITIVE="CONVOLUTION;REORDER" \
    -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DONEDNN_ARCH_OPT_FLAGS="" -DONEDNN_ENABLE_JIT_PROFILING=OFF -DONEDNN_ENABLE_ITT_TASKS=OFF >/dev/null
build onednn
CFLAGS="$FLAGS" CXXFLAGS="$FLAGS" cmake -S "$WORK/ctranslate2" -B "$WORK/ctranslate2-build" -G Ninja \
    -DCMAKE_BUILD_TYPE=Release -DCMAKE_POLICY_VERSION_MINIMUM=3.5 -DCMAKE_INSTALL_PREFIX="$WORK/prefix" -DCMAKE_INSTALL_LIBDIR=lib \
    -DCMAKE_PREFIX_PATH="$WORK/prefix" -DBUILD_SHARED_LIBS=OFF -DBUILD_CLI=OFF -DWITH_MKL=OFF -DWITH_DNNL=ON -DOPENMP_RUNTIME=COMP >/dev/null
build ctranslate2

LIBS=$(find "$WORK/prefix/lib" "$WORK/ctranslate2-build" -name '*.a' ! -path '*/ctranslate2-build/libctranslate2.a' | sort)
g++ -std=c++17 $FLAGS -Wall -I"$WORK/prefix/include" -I"$WORK/ctranslate2/third_party/spdlog/include" -c -o "$WORK/whisper.o" "$HERE/whisper/lite-voice-whisper.cc"
g++ -static -fopenmp -Wl,--gc-sections -o "$WORK/lite-voice-whisper" "$WORK/whisper.o" -Wl,--start-group $LIBS -Wl,--end-group -lpthread -lm
strip "$WORK/lite-voice-whisper"

{
    echo "lite-voice-whisper is Lite's program (GPL-3.0-only, https://github.com/askscience/lite) with these linked in:"
    for l in "CTranslate2 $CT2_TAG|ctranslate2/LICENSE" "oneDNN $DNNL_TAG|onednn/LICENSE" "oneDNN $DNNL_TAG, third parties|onednn/THIRD-PARTY-PROGRAMS" \
        "spdlog|ctranslate2/third_party/spdlog/LICENSE" "cpu_features|ctranslate2/third_party/cpu_features/LICENSE"; do
        printf '\n==== %s ====\n\n' "${l%%|*}"
        cat "$WORK/${l#*|}"
    done
} > "$OUT/LICENSE-whisper.txt"

name=lite-voice-whisper-$WHISPER_VERSION-$ARCH-musl.zip
rm -f "${OUT:?}/${name:?}"
# The same bytes for the same binary.
touch -d @0 "$WORK/lite-voice-whisper"
(cd "$WORK" && zip -q -X -9 "$OUT/$name" lite-voice-whisper)
(cd "$OUT" && sha256sum "$name" > "$name.sha256")
ls -l "$OUT" "$WORK/lite-voice-whisper"
