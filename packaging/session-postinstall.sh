#!/bin/sh
# The device rules moved from /etc to /usr/lib: the copy an older package left in /etc
# would win over the new one. It goes only when its rules are the packaged ones.
for rule in 90-lite-backlight.rules 90-lite-gpu-clock.rules; do
    old=/etc/udev/rules.d/$rule
    new=/usr/lib/udev/rules.d/$rule
    if [ -f "$old" ] && [ -f "$new" ] && [ "$(grep -v '^#' "$old")" = "$(grep -v '^#' "$new")" ]; then
        rm -f "$old"
    fi
done
exit 0
