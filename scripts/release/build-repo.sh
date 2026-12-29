#!/bin/sh
# Builds the packages of one format with nfpm and the signed repository for them.
#
#   scripts/release/build-repo.sh deb|rpm|apk
#
# Runs inside the distribution's own container (debian:13, fedora, alpine:3.25),
# whose tools write the repository metadata; it installs them when missing and
# it runs as root. Inputs, all from the environment:
#
#   LITE_NFPM          the nfpm binary (pinned and checked by the workflow)
#   LITE_NFPM_DIR      configs from scripts/release/nfpm-configs.py
#   LITE_SITE          the site folder: writes LITE_SITE/apt, /rpm or /apk
#   LITE_GPG_KEY_FILE  armored private OpenPGP key (apt and rpm)
#   LITE_APK_KEY_FILE  PEM private RSA key (apk)
#   LITE_GPG_PUBLIC    public key the private one must match
#                      (default packaging/lite-archive.gpg)
#   LITE_APK_PUBLIC    likewise for apk (default packaging/lite-packages.rsa.pub)
#   LITE_GPG_PASSPHRASE  passphrase of the OpenPGP key, if it has one
#   HOST_UID           when set, the output is given to this user at the end
#   LITE_BASE          a published site: its repository is kept and only the
#                      packages in LITE_NFPM_DIR replace theirs (publish-one.yml)
#   LITE_KEEP          a published site: a package it already has in the same
#                      version and release goes out as that very file, so systems
#                      do not fetch again what did not change
#
# Nothing here knows the real keys: the workflow passes them from the
# repository secrets, local tests pass throwaway keys and their public halves.
set -eu
umask 022

FMT=${1:?usage: build-repo.sh deb|rpm|apk}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
NFPM=${LITE_NFPM:?LITE_NFPM: the nfpm binary}
CFG=${LITE_NFPM_DIR:?LITE_NFPM_DIR: the nfpm configs}
SITE=${LITE_SITE:?LITE_SITE: the site folder}
GPG_PUBLIC=${LITE_GPG_PUBLIC:-$ROOT/packaging/lite-archive.gpg}
APK_PUBLIC=${LITE_APK_PUBLIC:-$ROOT/packaging/lite-packages.rsa.pub}
SUITE=lite
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

die() { echo "error: $*" >&2; exit 1; }
[ -f "$CFG/packages.tsv" ] || die "no $CFG/packages.tsv"

# The tools of this format, from the distribution itself.
case $FMT in
    deb)
        command -v apt-ftparchive >/dev/null && command -v gpg >/dev/null && command -v dpkg-scanpackages >/dev/null ||
            { apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
                gnupg dpkg-dev apt-utils xz-utils >/dev/null; } ;;
    rpm)
        command -v createrepo_c >/dev/null && command -v gpg >/dev/null ||
            dnf install -y -q createrepo_c gnupg2 >/dev/null ;;
    apk)
        command -v abuild-sign >/dev/null && command -v openssl >/dev/null ||
            apk add -q abuild openssl ;;
    *) die "unknown format: $FMT" ;;
esac

# The OpenPGP key: imported into a throwaway GNUPGHOME and checked against
# the public key the repository publishes, so a wrong secret fails here and
# not on every installed system.
gpg_key() {
    [ -n "${LITE_GPG_KEY_FILE:-}" ] && [ -f "$LITE_GPG_KEY_FILE" ] || die "LITE_GPG_KEY_FILE missing"
    export GNUPGHOME="$WORK/gnupg"
    mkdir -m 700 "$GNUPGHOME"
    gpg --batch --quiet --import "$LITE_GPG_KEY_FILE" 2>/dev/null
    KEY=$(gpg --batch --list-secret-keys --with-colons | awk -F: '/^fpr:/ {print $10; exit}')
    want=$(gpg --batch --show-keys --with-colons "$GPG_PUBLIC" | awk -F: '/^fpr:/ {print $10; exit}')
    [ -n "$KEY" ] && [ "$KEY" = "$want" ] || die "the signing key ($KEY) does not match $GPG_PUBLIC ($want)"
    echo "OpenPGP key $KEY"
}

gpg_sign() { # gpg_sign <gpg options...>
    if [ -n "${LITE_GPG_PASSPHRASE:-}" ]; then
        printf '%s' "$LITE_GPG_PASSPHRASE" | gpg --batch --yes --pinentry-mode loopback --passphrase-fd 0 \
            --local-user "$KEY" --digest-algo SHA256 "$@"
    else
        gpg --batch --yes --local-user "$KEY" --digest-algo SHA256 "$@"
    fi
}

