#!/bin/sh
# Runs before a package of the Atom repository is installed: its programs use
# SSSE3 and MOVBE (rustc's target-cpu bonnell), which many other processors lack.
flags=$(grep -m1 '^flags' /proc/cpuinfo 2>/dev/null || true)
[ -n "$flags" ] || exit 0
for f in ssse3 movbe; do
    case " $flags " in
    *" $f "*) ;;
    *)
        echo "These Lite packages are built for Intel Atom; this processor has no $f." >&2
        echo "Use the common repository: https://askscience.github.io/lite-packages/apk" >&2
        exit 1 ;;
    esac
done
exit 0
