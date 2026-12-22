#!/bin/sh
# Packs Oorbit's data (apps/oorbit/game) with the Godot editor.
#
#   packaging/games/pack-oorbit.sh OUT.pck     # also OUT.pck.licenses, the engine's licences
#
# The editor is fetched and checked (fetch-godot.py) unless GODOT names one of
# the same version. It runs without a display and leaves nothing in the tree or
# in the home: it works on a copy with folders of its own.
set -eu
OUT=${1:?usage: pack-oorbit.sh OUT.pck}
case $OUT in /*) ;; *) OUT="$PWD/$OUT" ;; esac
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
if [ -z "${GODOT:-}" ]; then
    GODOT="$W/godot"
    python3 "$HERE/fetch-godot.py" editor "$GODOT"
fi
export XDG_DATA_HOME="$W/data" XDG_CONFIG_HOME="$W/config" XDG_CACHE_HOME="$W/cache"
mkdir -p "$W/game"
cp -r "$ROOT/apps/oorbit/game/." "$W/game/"
rm -rf "$W/game/.godot"
"$GODOT" --headless --path "$W/game" --import >/dev/null 2>&1 || true
# A script with an error still packs, and shows a grey window: refused here.
"$GODOT" --headless --path "$W/game" --quit-after 10 >"$W/log" 2>&1 || true
if grep -E "SCRIPT ERROR|Parse Error|Failed to load script" -A4 "$W/log"; then
    echo "error: script errors, not packing" >&2
    exit 1
fi
"$GODOT" --headless --path "$W/game" --export-pack Linux "$OUT" >"$W/log" 2>&1 || true
[ -s "$OUT" ] || { cat "$W/log" >&2; exit 1; }
"$GODOT" --headless --path "$W/game" -s "$HERE/godot-licenses.gd" -- "$OUT.licenses" >/dev/null
[ -s "$OUT.licenses" ] || { echo "error: no licences" >&2; exit 1; }
ls -la "$OUT" "$OUT.licenses"
