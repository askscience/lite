#!/bin/sh
# Measures Lite apps on the machine it runs on, inside the running sway session:
# time to the first frame, memory and CPU while idle, for each app's window and
# for its desktop widget process. Prints a Markdown table (docs/performance.md).
#
#   scripts/bench.sh [-i SECONDS] [app ...]      e.g. scripts/bench.sh notes tasks
#
# Each app runs twice with an empty temporary HOME: "cold" (no caches on disk)
# and "warm" (the caches the first run left). Apps get their own runtime folder,
# so an instance the user has open is not disturbed; windows show for a while on
# the screen. Needs the session's WAYLAND_DISPLAY (or the first wayland-* socket
# in /run/user/<uid>). POSIX sh and busybox are enough.
set -u
IDLE=30
while getopts i: opt; do
    case $opt in
        i) IDLE=$OPTARG ;;
        *) sed -n '2,12p' "$0"; exit 2 ;;
    esac
done
shift $((OPTIND - 1))
APPS=${*:-calculator clock notes tasks monitor contacts calendar}

RUN=/run/user/$(id -u)
if [ -z "${WAYLAND_DISPLAY:-}" ]; then
    WAYLAND_DISPLAY=$(ls "$RUN" 2>/dev/null | grep -E '^wayland-[0-9]+$' | head -1)
fi
case "$WAYLAND_DISPLAY" in /*) WL=$WAYLAND_DISPLAY ;; *) WL=$RUN/$WAYLAND_DISPLAY ;; esac
[ -S "$WL" ] || { echo "no Wayland socket ($WL)" >&2; exit 1; }
HZ=$(getconf CLK_TCK 2>/dev/null || echo 100)

# Centiseconds since boot.
now() { awk '{ printf "%d", $1 * 100 }' /proc/uptime; }
# utime + stime of a process, in clock ticks.
ticks() { awk '{ print $14 + $15 }' "/proc/$1/stat" 2>/dev/null || echo 0; }
kb() { awk -v k="$2" '$1 == k":" { print $2 }' "/proc/$1/$3" 2>/dev/null; }

# measure <label> <command...>: one run; prints a table row.
measure() {
    label=$1; shift
    log=$BENCH/log; : > "$log"
    t0=$(now)
    env -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_CACHE_HOME \
        HOME="$BENCH/home" XDG_RUNTIME_DIR="$BENCH/run" WAYLAND_DISPLAY="$WL" \
        LITE_UI_TRACE=1 \
        "$@" 2>"$log" >/dev/null &
    pid=$!
    first=-
    i=0
    while [ $i -lt 1000 ]; do
        if grep -q '^lite-ui:' "$log"; then first=$(( ($(now) - t0) * 10 )); break; fi
        kill -0 $pid 2>/dev/null || break
        sleep 0.01; i=$((i + 1))
    done
    paint=$(grep -m1 '^lite-ui:' "$log" | sed -n 's/.* paint \([0-9.]*\) ms.*/\1/p')
    sleep 3
    if ! kill -0 $pid 2>/dev/null; then
        printf '| %s | exited | | | | |\n' "$label"; return
    fi
    rss=$(kb $pid VmRSS status); pss=$(kb $pid Pss smaps_rollup)
    a=$(ticks $pid); sleep "$IDLE"; b=$(ticks $pid)
    frames=$(grep -c '^lite-ui:' "$log")
    kill $pid 2>/dev/null; wait $pid 2>/dev/null
    cpu=$(awk -v d=$((b - a)) -v s="$IDLE" -v hz="$HZ" 'BEGIN { printf "%.2f", d / hz / s * 100 }')
    printf '| %s | %s | %s | %.1f | %.1f | %s (%s frames) |\n' "$label" "$first" "${paint:--}" \
        "$(awk -v k="${rss:-0}" 'BEGIN { print k / 1024 }')" "$(awk -v k="${pss:-0}" 'BEGIN { print k / 1024 }')" "$cpu" "$frames"
}

BENCH=$(mktemp -d /tmp/lite-bench.XXXXXX)
trap 'rm -rf "$BENCH"' EXIT INT TERM
echo "Machine: $(grep -m1 'model name' /proc/cpuinfo | cut -d: -f2 | sed 's/^ *//'), $(awk '/MemTotal/ { printf "%d MB", $2 / 1024 }' /proc/meminfo); idle window ${IDLE} s"
echo
echo "| Run | First frame (ms) | First paint (ms) | RSS (MB) | PSS (MB) | Idle CPU % |"
echo "|---|---|---|---|---|---|"
for app in $APPS; do
    bin=lite-$app
    command -v "$bin" >/dev/null || { printf '| %s | not installed | | | | |\n' "$bin"; continue; }
    rm -rf "$BENCH/home" "$BENCH/run"; mkdir -p "$BENCH/home" "$BENCH/run"; chmod 700 "$BENCH/run"
    measure "$bin cold" "$bin"
    measure "$bin warm" "$bin"
    # The widget process, with the app's first widget at its default size.
    manifest=
    for d in /usr/local/share /usr/share; do
        [ -f "$d/lite/widgets/$bin.json" ] && { manifest=$d/lite/widgets/$bin.json; break; }
    done
    if [ -n "$manifest" ]; then
        w=$(grep -o '"id" *: *"[^"]*"' "$manifest" | head -1 | sed 's/.*"\([^"]*\)"$/\1/')
        size=$(grep -o '"default" *: *"[0-9]*x[0-9]*"' "$manifest" | head -1 | sed 's/.*"\([^"]*\)"$/\1/')
        ww=${size%x*}; wh=${size#*x}
        mkdir -p "$BENCH/home/.config/lite"
        printf '{"items":[{"id":"b1","app":"%s","widget":"%s","x":0,"y":0,"w":%s,"h":%s,"config":{}}]}\n' \
            "$bin" "$w" "${ww:-2}" "${wh:-2}" > "$BENCH/home/.config/lite/widgets.json"
        measure "$bin --widgets ($w ${ww:-2}x${wh:-2})" "$bin" --widgets
    fi
done
