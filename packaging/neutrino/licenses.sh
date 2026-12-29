#!/bin/sh
# The notices of what is built into the engine besides llama.cpp's own: licenses.sh SOURCE PATCHES
set -eu
S=$1
part() { printf '\n\n======== %s\n\n' "$1"; }
echo "The engine is llama.cpp with ggml (LICENSE), changed by the patches below.
These are in it too. The GCC runtime libraries inside are under the GPL 3 with the
GCC Runtime Library Exception. The model is not here: it has a licence of its own."
part "The patches for Neutrino-2 (https://github.com/danslo/neutrino2-vulkan)"; cat "$2/LICENSE"
part "JSON for Modern C++"; cat "$S/licenses/LICENSE-jsonhpp"
for f in $(find "$S/vendor" "$S/licenses" -type f -iname 'LICENSE*' ! -name 'LICENSE-jsonhpp' | sort); do part "${f#"$S"/}"; cat "$f"; done
part "llamafile's matrix code, in ggml"; sed -n '1,/^$/p' "$S/ggml/src/ggml-cpu/llamafile/sgemm.cpp" | sed 's|^// \{0,1\}||'
part "subprocess.h, stb_image, miniaudio"; echo "Released into the public domain by their authors."
