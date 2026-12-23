#!/bin/sh
# Builds tts-server of qwentts.cpp, the engine Qwen3-TTS speaks with, for the
# computers where neither LiteAura nor the user built it.
#
#   qwen-tts.sh WORK OUT
#
# WORK holds the sources and the build; OUT receives
#   lite-qwen-tts-<QWEN_TTS_VERSION>-<arch>-<gnu|musl>.tar.gz, its .sha256 and
#   LICENSE-qwen-tts.txt
# (their sizes and SHA-256 are pinned in ai/src/qwen_tts.rs). In the archive,
# under engine/: tts-server, GGML's libraries, one processor library for each
# generation of x86 (the best one is loaded at run time), the Vulkan one, the
# OpenMP runtime, licenses and VERSION.
#
# Two builds, chosen by the C library the script runs on:
#   gnu    in quay.io/pypa/manylinux_2_28_x86_64: glibc 2.28 (Debian 10,
#          Fedora 29) or later, with the system's libstdc++
#   musl   in alpine: any musl system, the C++ runtime linked in. Not a static
#          program: that could open neither the processor's library nor the
#          graphics driver.
# Vulkan is one library, opened only where libvulkan.so.1 is; without it, or
# without a card, the processor does the work.
#
# Every source is a git commit, which is its own checksum.

set -eu

QWEN_TTS_VERSION=1
QWENTTS=22abf0be819831cc1c3e498f6e493ec8e626de47
GGML=765bc96f9bb8d4c397c91c23b4e5c52a93fcf9b0
VULKAN_HEADERS=6802bb4733b63ed5efd3adb308a6c885ef180ea1 # vulkan-sdk-1.4.363.0
SPIRV_HEADERS=496543121ce6419f23d6fa5d7194ba66c36212d2  # vulkan-sdk-1.4.363.0
SHADERC=b64fd42c4a2a9d501c47aca5d3571f7673a5e9cc        # v2026.4, only to build

WORK=$(mkdir -p "$1" && cd "$1" && pwd)
OUT=$(mkdir -p "$2" && cd "$2" && pwd)
HERE=$(cd "$(dirname "$0")" && pwd)
JOBS=${JOBS:-$(nproc)}
ARCH=$(uname -m)
export CMAKE_POLICY_VERSION_MINIMUM=3.5

if [ -f /etc/alpine-release ]; then
    LIBC=musl
    apk add -q build-base cmake git linux-headers patch python3 tar vulkan-loader-dev
    # Hidden, so that a graphics driver does not take these for its own.
    LINK='-static-libstdc++ -static-libgcc -Wl,--exclude-libs,ALL'
else
    LIBC=gnu
    dnf install -y -q patch vulkan-loader-devel >/dev/null
    LINK=
fi

# get DIR REPOSITORY COMMIT
get() {
    [ "$(git -C "$WORK/$1" rev-parse HEAD 2>/dev/null)" != "$3" ] || return 0
    rm -rf "${WORK:?}/$1"
    git init -q "$WORK/$1"
    git -C "$WORK/$1" fetch -q --depth 1 "https://github.com/$2.git" "$3"
    git -C "$WORK/$1" -c advice.detachedHead=false checkout -q "$3"
    [ "$(git -C "$WORK/$1" rev-parse HEAD)" = "$3" ]
}

get qwentts.cpp ServeurpersoCom/qwentts.cpp $QWENTTS
# The commit's own submodule, not another one.
[ "$(git -C "$WORK/qwentts.cpp" rev-parse HEAD:ggml)" = $GGML ]
get ggml ServeurpersoCom/ggml $GGML
get vulkan-headers KhronosGroup/Vulkan-Headers $VULKAN_HEADERS
get spirv-headers KhronosGroup/SPIRV-Headers $SPIRV_HEADERS
get shaderc google/shaderc $SHADERC
git -C "$WORK/ggml" checkout -q -- .
patch -s -d "$WORK/ggml" -p1 < "$HERE/qwen-tts/col2im-output.patch"

# The shader compiler: the distributions' are too old for some of the shaders.
GLSLC=$WORK/shaderc-build/glslc/glslc
if [ ! -x "$GLSLC" ]; then
    # Its dependencies, at the commits its DEPS file names.
    (cd "$WORK/shaderc" && python3 utils/git-sync-deps >/dev/null 2>&1)
    cmake -S "$WORK/shaderc" -B "$WORK/shaderc-build" -DCMAKE_BUILD_TYPE=Release \
        -DSHADERC_SKIP_TESTS=ON -DSHADERC_SKIP_EXAMPLES=ON -DSHADERC_SKIP_COPYRIGHT_CHECK=ON >/dev/null
    cmake --build "$WORK/shaderc-build" -j "$JOBS" --target glslc_exe >/dev/null
fi
cmake -S "$WORK/spirv-headers" -B "$WORK/spirv-build" -DCMAKE_INSTALL_PREFIX="$WORK/spirv" >/dev/null
cmake --install "$WORK/spirv-build" >/dev/null

