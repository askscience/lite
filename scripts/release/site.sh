#!/bin/sh
# Completes the package site around the repositories build-repo.sh wrote.
#
#   scripts/release/site.sh SITE VERSION
#
# SITE already holds apt/, rpm/, apk/ and atom/apk/. Adds the index page with the install
# instructions, the public keys, lite.repo for dnf, SHA256SUMS of every package
# and .nojekyll (GitHub Pages serves the files as they are).
set -eu
umask 022
# The sums alone: what an experimental package needs (publish-one.yml).
sums() {
    (cd "$1" && find apt/pool rpm/packages apk atom/apk -type f \( -name '*.deb' -o -name '*.rpm' -o -name '*.apk' \) |
        sort | xargs sha256sum | sed 's#  .*/#  #') > "$1/SHA256SUMS"
}
if [ "${1:-}" = --sums ]; then sums "${2:?SITE}"; exit 0; fi
SITE=${1:?usage: site.sh SITE VERSION}
VERSION=${2:?VERSION}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
P="$ROOT/packaging"

for d in apt rpm apk atom/apk; do [ -d "$SITE/$d" ] || { echo "error: $SITE/$d missing" >&2; exit 1; }; done
fpr=$(gpg --batch --show-keys --with-colons "$P/lite-archive.gpg" | awk -F: '/^fpr:/ {print $10; exit}')
[ -n "$fpr" ] || { echo "error: no fingerprint in $P/lite-archive.gpg" >&2; exit 1; }
sed -e "s/@VERSION@/$VERSION/g" -e "s/@FINGERPRINT@/$fpr/g" "$P/site/index.html" > "$SITE/index.html"
install -m 0644 "$P/site/lite.repo" "$P/lite-archive.gpg" "$P/lite-archive.asc" "$P/lite-packages.rsa.pub" "$SITE/"
: > "$SITE/.nojekyll"
# Lite's AppStream catalogue and screenshots, read by lite-store (docs/store.md).
python3 "$ROOT/scripts/release/appstream.py" catalog "$SITE/appstream"
sums "$SITE"
echo "site: $SITE ($(wc -l < "$SITE/SHA256SUMS") packages, $(du -sh "$SITE" | cut -f1))"
