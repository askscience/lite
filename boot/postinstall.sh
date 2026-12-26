#!/bin/sh
set -e
[ "$1" = configure ] || exit 0
exec /usr/sbin/lite-boot-setup
