#!/bin/sh
# Tries an archive of qwen-tts.sh on a distribution, in a container, without a
# model: what it asks of the system, that it starts, that it says what is
# wrong, that it finds the processor, and Mesa's Vulkan when that is installed.
#
#   check.sh ARCHIVE

set -eu

. /etc/os-release
echo "== $PRETTY_NAME"
D=$(mktemp -d)
tar -xzf "$1" -C "$D"
cd "$D/engine"

if command -v apk >/dev/null; then apk add -q binutils
elif command -v apt-get >/dev/null; then apt-get update -qq >/dev/null && apt-get install -y -qq --no-install-recommends binutils >/dev/null 2>&1
else dnf install -y -q binutils >/dev/null; fi

echo "-- libraries asked of the system"
for f in tts-server *.so *.so.*; do
    readelf -d "$f" | sed -n 's/.*(NEEDED).*\[\(.*\)\]/\1/p' | while read -r l; do [ -e "$l" ] || echo "$l  ($f)"; done
done | sort | awk '{ n[$1]++; f[$1] = $2 } END { for (l in n) print "   " l, n[l] == 1 ? f[l] : "(" n[l] " files)" }' | sort
echo "-- newest symbol versions"
for v in GLIBC GLIBCXX CXXABI GOMP; do
    readelf -V tts-server *.so *.so.* | grep -o "Name: ${v}_[0-9.]*" | sed 's/Name: //' | sort -uV | tail -1
done | sed 's/^/   /'
echo "-- not found here"
for f in tts-server *.so *.so.*; do ldd "$f" 2>&1 | sed -n "s/.*Error loading shared library \([^:]*\):.*/   \1/p; s/^[[:space:]]*\(.*\) => not found/   \1/p"; done | sort | uniq -c

fail() { echo "FAILED: $1"; exit 1; }
# run WANTED ARGUMENTS: ends with 1 and says WANTED.
run() {
    want=$1
    shift
    code=0
    timeout 60 "$@" > "$D/log" 2>&1 || code=$?
    sed 's/^/   /' "$D/log" | tail -n 25
    [ $code = 1 ] || fail "ended with $code"
    grep -q "$want" "$D/log" || fail "did not say: $want"
}
S=$D/engine/tts-server
cd /
echo "-- without arguments"
run "Usage:" "$S"
echo "-- without a model"
run "FATAL" "$S" --model /nowhere/a.gguf --codec /nowhere/b.gguf --port 18080
echo "-- with a file that is no model"
echo nonsense > "$D/bad.gguf"
run "FATAL" "$S" --model "$D/bad.gguf" --codec "$D/bad.gguf" --port 18080
echo "-- devices, without Vulkan"
run "Available:.* CPU" env GGML_BACKEND=none "$S" --model "$D/bad.gguf" --codec "$D/bad.gguf" --port 18080

if command -v apk >/dev/null; then apk add -q vulkan-loader mesa-vulkan-swrast || apk add -q vulkan-loader mesa-vulkan-lavapipe
elif command -v apt-get >/dev/null; then apt-get install -y -qq --no-install-recommends libvulkan1 mesa-vulkan-drivers >/dev/null 2>&1
else dnf install -y -q vulkan-loader mesa-vulkan-drivers >/dev/null; fi
echo "-- devices, with Mesa's Vulkan"
# A software driver counts only when it is named: alone it is no card.
run "Available:.* Vulkan0.* CPU" env GGML_BACKEND=none GGML_VK_VISIBLE_DEVICES=0 "$S" --model "$D/bad.gguf" --codec "$D/bad.gguf" --port 18080
echo "-- passed"
