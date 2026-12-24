#!/bin/sh
# Removed, not updated: Debian says "upgrade", Fedora how many stay; Alpine does not
# run this for an update.
case "${1:-remove}" in upgrade | failed-upgrade | 1) exit 0 ;; esac
if [ -d /run/systemd/system ]; then
    systemctl disable --now @SERVICE@.service || true
elif command -v rc-service >/dev/null 2>&1; then
    rc-service --ifstarted @SERVICE@ stop || true
    rc-update -q del @SERVICE@ 2>/dev/null || true
fi
exit 0
