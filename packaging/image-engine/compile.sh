#!/bin/sh
# In the container: the program and its engines, each a file of its own so that a computer
# without Vulkan still draws with its processor. Written to /out/<libc>.
set -eu
libc=$1
# The compiler's own libraries go inside: only the C library and Vulkan's loader are the system's.
cmake -S /src -B /tmp/b -G Ninja -DCMAKE_BUILD_TYPE=Release \
    -DSD_VULKAN=ON -DGGML_BACKEND_DL=ON -DGGML_CPU_ALL_VARIANTS=ON -DGGML_NATIVE=OFF -DGGML_OPENMP=OFF \
    -DSD_BUILD_SHARED_LIBS=OFF -DSD_BUILD_SHARED_GGML_LIB=ON -DSD_WEBP=OFF -DSD_WEBM=OFF -DSD_SERVER_BUILD_FRONTEND=OFF \
    -DCMAKE_BUILD_RPATH_USE_ORIGIN=ON -DCMAKE_BUILD_RPATH='$ORIGIN' \
    -DCMAKE_EXE_LINKER_FLAGS="-static-libgcc -static-libstdc++" -DCMAKE_SHARED_LINKER_FLAGS="-static-libgcc -static-libstdc++" -DCMAKE_MODULE_LINKER_FLAGS="-static-libgcc -static-libstdc++" >/tmp/cmake.log || { tail -40 /tmp/cmake.log; exit 1; }
nice cmake --build /tmp/b --target sd-cli $(cd /src && sed -n 's/^ *add_library(ggml-\(vulkan\).*/ggml-\1/p' ggml/src/ggml-vulkan/CMakeLists.txt) -j "${JOBS:-6}" >/tmp/build.log 2>&1 || { tail -40 /tmp/build.log; exit 1; }
nice cmake --build /tmp/b -j "${JOBS:-6}" >>/tmp/build.log 2>&1 || true
rm -rf "/out/$libc"; mkdir -p "/out/$libc"
cp -a /tmp/b/bin/sd-cli /tmp/b/bin/*.so* "/out/$libc/"
strip --strip-unneeded "/out/$libc"/*
for f in "/out/$libc"/*; do patchelf --set-rpath '$ORIGIN' "$f"; done
for f in "/out/$libc"/*; do echo "$(basename "$f") $(stat -c %s "$f"): $(patchelf --print-needed "$f" | tr '\n' ' ')"; done
