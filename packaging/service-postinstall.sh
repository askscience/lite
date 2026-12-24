#!/bin/sh
# After an update the service runs the new program. A new one is not started: whoever
# installs it does (docs/sync-server.md).
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
    systemctl try-restart @SERVICE@.service || true
elif command -v rc-service >/dev/null 2>&1; then
    rc-service --ifstarted @SERVICE@ restart || true
fi
exit 0