B=$WORK/build
cmake -S "$WORK/qwentts.cpp" -B "$B" -DCMAKE_BUILD_TYPE=Release \
    -DGGML_SOURCE_DIR="$WORK/ggml" \
    -DGGML_NATIVE=OFF -DGGML_BACKEND_DL=ON -DGGML_CPU_ALL_VARIANTS=ON -DGGML_VULKAN=ON -DGGML_OPENMP=ON \
    -DVulkan_INCLUDE_DIR="$WORK/vulkan-headers/include" -DVulkan_GLSLC_EXECUTABLE="$GLSLC" \
    -DSPIRV-Headers_DIR="$WORK/spirv/share/cmake/SPIRV-Headers" \
    -DCMAKE_CXX_FLAGS="-isystem $WORK/spirv/include" \
    -DCMAKE_BUILD_WITH_INSTALL_RPATH=ON -DCMAKE_INSTALL_RPATH='$ORIGIN' \
    -DCMAKE_EXE_LINKER_FLAGS="$LINK" -DCMAKE_SHARED_LINKER_FLAGS="$LINK" -DCMAKE_MODULE_LINKER_FLAGS="$LINK" |
    grep -i "vulkan\|glslc\|openmp\|variant\|warning" || true
cmake --build "$B" -j "$JOBS" --target tts-server | grep -v "Generate vulkan shaders\|Building\|Built" || true
[ -x "$B/tts-server" ]

E=$OUT/engine
rm -rf "$E"
mkdir -p "$E/licenses"
cp "$B/tts-server" "$B"/libggml-cpu-*.so "$B/libggml-vulkan.so" "$E/"
# By the names they are asked for: no links in the archive.
for l in libggml.so.0 libggml-base.so.0; do cp -L "$B/$l" "$E/$l"; done
gomp=$(ldd "$E/libggml-cpu-x64.so" | sed -n 's/.*libgomp\.so\.1 => \([^ ]*\).*/\1/p')
cp -L "$gomp" "$E/libgomp.so.1"
strip --strip-unneeded "$E/tts-server" "$E"/*.so "$E"/*.so.*
chmod 0755 "$E/tts-server" "$E"/*.so "$E"/*.so.*

L=$E/licenses
cp "$WORK/qwentts.cpp/LICENSE" "$L/qwentts.cpp.txt"
cp "$WORK/ggml/LICENSE" "$L/ggml.txt"
cp "$WORK/qwentts.cpp/vendor/cpp-httplib/LICENSE" "$L/cpp-httplib.txt"
# These two have theirs at the top of the source.
sed '/\*\//q' "$WORK/qwentts.cpp/vendor/yyjson/yyjson.h" > "$L/yyjson.txt"
sed -n '/^\/\//!q;p' "$WORK/ggml/src/ggml-cpu/llamafile/sgemm.cpp" | sed 's/^\/\/ \{0,1\}//' > "$L/llamafile-sgemm.txt"
cat "$WORK/vulkan-headers/LICENSE.md" "$WORK/vulkan-headers/LICENSES/MIT.txt" > "$L/vulkan-headers.txt"
cat "$HERE/../../LICENSE" "$HERE/qwen-tts/COPYING.RUNTIME" > "$L/gcc-runtime.txt"
cp "$WORK/spirv-headers/LICENSE" "$L/spirv-headers.txt"
for f in "$L"/*; do [ "$(wc -l < "$f")" -ge 15 ] || { echo "no licence in $f" >&2; exit 1; }; done
for f in "$L"/*; do printf '==== %s ====\n\n' "$(basename "$f" .txt)"; cat "$f"; echo; done > "$OUT/LICENSE-qwen-tts.txt"

GCC=$(gcc -dumpfullversion)
if [ $LIBC = gnu ]; then
    RUNTIME="libgomp.so.1: $(rpm -q libgomp), source at https://vault.almalinux.org"
else
    RUNTIME="libgomp.so.1, libstdc++ and libgcc (linked in): GCC $GCC of Alpine $(cat /etc/alpine-release), source at https://gcc.gnu.org"
fi
cat > "$E/VERSION" <<V
lite-qwen-tts $QWEN_TTS_VERSION ($ARCH, $LIBC)
qwentts.cpp $QWENTTS (MIT)
ggml $GGML (MIT), with voice/native/qwen-tts/col2im-output.patch
built with GCC $GCC and shaderc $SHADERC
$RUNTIME (GPL 3 with the GCC runtime library exception)
V

NAME=lite-qwen-tts-$QWEN_TTS_VERSION-$ARCH-$LIBC.tar.gz
# The same files give the same archive.
tar -C "$OUT" --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -cf - engine | gzip -9n > "$OUT/$NAME"
(cd "$OUT" && sha256sum "$NAME" > "$NAME.sha256")
cat "$OUT/$NAME.sha256" "$E/VERSION"
stat -c '%s bytes' "$OUT/$NAME"
ls -l "$E"
du -sb "$E"