apk_key() {
    [ -n "${LITE_APK_KEY_FILE:-}" ] && [ -f "$LITE_APK_KEY_FILE" ] || die "LITE_APK_KEY_FILE missing"
    have=$(openssl rsa -in "$LITE_APK_KEY_FILE" -pubout 2>/dev/null | openssl pkey -pubin -outform DER | sha256sum | cut -d' ' -f1)
    want=$(openssl pkey -pubin -in "$APK_PUBLIC" -outform DER | sha256sum | cut -d' ' -f1)
    [ "$have" = "$want" ] || die "the apk signing key does not match $APK_PUBLIC"
    echo "apk key ${have%"${have#????????????????}"}"
}

# nfpm for every package; the file names are the ones each package manager expects.
build() { # build <out dir>
    mkdir -p "$1"
    kept=0
    while IFS="$(printf '\t')" read -r name version release arch; do
        case $FMT in
            deb) f="${name}_${version}-${release}_$( [ "$arch" = all ] && echo all || echo amd64).deb" ;;
            rpm) f="$name-$version-$release.$( [ "$arch" = all ] && echo noarch || echo x86_64).rpm" ;;
            apk) f="$name-$version-r$release.apk" ;;
        esac
        case $FMT in
            deb) there="apt/pool/main/l/$name/$f" ;;
            rpm) there="rpm/packages/$f" ;;
            apk) there="apk/x86_64/$f" ;;
        esac
        if [ -n "${LITE_KEEP:-}" ] && [ -f "$LITE_KEEP/$there" ]; then
            cp "$LITE_KEEP/$there" "$1/$f"
            kept=$((kept + 1))
            continue
        fi
        "$NFPM" package -f "$CFG/$name.yaml" -p "$FMT" -t "$1/$f" > "$WORK/nfpm.log" 2>&1 ||
            { cat "$WORK/nfpm.log" >&2; die "nfpm failed for $name"; }
    done < "$CFG/packages.tsv"
    echo "$(ls "$1" | wc -l) packages, $kept of them as published"
}

# The repository to start from: empty, or the published one.
start_from() { # start_from <apt|rpm|apk> <dir>
    rm -rf "$2"
    [ -z "${LITE_BASE:-}" ] || { [ -d "$LITE_BASE/$1" ] || die "no $LITE_BASE/$1"; cp -a "$LITE_BASE/$1" "$2"; }
}

# The published files of the packages about to be built.
drop_old() { # drop_old <dir> <what follows the name in a file name>
    while IFS="$(printf '\t')" read -r name _; do
        find "$1" -type f -name "$name$2" -delete 2>/dev/null || true
    done < "$CFG/packages.tsv"
}

# What software centres read. An experimental package leaves the published one as it is.
CATALOGUE="$CFG/appstream"
if [ -n "${LITE_EXPERIMENTAL:-}" ]; then
    CATALOGUE="$WORK/catalogue"
    mkdir -p "$CATALOGUE"
    case $FMT in
        deb) cp "$LITE_BASE/apt/dists/$SUITE/main/dep11/Components-amd64.yml" "$CATALOGUE/" ;;
        rpm) for f in "$LITE_BASE"/rpm/repodata/*appstream.xml.*; do cp "$f" "$CATALOGUE/appstream.xml.${f##*.}"; done ;;
    esac
fi

case $FMT in
deb)
    gpg_key
    R="$SITE/apt"
    start_from apt "$R"
    drop_old "$R/pool" '_*.deb'
    rm -rf "$R/dists"
    build "$WORK/debs"
    for f in "$WORK"/debs/*.deb; do
        [ -e "$f" ] || continue  # nothing new in this format
        n=${f##*/}; n=${n%%_*}
        mkdir -p "$R/pool/main/l/$n"
        mv "$f" "$R/pool/main/l/$n/"
    done
    cd "$R"
    B="dists/$SUITE/main/binary-amd64"
    mkdir -p "$B"
    dpkg-scanpackages --multiversion pool /dev/null > "$B/Packages" 2>/dev/null
    # What software centres show before an app is installed (DEP-11).
    D="dists/$SUITE/main/dep11"
    mkdir -p "$D"
    cp "$CATALOGUE/Components-amd64.yml" "$D/"
    gzip -9cn "$D/Components-amd64.yml" > "$D/Components-amd64.yml.gz"
    gzip -9cn "$B/Packages" > "$B/Packages.gz"
    xz -9c "$B/Packages" > "$B/Packages.xz"
    # Immutable by-hash copies, so a client never mixes an old index with a new Release.
    mkdir -p "$B/by-hash/SHA256"
    for f in Packages Packages.gz Packages.xz; do
        cp "$B/$f" "$B/by-hash/SHA256/$(sha256sum "$B/$f" | cut -d' ' -f1)"
    done
    cat > "$WORK/release.conf" <<EOF
