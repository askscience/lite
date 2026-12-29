#!/bin/sh
# In the container: the server and its engines, each a file of its own so that every processor
# gets the code it knows. Written to /out/<libc>.
set -eu
libc=$1
# The compiler's own libraries go inside: only the C library and Vulkan's loader are the system's.
S="-static-libgcc -static-libstdc++"
cmake -S /src -B /tmp/b -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DGGML_VULKAN=ON -DGGML_BACKEND_DL=ON -DGGML_CPU_ALL_VARIANTS=ON -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF \
    -DLLAMA_BUILD_TESTS=OFF -DLLAMA_BUILD_EXAMPLES=OFF -DLLAMA_BUILD_APP=OFF -DLLAMA_BUILD_UI=OFF -DLLAMA_USE_PREBUILT_UI=OFF -DLLAMA_OPENSSL=OFF \
    -DCMAKE_BUILD_RPATH_USE_ORIGIN=ON -DCMAKE_BUILD_RPATH='$ORIGIN' \
    -DCMAKE_EXE_LINKER_FLAGS="$S" -DCMAKE_SHARED_LINKER_FLAGS="$S" -DCMAKE_MODULE_LINKER_FLAGS="$S" >/tmp/cmake.log || { tail -40 /tmp/cmake.log; exit 1; }
nice cmake --build /tmp/b --target llama-server ggml-vulkan $(sed -n 's/^ *ggml_add_cpu_backend_variant(\([a-z0-9_]*\).*/ggml-cpu-\1/p' /src/ggml/src/CMakeLists.txt | sort -u | while read -r t; do ninja -C /tmp/b -t query "$t" >/dev/null 2>&1 && echo "$t"; done) \
    -j "${JOBS:-4}" >/tmp/build.log 2>&1 || { tail -40 /tmp/build.log; exit 1; }
rm -rf "/out/$libc"; mkdir -p "/out/$libc"
cp -a /tmp/b/bin/llama-server /tmp/b/bin/*.so* "/out/$libc/"
strip --strip-unneeded "/out/$libc"/*
for f in "/out/$libc"/*; do [ -L "$f" ] || patchelf --set-rpath '$ORIGIN' "$f"; done
[ -e "/out/$libc/libggml-vulkan.so" ] && ls "/out/$libc"/libggml-cpu-*.so >/dev/null
for f in "/out/$libc"/*; do [ -L "$f" ] || echo "$(basename "$f") $(stat -c %s "$f"): $(patchelf --print-needed "$f" | tr '\n' ' ')"; done
