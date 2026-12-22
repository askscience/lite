#!/bin/sh
# Builds lite-voice-piper, the helper that runs Piper's voices for lite-voice:
# a static musl binary with ONNX Runtime linked in (CPU only), once, on Alpine.
#
#   piper.sh WORK OUT
#
# WORK holds the downloads and the build tree (about 3 GB); OUT receives
#   lite-voice-piper   the helper, stripped
#   VERSION            the pins below
# and next to OUT the download lite-voice fetches the first time someone
# picks Piper: lite-voice-piper-<PIPER_VERSION>-<arch>-musl.zip with its
# .sha256 (the SHA-256 and size are pinned in voice/src/piper.rs).
#
# Why a helper and not ONNX Runtime inside lite-voice: ONNX Runtime adds
# about 15 MB that most machines never use (the netbook speaks with
# eSpeak NG), and the model and runtime then live in a process that simply
# exits when the voice is idle, which gives all its memory back.
# Phonemes come from the eSpeak NG lite-voice already links, so this binary
# is ONNX Runtime and a page of C (piper/lite-voice-piper.c).
#
# Runs in any Alpine with build-base, cmake, samurai, python3, linux-headers,
# patch, curl, zip: an `alpine` container in CI or an unshared chroot on a
# laptop (voice/README.md). ONNX Runtime fetches its own dependencies, each
# pinned by SHA-1 in its cmake/deps.txt.
#
# The objects target -march=bonnell (the Atom N2600) like every Lite binary;
# ONNX Runtime's MLAS picks SSE4.1, AVX, AVX2 or AVX-512 kernels at run time.

set -eu

PIPER_VERSION=2
WORK=$(mkdir -p "$1" && cd "$1" && pwd)
OUT=$(mkdir -p "$2" && cd "$2" && pwd)
JOBS=${JOBS:-$(nproc)}
ARCH=$(uname -m)
HERE=$(cd "$(dirname "$0")" && pwd)
CFLAGS_BASE="-O2 -march=bonnell -mtune=generic -ffunction-sections -fdata-sections"

ORT_VER=1.24.4
ORT_SHA=0cf4d2ee4392fbb8aedaabc6b2ba11b4a680d1071fa4f75546c2289ca5b404cf

DL=$WORK/dl
SRC=$WORK/onnxruntime-$ORT_VER
BUILD=$WORK/build
mkdir -p "$DL"

f=$DL/onnxruntime-$ORT_VER.tar.gz
if [ ! -f "$f" ] || ! echo "$ORT_SHA  $f" | sha256sum -c - >/dev/null 2>&1; then
    curl -fsSL --retry 3 -o "$f.part" "https://github.com/microsoft/onnxruntime/archive/refs/tags/v$ORT_VER.tar.gz"
    mv "$f.part" "$f"
fi
echo "$ORT_SHA  $f" | sha256sum -c - >/dev/null || { echo "checksum mismatch: onnxruntime" >&2; exit 1; }

if [ ! -f "$WORK/.done-src" ]; then
    rm -rf "$SRC"
    tar xzf "$f" -C "$WORK"
    # musl has no execinfo.h (stack traces).
    sed -i 's/^#if !defined(__ANDROID__) && !defined(__wasm__) && !defined(_OPSCHEMA_LIB_) && !defined(_AIX)$/#if defined(__GLIBC__) \&\& !defined(__ANDROID__) \&\& !defined(__wasm__) \&\& !defined(_OPSCHEMA_LIB_) \&\& !defined(_AIX)/' \
        "$SRC/onnxruntime/core/platform/posix/stacktrace.cc"
    grep -q '^#if defined(__GLIBC__) && !defined(__ANDROID__)' "$SRC/onnxruntime/core/platform/posix/stacktrace.cc"
    # The memory planner parsed a type's text for every pair of buffers it
    # compared: 17 of the 20 s a voice took to load on the netbook.
    (cd "$SRC" && patch -p1 < "$HERE/piper/ort-planner.patch")
    touch "$WORK/.done-src"
fi

# CPU only, standard ONNX operators only (Piper's voices use nothing else):
# no contrib, ML, sparse, float8 or float4 kernels, no tests, no Python.
if [ ! -f "$WORK/.done-ort" ]; then
    CFLAGS="$CFLAGS_BASE" CXXFLAGS="$CFLAGS_BASE -Wno-deprecated-declarations -U_FORTIFY_SOURCE" \
    cmake -S "$SRC/cmake" -B "$BUILD" -G Ninja \
        -DCMAKE_BUILD_TYPE=Release \
        -DCMAKE_POLICY_VERSION_MINIMUM=3.5 \
        -Donnxruntime_BUILD_SHARED_LIB=OFF \
        -Donnxruntime_BUILD_UNIT_TESTS=OFF \
        -Donnxruntime_ENABLE_PYTHON=OFF \
        -Donnxruntime_DISABLE_CONTRIB_OPS=ON \
        -Donnxruntime_DISABLE_ML_OPS=ON \
        -Donnxruntime_DISABLE_SPARSE_TENSORS=ON \
        -Donnxruntime_DISABLE_FLOAT8_TYPES=ON \
        -Donnxruntime_DISABLE_FLOAT4_TYPES=ON \
        -Donnxruntime_ENABLE_CPU_FP16_OPS=OFF \
        -Donnxruntime_USE_TELEMETRY=OFF \
        -DFLATBUFFERS_LOCALE_INDEPENDENT=0 \
        -Donnxruntime_RUN_ONNX_TESTS=OFF >/dev/null
    touch "$WORK/.done-ort"
fi
cmake --build "$BUILD" -j "$JOBS"
# Static libraries link nothing, so re2 (the RegexFullMatch kernel's) is not
# built on the way: build it too (nothing to do when it is there).
cmake --build "$BUILD" -j "$JOBS" --target re2

# Every static library the build made (ONNX Runtime's and its dependencies'),
# in one group: the linker keeps what the C API reaches.
# protobuf-lite only (ONNX_USE_LITE_PROTO): not the full protobuf or protoc.
LIBS=$(find "$BUILD" -name '*.a' ! -name '*gtest*' ! -name '*gmock*' ! -name '*benchmark*' ! -name '*test*' \
    ! -name libprotobuf.a ! -name libprotoc.a | sort)
gcc $CFLAGS_BASE -std=c11 -I"$SRC/include/onnxruntime/core/session" -c -o "$WORK/lite-voice-piper.o" "$HERE/piper/lite-voice-piper.c"
g++ -static -O2 -Wl,--gc-sections -o "$OUT/lite-voice-piper" "$WORK/lite-voice-piper.o" \
    -Wl,--start-group $LIBS -Wl,--end-group -lpthread -lm
# The unstripped one stays in WORK for profiling (perf).
cp "$OUT/lite-voice-piper" "$WORK/lite-voice-piper.debug"
strip "$OUT/lite-voice-piper"
"$OUT/lite-voice-piper" --version

cat > "$OUT/VERSION" <<EOF
lite-voice-piper $PIPER_VERSION ($ARCH, musl, -march=bonnell)
onnxruntime $ORT_VER (CPU, no contrib or ML operators)
EOF

NAME=lite-voice-piper-$PIPER_VERSION-$ARCH-musl.zip
(cd "$OUT" && rm -f "../$NAME" && zip -q -9 -X "../$NAME" lite-voice-piper VERSION)
(cd "$OUT/.." && sha256sum "$NAME" > "$NAME.sha256" && cat "$NAME.sha256" && stat -c '%s bytes' "$NAME")