APT::FTPArchive::Release {
  Origin "Lite";
  Label "Lite";
  Suite "$SUITE";
  Codename "$SUITE";
  Architectures "amd64";
  Components "main";
  Description "Lite desktop packages";
};
EOF
    apt-ftparchive -c "$WORK/release.conf" release "dists/$SUITE" > "$WORK/Release"
    printf 'Acquire-By-Hash: yes\n' >> "$WORK/Release"
    mv "$WORK/Release" "dists/$SUITE/Release"
    gpg_sign --clearsign -o "dists/$SUITE/InRelease" "dists/$SUITE/Release"
    gpg_sign --armor --detach-sign -o "dists/$SUITE/Release.gpg" "dists/$SUITE/Release"
    gpg --batch --no-default-keyring --keyring "$GPG_PUBLIC" --verify "dists/$SUITE/InRelease" 2>/dev/null ||
        die "InRelease does not verify with $GPG_PUBLIC"
    ;;
rpm)
    gpg_key
    R="$SITE/rpm"
    start_from rpm "$R"
    drop_old "$R/packages" '-[0-9]*.rpm'
    rm -rf "$R/repodata"
    # nfpm signs every package with the key in LITE_RPM_KEY_FILE.
    export LITE_RPM_KEY_FILE="$LITE_GPG_KEY_FILE"
    [ -z "${LITE_GPG_PASSPHRASE:-}" ] || export NFPM_RPM_PASSPHRASE="$LITE_GPG_PASSPHRASE"
    build "$WORK/rpms"
    mkdir -p "$R/packages"
    for f in "$WORK"/rpms/*.rpm; do
        [ ! -e "$f" ] || mv "$f" "$R/packages/"
    done
    # Every package must carry a signature rpm accepts with the published key
    # (imported into this throwaway container's rpm database).
    gpg --batch --armor --export "$KEY" > "$WORK/key.asc"
    rpmkeys --import "$WORK/key.asc"
    for f in "$R"/packages/*.rpm; do
        out=$(rpmkeys -K "$f")
        case $out in *"signatures OK"*) ;; *) die "bad signature: $out" ;; esac
    done
    createrepo_c -q --unique-md-filenames "$R"
    modifyrepo_c --unique-md-filenames "$CATALOGUE"/appstream.xml.* "$R/repodata" > /dev/null
    gpg_sign --armor --detach-sign -o "$R/repodata/repomd.xml.asc" "$R/repodata/repomd.xml"
    ;;
apk)
    apk_key
    R="$SITE/apk/x86_64"
    start_from apk "$SITE/apk"
    drop_old "$R" '-[0-9]*.apk'
    rm -f "$R/APKINDEX.tar.gz"
    # abuild-sign names the signature after the public key next to the private one.
    mkdir -p "$WORK/keys"
    cp "$LITE_APK_KEY_FILE" "$WORK/keys/lite-packages.rsa"
    cp "$APK_PUBLIC" "$WORK/keys/lite-packages.rsa.pub"
    chmod 600 "$WORK/keys/lite-packages.rsa"
    export LITE_APK_KEY_FILE="$WORK/keys/lite-packages.rsa"
    build "$R"
    cd "$R"
    # noarch packages are listed as x86_64, as in Alpine's own index: apk fetches
    # a package from the folder of the arch the index names.
    apk index --quiet --no-warnings --keys-dir "$WORK/keys" --description "Lite" --rewrite-arch x86_64 \
        -o APKINDEX.tar.gz -- *.apk
    abuild-sign -q -k "$WORK/keys/lite-packages.rsa" -p lite-packages.rsa.pub APKINDEX.tar.gz
    # The index and every package must verify with the published key alone.
    mkdir -p "$WORK/check"
    cp "$APK_PUBLIC" "$WORK/check/lite-packages.rsa.pub"
    apk verify --keys-dir "$WORK/check" -- APKINDEX.tar.gz *.apk > "$WORK/verify.log" 2>&1 ||
        { cat "$WORK/verify.log" >&2; die "the apk repository does not verify with $APK_PUBLIC"; }
    ;;
esac

ls -l "$R" | head -5
[ -z "${HOST_UID:-}" ] || chown -R "$HOST_UID" "$SITE"
echo "$FMT repository: $R"
